//! The terminal contract (doc/Wasm.md §5): a `drt` command line in, bytes
//! out, and a tick the page calls.
//!
//! [`Term::exec`] is `main.rs` without the loop: the same `Cli`, the same
//! `assemble`, the same verbs, the same sentences on stderr and the same
//! exit statuses -- so `drt run app.dlua` typed into a page says what it
//! says in a shell, and `expected.txt` is the oracle there too. What
//! differs is only that a [`Session`] does not run itself: [`Session::tick`]
//! advances it and returns what the page should do next, which is sleep
//! for a stated time, feed a line, or show the exit status.
//!
//! ## surface block
//!
//! - [`Term`]: the filesystem a page seeds, and `exec`.
//!   [`Term::with_fs`] puts a filesystem of the page's in place of the
//!   memory one; [`Term::with_sink`] gives a terminal output of its own;
//!   [`Term::exec_to`] runs one command into a sink of the caller's;
//!   [`Term::with_backings`] hands it connectors from the page
//!   ([`Backing`]), each made fresh for every command;
//!   [`Term::with_config`] gives it the root config every command runs
//!   under when its line names no `--config` (issue #105).
//! - [`Session`]: one command, ticked to completion.
//!   [`Session::enter`] for host calls that reach the runtime between
//!   ticks.
//! - [`Step`]: what a tick asks of the page.
//! - [`Sink`]: where a terminal's bytes go.
//! - [`PageFs`]: what a terminal's filesystem is to the page, beyond the
//!   runtime's [`Backend`]: seeded, listed, and given a working
//!   directory. Two implementations: `MemFs` (below), the default and
//!   private to its terminal, and `pagefs::JsFs` (browser only), a page
//!   object that several terminals may share.
//!
//! Several terminals in one page (doc/Browser.md): the runtime reads
//! through one process filesystem (`drt_platform::fs::host`) and writes
//! through one stdio sink, because that is where the C core's libc
//! `fd_write` lands and it has no way to say whose `print` it is. So each
//! terminal carries its own filesystem and sink as a [`Context`], and
//! everything that runs a command -- `exec`, every tick, every feed --
//! installs that context for its duration and puts back what was there.
//! The page is one thread and ticks are synchronous, so one kernel at a
//! time is the only kernel there is, the way one process at a time is on
//! one CPU.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use clap::error::ErrorKind;
use clap::Parser;
use drt::cli::{self, Cli, Command};
use drt::config;
use drt::drive::{Next, Solo};
use drt::repl::Repl;
use drt::start::DeployDriver;
use drt_config::RootConfig;
use drt_connector::{Connector, Dispatcher};
use drt_platform::fs::{Backend, MemFs};
use drt_platform::stdio::{self, Fd};

/// Where a terminal's bytes go: the C core's `print`, the REPL's answers,
/// the runtime's own sentences, with the stream each was written to.
pub type Sink = Rc<dyn Fn(Fd, &[u8])>;

/// What the page does next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Nothing until this elapses; then tick again.
    Sleep(Duration),
    /// The REPL wants a line. `continuing` chooses the prompt: `>> ` for an
    /// unfinished line, `dv> ` otherwise. `busy` says something the REPL
    /// spawned is still here, so the page should keep ticking while it
    /// waits for the line, or the child only runs between lines.
    Input { continuing: bool, busy: bool },
    /// Over, with the status the binary would have exited with.
    Exit(i32),
}

/// The terminal: a filesystem the page fills, and a way to run commands
/// against it.
pub struct Term {
    fs: Arc<dyn PageFs>,
    sink: Option<Sink>,
    backings: BTreeMap<String, Backing>,
    config: Option<RootConfig>,
}

/// A connector the page hands in, by the family a guest calls. A maker
/// rather than a connector, because a command is a process: each `exec`
/// gets its own handle tables, as each `drt` invocation in a shell would,
/// and a node id from one command can never name another's connection.
pub type Backing = Rc<dyn Fn() -> Arc<dyn Connector>>;

impl Default for Term {
    fn default() -> Self {
        Self::new()
    }
}

