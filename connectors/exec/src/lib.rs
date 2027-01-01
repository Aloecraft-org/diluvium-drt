//! The exec connector: `host:exec/run`, the honest escape hatch (SPEC.md §7).
//!
//! ```text
//!   exec/run {argv = {...}, stdin?, timeout_ms?, cwd?}
//!            -> {status = n, stdout = "...", stderr = "..."}
//! ```
//!
//! The contract is `host/dhost_exec.c`'s, kept to the sentence, so a program
//! written against `diluvium-host` runs here unchanged. Granting exec is
//! leaving the sandbox -- GUARANTEES.md says it in those words -- so the
//! surface here is the *bounding*, because the instruction budget cannot
//! reach a subprocess:
//!
//! - **No shell, by construction.** `argv` is a vector handed to exec, so
//!   there is no string a quote can escape from. A program that wants a
//!   shell asks for one by name, visibly: `{"sh", "-c", ...}`.
//! - **A wall-clock deadline.** The scope caps it, a call may ask for less,
//!   and a child still running at the deadline is killed -- SIGKILL, because
//!   the polite signal would be a negotiation with a runaway -- and the call
//!   answers `error`. The kill sweeps the child's whole process *group*, and
//!   so does every exit from the call: `exec/run` is a bounded request and
//!   reply, and nothing it starts outlives it. A program that wants a daemon
//!   wants a supervisor, not an escape hatch.
//! - **An output cap on each stream**, and on stdin. Past it the child is
//!   killed and the call answers `error`: refused rather than truncated, like
//!   every other cap in this tree.
//!
//! A nonzero exit is **not** an error: `{status = 1}` is the child's answer,
//! read the way a shell script reads `$?`, and a program that does not exist
//! is `{status = 127}`, the shell's own convention. `error` is reserved for
//! the call itself failing: the deadline, a cap, a malformed request.
//!
//! **One DRT addition, and it is the scope doing its job:** `allow`, the
//! programs a call may start. The C host's config has nowhere to put one, so
//! there `host:exec/run` was every program on the box. Here a scope may name
//! them, and a call naming anything else is refused by name. Absent, the
//! behaviour is the C host's: any program `PATH` finds.
//!
//! **A running child holds up only the program that called it.** The body
//! is `std::process`, which has no future to await, so [`ExecConnector`]
//! runs it on a thread of its own and answers with a future the hostcall
//! pump parks (`doc/Wasm.md` M3), the shape `rest`, `ssh` and `ssmtp`
//! already have. The caller waits for its reply as it waits for any other;
//! every other program in the deployment keeps running. Each call in flight
//! is one thread, bounded by the deadline. A caller that dies or is stopped
//! drops the future, and dropping it kills the child's tree at the next
//! wait-loop pass rather than at the deadline.
//!
//! What the child inherits: the environment, and nothing above the three
//! standard descriptors. Rust opens everything close-on-exec -- files,
//! sockets, the listener's and SQLite's alike -- so the C host's
//! close-everything sweep has no work to do here; `SIGPIPE` is reset to its
//! default in the child by `std`, as `dhost_exec.c` resets it by hand.
//!
//! Replay: the reply is a message like any other, logged and replayed. A
//! replay does **not** re-run the subprocess.
//!
//! # Windows, and the four places it is not unix
//!
//! This connector was unix-only until the deadline's kill became
//! `drt_platform::process::Tree` -- a process group there, a Job Object
//! here -- which was the whole of the `compile_error!` that used to stand
//! at the top of this file. What remains are four differences that are
//! real rather than incidental, each spelled once in the block below and
//! nowhere else, so the body of the connector reads the same on both:
//!
//! 1. **`argv` is bytes on unix and text on Windows.** `exec` takes bytes
//!    and a path is not text, so the wire type stays `bin`. Windows passes
//!    a program UTF-16, so an entry that is not UTF-8 is refused by name
//!    rather than guessed at: a host that guessed would start a different
//!    program than the one it was given.
//! 2. **`argv[0]` is not separable from the program.** Unix hands the
//!    child whatever name the guest wrote, as `execvp` does. Windows has
//!    no such call: the child sees the file it was started from. A guest
//!    that inspects `argv[0]` sees the resolved path there and the name it
//!    asked for on unix.
//! 3. **There is no executable bit.** Unix checks `0o111`. Windows decides
//!    by extension, so the check is "a file that exists", and the `PATH`
//!    search tries `PATHEXT`'s suffixes the way the shell does -- which is
//!    also why `allow` naming `foo` and a call asking for `foo` can resolve
//!    to `foo.exe`, compared after canonicalisation as every other entry is.
//! 4. **An exit is a code, never a signal.** `128 + signo` is a unix
//!    answer; on Windows a terminated child reports the code its killer
//!    passed, and a swept tree reports `Tree`'s.

