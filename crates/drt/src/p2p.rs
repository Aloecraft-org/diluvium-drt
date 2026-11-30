//! `drt p2p` as this binary carries it: `drt-p2p`'s verb, with this
//! runtime behind the three things it cannot do alone.
//!
//! ## surface block
//!
//! - Entry points: everything `drt_p2p::p2p` has, re-exported at the paths
//!   it had here; [`run`] and [`verb`], the two that name this runtime
//!   first; [`install`], which names it and which `tunnel` and `bridge`
//!   call too; [`matchmaker`], `--match`, which stays here because it runs
//!   a deployment.
//! - Configurable values: none.
//! - Fan-out: [`Runtime`], this crate's `drt_p2p::embedder::Embedder`: the
//!   REPL a peer serves is `sshd`'s, the ceiling is `config`'s, the live
//!   directory is `drt_root`'s, and `--match` is [`matchmaker::run`].

use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use drt_caps::Grant;
use drt_config::RootConfig;
use drt_p2p::embedder::{Embedder, Keys};

pub use drt_p2p::p2p::*;

pub mod matchmaker;

/// Name this runtime as the one `drt-p2p` asks. Cheap and idempotent, so
/// every entry point that might reach a served REPL calls it first.
pub fn install() {
    drt_p2p::embedder::install(&Runtime);
}

/// [`drt_p2p::p2p::run`], with this runtime behind it.
pub fn run(args: &Args, config: &RootConfig) -> Result<u8, String> {
    install();
    drt_p2p::p2p::run(args, config)
}

/// [`drt_p2p::p2p::verb`], with this runtime behind it.
pub fn verb(verb: &Verb, config: &RootConfig) -> std::process::ExitCode {
    install();
    drt_p2p::p2p::verb(verb, config)
}

// depth: the runtime, as `drt-p2p` asks it

/// This crate, as the runtime a p2p role is part of.
struct Runtime;

impl Embedder for Runtime {
    fn ceiling(&self, config: &RootConfig) -> Vec<Grant> {
        crate::config::ceiling(config)
    }

    fn cap_names(&self, grants: &[Grant]) -> Vec<String> {
        crate::webrtc::cap_names(grants)
    }

    fn keys(
        &self,
        config: &RootConfig,
        authorized_keys: Option<&Path>,
    ) -> Result<Box<dyn Keys>, String> {
        Ok(Box::new(crate::sshd::Keys::from_sources(
            config,
            authorized_keys,
        )?))
    }

    fn ssh_session(&self, shell: drt_sshd::Shell, grants: Vec<Grant>, config: Arc<RootConfig>) {
        crate::sshd::session(shell, grants, config)
    }

    fn raw_session(
        &self,
        io: Pin<Box<dyn drt_rtc::host::Duplex>>,
        window: drt_rtc::Window,
        grants: Vec<Grant>,
        config: Arc<RootConfig>,
    ) {
        crate::sshd::raw_session(io, window, grants, config)
    }

    fn live_dir(&self, cwd: &Path) -> Option<PathBuf> {
        Some(crate::drt_root::discover(cwd, None)?.live())
    }

    fn run_match(&self, role: &MatchRole, config: &RootConfig) -> Result<(), String> {
        matchmaker::run(role, config)
    }
}

impl Keys for crate::sshd::Keys {
    fn len(&self) -> usize {
        crate::sshd::Keys::len(self)
    }

    fn authorized(&self) -> drt_sshd::Authorized {
        crate::sshd::Keys::authorized(self)
    }

    fn grants(&self, key: &drt_sshd::PublicKey) -> Option<Vec<Grant>> {
        crate::sshd::Keys::grants(self, key)
    }
}
