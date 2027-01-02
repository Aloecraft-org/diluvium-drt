//! The command surface: `run | start | repl | ps` (SPEC.md §13a settles it
//! — one process per deployment, client commands reaching a running one
//! over its control endpoint, no daemon and no registry).
//!
//! In the library rather than in `main.rs` so that every host parses the
//! same command line: the binary's `main` is one call into [`main`], and a
//! page's terminal parses `drt run app.dlua` with the same [`Cli`], gets
//! the same `--help` and the same argument errors, and assembles the same
//! config and dispatcher with [`assemble`] (doc/Wasm.md D3, §5). What a
//! page cannot share is the *loop* — it may not sleep — so the verbs are
//! driven there through `drive::Solo`, `repl::Repl` and
//! `start::DeployDriver`, and [`main`] here is the native loop over the
//! same three.
//!
//! `run` is real: one program, driven to completion with the hostcall pump
//! (see `run.rs`). `start` is real: the deployment — root program plus its
//! swarm — foreground, with park timeouts honoured on the host clock (see
//! `start.rs`). `ps` is an honest stub until the control endpoint exists.
//! The verbs a profile may leave out (`wg`, `ssh`, `ldap`, `p2p`, `kv`,
//! `tunnel`, `netcheck`) are rows of `verbs::VERBS`, each declared and run
//! in the module it is about, and reach [`Command`] as its `Verb` variant.
//! `connectors.rs` is where a profile's feature gates meet the root
//! config, once, for every subcommand; [`assemble_with`] is [`assemble`]
//! with backings a host hands in ([`Supplied`]), which is how a page's
//! JavaScript connectors are wired.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use crate::connectors::{local_defaults, supplied_defaults, wire_connectors_with, Supplied};
use crate::{config, repl, run, start};
use drt_config::RootConfig;

/// The named profiles, as the exact feature sets `Cargo.toml` declares
/// them, so `buildinfo` names a build by what it *is*. A binary matching
/// none of these is `custom`, which is more useful than calling it
/// whichever named profile it resembles: a package declaring
/// `requires.connectors` is admitted by name, never by resemblance.
///
/// Sorted, because the comparison is against a sorted list of what this
/// binary was compiled with. Adding a feature to a profile means adding it
/// here too, and `profile_matches_its_manifest` in `tests/cli.rs` is what
/// notices when someone forgets.
const PROFILE_SLIM: &[&str] = &[
    "cli",
    "connector-aloecrypt",
    "connector-crypto",
    "connector-fs",
    "connector-time",
    "listen",
];
const PROFILE_WASI: &[&str] = &[
    "aloelite",
    "connector-aloecrypt",
    "connector-crypto",
    "connector-fs",
    "connector-sql",
    "connector-time",
    "listen",
];
const PROFILE_WEB: &[&str] = &[
    "cli",
    "connector-aloecrypt",
    "connector-crypto",
    "connector-fs",
    "connector-time",
    "numeric",
];
const PROFILE_FULL: &[&str] = &[
    "aloelite",
    "bridge",
    "cli",
    "connector-aloecrypt",
    "connector-crypto",
    "connector-data",
    "connector-exec",
    "connector-fs",
    "connector-kv",
    "connector-ldap",
    "connector-net",
    "connector-rest",
    "connector-socket",
    "connector-sql",
    "connector-ssh",
    "connector-ssmtp",
    "connector-time",
    "connector-ws",
    "connector-xmpp",
    "listen",
    "netcheck",
    "numeric",
    "p2p",
    "plugins",
    "relay",
    "runtime",
    "sshd",
    "stun",
    "tunnel",
    "turn",
    "turn-client",
    "webrtc",
    "wireguard",
];

/// Which diluvium is inside, as something two builds can be *ordered* by.
/// The revision beside it is exact but unordered -- two revisions cannot be
/// asked which is newer -- and that is the whole job of this field.
///
/// **It used to be the N in `5.5.1_buildN`, and that scheme is gone.**
/// Through build14 diluvium's version was Lua's, with a build counter
/// welded on for everything diluvium itself had to say; `0.15.0` is where
/// it took its own number, and the fourteen builds became fourteen minors.
/// A semantic version orders at least as well as a counter did and says
/// more, so the counter is retired rather than carried. `build14` was the
/// last of them and keeps its name upstream; nothing rewrites it.
///
/// A consumer reading the old `diluvium_build` key off this binary now
/// finds nothing, which is the right failure: the alternative was printing
/// `14` for a build that is not build 14.
///
/// Hard-coded, because the core still does not say: 0.17.4 answers
/// `dv_features()` -- which is why `features` is now read off the core --
/// but has no `dv_version()`, and its `dv_build()` returns a constant that
/// upstream lists as a known issue. So this is written down once, here, and
/// `the_hard_coded_core_facts_agree_with_the_changelog` in `tests/cli.rs` is
/// what stops it going stale when the pin moves: the changelog records the
/// pin, the pin is checked against `Cargo.lock` by `script/changelog.py
/// check`, and this is checked against the changelog.
const DILUVIUM_VERSION: &str = "0.17.4";

/// What `drt key` can do.
#[derive(clap::Subcommand)]
pub enum KeyAction {
    /// Generate a key: write its private seed to `path`, print its public key
    /// on stdout.
    ///
    /// The public half is what goes into a root's `consent.json` `signers`
    /// list, so it is the only thing on stdout -- `drt key new k > k.pub`
    /// leaves a file with one key in it.
    New {
        /// Where the private seed goes. Never overwritten.
        path: PathBuf,
    },
    /// Sign a decision about a pending grant request.
    ///
    /// This is what makes consent.md §8's "a human with a text editor" a real
    /// approval path: the runtime cannot tell a portal from a person, but only
    /// if a person can actually produce a valid signature.
    Sign {
        /// The key file, as written by `drt key new`.
        key: PathBuf,
        /// A request from `state/gsr/pending/`.
        request: PathBuf,
        /// The `key_id` this signs as. Must match a `signers` entry in the
        /// root's `consent.json`, or verification stops at step 1.
        #[arg(long = "key-id")]
        key_id: String,
        /// Deny instead of approving. A signed deny is an answer, which is why
        /// the directory is `decided/` and not `approved/`.
        #[arg(long)]
        deny: bool,
        /// When this decision stops being valid, as `YYYY-MM-DDTHH:MM:SSZ`.
        /// Defaults to an hour out, because revocation is out of scope and a
        /// forgotten approval is the failure mode.
        #[arg(long = "not-after", value_name = "INSTANT")]
        not_after: Option<String>,
    },
}

