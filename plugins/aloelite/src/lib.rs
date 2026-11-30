//! aloelite's Mount API as a plugin: every operation the spec names, on one
//! volume file, in a process of its own.
//!
//! ## surface block
//!
//! - Entry points: [`run`], the program's whole `main`; [`wire`], the
//!   connector for a scope, which is what `run` serves; [`MountApi::open`],
//!   the same connector built by hand (tests, an embedder).
//! - Configurable values: [`ABOUT`], what the plugin's manifest says;
//!   [`PIN_FIELD`], how a refusal names the PIN's line; [`PIN_TAKERS`], the
//!   operations the scope's PIN is handed to.
//! - Fan-out: none here. `aloelite/<op>` is `op` from aloelite-api's table
//!   (`aloelite_api::OPS`), dispatched by `aloelite_api::Handle`; this crate
//!   repeats none of them. [`value`] is how a call's values are spelled.
//!
//! # Using it
//!
//! ```sh
//! drt-plugin-aloelite --manifest > aloelite.plugin.json
//! ```
//!
//! ```json
//! { "caps": [{ "capability": "host:aloelite/*" }],
//!   "plugins": { "aloelite": { "manifest": "aloelite.plugin.json",
//!                              "scope": { "volume_file": "data.aloe",
//!                                         "pin": { "env": "DATA_PIN" } } } } }
//! ```
//!
//! A program then calls the Mount API by its own names:
//! `aloelite/create_volume`, `mount`, `write_all`, `read_all`, `list`,
//! `pack`, `open_read`, `set_xattr`, `verify`, and the rest. Arguments and
//! records are the spec's, by name; bytes arrive as strings.
//!
//! # The scope
//!
//! - `volume_file`: the file, made when absent. The plugin opens it once,
//!   when it is wired, and every call works on it. A file may hold many
//!   volumes; which one a call means is the call's `volume` or `mount`.
//! - `pin` (optional, a `Secret`): this deployment's PIN. Handed to each
//!   [`PIN_TAKERS`] call that names none, so every volume created through
//!   this scope is encrypted with it and a program never holds it. A scope
//!   with a PIN is therefore for encrypted volumes: mounting an
//!   unencrypted one with it is aloelite's own refusal.
//!
//! Which operations a program may call is its capability set, per call:
//! `host:aloelite/read_all` without `host:aloelite/write_all` is a reader.
//!
//! # What a plugin cannot be
//!
//! - **Not `fs/*`.** `fs/read` on a volume, and loading programs from one,
//!   is the fs connector's `volume_file` scope (drt-platform's
//!   `AloeliteFs`), in the binary. This is the Mount API beside it.
//! - **Not in a page or under wasmtime.** A plugin is a process.
//! - **One process per node.** The manifest is node-scoped, so each node
//!   gets its own engine, mounts and descriptors; two nodes share a volume
//!   the way two processes do, through aloelite's mount rules.

pub mod value;

use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex};

use aloelite_api::Handle;
use aloelite_core::platform::Clock;
use aloelite_core::{Db, FsError};
use drt_caps::{Scope, ScopeType};
use drt_config::secret::{Echo, Secret};
use drt_connector::{CallError, CallResult, Connector};
use drt_plugin::plugin::About;
use serde::Deserialize;

use value::{Msg, Rmp};

/// What this plugin's manifest says: it answers `aloelite`, takes the
/// scope its deployment wrote, and says nothing unprompted.
pub const ABOUT: About = About {
    family: "aloelite",
    takes_scope: true,
    pushes: false,
};

/// The PIN's line in a config, for a refusal to name.
pub const PIN_FIELD: &str = "plugins.aloelite.scope.pin";

/// The operations the scope's PIN is handed to when a call names none.
/// `change_pin` is not one: it names two, and both are the caller's.
pub const PIN_TAKERS: &[&str] = &["create_volume", "mount"];

/// Be the plugin: print the manifest when asked to, and otherwise serve
/// the Mount API until `drt` closes the stream.
pub fn run() -> io::Result<()> {
    drt_plugin::served::run(&ABOUT, wire)
}

/// The connector for `scope`: its PIN resolved and its volume file opened,
/// now, so a scope that will not do is refused before any call.
pub fn wire(scope: Option<&Scope>) -> Result<Arc<dyn Connector>, String> {
    let parsed = AloeliteScope::parse(scope)?;
    let pin = match &parsed.pin {
        Some(secret) => Some(secret.resolve(PIN_FIELD, &no_terminal)?),
        None => None,
    };
    Ok(Arc::new(MountApi::open(
        Path::new(&parsed.volume_file),
        pin,
    )?))
}

/// The scope a deployment writes under `plugins.aloelite.scope`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AloeliteScope {
    /// The volume file, made when absent.
    pub volume_file: String,
    /// A string, or `{"env"}` or `{"file"}` (`drt_config::Secret`).
    #[serde(default)]
    pub pin: Option<Secret>,
}

