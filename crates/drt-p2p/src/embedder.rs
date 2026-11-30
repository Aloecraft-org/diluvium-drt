//! What `drt p2p` needs from the runtime it is part of, as one trait.
//!
//! ## surface block
//!
//! - Entry points: [`Embedder`], what the runtime answers; [`Keys`], who
//!   may sign in to a served REPL and with what; [`install`], called once
//!   by the program that embeds this crate (`drt` does it before any p2p
//!   entry point runs); [`get`], what the code here asks through.
//! - Configurable values: none.
//! - Fan-out: [`Embedder`]'s implementations. `drt`'s is the real one
//!   (`crates/drt/src/p2p.rs`). [`Nobody`] is what [`get`] answers
//!   until one is installed: it holds nothing and serves no REPL.
//!
//! # Why a seam, and why this one
//!
//! Almost everything `drt p2p` does is transport: dial, park, listen,
//! splice. Three things are not. A peer with no `--forward` serves this
//! machine's REPL, which is the whole runtime; `--match` runs a deployment
//! of the signalling program; and a listening peer writes its record under
//! the project's `.drt_root/live`. Those need the swarm, the connectors and
//! the root on disk, and a crate that carried them would be `drt` again.
//! So they are asked for here and answered there.
//!
//! Installed once per process rather than passed down every call: the
//! roles reach the REPL from four places (listen, park, a `bridge` block
//! whose target is a peer, and `drt tunnel` run as `drt p2p`), and a
//! parameter threaded through all four would be on every signature between
//! them. `drt_platform::fs::host` is the same shape for the same reason.

use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, OnceLock};

use drt_caps::Grant;
use drt_config::RootConfig;
use drt_sshd::{Authorized, PublicKey, Shell};

use crate::p2p::MatchRole;

/// The runtime this crate is part of.
pub trait Embedder: Send + Sync {
    /// What the deployment holds: the grants a REPL session with no key of
    /// its own is given.
    fn ceiling(&self, config: &RootConfig) -> Vec<Grant>;

    /// The grants of a set, by name: what `granted` on `control` says a
    /// session holds (`doc/P2P.md` §7.2).
    fn cap_names(&self, grants: &[Grant]) -> Vec<String>;

    /// Who may sign in to the REPL over ssh: the deployment's principals,
    /// then `authorized_keys` (the usual file when none is named).
    fn keys(
        &self,
        config: &RootConfig,
        authorized_keys: Option<&Path>,
    ) -> Result<Box<dyn Keys>, String>;

    /// Run a REPL on an SSH shell that has signed in, holding `grants`.
    /// Returns at once; the session lives on threads of its own.
    fn ssh_session(&self, shell: Shell, grants: Vec<Grant>, config: Arc<RootConfig>);

    /// Run a REPL on a raw stream: the PTY's bytes on the stream itself,
    /// the window from `control`.
    fn raw_session(
        &self,
        io: Pin<Box<dyn drt_rtc::host::Duplex>>,
        window: drt_rtc::Window,
        grants: Vec<Grant>,
        config: Arc<RootConfig>,
    );

    /// `.drt_root/live` of the project `cwd` is in, when it is in one.
    fn live_dir(&self, cwd: &Path) -> Option<PathBuf>;

    /// `--match`: run the signalling server. Returns when it ends.
    fn run_match(&self, role: &MatchRole, config: &RootConfig) -> Result<(), String>;

    /// The names a REPL behind this host holds: the ceiling's.
    fn caps_of(&self, config: &RootConfig) -> Vec<String> {
        self.cap_names(&self.ceiling(config))
    }
}

/// Who may sign in to a served REPL, and what each key holds once it has.
pub trait Keys: Send + Sync {
    /// How many keys are admitted.
    fn len(&self) -> usize;
    /// No key is admitted at all.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// The keys, as the SSH server checks a login against them.
    fn authorized(&self) -> Authorized;
    /// What `key` holds, or `None` when it is not one of them.
    fn grants(&self, key: &PublicKey) -> Option<Vec<Grant>>;
}

static EMBEDDER: OnceLock<&'static dyn Embedder> = OnceLock::new();

/// Name the runtime. The first call wins and the rest do nothing, so every
/// entry point of the embedding program may call it without asking whether
/// another already has.
pub fn install(embedder: &'static dyn Embedder) {
    let _ = EMBEDDER.set(embedder);
}

/// The runtime, or [`Nobody`] when none was installed.
pub fn get() -> &'static dyn Embedder {
    EMBEDDER.get().copied().unwrap_or(&Nobody)
}

// depth: the embedder a program that installed none has

/// No runtime: a program that links this crate for its transport alone.
/// It holds nothing, admits nobody, and refuses the two roles that need a
/// runtime by saying so.
pub struct Nobody;

/// What [`Nobody`] says to a role that needs the runtime.
const NO_RUNTIME: &str = "this program carries drt's p2p transport without the drt runtime";

impl Embedder for Nobody {
    fn ceiling(&self, _config: &RootConfig) -> Vec<Grant> {
        Vec::new()
    }

    fn cap_names(&self, _grants: &[Grant]) -> Vec<String> {
        Vec::new()
    }

    fn keys(
        &self,
        _config: &RootConfig,
        _authorized_keys: Option<&Path>,
    ) -> Result<Box<dyn Keys>, String> {
        Err(format!("{NO_RUNTIME}, so it has no REPL to serve"))
    }

    fn ssh_session(&self, shell: Shell, _grants: Vec<Grant>, _config: Arc<RootConfig>) {
        drop(shell);
    }

    fn raw_session(
        &self,
        io: Pin<Box<dyn drt_rtc::host::Duplex>>,
        _window: drt_rtc::Window,
        _grants: Vec<Grant>,
        _config: Arc<RootConfig>,
    ) {
        drop(io);
    }

    fn live_dir(&self, _cwd: &Path) -> Option<PathBuf> {
        None
    }

    fn run_match(&self, _role: &MatchRole, _config: &RootConfig) -> Result<(), String> {
        Err(format!(
            "{NO_RUNTIME}, so it cannot run the signalling server"
        ))
    }
}