#[derive(Parser)]
#[command(
    name = "drt",
    version,
    about = "The Diluvium RunTime",
    after_help = SHORTHAND_HELP
)]
pub struct Cli {
    /// Root config file. Flags and env merge over it into one root object.
    #[arg(long, global = true)]
    pub config: Option<PathBuf>,
    /// The root to act on, instead of looking for `.drt_root/` in the
    /// working directory.
    ///
    /// Discovery deliberately does not walk up, so a systemd unit should use
    /// this rather than `WorkingDirectory=`: systemd's default working
    /// directory is `/`, and a unit relying on discovery would find no root
    /// and run the no-root path without saying so.
    #[arg(long, global = true, value_name = "PATH")]
    pub root: Option<PathBuf>,
    /// Answer yes to a consent prompt instead of asking (a first run's, a
    /// new deployment's).
    ///
    /// Deliberately not enough for a ceiling that has widened. A `-y` that
    /// also accepted a widening would mean every unit file and CI job carried
    /// permanent pre-consent to every future ceiling a root might declare,
    /// which defeats the approval chain's invariant in practice while leaving
    /// it true on paper. `--accept-changes` is that, separately.
    #[arg(short = 'y', long, global = true)]
    pub yes: bool,
    /// Accept a ceiling that has widened since it was consented to. The
    /// deliberate act, and the one `-y` does not cover.
    #[arg(long, global = true)]
    pub accept_changes: bool,
    /// Grant the program a file or a directory: `-Gfsr <path>` to read it,
    /// `-Gfsw <path>` to write it, `-Gfsrw <path>` for both. Give it once
    /// for each place.
    ///
    /// The word stuck to `-G` says what is granted (`fsr` is also spelled
    /// `fsread`, `fsw` `fswrite` and `fsrw` `fsreadwrite`). Only these are
    /// built; the form leaves room for other families.
    #[arg(
        short = 'G',
        global = true,
        num_args = 2,
        value_names = ["GRANT", "PATH"],
        action = clap::ArgAction::Append
    )]
    pub grant: Vec<String>,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Run one program to completion: config + one program is a complete
    /// deployment.
    Run {
        /// A file, a declared profile, Diluvium code, `-` for stdin, or
        /// `stdlib:<name>`. Optional when the config names a program.
        ///
        /// Which it is, is decided in this order: an explicit flag below,
        /// then `-`, then a `stdlib:` prefix, then a leading `/` or `./`, then
        /// evidence of code (a newline, parens, quotes, `=` or `;` — not
        /// whitespace, which is path-legal), then a declared profile name, and
        /// a file otherwise. The last rule is what lets the error name the
        /// flags instead of guessing.
        target: Option<String>,
        /// Read the argument as a file, whatever it looks like.
        #[arg(short = 'f', long, conflicts_with_all = ["command", "profile"])]
        file: bool,
        /// Read the argument as Diluvium code.
        #[arg(short = 'c', long, conflicts_with_all = ["file", "profile"])]
        command: bool,
        /// Read the argument as a declared profile name.
        #[arg(short = 'p', long, conflicts_with_all = ["file", "command"])]
        profile: bool,
        /// Arguments for the program, after `--`. It reads them as Lua's
        /// `arg`: the words at `arg[1]` on, and what it was run as at `arg[0]`.
        ///
        /// After `--` because `run` has always taken drt's own flags on
        /// either side of the program (`drt run app.dlua --config c.json`),
        /// so a bare word or flag after it cannot become the program's
        /// without changing what those command lines mean. `drt <file>
        /// [args]` is the form with no `--`: there everything after the file
        /// is the program's.
        ///
        /// With none given there is no `arg` at all, and the program is
        /// loaded exactly as it was before it could have one: defining it
        /// is a statement in front of the program, which costs the program
        /// instructions, and a run that asked for no command line keeps the
        /// budget and the step count it had.
        #[arg(last = true)]
        args: Option<Vec<String>>,
    },
    /// Run the deployment: the root program, its swarm, and whatever
    /// listeners the config names. Foreground; a process supervisor
    /// backgrounds it, and there is deliberately no --detach.
    Start {
        /// Which profile, by name (`debug`, not `debug.config.json`).
        /// Without one, `project.json`'s `default_profile` decides, and
        /// without a `project.json` the pre-recognized fallback order does.
        profile: Option<String>,
        /// Replace what is already deployed, then start.
        ///
        /// Without it, `start` on an already-deployed root says so and stops
        /// rather than overwriting `live/`. A deploy replaces rather than
        /// merges, and `live/` is what a stateful node's directory survives
        /// restarts in, so overwriting it is destructive enough to be asked for.
        #[arg(long)]
        rm: bool,
        /// Arguments for the entry, overriding the profile's declared defaults
        /// by key: `--verbose`, `--port 9000`, `--label=gate`, and a repeated
        /// `--stun a --stun b` for a key whose default is a list.
        ///
        /// **Everything after the profile name belongs to the entry.** drt's own
        /// flags therefore come *before* it — `drt start --rm debug --verbose`,
        /// not `drt start debug --rm`. That is the documented rule and it is
        /// what lets a profile declare its own command line without drt having
        /// to reserve names against it.
        ///
        /// How each is parsed comes from the declared default's type, so a
        /// profile is the whole declaration of its own command line and an
        /// undeclared key is a named failure rather than a silent addition.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Copy this profile's source into `live/`, and nothing else.
    ///
    /// From `dlua_dir` when the profile sets one, else from `init/`. What runs
    /// is always `live/`, so this is the step that makes an edit take effect.
    Deploy,
    /// Delete this deployment from `live/`.
    Rm,
    /// Capture what is running, from `live/` into `init/`, and write the
    /// envelope.
    ///
    /// From `live/` and never from an editor's buffer: nothing reaches `init/`
    /// without having been visible in what runs, so a supervisor can review a
    /// commit by looking at the deployment.
    Commit,
    /// A REPL is an instance, not a mode: a sealed guest with a generous
    /// local grant, bridged to this terminal.
    Repl {
        /// Evaluate with the unsafe stdlib: `os`, `io` and `require`
        /// present, as a language REPL needs them and as `drt run`
        /// refuses. Still an instance -- the capability grants and the
        /// budget apply exactly as they do without it -- but the seal
        /// `drt` otherwise keeps is off, which the banner says out loud.
        /// It costs replayability and makes the budget approximate; dv.h
        /// says why.
        #[arg(long = "unsafe")]
        unsafe_stdlib: bool,
    },
    /// Keys: generate one, or sign a decision about a pending grant request.
    ///
    /// drt does the cryptography and never needs dollup installed. dollup
    /// stores keys and copies public halves into a root's `consent.json`;
    /// anything it can do to a key, this does to the same key with a path.
    Key {
        #[command(subcommand)]
        action: KeyAction,
    },
    /// Ask a running deployment over its ssh listener (SPEC.md §13a):
    /// the instance table, or --status, --caps, --pause, --resume, --stop.
    /// Inside a project, the endpoint `drt start` wrote is found with
    /// nothing said; the same questions are :ps and friends in a REPL the
    /// deployment serves.
    Ps(crate::control::PsArgs),
    /// What this binary is and what it carries: version, the dv ABI it
    /// speaks, its feature profile, and the connectors compiled into it.
    ///
    /// A binary that cannot say what it has cannot be checked against a
    /// package that declares what it needs. `--json` is the form a
    /// package manager reads; the release workflow uses it to fill
    /// BUILDINFO.txt from the artifact itself rather than from a guess
    /// made in YAML.
    Buildinfo {
        /// Machine-readable, for a package manager or a release job.
        #[arg(long)]
        json: bool,
    },
    /// A verb from `verbs::VERBS`: the ones a profile may leave out. Listed
    /// here, before `completions`, which is where `--help` lists them.
    #[command(flatten)]
    Verb(crate::verbs::Call),
    /// Print the tab-completion script for a shell, on stdout.
    ///
    /// Generated from this `Cli`, so it completes exactly the verbs and
    /// flags this build carries. Load it with
    /// `eval "$(drt completions bash)"` in `~/.bashrc` (not `source <(...)`,
    /// which macOS's bash 3.2 reads as empty), or install the
    /// output as `/usr/share/bash-completion/completions/drt`. Completes
    /// verbs, flags and paths; it does not know live values such as a
    /// running deployment's name.
    Completions {
        /// The shell to write the script for.
        shell: clap_complete::Shell,
    },
    /// `drt <file> [args]`: a first word that is no verb. [`shorthand`]
    /// turns it into `Run` or refuses it, before anything matches on it.
    #[command(external_subcommand)]
    File(Vec<String>),
}