use std::ffi::{OsStr, OsString};
use std::future::Future;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::{Child, Command, Stdio};

use drt_platform::process::Tree;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;

use drt_caps::{Scope, ScopeType};
use drt_connector::{CallError, CallResult, Connector};

// ---------------------------------------------------------------------------
// Surface. [`ExecConnector`] answers exactly one call, `exec/run`, under the
// scope [`ExecScopeType`] describes; there is no dispatch beyond that call.
// The values below are the bounds a deployment tunes.
//
// Fan-out: `platform`, below, is the one place this file is `cfg`-gated --
// the four differences the header lists, one function each. Nothing else in
// this file may name a target.
// ---------------------------------------------------------------------------

/// The ceiling on a call's wall-clock deadline when the scope states none:
/// `dhost.c`'s default. A call may ask for less, never more.
const DEFAULT_MAX_TIMEOUT_MS: u64 = 10_000;
/// The cap on each output stream, and on stdin, when the scope states none:
/// 1 MiB, `dhost.c`'s default.
const DEFAULT_MAX_OUTPUT_BYTES: u64 = 1024 * 1024;
/// `EXEC_MAX_ARGS` in `dhost_exec.c`.
const MAX_ARGS: usize = 64;
/// The shell's convention for a program that could not be started.
const EXIT_NOT_FOUND: i64 = 127;
/// How often the wait loop looks for the child's exit; `dhost_exec.c`'s
/// `nanosleep` between `waitpid` calls.
const REAP_POLL: Duration = Duration::from_millis(2);
/// How long, after the child has exited and its group has been swept, the
/// readers get to reach end-of-file before the call answers with what they
/// hold. A descendant that escaped the group (`setsid`) can keep the pipes
/// open forever; the C host answers with what is buffered at exit, and this
/// is that, with one scheduler's worth of slack.
const EXIT_DRAIN_GRACE: Duration = Duration::from_millis(50);
/// Where a program is looked up when the environment names no `PATH`, the
/// way `execvp` falls back. Windows always has one, and the fallback there
/// is the pair of directories a bare system guarantees.
#[cfg(unix)]
const DEFAULT_PATH: &str = "/usr/bin:/bin";
#[cfg(windows)]
const DEFAULT_PATH: &str = r"C:\Windows\system32;C:\Windows";

/// The connector. Stateless: every bound comes from the scope on each call.
#[derive(Default)]
pub struct ExecConnector;

impl ExecConnector {
    pub fn new() -> Self {
        ExecConnector
    }
}

// depth: the scope, and its startup validation

