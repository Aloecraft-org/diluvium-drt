//! What a command line grants a program: `-Gfsr`, `-Gfsw` and `-Gfsrw`,
//! the program file itself, and a path typed as an argument once the
//! program claims it. Each test runs the real binary, because the thing
//! under test is what a process's words let a program reach.

use std::path::Path;
use std::process::{Command, Output};

fn drt() -> Command {
    Command::new(env!("CARGO_BIN_EXE_drt"))
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n")
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n")
}

/// Each word is `<call>:<path>` (or `<call>:<path>:<access>` for a claim);
/// the program makes the call and prints `<status> <value or detail>`. A
/// write writes `x`.
const PROBE: &str = r#"
for i = 1, #(arg or {}) do
  local call, path, access = arg[i]:match("^([^:]+):([^:]+):?(.*)$")
  if call then
    local args = { path = path }
    if call == "write" then args.data = "x" end
    if access ~= "" then args.access = access end
    local value, status, detail = host.try("fs/" .. call, args)
    print(status .. " " .. tostring(detail or value))
  end
end
"#;

/// A directory holding the probe as `probe.dlua`, `data/in.txt`, `out/`
/// and `secret.txt`.
fn tree() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("probe.dlua"), PROBE).unwrap();
    std::fs::create_dir(dir.path().join("data")).unwrap();
    std::fs::create_dir(dir.path().join("out")).unwrap();
    std::fs::write(dir.path().join("data").join("in.txt"), "hello").unwrap();
    std::fs::write(dir.path().join("secret.txt"), "secret").unwrap();
    dir
}

fn run(dir: &Path, words: &[&str]) -> Output {
    drt().current_dir(dir).args(words).output().unwrap()
}

/// The probe's lines for a command line that must succeed.
fn lines(dir: &Path, words: &[&str]) -> Vec<String> {
    let out = run(dir, words);
    assert!(out.status.success(), "{words:?}: {}", stderr(&out));
    stdout(&out).lines().map(str::to_string).collect()
}

const UNGRANTED: &str = "is outside what this program was granted";

#[test]
fn a_program_run_by_name_may_read_its_own_file_and_nothing_else() {
    let dir = tree();
    let got = lines(
        dir.path(),
        &[
            "probe.dlua",
            "stat:probe.dlua",
            "read:secret.txt",
            "read:not-there.txt",
            "write:probe.dlua",
        ],
    );
    assert!(got[0].starts_with("ok "), "{got:?}");
    for refused in &got[1..] {
        assert!(refused.starts_with("denied "), "{got:?}");
    }
    assert!(got[1].contains(UNGRANTED), "{got:?}");
    assert!(
        got[2].contains(UNGRANTED),
        "a file it may not see is not reported as missing: {got:?}"
    );
}

#[test]
fn a_bare_run_wires_no_fs_as_before() {
    let dir = tree();
    std::fs::write(
        dir.path().join("bare.dlua"),
        "print(select(2, host.try('fs/read', { path = 'bare.dlua' })), \
         select(3, host.try('fs/read', { path = 'bare.dlua' })))",
    )
    .unwrap();
    let got = lines(dir.path(), &["run", "bare.dlua"]);
    assert_eq!(
        got,
        ["denied\tno connector is wired for 'fs/read' in this process"]
    );
}

#[test]
fn each_grant_flag_grants_its_place_in_every_spelling() {
    let dir = tree();
    let probes = [
        "read:data/in.txt",
        "write:data/new.txt",
        "write:out/log.txt",
        "read:out/log.txt",
        "read:secret.txt",
    ];
    for flags in [
        ["-Gfsr", "data", "-Gfsw", "out"],
        ["-Gfsread", "./data", "-Gfswrite", "./out"],
        ["-Gfsr=data", "-Gfsw=out", "-G", "fsr"],
    ] {
        // The third row's last two words are a grant with the kind apart,
        // which needs its path: the program file doubles as one.
        let mut words: Vec<&str> = flags.to_vec();
        if flags[2] == "-G" {
            words.push("probe.dlua");
        }
        words.push("probe.dlua");
        words.extend(probes);
        let got = lines(dir.path(), &words);
        assert_eq!(got[0], "ok hello", "{flags:?}");
        assert!(got[1].starts_with("denied "), "{flags:?}: {got:?}");
        assert!(got[1].contains("granted for reading"), "{got:?}");
        assert_eq!(got[2], "ok nil", "{flags:?}");
        assert!(got[3].contains("granted for writing"), "{got:?}");
        assert!(got[4].contains(UNGRANTED), "{got:?}");
    }
    let got = lines(
        dir.path(),
        &[
            "-Gfsrw",
            "out",
            "probe.dlua",
            "write:out/both.txt",
            "read:out/both.txt",
        ],
    );
    assert_eq!(got, ["ok nil", "ok x"]);
    let got = lines(
        dir.path(),
        &[
            "-Gfsreadwrite=out",
            "probe.dlua",
            "write:out/b2.txt",
            "read:out/b2.txt",
        ],
    );
    assert_eq!(got, ["ok nil", "ok x"]);
}

#[test]
fn run_takes_a_grant_on_either_side_of_the_program() {
    let dir = tree();
    for words in [
        vec![
            "-Gfsr",
            "data",
            "run",
            "probe.dlua",
            "--",
            "read:data/in.txt",
        ],
        vec![
            "run",
            "-Gfsr",
            "data",
            "probe.dlua",
            "--",
            "read:data/in.txt",
        ],
        vec!["run", "probe.dlua", "-Gfsr=data", "--", "read:data/in.txt"],
    ] {
        assert_eq!(lines(dir.path(), &words), ["ok hello"], "{words:?}");
    }
    // With a grant and no words, the program still has its place.
    std::fs::write(
        dir.path().join("fixed.dlua"),
        "print(host.call('fs/read', { path = 'data/in.txt' }))",
    )
    .unwrap();
    assert_eq!(
        lines(dir.path(), &["run", "fixed.dlua", "-Gfsr", "data"]),
        ["hello"]
    );
}