/// What `drt --help` says about the form no verb names.
const SHORTHAND_HELP: &str = "\
A program file runs by name: `drt <file> [args]` is `drt run -f <file> -- [args]`
for a file that exists and ends in .dlua, or is written with a leading /, ./
or ../ (so a file starting `#!/usr/bin/env drt` is a command of its own).";

/// The exit status for a command line drt cannot read, which is clap's own.
const EXIT_USAGE: u8 = 2;

/// The family `-G` grants places in, and the one a command line's own
/// wiring answers.
const GRANT_FAMILY: &str = "fs";

/// The verbs that run a program on this command line, so the ones `-G`
/// grants for. `drt <file>` is `run`.
const GRANT_VERBS: &[&str] = &["run", "repl"];

/// The access that only reads: what the program file gets, and the one
/// grant whose place must already be there.
const GRANT_READS: &str = "read";

/// What the word stuck to `-G` grants: its spellings, and the fs access
/// they mean (`drt_connector_fs::ACCESS_READ` and its two neighbours,
/// written out because this file is compiled without that crate too).
/// A grant in another family is another row, with another family beside it.
const GRANT_KINDS: &[(&[&str], &str)] = &[
    (&["fsr", "fsread"], GRANT_READS),
    (&["fsw", "fswrite"], "write"),
    (&["fsrw", "fsreadwrite"], "readwrite"),
];

/// `drt <file> [args]` as the `run` it is short for.
///
/// The rule is the owner's: the word must have the shape of a program file
/// (`drt_config::resolve::is_program_shorthand`) and the file must be there.
/// Only then is it run, and always as a file -- none of `run`'s guessing
/// between a file, code and a profile applies to a word that got here.
///
/// A word of any other shape is a mistyped verb, and is told so in the terms
/// clap would have used had the shorthand not existed.
pub fn shorthand(words: &[String]) -> Result<Command, String> {
    let Some((file, args)) = words.split_first() else {
        return Err("name a command; see `drt --help`".to_string());
    };
    if !drt_config::resolve::is_program_shorthand(file) {
        return Err(format!(
            "unrecognized subcommand '{file}'; see `drt --help`. A program file runs by \
             name when it ends in {} or starts with /, ./ or ../",
            drt_config::resolve::PROGRAM_EXTENSION
        ));
    }
    if !drt_platform::fs::exists(std::path::Path::new(file)) {
        return Err(format!("no file '{file}'"));
    }
    Ok(Command::Run {
        target: Some(file.clone()),
        file: true,
        command: false,
        profile: false,
        // Always a command line, even an empty one: run by name, a program
        // is a command, and a command can count its words.
        args: Some(args.to_vec()),
    })
}

/// What this binary carries, computed from the features it was actually
/// built with rather than declared anywhere.
///
/// The connector list is the load-bearing part: `full` and `slim` differ
/// precisely in their connector set, so a package that declares
/// `requires.connectors` can only be admitted or refused by name if the
/// binary will say what it has. The dv ABI numbers are the other half —
/// `library` is what the linked C core reports at runtime, `expected` is
/// what these bindings were built against, and a difference between them
/// is the mismatch `DiluviumEngine::new` refuses on.
pub fn buildinfo(json: bool) -> String {
    // The builtin families, read off the one table that wires them, and
    // `listen` after them: it is answered by the host and has no row.
    let mut connectors: Vec<&str> = crate::connectors::carried().collect();
    if cfg!(feature = "listen") {
        connectors.push("listen");
    }

    let mut verbs: Vec<&str> = vec![
        "buildinfo",
        "commit",
        "deploy",
        "key",
        "ps",
        "repl",
        "rm",
        "run",
        "start",
    ];
    // The verbs a profile may leave out, read off the table that parses
    // and runs them. `relay`, `stun` and `turn` were verbs and are not any
    // more: each is a config block plus `stdlib:<name>` under `start`.
    verbs.extend(crate::verbs::carried());
    verbs.sort_unstable();

    // Named by what the profile actually is, not by what was asked for: a
    // build with an unusual feature set is `custom`, and saying so is more
    // useful than calling it whichever named profile it resembles. The
    // comparison is exact -- the wasi profile is slim's connectors plus sql
    // and minus listen, and a looser match once reported it as `slim`,
    // which the examples gate then read as "skip what needs sql".
    let profile = profile_name(&enabled_features());

    // What the core inside carries, the other half of the `dv_abi` fact: a
    // package needing `numeric` is admitted or refused by name against it.
    // Read off the linked core (`dv_features()`, in the core's own fixed
    // order), not stated per profile, because a fact this file states about
    // bytes it did not compile is a fact that can be wrong -- the rule
    // `doc/Release.md` is built on. Empty only when the build carries no
    // engine at all.
    let features = drt_swarm::engine::core_features().unwrap_or_default();

    // Asked of drt-swarm, which owns the engine feature — see the note on
    // `abi_versions` there. `null`/`unknown` is reported honestly rather
    // than as a zero a consumer would read as a real ABI number.
    let abi = drt_swarm::engine::abi_versions();

    // Which diluvium is inside, stamped at build time from `Cargo.lock`
    // (build.rs). A **revision**, deliberately, not a version: the core
    // exposes no version string at runtime, and the distinctions that have
    // actually mattered between DRT and diluvium — FM-2 affected or fixed,
    // the budget escape open or closed — are revision facts that a semver
    // range could not express even if one existed. `unknown` on a build
    // that does not pin it by revision.
    let diluvium_rev = env!("DRT_DILUVIUM_REV");
    // The release tag, when the build was one. `version` is the crate's,
    // which carries the tag body since v0.6.0-rc.2 (doc/ALIGNMENT.md §1);
    // before that every candidate under a version printed the same
    // `0.5.0`, so a box running rc3 could not be asked which candidate it
    // ran, and discofetch pinned the installed tag in a file beside the
    // binary because the binary would not say (`DRT_ASKS.md` §3). The tag
    // line stays: it is the one fact a development build lacks and a
    // release has. Stamped by build.rs from the workflow's
    // `DRT_RELEASE_TAG`; a local build has none and prints no line.
    let tag = option_env!("DRT_RELEASE_TAG").filter(|t| !t.is_empty());

    if json {
        format!(
            "{{\"version\":\"{}\",\"tag\":{},\"profile\":\"{}\",\"dv_abi\":{},\
             \"dv_abi_expected\":{},\"diluvium\":\"{}\",\"diluvium_version\":\"{}\",\
             \"features\":[{}],\
             \"connectors\":[{}],\"verbs\":[{}]}}\n",
            env!("CARGO_PKG_VERSION"),
            tag.map_or("null".to_string(), |t| format!("\"{t}\"")),
            profile,
            abi.map_or("null".into(), |(l, _)| l.to_string()),
            abi.map_or("null".into(), |(_, e)| e.to_string()),
            diluvium_rev,
            DILUVIUM_VERSION,
            features
                .iter()
                .map(|f| format!("\"{f}\""))
                .collect::<Vec<_>>()
                .join(","),
            connectors
                .iter()
                .map(|c| format!("\"{c}\""))
                .collect::<Vec<_>>()
                .join(","),
            verbs
                .iter()
                .map(|v| format!("\"{v}\""))
                .collect::<Vec<_>>()
                .join(","),
        )
    } else {
        format!(
            "version: {}\n{}profile: {}\ndv_abi: {}\ndv_abi_expected: {}\n\
             diluvium: {}\ndiluvium_version: {}\nfeatures: {}\n\
             connectors: {}\nverbs: {}\n",
            env!("CARGO_PKG_VERSION"),
            tag.map_or(String::new(), |t| format!("tag: {t}\n")),
            profile,
            abi.map_or("unknown".into(), |(l, _)| l.to_string()),
            abi.map_or("unknown".into(), |(_, e)| e.to_string()),
            diluvium_rev,
            DILUVIUM_VERSION,
            features.join(","),
            connectors.join(","),
            verbs.join(","),
        )
    }
}

