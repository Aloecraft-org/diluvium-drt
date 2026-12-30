//! The connectors this binary can carry, and how a config wires them.
//!
//! ## surface block
//!
//! - Entry points: [`wire_connectors`] and [`wire_connectors_with`], a
//!   root config to a [`Registry`]; [`local_defaults`] and
//!   [`supplied_defaults`], what a run with no config gets; [`carried`],
//!   the families this build answers, for `buildinfo`; [`builtin`], a
//!   family's row.
//! - Configurable values: none of this file's own. Each row's `local` and
//!   `yields` are the two a human might change.
//! - Fan-out: [`BUILTINS`], one row per builtin family. Adding a connector
//!   is adding a row here and a feature in `Cargo.toml`, and nothing else
//!   in this file: the wiring, the refusal of a shadowing backing, the
//!   names a plugin may not take and `buildinfo`'s list are all read off
//!   the table. `every_connector_feature_has_a_row` says so when the
//!   manifest and the table disagree.
//!
//! # Why a table
//!
//! This was a `match` in `cli.rs` with one hand-written arm per family,
//! and three lists beside it that had to agree with the arms. A family is
//! data: a name, the feature that compiles it in, and how to make one from
//! a scope. Stated once, the same row answers every question asked about a
//! builtin, and it is the shape a plugin's manifest states about a family
//! this binary does not carry (`drt-plugin`'s `manifest`).

use std::collections::BTreeMap;
use std::sync::Arc;

use drt_caps::Scope;
use drt_config::RootConfig;
use drt_connector::{Connector, Registry};

/// How a row makes its connector from the scope the config wires it with.
/// The scope is validated against the connector's scope-type afterwards,
/// by [`Registry::wire`]; a maker reads it only when construction itself
/// needs something from it.
type Make = fn(Option<&Scope>) -> Result<Arc<dyn Connector>, String>;

/// One builtin family.
pub struct Builtin {
    /// The name a config wires and a guest calls: `fs` answers `fs/...`.
    pub family: &'static str,
    /// The cargo feature that compiles it in, as `Cargo.toml` spells it.
    pub feature: &'static str,
    /// Wired when there is no config at all, because it needs no scope and
    /// reaches nothing: the zero-ceremony case of [`local_defaults`].
    pub local: bool,
    /// A backing a host hands in for this family answers instead of the
    /// builtin, where every other row refuses one as a shadow.
    pub yields: bool,
    /// `None` in a build compiled without `feature`.
    make: Option<Make>,
}

impl Builtin {
    /// Whether this build was compiled with the family.
    pub fn carried(&self) -> bool {
        self.make.is_some()
    }
}

/// One row of [`BUILTINS`]: family, feature, maker, then `local` or
/// `yields` for the row that is one. The maker is compiled only under the
/// feature, so it may name a crate the build does not have.
macro_rules! builtin {
    ($family:literal, $feature:literal, $make:expr) => {
        builtin!(@row $family, $feature, $make, false, false)
    };
    ($family:literal, $feature:literal, $make:expr, local) => {
        builtin!(@row $family, $feature, $make, true, false)
    };
    ($family:literal, $feature:literal, $make:expr, yields) => {
        builtin!(@row $family, $feature, $make, false, true)
    };
    (@row $family:literal, $feature:literal, $make:expr, $local:expr, $yields:expr) => {
        Builtin {
            family: $family,
            feature: $feature,
            local: $local,
            yields: $yields,
            #[cfg(feature = $feature)]
            make: {
                const MAKE: Make = $make;
                Some(MAKE)
            },
            #[cfg(not(feature = $feature))]
            make: None,
        }
    };
}