/// What the deployment bounds: the deadline ceiling, the byte cap, and --
/// DRT's own -- the programs a call may start. Field names are `dhost.c`'s,
/// so `connectors.exec = { max_timeout_ms = ..., max_output_bytes = ... }`
/// in a `.host.lua` loads unchanged, and `exec = true` is the same as no
/// scope at all: every bound at its default.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ExecScope {
    #[serde(default)]
    max_timeout_ms: Option<u64>,
    #[serde(default)]
    max_output_bytes: Option<u64>,
    /// Absolute paths. Compared after symlinks are resolved on both sides,
    /// so `/bin/sh` still matches on a box where `/bin` is `/usr/bin` --
    /// and, the same coin, a busybox that links every name to one binary
    /// allows every name that binary answers to.
    #[serde(default)]
    allow: Option<Vec<PathBuf>>,
}

impl ExecScope {
    fn parse(scope: Option<&Scope>) -> Result<Self, String> {
        let Some(Scope(value)) = scope else {
            return Ok(ExecScope::default());
        };
        if !value.is_map() {
            return Err("scope must be a table of bounds".into());
        }
        let parsed: ExecScope = rmpv::ext::from_value(value.clone())
            .map_err(|e| format!("scope does not parse: {e}"))?;
        if parsed.max_timeout_ms == Some(0) {
            return Err("max_timeout_ms of 0 would refuse every call".into());
        }
        if parsed.max_output_bytes == Some(0) {
            return Err("max_output_bytes of 0 would refuse every call".into());
        }
        // Checked at startup, by name: a program the allow list names must
        // be there, so a typo is a refusal at boot and not a 127 at 3am.
        for entry in parsed.allow.iter().flatten() {
            if !entry.is_absolute() {
                return Err(format!(
                    "allow entries are absolute paths; '{}' is not",
                    entry.display()
                ));
            }
            let resolved = std::fs::canonicalize(entry).map_err(|e| {
                format!(
                    "allow names '{}', which cannot be resolved: {e}",
                    entry.display()
                )
            })?;
            if !is_executable_file(&resolved) {
                return Err(format!(
                    "allow names '{}', which is not an executable file",
                    entry.display()
                ));
            }
        }
        Ok(parsed)
    }

    fn max_timeout_ms(&self) -> u64 {
        self.max_timeout_ms.unwrap_or(DEFAULT_MAX_TIMEOUT_MS)
    }

    fn max_output_bytes(&self) -> u64 {
        self.max_output_bytes.unwrap_or(DEFAULT_MAX_OUTPUT_BYTES)
    }
}

struct ExecScopeType;

impl ScopeType for ExecScopeType {
    fn describe(&self) -> &str {
        "{max_timeout_ms?, max_output_bytes?, allow?}, or no scope for the defaults"
    }

    fn validate(&self, scope: Option<&Scope>) -> Result<(), String> {
        ExecScope::parse(scope).map(|_| ())
    }
}

// depth: the request, read against the scope's bounds

struct RunArgs {
    /// The vector, bytes each: a path is not text, and exec takes bytes.
    argv: Vec<Vec<u8>>,
    stdin: Vec<u8>,
    /// Resolved: the call's ask, or the scope's ceiling.
    timeout_ms: u64,
    cwd: Option<PathBuf>,
}

const VECTOR_NOT_SHELL: &str =
    "args.argv must be a non-empty array of strings (a vector, not a shell string)";

