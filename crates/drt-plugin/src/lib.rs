//! The plugin channel: new host functionality without a new binary.
//!
//! # Surface
//!
//! Entry points:
//! - [`manifest`] — what a plugin declares about itself, read before
//!   anything starts: its family, its transport, its scope, its limits.
//! - [`frame`] — the wire: length-prefixed msgpack, request and reply.
//! - [`channel`] — the byte stream under it, and its test double.
//! - [`session`] — many calls over one stream, polled and never blocking.
//! - [`connector`] — a plugin behind the `Connector` trait, which is the
//!   point of all of it: a guest cannot tell a plugin from a builtin.
//! - [`plugin`] — the other end: what a plugin's own `main` calls to
//!   obtain the stream and answer calls. Native only, as the transports
//!   that start a program are.
//! - [`served`] — a [`Connector`](drt_connector::Connector) served as a
//!   plugin, so a family is written once and where it runs is packaging.
//! - [`process`] — the unix transport: fork, exec, and keep fd 3. A
//!   platform-bound module, `cfg(unix)`.
//! - [`tcp`] — the dialed transport: `process` minus the fork
//!   (`doc/Plan-0.7.0.md` §8). Native and wasi, where `std::net` is.
//! - [`spawn`] — the native default (`doc/Plugins.md` §4.1): DRT starts
//!   the plugin and the plugin dials back, so DRT owns the lifetime the
//!   way `process` does and inherits nothing, the way Windows requires.
//!
//! Configurable values: each module's own, named in its surface block.
//!
//! Fan-out: the transports — `socketpair` (`process`) and `tcp` here,
//! `spawn` natively, a Worker or a WebSocket in a page. They
//! differ only in how the byte stream is *obtained*; the frames on it are
//! identical, which is the claim that makes one plugin run everywhere.
//!
//! # What this crate is
//!
//! `doc/Plugins.md` §1: the plugin channel is a connector *backing* behind
//! the existing `Connector` trait, not a second
//! protocol. A plugin is a subprocess speaking msgpack frames, and every
//! guarantee a built-in connector carries — capability gating, token echo,
//! the answered-always rule, replay — belongs to the dispatcher and is
//! inherited rather than reimplemented. A guest cannot tell the two apart,
//! and that is the acceptance test, not an aspiration.
//!
//! **Target-neutral on purpose.** No process spawning, no sockets and no
//! `tokio` in this crate's root: platform code lives in leaf `Channel`
//! impls so the same frames and the same state machine run in a page,
//! where there are no threads at all.

pub mod channel;
/// A plugin behind the `Connector` trait, so a guest cannot tell.
///
/// Native only: every transport that starts a program is, and the two
/// that do not are not yet reachable from a deployment.
#[cfg(any(unix, windows))]
pub mod connector;
pub mod frame;
/// The plugin beside `drt`, for a wiring that names no manifest.
///
/// Native only, for `spawn`'s reason: it starts a program.
#[cfg(any(unix, windows))]
pub mod installed;
pub mod manifest;
/// The plugin's side: obtain the stream the host offered, answer calls.
///
/// Native only, for `spawn`'s reason: both ways in are a started program's.
#[cfg(any(unix, windows))]
pub mod plugin;
#[cfg(unix)]
pub mod process;
/// A connector behind the frames: the plugin's side, for a plugin that
/// is written as a `Connector`.
///
/// Native only, as [`plugin`] is: it answers each call on a thread.
#[cfg(any(unix, windows))]
pub mod served;
pub mod session;
/// DRT starts the plugin; the plugin dials back over loopback.
///
/// Native only, both halves of it: starting a process needs
/// `drt_platform::process::Tree`, which neither wasm target has.
#[cfg(any(unix, windows))]
pub mod spawn;
#[cfg(any(unix, windows, target_os = "wasi"))]
pub mod tcp;