#[test]
fn a_typed_path_is_granted_once_the_program_claims_it() {
    let dir = tree();
    let got = lines(
        dir.path(),
        &[
            "probe.dlua",
            "secret.txt",
            "--out=out/made.txt",
            "read:secret.txt",
            "claim:secret.txt",
            "read:secret.txt",
            "write:secret.txt",
            "claim:out/made.txt:readwrite",
            "write:out/made.txt",
            "claim:data/in.txt",
        ],
    );
    assert!(
        got[0].contains(UNGRANTED),
        "typed is not yet claimed: {got:?}"
    );
    assert_eq!(&got[1..3], ["ok true", "ok secret"]);
    assert!(got[3].starts_with("denied "), "claimed to read: {got:?}");
    assert_eq!(&got[4..6], ["ok true", "ok nil"]);
    assert!(got[6].contains(UNGRANTED), "nobody typed it: {got:?}");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("secret.txt")).unwrap(),
        "secret"
    );
}

#[test]
fn a_grant_after_the_file_is_the_programs_word() {
    let dir = tree();
    std::fs::write(
        dir.path().join("echo.dlua"),
        "for i = 1, #arg do print(arg[i]) end",
    )
    .unwrap();
    let got = lines(dir.path(), &["echo.dlua", "-Gfsr", "data", "-Gfsw=out"]);
    assert_eq!(got, ["-Gfsr", "data", "-Gfsw=out"]);
}

#[test]
fn a_grant_drt_cannot_honour_is_refused_in_the_command_lines_words() {
    let dir = tree();
    for (words, says) in [
        (vec!["-Gfsx", "data", "probe.dlua"], "-Gfsx is no grant"),
        (
            vec!["-Gfsr", "nowhere", "probe.dlua"],
            "there is no 'nowhere' to read",
        ),
        (vec!["-Gfsr", "data", "start"], "this command runs none"),
        (vec!["-Gfsr", "data", "buildinfo"], "this command runs none"),
    ] {
        let out = run(dir.path(), &words);
        assert_eq!(out.status.code(), Some(2), "{words:?}: {}", stderr(&out));
        assert!(stderr(&out).contains(says), "{words:?}: {}", stderr(&out));
    }
    // A place to write may be made by the program.
    let got = lines(
        dir.path(),
        &[
            "-Gfsw",
            "made-later.txt",
            "probe.dlua",
            "write:made-later.txt",
        ],
    );
    assert_eq!(got, ["ok nil"]);
}

#[test]
fn a_config_that_wires_fs_keeps_its_own_place() {
    let dir = tree();
    std::fs::write(
        dir.path().join("fs.json"),
        r#"{"connectors": {"fs": {"scope": "data"}}}"#,
    )
    .unwrap();
    // The program's words are judged against the config's directory.
    let got = lines(
        dir.path(),
        &[
            "--config",
            "fs.json",
            "probe.dlua",
            "read:in.txt",
            "claim:in.txt",
            "claim:../secret.txt",
            "stat:/etc/hosts",
        ],
    );
    assert_eq!(&got[..2], ["ok hello", "ok true"]);
    assert!(got[2].starts_with("denied "), "{got:?}");
    assert!(got[3].starts_with("denied "), "{got:?}");
    // And a `-G` beside it has no one connector to mean.
    let out = run(
        dir.path(),
        &["--config", "fs.json", "-Gfsr", "out", "probe.dlua"],
    );
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("this config wires that family"),
        "{}",
        stderr(&out)
    );
    // A config that says nothing about fs takes the command line's.
    std::fs::write(dir.path().join("empty.json"), "{}").unwrap();
    let got = lines(
        dir.path(),
        &[
            "--config",
            "empty.json",
            "-Gfsr",
            "data",
            "probe.dlua",
            "read:data/in.txt",
        ],
    );
    assert_eq!(got, ["ok hello"]);
}

#[test]
fn only_drts_own_words_are_taken_apart() {
    let split = |words: &[&str]| -> Vec<String> {
        drt::cli::split_grants(words.iter().copied())
            .into_iter()
            .map(|w| w.to_string_lossy().into_owned())
            .collect()
    };
    assert_eq!(
        split(&["drt", "-Gfsr", "a", "-Gfsw=b", "x.dlua", "-Gfsr", "c"]),
        ["drt", "-G", "fsr", "a", "-G", "fsw", "b", "x.dlua", "-Gfsr", "c"]
    );
    // A flag's value is not the file, and a path is never read as a flag.
    assert_eq!(
        split(&["drt", "--config", "./c.json", "-Gfsr", "-Gfsw", "x.dlua"]),
        ["drt", "--config", "./c.json", "-G", "fsr", "-Gfsw", "x.dlua"]
    );
    assert_eq!(
        split(&["drt", "run", "p.dlua", "-Gfsr=a", "--", "-Gfsr=b"]),
        ["drt", "run", "p.dlua", "-G", "fsr", "a", "--", "-Gfsr=b"]
    );
    // A verb that runs no program keeps its words as they are.
    assert_eq!(
        split(&["drt", "ssh", "-Gfsr", "a"]),
        ["drt", "ssh", "-Gfsr", "a"]
    );
}