impl AloeliteScope {
    pub fn parse(scope: Option<&Scope>) -> Result<AloeliteScope, String> {
        let Some(Scope(value)) = scope else {
            return Err("scope is required: {volume_file, pin?}".into());
        };
        // Through JSON, as xmpp's and ldap's: `Secret`'s `{"prompt": ..}`
        // is an enum spelled as a string, which `rmpv::ext` reads only as
        // an index.
        let parsed: AloeliteScope = serde_json::to_value(value)
            .and_then(serde_json::from_value)
            .map_err(|e| format!("the aloelite scope does not parse: {e}"))?;
        if parsed.volume_file.is_empty() {
            return Err("the aloelite scope's volume_file names no file".into());
        }
        Ok(parsed)
    }
}

pub struct AloeliteScopeType;

impl ScopeType for AloeliteScopeType {
    fn describe(&self) -> &str {
        "{volume_file, pin?}: one volume file, and the PIN its encrypted volumes open with"
    }

    fn validate(&self, scope: Option<&Scope>) -> Result<(), String> {
        AloeliteScope::parse(scope).map(|_| ())
    }
}

/// The connector: one engine on one volume file, with the descriptors open
/// on it, and the deployment's PIN.
pub struct MountApi {
    handle: Mutex<Handle>,
    pin: Option<String>,
}

impl MountApi {
    /// Open `file` (made when absent) and hold it until dropped.
    pub fn open(file: &Path, pin: Option<String>) -> Result<MountApi, String> {
        let say = |e: &dyn std::fmt::Display| format!("volume file {}: {e}", file.display());
        let conn = rusqlite::Connection::open(file).map_err(|e| say(&e))?;
        let db = Db::open(conn, SystemClock, OsEntropy).map_err(|e| say(&e))?;
        Ok(MountApi {
            handle: Mutex::new(Handle::new(db)),
            pin,
        })
    }

    /// Run one operation, by its spec name, and word a failure as
    /// `<code>: <message>`, the code from the spec's closed set.
    pub fn dispatch(&self, op: &str, args: Option<rmpv::Value>) -> CallResult {
        let mut args = args.unwrap_or(rmpv::Value::Nil);
        if let Some(pin) = &self.pin {
            if PIN_TAKERS.contains(&op) {
                add_if_absent(&mut args, "pin", pin);
            }
        }
        let mut handle = self.handle.lock().unwrap_or_else(|e| e.into_inner());
        handle
            .call::<Rmp>(op, &Msg(args))
            .map_err(|e| CallError::new(worded(&e)))
    }
}

#[async_trait::async_trait]
impl Connector for MountApi {
    fn scope_type(&self) -> Box<dyn ScopeType> {
        Box::new(AloeliteScopeType)
    }

    async fn call(
        &self,
        call: &str,
        args: Option<rmpv::Value>,
        _scope: Option<&Scope>,
    ) -> CallResult {
        match call.strip_prefix("aloelite/") {
            Some(op) => self.dispatch(op, args),
            None => Err(CallError::new(format!("aloelite: no call {call:?}"))),
        }
    }
}

impl Drop for MountApi {
    fn drop(&mut self) {
        let handle = self.handle.get_mut().unwrap_or_else(|e| e.into_inner());
        // Out of WAL before the engine closes, as drt-platform's
        // `AloeliteFs` does: WAL is a property of the file, and a file left
        // in it cannot be opened under wasmtime, whose SQLite has no shared
        // memory. The next open turns WAL back on.
        if let Ok(db) = handle.db() {
            let _ = db
                .connection()
                .query_row("PRAGMA journal_mode = DELETE", [], |_| Ok(()));
        }
        let _ = handle.shut();
    }
}

// depth: wording, the PIN, the engine's clock and entropy

fn worded(e: &FsError) -> String {
    format!("{}: {e}", aloelite_api::code(e))
}

/// Add `key = value` to an arguments map that has no `key`, or an
/// absent arguments value. Anything else is left for the dispatch to
/// refuse in its own words.
fn add_if_absent(args: &mut rmpv::Value, key: &str, value: &str) {
    if args.is_nil() {
        *args = rmpv::Value::Map(Vec::new());
    }
    if let rmpv::Value::Map(pairs) = args {
        if !pairs.iter().any(|(k, _)| k.as_str() == Some(key)) {
            pairs.push((key.into(), value.into()));
        }
    }
}

/// What a `{"prompt": ..}` PIN is answered with here.
fn no_terminal(_prompt: &str, _echo: Echo) -> Result<String, String> {
    Err(format!(
        "{PIN_FIELD} asks to be typed, and a plugin has no terminal to ask at; \
         give it as a file or an environment variable"
    ))
}

struct SystemClock;

impl Clock for SystemClock {
    fn now_ns(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
            .unwrap_or(0)
    }
}

/// The OS CSPRNG as rand_core 0.10's generator. A key from a failed source
/// would be worse than stopping, so a failure panics by name.
struct OsEntropy;

fn fill(buf: &mut [u8]) {
    drt_platform::entropy::fill(buf)
        .expect("the OS entropy source failed; aloelite cannot mint ids or keys");
}

impl rand_core::TryRng for OsEntropy {
    type Error = std::convert::Infallible;

    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        let mut b = [0u8; 4];
        fill(&mut b);
        Ok(u32::from_le_bytes(b))
    }

    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        let mut b = [0u8; 8];
        fill(&mut b);
        Ok(u64::from_le_bytes(b))
    }

    fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Self::Error> {
        fill(dst);
        Ok(())
    }
}

impl rand_core::TryCryptoRng for OsEntropy {}
