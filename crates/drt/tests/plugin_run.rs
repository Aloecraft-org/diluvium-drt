//! A program calls a plugin, through a real `drt run` and a real process.
//!
//! ## surface block
//!
//! - Entry points: [`main`], which is two programs. Started with the
//!   plugin dial flag it is the plugin; started any other way it is the
//!   test, and runs every row of [`CHECKS`].
//! - Configurable values: [`PROGRAM`], what the guest runs, and
//!   [`EXPECTED`], what it must print. [`SCOPE`], what the deployment
//!   hands the plugin.
//! - Fan-out: [`CHECKS`], one row per check, and the `match` in
//!   [`greet`], one arm per target the plugin serves.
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

/// What the deployment hands the plugin: the word it greets with. The
/// plugin's default is `hello`, so `good day` in the output is the scope
/// having arrived.
const SCOPE: &str = r#"{ "word": "good day" }"#;

/// What it must print. The first three statuses are the plugin's doing
/// and the last is the dispatcher's, which never reached a plugin at all.
const EXPECTED: &str = "\
greet/hello\tok\tgood day, ada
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
    (
        "a_scope_the_plugin_refuses_is_the_calls_error",
        a_scope_the_plugin_refuses_is_the_calls_error,
    ),
];

fn main() {
    if std::env::args().any(|a| a == drt_plugin::spawn::DIAL_FLAG) {
        // The plugin. `serve` returns when `drt` closes the stream.
        if let Err(e) = drt_plugin::plugin::serve_scoped(greeter) {
            eprintln!("the test plugin stopped: {e}");
            std::process::exit(1);
        }
        return;
    }
    for (name, check) in CHECKS {
        check();
        println!("test {name} ... ok");
    }
}

/// The plugin, built from its scope: the `greet` family, greeting with
/// the scope's `word`. A scope whose `word` is not a string is refused.
fn greeter(
    scope: Option<rmpv::Value>,
) -> Result<impl FnMut(&str, Option<rmpv::Value>) -> Answer, PluginError> {
    let word = match scope
        .as_ref()
        .and_then(|s| text(s, "word").map(str::to_string))
    {
        Some(word) => word,
        None if scope.is_none() => "hello".to_string(),
        None => {
            return Err(PluginError::declined(
                "bad_scope",
                "the scope's `word` must be a string",
            ))
        }
    };
    Ok(move |target: &str, args: Option<rmpv::Value>| greet(&word, target, args))
}

/// One call to the `greet` family.
fn greet(word: &str, target: &str, args: Option<rmpv::Value>) -> Answer {
    match target {
        "greet/hello" => {
            let name = args
                .as_ref()
                .and_then(|a| text(a, "name"))
                .unwrap_or("nobody");
            Ok(format!("{word}, {name}").into())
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

/// A string field of a map, if it is both.
fn text<'a>(map: &'a rmpv::Value, key: &str) -> Option<&'a str> {
    map.as_map()?
        .iter()
        .find(|(k, _)| k.as_str() == Some(key))
        .and_then(|(_, v)| v.as_str())
}

// depth: the checks

/// A root on disk: the program, its config handing over `scope`, and a
/// manifest naming `exec` as the plugin and saying it takes a scope.
fn root(exec: &Path, scope: &str) -> tempfile::TempDir {
    let scope: serde_json::Value = serde_json::from_str(scope).expect("a scope that is JSON");
    let dir = tempfile::tempdir().expect("a temp dir");
    std::fs::write(dir.path().join("app.dlua"), PROGRAM).expect("the program is written");
    let manifest = serde_json::json!({
        "family": "greet",
        "transport": "spawn",
        "exec": exec,
        "wiring": { "takes": "own" },
    });
    std::fs::write(dir.path().join("greet.plugin.json"), manifest.to_string())
        .expect("the manifest is written");
    let config = serde_json::json!({
        "program": { "path": "app.dlua" },
        "caps": [{ "capability": "host:greet/*" }],
        "plugins": { "greet": { "manifest": "greet.plugin.json", "scope": scope } },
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
    let dir = root(&me, SCOPE);
    let (ok, stdout, stderr) = run(dir.path());
    assert!(ok, "drt run failed: {stderr}");
    assert_eq!(stdout, EXPECTED, "stderr: {stderr}");
}

/// A manifest whose `exec` is not there is found out on the first call,
/// and it is that call's error: the program runs on and says so.
fn a_plugin_that_is_not_there_fails_the_call_and_not_the_program() {
    let me = std::env::current_exe().expect("this test's own path");
    let dir = root(&me.with_file_name("no-such-plugin"), SCOPE);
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

/// A scope the plugin will not take is refused in the plugin's words, on
/// every call, and the program still runs to its end.
fn a_scope_the_plugin_refuses_is_the_calls_error() {
    let me = std::env::current_exe().expect("this test's own path");
    let dir = root(&me, r#"{ "word": 5 }"#);
    let (ok, stdout, stderr) = run(dir.path());
    assert!(ok, "drt run failed: {stderr}");
    let refusal = "error\tthe plugin 'greet' refused the scope it was given: bad_scope: \
                   the scope's `word` must be a string";
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 4, "{stdout}");
    for (line, call) in lines
        .iter()
        .zip(["greet/hello", "greet/fail", "greet/nothing"])
    {
        assert_eq!(*line, format!("{call}\t{refusal}"), "stderr: {stderr}");
    }
}