fn parse_args(args: Option<rmpv::Value>, scope: &ExecScope) -> Result<RunArgs, String> {
    let Some(args) = args else {
        return Err("args.argv must be the command vector".into());
    };
    let Some(rmpv::Value::Array(items)) = field(&args, "argv") else {
        return Err(VECTOR_NOT_SHELL.into());
    };
    if items.is_empty() {
        return Err(VECTOR_NOT_SHELL.into());
    }
    if items.len() > MAX_ARGS {
        return Err(format!("argv is longer than the host's bound ({MAX_ARGS})"));
    }
    let mut argv = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        match string_bytes(item) {
            Some(bytes) if !bytes.contains(&0) => argv.push(bytes.to_vec()),
            _ => return Err(format!("argv[{}] is not a plain string", i + 1)),
        }
    }

    let cap = scope.max_output_bytes();
    let stdin = match field(&args, "stdin") {
        None | Some(rmpv::Value::Nil) => Vec::new(),
        Some(value) => string_bytes(value)
            .ok_or_else(|| "stdin must be a string".to_string())?
            .to_vec(),
    };
    if stdin.len() as u64 > cap {
        return Err(format!(
            "stdin is bigger than this deployment's byte cap ({cap})"
        ));
    }

    let ceiling = scope.max_timeout_ms();
    let timeout_ms = match field(&args, "timeout_ms") {
        None | Some(rmpv::Value::Nil) => ceiling,
        Some(value) => {
            let Some(asked) = value.as_i64().filter(|n| *n > 0) else {
                return Err("timeout_ms must be a positive integer".into());
            };
            if asked as u64 > ceiling {
                return Err(format!(
                    "timeout_ms passed the host's ceiling ({ceiling} ms); a call may ask \
                     for less, never more"
                ));
            }
            asked as u64
        }
    };

    let cwd = match field(&args, "cwd") {
        None | Some(rmpv::Value::Nil) => None,
        Some(value) => match string_bytes(value) {
            // An empty cwd is no cwd, as `dhost_exec.c` reads it.
            Some([]) => None,
            Some(bytes) if !bytes.contains(&0) => {
                Some(PathBuf::from(os_arg(bytes, 0).map_err(|_| {
                    "cwd is not UTF-8, and this platform takes a path as text".to_string()
                })?))
            }
            _ => return Err("cwd must be a plain string".into()),
        },
    };

    Ok(RunArgs {
        argv,
        stdin,
        timeout_ms,
        cwd,
    })
}

fn field<'a>(map: &'a rmpv::Value, name: &str) -> Option<&'a rmpv::Value> {
    map.as_map()?
        .iter()
        .find(|(k, _)| k.as_str() == Some(name))
        .map(|(_, v)| v)
}

/// The bytes of a msgpack `str` or `bin`. The guest's codec reads both into
/// one token, so both are accepted here; `dhost_exec.c` sees them as one.
fn string_bytes(value: &rmpv::Value) -> Option<&[u8]> {
    match value {
        rmpv::Value::String(s) => Some(s.as_bytes()),
        rmpv::Value::Binary(b) => Some(b),
        _ => None,
    }
}

// depth: finding the program, and the allow list

enum Resolved {
    Program(PathBuf),
    /// What `execvp` would have failed on: answered as `{status = 127}`.
    NotFound,
}

fn resolve_program(args: &RunArgs, scope: &ExecScope) -> Result<Resolved, String> {
    let argv0_os = os_arg(&args.argv[0], 1)?;
    let argv0 = Path::new(&argv0_os);
    let program = if looks_like_path(&args.argv[0]) {
        // A path. `dhost_exec.c` chdirs and then execs, so a relative one
        // is relative to `cwd`; joining here is that, spelled out.
        match (&args.cwd, argv0.is_relative()) {
            (Some(cwd), true) => cwd.join(argv0),
            _ => argv0.to_path_buf(),
        }
    } else if scope.allow.is_some() {
        // A name. The allow list needs the file `PATH` would have found in
        // order to compare it, so the lookup happens here rather than in
        // the child.
        match find_on_path(argv0) {
            Some(found) => found,
            None => return Ok(Resolved::NotFound),
        }
    } else {
        // A name and no allow list: the C host's behaviour exactly, the
        // `PATH` search left to exec itself.
        return Ok(Resolved::Program(argv0.to_path_buf()));
    };
    if let Some(allow) = &scope.allow {
        let Ok(canonical) = std::fs::canonicalize(&program) else {
            return Ok(Resolved::NotFound);
        };
        let permitted = allow
            .iter()
            .any(|entry| std::fs::canonicalize(entry).is_ok_and(|e| e == canonical));
        if !permitted {
            return Err(format!(
                "'{}' is outside this scope's allow list; a program may start only what \
                 the deployment allows",
                String::from_utf8_lossy(&args.argv[0])
            ));
        }
    }
    Ok(Resolved::Program(program))
}

