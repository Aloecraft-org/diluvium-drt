//! The `webauthn` family, as a plugin: passkey registration and assertion
//! (WebAuthn level 2), checked by `webauthn-rs` in a process of its own.
//!
//! ## surface block
//!
//! - Entry points: [`run`], the whole `main` of the plugin, and [`wire`],
//!   the connector for a scope. The calls, which is [`CALLS`]:
//!
//! ```text
//! webauthn/register_begin  {user_id, user_name, display_name?, exclude?} -> {challenge_id, options, expires_in}
//! webauthn/register_finish {challenge_id, response} -> {valid, credential_id?, credential?, reason?}
//! webauthn/assert_begin    {credentials, binding?}  -> {challenge_id, options, expires_in}
//! webauthn/assert_finish   {challenge_id, response, binding?}
//!     -> {valid, credential_id?, counter?, user_verified?, credential?,
//!         authenticator_data?, client_data_json?, signature?, nonce?, reason?}
//! ```
//!
//! - Configurable values: [`CHALLENGE_TTL_DEFAULT`] and its bounds, how
//!   long a begun ceremony may take; [`PENDING_MAX`], how many may be open
//!   at once; [`USER_NAMESPACE`], which a user id that is not a UUID is
//!   hashed under.
//! - Fan-out: [`CALLS`], call name to function; [`Pending`], the two kinds
//!   of ceremony a `challenge_id` can name; [`VERIFICATIONS`], the scope's
//!   `user_verification` word to which of the library's two credential
//!   kinds serves it.
//!
//! ## The scope is the relying party
//!
//! ```text
//! {"rp_id": "example.com", "origins": ["https://pass.example.com"],
//!  "rp_name": "Example", "challenge_ttl": 300, "user_verification": "required"}
//! ```
//!
//! `rp_id` and `origins` are required, and they are the deployment's to
//! state and never a program's: a credential is bound to the relying party
//! id, and an assertion is accepted only from a listed origin. Each origin
//! must be the `rp_id` or a subdomain of it. `rp_name` is what an
//! authenticator shows (the `rp_id` when absent), and `challenge_ttl` is in
//! seconds.
//!
//! `user_verification` is how much the authenticator must know its user,
//! and it is the deployment's choice for every ceremony:
//!
//! - `required` (the default): a PIN or a biometric every time. These are
//!   passkeys, and an authenticator that cannot verify its user cannot
//!   enrol.
//! - `preferred`: verified when the authenticator can, so a security key
//!   with no PIN enrols with a touch. A credential that verified its user
//!   when it enrolled must do so at every sign-in after.
//! - `discouraged`: a touch is enough and no PIN is asked for. This proves
//!   the key was present and nothing about who held it.
//!
//! `assert_finish` answers `user_verified` either way, so a program can
//! still ask more of one decision than of another. The stored `credential`
//! text has one shape under all three; a credential enrolled without
//! verification does not sign in to a deployment that requires it.
//!
//! ## What the program holds, and what it does not
//!
//! - **`options` and `response` are JSON text**, the documents a page hands
//!   to and takes from `navigator.credentials` (`options` is
//!   `{"publicKey": ...}`; `response` is the credential's `toJSON()`). The
//!   program carries them between the page and this plugin unread.
//! - **`credential` is JSON text too, and the program stores it** (in
//!   `sql`, say), keyed by `credential_id` (base64url). It holds the public
//!   key and the signature counter. It is public material: it verifies and
//!   cannot sign. `assert_begin` is handed the credentials of the user
//!   signing in; `exclude` is the `credential_id`s a user already has.
//! - **`assert_finish` answers `credential` again when it changed** (the
//!   counter moved, a backup flag flipped). The program stores it over the
//!   old one, which is what makes a cloned authenticator's stale counter
//!   show.
//! - **The challenge never leaves here.** A `begin` keeps the ceremony's
//!   state in this process under a random `challenge_id`, and a `finish`
//!   takes it out: one use, within `challenge_ttl`. An unknown, used or
//!   expired id is `{valid = false, reason = "challenge"}`.
//! - **A response that does not verify is a verdict, not an error:**
//!   `{valid = false, reason}` with the library's sentence. An argument of
//!   the wrong shape is an error.
//!
//! ## A sign-in can sign what was approved
//!
//! - **`assert_begin {binding}` puts the program's text inside what the
//!   authenticator signs.** `binding` is opaque here (a hash of a request
//!   and the decision on it, say). The challenge becomes `SHA-256(nonce ||
//!   binding)`, where `nonce` is the 32 random bytes that would have been
//!   the challenge. The randomness is still this process's, so the program
//!   cannot choose a challenge outright or reuse one.
//! - **`assert_finish` answers the evidence.** `authenticator_data`,
//!   `client_data_json` and `signature` are the verified response's own
//!   bytes, base64url, and `nonce` (base64url) comes with them when the
//!   sign-in was bound. Anyone holding the credential's public key can
//!   then check an approval without this plugin or the program: the
//!   `challenge` in `client_data_json` is `SHA-256(nonce || binding)`, and
//!   `signature` is over `authenticator_data || SHA-256(client_data_json)`.
//! - **The binding is fixed at `assert_begin`.** A page signs the
//!   challenge it was handed, so what is bound must be known before the
//!   options are made: call `assert_begin` once the approver has decided.
//!   A `binding` passed to `assert_finish` is compared with the one begun
//!   with, and a different one is `{valid = false, reason = "binding"}`.
//! - With no `binding` the challenge is the library's random one.
//!
//! ## Limits
//!
//! - Attestation is `none` (no authenticator model is checked), and the
//!   algorithms are the library's (ES256, and what else it offers).
//! - One plugin process serves one instance, so a `begin` and its `finish`
//!   are the same instance's calls, and a restart forgets every open
//!   ceremony. A user starts again.
//! - `user_id` is the program's stable id for a user. A UUID is used as it
//!   is; anything else is hashed to one (UUID v5 under
//!   [`USER_NAMESPACE`]), so the same id always gives the same handle.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use sha2::{Digest, Sha256};

