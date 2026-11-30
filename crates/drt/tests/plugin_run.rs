//! A program calls a plugin, through a real `drt` and a real process.
//!
//! ## surface block
//!
//! - Entry points: [`main`], which is three programs. Started with the
//!   plugin dial flag or the manifest flag it is a plugin, and
//!   [`WHICH_PLUGIN`] says which of the two; started any other way it is
//!   the test, and runs every row of [`CHECKS`].
//! - Configurable values: [`PROGRAM`], what the guest runs, and
//!   [`EXPECTED`], what it must print. [`SCOPE`], what the deployment
//!   hands the plugin. [`WAITS_FOR_A_PUSH`] and [`IS_ENDED`], the two
//!   programs a plugin says something to unprompted. [`COUNTS`],
//!   [`COUNTED`] and [`COUNTS_LATER`], the same for the plugin that is a
//!   connector, and [`COUNT`], what that plugin says about itself.
//! - Fan-out: [`CHECKS`], one row per check; the `match` in [`greet`],
//!   one arm per target the handler plugin serves; and the `match` in
//!   [`Counter`]'s `call`, the same for the connector plugin.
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

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use drt_caps::Scope;
use drt_connector::{CallError, CallResult, Connector, Notice};
use drt_plugin::frame::PluginError;
use drt_plugin::plugin::{About, Answer, Hello, Pusher, MANIFEST_FLAG};
use drt_plugin::served;

/// The environment variable that says which plugin this binary is when
/// `drt` starts it: `count` for the connector, anything else (or nothing)
/// for the handler. A manifest's `exec` is a path and takes no arguments,
/// and both plugins are this one file.
const WHICH_PLUGIN: &str = "DRT_TEST_PLUGIN_IS";

/// What the connector plugin says about itself. Its manifest is not
/// written by the test: the plugin prints it, as an installed one would.
const COUNT: About = About {
    family: "count",
    takes_scope: true,
    pushes: true,
};

/// What the guest of the connector plugin runs: a call whose answer
/// depends on the one before it, the scope read back, and a call the
/// connector fails.
const COUNTS: &str = r#"
local function show(name, args)
    local value, status, detail = host.try(name, args)
    print(name, status, value or detail)
end
show("count/next")
show("count/next")
show("count/word")
show("count/nothing")
"#;

/// What it must print. The last line is the point: a connector's failure
/// is a sentence, and it reads the same through the frames as it would
/// from a builtin, with no code in front of it.
const COUNTED: &str = "\
count/next\tok\t1
count/next\tok\t2
count/word\tok\tgood day
count/nothing\terror\t'count/nothing' is not a count call
";

/// A guest the connector plugin says something to later, as a `Notice`
/// the plugin library turns into a push.
const COUNTS_LATER: &str = r#"
local inbox = queue.lookup("inbox")
print(host.try("count/later", { queue = "inbox" }))
local _, pushed = queue.wait({ inbox }, 10000)
print("pushed", pushed)
"#;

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

/// A guest whose greeting arrives later: the call is answered at once,
/// and the greeting is pushed onto the queue the guest then waits on.
const WAITS_FOR_A_PUSH: &str = r#"
local inbox = queue.lookup("inbox")
print(host.try("greet/later", { name = "ada", queue = "inbox" }))
local _, pushed = queue.wait({ inbox }, 10000)
print("pushed", pushed)
"#;

/// A guest the plugin ends: after `greet/bye` the plugin says what this
/// node exists to serve is over, and the wait below is never finished.
const IS_ENDED: &str = r#"
print(host.try("greet/bye"))
queue.wait({ queue.lookup("inbox") }, 10000)
print("still here")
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
    (
        "a_plugin_pushes_to_the_node_it_serves",
        a_plugin_pushes_to_the_node_it_serves,
    ),
    (
        "a_plugin_ends_the_node_it_serves",
        a_plugin_ends_the_node_it_serves,
    ),
    (
        "a_connector_served_as_a_plugin_reads_as_a_builtin_would",
        a_connector_served_as_a_plugin_reads_as_a_builtin_would,
    ),
    (
        "a_served_connector_refuses_a_scope_in_its_own_words",
        a_served_connector_refuses_a_scope_in_its_own_words,
    ),
    (
        "a_served_connectors_notice_reaches_its_node",
        a_served_connectors_notice_reaches_its_node,
    ),
];