impl Term {
    /// A terminal over an empty memory filesystem, installed as the
    /// process's own (`drt_platform::fs::install`): a page is one process,
    /// and every file a command opens -- a program, a config, a granted
    /// directory -- is one the page put here.
    ///
    /// Its commands write to whatever sink is installed when they run. A
    /// page with more than one terminal wants [`Term::with_sink`].
    pub fn new() -> Self {
        let fs: Arc<dyn PageFs> = Arc::new(MemFs::new());
        drt_platform::fs::install(fs.clone());
        Term {
            fs,
            sink: None,
            backings: BTreeMap::new(),
            config: None,
        }
    }

    /// A terminal whose commands write to `sink` and read this terminal's
    /// filesystem, whichever other terminals the page holds.
    pub fn with_sink(sink: Sink) -> Self {
        Term {
            sink: Some(sink),
            ..Term::new()
        }
    }

    /// This terminal, with connectors the page hands in. A family here is
    /// wired by every command whose config names it, and by every command
    /// with no config at all (`drt::cli::assemble_with`). The makers run
    /// inside the command's context, so a backing that reads the host
    /// filesystem when it is made reads this terminal's.
    pub fn with_backings(self, backings: BTreeMap<String, Backing>) -> Self {
        Term { backings, ..self }
    }

    /// This terminal with a root config of its own: what every `drt run`
    /// and `drt repl` typed at it runs under when the line names no
    /// `--config`, exactly as `--config <that file>` would have it (the
    /// `fs.json` a page used to write into every kernel, as a value). A
    /// `--config` on a line names another and wins for that command. With
    /// a config there are no zero-ceremony defaults: it names what is
    /// wired, as a file does.
    pub fn with_config(self, config: RootConfig) -> Self {
        Term {
            config: Some(config),
            ..self
        }
    }

    /// The config the terminal was built with, if one.
    pub fn config(&self) -> Option<&RootConfig> {
        self.config.as_ref()
    }

    /// This terminal over `fs` instead of its memory filesystem: every
    /// program, config and granted directory its commands open is read
    /// there. Installed as the process's own, as [`Term::new`]'s is.
    pub fn with_fs(self, fs: Arc<dyn PageFs>) -> Self {
        drt_platform::fs::install(fs.clone());
        Term { fs, ..self }
    }

    /// One command's connectors, made from the backings.
    fn supplied(&self) -> drt::connectors::Supplied {
        make_supplied(&self.backings)
    }

    /// The filesystem, to seed and to read back.
    pub fn fs(&self) -> &(dyn PageFs + 'static) {
        self.fs.as_ref()
    }

    /// Run one command line. `argv` is what a shell would hand `main`,
    /// `drt` first: `["drt", "run", "app.dlua"]`. Nothing runs until the
    /// first tick; parse errors, `--help` and `buildinfo` are answered here
    /// and the session is already over.
    pub fn exec(&self, argv: &[String]) -> Session {
        self.exec_to(argv, self.sink.clone())
    }

    /// [`Term::exec`], with this command's output going to `sink` instead
    /// of the terminal's own: a raw REPL's byte stream, say. `None` writes
    /// to whatever sink is installed when it runs.
    pub fn exec_to(&self, argv: &[String], sink: Option<Sink>) -> Session {
        let context = Context {
            fs: self.fs.clone(),
            sink,
        };
        let kind = {
            let _entered = context.enter();
            self.command(argv)
        };
        Session { kind, context }
    }