/// Every feature this binary was compiled with, sorted, in the spelling
/// `Cargo.toml` uses. `slim` and `full` themselves are not listed: they
/// are the names of sets, and this is the set.
pub(crate) fn enabled_features() -> Vec<&'static str> {
    let mut on: Vec<&'static str> = Vec::new();
    macro_rules! feature {
        ($name:literal) => {
            if cfg!(feature = $name) {
                on.push($name);
            }
        };
    }
    feature!("aloelite");
    feature!("cli");
    feature!("connector-aloecrypt");
    feature!("connector-crypto");
    feature!("connector-fs");
    feature!("connector-kv");
    feature!("connector-ldap");
    feature!("connector-net");
    feature!("connector-rest");
    feature!("connector-sql");
    feature!("connector-ssh");
    feature!("connector-ssmtp");
    feature!("connector-data");
    feature!("connector-exec");
    feature!("connector-socket");
    feature!("connector-time");
    feature!("connector-ws");
    feature!("connector-xmpp");
    feature!("listen");
    feature!("netcheck");
    feature!("numeric");
    feature!("p2p");
    // Experimental and in no profile, so a build with it is `custom`.
    feature!("parallel");
    feature!("plugins");
    feature!("relay");
    feature!("runtime");
    feature!("sshd");
    feature!("stun");
    feature!("bridge");
    feature!("tunnel");
    feature!("turn");
    // Probed even though no profile turns it on by itself: `wireguard` names
    // it, so a full build has it, and PROFILE_FULL lists it. A name in a
    // profile table that is not probed here makes that profile unreportable
    // -- `profile_matches_its_manifest`'s sibling below is what says so.
    feature!("turn-client");
    feature!("webrtc");
    feature!("wireguard");
    on.sort_unstable();
    on
}

/// Which named profile `features` is, exactly, or `custom`.
fn profile_name(features: &[&str]) -> &'static str {
    if features == PROFILE_FULL {
        "full"
    } else if features == PROFILE_SLIM {
        "slim"
    } else if features == PROFILE_WASI {
        "wasi"
    } else if features == PROFILE_WEB {
        "web"
    } else {
        "custom"
    }
}

/// The root config and the connectors wired against it, from the command
/// line: the one assembly every verb and every host goes through.
pub fn assemble(cli: &Cli) -> Result<(RootConfig, drt_connector::Dispatcher), String> {
    assemble_with(cli, &Supplied::new())
}

/// [`assemble`], with backings a host handed in. With no config file the
/// supplied families that need no scope are wired as `time` is: handing
/// one in is the host's deliberate act, as writing a config is. With a
/// config, the config decides, and a family it does not name stays
/// unwired.
pub fn assemble_with(
    cli: &Cli,
    supplied: &Supplied,
) -> Result<(RootConfig, drt_connector::Dispatcher), String> {
    assemble_under(cli, None, supplied)
}

/// [`assemble_with`], with a root config the host already holds standing
/// in for a missing `--config`: a page's kernel built with a config
/// object (issue #105). It is a config, so it decides exactly as a file
/// would and the zero-ceremony defaults stay out; a `--config` on the line
/// is the person naming another one, and wins.
pub fn assemble_under(
    cli: &Cli,
    base: Option<&RootConfig>,
    supplied: &Supplied,
) -> Result<(RootConfig, drt_connector::Dispatcher), String> {
    let mut config = match (&cli.config, base) {
        (None, Some(base)) => base.clone(),
        (path, _) => {
            let mut config = config::load(path.as_deref())?;
            if path.is_none() {
                local_defaults(&mut config);
                supplied_defaults(&mut config, supplied);
            }
            config
        }
    };
    grant_command_line(cli, &mut config, supplied)?;
    let dispatcher = dispatcher_for(&config, supplied)?;
    Ok((config, dispatcher))
}

// depth: what a command line grants

/// A command line with each `-G<grant>` taken apart, which is what
/// [`Cli`] parses: `-Gfsr <path>` and `-Gfsr=<path>` both become `-G fsr
/// <path>`. clap reads a short flag's stuck-on value as the only one, so
/// it cannot read the grant and its path as the two values they are.
///
/// Only drt's own words are touched. Everything after `--` is the
/// program's, and so is everything after the file in `drt <file> [args]`,
/// which is the first word that is neither a flag nor one of
/// [`GRANT_VERBS`]; a `-G` in there is the program's flag.
pub fn split_grants<I, T>(line: I) -> Vec<std::ffi::OsString>
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString>,
{
    use clap::CommandFactory;
    // The flags whose next word is their value, which must not be taken
    // for the verb: read off the parser, so a new one needs nothing here.
    let valued: Vec<String> = Cli::command()
        .get_arguments()
        .filter(|a| a.get_action().takes_values())
        .filter_map(|a| a.get_long().map(|long| format!("--{long}")))
        .collect();
    let mut line = line.into_iter().map(Into::into);
    let mut out: Vec<std::ffi::OsString> = line.next().into_iter().collect();
    let mut verb = false;
    while let Some(word) = line.next() {
        let text = word.to_string_lossy().into_owned();
        if text == "--" {
            out.push(word);
            break;
        }
        if let Some(grant) = text.strip_prefix("-G").filter(|g| !g.is_empty()) {
            out.push("-G".into());
            match grant.split_once('=') {
                Some((kind, path)) => out.extend([kind.into(), path.into()]),
                None => {
                    out.push(grant.into());
                    out.extend(line.next());
                }
            }
        } else if valued.contains(&text) {
            out.push(word);
            out.extend(line.next());
        } else if text.starts_with('-') || verb {
            out.push(word);
        } else {
            out.push(word);
            if !GRANT_VERBS.contains(&text.as_str()) {
                break;
            }
            verb = true;
        }
    }
    out.extend(line);
    out
}