fn main() {
    if std::env::args().any(|a| a == drt_plugin::spawn::DIAL_FLAG || a == MANIFEST_FLAG) {
        // A plugin. Each returns when `drt` closes the stream, or at once
        // when it was only asked for its manifest.
        let served = if std::env::var(WHICH_PLUGIN).as_deref() == Ok(COUNT.family) {
            served::run(&COUNT, counter)
        } else {
            drt_plugin::plugin::serve_with(greeter)
        };
        if let Err(e) = served {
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

/// The plugin, built from what the host said first: the `greet` family,
/// greeting with the scope's `word`. A scope whose `word` is not a string
/// is refused.
fn greeter(hello: Hello) -> Result<impl FnMut(&str, Option<rmpv::Value>) -> Answer, PluginError> {
    let word = match hello
        .scope
        .as_ref()
        .and_then(|s| text(s, "word").map(str::to_string))
    {
        Some(word) => word,
        None if hello.scope.is_none() => "hello".to_string(),
        None => {
            return Err(PluginError::declined(
                "bad_scope",
                "the scope's `word` must be a string",
            ))
        }
    };
    let push = hello.push;
    Ok(move |target: &str, args: Option<rmpv::Value>| greet(&word, push.as_ref(), target, args))
}

/// One call to the `greet` family.
fn greet(word: &str, push: Option<&Pusher>, target: &str, args: Option<rmpv::Value>) -> Answer {
    let name = args
        .as_ref()
        .and_then(|a| text(a, "name"))
        .unwrap_or("nobody");
    match target {
        "greet/hello" => Ok(format!("{word}, {name}").into()),
        "greet/fail" => Err(PluginError::failed(
            "asked_to_fail",
            "the plugin was asked to fail",
        )),
        // Answered now, and greeted later: the greeting is pushed onto the
        // queue the guest named, which is how a plugin says anything it
        // was not asked that instant.
        "greet/later" => {
            let push = push.ok_or_else(|| {
                PluginError::failed("not_listening", "this host does not listen for pushes")
            })?;
            let queue = args
                .as_ref()
                .and_then(|a| text(a, "queue"))
                .unwrap_or("inbox");
            push.notice(queue, format!("{word} again, {name}").into())
                .map_err(|e| PluginError::failed("push_failed", e.to_string()))?;
            Ok("later".into())
        }
        // Answered, and a moment later the node is told it is over: from
        // another thread, which is where a plugin notices most things it
        // was not asked about, and after the answer, so the guest has it.
        "greet/bye" => {
            let push = push
                .ok_or_else(|| {
                    PluginError::failed("not_listening", "this host does not listen for pushes")
                })?
                .clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(300));
                let _ = push.ended("the greeter said goodbye");
            });
            Ok("bye".into())
        }
        other => Err(PluginError::declined(
            "no_such_target",
            format!("this plugin does not serve '{other}'"),
        )),
    }
}

/// The connector plugin: the `count` family, as something that implements
/// [`Connector`] and knows nothing of frames. It counts its own calls,
/// which only comes out right if one process answers them all.
struct Counter {
    word: String,
    calls: AtomicU64,
    to_say: Mutex<Vec<Notice>>,
}

/// What `served::run` is handed: the connector for a scope, or why not.
/// The shape of a builtin's row in `drt`'s own table.
fn counter(scope: Option<&Scope>) -> Result<Arc<dyn Connector>, String> {
    let word = scope
        .and_then(|s| s.0.as_str())
        .ok_or("the count plugin's scope is one word")?;
    Ok(Arc::new(Counter {
        word: word.to_string(),
        calls: AtomicU64::new(0),
        to_say: Mutex::default(),
    }))
}

