//! The connector against a real NATS server: `nats-server-rs`, started in
//! this process on a port of its own.
//!
//! ## surface block
//!
//! - Entry points: the tests, each one thing a deployment relies on.
//! - Configurable values: [`BOUND`], how long anything waits before it is
//!   a failure.
//! - Fan-out: none.

use std::future::Future;
use std::time::{Duration, Instant};

use drt_caps::Scope;
use drt_connector::{Asker, CallResult, Caller, Connector};
use drt_connector_nats::NatsConnector;
use nats_server::{Auth, Config, Server};

const BOUND: Duration = Duration::from_secs(10);

/// A server on a free loopback port, and what stops it.
struct Running {
    port: u16,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    _runtime: tokio::runtime::Runtime,
}

impl Running {
    fn start(auth: Auth) -> Running {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let server = runtime
            .block_on(Server::bind(Config {
                addr: "127.0.0.1:0".parse().unwrap(),
                auth,
                ..Config::default()
            }))
            .unwrap();
        let port = server.local_addr().unwrap().port();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        runtime.spawn(server.serve_until(async {
            let _ = stopped.await;
        }));
        Running {
            port,
            stop: Some(stop),
            _runtime: runtime,
        }
    }

    fn scope(&self, rest: serde_json::Value) -> Scope {
        let mut scope = serde_json::json!({ "url": format!("nats://127.0.0.1:{}", self.port) });
        for (k, v) in rest.as_object().unwrap() {
            scope[k] = v.clone();
        }
        Scope(rmpv::ext::to_value(scope).unwrap())
    }

    fn stop(&mut self) {
        let _ = self.stop.take().unwrap().send(());
    }
}

fn anyone() -> NatsConnector {
    NatsConnector::with_auth(Auth::None)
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
    // A waker that never fires: the dispatcher polls, so this does too.
    let mut call = std::pin::pin!(c.call_as(&asker, target, Some(args), Some(scope)));
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    let deadline = Instant::now() + BOUND;
    loop {
        if let std::task::Poll::Ready(answer) = call.as_mut().poll(&mut context) {
            return answer;
        }
        assert!(Instant::now() < deadline, "{target} did not answer");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn get<'a>(map: &'a rmpv::Value, key: &str) -> &'a rmpv::Value {
    map.as_map()
        .and_then(|m| m.iter().find(|(k, _)| k.as_str() == Some(key)))
        .map(|(_, v)| v)
        .unwrap_or(&rmpv::Value::Nil)
}

fn connect(c: &dyn Connector, caller: Caller, scope: &Scope) -> rmpv::Value {
    let opened = call(c, caller, "nats/connect", vec![], scope).expect("a connection");
    get(&opened, "handle").clone()
}