use drt_caps::{Scope, ScopeType};
use drt_connector::{CallError, CallResult, Connector};
use drt_plugin::plugin::About;
use webauthn_rs::prelude::{
    AuthenticationResult, CredentialID, Passkey, PasskeyAuthentication, PasskeyRegistration,
    PublicKeyCredential, RegisterPublicKeyCredential, SecurityKey, SecurityKeyAuthentication,
    SecurityKeyRegistration, Url, Uuid,
};
use webauthn_rs::{Webauthn, WebauthnBuilder};

/// What the plugin says about itself: it takes a scope and says nothing
/// unprompted.
pub const ABOUT: About = About {
    family: "webauthn",
    takes_scope: true,
    pushes: false,
};

/// Seconds a begun ceremony may take. Five minutes is the timeout
/// `webauthn-rs` writes into the options it hands a browser.
pub const CHALLENGE_TTL_DEFAULT: u64 = 300;
pub const CHALLENGE_TTL_MIN: u64 = 10;
pub const CHALLENGE_TTL_MAX: u64 = 3600;

/// Ceremonies open at once. A `begin` past this is refused until some
/// finish or expire, so a flood of begins cannot grow this process.
pub const PENDING_MAX: usize = 4096;

/// The UUID v5 namespace a `user_id` that is not itself a UUID is hashed
/// under. Changing it changes every such user's handle, and a passkey
/// stored on an authenticator under the old handle no longer names them.
pub const USER_NAMESPACE: Uuid = Uuid::from_bytes([
    0x64, 0x72, 0x74, 0x2f, 0x77, 0x65, 0x62, 0x61, 0x75, 0x74, 0x68, 0x6e, 0x2f, 0x75, 0x31, 0x00,
]);