fn find_on_path(name: &Path) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_else(|| OsString::from(DEFAULT_PATH));
    std::env::split_paths(&path)
        .flat_map(|dir| candidates_in(&dir, name))
        .find(|candidate| is_executable_file(candidate))
}

// depth: the platform block -- the four differences, and nothing else in
// this file may name a target.

/// One `argv` entry as this platform hands it to a program.
///
/// `which` is the guest's own index, so a refusal names the entry the
/// guest wrote rather than the one this loop is on.
#[cfg(unix)]
fn os_arg(bytes: &[u8], _which: usize) -> Result<OsString, String> {
    use std::os::unix::ffi::OsStringExt;
    Ok(OsString::from_vec(bytes.to_vec()))
}

#[cfg(windows)]
fn os_arg(bytes: &[u8], which: usize) -> Result<OsString, String> {
    match std::str::from_utf8(bytes) {
        Ok(text) => Ok(OsString::from(text)),
        // Refused rather than lossily converted. A replacement character
        // in a path is a different path, and starting a different program
        // than the one named is the one outcome this connector must never
        // have.
        Err(_) => Err(format!(
            "argv[{which}] is not UTF-8, and this platform passes a program UTF-16 rather \
             than bytes; a host that guessed at an encoding could start a different \
             program than the one named"
        )),
    }
}

/// `argv[0]`, which unix hands over as the guest wrote it and Windows
/// cannot separate from the file the child was started from.
#[cfg(unix)]
fn set_arg0(command: &mut Command, argv0: &OsStr) {
    use std::os::unix::process::CommandExt;
    command.arg0(argv0);
}

#[cfg(windows)]
fn set_arg0(_command: &mut Command, _argv0: &OsStr) {
    // Nothing to do, and nothing to refuse: `CreateProcess` takes one
    // command line and the child parses its own name out of it. A guest
    // that reads `argv[0]` sees the resolved program here.
}

/// Whether a file can be started. Unix asks the mode; Windows has no
/// executable bit and decides by extension, so the honest question there
/// is whether the file is there at all.
#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(windows)]
fn is_executable_file(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|m| m.is_file())
        .unwrap_or(false)
}

/// The errors `execvp` (or the `chdir` before it) fails with, which
/// `dhost_exec.c` answers as `_exit(127)`. Anything else -- no descriptors,
/// no memory, no process -- is the host failing, and is an `error`.
#[cfg(unix)]
fn could_not_exec(e: &std::io::Error) -> bool {
    matches!(
        e.raw_os_error(),
        Some(
            libc::ENOENT
                | libc::ENOTDIR
                | libc::EACCES
                | libc::EPERM
                | libc::ENOEXEC
                | libc::ELOOP
                | libc::ENAMETOOLONG
                | libc::E2BIG
                | libc::EISDIR
                | libc::ETXTBSY
        )
    )
}

/// The same question on Windows, asked of `CreateProcess`'s failures.
///
/// By kind rather than by number where a kind exists, and by number for
/// the two that have none: `ERROR_BAD_EXE_FORMAT` is a file that is not a
/// program, which is `ENOEXEC`, and `ERROR_DIRECTORY_NOT_SUPPORTED` is
/// `EISDIR`. Together these are the same sentence the unix list is: the
/// program could not be started, so the answer is 127 and not an error.
#[cfg(windows)]
fn could_not_exec(e: &std::io::Error) -> bool {
    /// `ERROR_BAD_EXE_FORMAT`: the file is not a program.
    const BAD_EXE_FORMAT: i32 = 193;
    /// `ERROR_DIRECTORY_NOT_SUPPORTED`: the name is a directory.
    const DIRECTORY_NOT_SUPPORTED: i32 = 336;
    matches!(e.kind(), ErrorKind::NotFound | ErrorKind::PermissionDenied)
        || matches!(
            e.raw_os_error(),
            Some(BAD_EXE_FORMAT) | Some(DIRECTORY_NOT_SUPPORTED)
        )
}

