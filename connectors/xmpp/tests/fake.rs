//! The connector against a scripted server on loopback, plain text: the
//! session task's whole life without Prosody, so CI covers it everywhere.
//! The server offers PLAIN, binds, pings the client, and echoes each
//! message back from `echo@localhost`; `tests/prosody.rs` covers TLS and
//! SCRAM against a real one.

use std::future::Future;
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use base64::Engine;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use drt_caps::Scope;
use drt_connector::Connector;
use drt_connector_xmpp::XmppConnector;

const BOUND: Duration = Duration::from_secs(10);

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

const HEADER: &str = "<?xml version='1.0'?><stream:stream xmlns='jabber:client' \
    xmlns:stream='http://etherx.jabber.org/streams' id='s' from='localhost' version='1.0'>";

/// Read until `needle` arrives in what comes next. Every step of the
/// script waits for an answer, so nothing it looks for arrives early.
async fn until(sock: &mut tokio::net::TcpStream, seen: &mut String, needle: &str) {
    let from = seen.len();
    while !seen[from..].contains(needle) {
        let mut buf = [0u8; 4096];
        let n = sock.read(&mut buf).await.unwrap();
        assert!(n > 0, "the client hung up before sending {needle}: {seen}");
        seen.push_str(&String::from_utf8_lossy(&buf[..n]));
    }
}

/// One client, scripted. Returns what the client sent, for the test to
/// check after the session closes.
async fn serve(listener: tokio::net::TcpListener) -> String {
    let (mut s, _) = listener.accept().await.unwrap();
    let mut seen = String::new();
    until(&mut s, &mut seen, "<stream:stream").await;
    s.write_all(
        format!(
            "{HEADER}<stream:features><mechanisms xmlns='urn:ietf:params:xml:ns:xmpp-sasl'>\
        <mechanism>PLAIN</mechanism></mechanisms></stream:features>"
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    until(&mut s, &mut seen, "</auth>").await;
    let expect = base64::engine::general_purpose::STANDARD.encode(b"\0bot\0bot-pw");
    assert!(seen.contains(&expect), "{seen}");
    s.write_all(b"<success xmlns='urn:ietf:params:xml:ns:xmpp-sasl'/>")
        .await
        .unwrap();
    until(&mut s, &mut seen, "<stream:stream").await;
    // The features split across two writes, with a keepalive between
    // stanzas later: the reader must frame on bytes, not on reads.
    s.write_all(format!("{HEADER}<stream:features><bind xmlns='urn:ietf:pa").as_bytes())
        .await
        .unwrap();
    s.flush().await.unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    s.write_all(b"rams:xml:ns:xmpp-bind'/></stream:features>")
        .await
        .unwrap();
    until(&mut s, &mut seen, "</iq>").await;
    assert!(seen.contains("<resource>r1</resource>"), "{seen}");
    s.write_all(
        b"<iq type='result' id='bind'><bind xmlns='urn:ietf:params:xml:ns:xmpp-bind'>\
        <jid>bot@localhost/r1</jid></bind></iq>",
    )
    .await
    .unwrap();
    until(&mut s, &mut seen, "<presence/>").await;
    s.write_all(
        b" <iq type='get' id='p1' from='localhost'><ping xmlns='urn:xmpp:ping'/></iq>\
        <iq type='get' id='v1' from='localhost'><query xmlns='jabber:iq:version'/></iq>",
    )
    .await
    .unwrap();
    until(&mut s, &mut seen, "id='v1'").await;
    s.write_all(b"<presence from='alice@localhost/x'><show>dnd</show><priority>5</priority></presence>\
        <message from='alice@localhost/x' type='chat'><active xmlns='http://jabber.org/protocol/chatstates'/></message>").await.unwrap();
    until(&mut s, &mut seen, "</message>").await;
    let body = seen
        .rsplit("<body>")
        .next()
        .unwrap()
        .split("</body>")
        .next()
        .unwrap()
        .to_string();
    s.write_all(
        format!("<message from='echo@localhost' type='chat' id='e1'><body>{body}</body></message>")
            .as_bytes(),
    )
    .await
    .unwrap();
    until(&mut s, &mut seen, "</stream:stream>").await;
    s.write_all(b"</stream:stream>").await.unwrap();
    seen
}

#[test]
fn a_session_logs_in_answers_pings_and_carries_messages() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let listener = rt
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = rt.spawn(serve(listener));

    let json = format!(
        r#"{{"jid": "bot@localhost", "password": "bot-pw", "host": "127.0.0.1", "port": {port},
            "tls": "none", "allow": ["@localhost"]}}"#
    );
    let scope = Scope(
        rmpv::ext::to_value(serde_json::from_str::<serde_json::Value>(&json).unwrap()).unwrap(),
    );
    let c = XmppConnector::wired(Some(&scope), &|_, _| Err("no prompt".into())).unwrap();
    let opened = drive(c.call(
        "xmpp/connect",
        Some(v(vec![("resource", "r1".into())])),
        Some(&scope),
    ))
    .unwrap();
    assert_eq!(get(&opened, "jid").as_str(), Some("bot@localhost/r1"));
    let h = get(&opened, "handle").clone();

    // The presence arrives; the chat-state message with no body does not.
    let got = drive(c.call(
        "xmpp/recv",
        Some(v(vec![("handle", h.clone())])),
        Some(&scope),
    ))
    .unwrap();
    let events = get(&got, "events").as_array().unwrap().clone();
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(get(&events[0], "show").as_str(), Some("dnd"));
    assert_eq!(get(&events[0], "priority").as_i64(), Some(5));

    drive(c.call(
        "xmpp/send",
        Some(v(vec![
            ("handle", h.clone()),
            ("to", "echo@localhost".into()),
            ("body", "a<b>".into()),
        ])),
        Some(&scope),
    ))
    .unwrap();
    let got = drive(c.call(
        "xmpp/recv",
        Some(v(vec![("handle", h.clone())])),
        Some(&scope),
    ))
    .unwrap();
    let echoed = &get(&got, "events").as_array().unwrap()[0];
    assert_eq!(get(echoed, "body").as_str(), Some("a<b>"));
    assert_eq!(get(echoed, "from").as_str(), Some("echo@localhost"));

    drive(c.call("xmpp/close", Some(v(vec![("handle", h)])), Some(&scope))).unwrap();
    let seen = rt
        .block_on(async { tokio::time::timeout(BOUND, server).await })
        .unwrap()
        .unwrap();
    assert!(
        seen.contains("<iq type='result' id='p1' to='localhost'/>"),
        "the ping went unanswered: {seen}"
    );
    assert!(
        seen.contains("id='v1' to='localhost'><error type='cancel'><service-unavailable"),
        "{seen}"
    );
    assert!(
        seen.contains("<presence type='unavailable'/></stream:stream>"),
        "{seen}"
    );
}