/// What a sign-in is bound to is a digest or a short document, not a file.
pub const BINDING_MAX: usize = 4096;

/// A credential list is a user's passkeys, not a directory.
const CREDENTIALS_MAX: usize = 64;
/// A response is two base64 blobs and a little JSON around them.
const JSON_MAX: usize = 65_536;

const B64URL: base64::engine::general_purpose::GeneralPurpose =
    base64::engine::general_purpose::URL_SAFE_NO_PAD;

type Call = fn(&WebauthnConnector, Option<&rmpv::Value>) -> CallResult;

/// Every call the family answers.
const CALLS: &[(&str, Call)] = &[
    ("webauthn/register_begin", register_begin),
    ("webauthn/register_finish", register_finish),
    ("webauthn/assert_begin", assert_begin),
    ("webauthn/assert_finish", assert_finish),
];

/// The scope's `user_verification` words. `required` is served by the
/// library's passkey calls, which insist on verification; the other two
/// by its security-key calls, which do not.
const VERIFICATIONS: &[(&str, Verification)] = &[
    ("required", Verification::Required),
    ("preferred", Verification::Preferred),
    ("discouraged", Verification::Discouraged),
];

#[derive(Clone, Copy, PartialEq)]
enum Verification {
    Required,
    Preferred,
    Discouraged,
}

/// The ceremony a `challenge_id` names, kept between its two calls.
enum Pending {
    Register(Registering),
    Assert(Asserting, Option<Bound>),
}

/// A begun registration, of whichever kind the scope's verification asks.
enum Registering {
    Passkey(PasskeyRegistration),
    Key(SecurityKeyRegistration),
}

/// A begun sign-in and the credentials it was begun with.
enum Asserting {
    Passkey(PasskeyAuthentication, Vec<Passkey>),
    Key(SecurityKeyAuthentication, Vec<SecurityKey>),
}

/// What a bound sign-in was begun with.
struct Bound {
    binding: String,
    nonce: Vec<u8>,
}

/// Be the plugin: print the manifest when asked to, and otherwise serve.
pub fn run() -> std::io::Result<()> {
    drt_plugin::served::run(&ABOUT, wire)
}

/// The connector for a scope, or why that scope will not do.
pub fn wire(scope: Option<&Scope>) -> Result<Arc<dyn Connector>, String> {
    let (webauthn, ttl, verification) = relying_party(scope)?;
    Ok(Arc::new(WebauthnConnector {
        webauthn,
        ttl,
        verification,
        pending: Mutex::default(),
    }))
}

pub struct WebauthnConnector {
    webauthn: Webauthn,
    ttl: Duration,
    verification: Verification,
    pending: Mutex<HashMap<String, (Instant, Pending)>>,
}

// depth: the scope

struct RelyingParty;

impl ScopeType for RelyingParty {
    fn describe(&self) -> &str {
        "a relying party: {rp_id, origins, rp_name?, challenge_ttl?, user_verification?}"
    }
    fn validate(&self, scope: Option<&Scope>) -> Result<(), String> {
        relying_party(scope).map(|_| ())
    }
}