/// Whether `argv[0]` names a path rather than a program to look up.
///
/// Unix asks for a slash, as `execvp` does. Windows takes either
/// separator and also a drive-qualified name, which has no separator at
/// all in `C:foo`.
#[cfg(unix)]
fn looks_like_path(argv0: &[u8]) -> bool {
    argv0.contains(&b'/')
}

#[cfg(windows)]
fn looks_like_path(argv0: &[u8]) -> bool {
    argv0.contains(&b'/') || argv0.contains(&b'\\') || matches!(argv0, [_, b':', ..])
}

/// The names to try for one `PATH` directory and one program name.
///
/// Unix tries the name. Windows tries the name and then each suffix in
/// `PATHEXT`, which is how every Windows shell turns `foo` into `foo.exe`
/// -- and skipping it would make a call for `foo` a 127 on a box where
/// `foo.exe` is right there.
#[cfg(unix)]
fn candidates_in(dir: &Path, name: &Path) -> Vec<PathBuf> {
    vec![dir.join(name)]
}

#[cfg(windows)]
fn candidates_in(dir: &Path, name: &Path) -> Vec<PathBuf> {
    /// What a bare Windows install sets, for the case where nothing does.
    const DEFAULT_PATHEXT: &str = ".COM;.EXE;.BAT;.CMD";
    let joined = dir.join(name);
    let mut out = vec![joined.clone()];
    let pathext = std::env::var_os("PATHEXT").unwrap_or_else(|| OsString::from(DEFAULT_PATHEXT));
    for ext in pathext
        .to_string_lossy()
        .split(';')
        .filter(|e| !e.is_empty())
    {
        let mut with = joined.clone().into_os_string();
        with.push(ext);
        out.push(PathBuf::from(with));
    }
    out
}

/// The exit a child reports. Unix may answer with a signal, which
/// `dhost_exec.c` reports as `128 + signo`; Windows has only a code.
#[cfg(unix)]
fn status_of(exit: &std::process::ExitStatus) -> i64 {
    use std::os::unix::process::ExitStatusExt;
    exit.code()
        .map(i64::from)
        .or_else(|| exit.signal().map(|sig| 128 + i64::from(sig)))
        .unwrap_or(-1)
}

#[cfg(windows)]
fn status_of(exit: &std::process::ExitStatus) -> i64 {
    exit.code().map(i64::from).unwrap_or(-1)
}

// depth: the run, under one deadline

/// One stream, read on its own thread into a capped buffer, so neither a
/// full pipe nor a silent one can hold the deadline hostage.
struct Capped {
    buf: Mutex<Vec<u8>>,
    cap: usize,
    tripped: AtomicBool,
    done: AtomicBool,
}

