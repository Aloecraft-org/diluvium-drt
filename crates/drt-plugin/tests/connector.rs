//! A plugin served as a connector, against a real subprocess.
//!
//! # Surface
//!
//! Entry points: the tests. Each builds a manifest naming the echo
//! fixture, wraps it in a [`PluginConnector`], and calls it the way the
//! dispatcher will.
//!
//! Configurable values: none.
//!
//! Fan-out: none. One connector, one fixture.
//!
//! An integration test rather than a unit one for a mundane reason that
//! decides where every fixture-driving test in this crate lives:
//! `CARGO_BIN_EXE_plugin-echo` is set for integration tests and not for
//! unit tests, so a test that needs a real program to start has to be
//! here.

#![cfg(any(unix, windows))]

use std::time::{Duration, Instant};

use drt_caps::Scope;
use drt_connector::{Asker, Caller, Connector};
use drt_plugin::connector::PluginConnector;
use drt_plugin::manifest::Manifest;

fn manifest(extra: &str) -> Manifest {
    let exec = env!("CARGO_BIN_EXE_plugin-echo");
    Manifest::parse(
        format!(r#"{{"family":"echo","transport":"spawn","scope":"root","exec":"{exec}"{extra}}}"#)
            .as_bytes(),
    )
    .expect("the fixture's manifest parses")
}

fn connector(extra: &str) -> PluginConnector {
    PluginConnector::new("echo", manifest(extra)).expect("a root manifest is served")
}

fn call(c: &PluginConnector, target: &str, args: Option<rmpv::Value>) -> drt_connector::CallResult {
    let scope: Option<&Scope> = None;
    pollster::block_on(c.call(target, args, scope))
}

/// The whole segment in one test: a manifest, a connector, a call, and an
/// answer that came from another process.
#[test]
fn a_call_reaches_the_plugin_and_the_answer_comes_back() {
    let c = connector("");
    let answer = call(
        &c,
        "echo/say",
        Some(rmpv::Value::from("through the connector")),
    )
    .expect("an answer");
    assert_eq!(answer.as_str(), Some("through the connector"), "{answer}");
}

/// The plugin is started once, on first use, and the second call reaches
/// the same process rather than a new one.
#[test]
fn the_plugin_starts_once_and_serves_every_call() {
    let c = connector("");
    for n in 0..4 {
        let answer = call(&c, "echo/say", Some(rmpv::Value::from(n))).expect("an answer");
        assert_eq!(answer.as_i64(), Some(n), "{answer}");
    }
}

/// The plugin's own error is an error, with its code carried through
/// rather than flattened.
#[test]
fn an_error_the_plugin_chose_is_relayed() {
    let c = connector("");
    let err = call(&c, "echo/fail", None).unwrap_err();
    assert!(err.to_string().contains("asked_to_fail"), "{err}");
}

/// A failure the plugin gave no code for is its message and nothing in
/// front of it, which is how a connector's failure reads from a builtin.
#[test]
fn a_failure_with_no_code_is_the_plugins_sentence_alone() {
    let c = connector("");
    let err = call(&c, "echo/sentence", None).unwrap_err();
    assert_eq!(
        err.to_string(),
        "the fixture was asked to fail in a sentence"
    );
}

/// A target the plugin does not serve is an ordinary error, never
/// `denied`: that word is the dispatcher's and a plugin does not borrow it.
#[test]
fn a_target_the_plugin_does_not_serve_is_an_error_and_not_denied() {
    let c = connector("");
    let err = call(&c, "echo/nothing", None).unwrap_err();
    let text = err.to_string();
    assert!(text.contains("no_such_target"), "{text}");
    assert!(!text.contains("denied"), "a plugin said denied: {text}");
}

/// The manifest's deadline is the host's, and the call ends by itself.
/// The fixture exits without replying, so either answer is correct and
/// both are named; what must not happen is hanging.
#[test]
fn a_plugin_that_does_not_answer_ends_the_call_rather_than_hanging() {
    let c = connector(r#","call_timeout_ms":300"#);
    let started = Instant::now();
    let err = call(&c, "echo/quit", None).unwrap_err();
    let text = err.to_string();
    assert!(
        text.contains("did not answer") || text.contains("is gone"),
        "{text}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the call hung for {:?}",
        started.elapsed()
    );
}

/// A timeout reaches the caller as a *timeout*, not a generic error.
///
/// This is the difference between a caller that can fall back to another
/// provider and one that cannot. An `error` says the work was attempted
/// and failed; a `timeout` says nobody knows, and the decision -- retry,
/// fall back to a hosted service, give up -- belongs to the caller. The
/// detail names the budget so that decision can be recorded and read back
/// later, when someone is asking why a bill moved on a particular day.
#[test]
fn a_timeout_is_distinguishable_from_a_failure() {
    let c = connector(r#","call_timeout_ms":300"#);
    // `echo/stall`, not `echo/quit`: a plugin that exits is noticed at
    // once and never reaches the deadline, so quitting would make this
    // test pass without exercising the path it names.
    let err = call(&c, "echo/stall", None).unwrap_err();
    assert!(
        err.detail.contains("did not answer"),
        "the stalling fixture did not reach the deadline path: {}",
        err.detail
    );
    assert_eq!(
        err.status,
        drt_connector::Status::Timeout,
        "a deadline reached the caller as {:?}, which it cannot branch on",
        err.status
    );
    assert!(
        err.detail.contains("call_timeout_ms"),
        "the detail does not name the budget that ran out: {}",
        err.detail
    );
    assert!(
        err.detail.contains("300"),
        "nor its value, which is what a later reader needs: {}",
        err.detail
    );
}

/// `node` scope gives two callers two processes, which is the default and
/// the whole reason the default is what it is: an implicitly shared
/// process is the ambient singleton the node model exists to avoid.
#[test]
fn node_scope_gives_each_caller_its_own_process() {
    let c = node_connector();
    let a = pid_seen_by(&c, Caller::Node(1));
    let b = pid_seen_by(&c, Caller::Node(2));
    assert_ne!(a, b, "two nodes shared one plugin process");
}

/// `root` scope gives two callers one process, which is what it costs:
/// the plugin serves both and cannot tell them apart.
#[test]
fn root_scope_gives_every_caller_the_same_process() {
    let c = connector("");
    let a = pid_seen_by(&c, Caller::Node(1));
    let b = pid_seen_by(&c, Caller::Node(2));
    assert_eq!(a, b, "one root plugin became two processes");
}

/// A node dying takes its own plugin and nobody else's.
#[test]
fn releasing_one_node_leaves_the_others_plugin_alone() {
    let c = node_connector();
    let one = pid_seen_by(&c, Caller::Node(1));
    let two = pid_seen_by(&c, Caller::Node(2));

    let lost = c.release(&Caller::Node(1));
    assert!(lost.is_empty(), "an idle plugin lost something: {lost:?}");

    // Node 2's plugin is untouched: same process, still answering.
    assert_eq!(pid_seen_by(&c, Caller::Node(2)), two);
    // Node 1 calling again starts a fresh one rather than reusing a
    // process that was swept.
    assert_ne!(pid_seen_by(&c, Caller::Node(1)), one);
}

/// A `root` plugin is not any one node's to end, so a node dying leaves
/// it running for everyone else.
#[test]
fn releasing_a_node_does_not_end_a_root_plugin() {
    let c = connector("");
    let before = pid_seen_by(&c, Caller::Node(1));
    assert!(c.release(&Caller::Node(1)).is_empty());
    assert_eq!(
        pid_seen_by(&c, Caller::Node(1)),
        before,
        "a root plugin was ended by one node dying"
    );
}

/// Teardown ends every instance, and an empty report is a claim: these
/// plugins really had nothing outstanding.
#[test]
fn finishing_ends_every_instance() {
    let c = node_connector();
    pid_seen_by(&c, Caller::Node(1));
    pid_seen_by(&c, Caller::Node(2));
    let lost = c.finish();
    assert!(lost.is_empty(), "idle plugins lost something: {lost:?}");
    // Nothing is left to end.
    assert!(c.finish().is_empty());
}

// --- the helpers those need --------------------------------------------

fn node_connector() -> PluginConnector {
    let exec = env!("CARGO_BIN_EXE_plugin-echo");
    let m = Manifest::parse(
        format!(r#"{{"family":"echo","transport":"spawn","scope":"node","exec":"{exec}"}}"#)
            .as_bytes(),
    )
    .expect("a node manifest parses");
    PluginConnector::new("echo", m).expect("a node manifest is served")
}

/// Which process serves `caller`, asked of the process itself.
///
/// The only honest way to check scope: the fixture answers `echo/pid`
/// with its own process id, so two callers getting one id back is `root`
/// and two ids is `node`.
fn pid_seen_by(c: &PluginConnector, caller: Caller) -> u64 {
    let asker = Asker {
        caller,
        grants: &[],
        unscoped: false,
    };
    let answer = pollster::block_on(c.call_as(&asker, "echo/pid", None, None)).expect("an answer");
    answer
        .as_u64()
        .unwrap_or_else(|| panic!("a pid, not {answer}"))
}

// The scope a deployment hands over.

const TAKES_A_SCOPE: &str = r#","wiring":{"takes":"own"}"#;

fn call_with(
    c: &PluginConnector,
    target: &str,
    scope: Option<&Scope>,
) -> drt_connector::CallResult {
    pollster::block_on(c.call(target, None, scope))
}

fn field<'a>(map: &'a rmpv::Value, key: &str) -> &'a rmpv::Value {
    map.as_map()
        .and_then(|m| m.iter().find(|(k, _)| k.as_str() == Some(key)))
        .map(|(_, v)| v)
        .unwrap_or_else(|| panic!("no '{key}' in {map}"))
}

/// A plugin whose manifest says it takes a scope has it before the first
/// call it answers, exactly as the deployment wrote it.
#[test]
fn a_plugin_that_takes_a_scope_is_handed_it_before_the_first_call() {
    let c = connector(TAKES_A_SCOPE);
    let scope = Scope(rmpv::Value::Map(vec![(
        "interfaces".into(),
        rmpv::Value::Array(vec!["can0".into()]),
    )]));
    let answer = call_with(&c, "echo/scope", Some(&scope)).expect("an answer");
    assert_eq!(field(&answer, "greeted").as_bool(), Some(true), "{answer}");
    assert_eq!(field(&answer, "scope"), &scope.0, "{answer}");
}

/// It is greeted even when the deployment wrote no scope, with nil: "you
/// were given nothing" is a thing a plugin that takes a scope must be
/// able to refuse.
#[test]
fn a_plugin_that_takes_a_scope_is_told_when_there_is_none() {
    let c = connector(TAKES_A_SCOPE);
    let answer = call_with(&c, "echo/scope", None).expect("an answer");
    assert_eq!(field(&answer, "greeted").as_bool(), Some(true), "{answer}");
    assert!(field(&answer, "scope").is_nil(), "{answer}");
}

/// A manifest that declares no wiring is sent no hello: the C host sends
/// none, and a plugin written for it must work here unchanged.
#[test]
fn a_plugin_that_takes_no_scope_is_sent_no_hello() {
    let c = connector("");
    let answer = call_with(&c, "echo/scope", None).expect("an answer");
    assert_eq!(field(&answer, "greeted").as_bool(), Some(false), "{answer}");
}

/// A refused scope is the answer to the call that started the plugin and
/// to every call after it, in the plugin's own words.
#[test]
fn a_refused_scope_is_every_calls_answer() {
    let c = connector(TAKES_A_SCOPE);
    let scope = Scope("refuse".into());
    for _ in 0..2 {
        let err = call_with(&c, "echo/say", Some(&scope)).expect_err("a refusal");
        assert_eq!(
            err.detail,
            "the plugin 'echo' refused the scope it was given: scope_refused: the fixture \
             was told to refuse"
        );
    }
}

/// What a deployment may write as the scope is the manifest's to say: none
/// for a plugin that takes none, anything for one that takes its own, and
/// none yet for one that asks to inherit, which is not built.
#[test]
fn the_manifest_decides_whether_a_scope_may_be_written() {
    let scope = Scope("anything".into());
    let takes_none = connector("").scope_type();
    assert!(takes_none.validate(None).is_ok());
    assert_eq!(
        takes_none.validate(Some(&scope)),
        Err("takes no scope".to_string())
    );

    let takes_own = connector(TAKES_A_SCOPE).scope_type();
    assert!(takes_own.validate(None).is_ok());
    assert!(takes_own.validate(Some(&scope)).is_ok());

    let inherits = connector(r#","wiring":{"takes":"inherit","from":"rest"}"#).scope_type();
    assert!(inherits.validate(None).is_ok());
    let refusal = inherits.validate(Some(&scope)).expect_err("not built");
    assert!(refusal.contains("inherit 'rest's scope"), "{refusal}");
}

// What a plugin says unprompted.

/// A `node` plugin, which is the only kind with a node to push to.
fn pushing_connector(extra: &str) -> PluginConnector {
    let exec = env!("CARGO_BIN_EXE_plugin-echo");
    let manifest = Manifest::parse(
        format!(r#"{{"family":"echo","transport":"spawn","exec":"{exec}"{extra}}}"#).as_bytes(),
    )
    .expect("the fixture's manifest parses");
    PluginConnector::new("echo", manifest).expect("a node manifest is served")
}

fn call_as(
    c: &PluginConnector,
    caller: Caller,
    target: &str,
    args: Option<rmpv::Value>,
) -> drt_connector::CallResult {
    let asker = Asker {
        caller,
        grants: &[],
        unscoped: false,
    };
    pollster::block_on(c.call_as(&asker, target, args, None))
}

/// Ask until `look` has something, the way the drive loop asks every step.
fn within<T>(mut look: impl FnMut() -> Vec<T>) -> Vec<T> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let seen = look();
        if !seen.is_empty() || Instant::now() >= deadline {
            return seen;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A notice a plugin pushes reaches the node its process belongs to, on
/// the queue the plugin named, and is handed over once.
#[test]
fn a_notice_reaches_the_node_the_plugin_belongs_to() {
    let c = pushing_connector(r#","pushes":true"#);
    let node = Caller::Node(7);
    call_as(&c, node, "echo/notify", Some("a frame arrived".into())).expect("an answer");

    let notices = within(|| c.notices());
    assert_eq!(
        notices,
        vec![drt_connector::Notice {
            owner: node,
            queue: "inbox".into(),
            message: "a frame arrived".into(),
        }]
    );
    assert!(c.notices().is_empty(), "each notice is said once");
    assert!(c.ended().is_empty(), "and a notice is not an ending");
}

/// An ending a plugin pushes names the node it belongs to, so the runtime
/// ends that node and no other.
#[test]
fn an_ending_names_the_node_the_plugin_belongs_to() {
    let c = pushing_connector(r#","pushes":true"#);
    let (one, other) = (Caller::Node(3), Caller::Node(4));
    call_as(&c, other, "echo/say", None).expect("a second node, with a process of its own");
    call_as(&c, one, "echo/end", None).expect("an answer");

    let ended = within(|| c.ended());
    assert_eq!(
        ended,
        vec![(one, "the fixture was asked to end".to_string())]
    );
    assert!(c.ended().is_empty(), "each ending is said once");
}

/// A plugin whose manifest does not say it pushes is not listened to. A
/// push from it is a broken stream, said to the next call by name, and
/// never a message quietly dropped.
#[test]
fn a_push_from_a_plugin_that_never_said_it_pushes_ends_it() {
    let c = pushing_connector("");
    let node = Caller::Node(7);
    // The push and the reply arrive together, and the push is first: the
    // call that provoked it may be the one that hears.
    let first = call_as(&c, node, "echo/notify", None);
    let said = match first {
        Err(e) => e.detail,
        Ok(_) => {
            call_as(&c, node, "echo/say", None)
                .expect_err("a session that ended")
                .detail
        }
    };
    assert!(said.contains("does not say it pushes"), "{said}");
    assert!(c.notices().is_empty());
}
