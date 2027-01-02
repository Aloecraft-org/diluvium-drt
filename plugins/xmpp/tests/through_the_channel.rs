//! The plugin as a program: started by the host's side of the channel,
//! from the manifest it printed, against a scripted XMPP server.
//!
//! ## surface block
//!
//! - Entry points: the tests. Two drive the host's own
//!   [`PluginConnector`] the way the dispatcher does, so they need no
//!   `drt`. The third runs a guest through a real `drt` and is skipped
//!   unless [`DRT`] names one.
//! - Configurable values: [`DRT`], the environment variable naming a `drt`
//!   built without the xmpp connector and with `plugins` (`cargo build -p
//!   drt --no-default-features --features slim,plugins`); [`GUEST`], what
//!   that guest runs, and [`PRINTED`], what it must print; [`BOUND`].
//! - Fan-out: [`serve`], the server's script, one step per line.
//!
//! # Why the guest test is skipped by default
//!
//! A `drt` that carries `xmpp` refuses a plugin for it, and the `drt` the
//! workspace's test builds produce carries it or has no plugin channel at
//! all. The build that takes this plugin is its own cargo invocation, so
//! the test asks to be pointed at one.

#![cfg(any(unix, windows))]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::Command;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use base64::Engine;
use drt_caps::Scope;
use drt_connector::{Asker, CallResult, Caller, Connector};
use drt_connector_xmpp::XmppConnector;
use drt_plugin::connector::PluginConnector;
use drt_plugin::manifest::Manifest;
use drt_plugin::plugin::MANIFEST_FLAG;

/// Names a `drt` without the xmpp connector, to run [`GUEST`] through.
const DRT: &str = "DRT_TEST_PLUGIN_DRT";

/// How long anything here waits before it is a failure.
const BOUND: Duration = Duration::from_secs(10);

/// What the guest runs: log in asking to be woken, wait for the wake, read
/// the presence that caused it, write a message, read its echo, close.
const GUEST: &str = r#"
local inbox = queue.lookup("inbox")
local opened, status, detail = host.try("xmpp/connect", { resource = "r1", wake = "inbox" })
print("connect", status, opened and opened.jid or detail)
local _, woke = queue.wait({ inbox }, 10000)
print("woke", woke and woke.ready)
local got = host.try("xmpp/recv", { handle = opened.handle })
print("recv", got.events[1].show)
local _, sent = host.try("xmpp/send", { handle = opened.handle, to = "echo@localhost", body = "a<b>" })
print("send", sent)
got = host.try("xmpp/recv", { handle = opened.handle })
print("recv", got.events[1].body)
local _, closed = host.try("xmpp/close", { handle = opened.handle })
print("close", closed)
"#;

/// What it must print.
const PRINTED: &str = "\
connect\tok\tbot@localhost/r1
woke\trecv
recv\tdnd
send\tok
recv\ta<b>
close\tok
";

const HEADER: &str = "<?xml version='1.0'?><stream:stream xmlns='jabber:client' \
    xmlns:stream='http://etherx.jabber.org/streams' id='s' from='localhost' version='1.0'>";

/// Read until `needle` arrives in what comes next. Every step of the
/// script waits for an answer, so nothing it looks for arrives early.
fn until(sock: &mut TcpStream, seen: &mut String, needle: &str) {
    let from = seen.len();
    while !seen[from..].contains(needle) {
        let mut buf = [0u8; 4096];
        let n = sock.read(&mut buf).expect("the client's bytes");
        assert!(n > 0, "the client hung up before sending {needle}: {seen}");
        seen.push_str(&String::from_utf8_lossy(&buf[..n]));
    }
}