/// Every builtin family, carried by this build or not.
///
/// Listed in full on every build because the rule about names has to be
/// loud everywhere: a plugin may answer one of these only in a build that
/// does not carry it, and a build that does refuses the plugin by name. So
/// a config that wires `xmpp` as a plugin on a build without it is refused
/// the day it runs on `full`, rather than quietly answered by a different
/// thing than it wired (`check_plugin_names`).
///
/// In the order `drt buildinfo` prints them, which scripts read.
pub const BUILTINS: &[Builtin] = &[
    builtin!(
        "time",
        "connector-time",
        |_| Ok(Arc::new(drt_connector_time::TimeConnector::new())),
        local
    ),
    // Wired only when something names its place: a config, to the
    // directory it grants, or a command line, to the places it grants
    // (`cli::grant_command_line`). Nothing wires a default place on a
    // program's behalf, which is why it is not `local`.
    builtin!("fs", "connector-fs", |_| Ok(Arc::new(
        drt_connector_fs::FsConnector::new()
    ))),
    // The one scope whose contents deliberately never reach the program it
    // serves: the key stays in this process, and a grant of
    // `host:crypto/jwt_sign` is the right to ask for a signature, not the
    // key.
    builtin!("crypto", "connector-crypto", |_| Ok(Arc::new(
        drt_connector_crypto::CryptoConnector::new()
    ))),
    // `crypto`'s rule for every private key: the scope holds the master, a
    // program names labels derived from it, and the grants on `sign` and
    // `decrypt` say which labels it may name.
    builtin!("aloecrypt", "connector-aloecrypt", |_| Ok(Arc::new(
        drt_connector_aloecrypt::AloecryptConnector::new()
    ))),
    // Same scope discipline as fs: the config grants a directory, the
    // program names its databases inside it.
    builtin!("sql", "connector-sql", |_| Ok(Arc::new(
        drt_connector_sql::SqlConnector::new()
    ))),
    // Not `local`: `ssh/exec` reaches off this machine and wants a
    // deliberate grant. The connector carries its own runtime, because no
    // hostcall path runs a reactor: the pump polls a connector's future on
    // the drive loop's own cadence (drt-swarm/src/pump.rs).
    builtin!("ssh", "connector-ssh", |_| Ok(Arc::new(
        drt_connector_ssh::SshConnector::new()
    ))),
    // Like `ssh`, carries its own reactor, and like `crypto`, its scope
    // carries secrets the guest must not see: an operator-injected
    // `authorization` lets a program call an authenticated API without
    // ever holding the credential.
    builtin!("rest", "connector-rest", |_| Ok(Arc::new(
        drt_connector_rest::RestConnector::new()
    ))),
    // The scope carries what the guest must never hold: the relay
    // credential and the envelope sender. A program sends mail without the
    // password and cannot choose who it is from.
    builtin!("ssmtp", "connector-ssmtp", |_| Ok(Arc::new(
        drt_connector_ssmtp::SsmtpConnector::new()
    ))),
    // `ssmtp`'s discipline for a directory: the scope holds the server,
    // the subtree and the service password, resolved once per process
    // (`ldap::connector`), and the program names users and filters within
    // it.
    builtin!("ldap", "connector-ldap", |scope| Ok(
        crate::ldap::connector(scope)?
    )),
    // `ldap`'s discipline for chat: the scope holds the account, its
    // password (resolved once per process, `xmpp::password`) and whom it
    // may write to; a program holds sessions by handle.
    builtin!("xmpp", "connector-xmpp", |scope| Ok(Arc::new(
        drt_connector_xmpp::XmppConnector::with_password(crate::xmpp::password(scope)?)
    ))),
    // The one connector the instruction budget cannot reach. Wired only
    // when a config names it, and announced when it is (`exec`, below).
    builtin!("exec", "connector-exec", exec),
    // The same scope discipline as `fs`, and literally the same jail: the
    // config grants a directory, the program names its parquet and CSV
    // files inside it, and a path resolving out of it is refused with
    // symlinks followed.
    builtin!("data", "connector-data", |_| Ok(Arc::new(
        drt_connector_data::DataConnector::new()
    ))),
    // A port a node binds and holds by handle: closed when the node is
    // released, kept across its hibernation (doc/Plan-0.7.0.md §3). The
    // scope's `allow` bounds what may be bound, in exec's shape.
    builtin!("socket", "connector-socket", |_| Ok(Arc::new(
        drt_connector_socket::SocketConnector::new()
    ))),
    // An outbound WebSocket a node holds by handle, under rest's origin
    // allowlist: the scope's `headers` go on the handshake where the
    // program cannot read them.
    builtin!("ws", "connector-ws", |_| Ok(Arc::new(
        drt_connector_ws::WsConnector::new()
    ))),
    // A connection to an address a node holds by handle, over WebSocket
    // both ways (connectors/ws/src/net.rs, issue #108). The transport
    // enforces the scope, so it is built from it: `listen` what may be
    // bound, `open` the origins it may reach.
    //
    // `yields`, because `net`'s transport is the host's by design
    // (`connectors/net`): the native WebSocket transport is what answers
    // when no host hands one in, and a host that hands one in is answered
    // by its own. Nothing is silent about it: the backing handed in is the
    // one that answers.
    builtin!(
        "net",
        "connector-net",
        |scope| match drt_connector_ws::net::NetWsConnector::new(scope) {
            Ok(connector) => Ok(Arc::new(connector)),
            Err(e) => Err(format!("connector 'net': {e}")),
        },
        yields
    ),
    // One topic of a signalling server's kv store: the scope names the
    // topic URL and carries the token, so a program names keys and never
    // the server, another topic, or the credential.
    builtin!("kv", "connector-kv", |_| Ok(Arc::new(
        drt_connector_kv::KvConnector::new()
    ))),
];