    fn command(&self, argv: &[String]) -> Kind {
        let mut cli = match Cli::try_parse_from(cli::split_grants(argv)) {
            Ok(cli) => cli,
            Err(e) => {
                let mut text = e.to_string();
                if !text.ends_with('\n') {
                    text.push('\n');
                }
                // clap's own conventions: help and version to stdout and
                // status 0; a usage error to stderr and status 2.
                return match e.kind() {
                    ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => {
                        say(Fd::Stdout, &text);
                        Kind::Exited(0)
                    }
                    _ => {
                        say(Fd::Stderr, &text);
                        Kind::Exited(2)
                    }
                };
            }
        };
        // `drt <file> [args]`, as the shell reads it (`cli::shorthand`).
        if let Command::File(words) = &cli.command {
            match cli::shorthand(words) {
                Ok(run) => cli.command = run,
                Err(e) => {
                    say(Fd::Stderr, &format!("drt: {e}\n"));
                    return Kind::Exited(2);
                }
            }
        }
        let (config, dispatcher) =
            match cli::assemble_under(&cli, self.config.as_ref(), &self.supplied()) {
                Ok(pair) => pair,
                Err(e) => {
                    say(Fd::Stderr, &format!("drt: {e}\n"));
                    return Kind::Exited(1);
                }
            };
        match cli.command {
            Command::File(_) => unreachable!("`cli::shorthand` replaced it with `Run` above"),
            Command::Run {
                ref target,
                file,
                command,
                profile,
                ref args,
            } => {
                use drt_config::resolve::{classify, Explicit, Requested};
                // Same classifier as the shell, so `drt run "print('hi')"` in a
                // page means what it means in a terminal. A page declares no
                // profiles -- it has no root -- so the bare-token rule falls
                // through to a file, which is the right answer here.
                let explicit = match (file, command, profile) {
                    (true, _, _) => Some(Explicit::File),
                    (_, true, _) => Some(Explicit::Code),
                    (_, _, true) => Some(Explicit::Profile),
                    _ => None,
                };
                let requested = match target {
                    Some(token) => classify(token, explicit, &[]),
                    // No argument: the config's own program, as before.
                    None => match &config.root.program {
                        Some(drt_config::Program::Path(p)) => {
                            Requested::File(p.display().to_string())
                        }
                        Some(drt_config::Program::Source(src)) => Requested::Code(src.clone()),
                        None => {
                            say(
                                Fd::Stderr,
                                "drt run: name a program, as an argument or as `program` in the config\n",
                            );
                            return Kind::Exited(1);
                        }
                    },
                };
                let dispatcher = Arc::new(dispatcher);
                let prepared = match requested {
                    Requested::File(path) => drt::run::prepare(
                        Path::new(&path),
                        args.as_deref(),
                        dispatcher.clone(),
                        config::ceiling(&config),
                        config.root.budget,
                        config.root.numeric,
                    ),
                    Requested::Code(source) => drt::run::prepare_source(
                        &source,
                        "=command",
                        args.as_deref(),
                        dispatcher.clone(),
                        config::ceiling(&config),
                        config.root.budget,
                        config.root.numeric,
                    ),
                    // A page has no stdin to pipe and no root to hold a
                    // profile, and a stdlib program is a root's report. Each is
                    // refused by name rather than silently reading as a file.
                    Requested::Stdin => Err("a page has no standard input to read".to_string()),
                    Requested::Profile(name) => Err(format!(
                        "there is no root here, so '{name}' names no profile"
                    )),
                    Requested::Stdlib(name) => {
                        Err(format!("a page carries no stdlib program '{name}'"))
                    }
                    Requested::Default => unreachable!("classify never answers Default"),
                };
                match prepared {
                    Ok(solo) => Kind::Run { solo, dispatcher },
                    Err(e) => {
                        say(Fd::Stderr, &format!("drt run: {e}\n"));
                        Kind::Exited(1)
                    }
                }
            }
            // A page is always on the no-root path: there is no `.drt_root/`
            // in a memory filesystem a page seeded, and consent bounds a root
            // rather than a config. So a profile name here has nothing to name,
            // and saying so beats silently starting something else.
            Command::Start {
                profile: Some(name),
                ..
            } => {
                say(
                    Fd::Stderr,
                    &format!(
                        "drt start: there is no root here, so '{name}' names no profile; \
                         a page runs the config it was given\n"
                    ),
                );
                Kind::Exited(1)
            }
            Command::Start { profile: None, .. } => {
                match drt::start::prepare(&config, dispatcher) {
                    Ok(driver) => Kind::Start(driver),
                    Err(e) => {
                        say(Fd::Stderr, &format!("drt start: {e}\n"));
                        Kind::Exited(1)
                    }
                }
            }
            // The root verbs. A page has no `.drt_root/` -- there is no disk to
            // put one on and no `live/` to copy into -- so each says so rather
            // than appearing to work. `key` is absent for a different reason:
            // a page has nowhere to keep a private key that a page should keep.
            Command::Deploy | Command::Rm | Command::Commit | Command::Key { .. } => {
                say(
                    Fd::Stderr,
                    "drt: that verb acts on a root, and a page has none\n",
                );
                Kind::Exited(1)
            }
            Command::Repl { unsafe_stdlib } => {
                let build = if unsafe_stdlib {
                    Repl::unsealed
                } else {
                    Repl::new
                };
                // `:run` wires a program's connectors from the same
                // backings each command does, inside this session's
                // context, since the line that typed it was fed there.
                let backings = self.backings.clone();
                match build(
                    Arc::new(dispatcher),
                    config::repl_ceiling(&config),
                    config.root.budget,
                ) {
                    Ok(repl) => {
                        say(Fd::Stderr, &format!("{}\n", repl.banner()));
                        Kind::Repl(Box::new(
                            repl.with_run(cli::run_under(&config, move || {
                                make_supplied(&backings)
                            })),
                        ))
                    }
                    Err(e) => {
                        say(Fd::Stderr, &format!("drt repl: {e}\n"));
                        Kind::Exited(1)
                    }
                }
            }
            Command::Buildinfo { json } => {
                say(Fd::Stdout, &cli::buildinfo(json));
                Kind::Exited(0)
            }
            // The same script the native binary prints, for whoever copies it
            // out of the page; nothing in a page sources it.
            Command::Completions { shell } => {
                let mut script = Vec::new();
                cli::completions(shell, &mut script);
                say(Fd::Stdout, &String::from_utf8_lossy(&script));
                Kind::Exited(0)
            }
            // A verb from `drt::verbs::VERBS`. The `web` profile carries no
            // row, so the parser never makes one here; a build that did
            // would be saying a page can run it, and no page can.
            Command::Verb(_) => {
                say(
                    Fd::Stderr,
                    "drt: that verb needs a socket or a terminal of its own, and a page has neither\n",
                );
                Kind::Exited(1)
            }
            Command::Ps(_) => {
                say(
                    Fd::Stderr,
                    "drt ps: reaches a running deployment over its ssh listener (SPEC.md \
                     §13a), and a page has no socket to reach one with\n",
                );
                Kind::Exited(1)
            }
            // The verbs behind native-only features (`tunnel`, `netcheck`,
            // `wg`): absent from a browser build of `drt`, and present when
            // this crate is compiled natively against a fuller one, where
            // they still have no loop to run in here. `relay`, `stun` and
            // `turn` are no longer among them -- they are `start` with a
            // block now, and `start` is refused above, by name.
            #[allow(unreachable_patterns)]
            _ => {
                say(
                    Fd::Stderr,
                    "drt: that verb needs sockets and a runtime of its own, which a terminal \
                     session does not have\n",
                );
                Kind::Exited(1)
            }
        }
    }
}

