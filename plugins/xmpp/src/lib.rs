//! The xmpp family as a plugin: `drt-connector-xmpp`, in a process of its
//! own, for a `drt` that was built without it.
//!
//! ## surface block
//!
//! - Entry points: [`run`], the program's whole `main`; [`wire`], the
//!   connector for a scope, which is what `run` serves.
//! - Configurable values: [`ABOUT`], what the plugin's manifest says;
//!   [`PASSWORD_FIELD`], how a refusal names the password's line.
//! - Fan-out: none here. The calls are the connector's
//!   (`drt_connector_xmpp`), and this crate repeats none of them.
//!
//! # Using it
//!
//! ```sh
//! drt-plugin-xmpp --manifest > xmpp.plugin.json
//! ```
//!
//! ```json
//! { "plugins": { "xmpp": { "manifest": "xmpp.plugin.json",
//!                          "scope": { "jid": "bot@example.org",
//!                                     "password": { "file": "bot.pw" },
//!                                     "allow": ["@example.org"] } } } }
//! ```
//!
//! The scope is the one `connectors.xmpp.scope` takes in a build that
//! carries the family, and a program calls `xmpp/connect`, `send`,
//! `presence`, `recv` and `close` exactly as it does there.
//!
//! # What is different from the builtin
//!
//! - **Which builds take it.** A `drt` that carries `xmpp` refuses a
//!   plugin for it by name. This is for a build without the family, which
//!   today is `slim` with the `plugins` feature added.
//! - **One process per node.** The manifest is node-scoped, so each node
//!   that calls `xmpp` gets its own process and its own sessions, and the
//!   process goes when the node does.
//! - **The password is resolved here, and there is no terminal.** A
//!   `{"prompt": ..}` password is refused: a plugin has nobody to ask.
//!   `{"file": ..}`, `{"env": ..}` and a literal work as they do in `drt`,
//!   read by this process, which inherits `drt`'s environment and working
//!   directory.
//! - **`wake` and `vital` need a deployment.** They are pushes, and `drt
//!   start` delivers pushes; `drt run` delivers no connector's.

use std::io;
use std::sync::Arc;

use drt_caps::Scope;
use drt_config::secret::Echo;
use drt_connector::Connector;
use drt_connector_xmpp::{XmppConnector, XmppScope};
use drt_plugin::plugin::About;

/// What this plugin's manifest says: it answers `xmpp`, takes the scope
/// its deployment wrote, and says things unprompted (`wake`, `vital`).
pub const ABOUT: About = About {
    family: "xmpp",
    takes_scope: true,
    pushes: true,
};

/// The password's line in a config, for a refusal to name.
pub const PASSWORD_FIELD: &str = "plugins.xmpp.scope.password";

/// Be the plugin: print the manifest when asked to, and otherwise serve
/// the connector until `drt` closes the stream.
pub fn run() -> io::Result<()> {
    drt_plugin::served::run(&ABOUT, wire)
}

/// The connector for `scope`, with its password resolved once, now. The
/// same two steps `drt` takes for the builtin's row.
pub fn wire(scope: Option<&Scope>) -> Result<Arc<dyn Connector>, String> {
    let password = XmppScope::parse(scope)?
        .password
        .resolve(PASSWORD_FIELD, &no_terminal)?;
    Ok(Arc::new(XmppConnector::with_password(password)))
}

/// What a `{"prompt": ..}` password is answered with here.
fn no_terminal(_prompt: &str, _echo: Echo) -> Result<String, String> {
    Err(format!(
        "{PASSWORD_FIELD} asks to be typed, and a plugin has no terminal to ask at; \
         give it as a file or an environment variable"
    ))
}
