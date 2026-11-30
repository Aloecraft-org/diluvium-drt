//! The DRT runtime, as a library. The `drt` binary is a thin CLI over
//! this; keeping the flow here is what lets it be tested end to end.

/// Everything before a deployment's first step: find the root, resolve, gate
/// on consent, wire. The one place drt-config, drt_root and the gate meet.
pub mod boot;
/// The command surface, parsed and assembled once for every host.
pub mod cli;
pub mod config;
/// The builtin connector families as one table, and the wiring of a root
/// config against it: what every verb and every host gets its registry from.
pub mod connectors;
/// Start-time consent: print the ceiling, honour `-y` and
/// `--accept-changes`, write the entry, refuse by name when there is nobody
/// to ask. `drt_config::consent` is the format; this is the gate.
pub mod consent_gate;
pub mod control;
/// `deploy`, `rm` and `commit`: dlua_dir or init/ into live/, and live/ back
/// into init/ with an envelope. Nothing loads out of anywhere but live/.
pub mod deploy;
/// The drive loop as a state machine: what `run`, `repl` and the browser
/// tier drive an instance with (doc/Wasm.md D6).
pub mod drive;
/// A root on disk: discovery, the layout, and the IO that fills
/// `drt-config`'s resolver inputs. Named for `.drt_root/` rather than
/// `root`, because `roots` here is PEM trust anchors.
pub mod drt_root;
/// The grants desk: where `request_grant` lands and where a signed decision
/// is read back. Files only -- it knows nothing of portals.
pub mod gsr;
/// `drt key new` and `drt key sign`: the cryptography, without dollup. What
/// makes "a human with a text editor" a real approval path rather than a
/// theoretical one.
pub mod key;
#[cfg(feature = "listen")]
pub mod listen;
/// `require` for a sealed guest: modules resolved by the host before the
/// program runs, looked up by the guest, and never a file the guest opens.
pub mod modules;
pub mod repl;
pub mod run;
pub mod runtime;
/// The config blocks `drt start` runs beside the program, as one table.
pub mod services;
pub mod start;
/// Programs this binary carries, reached as `stdlib:<name>`. They run with no
/// root, no cache and no dollup, which is the whole reason they exist.
pub mod stdlib;
/// One installed filesystem and one lock, shared by every test here that
/// needs a root without a disk. `install` is process-wide, so a per-module
/// lock is not one.
#[cfg(test)]
mod testfs;
// The REPL over SSH: `drt start`'s `ssh` listener (SPEC.md §9).
#[cfg(feature = "sshd")]
pub mod sshd;
// `drt ssh` and the REPL's `:ssh`: an interactive shell on another host.
#[cfg(feature = "connector-ssh")]
pub mod ssh;
// `drt ldap` and the one wiring per process of an ldap scope.
#[cfg(feature = "connector-ldap")]
pub mod ldap;
// The one resolution per process of an xmpp scope's password.
#[cfg(feature = "connector-xmpp")]
pub mod xmpp;
// `drt p2p`: one verb for peer-to-peer sessions (doc/P2P.md). `drt-p2p`'s,
// with this crate as the runtime behind it, and `--match`, which runs a
// deployment and so stays here.
#[cfg(feature = "p2p")]
pub mod p2p;
// `drt kv`: the signalling server's kv store (doc/DRT-Signalling.md §10).
#[cfg(feature = "p2p")]
pub mod kv;
// The WebRTC host inside `drt start` (doc/BrowserAccess.md).
/// The verbs a profile may leave out as one table, and the clap glue that
/// makes each row an ordinary subcommand.
pub mod verbs;
#[cfg(feature = "webrtc")]
pub mod webrtc;

// The network services and their verbs live in `drt-net`, and the terminal
// prompt in `drt-platform`. They keep the paths they had here, so
// `services::SERVICES`, `verbs::VERBS`, the modules that call them and the
// tests under `tests/` name them as before.

/// `drt netcheck`: the NAT diagnostic. The verdict table is pure and
/// always compiled; the measurements that need STUN are behind `stun`.
pub use drt_net::netcheck;
/// The reflect fetch `drt netcheck --reflect` uses.
#[cfg(feature = "netcheck")]
pub use drt_net::reflect;
#[cfg(feature = "relay")]
pub use drt_net::relay;
/// PEM trust anchors named with `--extra-root`, shared by every verb that
/// dials TLS from a flag. Behind each feature that has one, because all
/// three carry the TLS stack it needs.
#[cfg(any(feature = "tunnel", feature = "netcheck", feature = "p2p"))]
pub use drt_net::roots;
#[cfg(feature = "stun")]
pub use drt_net::stun;
#[cfg(feature = "turn")]
pub use drt_net::turn;
#[cfg(feature = "wireguard")]
pub use drt_net::userspace;
#[cfg(feature = "wireguard")]
pub use drt_net::wireguard;
/// The terminal a `{"prompt": ..}` secret is read from, and the refusal
/// when there is none.
pub use drt_platform::prompt;

// `bridge` and `tunnel` live in `drt-p2p` with the p2p roles they are
// knotted to. Each keeps its path here. The functions written out below
// are the ones that can run as `drt p2p`, so they name this runtime first
// (`p2p::install`); a build without `p2p` has nothing to name.

/// The `bridge` block: websockify's job, WebSockets in, one target out.
#[cfg(feature = "bridge")]
pub mod bridge {
    pub use drt_p2p::bridge::*;

    /// [`drt_p2p::bridge::service`], the `bridge` block under `drt start`.
    /// A bridge whose target is a peer opens it as `drt p2p` would.
    pub fn service(
        config: &drt_config::RootConfig,
    ) -> Result<Option<Box<dyn crate::services::Service>>, String> {
        #[cfg(feature = "p2p")]
        crate::p2p::install();
        drt_p2p::bridge::service(config)
    }
}

/// `drt tunnel`, and the `tunnel` block.
#[cfg(feature = "tunnel")]
pub mod tunnel {
    pub use drt_p2p::tunnel::*;

    /// [`drt_p2p::tunnel::verb`]. Every mode of `drt tunnel` with a `drt
    /// p2p` form runs as that.
    pub fn verb(args: &Verb, config: &drt_config::RootConfig) -> std::process::ExitCode {
        #[cfg(feature = "p2p")]
        crate::p2p::install();
        drt_p2p::tunnel::verb(args, config)
    }

    /// [`drt_p2p::tunnel::service`], the `tunnel` block under `drt start`.
    pub fn service(
        config: &drt_config::RootConfig,
    ) -> Result<Option<Box<dyn crate::services::Service>>, String> {
        #[cfg(feature = "p2p")]
        crate::p2p::install();
        drt_p2p::tunnel::service(config)
    }
}
