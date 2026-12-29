//! A program's own command line: `drt <file> [args]`, `drt run <file> --
//! [args]`, and a file made a command by its `#!` line. Each test runs the
//! real binary, because the thing under test is how a process's words reach
//! a program as `arg`.

use std::path::Path;
use std::process::{Command, Output};

fn drt() -> Command {
    Command::new(env!("CARGO_BIN_EXE_drt"))
}

fn write(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
}

/// Prints `arg[0]`, then each word on its own line between brackets, so a
/// word that is empty or holds a newline is still one visible item.
const ECHO: &str = "print(arg[0])\nfor i = 1, #arg do print(i .. '[' .. arg[i] .. ']') end\n";

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n")
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n")
}

#[test]
fn a_dlua_file_runs_by_name_and_everything_after_it_is_the_programs() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("xyz.dlua"), ECHO);
    let out = drt()
        .current_dir(dir.path())
        .args([
            "xyz.dlua", "cmd_a", "--flag1", "arg1", "-h", "--config", "x",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        stdout(&out),
        "xyz.dlua\n1[cmd_a]\n2[--flag1]\n3[arg1]\n4[-h]\n5[--config]\n6[x]\n",
        "drt's own flags are not read out of the program's words"
    );
}

#[test]
fn a_path_runs_by_name_whatever_the_file_is_called() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    write(&dir.path().join("tool"), ECHO);
    write(&dir.path().join("sub").join("deep"), ECHO);
    for (cwd, typed) in [
        (dir.path().to_path_buf(), "./tool".to_string()),
        (dir.path().join("sub"), "../tool".to_string()),
        (
            dir.path().to_path_buf(),
            dir.path().join("sub").join("deep").display().to_string(),
        ),
    ] {
        // An absolute path only has the leading `/` the rule names on Unix.
        if cfg!(windows) && !typed.starts_with('.') {
            continue;
        }
        let out = drt()
            .current_dir(&cwd)
            .args([typed.as_str(), "one"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{typed}: {}", stderr(&out));
        assert_eq!(stdout(&out), format!("{typed}\n1[one]\n"), "{typed}");
    }
}

#[test]
fn drts_own_flags_go_before_the_file() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("xyz.dlua"), ECHO);
    write(&dir.path().join("drt.json"), "{}");
    let out = drt()
        .current_dir(dir.path())
        .args(["--config", "drt.json", "xyz.dlua", "a"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "xyz.dlua\n1[a]\n");
}

#[test]
fn a_word_that_is_neither_a_verb_nor_a_program_file_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    // There, but with neither the extension nor a path prefix: the rule is
    // about the word's shape first, so a file called `statr` is not run.
    write(&dir.path().join("statr"), ECHO);
    let out = drt()
        .current_dir(dir.path())
        .args(["statr"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("unrecognized subcommand 'statr'"),
        "{}",
        stderr(&out)
    );
    assert_eq!(stdout(&out), "", "nothing ran");
}

#[test]
fn a_program_file_that_is_not_there_is_refused_by_name() {
    let dir = tempfile::tempdir().unwrap();
    for typed in ["nope.dlua", "./nope"] {
        let out = drt()
            .current_dir(dir.path())
            .args([typed])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{typed}: {}", stderr(&out));
        assert!(
            stderr(&out).contains(&format!("no file '{typed}'")),
            "{typed}: {}",
            stderr(&out)
        );
    }
}

#[test]
fn a_verb_still_wins_and_help_names_the_shorthand() {
    let out = drt().args(["buildinfo"]).output().unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    let out = drt().args(["--help"]).output().unwrap();
    assert!(
        stdout(&out).contains("drt <file> [args]"),
        "{}",
        stdout(&out)
    );
}