/// One client, scripted: PLAIN login, bind, a presence from `alice` once
/// the client is present, and every message echoed back from `echo`.
/// Returns what the client sent, for the test to check after it closes.
fn serve(listener: TcpListener) -> String {
    let (mut s, _) = listener.accept().expect("a client");
    s.set_read_timeout(Some(BOUND)).unwrap();
    let mut seen = String::new();
    until(&mut s, &mut seen, "<stream:stream");
    write!(
        s,
        "{HEADER}<stream:features><mechanisms xmlns='urn:ietf:params:xml:ns:xmpp-sasl'>\
         <mechanism>PLAIN</mechanism></mechanisms></stream:features>"
    )
    .unwrap();
    until(&mut s, &mut seen, "</auth>");
    let expect = base64::engine::general_purpose::STANDARD.encode(b"\0bot\0bot-pw");
    assert!(seen.contains(&expect), "{seen}");
    s.write_all(b"<success xmlns='urn:ietf:params:xml:ns:xmpp-sasl'/>")
        .unwrap();
    until(&mut s, &mut seen, "<stream:stream");
    write!(
        s,
        "{HEADER}<stream:features><bind xmlns='urn:ietf:params:xml:ns:xmpp-bind'/>\
         </stream:features>"
    )
    .unwrap();
    until(&mut s, &mut seen, "</iq>");
    s.write_all(
        b"<iq type='result' id='bind'><bind xmlns='urn:ietf:params:xml:ns:xmpp-bind'>\
          <jid>bot@localhost/r1</jid></bind></iq>",
    )
    .unwrap();
    until(&mut s, &mut seen, "<presence/>");
    s.write_all(b"<presence from='alice@localhost/x'><show>dnd</show></presence>")
        .unwrap();
    until(&mut s, &mut seen, "</message>");
    let body = seen
        .rsplit("<body>")
        .next()
        .unwrap()
        .split("</body>")
        .next()
        .unwrap()
        .to_string();
    write!(
        s,
        "<message from='echo@localhost' type='chat' id='e1'><body>{body}</body></message>"
    )
    .unwrap();
    until(&mut s, &mut seen, "</stream:stream>");
    s.write_all(b"</stream:stream>").unwrap();
    seen
}

/// A scripted server on a port of its own, and the scope that reaches it.
fn server() -> (JoinHandle<String>, serde_json::Value) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = listener.local_addr().unwrap().port();
    let scope = serde_json::json!({
        "jid": "bot@localhost", "password": "bot-pw", "host": "127.0.0.1", "port": port,
        "tls": "none", "allow": ["@localhost"],
    });
    (std::thread::spawn(move || serve(listener)), scope)
}