/// `-G`, read: each grant's fs access and the path it names.
///
/// Refused here, in the command line's own terms, rather than when the
/// connector is wired: a word after `-G` that is no grant, a place granted
/// only for reading that is not there, and a `-G` beside a verb that runs
/// no program, where it would otherwise be read and dropped. `start` is
/// such a verb on purpose: what a deployment may reach is its profile's to
/// say, in a file that can be reviewed.
pub fn grants(cli: &Cli) -> Result<Vec<(&'static str, &str)>, String> {
    if !cli.grant.is_empty() && !matches!(cli.command, Command::Run { .. } | Command::Repl { .. }) {
        return Err(format!(
            "-G grants a program this command line runs (`drt <file>`, `drt {}`), and this \
             command runs none",
            GRANT_VERBS.join("`, `drt ")
        ));
    }
    cli.grant
        .chunks(2)
        .map(|pair| {
            let (kind, path) = (pair[0].as_str(), pair[1].as_str());
            let access = GRANT_KINDS
                .iter()
                .find(|(spellings, _)| spellings.contains(&kind))
                .map(|(_, access)| *access)
                .ok_or_else(|| {
                    let known: Vec<String> = GRANT_KINDS
                        .iter()
                        .flat_map(|(spellings, _)| spellings.iter())
                        .map(|s| format!("-G{s}"))
                        .collect();
                    format!("-G{kind} is no grant; the grants are {}", known.join(", "))
                })?;
            if access == GRANT_READS && !drt_platform::fs::exists(std::path::Path::new(path)) {
                return Err(format!("-G{kind} {path}: there is no '{path}' to read"));
            }
            Ok((access, path))
        })
        .collect()
}

/// The program file a `run` names, when it names one that is there.
fn program_file(command: &Command) -> Option<&str> {
    use drt_config::resolve::{classify, Requested};
    let Command::Run {
        target: Some(target),
        file,
        command,
        profile,
        ..
    } = command
    else {
        return None;
    };
    let named = classify(target, explicit(*file, *command, *profile), &[]);
    (matches!(named, Requested::File(_)) && drt_platform::fs::exists(std::path::Path::new(target)))
        .then_some(target.as_str())
}

/// Wire `fs` to what the command line grants: each `-G` place, the program
/// file for reading, and the program's words as paths it may claim
/// (`drt_connector_fs::PlacesScope`).
///
/// Only for a command line that says something: a `-G`, or words for the
/// program, which `drt <file>` always has and `drt run` has after `--`. A
/// bare `drt run app.dlua` is as it was, with no `fs` at all.
///
/// A config that wires `fs` has already said where files are, and its
/// answer stands: the program's words are judged against that place, and a
/// `-G` beside it is refused, since one family is answered by one
/// connector and nothing says which of the two a path would mean.
fn grant_command_line(
    cli: &Cli,
    config: &mut RootConfig,
    supplied: &Supplied,
) -> Result<(), String> {
    let grants = grants(cli)?;
    let words = match &cli.command {
        Command::Run { args, .. } => args.as_deref(),
        _ => None,
    };
    if grants.is_empty() && words.is_none() {
        return Ok(());
    }
    let refuse = |why: &str| match grants.is_empty() {
        true => Ok(()),
        false => Err(format!("-G grants a place in `{GRANT_FAMILY}`, and {why}")),
    };
    if config.connectors.contains_key(GRANT_FAMILY) || config.plugins.contains_key(GRANT_FAMILY) {
        return refuse(
            "this config wires that family to a place of its own; grant the place there, \
             or leave the family out of the config",
        );
    }
    if supplied.contains_key(GRANT_FAMILY) {
        return refuse("this host answers that family itself");
    }
    if !crate::connectors::builtin(GRANT_FAMILY).is_some_and(|b| b.carried()) {
        return refuse("this build does not carry that family");
    }
    let text = |s: &str| rmpv::Value::from(s);
    let place = |path: &str, access: &str| {
        rmpv::Value::Map(vec![
            (text("path"), text(path)),
            (text("access"), text(access)),
        ])
    };
    let mut places: Vec<rmpv::Value> = grants
        .iter()
        .map(|(access, path)| place(path, access))
        .collect();
    places.extend(program_file(&cli.command).map(|file| place(file, GRANT_READS)));
    // A page has no working directory, and its filesystem starts at `/`.
    let base = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    let scope = rmpv::Value::Map(vec![
        (text("base"), text(&base.to_string_lossy())),
        (text("places"), rmpv::Value::Array(places)),
        (
            text("typed"),
            rmpv::Value::Array(words.unwrap_or_default().iter().map(|w| text(w)).collect()),
        ),
    ]);
    config.connectors.insert(
        GRANT_FAMILY.into(),
        drt_config::ConnectorWiring {
            backing: None,
            scope: Some(drt_caps::Scope(scope)),
        },
    );
    Ok(())
}

/// The connectors a config wires, checked: what every command gets, and
/// what the REPL's `:run` gets afresh for each program it runs.
pub fn dispatcher_for(
    config: &RootConfig,
    supplied: &Supplied,
) -> Result<drt_connector::Dispatcher, String> {
    let registry = wire_connectors_with(config, supplied)?;
    // By name, at startup: never a mystifying `denied` at first call, and
    // never a server that binds and then refuses everything in silence.
    config::validate(config)?;
    config::validate_grants(config, &registry)?;
    Ok(drt_connector::Dispatcher::new(registry))
}

/// What the REPL's `:run <path>` runs a program under: exactly what `drt
/// run <path>` would get from the same config -- its ceiling, budget and
/// numeric bounds, and connectors of its own, wired fresh for each program
/// as each command's are. `supplied` makes a host's backings for one
/// program.
pub fn run_under(config: &RootConfig, supplied: impl Fn() -> Supplied + 'static) -> repl::RunUnder {
    let wiring = config.clone();
    repl::RunUnder {
        caps: config::ceiling(config),
        budget: config.root.budget,
        numeric: config.root.numeric,
        connectors: Box::new(move || dispatcher_for(&wiring, &supplied()).map(std::sync::Arc::new)),
    }
}

