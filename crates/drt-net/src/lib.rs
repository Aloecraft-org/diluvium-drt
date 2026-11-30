//! The network services `drt` serves and diagnoses with, out of the `drt`
//! crate: each module is one block of a root config and, where it has one,
//! the verb beside it.
//!
//! ## surface block
//!
//! - Entry points: [`Service`], what a running block is to `drt start`'s
//!   drive loop, and in each module a `service` function that starts the
//!   block from a root config and, for a verb, its `Verb` arguments and the
//!   `verb` function that runs them. `drt` names them in two tables,
//!   `services::SERVICES` and `verbs::VERBS`; nothing here knows about
//!   either.
//! - Configurable values: none of this file's own.
//! - Fan-out, one module per cargo feature of the same name:
//!   - [`netcheck`]: the NAT diagnostic. The verdict table is pure and
//!     always compiled; the measurements need `stun`, and the verb and the
//!     reflect fetch ([`reflect`]) need `netcheck`.
//!   - [`stun`]: the STUN binding server.
//!   - [`turn`]: the TURN relay.
//!   - [`relay`]: the rendezvous relay.
//!   - [`wireguard`] and [`userspace`]: a WireGuard peer in the process and
//!     the TCP/IP stack its userspace mode runs.
//!   - [`roots`] (feature `roots`, which `netcheck` implies): PEM trust
//!     anchors named with `--extra-root`.
//!
//! # Why a crate
//!
//! These were a quarter of `crates/drt`, and none of them needs anything
//! the rest of it has: no swarm, no connector, no command line beyond its
//! own flags. What tied them to it was the [`Service`] trait, which lived
//! beside the table of blocks, and a terminal prompt, which is now
//! `drt_platform::prompt`. With those two out of the way the dependency
//! runs one way, `drt` on this crate, and a change to the WireGuard device
//! no longer rebuilds the REPL.

pub mod service;
pub use service::Service;

/// `drt netcheck`: the NAT diagnostic. The verdict table is pure and
/// always compiled; the measurements that need STUN are behind `stun`.
pub mod netcheck;
/// The reflect fetch `drt netcheck --reflect` uses. Behind `netcheck`
/// because it is the half that links a TLS stack.
#[cfg(feature = "netcheck")]
pub mod reflect;
#[cfg(feature = "relay")]
pub mod relay;
/// PEM trust anchors named with `--extra-root`, shared by every verb that
/// dials TLS from a flag.
#[cfg(feature = "roots")]
pub mod roots;
#[cfg(feature = "stun")]
pub mod stun;
#[cfg(feature = "turn")]
pub mod turn;
#[cfg(feature = "wireguard")]
pub mod userspace;
#[cfg(feature = "wireguard")]
pub mod wireguard;