fn relying_party(scope: Option<&Scope>) -> Result<(Webauthn, Duration, Verification), String> {
    const SHAPE: &str = "the webauthn plugin's scope is \
                         {rp_id, origins, rp_name?, challenge_ttl?, user_verification?}";
    let Some(Scope(scope @ rmpv::Value::Map(entries))) = scope else {
        return Err(SHAPE.into());
    };
    for (key, _) in entries {
        match key.as_str() {
            Some("rp_id" | "origins" | "rp_name" | "challenge_ttl" | "user_verification") => {}
            other => {
                return Err(format!(
                    "{SHAPE}; it does not take '{}'",
                    other.unwrap_or("a key that is not a string")
                ))
            }
        }
    }
    let scope = Some(scope);
    let rp_id = text(scope, "rp_id")
        .filter(|id| !id.is_empty())
        .ok_or_else(|| format!("{SHAPE}; rp_id is a domain name, such as example.com"))?;
    let origins: Vec<Url> = match field(scope, "origins") {
        Some(rmpv::Value::Array(items)) if !items.is_empty() => items
            .iter()
            .map(|item| {
                item.as_str()
                    .and_then(|s| Url::parse(s).ok())
                    .ok_or_else(|| {
                        format!("{SHAPE}; each origin is a URL, such as https://pass.example.com")
                    })
            })
            .collect::<Result<_, _>>()?,
        _ => return Err(format!("{SHAPE}; origins is a list of at least one URL")),
    };
    let ttl = match field(scope, "challenge_ttl") {
        None => CHALLENGE_TTL_DEFAULT,
        Some(v) => v
            .as_u64()
            .filter(|t| (CHALLENGE_TTL_MIN..=CHALLENGE_TTL_MAX).contains(t))
            .ok_or_else(|| {
                format!(
                    "{SHAPE}; challenge_ttl is {CHALLENGE_TTL_MIN}..{CHALLENGE_TTL_MAX} seconds"
                )
            })?,
    };
    let verification = match field(scope, "user_verification") {
        None => Verification::Required,
        Some(v) => VERIFICATIONS
            .iter()
            .find(|(word, _)| v.as_str() == Some(word))
            .map(|(_, verification)| *verification)
            .ok_or_else(|| {
                format!("{SHAPE}; user_verification is required, preferred or discouraged")
            })?,
    };
    let refused = |e: webauthn_rs::prelude::WebauthnError| {
        format!("the webauthn plugin's scope is refused: {e}")
    };
    let mut builder = WebauthnBuilder::new(rp_id, &origins[0])
        .map_err(refused)?
        .rp_name(text(scope, "rp_name").unwrap_or(rp_id))
        .timeout(Duration::from_secs(ttl))
        .danger_set_user_presence_only_security_keys(verification == Verification::Discouraged);
    for origin in &origins[1..] {
        // The builder checks only the first origin against the rp_id.
        WebauthnBuilder::new(rp_id, origin).map_err(refused)?;
        builder = builder.append_allowed_origin(origin);
    }
    Ok((
        builder.build().map_err(refused)?,
        Duration::from_secs(ttl),
        verification,
    ))
}

// depth: arguments and answers

fn field<'a>(args: Option<&'a rmpv::Value>, name: &str) -> Option<&'a rmpv::Value> {
    args?
        .as_map()?
        .iter()
        .find(|(k, _)| k.as_str() == Some(name))
        .map(|(_, v)| v)
}

/// A string argument. A Lua string arrives as msgpack `str` or `bin`.
fn text<'a>(args: Option<&'a rmpv::Value>, name: &str) -> Option<&'a str> {
    as_text(field(args, name)?)
}

fn as_text(value: &rmpv::Value) -> Option<&str> {
    match value {
        rmpv::Value::String(s) => s.as_str(),
        rmpv::Value::Binary(b) => std::str::from_utf8(b).ok(),
        _ => None,
    }
}

fn map(entries: Vec<(&str, rmpv::Value)>) -> rmpv::Value {
    rmpv::Value::Map(
        entries
            .into_iter()
            .map(|(k, v)| (rmpv::Value::from(k), v))
            .collect(),
    )
}

fn invalid(reason: impl std::fmt::Display) -> CallResult {
    Ok(map(vec![
        ("valid", false.into()),
        ("reason", reason.to_string().into()),
    ]))
}

/// A JSON document argument, parsed. The text is the page's, so its size
/// is bounded before it is read.
fn json_arg<T: serde::de::DeserializeOwned>(
    args: Option<&rmpv::Value>,
    call: &str,
    name: &str,
) -> Result<T, CallError> {
    let raw = text(args, name)
        .filter(|t| t.len() <= JSON_MAX)
        .ok_or_else(|| CallError::new(format!("{call}: args.{name} must be JSON text")))?;
    serde_json::from_str(raw)
        .map_err(|e| CallError::new(format!("{call}: args.{name} does not parse: {e}")))
}

