//! The nats family as a plugin: `drt-connector-nats`, in a process of its
//! own. No `drt` build carries the family, so this is how a program gets
//! it.
//!
//! ## surface block
//!
//! - Entry points: [`run`], the program's whole `main`; [`wire`], the
//!   connector for a scope, which is what `run` serves.
//! - Configurable values: [`ABOUT`], what the plugin's manifest says;
//!   [`SCOPE_FIELD`], how a refusal names the scope's place in a config.
//! - Fan-out: none here. The calls are the connector's
//!   (`drt_connector_nats`), and this crate repeats none of them.
//!
//! # Using it
//!
//! ```sh
//! drt-plugin-nats --manifest > nats.plugin.json
//! ```
//!
//! ```json
//! { "plugins": { "nats": { "manifest": "nats.plugin.json",
//!                          "scope": { "url": "nats://127.0.0.1:4222",
//!                                     "token": { "file": "nats.token" },
//!                                     "publish": ["orders.*"],
//!                                     "subscribe": ["orders.>"] } } } }
//! ```
//!
//! A program then calls `nats/connect`, `publish`, `subscribe`,
//! `unsubscribe`, `request`, `recv` and `close`; `drt_connector_nats`
//! says what each takes and answers.
//!
//! # What being a plugin means here
//!
//! - **Which builds take it.** Any `drt` with the plugin channel: `full`,
//!   or another build with the `plugins` feature added.
//! - **One process per node.** The manifest is node-scoped, so each node
//!   that calls `nats` gets its own process and its own connections, and
//!   the process goes when the node does.
//! - **The secret is resolved here, and there is no terminal.** A
//!   `{"prompt": ..}` token or password is refused: a plugin has nobody to
//!   ask. `{"file": ..}`, `{"env": ..}` and a literal are read by this
//!   process, which inherits `drt`'s environment and working directory.
//! - **`wake` and `vital` need a deployment.** They are pushes, and `drt
//!   start` delivers pushes; `drt run` delivers no connector's.

use std::io;
use std::sync::Arc;

use drt_caps::Scope;
use drt_config::secret::Echo;
use drt_connector::Connector;
use drt_connector_nats::NatsConnector;
use drt_plugin::plugin::About;

/// What this plugin's manifest says: it answers `nats`, takes the scope
/// its deployment wrote, and says things unprompted (`wake`, `vital`).
pub const ABOUT: About = About {
    family: "nats",
    takes_scope: true,
    pushes: true,
};

/// The scope's place in a config, for a refusal to name a line under.
pub const SCOPE_FIELD: &str = "plugins.nats.scope";

/// Be the plugin: print the manifest when asked to, and otherwise serve
/// the connector until `drt` closes the stream.
pub fn run() -> io::Result<()> {
    drt_plugin::served::run(&ABOUT, wire)
}

/// The connector for `scope`, with its secret resolved once, now.
pub fn wire(scope: Option<&Scope>) -> Result<Arc<dyn Connector>, String> {
    Ok(Arc::new(NatsConnector::wired(
        scope,
        SCOPE_FIELD,
        &no_terminal,
    )?))
}

/// What a `{"prompt": ..}` secret is answered with here.
fn no_terminal(_prompt: &str, _echo: Echo) -> Result<String, String> {
    Err(format!(
        "a secret under {SCOPE_FIELD} asks to be typed, and a plugin has no terminal to ask at; \
         give it as a file or an environment variable"
    ))
}