fn events(
    c: &dyn Connector,
    caller: Caller,
    handle: &rmpv::Value,
    scope: &Scope,
) -> Vec<rmpv::Value> {
    let got = call(
        c,
        caller,
        "nats/recv",
        vec![("handle", handle.clone())],
        scope,
    )
    .expect("recv");
    get(&got, "events").as_array().expect("events").clone()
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

#[test]
fn two_nodes_publish_and_subscribe_and_the_subscriber_is_woken() {
    let server = Running::start(Auth::None);
    let scope =
        server.scope(serde_json::json!({ "publish": ["orders.*"], "subscribe": ["orders.>"] }));
    let c = anyone();
    let (reader, writer) = (Caller::Node(1), Caller::Node(2));

    let opened = call(
        &c,
        reader,
        "nats/connect",
        vec![("name", "reader".into()), ("wake", true.into())],
        &scope,
    )
    .expect("a connection");
    assert_eq!(get(&opened, "server").as_str(), Some("nats-server-rs"));
    let r = get(&opened, "handle").clone();
    let sub = call(
        &c,
        reader,
        "nats/subscribe",
        vec![("handle", r.clone()), ("subject", "orders.>".into())],
        &scope,
    )
    .expect("a subscription");
    let w = connect(&c, writer, &scope);
    // Published until it is heard: the server reads the two connections
    // in its own order, so the first may arrive before the SUB has.
    let notices = within(|| {
        call(
            &c,
            writer,
            "nats/publish",
            vec![
                ("handle", w.clone()),
                ("subject", "orders.new".into()),
                ("data", rmpv::Value::Binary(vec![0xff, 0x00, 0x01])),
                (
                    "headers",
                    rmpv::Value::Map(vec![("Trace".into(), "t-1".into())]),
                ),
            ],
            &scope,
        )
        .expect("published");
        std::thread::sleep(Duration::from_millis(20));
        c.notices()
    });
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert_eq!(
        (notices[0].owner, notices[0].queue.as_str()),
        (reader, "inbox")
    );
    assert_eq!(get(&notices[0].message, "handle"), &r);
    assert!(c.notices().is_empty(), "told once until the next recv");

    let got = events(&c, reader, &r, &scope);
    let m = got
        .iter()
        .find(|m| get(m, "subject").as_str() == Some("orders.new"))
        .unwrap_or_else(|| panic!("{got:?}"));
    assert_eq!(get(m, "sid"), get(&sub, "sid"));
    assert_eq!(get(m, "data"), &rmpv::Value::Binary(vec![0xff, 0x00, 0x01]));
    assert_eq!(get(get(m, "headers"), "Trace").as_str(), Some("t-1"));
    assert!(get(m, "reply").is_nil());

    // `wait = false` answers at once: with what is left of the repeats,
    // and then with none.
    let idle = |()| {
        call(
            &c,
            reader,
            "nats/recv",
            vec![("handle", r.clone()), ("wait", false.into())],
            &scope,
        )
        .unwrap()
    };
    std::thread::sleep(Duration::from_millis(100));
    idle(());
    let idle = idle(());
    assert!(get(&idle, "events").as_array().unwrap().is_empty());
    assert!(get(&idle, "closed").is_nil());
}

#[test]
fn a_responder_answers_once_on_a_reply_subject_it_was_handed() {
    let server = Running::start(Auth::None);
    let asking = server.scope(serde_json::json!({ "publish": ["time.now"] }));
    let answering = server.scope(serde_json::json!({ "subscribe": ["time.*"] }));
    let c = anyone();
    let (asker, answerer) = (Caller::Node(1), Caller::Node(2));

    let a = connect(&c, answerer, &answering);
    call(
        &c,
        answerer,
        "nats/subscribe",
        vec![
            ("handle", a.clone()),
            ("subject", "time.now".into()),
            ("queue", "clocks".into()),
        ],
        &answering,
    )
    .expect("subscribed");
    let q = connect(&c, asker, &asking);

    // The request waits in a thread of its own while the answerer works.
    let answer = std::thread::scope(|threads| {
        let asked = threads.spawn(|| loop {
            let answer = call(
                &c,
                asker,
                "nats/request",
                vec![
                    ("handle", q.clone()),
                    ("subject", "time.now".into()),
                    ("data", "?".into()),
                ],
                &asking,
            );
            // Until the server has read the answerer's SUB, no one is there.
            match &answer {
                Err(e) if e.to_string().starts_with("no one is subscribed") => {
                    std::thread::sleep(Duration::from_millis(5))
                }
                _ => return answer,
            }
        });
        let got = events(&c, answerer, &a, &answering);
        let reply_to = get(&got[0], "reply")
            .as_str()
            .expect("a reply subject")
            .to_string();
        assert_eq!(get(&got[0], "data").as_str(), Some("?"));
        let back = |data: &str| {
            call(
                &c,
                answerer,
                "nats/publish",
                vec![
                    ("handle", a.clone()),
                    ("subject", reply_to.as_str().into()),
                    ("data", data.into()),
                ],
                &answering,
            )
        };
        back("noon").expect("the answer, though publish lists nothing");
        let again = back("again").unwrap_err().to_string();
        assert!(again.contains("may publish to"), "a second answer: {again}");
        asked.join().unwrap()
    })
    .expect("an answer");
    assert_eq!(get(&answer, "data").as_str(), Some("noon"));
}

#[test]
fn what_the_scope_does_not_list_is_refused_before_it_is_sent() {
    let server = Running::start(Auth::None);
    let scope = server.scope(serde_json::json!({ "publish": ["a.*"], "subscribe": ["b.*"] }));
    let c = anyone();
    let node = Caller::Node(1);
    let h = connect(&c, node, &scope);
    let refused = |target: &str, subject: &str| {
        call(
            &c,
            node,
            target,
            vec![("handle", h.clone()), ("subject", subject.into())],
            &scope,
        )
        .unwrap_err()
        .to_string()
    };
    assert_eq!(
        refused("nats/publish", "b.x"),
        "'b.x' is not a subject this instance may publish to (the scope's publish)"
    );
    assert_eq!(
        refused("nats/request", "c"),
        "'c' is not a subject this instance may publish to (the scope's publish)"
    );
    assert_eq!(
        refused("nats/subscribe", "b.>"),
        "'b.>' is not a subject this instance may subscribe to (the scope's subscribe)"
    );
    assert_eq!(
        refused("nats/subscribe", "b..x"),
        "'b..x' is not a subject to subscribe to"
    );
    assert_eq!(refused("nats/publish", "a.*"), "'a.*' is not a subject");
    assert_eq!(
        refused("nats/request", "a.nobody"),
        "no one is subscribed to answer 'a.nobody'"
    );
    // Another node presenting the handle holds nothing.
    let other = call(
        &c,
        Caller::Node(2),
        "nats/recv",
        vec![("handle", h.clone())],
        &scope,
    )
    .unwrap_err();
    assert!(other.to_string().contains("handle"), "{other}");
    let unknown = call(&c, node, "nats/nothing", vec![], &scope).unwrap_err();
    assert!(unknown
        .to_string()
        .starts_with("'nats/nothing' is not a nats call"));
}

#[test]
fn the_secret_is_read_from_a_file_and_never_from_a_call() {
    let server = Running::start(Auth::Token("s3cret".into()));
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("nats.token");
    std::fs::write(&file, "s3cret\n").unwrap();
    let no_terminal = |_: &str, _| Err::<String, String>("no terminal".into());

    let scope = server.scope(serde_json::json!({ "token": { "file": file }, "publish": [">"] }));
    let c = NatsConnector::wired(Some(&scope), "connectors.nats.scope", &no_terminal).unwrap();
    connect(&c, Caller::Node(1), &scope);

    let wrong = server.scope(serde_json::json!({ "token": "wrong", "publish": [">"] }));
    let c = NatsConnector::wired(Some(&wrong), "connectors.nats.scope", &no_terminal).unwrap();
    let refused = call(&c, Caller::Node(1), "nats/connect", vec![], &wrong).unwrap_err();
    assert!(
        refused
            .to_string()
            .ends_with("the server refused: Authorization Violation"),
        "{refused}"
    );

    let asked =
        server.scope(serde_json::json!({ "token": { "prompt": "hidden" }, "publish": [">"] }));
    let refused = NatsConnector::wired(Some(&asked), "connectors.nats.scope", &no_terminal)
        .err()
        .expect("a prompt with no terminal");
    assert!(refused.contains("no terminal"), "{refused}");
}

#[test]
fn a_connection_that_ends_says_why_and_takes_a_vital_owner_with_it() {
    let mut server = Running::start(Auth::None);
    let scope = server.scope(serde_json::json!({ "subscribe": [">"] }));
    let c = anyone();
    let node = Caller::Node(1);
    let opened = call(
        &c,
        node,
        "nats/connect",
        vec![("vital", true.into())],
        &scope,
    )
    .unwrap();
    let h = get(&opened, "handle").clone();
    assert!(c.ended().is_empty());

    server.stop();
    let got = call(&c, node, "nats/recv", vec![("handle", h.clone())], &scope).unwrap();
    assert_eq!(
        get(&got, "closed").as_str(),
        Some("the server closed the connection")
    );
    let ended = within(|| c.ended());
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].0, node);
    assert!(
        ended[0]
            .1
            .starts_with("its vital nats connection to 127.0.0.1:"),
        "{}",
        ended[0].1
    );
}