impl Capped {
    fn pump(mut source: impl Read + Send + 'static, cap: usize) -> Arc<Capped> {
        let sink = Arc::new(Capped {
            buf: Mutex::new(Vec::new()),
            cap,
            tripped: AtomicBool::new(false),
            done: AtomicBool::new(false),
        });
        let inner = Arc::clone(&sink);
        thread::spawn(move || {
            let mut chunk = [0u8; 4096];
            loop {
                match source.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        let mut buf = inner.buf.lock().unwrap_or_else(|p| p.into_inner());
                        if buf.len() + n > inner.cap {
                            inner.tripped.store(true, Ordering::SeqCst);
                            break;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            inner.done.store(true, Ordering::SeqCst);
        });
        sink
    }

    fn tripped(&self) -> bool {
        self.tripped.load(Ordering::SeqCst)
    }

    fn done(&self) -> bool {
        self.done.load(Ordering::SeqCst)
    }

    fn take(&self) -> Vec<u8> {
        std::mem::take(&mut *self.buf.lock().unwrap_or_else(|p| p.into_inner()))
    }
}

/// Which stream passed its cap, stdout first, as `dhost_exec.c` checks them.
fn tripped(out: &Capped, err: &Capped) -> Option<&'static str> {
    if out.tripped() {
        Some("stdout")
    } else if err.tripped() {
        Some("stderr")
    } else {
        None
    }
}

fn reap(child: &mut Child) {
    let _ = child.wait();
}

fn run(scope: &ExecScope, args: RunArgs, cancel: &AtomicBool) -> Result<rmpv::Value, String> {
    let cap = scope.max_output_bytes() as usize;
    let program = match resolve_program(&args, scope)? {
        Resolved::Program(program) => program,
        Resolved::NotFound => return Ok(reply(EXIT_NOT_FOUND, Vec::new(), Vec::new())),
    };

    let mut command = Command::new(&program);
    let argv0 = os_arg(&args.argv[0], 1)?;
    // The program sees the name the guest gave it, where the platform can
    // say it apart from the file; see the header's second difference.
    set_arg0(&mut command, &argv0);
    for (i, arg) in args.argv[1..].iter().enumerate() {
        command.arg(os_arg(arg, i + 2)?);
    }
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cwd) = &args.cwd {
        command.current_dir(cwd);
    }
    // Started as a tree, so the deadline can kill everything the program
    // starts and not just the program. Holding `tree` is what keeps that
    // promise; dropping it sweeps, so every `return` below is covered
    // whether or not it swept first.
    let (mut child, tree) = match Tree::spawn(&mut command) {
        Ok(started) => started,
        Err(e) if could_not_exec(&e) => return Ok(reply(EXIT_NOT_FOUND, Vec::new(), Vec::new())),
        Err(e) => return Err(format!("the child would not start: {e}")),
    };
    let deadline = Instant::now() + Duration::from_millis(args.timeout_ms);

    // stdin on its own thread: a child that never reads must not hold the
    // deadline, and a write failing is the child closing its side, which
    // ends the feeding the way `dhost_exec.c`'s `stdin_off = stdin_len` does.
    let stdin_pipe = child.stdin.take();
    if args.stdin.is_empty() {
        drop(stdin_pipe);
    } else {
        let bytes = args.stdin;
        thread::spawn(move || {
            if let Some(mut pipe) = stdin_pipe {
                let _ = pipe.write_all(&bytes);
            }
        });
    }
    let out = Capped::pump(child.stdout.take().expect("stdout was piped"), cap);
    let err = Capped::pump(child.stderr.take().expect("stderr was piped"), cap);

    let exit = loop {
        if let Some(stream) = tripped(&out, &err) {
            tree.sweep();
            reap(&mut child);
            return Err(format!(
                "{stream} passed this deployment's byte cap ({cap}); the child was killed, \
                 the output refused"
            ));
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(e) => {
                tree.sweep();
                reap(&mut child);
                return Err(format!("waiting on the child failed: {e}"));
            }
        }
        if cancel.load(Ordering::Relaxed) {
            tree.sweep();
            reap(&mut child);
            return Err("the caller stopped waiting; the child was killed".into());
        }
        if Instant::now() >= deadline {
            tree.sweep();
            reap(&mut child);
            return Err(format!(
                "the child was killed at the {} ms deadline",
                args.timeout_ms
            ));
        }
        thread::sleep(REAP_POLL);
    };

    // The child is gone. Its tree may still hold descendants writing to
    // its pipes -- `sh -c "server &"` -- and nothing exec/run starts
    // outlives it, so the tree is swept on this path as on every other.
    tree.sweep();
    // Then what the pipes hold. End-of-file arrives at once when nothing
    // else has them open; a descendant that escaped the group keeps them,
    // and then the answer is what was buffered at exit, as the C host's is.
    let grace = Instant::now() + EXIT_DRAIN_GRACE;
    while !(out.done() && err.done()) && Instant::now() < grace {
        thread::sleep(REAP_POLL);
    }
    if let Some(stream) = tripped(&out, &err) {
        return Err(format!(
            "{stream} passed this deployment's byte cap ({cap}); the output is refused"
        ));
    }
    Ok(reply(status_of(&exit), out.take(), err.take()))
}

