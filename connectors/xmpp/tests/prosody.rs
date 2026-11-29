//! The connector against a real Prosody: STARTTLS with a certificate the
//! scope trusts through `extra_roots`, SCRAM, bind, a message each way,
//! presence between two accounts, and direct TLS.
//!
//! Skipped (and passing) when `prosody` is not installed, unless
//! `DRT_TEST_REQUIRE_XMPP=1`, which makes a missing Prosody a failure.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use drt_caps::Scope;
use drt_connector::Connector;
use drt_connector_xmpp::XmppConnector;

const BOUND: Duration = Duration::from_secs(20);

fn drive<T>(fut: impl Future<Output = T>) -> T {
    let mut fut = std::pin::pin!(fut);
    let start = Instant::now();
    loop {
        if let Poll::Ready(v) = fut.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            return v;
        }
        assert!(start.elapsed() < BOUND, "the call never became ready");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn v(entries: Vec<(&str, rmpv::Value)>) -> rmpv::Value {
    rmpv::Value::Map(entries.into_iter().map(|(k, v)| (k.into(), v)).collect())
}

fn get<'a>(m: &'a rmpv::Value, k: &str) -> &'a rmpv::Value {
    m.as_map()
        .unwrap()
        .iter()
        .find(|(key, _)| key.as_str() == Some(k))
        .map(|(_, v)| v)
        .unwrap_or(&rmpv::Value::Nil)
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

struct Prosody {
    child: Child,
    dir: PathBuf,
    starttls: u16,
    direct: u16,
}