/// Connectors for one command (or one `:run` program), made from the
/// backings: each gets its own, as each `drt` invocation in a shell would.
fn make_supplied(backings: &BTreeMap<String, Backing>) -> drt::connectors::Supplied {
    backings
        .iter()
        .map(|(family, make)| (family.clone(), make()))
        .collect()
}

// depth: a terminal's filesystem, as the page sees it

/// A terminal's filesystem, beyond what the runtime reads through: what
/// the page seeds and reads back. Paths are absolute, or relative to the
/// working directory.
pub trait PageFs: Backend {
    /// Put a file in, making the directories above it.
    fn put_file(&self, path: &Path, bytes: &[u8]) -> io::Result<()>;
    /// Make a directory and every one above it.
    fn put_dir(&self, path: &Path) -> io::Result<()>;
    /// Make `path` the working directory, making it when it is not there.
    fn change_dir(&self, path: &Path) -> io::Result<()>;
    fn cwd(&self) -> PathBuf;
    /// Every file, by absolute path, in path order.
    fn file_paths(&self) -> io::Result<Vec<PathBuf>>;
}

impl PageFs for MemFs {
    fn put_file(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        self.add_file(path, bytes);
        Ok(())
    }

    fn put_dir(&self, path: &Path) -> io::Result<()> {
        self.add_dir(path);
        Ok(())
    }

    fn change_dir(&self, path: &Path) -> io::Result<()> {
        self.set_cwd(path);
        Ok(())
    }

    fn cwd(&self) -> PathBuf {
        MemFs::cwd(self)
    }

    fn file_paths(&self) -> io::Result<Vec<PathBuf>> {
        Ok(self.files().into_iter().map(|(path, _)| path).collect())
    }
}

/// The seeding calls a host writes by hand, which cannot fail on a
/// `MemFs`: a failure (only a page filesystem has them) panics with what
/// went wrong. The page's own calls (`bindings`) use the fallible ones.
impl dyn PageFs {
    pub fn add_file(&self, path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) {
        let path = path.as_ref();
        self.put_file(path, bytes.as_ref())
            .unwrap_or_else(|e| panic!("putting {}: {e}", path.display()));
    }