/// `{status, stdout, stderr}`. The streams travel as msgpack `str` when
/// they are text and `bin` when they are not; the guest reads both as one
/// string, and `dhost_exec.c`'s `str` is byte-identical for text.
fn reply(status: i64, stdout: Vec<u8>, stderr: Vec<u8>) -> rmpv::Value {
    rmpv::Value::Map(vec![
        ("status".into(), rmpv::Value::from(status)),
        ("stdout".into(), text_or_bytes(stdout)),
        ("stderr".into(), text_or_bytes(stderr)),
    ])
}

fn text_or_bytes(bytes: Vec<u8>) -> rmpv::Value {
    match String::from_utf8(bytes) {
        Ok(text) => rmpv::Value::from(text),
        Err(e) => rmpv::Value::Binary(e.into_bytes()),
    }
}

#[async_trait::async_trait]
impl Connector for ExecConnector {
    fn scope_type(&self) -> Box<dyn ScopeType> {
        Box::new(ExecScopeType)
    }

    async fn call(
        &self,
        call: &str,
        args: Option<rmpv::Value>,
        scope: Option<&Scope>,
    ) -> CallResult {
        // `dhost_exec.c` answers a call outside its surface with `denied`;
        // here that word is the dispatcher's alone, so this is an `error`,
        // as every other DRT connector answers it.
        if call != "exec/run" {
            return Err(CallError::new(format!(
                "the exec connector answers 'exec/run'; '{call}' is not it"
            )));
        }
        let scope = ExecScope::parse(scope).map_err(CallError::new)?;
        let args = parse_args(args, &scope).map_err(CallError::new)?;
        OffThread::start(scope, args)
            .map_err(CallError::new)?
            .await
            .map_err(CallError::new)
    }
}

// depth: the call off the drive thread -- one thread per call, its answer
// handed back through a slot the pump's future polls.

/// `run`'s answer, as the thread hands it back.
type Answer = Result<rmpv::Value, String>;

/// What the thread and the future share: the answer once there is one, the
/// waker of the last poll, and the flag a dropped future raises.
struct Handoff {
    state: Mutex<(Option<Answer>, Option<Waker>)>,
    cancel: AtomicBool,
}

/// The future `exec/run` answers with. Ready when the thread has finished
/// `run`; dropped early, it raises `cancel`, which `run`'s wait loop reads.
struct OffThread(Arc<Handoff>);

impl OffThread {
    fn start(scope: ExecScope, args: RunArgs) -> Result<Self, String> {
        let shared = Arc::new(Handoff {
            state: Mutex::new((None, None)),
            cancel: AtomicBool::new(false),
        });
        let theirs = Arc::clone(&shared);
        thread::Builder::new()
            .name("drt-exec".into())
            .spawn(move || {
                let answer = run(&scope, args, &theirs.cancel);
                let waker = {
                    let mut state = theirs.state.lock().unwrap_or_else(|e| e.into_inner());
                    state.0 = Some(answer);
                    state.1.take()
                };
                if let Some(waker) = waker {
                    waker.wake();
                }
            })
            .map_err(|e| format!("no thread to run the child on: {e}"))?;
        Ok(OffThread(shared))
    }
}

impl Future for OffThread {
    type Output = Answer;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        match state.0.take() {
            Some(answer) => Poll::Ready(answer),
            None => {
                state.1 = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
}

impl Drop for OffThread {
    fn drop(&mut self) {
        self.0.cancel.store(true, Ordering::Relaxed);
    }
}