fn credential_text(credential: &impl serde::Serialize) -> rmpv::Value {
    serde_json::to_string(credential)
        .expect("a credential is plain data")
        .into()
}

/// A credential id as the page spells it: base64url, unpadded.
fn credential_id(id: &CredentialID) -> rmpv::Value {
    B64URL.encode(id).into()
}

// depth: the ceremonies' state

impl WebauthnConnector {
    /// Keep a begun ceremony and answer with its id and the options.
    fn begun(&self, call: &str, options: String, pending: Pending) -> CallResult {
        let mut open = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        open.retain(|_, (expires, _)| *expires > now);
        if open.len() >= PENDING_MAX {
            return Err(CallError::new(format!(
                "{call}: {PENDING_MAX} ceremonies are open already; one must finish or expire"
            )));
        }
        let id = Uuid::new_v4().simple().to_string();
        open.insert(id.clone(), (now + self.ttl, pending));
        Ok(map(vec![
            ("challenge_id", id.into()),
            ("options", options.into()),
            ("expires_in", self.ttl.as_secs().into()),
        ]))
    }

    /// Take a ceremony out by id: once, and only before it expires.
    fn take(&self, args: Option<&rmpv::Value>, call: &str) -> Result<Option<Pending>, CallError> {
        let id = text(args, "challenge_id")
            .ok_or_else(|| CallError::new(format!("{call}: args.challenge_id must be a string")))?;
        let mut open = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        Ok(open
            .remove(id)
            .filter(|(expires, _)| *expires > Instant::now())
            .map(|(_, pending)| pending))
    }
}

// depth: a bound challenge

/// The challenge of a bound sign-in.
fn bound_challenge(nonce: &[u8], binding: &str) -> Vec<u8> {
    let mut hash = Sha256::new();
    hash.update(nonce);
    hash.update(binding.as_bytes());
    hash.finalize().to_vec()
}

/// A begun sign-in, expecting `challenge` in place of the one it was made
/// with. `webauthn-rs` picks its own challenge and offers no way to set
/// one, so the state is written out, the field replaced, and read back. A
/// library version that keeps the challenge somewhere else is refused
/// here by name, never served unbound.
fn bind<S>(state: S, challenge: &[u8]) -> Result<S, String>
where
    S: serde::Serialize + serde::de::DeserializeOwned,
{
    const MOVED: &str = "this build cannot bind a sign-in: webauthn-rs keeps its challenge \
                         somewhere this plugin does not know";
    let mut doc = serde_json::to_value(&state).map_err(|_| MOVED)?;
    match doc.pointer_mut("/ast/challenge") {
        Some(kept @ serde_json::Value::String(_)) => *kept = B64URL.encode(challenge).into(),
        _ => return Err(MOVED.into()),
    }
    serde_json::from_value(doc).map_err(|_| MOVED.into())
}

// depth: the four calls