/// The row for `family`, carried by this build or not.
pub fn builtin(family: &str) -> Option<&'static Builtin> {
    BUILTINS.iter().find(|b| b.family == family)
}

/// The builtin families this build answers, in [`BUILTINS`]' order.
pub fn carried() -> impl Iterator<Item = &'static str> {
    BUILTINS.iter().filter(|b| b.carried()).map(|b| b.family)
}

/// Wire the connectors this build carries against the root config. Off by
/// default, all of them: only what the config names gets wired.
pub fn wire_connectors(config: &RootConfig) -> Result<Registry, String> {
    wire_connectors_with(config, &Supplied::new())
}

/// Connectors a host hands in rather than this build carrying them, by the
/// family a guest calls: a page's JavaScript backings (SPEC.md §7's
/// `JsConnector`, `crates/drt-web`'s `js` module). Wired like any other
/// connector, and only when the config names the family -- a backing
/// handed in is available, not granted.
pub type Supplied = BTreeMap<String, Arc<dyn Connector>>;

/// [`wire_connectors`], with `supplied` answering for any family the config
/// names that this build does not carry.
///
/// A supplied backing never shadows a builtin: one family is answered by
/// one connector, and a config that worked against the builtin must not
/// quietly start meaning something else because a host handed in a
/// namesake. The one row that says otherwise is the one marked `yields`.
pub fn wire_connectors_with(config: &RootConfig, supplied: &Supplied) -> Result<Registry, String> {
    if let Some(family) = supplied
        .keys()
        .find(|f| builtin(f).is_some_and(|b| b.carried() && !b.yields))
    {
        return Err(format!(
            "a backing was handed in for '{family}', which this build carries itself; \
             one family is answered by one connector"
        ));
    }
    let mut registry = Registry::new();
    // The whole-config questions first: a family named twice is a mistake
    // about the config, and answering it before either loop means the
    // operator hears about the mistake they made rather than a consequence
    // of it.
    #[cfg(feature = "plugins")]
    check_plugin_names(config)?;
    for (name, wiring) in &config.connectors {
        let handed_in = supplied.get(name);
        let made = builtin(name)
            .filter(|b| !(b.yields && handed_in.is_some()))
            .and_then(|b| b.make);
        let connector = match (made, handed_in) {
            (Some(make), _) => make(wiring.scope.as_ref())?,
            (None, Some(connector)) => Arc::clone(connector),
            (None, None) if supplied.is_empty() => {
                return Err(format!(
                    "config wires connector '{name}', which this build does not carry"
                ))
            }
            (None, None) => {
                return Err(format!(
                    "config wires connector '{name}', which this build does not carry \
                     and no backing was handed in for (handed in: {})",
                    supplied.keys().cloned().collect::<Vec<_>>().join(", ")
                ))
            }
        };
        registry
            .wire(name.clone(), connector, wiring.scope.clone())
            .map_err(|e| e.to_string())?;
    }
    wire_plugins(config, &mut registry)?;
    Ok(registry)
}

