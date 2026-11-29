//! The one resolution per process of an xmpp scope's password.
//!
//! ## surface block
//!
//! - Entry point: [`password`], which `cli::wire_connectors` calls for each
//!   registry it wires `xmpp` into.
//! - Configurable values: none here; the scope is `connectors.xmpp`.
//! - Fan-out: none.
//!
//! Once, for ldap's reason: `sshd` and the matchmaker wire a registry per
//! session, and a `{"prompt": ..}` password asked per session would be a
//! prompt nobody sees. Only the password is shared: each registry gets its
//! own connector, so one registry's sessions are never another's handles.

use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

use drt_connector_xmpp::XmppScope;

/// The password for this scope, resolved the first time it is asked for.
/// Keyed by the scope as written, so a second, different scope is its own.
pub fn password(scope: Option<&drt_caps::Scope>) -> Result<String, String> {
    static RESOLVED: OnceLock<Mutex<BTreeMap<String, String>>> = OnceLock::new();
    let key = scope
        .map(|s| serde_json::to_string(&s.0).unwrap_or_default())
        .unwrap_or_default();
    let mut resolved = RESOLVED.get_or_init(Default::default).lock().unwrap();
    if let Some(p) = resolved.get(&key) {
        return Ok(p.clone());
    }
    let parsed = XmppScope::parse(scope)?;
    let p = parsed
        .password
        .resolve("connectors.xmpp.scope.password", &crate::prompt::terminal)?;
    resolved.insert(key, p.clone());
    Ok(p)
}