fn register_begin(c: &WebauthnConnector, args: Option<&rmpv::Value>) -> CallResult {
    const CALL: &str = "webauthn/register_begin";
    let name = |field: &str| {
        text(args, field)
            .filter(|v| !v.is_empty() && v.len() <= 256)
            .ok_or_else(|| {
                CallError::new(format!(
                    "{CALL}: args.{field} must be a string of 1..256 bytes"
                ))
            })
    };
    let user_id = name("user_id")?;
    let user_name = name("user_name")?;
    let display_name = match field(args, "display_name") {
        None => user_name,
        Some(_) => name("display_name")?,
    };
    let handle = Uuid::parse_str(user_id)
        .unwrap_or_else(|_| Uuid::new_v5(&USER_NAMESPACE, user_id.as_bytes()));
    let exclude = match field(args, "exclude") {
        None => None,
        Some(rmpv::Value::Array(ids)) if ids.len() <= CREDENTIALS_MAX => Some(
            ids.iter()
                .map(|id| {
                    as_text(id)
                        .and_then(|s| B64URL.decode(s.trim_end_matches('=')).ok())
                        .ok_or_else(|| {
                            CallError::new(format!(
                                "{CALL}: args.exclude is a list of credential_id strings"
                            ))
                        })
                })
                .collect::<Result<Vec<CredentialID>, _>>()?,
        ),
        Some(_) => {
            return Err(CallError::new(format!(
                "{CALL}: args.exclude is a list of at most {CREDENTIALS_MAX} credential_id strings"
            )))
        }
    };
    let (options, state) = match c.verification {
        Verification::Required => c
            .webauthn
            .start_passkey_registration(handle, user_name, display_name, exclude)
            .map(|(options, state)| (options, Registering::Passkey(state))),
        Verification::Preferred | Verification::Discouraged => c
            .webauthn
            .start_securitykey_registration(handle, user_name, display_name, exclude, None, None)
            .map(|(options, state)| (options, Registering::Key(state))),
    }
    .map_err(|e| CallError::new(format!("{CALL}: {e}")))?;
    let options = serde_json::to_string(&options).expect("options are plain data");
    c.begun(CALL, options, Pending::Register(state))
}

fn register_finish(c: &WebauthnConnector, args: Option<&rmpv::Value>) -> CallResult {
    const CALL: &str = "webauthn/register_finish";
    let response: RegisterPublicKeyCredential = json_arg(args, CALL, "response")?;
    let Some(Pending::Register(state)) = c.take(args, CALL)? else {
        return invalid("challenge");
    };
    let done = match &state {
        Registering::Passkey(state) => c
            .webauthn
            .finish_passkey_registration(&response, state)
            .map(|made| (credential_id(made.cred_id()), credential_text(&made))),
        Registering::Key(state) => c
            .webauthn
            .finish_securitykey_registration(&response, state)
            .map(|made| (credential_id(made.cred_id()), credential_text(&made))),
    };
    match done {
        Ok((id, credential)) => Ok(map(vec![
            ("valid", true.into()),
            ("credential_id", id),
            ("credential", credential),
        ])),
        Err(e) => invalid(e),
    }
}

fn assert_begin(c: &WebauthnConnector, args: Option<&rmpv::Value>) -> CallResult {
    const CALL: &str = "webauthn/assert_begin";
    let shape = || {
        CallError::new(format!(
            "{CALL}: args.credentials is a list of 1..{CREDENTIALS_MAX} credentials, \
             each the text register_finish answered"
        ))
    };
    let stored: Vec<&str> = match field(args, "credentials") {
        Some(rmpv::Value::Array(items)) if (1..=CREDENTIALS_MAX).contains(&items.len()) => items
            .iter()
            .map(|item| {
                as_text(item)
                    .filter(|t| t.len() <= JSON_MAX)
                    .ok_or_else(shape)
            })
            .collect::<Result<_, _>>()?,
        _ => return Err(shape()),
    };
    fn parsed<T: serde::de::DeserializeOwned>(stored: &[&str]) -> Option<Vec<T>> {
        stored
            .iter()
            .map(|t| serde_json::from_str(t).ok())
            .collect()
    }
    let binding = match field(args, "binding") {
        None => None,
        Some(v) => Some(
            as_text(v)
                .filter(|b| !b.is_empty() && b.len() <= BINDING_MAX)
                .ok_or_else(|| {
                    CallError::new(format!(
                        "{CALL}: args.binding must be a string of 1..{BINDING_MAX} bytes"
                    ))
                })?,
        ),
    };
    let (mut options, mut state) = match c.verification {
        Verification::Required => {
            let passkeys: Vec<Passkey> = parsed(&stored).ok_or_else(shape)?;
            c.webauthn
                .start_passkey_authentication(&passkeys)
                .map(|(options, state)| (options, Asserting::Passkey(state, passkeys)))
        }
        Verification::Preferred | Verification::Discouraged => {
            let keys: Vec<SecurityKey> = parsed(&stored).ok_or_else(shape)?;
            c.webauthn
                .start_securitykey_authentication(&keys)
                .map(|(options, state)| (options, Asserting::Key(state, keys)))
        }
    }
    .map_err(|e| CallError::new(format!("{CALL}: {e}")))?;
    let bound = match binding {
        None => None,
        Some(binding) => {
            let nonce = std::mem::take(&mut options.public_key.challenge);
            let challenge = bound_challenge(&nonce, binding);
            state = match state {
                Asserting::Passkey(state, held) => {
                    bind(state, &challenge).map(|state| Asserting::Passkey(state, held))
                }
                Asserting::Key(state, held) => {
                    bind(state, &challenge).map(|state| Asserting::Key(state, held))
                }
            }
            .map_err(|e| CallError::new(format!("{CALL}: {e}")))?;
            options.public_key.challenge = challenge;
            Some(Bound {
                binding: binding.to_string(),
                nonce,
            })
        }
    };
    let options = serde_json::to_string(&options).expect("options are plain data");
    c.begun(CALL, options, Pending::Assert(state, bound))
}