impl Drop for Prosody {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn prosody() -> Option<Prosody> {
    let found = Command::new("prosody")
        .arg("--help")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok();
    if !found {
        if std::env::var("DRT_TEST_REQUIRE_XMPP").as_deref() == Ok("1") {
            panic!("DRT_TEST_REQUIRE_XMPP=1 and prosody is not installed");
        }
        eprintln!("skipped: prosody is not installed");
        return None;
    }
    let dir = std::env::temp_dir().join(format!("drt-xmpp-{}-{}", std::process::id(), free_port()));
    std::fs::create_dir_all(dir.join("data")).unwrap();
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    std::fs::write(dir.join("localhost.crt"), cert.cert.pem()).unwrap();
    std::fs::write(dir.join("localhost.key"), cert.key_pair.serialize_pem()).unwrap();
    let (starttls, direct) = (free_port(), free_port());
    let d = dir.display();
    std::fs::write(
        dir.join("prosody.cfg.lua"),
        format!(
            r#"
pidfile = "{d}/prosody.pid"
data_path = "{d}/data"
run_as_root = true
log = {{ debug = "{d}/prosody.log" }}
interfaces = {{ "127.0.0.1" }}
c2s_ports = {{ {starttls} }}
c2s_direct_tls_ports = {{ {direct} }}
c2s_direct_tls_ssl = {{ certificate = "{d}/localhost.crt"; key = "{d}/localhost.key" }}
s2s_ports = {{ }}
http_ports = {{ }}
https_ports = {{ }}
modules_enabled = {{ "roster"; "saslauth"; "tls"; "disco"; "ping" }}
modules_disabled = {{ "s2s"; "offline" }}
authentication = "internal_hashed"
c2s_require_encryption = true
VirtualHost "localhost"
    ssl = {{ certificate = "{d}/localhost.crt"; key = "{d}/localhost.key" }}
"#
        ),
    )
    .unwrap();
    let cfg = dir.join("prosody.cfg.lua");
    for (user, pw) in [("bot", "bot-pw"), ("alice", "alice-pw")] {
        let ok = Command::new("prosodyctl")
            .arg("--config")
            .arg(&cfg)
            .args(["register", user, "localhost", pw])
            .stdout(Stdio::null())
            .status()
            .unwrap()
            .success();
        assert!(ok, "prosodyctl register {user}");
    }
    let child = Command::new("prosody")
        .arg("--config")
        .arg(&cfg)
        .arg("-F")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let up = Instant::now();
    while std::net::TcpStream::connect(("127.0.0.1", starttls)).is_err() {
        assert!(
            up.elapsed() < BOUND,
            "prosody never listened; see {d}/prosody.log"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    Some(Prosody {
        child,
        dir,
        starttls,
        direct,
    })
}

fn scope(p: &Prosody, user: &str, tls: &str, allow: &str) -> Scope {
    let port = if tls == "direct" {
        p.direct
    } else {
        p.starttls
    };
    let json = format!(
        r#"{{"jid": "{user}@localhost", "password": "{user}-pw", "host": "127.0.0.1",
            "port": {port}, "tls": "{tls}", "extra_roots": ["{}"], "allow": [{allow}]}}"#,
        Path::new(&p.dir).join("localhost.crt").display()
    );
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    Scope(rmpv::ext::to_value(value).unwrap())
}

fn wired(scope: &Scope) -> XmppConnector {
    XmppConnector::wired(Some(scope), &|_, _| Err("no prompt".into())).unwrap()
}

/// Every event that arrives within `bound`, until `done` says enough.
fn events_until(
    c: &XmppConnector,
    scope: &Scope,
    handle: &rmpv::Value,
    done: impl Fn(&[rmpv::Value]) -> bool,
) -> Vec<rmpv::Value> {
    let mut seen = Vec::new();
    let start = Instant::now();
    while !done(&seen) {
        assert!(
            start.elapsed() < BOUND,
            "never saw what was wanted: {seen:?}"
        );
        let got = drive(c.call(
            "xmpp/recv",
            Some(v(vec![("handle", handle.clone()), ("wait", false.into())])),
            Some(scope),
        ))
        .unwrap();
        assert!(get(&got, "closed").is_nil(), "{got:?}");
        seen.extend(get(&got, "events").as_array().unwrap().iter().cloned());
        std::thread::sleep(Duration::from_millis(20));
    }
    seen
}

#[test]
fn two_accounts_log_in_over_starttls_and_talk() {
    let Some(p) = prosody() else { return };
    let bot_scope = scope(&p, "bot", "starttls", r#""alice@localhost""#);
    let alice_scope = scope(&p, "alice", "direct", r#""@localhost""#);
    let bot = wired(&bot_scope);
    let alice = wired(&alice_scope);

    let b = drive(bot.call(
        "xmpp/connect",
        Some(v(vec![("resource", "drt".into())])),
        Some(&bot_scope),
    ))
    .unwrap();
    assert_eq!(get(&b, "jid").as_str(), Some("bot@localhost/drt"));
    let bh = get(&b, "handle").clone();
    let a = drive(alice.call("xmpp/connect", None, Some(&alice_scope))).unwrap();
    let ah = get(&a, "handle").clone();
    assert!(get(&a, "jid")
        .as_str()
        .unwrap()
        .starts_with("alice@localhost/"));

    // Bot may write to alice; nobody else.
    let refused = drive(bot.call(
        "xmpp/send",
        Some(v(vec![
            ("handle", bh.clone()),
            ("to", "eve@localhost".into()),
            ("body", "hi".into()),
        ])),
        Some(&bot_scope),
    ))
    .unwrap_err();
    assert!(refused.detail.contains("allow"), "{refused:?}");

    let sent = drive(bot.call(
        "xmpp/send",
        Some(v(vec![
            ("handle", bh.clone()),
            ("to", "alice@localhost".into()),
            ("body", "1 < 2 & that's \"it\"".into()),
            ("thread", "t1".into()),
        ])),
        Some(&bot_scope),
    ))
    .unwrap();
    let id = get(&sent, "id").as_str().unwrap().to_string();
    let got = events_until(&alice, &alice_scope, &ah, |seen| {
        seen.iter()
            .any(|e| get(e, "kind").as_str() == Some("message"))
    });
    let msg = got
        .iter()
        .find(|e| get(e, "kind").as_str() == Some("message"))
        .unwrap();
    assert_eq!(get(msg, "from").as_str(), Some("bot@localhost/drt"));
    assert_eq!(get(msg, "body").as_str(), Some("1 < 2 & that's \"it\""));
    assert_eq!(get(msg, "type").as_str(), Some("chat"));
    assert_eq!(get(msg, "thread").as_str(), Some("t1"));
    assert_eq!(get(msg, "id").as_str(), Some(id.as_str()));

    // Alice answers to the full JID; the bot hears it.
    drive(alice.call(
        "xmpp/send",
        Some(v(vec![
            ("handle", ah.clone()),
            ("to", "bot@localhost/drt".into()),
            ("body", "pong".into()),
        ])),
        Some(&alice_scope),
    ))
    .unwrap();
    let got = events_until(&bot, &bot_scope, &bh, |seen| {
        seen.iter().any(|e| get(e, "body").as_str() == Some("pong"))
    });
    assert!(got.iter().any(|e| get(e, "from")
        .as_str()
        .unwrap_or("")
        .starts_with("alice@localhost/")));

    // Directed presence, with a show and a status, arrives as presence.
    drive(alice.call(
        "xmpp/presence",
        Some(v(vec![
            ("handle", ah.clone()),
            ("to", "bot@localhost".into()),
            ("show", "away".into()),
            ("status", "lunch".into()),
        ])),
        Some(&alice_scope),
    ))
    .unwrap();
    let got = events_until(&bot, &bot_scope, &bh, |seen| {
        seen.iter()
            .any(|e| get(e, "status").as_str() == Some("lunch"))
    });
    let pres = got
        .iter()
        .find(|e| get(e, "status").as_str() == Some("lunch"))
        .unwrap();
    assert_eq!(get(pres, "kind").as_str(), Some("presence"));
    assert_eq!(get(pres, "type").as_str(), Some("available"));
    assert_eq!(get(pres, "show").as_str(), Some("away"));

    // A subscription request is a presence of type subscribe.
    drive(alice.call(
        "xmpp/presence",
        Some(v(vec![
            ("handle", ah.clone()),
            ("to", "bot@localhost".into()),
            ("type", "subscribe".into()),
        ])),
        Some(&alice_scope),
    ))
    .unwrap();
    events_until(&bot, &bot_scope, &bh, |seen| {
        seen.iter()
            .any(|e| get(e, "type").as_str() == Some("subscribe"))
    });

    // Close: the bot's recv on a closed handle is no such handle; alice
    // sees the bot go unavailable.
    drive(bot.call(
        "xmpp/close",
        Some(v(vec![("handle", bh.clone())])),
        Some(&bot_scope),
    ))
    .unwrap();
    let gone =
        drive(bot.call("xmpp/recv", Some(v(vec![("handle", bh)])), Some(&bot_scope))).unwrap_err();
    assert!(gone.detail.contains("no such handle"), "{gone:?}");
}

#[test]
fn a_wrong_password_and_an_untrusted_certificate_fail_the_connect() {
    let Some(p) = prosody() else { return };
    let mut s = scope(&p, "bot", "starttls", r#""*""#);
    let bad = XmppConnector::with_password("wrong".into());
    let err = drive(bad.call("xmpp/connect", None, Some(&s))).unwrap_err();
    assert!(err.detail.contains("refused the login"), "{err:?}");

    // The same server without extra_roots: its self-signed certificate is
    // not trusted, and nothing is sent past the handshake.
    let json = format!(
        r#"{{"jid": "bot@localhost", "password": "bot-pw", "host": "127.0.0.1", "port": {}, "allow": ["*"]}}"#,
        p.starttls
    );
    s = Scope(
        rmpv::ext::to_value(serde_json::from_str::<serde_json::Value>(&json).unwrap()).unwrap(),
    );
    let err = drive(wired(&s).call("xmpp/connect", None, Some(&s))).unwrap_err();
    assert!(err.detail.starts_with("tls"), "{err:?}");

    // Prosody requires encryption: a plain-text scope never gets to SASL.
    let json = format!(
        r#"{{"jid": "bot@localhost", "password": "bot-pw", "host": "127.0.0.1", "port": {}, "tls": "none", "allow": ["*"]}}"#,
        p.starttls
    );
    s = Scope(
        rmpv::ext::to_value(serde_json::from_str::<serde_json::Value>(&json).unwrap()).unwrap(),
    );
    let err = drive(wired(&s).call("xmpp/connect", None, Some(&s))).unwrap_err();
    assert!(err.detail.contains("SASL"), "{err:?}");
}
