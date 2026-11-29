//! A program calls a plugin, through a real `drt run` and a real process.
//!
//! ## surface block
//!
//! - Entry points: [`main`], which is two programs. Started with the
//!   plugin dial flag it is the plugin; started any other way it is the
//!   test, and runs every row of [`CHECKS`].
//! - Configurable values: [`PROGRAM`], what the guest runs, and
//!   [`EXPECTED`], what it must print.
//! - Fan-out: [`CHECKS`], one row per check, and the `match` in
//!   [`answer`], one arm per target the plugin serves.
//!
//! # Why this is its own harness
//!
//! Everything else that tests a plugin stops short of a guest: the channel
//! tests drive `PluginConnector` by hand, and `tests/plugins.rs` wires a
//! config and starts nothing. This is the whole path a deployment takes: a
//! config with a `plugins` block, a manifest beside it, a program whose
//! call the dispatcher gates and routes, and a process `drt` starts on the
//! first call and takes away when it is done.
//!
//! The process has to be a real executable at an absolute path, and the
//! one executable a test can always name is itself. So this file has no
//! libtest harness (`harness = false` in `Cargo.toml`): libtest's `main`
//! would refuse the dial flag before any of this ran.

use std::path::Path;
use std::process::Command;

use drt_plugin::frame::PluginError;
use drt_plugin::plugin::Answer;

/// What the guest runs: one call that is answered, one the plugin fails,
/// one the plugin does not serve, and one the guest was never granted.
const PROGRAM: &str = r#"
local function show(name, args)
    local value, status, detail = host.try(name, args)
    print(name, status, value or detail)
end
show("greet/hello", { name = "ada" })
show("greet/fail")
show("greet/nothing")
show("other/hello")
"#;

/// What it must print. The first three statuses are the plugin's doing
/// and the last is the dispatcher's, which never reached a plugin at all.
const EXPECTED: &str = "\
greet/hello\tok\thello, ada
greet/fail\terror\tasked_to_fail: the plugin was asked to fail
greet/nothing\terror\tno_such_target: this plugin does not serve 'greet/nothing'
other/hello\tdenied\t'other/hello' is outside this instance's grants
";

/// Every check, by the name it reports under.
const CHECKS: &[(&str, fn())] = &[
    (
        "a_program_calls_a_plugin_over_spawn",
        a_program_calls_a_plugin_over_spawn,
    ),
    (
        "a_plugin_that_is_not_there_fails_the_call_and_not_the_program",
        a_plugin_that_is_not_there_fails_the_call_and_not_the_program,
    ),
];

fn main() {
    if std::env::args().any(|a| a == drt_plugin::spawn::DIAL_FLAG) {
        // The plugin. `serve` returns when `drt` closes the stream.
        if let Err(e) = drt_plugin::plugin::serve(answer) {
            eprintln!("the test plugin lost its host: {e}");
            std::process::exit(1);
        }
        return;
    }
    for (name, check) in CHECKS {
        check();
        println!("test {name} ... ok");
    }
}

/// The plugin: the `greet` family.
fn answer(target: &str, args: Option<rmpv::Value>) -> Answer {
    match target {
        "greet/hello" => {
            let name = args
                .as_ref()
                .and_then(|a| a.as_map())
                .and_then(|m| m.iter().find(|(k, _)| k.as_str() == Some("name")))
                .and_then(|(_, v)| v.as_str())
                .unwrap_or("nobody");
            Ok(format!("hello, {name}").into())
        }
        "greet/fail" => Err(PluginError::failed(
            "asked_to_fail",
            "the plugin was asked to fail",
        )),
        other => Err(PluginError::declined(
            "no_such_target",
            format!("this plugin does not serve '{other}'"),
        )),
    }
}

// depth: the checks

/// A root on disk: the program, its config, and a manifest naming `exec`
/// as the plugin.
fn root(exec: &Path) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("a temp dir");
    std::fs::write(dir.path().join("app.dlua"), PROGRAM).expect("the program is written");
    let manifest = serde_json::json!({
        "family": "greet",
        "transport": "spawn",
        "exec": exec,
    });
    std::fs::write(dir.path().join("greet.plugin.json"), manifest.to_string())
        .expect("the manifest is written");
    let config = serde_json::json!({
        "program": { "path": "app.dlua" },
        "caps": [{ "capability": "host:greet/*" }],
        "plugins": { "greet": { "manifest": "greet.plugin.json" } },
    });
    std::fs::write(dir.path().join("deploy.json"), config.to_string())
        .expect("the config is written");
    dir
}

/// `drt run` over a root, and what it printed.
fn run(dir: &Path) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_drt"))
        .args(["run", "--config", "deploy.json"])
        .current_dir(dir)
        .output()
        .expect("drt starts");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// The ordinary case, and the one nothing else covers: the guest's call
/// reaches a process `drt` started, and each kind of answer comes back as
/// the status a builtin would have given it.
fn a_program_calls_a_plugin_over_spawn() {
    let me = std::env::current_exe().expect("this test's own path");
    let dir = root(&me);
    let (ok, stdout, stderr) = run(dir.path());
    assert!(ok, "drt run failed: {stderr}");
    assert_eq!(stdout, EXPECTED, "stderr: {stderr}");
}

/// A manifest whose `exec` is not there is found out on the first call,
/// and it is that call's error: the program runs on and says so.
fn a_plugin_that_is_not_there_fails_the_call_and_not_the_program() {
    let me = std::env::current_exe().expect("this test's own path");
    let dir = root(&me.with_file_name("no-such-plugin"));
    let (ok, stdout, stderr) = run(dir.path());
    assert!(ok, "drt run failed: {stderr}");
    let first = stdout.lines().next().unwrap_or_default();
    assert!(
        first.starts_with("greet/hello\terror\tthe plugin 'greet' would not start"),
        "the first call said: {first}\nstderr: {stderr}"
    );
    assert!(
        stdout.ends_with("other/hello\tdenied\t'other/hello' is outside this instance's grants\n"),
        "the program did not run to its end: {stdout}"
    );
}