/// What the connector takes for a scope. A connector's default is to take
/// none, and a served connector judges its scope itself, as a builtin's
/// is judged at boot.
struct OneWord;

impl drt_caps::ScopeType for OneWord {
    fn describe(&self) -> &str {
        "one word"
    }
    fn validate(&self, scope: Option<&Scope>) -> Result<(), String> {
        match scope {
            Some(Scope(rmpv::Value::String(_))) => Ok(()),
            _ => Err("the count plugin's scope is one word".into()),
        }
    }
}

#[async_trait::async_trait]
impl Connector for Counter {
    fn scope_type(&self) -> Box<dyn drt_caps::ScopeType> {
        Box::new(OneWord)
    }

    async fn call(
        &self,
        call: &str,
        args: Option<rmpv::Value>,
        _scope: Option<&Scope>,
    ) -> CallResult {
        match call {
            "count/next" => Ok((self.calls.fetch_add(1, Ordering::Relaxed) + 1).into()),
            "count/word" => Ok(self.word.as_str().into()),
            // Answered now, and said later: the notice waits here until
            // the plugin library asks what there is to say.
            "count/later" => {
                let queue = args
                    .as_ref()
                    .and_then(|a| text(a, "queue"))
                    .unwrap_or("inbox");
                self.to_say.lock().unwrap().push(Notice {
                    owner: served::OWNER,
                    queue: queue.to_string(),
                    message: "counted".into(),
                });
                Ok("later".into())
            }
            other => Err(CallError::new(format!("'{other}' is not a count call"))),
        }
    }