/// With no config file, a local run still gets the connectors this build
/// carries that need no scope of their own — the zero-ceremony case, the
/// rows marked `local`. `fs` is not among them on purpose: it has no
/// default place, and inventing one on the program's behalf is the wrong
/// the scope model exists to fix. A command line that names places is a
/// different thing and wires it from `cli::grant_command_line`.
///
/// Public because `cli::assemble` is not the only assembly any more: a
/// page building a swarm without a config (`drt-web`'s `swarm` module) is
/// entitled to the same zero-ceremony case a config-less `drt run` gets,
/// and getting it from here is what keeps the two the same.
pub fn local_defaults(config: &mut RootConfig) {
    for b in BUILTINS.iter().filter(|b| b.carried() && b.local) {
        config
            .connectors
            .insert(b.family.into(), Default::default());
    }
}

/// The supplied half of the zero-ceremony case: every family a host
/// handed in that needs no scope, wired without one, when there is no
/// config to say otherwise. One that needs a scope waits for a config to
/// name its place, as `fs` does in [`local_defaults`].
pub fn supplied_defaults(config: &mut RootConfig, supplied: &Supplied) {
    for (family, connector) in supplied {
        if connector.scope_type().validate(None).is_ok() {
            config.connectors.entry(family.clone()).or_default();
        }
    }
}

// depth: the one maker with something to say before it makes

/// Leaving the sandbox is a conscious act, so the process says so on
/// stderr before the first step, in GUARANTEES.md's words. What bounds
/// `exec` is the scope's -- a deadline, an output cap and an allow list --
/// and nothing else.
#[cfg(feature = "connector-exec")]
fn exec(_scope: Option<&Scope>) -> Result<Arc<dyn Connector>, String> {
    let _ = std::io::Write::write_all(
        &mut drt_platform::stdio::stderr(),
        b"drt: exec wired: granting host:exec/run leaves the sandbox \
          (GUARANTEES.md); only the scope's deadline, output cap and allow \
          list bound it\n",
    );
    Ok(Arc::new(drt_connector_exec::ExecConnector::new()))
}

// depth: the `plugins` block, a family this binary does not carry

/// Every plugin family's name, judged before anything is wired.
///
/// Before, not during: a name that collides is a fact about the config as
/// a whole, and checking it inside the wiring loop would let the *other*
/// loop's refusal answer first. An operator who wrote one mistake should
/// be told about that mistake.
#[cfg(feature = "plugins")]
fn check_plugin_names(config: &RootConfig) -> Result<(), String> {
    for family in config.plugins.keys() {
        // A plugin may not shadow a builtin this build carries: a config
        // that could would make `fs/read` mean a subprocess here, with the
        // builtin compiled in beside it. Where the build does not carry the
        // family there is nothing to shadow, and the `plugins` entry is how
        // a reader of the config sees who answers it (owner's decision,
        // 2026-11-30: a family this binary lacks may be served from
        // outside it, which is `doc/doc_old/Plugins.md`'s launcher shape).
        if builtin(family).is_some_and(Builtin::carried) {
            return Err(format!(
                "config wires a plugin for '{family}', which this build carries itself; \
                 a plugin may answer a builtin family only where the build lacks it, \
                 so wire '{family}' under `connectors` here, or run a build without it"
            ));
        }
        if config.connectors.contains_key(family) {
            return Err(format!(
                "config wires both a connector and a plugin for '{family}'; one family \
                 is served by one of them"
            ));
        }
    }
    Ok(())
}

/// The plugin's name, for `capabilities/list`'s `owner`: the `<name>` in
/// `<name>.plugin.json`, per `doc/Plugins.md`.
///
/// A manifest that is not spelled that way is **not** refused. The suffix
/// is how plugins ship, not something the host depends on, and refusing a
/// manifest an operator named `browser.json` would be pedantry that buys
/// no safety. It falls back to the file stem, so the owner column says
/// something true either way.
#[cfg(feature = "plugins")]
fn plugin_name(path: &std::path::Path) -> String {
    let file = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    match file.strip_suffix(".plugin.json") {
        Some(name) if !name.is_empty() => name.to_string(),
        _ => path
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or(file),
    }
}

