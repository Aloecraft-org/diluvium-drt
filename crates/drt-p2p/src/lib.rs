//! `drt p2p` and what carries it, out of the `drt` crate: the WebSocket
//! bridge, the tunnel legs, and the p2p roles.
//!
//! ## surface block
//!
//! - Entry points: [`p2p::Verb`] and [`p2p::verb`], `drt p2p`;
//!   [`tunnel::Verb`] and [`tunnel::verb`], `drt tunnel`;
//!   [`bridge::service`] and [`tunnel::service`], the two blocks `drt
//!   start` serves; [`embedder::install`], which the embedding program
//!   calls once so that a served REPL and `--match` have a runtime.
//! - Configurable values: none of this file's own.
//! - Fan-out, one module per cargo feature of the same name, each implying
//!   the one before it because it is built on it:
//!   - [`bridge`]: WebSockets in, one target out.
//!   - [`tunnel`]: stdio, a local port or a parked leg, spliced to a
//!     WebSocket.
//!   - [`p2p`]: the five roles, and [`embedder`], the one seam to the
//!     runtime.
//!
//! # Why a crate, and why these three together
//!
//! They are one knot: `tunnel` splices with `bridge`'s pump and runs as
//! `drt p2p`; a `bridge` block whose target is a peer opens it with p2p's
//! caller; p2p rides `tunnel`'s legs for `--relay` and `--park`. Nothing
//! else in `drt` is inside the knot, and the knot needs only three things
//! of `drt` ([`embedder`]), so it comes out whole.

#[cfg(feature = "bridge")]
pub mod bridge;
/// What the p2p roles ask of the runtime they are part of.
#[cfg(feature = "p2p")]
pub mod embedder;
#[cfg(feature = "p2p")]
pub mod p2p;
#[cfg(feature = "tunnel")]
pub mod tunnel;