    fn notices(&self) -> Vec<Notice> {
        std::mem::take(&mut *self.to_say.lock().unwrap())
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
    root_running(PROGRAM, exec, scope)
}

/// [`root`], for a program other than [`PROGRAM`].
fn root_running(program: &str, exec: &Path, scope: &str) -> tempfile::TempDir {
    let scope: serde_json::Value = serde_json::from_str(scope).expect("a scope that is JSON");
    let dir = tempfile::tempdir().expect("a temp dir");
    std::fs::write(dir.path().join("app.dlua"), program).expect("the program is written");
    let manifest = serde_json::json!({
        "family": "greet",
        "transport": "spawn",
        "exec": exec,
        "wiring": { "takes": "own" },
        "pushes": true,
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

/// A root on disk for the connector plugin: the program, a config handing
/// it `scope`, and the manifest the plugin printed about itself.
fn counting_root(program: &str, scope: serde_json::Value) -> tempfile::TempDir {
    let me = std::env::current_exe().expect("this test's own path");
    let printed = Command::new(&me)
        .arg(MANIFEST_FLAG)
        .env(WHICH_PLUGIN, COUNT.family)
        .output()
        .expect("the plugin starts");
    assert!(
        printed.status.success(),
        "the plugin would not print its manifest: {}",
        String::from_utf8_lossy(&printed.stderr)
    );
    let dir = tempfile::tempdir().expect("a temp dir");
    std::fs::write(dir.path().join("app.dlua"), program).expect("the program is written");
    std::fs::write(dir.path().join("count.plugin.json"), &printed.stdout)
        .expect("the manifest is written");
    let config = serde_json::json!({
        "program": { "path": "app.dlua" },
        "caps": [{ "capability": "host:count/*" }],
        "plugins": { "count": { "manifest": "count.plugin.json", "scope": scope } },
    });
    std::fs::write(dir.path().join("deploy.json"), config.to_string())
        .expect("the config is written");
    dir
}

/// `drt run` over a root, and what it printed.
fn run(dir: &Path) -> (bool, String, String) {
    drt("run", dir)
}

/// `drt <verb>` over a root, and what it printed. `run` is one program
/// and nothing beside it; `start` is a deployment, which is where a node
/// has anyone to push to it.
fn drt(verb: &str, dir: &Path) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_drt"))
        .args([verb, "--config", "deploy.json"])
        .current_dir(dir)
        // Which plugin `drt` finds at the manifest's `exec` is decided by
        // the manifest's family: the plugin inherits this from `drt`.
        .env(WHICH_PLUGIN, plugin_in(dir))
        .output()
        .expect("drt starts");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// The family the root's `plugins` block wires, which is which plugin the
/// test binary has to be when `drt` starts it.
fn plugin_in(dir: &Path) -> &'static str {
    if dir.join("count.plugin.json").exists() {
        COUNT.family
    } else {
        "greet"
    }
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
        stdout.contains("other/hello\tdenied\t'other/hello' is outside this instance's grants\n"),
        "the program did not run on: {stdout}"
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
    assert!(lines.len() >= 4, "{stdout}");
    for (line, call) in lines
        .iter()
        .zip(["greet/hello", "greet/fail", "greet/nothing"])
    {
        assert_eq!(*line, format!("{call}\t{refusal}"), "stderr: {stderr}");
    }
}

/// What a plugin says unprompted reaches the node its process belongs to,
/// on the queue it named, and wakes a guest waiting there. Under `drt
/// start`: a deployment delivers what connectors say to their nodes, and
/// `drt run` has one program and nothing that pushes to it.
fn a_plugin_pushes_to_the_node_it_serves() {
    let me = std::env::current_exe().expect("this test's own path");
    let dir = root_running(WAITS_FOR_A_PUSH, &me, SCOPE);
    let (ok, stdout, stderr) = drt("start", dir.path());
    assert!(ok, "drt start failed: {stderr}");
    assert_eq!(
        stdout, "later\tok\npushed\tgood day again, ada\n",
        "stderr: {stderr}"
    );
}

/// A plugin that says what its node exists to serve has ended ends the
/// node: the guest's wait is never finished, and the deployment drains
/// at once rather than after the ten seconds the guest asked to wait.
fn a_plugin_ends_the_node_it_serves() {
    let me = std::env::current_exe().expect("this test's own path");
    let dir = root_running(IS_ENDED, &me, SCOPE);
    let begun = std::time::Instant::now();
    let (_, stdout, stderr) = drt("start", dir.path());
    assert_eq!(stdout, "bye\tok\n", "stderr: {stderr}");
    assert!(
        begun.elapsed() < std::time::Duration::from_secs(8),
        "the node waited out its own timeout: {:?}",
        begun.elapsed()
    );
}

/// A family written as a `Connector` and served as a plugin answers as
/// the same connector compiled in would: its state lasts across calls,
/// its scope is the deployment's, and its failure is its own sentence.
/// The manifest is the one the plugin printed.
fn a_connector_served_as_a_plugin_reads_as_a_builtin_would() {
    let dir = counting_root(COUNTS, "good day".into());
    let (ok, stdout, stderr) = run(dir.path());
    assert!(ok, "drt run failed: {stderr}");
    assert_eq!(stdout, COUNTED, "stderr: {stderr}");
}

/// A connector's `Notice` is a push once it is a plugin: the node it was
/// for is woken by it, under `drt start`, as it would be by a builtin's.
fn a_served_connectors_notice_reaches_its_node() {
    let dir = counting_root(COUNTS_LATER, "good day".into());
    let (ok, stdout, stderr) = drt("start", dir.path());
    assert!(ok, "drt start failed: {stderr}");
    assert_eq!(stdout, "later\tok\npushed\tcounted\n", "stderr: {stderr}");
}

/// The connector's own scope type judges the scope, in the plugin's
/// process, and what it says is every call's error.
fn a_served_connector_refuses_a_scope_in_its_own_words() {
    let dir = counting_root(COUNTS, 5.into());
    let (ok, stdout, stderr) = run(dir.path());
    assert!(ok, "drt run failed: {stderr}");
    assert_eq!(
        stdout.lines().next(),
        Some(
            "count/next\terror\tthe plugin 'count' refused the scope it was given: \
             the count plugin's scope is one word"
        ),
        "stderr: {stderr}"
    );
}