#[test]
fn a_released_node_takes_its_connections_with_it() {
    let server = Running::start(Auth::None);
    let scope = server.scope(serde_json::json!({ "publish": [">"], "subscribe": [">"] }));
    let c = anyone();
    let h = connect(&c, Caller::Node(1), &scope);
    let lost = c.release(&Caller::Node(1));
    assert_eq!(lost.len(), 1, "{lost:?}");
    assert!(
        lost[0].starts_with("a nats connection to 127.0.0.1:"),
        "{}",
        lost[0]
    );
    let gone = call(
        &c,
        Caller::Node(1),
        "nats/recv",
        vec![("handle", h)],
        &scope,
    );
    assert!(gone.is_err());

    let h = connect(&c, Caller::Node(2), &scope);
    call(
        &c,
        Caller::Node(2),
        "nats/close",
        vec![("handle", h)],
        &scope,
    )
    .expect("closed");
    assert!(c.release(&Caller::Node(2)).is_empty());
}

fn scope_of(json: serde_json::Value) -> Scope {
    Scope(rmpv::ext::to_value(json).unwrap())
}

#[test]
fn a_program_starts_a_server_only_where_the_scope_lets_it() {
    let c = NatsConnector::with_auth(Auth::Token("t".into()));
    let node = Caller::Node(1);

    // No `serve` in the scope: no server, whatever the program asks.
    let server = Running::start(Auth::Token("t".into()));
    let client_only = server.scope(serde_json::json!({ "token": "t", "publish": [">"] }));
    let refused = call(&c, node, "nats/serve", vec![], &client_only).unwrap_err();
    assert_eq!(
        refused.to_string(),
        "this instance may not start a nats server: the scope has no serve"
    );

    // `serve` and no `url`: nothing to connect to until the program serves.
    let scope = scope_of(serde_json::json!({
        "serve": "127.0.0.1:0", "token": "t", "publish": ["a"], "subscribe": ["a"],
    }));
    let early = call(&c, node, "nats/connect", vec![], &scope).unwrap_err();
    assert!(
        early.to_string().ends_with("call nats/serve first"),
        "{early}"
    );

    let served = call(&c, node, "nats/serve", vec![], &scope).expect("a server");
    let addr = get(&served, "addr").as_str().unwrap().to_string();
    assert!(
        addr.starts_with("127.0.0.1:") && !addr.ends_with(":0"),
        "{addr}"
    );
    let s = get(&served, "handle").clone();

    // Its own program connects, with the scope's token, and talks to itself.
    let h = connect(&c, node, &scope);
    call(
        &c,
        node,
        "nats/subscribe",
        vec![("handle", h.clone()), ("subject", "a".into())],
        &scope,
    )
    .unwrap();
    call(
        &c,
        node,
        "nats/publish",
        vec![
            ("handle", h.clone()),
            ("subject", "a".into()),
            ("data", "hi".into()),
        ],
        &scope,
    )
    .unwrap();
    assert_eq!(
        get(&events(&c, node, &h, &scope)[0], "data").as_str(),
        Some("hi")
    );

    // Anyone else on the machine needs the token.
    let outsider = |token: &str| {
        let url = format!("nats://{addr}");
        let scope = scope_of(serde_json::json!({ "url": url, "token": token, "publish": [">"] }));
        let c = NatsConnector::with_auth(Auth::Token(token.into()));
        call(&c, Caller::Node(9), "nats/connect", vec![], &scope).map(|_| ())
    };
    outsider("t").expect("the right token");
    assert!(outsider("guess").is_err());

    // A server handle takes only close, and close stops the server and
    // ends its clients' connections.
    let not_a_connection =
        call(&c, node, "nats/recv", vec![("handle", s.clone())], &scope).unwrap_err();
    assert!(
        not_a_connection.to_string().contains("is a server"),
        "{not_a_connection}"
    );
    call(&c, node, "nats/close", vec![("handle", s)], &scope).expect("stopped");
    let got = call(&c, node, "nats/recv", vec![("handle", h)], &scope).unwrap();
    assert_eq!(
        get(&got, "closed").as_str(),
        Some("the server closed the connection")
    );
    assert!(outsider("t").is_err(), "nothing listens once it is closed");
}

#[test]
fn a_server_goes_when_its_owner_does() {
    let c = anyone();
    let scope = scope_of(serde_json::json!({ "serve": "127.0.0.1:0" }));
    let served = call(
        &c,
        Caller::Node(1),
        "nats/serve",
        vec![("vital", true.into())],
        &scope,
    )
    .unwrap();
    let addr = get(&served, "addr").as_str().unwrap().to_string();
    assert!(c.ended().is_empty(), "a running server has not ended");
    let lost = c.release(&Caller::Node(1));
    assert_eq!(lost, vec![format!("a nats server on {addr}, stopped")]);

    let url = format!("nats://{addr}");
    let scope = scope_of(serde_json::json!({ "url": url, "publish": [">"] }));
    let deadline = Instant::now() + BOUND;
    while call(
        &c,
        Caller::Node(2),
        "nats/connect",
        vec![("timeout_ms", 500.into())],
        &scope,
    )
    .is_ok()
    {
        assert!(Instant::now() < deadline, "the server outlived its owner");
        std::thread::sleep(Duration::from_millis(10));
    }
}