    pub fn add_dir(&self, path: impl AsRef<Path>) {
        let path = path.as_ref();
        self.put_dir(path)
            .unwrap_or_else(|e| panic!("making {}: {e}", path.display()));
    }

    pub fn set_cwd(&self, path: impl AsRef<Path>) {
        let path = path.as_ref();
        self.change_dir(path)
            .unwrap_or_else(|e| panic!("changing to {}: {e}", path.display()));
    }
}

// depth: a terminal's context, installed for as long as its command runs

/// What a terminal's command reads through and writes to.
#[derive(Clone)]
struct Context {
    fs: Arc<dyn PageFs>,
    sink: Option<Sink>,
}

impl Context {
    fn enter(&self) -> Entered {
        let fs = drt_platform::fs::install(self.fs.clone());
        let sink = self
            .sink
            .clone()
            .map(|sink| stdio::install_sink(Box::new(move |fd, bytes| sink(fd, bytes))));
        Entered { fs, sink }
    }
}

/// A sink as `drt_platform::stdio` holds it.
type InstalledSink = Box<dyn Fn(Fd, &[u8])>;

/// A terminal's context, installed; what was there before comes back on
/// drop. Nested entries unwind in order, so a sink that runs another
/// terminal's command hands the page back as it found it.
pub struct Entered {
    fs: Option<Arc<dyn Backend>>,
    /// `None`: the context has no sink and left the installed one alone.
    sink: Option<Option<InstalledSink>>,
}

impl Drop for Entered {
    fn drop(&mut self) {
        match self.fs.take() {
            Some(fs) => {
                drt_platform::fs::install(fs);
            }
            None => {
                drt_platform::fs::uninstall();
            }
        }
        match self.sink.take() {
            Some(Some(sink)) => {
                stdio::install_sink(sink);
            }
            Some(None) => {
                stdio::uninstall_sink();
            }
            None => {}
        }
    }
}

/// One command, ticked to completion.
pub struct Session {
    kind: Kind,
    context: Context,
}

enum Kind {
    Run {
        solo: Solo,
        dispatcher: Arc<Dispatcher>,
    },
    /// Boxed: a REPL carries its swarm and what `:run` runs, and a
    /// session that is not one should not pay for it.
    Repl(Box<Repl>),
    Start(DeployDriver),
    Exited(i32),
}

impl Session {
    /// The deployment this session is driving, when it is driving one.
    ///
    /// `Some` only for `drt start`: that is the verb with a swarm. `drt
    /// run` and `drt repl` drive a single instance through `Solo`, so
    /// there is no roster to hand out and `None` is the honest answer
    /// rather than an empty one.
    ///
    /// This exists so a page's Instances panel can show the agents someone
    /// started in its terminal. Without it a `DrtSwarm` and a `DrtTerm`
    /// are two separate worlds with two separate deployments, and a panel
    /// beside a terminal shows everything except what the terminal is
    /// running.
    pub fn deployment_mut(&mut self) -> Option<&mut drt::start::Deployment> {
        match &mut self.kind {
            Kind::Start(driver) => Some(driver.deployment_mut()),
            // The REPL is the root of a swarm of its own, so what it spawns
            // is a roster too.
            Kind::Repl(repl) => Some(repl.deployment_mut()),
            Kind::Run { .. } | Kind::Exited(_) => None,
        }
    }

    /// Install this session's terminal -- its filesystem and sink -- until
    /// the guard drops. `tick` and `feed` do this themselves; a host call
    /// that reaches the runtime some other way (a message pushed into the
    /// deployment, a kill) holds one around the call.
    pub fn enter(&self) -> Entered {
        self.context.enter()
    }

