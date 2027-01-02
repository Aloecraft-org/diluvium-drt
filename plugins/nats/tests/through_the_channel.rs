//! The plugin as a program: started by the host's side of the channel,
//! from the manifest it printed, serving and reaching a NATS server of its
//! own.
//!
//! ## surface block
//!
//! - Entry points: the tests. Two drive the host's own
//!   [`PluginConnector`] the way the dispatcher does, so they need no
//!   `drt`. The third runs a guest through a real `drt` and is skipped
//!   unless [`DRT`] names one.
//! - Configurable values: [`DRT`], the environment variable naming a `drt`
//!   with the plugin channel (`full`, or `cargo build -p drt
//!   --no-default-features --features slim,plugins`); [`GUEST`], what that
//!   guest runs, and [`PRINTED`], what it must print; [`BOUND`].
//! - Fan-out: none.
//!
//! No server is started here: the scope lets the program start one on a
//! port the system picks, and the program does.

#![cfg(any(unix, windows))]

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use drt_caps::Scope;
use drt_connector::{Asker, CallResult, Caller, Connector};
use drt_plugin::connector::PluginConnector;
use drt_plugin::manifest::Manifest;
use drt_plugin::plugin::MANIFEST_FLAG;

/// Names a `drt` with the plugin channel, to run [`GUEST`] through.
const DRT: &str = "DRT_TEST_PLUGIN_DRT";

/// How long anything here waits before it is a failure.
const BOUND: Duration = Duration::from_secs(10);

/// What the guest runs: start a server, connect to it asking to be woken,
/// subscribe, publish, wait for the wake, read the message, try a subject
/// the scope does not list, close both.
const GUEST: &str = r#"
local inbox = queue.lookup("inbox")
local server = host.call("nats/serve", {})
local c = host.call("nats/connect", { name = "guest", wake = "inbox" })
print("connect", c.server)
host.call("nats/subscribe", { handle = c.handle, subject = "greet.*" })
host.call("nats/publish", { handle = c.handle, subject = "greet.world", data = "hello", headers = { From = "drt" } })
local _, woke = queue.wait({ inbox }, 10000)
print("woke", woke and woke.ready)
local got = host.call("nats/recv", { handle = c.handle })
print("recv", got.events[1].subject, got.events[1].data, got.events[1].headers.From)
local _, status, detail = host.try("nats/publish", { handle = c.handle, subject = "other", data = "x" })
print("refused", status, detail)
host.call("nats/close", { handle = c.handle })
host.call("nats/close", { handle = server.handle })
print("closed")
"#;

/// What it must print.
const PRINTED: &str = "\
connect\tdrt
woke\trecv
recv\tgreet.world\thello\tdrt
refused\terror\t'other' is not a subject this instance may publish to (the scope's publish)
closed
";

/// A scope that lets the program start a server on a port of the
/// system's choosing and use `greet.*` on it, behind a token in a file.
fn scope(dir: &Path) -> serde_json::Value {
    std::fs::write(dir.join("nats.token"), "s3cret\n").unwrap();
    serde_json::json!({
        "serve": "127.0.0.1:0",
        "token": { "file": dir.join("nats.token") },
        "publish": ["greet.*"], "subscribe": ["greet.*"],
    })
}

/// The manifest the built plugin prints about itself.
fn printed_manifest() -> Vec<u8> {
    let printed = Command::new(env!("CARGO_BIN_EXE_drt-plugin-nats"))
        .arg(MANIFEST_FLAG)
        .output()
        .expect("the plugin starts");
    assert!(
        printed.status.success(),
        "the plugin would not print its manifest: {}",
        String::from_utf8_lossy(&printed.stderr)
    );
    printed.stdout
}

/// The host's side of the channel, over the manifest the plugin printed.
fn plugin() -> PluginConnector {
    let manifest = Manifest::parse(&printed_manifest()).expect("the host reads it");
    PluginConnector::new("nats", manifest).expect("a node manifest is served")
}

fn scope_of(json: &serde_json::Value) -> Scope {
    Scope(rmpv::ext::to_value(json).expect("a scope that is a value"))
}

fn call(
    c: &dyn Connector,
    caller: Caller,
    target: &str,
    args: Vec<(&str, rmpv::Value)>,
    scope: &Scope,
) -> CallResult {
    let asker = Asker {
        caller,
        grants: &[],
        unscoped: false,
    };
    let args = rmpv::Value::Map(args.into_iter().map(|(k, v)| (k.into(), v)).collect());
    pollster::block_on(c.call_as(&asker, target, Some(args), Some(scope)))
}

fn get<'a>(map: &'a rmpv::Value, key: &str) -> &'a rmpv::Value {
    map.as_map()
        .and_then(|m| m.iter().find(|(k, _)| k.as_str() == Some(key)))
        .map(|(_, v)| v)
        .unwrap_or(&rmpv::Value::Nil)
}

