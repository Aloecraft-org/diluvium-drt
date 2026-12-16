//! A program's own exit status: the `exit {code}` call, which `drt run`,
//! `drt <file>` and the REPL's `:run` answer. Each test runs the real
//! binary, because the thing under test is the status a process ends with.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn drt() -> Command {
    Command::new(env!("CARGO_BIN_EXE_drt"))
}

fn write(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n")
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n")
}

/// Runs `source` as `prog.dlua` in a directory of its own, with `before`
/// ahead of the file's name on the command line.
fn run(source: &str, before: &[&str]) -> Output {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("prog.dlua"), source);
    drt()
        .current_dir(dir.path())
        .args(before)
        .arg("prog.dlua")
        .output()
        .unwrap()
}

/// The status is the process's, and the program stops where it asked:
/// nothing after the call runs, and nothing is said on stderr, since a
/// program that chose its status has not failed in a way drt can describe.
#[test]
fn a_program_ends_with_the_status_it_asks_for() {
    for before in [&[][..], &["run"][..]] {
        let out = run(
            "print('before')\nhost.call('exit', {code = 3})\nprint('after')\n",
            before,
        );
        assert_eq!(out.status.code(), Some(3), "{before:?}: {}", stderr(&out));
        assert_eq!(stdout(&out), "before\n", "{before:?}");
        assert_eq!(stderr(&out), "", "{before:?}");
    }
}

/// Zero is a status like any other: the program still stops at the call.
#[test]
fn a_status_of_zero_ends_the_program_where_it_asked() {
    let out = run("host.call('exit', {code = 0})\nerror('not reached')\n", &[]);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(stderr(&out), "");
}

/// A status a process cannot report, or none, is an `error` reply and the
/// program runs on: it is not ended with a status it did not ask for.
#[test]
fn a_status_out_of_range_is_refused_and_the_program_runs_on() {
    let out = run(
        "for _, args in pairs({{code = 256}, {code = -1}, {code = 1.5}, {code = '2'}, {}}) do\n\
           local value, status, detail = host.try('exit', args)\n\
           print(status, detail)\n\
         end\n\
         print('still here')\n",
        &[],
    );
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let refused = "error\texit takes {code}, a whole number from 0 to 255\n";
    assert_eq!(
        stdout(&out),
        format!("{}still here\n", refused.repeat(5)),
        "{}",
        stderr(&out)
    );
}

/// Ending is not reaching: a ceiling that names one capability and not
/// `exit` still lets the program end with a status, while a call it does
/// not hold is denied as before.
#[test]
fn the_call_needs_no_grant() {
    let dir = tempfile::tempdir().unwrap();
    write(
        &dir.path().join("drt.json"),
        r#"{"caps": [{"capability": "host:time"}]}"#,
    );
    write(
        &dir.path().join("prog.dlua"),
        "local _, status = host.try('crypto/random', {bytes = 4})\n\
         print(status)\n\
         host.call('exit', {code = 7})\n",
    );
    let out = drt()
        .current_dir(dir.path())
        .args(["--config", "drt.json", "run", "prog.dlua"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(7), "{}", stderr(&out));
    assert_eq!(stdout(&out), "denied\n");
}

/// A program that raises is still status 1 with its error on stderr: the
/// call adds a way to end, and takes none away.
#[test]
fn an_error_is_still_status_one() {
    let out = run("error('it broke')\n", &[]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("it broke"), "{}", stderr(&out));
}

/// A request queued behind the one that ended the program is not acted
/// on. `fs/write` is granted here, and the first half shows it writes the
/// file when no `exit` is ahead of it.
#[test]
fn nothing_queued_behind_the_call_reaches_a_connector() {
    const QUEUES: &str = "local calls = queue.declare('host/calls', {capacity = 4, exported = true, on_full = 'reject'})\n\
         local replies = queue.declare('host/replies', {capacity = 4})\n";
    const EXIT: &str = "queue.push(calls, {tok = 1, call = 'exit', args = {code = 4}})\n";
    const WRITE: &str =
        "queue.push(calls, {tok = 2, call = 'fs/write', args = {path = 'made.txt', data = 'x'}})\n\
         queue.wait({replies})\n\
         print('went on')\n";
    for (program, status, said, made) in [
        (format!("{QUEUES}{WRITE}"), 0, "went on\n", true),
        (format!("{QUEUES}{EXIT}{WRITE}"), 4, "", false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        write(&dir.path().join("prog.dlua"), &program);
        let out = drt()
            .current_dir(dir.path())
            .args(["-Gfsrw", ".", "prog.dlua"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(status), "{}", stderr(&out));
        assert_eq!(stdout(&out), said);
        assert_eq!(dir.path().join("made.txt").exists(), made);
    }
}

/// `:run` in the REPL says the status and the prompt comes back: the
/// program's status is not the session's.
#[test]
fn run_in_the_repl_says_the_status_and_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("app.dlua");
    write(&app, "print('app ran')\nhost.call('exit', {code = 3})\n");
    let quiet = dir.path().join("quiet.dlua");
    write(
        &quiet,
        "host.call('exit', {code = 0})\nprint('not reached')\n",
    );
    let mut child = drt()
        .arg("repl")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            format!(
                "x = 40\n:run {}\n:run {}\nx + 2\n",
                app.display(),
                quiet.display()
            )
            .as_bytes(),
        )
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "app ran\n42\n", "{}", stderr(&out));
    assert_eq!(
        stderr(&out).matches(":run: exit status").count(),
        1,
        "a status of zero is not worth a line: {}",
        stderr(&out)
    );
    assert!(
        stderr(&out).contains(":run: exit status 3"),
        "{}",
        stderr(&out)
    );
}