/// The manifest the built plugin prints about itself.
fn printed_manifest() -> Vec<u8> {
    let printed = Command::new(env!("CARGO_BIN_EXE_drt-plugin-xmpp"))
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
    PluginConnector::new("xmpp", manifest).expect("a node manifest is served")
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

/// The whole family through the frames: a session opened by a process the
/// host started, a wake that arrives as a push addressed to the node that
/// asked for it, a message each way, and a close the server sees.
#[test]
fn a_session_is_held_by_the_plugin_and_wakes_its_node() {
    let (server, scope) = server();
    let scope = scope_of(&scope);
    let c = plugin();
    let node = Caller::Node(3);

    let opened = call(
        &c,
        node,
        "xmpp/connect",
        vec![("resource", "r1".into()), ("wake", "inbox".into())],
        &scope,
    )
    .expect("a session");
    assert_eq!(get(&opened, "jid").as_str(), Some("bot@localhost/r1"));
    let handle = get(&opened, "handle").clone();

    // The presence arrives, and the node is told so on the queue it named.
    let notices = within(|| c.notices());
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert_eq!(notices[0].owner, node);
    assert_eq!(notices[0].queue, "inbox");
    assert_eq!(get(&notices[0].message, "ready").as_str(), Some("recv"));
    assert_eq!(get(&notices[0].message, "handle"), &handle);

    let got = call(
        &c,
        node,
        "xmpp/recv",
        vec![("handle", handle.clone())],
        &scope,
    )
    .expect("the presence");
    let events = get(&got, "events").as_array().expect("events").clone();
    assert_eq!(get(&events[0], "show").as_str(), Some("dnd"), "{events:?}");

    call(
        &c,
        node,
        "xmpp/send",
        vec![
            ("handle", handle.clone()),
            ("to", "echo@localhost".into()),
            ("body", "a<b>".into()),
        ],
        &scope,
    )
    .expect("the message is queued");
    let got = call(
        &c,
        node,
        "xmpp/recv",
        vec![("handle", handle.clone())],
        &scope,
    )
    .expect("the echo");
    let echoed = &get(&got, "events").as_array().expect("events")[0];
    assert_eq!(get(echoed, "body").as_str(), Some("a<b>"));
    assert_eq!(get(echoed, "from").as_str(), Some("echo@localhost"));

    call(&c, node, "xmpp/close", vec![("handle", handle)], &scope).expect("closed");
    let seen = server.join().expect("the server's script ran to its end");
    assert!(
        seen.contains("<presence type='unavailable'/></stream:stream>"),
        "{seen}"
    );
}

/// What the plugin refuses, it refuses in the builtin's words: the same
/// call to the connector compiled into this test reads the same.
#[test]
fn a_refusal_reads_as_the_builtins_does() {
    let (_server, scope) = server();
    let scope = scope_of(&scope);
    let builtin = XmppConnector::with_password("bot-pw".into());
    let c = plugin();
    let node = Caller::Node(3);
    for (target, args) in [
        ("xmpp/nothing", vec![]),
        ("xmpp/recv", vec![("handle", 99.into())]),
        (
            "xmpp/send",
            vec![("handle", 99.into()), ("to", "eve@elsewhere".into())],
        ),
    ] {
        let from_plugin = call(&c, node, target, args.clone(), &scope).unwrap_err();
        let from_builtin = call(&builtin, node, target, args, &scope).unwrap_err();
        assert_eq!(from_plugin.to_string(), from_builtin.to_string());
    }
}

/// A password the plugin would have to ask for is refused, naming the
/// line, on every call: a plugin has no terminal.
#[test]
fn a_password_that_must_be_asked_for_is_refused() {
    let scope = scope_of(&serde_json::json!({
        "jid": "bot@localhost", "password": { "prompt": "hidden" },
        "host": "127.0.0.1", "tls": "none", "allow": ["*"],
    }));
    let c = plugin();
    let refused = call(&c, Caller::Node(3), "xmpp/connect", vec![], &scope).unwrap_err();
    let text = refused.to_string();
    assert!(
        text.starts_with("the plugin 'xmpp' refused the scope it was given: "),
        "{text}"
    );
    assert!(text.contains("plugins.xmpp.scope.password"), "{text}");
    assert!(text.contains("a plugin has no terminal"), "{text}");
}

/// A guest reaches the plugin through a real `drt`: a deployment whose
/// `plugins` block wires `xmpp`, a program that asks to be woken, and a
/// `drt` that does not carry the family. Skipped unless [`DRT`] names one.
#[test]
fn a_guest_reaches_the_plugin_through_a_drt_without_xmpp() {
    let Ok(drt) = std::env::var(DRT) else {
        println!("skipped: {DRT} names no drt built without the xmpp connector");
        return;
    };
    let (server, scope) = server();
    let dir = tempfile::tempdir().expect("a temp dir");
    std::fs::write(dir.path().join("app.dlua"), GUEST).unwrap();
    std::fs::write(dir.path().join("xmpp.plugin.json"), printed_manifest()).unwrap();
    let config = serde_json::json!({
        "program": { "path": "app.dlua" },
        "caps": [{ "capability": "host:xmpp/*" }],
        "plugins": { "xmpp": { "manifest": "xmpp.plugin.json", "scope": scope } },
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
    let seen = server.join().expect("the server's script ran to its end");
    assert!(
        seen.contains("<presence type='unavailable'/></stream:stream>"),
        "{seen}"
    );
}