/// Ask until `look` has something, the way the drive loop asks every step.
fn within<T>(mut look: impl FnMut() -> Vec<T>) -> Vec<T> {
    let deadline = Instant::now() + BOUND;
    loop {
        let seen = look();
        if !seen.is_empty() || Instant::now() >= deadline {
            return seen;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The whole family through the frames: a server and a connection held by
/// a process the host started, a wake that arrives as a push addressed to
/// the node that asked for it, a message, a request answered, and a close
/// that ends both.
#[test]
fn a_server_and_a_connection_are_held_by_the_plugin_and_wake_their_node() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let scope = scope_of(&scope(dir.path()));
    let c = plugin();
    let node = Caller::Node(3);

    let served = call(&c, node, "nats/serve", vec![], &scope).expect("a server");
    let addr = get(&served, "addr").as_str().expect("an address");
    assert!(addr.starts_with("127.0.0.1:"), "{addr}");
    let opened = call(
        &c,
        node,
        "nats/connect",
        vec![("wake", "inbox".into())],
        &scope,
    )
    .expect("a connection");
    assert_eq!(get(&opened, "server").as_str(), Some("drt"));
    let handle = get(&opened, "handle").clone();
    let with = |target: &str, mut args: Vec<(&'static str, rmpv::Value)>| {
        args.push(("handle", handle.clone()));
        call(&c, node, target, args, &scope)
    };

    with("nats/subscribe", vec![("subject", "greet.*".into())]).expect("subscribed");
    with(
        "nats/publish",
        vec![("subject", "greet.world".into()), ("data", "hello".into())],
    )
    .expect("published");

    // The message arrives, and the node is told so on the queue it named.
    let notices = within(|| c.notices());
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert_eq!(notices[0].owner, node);
    assert_eq!(notices[0].queue, "inbox");
    assert_eq!(get(&notices[0].message, "ready").as_str(), Some("recv"));
    assert_eq!(get(&notices[0].message, "handle"), &handle);

    let got = with("nats/recv", vec![]).expect("the message");
    let events = get(&got, "events").as_array().expect("events").clone();
    assert_eq!(
        get(&events[0], "data").as_str(),
        Some("hello"),
        "{events:?}"
    );

    // A request it answers itself: the subscription hands it the question
    // with a reply subject, which it may publish to though `greet.*` does
    // not reach it. Each call is a thread of the plugin's, so the request
    // waits while the answer is made.
    let answer = std::thread::scope(|threads| {
        let asked = threads.spawn(|| {
            with(
                "nats/request",
                vec![("subject", "greet.you".into()), ("data", "?".into())],
            )
        });
        let got = with("nats/recv", vec![]).expect("the question");
        let question = &get(&got, "events").as_array().expect("events")[0];
        let reply_to = get(question, "reply").as_str().expect("a reply subject");
        with(
            "nats/publish",
            vec![("subject", reply_to.into()), ("data", "!".into())],
        )
        .expect("answered");
        asked.join().unwrap()
    })
    .expect("an answer");
    assert_eq!(get(&answer, "data").as_str(), Some("!"));

    // What the scope does not list is refused in the connector's words.
    let refused = with("nats/subscribe", vec![("subject", ">".into())]).unwrap_err();
    assert_eq!(
        refused.to_string(),
        "'>' is not a subject this instance may subscribe to (the scope's subscribe)"
    );

    // Stopping the server ends the connection.
    let server = get(&served, "handle").clone();
    call(&c, node, "nats/close", vec![("handle", server)], &scope).expect("stopped");
    let got = with("nats/recv", vec![]).expect("the end");
    assert_eq!(
        get(&got, "closed").as_str(),
        Some("the server closed the connection")
    );
}

/// A secret the plugin would have to ask for is refused, naming the line,
/// on every call: a plugin has no terminal.
#[test]
fn a_secret_that_must_be_asked_for_is_refused() {
    let scope = scope_of(&serde_json::json!({
        "url": "nats://127.0.0.1:4222", "token": { "prompt": "hidden" }, "publish": [">"],
    }));
    let c = plugin();
    let refused = call(&c, Caller::Node(3), "nats/connect", vec![], &scope).unwrap_err();
    let text = refused.to_string();
    assert!(
        text.starts_with("the plugin 'nats' refused the scope it was given: "),
        "{text}"
    );
    assert!(text.contains("plugins.nats.scope"), "{text}");
    assert!(text.contains("a plugin has no terminal"), "{text}");
}

/// A guest reaches the plugin through a real `drt`: a deployment whose
/// `plugins` block wires `nats`, and a program that starts the server,
/// talks through it and stops it. Skipped unless [`DRT`] names a `drt`.
#[test]
fn a_guest_serves_and_talks_through_a_real_drt() {
    let Ok(drt) = std::env::var(DRT) else {
        println!("skipped: {DRT} names no drt with the plugin channel");
        return;
    };
    let dir = tempfile::tempdir().expect("a temp dir");
    std::fs::write(dir.path().join("app.dlua"), GUEST).unwrap();
    std::fs::write(dir.path().join("nats.plugin.json"), printed_manifest()).unwrap();
    let config = serde_json::json!({
        "program": { "path": "app.dlua" },
        "caps": [{ "capability": "host:nats/*" }],
        "plugins": { "nats": { "manifest": "nats.plugin.json", "scope": scope(dir.path()) } },
    });
    std::fs::write(dir.path().join("deploy.json"), config.to_string()).unwrap();
    let out = Command::new(Path::new(&drt))
        .args(["start", "--config", "deploy.json"])
        .current_dir(dir.path())
        .output()
        .expect("drt starts");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "drt start failed: {stderr}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
        PRINTED,
        "stderr: {stderr}"
    );
}