    /// Advance, and say what the page does next. Over sessions answer
    /// [`Step::Exit`] again on every tick.
    pub fn tick(&mut self) -> Step {
        let _entered = self.context.enter();
        let step = match &mut self.kind {
            Kind::Exited(status) => return Step::Exit(*status),
            Kind::Run { solo, dispatcher } => {
                let next = solo.tick(None);
                match drt::run::settle(&next, dispatcher) {
                    None => match next {
                        Next::Sleep(d) => Step::Sleep(d),
                        // `settle` returns `None` only for a sleep.
                        _ => Step::Exit(1),
                    },
                    Some(Ok(status)) => Step::Exit(i32::from(status)),
                    Some(Err(why)) => {
                        say(Fd::Stderr, &format!("drt run: {why}\n"));
                        Step::Exit(i32::from(drt::run::EXIT_FAILED))
                    }
                }
            }
            Kind::Repl(repl) => match repl.tick() {
                Next::Sleep(d) => Step::Sleep(d),
                Next::Input => Step::Input {
                    continuing: repl.continuing(),
                    busy: repl.busy(),
                },
                Next::Done(_) => Step::Exit(0),
                Next::Failed(why) => {
                    say(Fd::Stderr, &format!("drt repl: {why}\n"));
                    Step::Exit(1)
                }
                Next::Stuck { .. } => {
                    say(
                        Fd::Stderr,
                        "drt repl: the repl parked on something the terminal cannot wake\n",
                    );
                    Step::Exit(1)
                }
            },
            Kind::Start(driver) => {
                match driver.tick() {
                    Next::Sleep(d) => Step::Sleep(d),
                    Next::Done(_) => match drt::run::finish(driver.dispatcher()) {
                        Ok(()) => Step::Exit(0),
                        Err(why) => {
                            say(Fd::Stderr, &format!("drt start: {why}\n"));
                            Step::Exit(1)
                        }
                    },
                    Next::Failed(why) => {
                        say(Fd::Stderr, &format!("drt start: {why}\n"));
                        Step::Exit(1)
                    }
                    Next::Input | Next::Stuck { .. } => {
                        say(Fd::Stderr, "drt start: the deployment asked for something a swarm never asks for\n");
                        Step::Exit(1)
                    }
                }
            }
        };
        if let Step::Exit(status) = step {
            self.kind = Kind::Exited(status);
        }
        step
    }

    /// Feed the REPL one line as a person typed it: a colon command the
    /// REPL answers itself (`:help`, `:run <path>`, ...; `drt::repl`'s
    /// `META_HELP`) or source for the guest. Returns whether anything was
    /// sent or run (a blank line outside a continuation is not). Only a
    /// `repl` session takes input.
    pub fn feed(&mut self, line: &str) -> Result<bool, String> {
        let _entered = self.context.enter();
        match &mut self.kind {
            Kind::Repl(repl) => repl.line(line),
            _ => Err("this session takes no input".into()),
        }
    }

    /// Stop the program the REPL's `:run` started, if one is running, and
    /// say whether there was one: what ^C means while it has the
    /// terminal. The REPL itself goes on.
    pub fn interrupt(&mut self) -> bool {
        let _entered = self.context.enter();
        match &mut self.kind {
            Kind::Repl(repl) => repl.interrupt(),
            _ => false,
        }
    }

    /// Whether the REPL's next line continues an unfinished one.
    pub fn continuing(&self) -> bool {
        match &self.kind {
            Kind::Repl(repl) => repl.continuing(),
            _ => false,
        }
    }

    pub fn is_over(&self) -> bool {
        matches!(self.kind, Kind::Exited(_))
    }

    /// The names the guest last said were in scope, for Tab.
    ///
    /// §5's snapshot: `Repl` refreshes it after every accepted line, and
    /// the host hands it to the editor, whose `Completer` is synchronous
    /// on purpose. Not a repl session: nothing to complete.
    pub fn names(&self) -> Vec<String> {
        match &self.kind {
            Kind::Repl(repl) => {
                let names = repl.names();
                let names = names.lock().unwrap_or_else(|e| e.into_inner());
                names.clone()
            }
            _ => Vec::new(),
        }
    }

    /// What the REPL session has defined, as JSON (`Repl::variables`):
    /// `[]` for anything but a repl session.
    pub fn variables(&self) -> String {
        match &self.kind {
            Kind::Repl(repl) => repl.variables().to_string(),
            _ => "[]".into(),
        }
    }

    /// Throw away an unfinished line, the way Ctrl+C does natively.
    pub fn abandon(&mut self) {
        let _entered = self.context.enter();
        if let Kind::Repl(repl) = &mut self.kind {
            repl.abandon();
        }
    }
}

fn say(fd: Fd, text: &str) {
    let _ = stdio::Stream(fd).write_all(text.as_bytes());
}