/// Print the setup report. One place, so `drt start preflight` and
/// `drt run -p preflight` say the same thing.
fn preflight_report(resolution: &drt_config::resolve::Resolution) -> ExitCode {
    let pin = resolution.pin.as_ref().map(|p| p.value.as_str());
    match crate::stdlib::preflight(
        resolution,
        pin,
        env!("CARGO_PKG_VERSION"),
        resolution.consent.as_ref(),
        &mut std::io::stdout(),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("drt: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `drt key`: generate, or sign.
fn key_verb(cli: &Cli, action: &KeyAction) -> ExitCode {
    match action {
        KeyAction::New { path } => match crate::key::new(path, &mut std::io::stdout()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("drt key new: {e}");
                ExitCode::FAILURE
            }
        },
        KeyAction::Sign {
            key,
            request,
            key_id,
            deny,
            not_after,
        } => {
            let not_after = match not_after {
                Some(text) => match drt_config::time::Timestamp::parse(text) {
                    Ok(instant) => Some(instant),
                    Err(e) => {
                        eprintln!("drt key sign: {e}");
                        return ExitCode::FAILURE;
                    }
                },
                None => None,
            };
            // Where the decision goes: this root's `decided/`, because that is
            // the directory the runtime reads. Outside a root there is nothing
            // to approve, and saying so beats writing a signature into the
            // working directory for nobody to find.
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let Some(root) = crate::drt_root::discover(&cwd, cli.root.as_deref()) else {
                eprintln!(
                    "drt key sign: there is no root here to record a decision in; \
                     run it inside one, or name one with --root"
                );
                return ExitCode::FAILURE;
            };
            let verdict = if *deny {
                drt_config::gsr::Verdict::Deny
            } else {
                drt_config::gsr::Verdict::Approve
            };
            match crate::key::sign(
                key,
                request,
                &root.gsr_decided(),
                key_id,
                verdict,
                not_after,
                crate::drt_root::now(),
            ) {
                Ok(path) => {
                    eprintln!("wrote {}", path.display());
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("drt key sign: {e}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}

/// Which reading the flags forced, if any. Clap's `conflicts_with_all` has
/// already refused two at once, so this cannot lose information.
fn explicit(file: bool, command: bool, profile: bool) -> Option<drt_config::resolve::Explicit> {
    use drt_config::resolve::Explicit;
    match (file, command, profile) {
        (true, _, _) => Some(Explicit::File),
        (_, true, _) => Some(Explicit::Code),
        (_, _, true) => Some(Explicit::Profile),
        _ => None,
    }
}

/// `drt run`: one program to completion, from whichever of the five things the
/// argument turned out to be.
///
/// The classification is `drt_config::resolve::classify`'s, not this file's, so
/// the rules are stated once and are testable without a process. What is here
/// is the IO each answer needs: opening a file, reading stdin, looking a
/// profile up in a root.
fn run_verb(
    cli: &Cli,
    target: Option<&str>,
    explicit: Option<drt_config::resolve::Explicit>,
    args: Option<&[String]>,
    config: &RootConfig,
    dispatcher: drt_connector::Dispatcher,
) -> ExitCode {
    use drt_config::resolve::Requested;

    let Some(target) = target else {
        // No argument inside a root: run what is deployed. `drt run` is the
        // verb that does *not* deploy -- the already-deployed message points
        // here for exactly that -- so it reads `live/` as it stands and says so
        // when there is nothing there.
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        if crate::drt_root::discover(&cwd, cli.root.as_deref()).is_some() {
            return run_profile(cli, None, args);
        }
        // Outside a root: the config's own program, as it always was.
        let Some(drt_config::Program::Path(path)) = config.root.program.clone() else {
            eprintln!("drt run: name a program, as an argument or as `program` in the config");
            return ExitCode::FAILURE;
        };
        return drive_run(&path, args, config, dispatcher);
    };

    // A profile name is only a profile if a root declares it, so the root is
    // read before the argument is classified. That ordering is what makes
    // "a listed profile wins over a file of the same name" true rather than
    // aspirational.
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let root = crate::drt_root::discover(&cwd, cli.root.as_deref());
    let declared: Vec<drt_config::project::ProfileName> = root
        .as_ref()
        .map(|root| {
            let (inputs, _) = root.read(Requested::Default, Vec::new());
            inputs
                .root
                .as_ref()
                .and_then(|r| r.project.as_ref())
                .map(|p| p.declared_profiles().0.into_keys().collect())
                .unwrap_or_default()
        })
        .unwrap_or_default();

    match drt_config::resolve::classify(target, explicit, &declared) {
        Requested::File(path) => {
            let path = PathBuf::from(&path);
            if !drt_platform::fs::exists(&path) {
                // The one place the disambiguators get named.
                eprintln!("drt run: {}", drt_config::resolve::no_such_file(target));
                return ExitCode::FAILURE;
            }
            drive_run(&path, args, config, dispatcher)
        }
        Requested::Code(source) => drive_source(&source, "=command", args, config, dispatcher),
        Requested::Stdin => match read_stdin() {
            Ok(source) => drive_source(&source, "=stdin", args, config, dispatcher),
            Err(e) => {
                eprintln!("drt run: cannot read stdin: {e}");
                ExitCode::FAILURE
            }
        },
        Requested::Stdlib(name) => match crate::stdlib::lookup(&name) {
            Some(crate::stdlib::Kind::Source(src)) => {
                drive_source(src, &format!("=stdlib:{name}"), args, config, dispatcher)
            }
            // A native program reports on a root; `drt run` has no resolution
            // to hand it, so it says which verb does rather than printing an
            // empty report.
            Some(crate::stdlib::Kind::Native(name)) => {
                eprintln!(
                    "drt run: '{name}' reports on a root, so it is `drt start {name}` -- \
                     `run` has no resolution to report on"
                );
                ExitCode::FAILURE
            }
            None => {
                eprintln!(
                    "drt run: this build carries no stdlib program called '{name}'; it carries {}",
                    crate::stdlib::names().join(", ")
                );
                ExitCode::FAILURE
            }
        },
        // `drt run -p <profile>` runs `live/` as it stands; `drt start
        // <profile>` deploys first. The already-deployed message is what teaches
        // the difference, so this arm must not quietly deploy.
        Requested::Profile(name) => {
            if root.is_none() {
                eprintln!(
                    "drt run: there is no root here, so '{name}' names no profile; \
                     `--config <path>` is the self-contained form"
                );
                return ExitCode::FAILURE;
            }
            run_profile(cli, Some(&name), args)
        }
        Requested::Default => unreachable!("classify never answers Default"),
    }
}

/// Run a profile from `live/` as it stands, deploying nothing.
///
/// Through the same `boot` that `start` uses, so the two agree about which
/// profile is current, where its entry is, and what consent says — and then
/// stops short of the one step that makes them different.
///
/// `args` reach the entry as `arg`, as they do for a file. A profile's
/// declared, typed arguments are `start`'s to merge and deliver; `run` hands
/// over only the words it was given.
fn run_profile(cli: &Cli, profile: Option<&str>, args: Option<&[String]>) -> ExitCode {
    // A profile is wired from its own config, which `-G` never reaches.
    if !cli.grant.is_empty() {
        eprintln!(
            "drt run: -G does not reach a profile; what a profile may reach is its \
             config's to say"
        );
        return ExitCode::from(EXIT_USAGE);
    }
    let booted = match booted_with(cli, "run", profile) {
        Ok(booted) => booted,
        Err(code) => return code,
    };
    if let Some(deployment) = &booted.deployment {
        if !deployment.deployed {
            eprintln!(
                "drt run: '{}' is not deployed; `drt deploy` copies {} into live/, \
                 or `drt start` does both",
                deployment.name,
                deployment.source.describe()
            );
            return ExitCode::FAILURE;
        }
    }
    // A native stdlib entry reports rather than running, here as in `start`.
    if let (Some(crate::boot::Runnable::Native(name)), Some(resolution)) =
        (&booted.runnable, &booted.resolution)
    {
        if *name == crate::stdlib::PREFLIGHT {
            return preflight_report(resolution);
        }
    }
    let Some(drt_config::Program::Path(path)) = booted.config.root.program.clone() else {
        eprintln!("drt run: this profile names no program to run");
        return ExitCode::FAILURE;
    };
    drive_run(&path, args, &booted.config, booted.dispatcher)
}

/// Read every byte of stdin. The piped-code case, and the reason `-` is
/// implemented rather than reserved: `drt run - <<'EOF'` is how a shell hands
/// over a program without a file.
fn read_stdin() -> std::io::Result<String> {
    use std::io::Read;
    let mut source = String::new();
    std::io::stdin().read_to_string(&mut source)?;
    Ok(source)
}

fn drive_run(
    path: &std::path::Path,
    args: Option<&[String]>,
    config: &RootConfig,
    dispatcher: drt_connector::Dispatcher,
) -> ExitCode {
    match run::run(
        path,
        args,
        std::sync::Arc::new(dispatcher),
        config::ceiling(config),
        config.root.budget,
        config.root.numeric,
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("drt run: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Run source that never was a file. `name` is what a traceback says, which is
/// why it is the one thing that differs between a command, stdin and a stdlib
/// program: `[string "=command"]:1:` tells a reader where their code came from.
fn drive_source(
    source: &str,
    name: &str,
    args: Option<&[String]>,
    config: &RootConfig,
    dispatcher: drt_connector::Dispatcher,
) -> ExitCode {
    match run::run_source(
        source,
        name,
        args,
        std::sync::Arc::new(dispatcher),
        config::ceiling(config),
        config.root.budget,
        config.root.numeric,
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("drt run: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `drt start`: find the root, resolve, gate on consent, then run the
/// deployment — or, for a native stdlib entry, print its report and stop.
///
/// Separate from [`main`] because it is the one verb that does not take
/// [`assemble`]'s config: `crate::boot` produces its own, and the order there
/// is load-bearing (consent before connectors).
/// Find the root for a verb that needs one, or say why there is none.
fn rooted(cli: &Cli, verb: &str) -> Result<crate::drt_root::Root, ExitCode> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    crate::drt_root::discover(&cwd, cli.root.as_deref()).ok_or_else(|| {
        eprintln!(
            "drt {verb}: there is no root here; run it inside one, name one with --root, \
             or `dollup init` to make one"
        );
        ExitCode::FAILURE
    })
}

/// `boot`, for a verb that only needs the resolution and not a dispatcher.
///
/// Through the same function `start` uses, so a `deploy` and the `start` that
/// would follow it cannot disagree about which profile is current or where its
/// source is. `-y` is passed through because a verb that writes into a root is
/// a verb an operator ran deliberately; it does not widen anything, since
/// `--accept-changes` is still separate.
fn booted_with(
    cli: &Cli,
    verb: &str,
    profile: Option<&str>,
) -> Result<crate::boot::Booted, ExitCode> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut ask = crate::consent_gate::Terminal;
    crate::boot::boot(
        &cwd,
        cli.root.as_deref(),
        cli.config.as_deref(),
        profile,
        crate::consent_gate::Flags {
            yes: cli.yes,
            accept_changes: cli.accept_changes,
        },
        &mut ask,
    )
    .map_err(|e| {
        eprintln!("drt {verb}: {e}");
        ExitCode::FAILURE
    })
}

/// `drt deploy`: source into `live/`, and nothing else.
fn deploy_verb(cli: &Cli) -> ExitCode {
    let booted = match booted_with(cli, "deploy", None) {
        Ok(booted) => booted,
        Err(code) => return code,
    };
    let (Some(root), Some(deployment)) = (&booted.root, &booted.deployment) else {
        eprintln!("drt deploy: there is no root here to deploy into");
        return ExitCode::FAILURE;
    };
    match crate::deploy::deploy(root, &deployment.name, &deployment.source) {
        Ok(report) => {
            eprintln!(
                "deployed {} from {} ({} file(s))",
                deployment.name,
                deployment.source.describe(),
                report.files
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("drt deploy: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `drt rm`: this deployment gone from `live/`.
fn rm_verb(cli: &Cli) -> ExitCode {
    let root = match rooted(cli, "rm") {
        Ok(root) => root,
        Err(code) => return code,
    };
    // Deliberately not through `boot`: `rm` is how an operator gets out of a
    // root that will not start, so it must not need the root to resolve. The
    // name comes from `project.json` if it is readable and from the directory
    // otherwise, which is what `deployment_name` already does.
    let (inputs, _) = root.read(drt_config::resolve::Requested::Default, Vec::new());
    let project = inputs.root.as_ref().and_then(|r| r.project.as_ref());
    let name = crate::deploy::deployment_name(&root, project);
    if !drt_platform::fs::is_dir(root.live().join(&name)) {
        eprintln!("drt rm: nothing is deployed as '{name}' here; live/ holds no such deployment");
        return ExitCode::FAILURE;
    }
    match crate::deploy::remove(&root, &name) {
        Ok(()) => {
            eprintln!("removed {name} from live/");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("drt rm: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `drt commit`: what is running, captured into `init/`, with an envelope.
fn commit_verb(cli: &Cli) -> ExitCode {
    let booted = match booted_with(cli, "commit", None) {
        Ok(booted) => booted,
        Err(code) => return code,
    };
    let (Some(root), Some(deployment)) = (&booted.root, &booted.deployment) else {
        eprintln!("drt commit: there is no root here to commit in");
        return ExitCode::FAILURE;
    };
    let (inputs, _) = root.read(drt_config::resolve::Requested::Default, Vec::new());
    let Some(project) = inputs.root.as_ref().and_then(|r| r.project.clone()) else {
        eprintln!(
            "drt commit: this root has no project.json, so a commit has no root_id to record"
        );
        return ExitCode::FAILURE;
    };
    match crate::deploy::commit(root, &deployment.name, &project) {
        Ok(committed) => {
            eprintln!(
                "committed {} file(s) into init/\nenvelope: {}",
                committed.report.files, committed.hash
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("drt commit: {e}");
            ExitCode::FAILURE
        }
    }
}

fn start_verb(cli: &Cli, profile: Option<&str>, rm: bool, args: &[String]) -> ExitCode {
    let overrides = match drt_config::resolve::parse_overrides(args) {
        Ok(overrides) => overrides,
        Err(e) => {
            eprintln!("drt start: {e}");
            return ExitCode::FAILURE;
        }
    };
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut ask = crate::consent_gate::Terminal;
    let booted = match crate::boot::boot_with(
        &cwd,
        cli.root.as_deref(),
        cli.config.as_deref(),
        profile,
        overrides,
        crate::consent_gate::Flags {
            yes: cli.yes,
            accept_changes: cli.accept_changes,
        },
        &mut ask,
    ) {
        Ok(booted) => booted,
        Err(e) => {
            eprintln!("drt start: {e}");
            return ExitCode::FAILURE;
        }
    };

    // A native stdlib program is the host's to run, not an instance's. `boot`
    // has already decided which it is, so this reads the answer rather than
    // re-deriving it from the entry -- one place that knows.
    if let (Some(crate::boot::Runnable::Native(name)), Some(resolution)) =
        (&booted.runnable, &booted.resolution)
    {
        if *name == crate::stdlib::PREFLIGHT {
            let pin = resolution.pin.as_ref().map(|p| p.value.as_str());
            return match crate::stdlib::preflight(
                resolution,
                pin,
                env!("CARGO_PKG_VERSION"),
                resolution.consent.as_ref(),
                &mut std::io::stdout(),
            ) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("drt start: {e}");
                    ExitCode::FAILURE
                }
            };
        }
    }

    // Deploy, then run. `live/` is what runs, so this is the step that makes
    // `start` different from `run` -- and the already-deployed message is where
    // a reader learns that difference.
    if let (Some(root), Some(deployment)) = (&booted.root, &booted.deployment) {
        if deployment.deployed && !rm {
            let name = &deployment.name;
            eprintln!("'{name}' is already deployed");
            eprintln!();
            eprintln!("   drt run         # run {name} from live");
            eprintln!("   drt rm          # delete {name} from live");
            // Relative to the root, which is how the profile wrote it: an
            // absolute path here is four lines of noise in the message an
            // operator sees most often.
            let from = deployment
                .source
                .path()
                .strip_prefix(&root.dir)
                .unwrap_or(deployment.source.path());
            eprintln!(
                "   drt start --rm  # start {name} from {} (overwrites live/{name})",
                from.display()
            );
            return ExitCode::FAILURE;
        }
        if let Err(e) = crate::deploy::deploy(root, &deployment.name, &deployment.source) {
            eprintln!("drt start: {e}");
            return ExitCode::FAILURE;
        }
    }

    match start::start(&booted.config, booted.dispatcher) {
        // Ok means the swarm drained: every instance exited. For a
        // server-shaped deployment that never happens and foreground-forever
        // is the contract; for a batch-shaped one this is the finish line.
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("drt start: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `drt completions <shell>`: the completion script for `shell`, written to
/// `out`. Public so a test can generate it without spawning the binary.
pub fn completions(shell: clap_complete::Shell, out: &mut dyn std::io::Write) {
    use clap::CommandFactory;
    clap_complete::generate(shell, &mut Cli::command(), "drt", out);
}

/// The native binary: assemble, then run the verb to completion, sleeping
/// where the driver says to.
pub fn main(mut cli: Cli) -> ExitCode {
    // Before the first byte goes out: on Windows this is what keeps the C
    // core's `print` and this file's `eprintln!` on the same line ending.
    // A no-op everywhere else.
    drt_platform::stdio::bytes_as_written();
    // `drt <file> [args]` becomes the `run` it is short for, so nothing
    // below has a second spelling of `run` to know about.
    if let Command::File(words) = &cli.command {
        match shorthand(words) {
            Ok(run) => cli.command = run,
            Err(e) => {
                eprintln!("drt: {e}");
                return ExitCode::from(EXIT_USAGE);
            }
        }
    }
    // Before the verbs that never reach `assemble`, where it is read again.
    if let Err(e) = grants(&cli) {
        eprintln!("drt: {e}");
        return ExitCode::from(EXIT_USAGE);
    }
    // `--root` naming no root is refused before any verb reads it as the
    // no-root path.
    if let Err(e) = crate::drt_root::check_named(cli.root.as_deref()) {
        eprintln!("drt: {e}");
        return ExitCode::FAILURE;
    }
    // `start` assembles its own, before anything else here runs. A rooted
    // deployment's config is the *resolved profile's* and not `--config`'s, so
    // going through `assemble` first would wire one set of connectors to throw
    // away and announce `exec` twice on a config that names it.
    match cli.command {
        Command::Start {
            ref profile,
            rm,
            ref args,
        } => return start_verb(&cli, profile.as_deref(), rm, args),
        Command::Deploy => return deploy_verb(&cli),
        Command::Rm => return rm_verb(&cli),
        Command::Commit => return commit_verb(&cli),
        // An early verb reads the config itself, before `assemble` would
        // wire its connectors a first time (`verbs::Run::Early`).
        Command::Verb(ref call) if call.is_early() => return call.run_early(cli.config.as_deref()),
        // Needs no config: the script is a fact about the binary, and a
        // shell sourcing it at login must not trip over a bad `--config`.
        Command::Completions { shell } => {
            completions(shell, &mut std::io::stdout());
            return ExitCode::SUCCESS;
        }
        _ => {}
    }
    let (config, dispatcher) = match assemble(&cli) {
        Ok(pair) => pair,
        Err(e) => {
            eprintln!("drt: {e}");
            return ExitCode::FAILURE;
        }
    };
    match cli.command {
        Command::Run {
            ref target,
            file,
            command,
            profile,
            ref args,
        } => run_verb(
            &cli,
            target.as_deref(),
            explicit(file, command, profile),
            args.as_deref(),
            &config,
            dispatcher,
        ),
        Command::File(_) => unreachable!("`shorthand` replaced it with `Run` above"),
        // The root verbs are handled before `assemble` (see `main`), so these
        // arms cannot be reached. Kept as named unreachables rather than
        // deleted, because clap's `Command` must still be exhaustive here and a
        // `_` arm would swallow the next verb somebody adds.
        Command::Start { .. }
        | Command::Deploy
        | Command::Rm
        | Command::Commit
        | Command::Completions { .. } => {
            unreachable!("these verbs are dispatched before assemble")
        }
        Command::Buildinfo { json } => {
            print!("{}", buildinfo(json));
            ExitCode::SUCCESS
        }
        Command::Repl { unsafe_stdlib } => {
            match repl::repl(
                std::sync::Arc::new(dispatcher),
                config::repl_ceiling(&config),
                config.root.budget,
                unsafe_stdlib,
                run_under(&config, Supplied::new),
            ) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("drt repl: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        Command::Verb(ref call) => call.run(&config),
        Command::Key { ref action } => key_verb(&cli, action),
        Command::Ps(ref args) => match crate::control::run(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                if !e.is_empty() {
                    eprintln!("drt ps: {e}");
                }
                ExitCode::FAILURE
            }
        },
    }
}