#[test]
fn run_takes_the_programs_words_after_a_double_dash() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("xyz.dlua"), ECHO);
    write(&dir.path().join("drt.json"), "{}");
    // drt's own flag after the program, as `run` has always allowed, and
    // the program's words after `--`.
    let out = drt()
        .current_dir(dir.path())
        .args(["run", "xyz.dlua", "--config", "drt.json", "--", "a", "--b"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "xyz.dlua\n1[a]\n2[--b]\n");

    // With none, the program is loaded as it always was: no `arg`, and no
    // statement in front of it to spend its budget on.
    write(&dir.path().join("none.dlua"), "print(arg == nil)\n");
    let out = drt()
        .current_dir(dir.path())
        .args(["run", "none.dlua"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "true\n");

    // Run by name it is a command, and has a command line even when empty.
    let out = drt()
        .current_dir(dir.path())
        .args(["xyz.dlua"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "xyz.dlua\n");

    // Code has a command line too; its name stands where a file's would.
    let out = drt()
        .args(["run", "-c", "print(arg[0], arg[1])", "--", "w"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "command\tw\n");
}

#[test]
fn every_byte_of_a_word_arrives_as_it_was_typed() {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("xyz.dlua"), ECHO);
    let words = [
        "",
        "two words",
        "quote\"s and 'these'",
        "back\\slash",
        "]] ]=] --[[",
        "line\nbreak",
        "tab\there",
        "caf\u{e9} \u{2713}",
        "$HOME `x` ;",
    ];
    let out = drt()
        .current_dir(dir.path())
        .arg("xyz.dlua")
        .args(words)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    let mut want = String::from("xyz.dlua\n");
    for (i, word) in words.iter().enumerate() {
        want.push_str(&format!("{}[{word}]\n", i + 1));
    }
    assert_eq!(stdout(&out), want);
}

#[test]
fn the_arg_statement_does_not_move_the_programs_lines() {
    let dir = tempfile::tempdir().unwrap();
    write(
        &dir.path().join("xyz.dlua"),
        "-- line 1\n-- line 2\nerror('on line three')\n",
    );
    let out = drt()
        .current_dir(dir.path())
        .args(["xyz.dlua", "a"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(stderr(&out).contains("xyz.dlua\"]:3:"), "{}", stderr(&out));
}

/// Run a `#!` file this test has just written.
///
/// Linux refuses to run a file that any process holds open for writing
/// ("Text file busy"). This test closed it, but the tests beside it start
/// processes at the same moment, and a process being started holds a copy
/// of every descriptor its parent had open until it becomes the program it
/// was started as. For that instant the file is open for writing in a
/// process this test never sees. Nothing can be waited on, so the run is
/// tried again until that process has let go.
#[cfg(unix)]
fn output_of_a_new_script(command: &mut Command) -> Output {
    const TRIES: u32 = 200;
    const PAUSE: std::time::Duration = std::time::Duration::from_millis(10);
    for _ in 1..TRIES {
        match command.output() {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(PAUSE)
            }
            other => return other.unwrap(),
        }
    }
    command.output().unwrap()
}

/// A file with a `#!` line and no extension is a command: the kernel hands
/// drt the path it was run by, which always has a slash in it.
#[cfg(unix)]
#[test]
fn a_shebang_makes_a_file_a_command_with_its_own_arguments() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let tool = dir.path().join("xyz");
    write(&tool, &format!("#!{}\n{ECHO}", env!("CARGO_BIN_EXE_drt")));
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();

    let out = output_of_a_new_script(
        Command::new("./xyz")
            .current_dir(dir.path())
            .args(["cmd_a", "--flag1", "arg1"]),
    );
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "./xyz\n1[cmd_a]\n2[--flag1]\n3[arg1]\n");

    // Found on PATH, it arrives as the whole path.
    let out = output_of_a_new_script(
        Command::new("xyz")
            .env("PATH", dir.path())
            .current_dir(std::env::temp_dir())
            .args(["sub"]),
    );
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), format!("{}\n1[sub]\n", tool.display()));
}