/// Wire the `plugins` block: one entry per family, each naming a manifest
/// or left to the plugin beside `drt`.
///
/// Read at load, not at first call. A manifest that is missing, malformed,
/// or describes something this host cannot serve is a refusal here, while
/// an operator is watching, rather than an error on the first call at 3am.
/// Nothing is started: `PluginConnector` starts its process on first use.
#[cfg(feature = "plugins")]
fn wire_plugins(config: &RootConfig, registry: &mut Registry) -> Result<(), String> {
    check_plugin_names(config)?;
    for (family, wiring) in &config.plugins {
        let path = std::path::Path::new(&wiring.manifest);
        let bytes = drt_plugin::installed::manifest_of(family, &wiring.manifest)?;
        let manifest = drt_plugin::manifest::Manifest::parse(&bytes)
            .and_then(|m| {
                // The deployment's numbers over the publisher's, refused
                // here with the rest so an operator's zero is named at
                // load like a publisher's is.
                m.with_overrides(drt_plugin::manifest::Overrides {
                    max_inflight: wiring.max_inflight,
                    call_timeout_ms: wiring.call_timeout_ms,
                    dial_back_timeout_ms: wiring.dial_back_timeout_ms,
                })
            })
            .map_err(|e| {
                format!("the plugin '{family}' has a manifest this host cannot read: {e}")
            })?;
        // The manifest's own family is the publisher's claim; the config
        // key is the operator's. Disagreeing is a mistake worth naming,
        // because a guest calls the key and the plugin answers the claim.
        if manifest.family != *family {
            return Err(format!(
                "config wires the plugin at '{}' as '{family}', and its manifest calls \
                 itself '{}'; one of the two is a typo",
                if wiring.manifest.is_empty() {
                    format!("{}{family}", drt_plugin::installed::PREFIX)
                } else {
                    wiring.manifest.clone()
                },
                manifest.family
            ));
        }
        let name = if wiring.manifest.is_empty() {
            family.clone()
        } else {
            plugin_name(path)
        };
        let connector = drt_plugin::connector::PluginConnector::new(name, manifest)?;
        registry
            .wire(family.clone(), Arc::new(connector), wiring.scope.clone())
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// A build with no plugin channel refuses a `plugins` block by name rather
/// than ignoring it, which is the rule the whole strict loader exists for.
#[cfg(not(feature = "plugins"))]
fn wire_plugins(config: &RootConfig, _registry: &mut Registry) -> Result<(), String> {
    match config.plugins.keys().next() {
        Some(family) => Err(format!(
            "config wires a plugin for '{family}', and this build carries no plugin \
             channel to serve it"
        )),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One family, one row: `builtin` answers with the first, so a second
    /// row for a name would be dead and say nothing about it.
    #[test]
    fn a_family_has_one_row() {
        for (i, b) in BUILTINS.iter().enumerate() {
            assert!(
                BUILTINS[..i].iter().all(|a| a.family != b.family),
                "'{}' has two rows",
                b.family
            );
            assert!(
                BUILTINS[..i].iter().all(|a| a.feature != b.feature),
                "`{}` is two rows' feature",
                b.feature
            );
        }
    }

    /// The manifest's `connector-*` features and the table's are the same
    /// set. A connector added to `Cargo.toml` with no row compiles in and
    /// can never be wired; a row with no feature can never be carried.
    #[test]
    fn every_connector_feature_has_a_row() {
        let manifest = include_str!("../Cargo.toml");
        let features = manifest
            .split("\n[features]\n")
            .nth(1)
            .expect("a [features] table");
        let features = features.split("\n[").next().unwrap_or(features);
        let mut declared: Vec<&str> = features
            .lines()
            .filter_map(|line| line.split_once(" = "))
            .map(|(name, _)| name.trim())
            .filter(|name| name.starts_with("connector-"))
            .collect();
        declared.sort_unstable();
        assert!(
            declared.len() > 10,
            "the scrape found {} connector features, so it has stopped matching the manifest",
            declared.len()
        );
        let mut rows: Vec<&str> = BUILTINS.iter().map(|b| b.feature).collect();
        rows.sort_unstable();
        assert_eq!(
            declared, rows,
            "Cargo.toml's connector features and connectors.rs's rows differ"
        );
    }

    /// A row is carried exactly when its feature is on, which is the whole
    /// of what the macro's two `cfg`s promise. Asked of `cli`'s own probe
    /// of the features, a list this table does not write.
    #[test]
    fn a_row_is_carried_when_its_feature_is_on() {
        let features = crate::cli::enabled_features();
        for b in BUILTINS {
            assert_eq!(
                b.carried(),
                features.contains(&b.feature),
                "'{}' and `{}` disagree",
                b.family,
                b.feature
            );
        }
    }
}