fn assert_finish(c: &WebauthnConnector, args: Option<&rmpv::Value>) -> CallResult {
    const CALL: &str = "webauthn/assert_finish";
    let response: PublicKeyCredential = json_arg(args, CALL, "response")?;
    let Some(Pending::Assert(state, bound)) = c.take(args, CALL)? else {
        return invalid("challenge");
    };
    if let Some(given) = field(args, "binding") {
        if bound.as_ref().map(|b| b.binding.as_str()) != as_text(given) {
            return invalid("binding");
        }
    }
    let finished = match &state {
        Asserting::Passkey(state, _) => c.webauthn.finish_passkey_authentication(&response, state),
        Asserting::Key(state, _) => c
            .webauthn
            .finish_securitykey_authentication(&response, state),
    };
    let result: AuthenticationResult = match finished {
        Ok(result) => result,
        Err(e) => return invalid(e),
    };
    let mut answer = vec![
        ("valid", true.into()),
        ("credential_id", credential_id(result.cred_id())),
        ("counter", result.counter().into()),
        ("user_verified", result.user_verified().into()),
    ];
    // The evidence: the bytes that were verified, as the page sent them.
    let raw = &response.response;
    answer.push((
        "authenticator_data",
        B64URL.encode(&raw.authenticator_data).into(),
    ));
    answer.push((
        "client_data_json",
        B64URL.encode(&raw.client_data_json).into(),
    ));
    answer.push(("signature", B64URL.encode(&raw.signature).into()));
    if let Some(bound) = &bound {
        answer.push(("nonce", B64URL.encode(&bound.nonce).into()));
    }
    // The stored credential, again, when this assertion changed it.
    match state {
        Asserting::Passkey(_, held) => {
            for mut passkey in held {
                if passkey.update_credential(&result) == Some(true) {
                    answer.push(("credential", credential_text(&passkey)));
                }
            }
        }
        Asserting::Key(_, held) => {
            for mut key in held {
                if key.update_credential(&result) == Some(true) {
                    answer.push(("credential", credential_text(&key)));
                }
            }
        }
    }
    Ok(map(answer))
}

#[async_trait::async_trait]
impl Connector for WebauthnConnector {
    fn scope_type(&self) -> Box<dyn ScopeType> {
        Box::new(RelyingParty)
    }

    async fn call(
        &self,
        call: &str,
        args: Option<rmpv::Value>,
        _scope: Option<&Scope>,
    ) -> CallResult {
        match CALLS.iter().find(|(name, _)| *name == call) {
            Some((_, answer)) => answer(self, args.as_ref()),
            None => Err(CallError::new(format!(
                "the webauthn plugin has no call '{call}'"
            ))),
        }
    }
}
