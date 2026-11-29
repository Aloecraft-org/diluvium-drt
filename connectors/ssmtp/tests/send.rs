//! `ssmtp/send` against a fake relay, plus every refusal that makes the
//! scope a scope.
//!
//! The fake is the same idea as discofetch's `deploy/mail/test-mail.sh`,
//! which runs its puller against a fake SMTP server on 2525: the interesting
//! assertions are about the bytes we put on the wire, and a real relay would
//! only make them harder to read.

use std::sync::{Arc, Mutex};

use drt_caps::{Scope, ScopeType};
use drt_connector::Connector;
use drt_connector_ssmtp::{
    domain_of, fold_ids, msg_ids_of, rfc5322_date, SsmtpConnector, FOLD_AT_BYTES, MAX_MSGID_BYTES,
    MAX_REFERENCES,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// A relay that speaks just enough SMTP to accept one message, and records
/// every line it was sent so the tests can assert on the conversation.
async fn fake_relay() -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let log = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&log);
    tokio::spawn(async move {
        let (sock, _) = listener.accept().await.unwrap();
        let (read, mut write) = sock.into_split();
        let mut lines = BufReader::new(read).lines();
        write.write_all(b"220 fake ESMTP\r\n").await.unwrap();
        let mut in_data = false;
        while let Ok(Some(line)) = lines.next_line().await {
            recorded.lock().unwrap().push(line.clone());
            if in_data {
                if line == "." {
                    in_data = false;
                    write.write_all(b"250 queued\r\n").await.unwrap();
                }
                continue;
            }
            let reply: &[u8] = if line.starts_with("EHLO") {
                b"250-fake\r\n250 AUTH PLAIN\r\n"
            } else if line.starts_with("AUTH") {
                b"235 ok\r\n"
            } else if line.starts_with("MAIL FROM") || line.starts_with("RCPT TO") {
                b"250 ok\r\n"
            } else if line.starts_with("DATA") {
                in_data = true;
                b"354 go\r\n"
            } else if line.starts_with("QUIT") {
                break;
            } else {
                b"500 what\r\n"
            };
            write.write_all(reply).await.unwrap();
        }
    });
    (port, log)
}

fn scope_for(port: u16, allow: &[&str]) -> Scope {
    Scope(rmpv::Value::Map(vec![
        ("host".into(), "127.0.0.1".into()),
        ("port".into(), rmpv::Value::from(port)),
        ("starttls".into(), rmpv::Value::Boolean(false)),
        (
            "from".into(),
            "Michael at Discofetch <no-reply@discofetch.net>".into(),
        ),
        (
            "allow".into(),
            rmpv::Value::Array(allow.iter().map(|a| rmpv::Value::from(*a)).collect()),
        ),
    ]))
}

fn args(to: rmpv::Value, subject: &str, body: &str) -> rmpv::Value {
    rmpv::Value::Map(vec![
        ("to".into(), to),
        ("subject".into(), subject.into()),
        ("body".into(), body.into()),
    ])
}

/// The whole path, and what actually goes on the wire.
#[tokio::test]
async fn a_message_reaches_the_relay_with_the_scopes_sender() {
    let (port, log) = fake_relay().await;
    let c = SsmtpConnector::new();
    let sc = scope_for(port, &["@example.com"]);

    let out = c
        .call(
            "ssmtp/send",
            Some(args(
                "someone@example.com".into(),
                "Hello",
                "a body\nline two\n",
            )),
            Some(&sc),
        )
        .await
        .unwrap();

    let map = out.as_map().unwrap();
    let field = |n: &str| {
        map.iter()
            .find(|(k, _)| k.as_str() == Some(n))
            .map(|(_, v)| v.clone())
            .unwrap()
    };
    assert_eq!(field("accepted"), rmpv::Value::Boolean(true));

    let sent = log.lock().unwrap().join("\n");
    // The envelope sender is the SCOPE's, stripped of its display name, and
    // the guest never supplied it.
    assert!(
        sent.contains("MAIL FROM:<no-reply@discofetch.net>"),
        "{sent}"
    );
    assert!(sent.contains("RCPT TO:<someone@example.com>"), "{sent}");
    assert!(
        sent.contains("From: Michael at Discofetch <no-reply@discofetch.net>"),
        "{sent}"
    );
    assert!(sent.contains("Subject: Hello"), "{sent}");
    assert!(sent.contains("a body"), "{sent}");
}

/// The allowlist, in both its shapes and at its edges.
#[tokio::test]
async fn recipients_outside_the_grant_are_refused_by_name() {
    let (port, _) = fake_relay().await;
    let c = SsmtpConnector::new();
    let sc = scope_for(port, &["@example.com", "exact@other.net"]);

    for bad in [
        "someone@evil.net",
        // The two near misses an allowlist has to get right: a domain that
        // merely ENDS with the granted one, and one it is a prefix of.
        "someone@evil-example.com",
        "someone@example.com.evil.net",
        "other@other.net",
    ] {
        let e = c
            .call("ssmtp/send", Some(args(bad.into(), "s", "b")), Some(&sc))
            .await
            .unwrap_err();
        assert!(
            e.detail.contains(bad) && e.detail.contains("granted recipients"),
            "the refusal must name the address: {}",
            e.detail
        );
    }

    // And the two that are granted still work.
    assert!(SsmtpConnector::new()
        .call(
            "ssmtp/send",
            Some(args("exact@other.net".into(), "s", "b")),
            Some(&scope_for(port, &["@example.com", "exact@other.net"])),
        )
        .await
        .is_ok());
}

/// Header injection: the vector this connector exists to close.
#[tokio::test]
async fn a_newline_in_a_header_is_refused_rather_than_escaped() {
    let (port, _) = fake_relay().await;
    let c = SsmtpConnector::new();
    let sc = scope_for(port, &["@example.com"]);

    // A subject that would add a Bcc and send the rest as body.
    let e = c
        .call(
            "ssmtp/send",
            Some(args(
                "a@example.com".into(),
                "Hi\r\nBcc: everyone@example.com",
                "b",
            )),
            Some(&sc),
        )
        .await
        .unwrap_err();
    assert!(e.detail.contains("line ending"), "{}", e.detail);

    // And in a recipient, which would forge an envelope.
    let e = c
        .call(
            "ssmtp/send",
            Some(args(
                "a@example.com\r\nRCPT TO:<x@evil.net>".into(),
                "s",
                "b",
            )),
            Some(&sc),
        )
        .await
        .unwrap_err();
    assert!(e.detail.contains("line ending"), "{}", e.detail);
}

/// A body line of a single `.` ends DATA. Without dot-stuffing a guest
/// closes the message early and the rest is read as SMTP commands.
#[tokio::test]
async fn a_lone_dot_in_the_body_cannot_end_the_message() {
    let (port, log) = fake_relay().await;
    let c = SsmtpConnector::new();
    let sc = scope_for(port, &["@example.com"]);

    c.call(
        "ssmtp/send",
        Some(args(
            "a@example.com".into(),
            "s",
            "before\n.\nMAIL FROM:<forged@evil.net>\nafter",
        )),
        Some(&sc),
    )
    .await
    .unwrap();

    let sent = log.lock().unwrap().clone();
    // The forged command was body, not a command: the relay recorded it
    // between DATA and the terminator, and never answered it.
    let data_at = sent.iter().position(|l| l == "DATA").unwrap();
    let end_at = sent.iter().rposition(|l| l == ".").unwrap();
    assert!(
        sent[data_at..end_at]
            .iter()
            .any(|l| l.contains("forged@evil.net")),
        "the forged line must land inside DATA: {sent:?}"
    );
    // Exactly one terminator, and it is the last line before QUIT.
    assert_eq!(
        sent.iter().filter(|l| *l == ".").count(),
        1,
        "the lone dot was stuffed, so only our terminator ends DATA: {sent:?}"
    );
    assert!(sent[data_at..end_at].iter().any(|l| l == ".."), "{sent:?}");
}

/// Startup refusals. Each is a deployment that would otherwise fail at 3am,
/// or quietly do the wrong thing forever.
#[test]
fn an_ill_formed_scope_is_refused_at_startup_by_name() {
    let ty = SsmtpConnector::new().scope_type();
    let m = |pairs: Vec<(&str, rmpv::Value)>| {
        Scope(rmpv::Value::Map(
            pairs.into_iter().map(|(k, v)| (k.into(), v)).collect(),
        ))
    };
    let ok_allow = || rmpv::Value::Array(vec!["@example.com".into()]);

    assert!(ty.validate(None).is_err(), "no scope at all");

    // The one worth having: a credential with no TLS under it. AUTH PLAIN
    // is base64, not encryption.
    let why = ty
        .validate(Some(&m(vec![
            ("host", "relay".into()),
            ("from", "a@b.net".into()),
            ("allow", ok_allow()),
            ("user", "u".into()),
            ("pass", "p".into()),
            ("starttls", rmpv::Value::Boolean(false)),
        ])))
        .unwrap_err();
    assert!(why.contains("in the clear"), "{why}");

    // An empty allowlist answers nothing; say so at boot.
    let why = ty
        .validate(Some(&m(vec![
            ("host", "relay".into()),
            ("from", "a@b.net".into()),
            ("allow", rmpv::Value::Array(vec![])),
        ])))
        .unwrap_err();
    assert!(why.contains("refuse every recipient"), "{why}");

    // Half a credential.
    assert!(ty
        .validate(Some(&m(vec![
            ("host", "relay".into()),
            ("from", "a@b.net".into()),
            ("allow", ok_allow()),
            ("user", "u".into()),
        ])))
        .is_err());

    // A sender carrying a newline is a forged header at every send.
    assert!(ty
        .validate(Some(&m(vec![
            ("host", "relay".into()),
            ("from", "a@b.net\r\nBcc: x@y.net".into()),
            ("allow", ok_allow()),
        ])))
        .is_err());

    // An allow entry that is not an address or a domain.
    assert!(ty
        .validate(Some(&m(vec![
            ("host", "relay".into()),
            ("from", "a@b.net".into()),
            ("allow", rmpv::Value::Array(vec!["example.com".into()])),
        ])))
        .is_err());

    // And a well-formed one passes, so the above measures refusals rather
    // than a validator that refuses everything.
    ty.validate(Some(&m(vec![
        ("host", "relay".into()),
        ("from", "Name <a@b.net>".into()),
        ("allow", ok_allow()),
        ("user", "u".into()),
        ("pass", "p".into()),
    ])))
    .unwrap();
}

#[tokio::test]
async fn an_unknown_call_is_refused() {
    let (port, _) = fake_relay().await;
    SsmtpConnector::new()
        .call("ssmtp/receive", None, Some(&scope_for(port, &["@a.com"])))
        .await
        .expect_err("only ssmtp/send exists");
}

/// FM-3, both halves. `drt run` has no reactor; a connector that dies there
/// is a connector that shipped uncallable, twice already.
#[test]
fn a_call_with_no_reactor_refuses_rather_than_panicking() {
    // A port nothing is listening on, reached through the allowlist so the
    // refusal comes from the socket rather than from the scope.
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let p = l.local_addr().unwrap().port();
        drop(l);
        p
    };
    let out = pollster::block_on(SsmtpConnector::new().call(
        "ssmtp/send",
        Some(args("a@example.com".into(), "s", "b")),
        Some(&scope_for(port, &["@example.com"])),
    ));
    out.expect_err("nothing is listening; this cannot succeed");
}

/// `args` for a reply: the threading fields, each present only if given.
fn reply_args(in_reply_to: Option<rmpv::Value>, references: Option<rmpv::Value>) -> rmpv::Value {
    let mut map = vec![
        ("to".into(), "a@example.com".into()),
        ("subject".into(), "Re: Hello".into()),
        ("body".into(), "b".into()),
    ];
    if let Some(v) = in_reply_to {
        map.push(("in_reply_to".into(), v));
    }
    if let Some(v) = references {
        map.push(("references".into(), v));
    }
    rmpv::Value::Map(map)
}

/// The header block as a receiver reads it: the lines between DATA and the
/// blank line, each folded continuation joined back onto its field.
fn unfolded_headers(sent: &[String]) -> Vec<String> {
    let data_at = sent.iter().position(|l| l == "DATA").unwrap();
    let mut out: Vec<String> = Vec::new();
    for line in &sent[data_at + 1..] {
        if line.is_empty() {
            break;
        }
        match out.last_mut() {
            Some(field) if line.starts_with(' ') || line.starts_with('\t') => field.push_str(line),
            _ => out.push(line.clone()),
        }
    }
    out
}

/// Send one reply through the fake relay and hand back the wire.
async fn wire_of(args: rmpv::Value) -> Result<Vec<String>, String> {
    let (port, log) = fake_relay().await;
    SsmtpConnector::new()
        .call(
            "ssmtp/send",
            Some(args),
            Some(&scope_for(port, &["@example.com"])),
        )
        .await
        .map_err(|e| e.detail)?;
    let sent = log.lock().unwrap().clone();
    Ok(sent)
}

/// Threading: a reply names what it answers, and the wire carries both
/// lines where a client looks for them.
#[tokio::test]
async fn a_reply_carries_the_thread_it_answers() {
    let sent = wire_of(reply_args(
        Some("<parent@example.com>".into()),
        Some(rmpv::Value::Array(vec![
            "<root@example.com>".into(),
            "<parent@example.com>".into(),
        ])),
    ))
    .await
    .unwrap();

    let at = |line: &str| {
        sent.iter()
            .position(|l| l == line)
            .unwrap_or_else(|| panic!("{line:?} is not on the wire: {sent:?}"))
    };
    let in_reply_to = at("In-Reply-To: <parent@example.com>");
    let references = at("References: <root@example.com> <parent@example.com>");
    // Under the scope's From and the guest's Subject and above the MIME
    // fields: never above the one line the guest cannot set.
    assert!(at("From: Michael at Discofetch <no-reply@discofetch.net>") < in_reply_to);
    assert!(at("Subject: Re: Hello") < in_reply_to);
    assert!(in_reply_to < references && references < at("MIME-Version: 1.0"));
}

/// The common reply knows only the parent's id. `References` is then that
/// id, which is what a reply to a thread's first message carries; and a
/// message that is not a reply carries neither line.
#[tokio::test]
async fn references_defaults_to_in_reply_to_and_neither_appears_unasked() {
    let sent = wire_of(reply_args(Some("<parent@example.com>".into()), None))
        .await
        .unwrap();
    assert!(
        sent.iter()
            .any(|l| l == "In-Reply-To: <parent@example.com>"),
        "{sent:?}"
    );
    assert!(
        sent.iter().any(|l| l == "References: <parent@example.com>"),
        "{sent:?}"
    );

    let sent = wire_of(args("a@example.com".into(), "Hello", "b"))
        .await
        .unwrap();
    assert!(
        !sent
            .iter()
            .any(|l| l.starts_with("In-Reply-To:") || l.starts_with("References:")),
        "{sent:?}"
    );
}

/// A copied header is the shape a program has: brackets present or not
/// (JMAP strips them), folded across lines or not. Both arrive as ids, and
/// a line ending inside the field is a fold — what follows it is one more
/// id inside the same header, never a header of its own.
#[tokio::test]
async fn ids_are_bracketed_and_a_fold_is_a_separator_not_a_header() {
    let sent = wire_of(reply_args(
        Some("parent@example.com".into()),
        Some("<root@example.com>\r\n <parent@example.com>\r\nBcc: everyone@example.com".into()),
    ))
    .await
    .unwrap();
    let fields = unfolded_headers(&sent);
    assert!(
        fields
            .iter()
            .any(|l| l == "In-Reply-To: <parent@example.com>"),
        "{sent:?}"
    );
    assert!(
        fields.iter().any(|l| l
            == "References: <root@example.com> <parent@example.com> <Bcc:> <everyone@example.com>"),
        "{sent:?}"
    );
    assert!(!fields.iter().any(|l| l.starts_with("Bcc:")), "{sent:?}");
    // Four ids pass the fold, so the wire itself carried a continuation
    // line — the shape the guest's copy arrived in.
    assert!(sent.iter().any(|l| l.starts_with(" <")), "{sent:?}");
}

/// What a message id may not be, each refused by name and by field.
#[tokio::test]
async fn a_message_id_that_is_not_one_is_refused_by_name() {
    for (bad, why) in [
        ("<unclosed@example.com", "does not close"),
        ("<a@b>(comment)", "does not close"),
        ("a<b>c@example.com", "not a message id"),
        ("<a@b>,", "does not close"),
        ("", "names no message id"),
        ("   ", "names no message id"),
    ] {
        let e = wire_of(reply_args(Some(bad.into()), None))
            .await
            .unwrap_err();
        assert!(e.contains(why), "{bad:?}: {e}");
        assert!(
            e.starts_with("in_reply_to"),
            "the refusal names the field: {e}"
        );
    }
    let e = wire_of(reply_args(None, Some(rmpv::Value::from(7))))
        .await
        .unwrap_err();
    assert!(e.contains("neither a message id nor a list"), "{e}");

    // The bounds: one id that will not fit its line, and a thread longer
    // than any client keeps.
    let long = format!("<{}@example.com>", "x".repeat(MAX_MSGID_BYTES));
    let e = wire_of(reply_args(Some(long.into()), None))
        .await
        .unwrap_err();
    assert!(e.contains("bound for one message id"), "{e}");
    let many: Vec<rmpv::Value> = (0..=MAX_REFERENCES)
        .map(|i| format!("<{i}@example.com>").into())
        .collect();
    let e = wire_of(reply_args(None, Some(rmpv::Value::Array(many))))
        .await
        .unwrap_err();
    assert!(e.contains("is the bound for one message"), "{e}");
}

/// Folding, on the function itself: no line past the fold, every
/// continuation line begins with a space, and the ids read back whole.
#[test]
fn a_long_thread_folds_and_reads_back_whole() {
    let ids: Vec<String> = (0..12)
        .map(|i| format!("<{i:0>24}@mail.example.com>"))
        .collect();
    let folded = fold_ids("References", &ids);
    let lines: Vec<&str> = folded.strip_suffix("\r\n").unwrap().split("\r\n").collect();
    assert!(lines.len() > 1, "{folded:?}");
    assert!(lines[0].starts_with("References: <"), "{folded:?}");
    for line in &lines {
        assert!(line.len() <= FOLD_AT_BYTES, "{line:?}");
    }
    for line in &lines[1..] {
        assert!(line.starts_with(' '), "{line:?}");
    }
    // Unfolded — the CRLF removed, as a receiver does — it is the list.
    let value = folded.replace("\r\n", "");
    let back = msg_ids_of(
        "references",
        &value.strip_prefix("References:").unwrap().into(),
    )
    .unwrap();
    assert_eq!(back, ids);

    // A single id longer than the fold stays on the field's own line.
    let long = vec![format!("<{}@example.com>", "x".repeat(2 * FOLD_AT_BYTES))];
    assert_eq!(fold_ids("In-Reply-To", &long).matches("\r\n").count(), 1);
}

/// `Date` is RFC 5322's required header, and its absence got vera's first
/// digest quarantined (`DRT_ASKS.md` §20); `Message-ID` is minted under
/// the sender's domain and returned, so a reply can thread onto its own
/// message and a duplicate on the wire is self-diagnosing.
#[tokio::test]
async fn a_message_carries_a_date_and_a_message_id_the_sender_is_told() {
    let (port, log) = fake_relay().await;
    let c = SsmtpConnector::new();
    let sc = scope_for(port, &["@example.com"]);
    let reply = c
        .call(
            "ssmtp/send",
            Some(args("someone@example.com".into(), "Hello", "a body")),
            Some(&sc),
        )
        .await
        .unwrap();
    let returned = reply
        .as_map()
        .unwrap()
        .iter()
        .find(|(k, _)| k.as_str() == Some("message_id"))
        .map(|(_, v)| v.as_str().unwrap().to_string())
        .expect("send answers with the message_id it sent");
    let sent = log.lock().unwrap().join("\n");
    // On the wire under the sender's domain, and the same id came back.
    assert!(
        returned.starts_with('<') && returned.ends_with("@discofetch.net>"),
        "{returned}"
    );
    assert!(sent.contains(&format!("Message-ID: {returned}")), "{sent}");
    // A Date, in RFC 5322's shape: `Www, dd Mmm yyyy hh:mm:ss +0000`.
    let date = sent
        .lines()
        .find_map(|l| l.strip_prefix("Date: "))
        .expect("a Date header");
    assert!(
        date.len() == 31 && &date[3..5] == ", " && date.ends_with(" +0000"),
        "{date}"
    );
    // Two sends are two ids.
    let (port2, _) = fake_relay().await;
    let again = c
        .call(
            "ssmtp/send",
            Some(args("someone@example.com".into(), "Hello", "a body")),
            Some(&scope_for(port2, &["@example.com"])),
        )
        .await
        .unwrap();
    let second = again
        .as_map()
        .unwrap()
        .iter()
        .find(|(k, _)| k.as_str() == Some("message_id"))
        .map(|(_, v)| v.as_str().unwrap().to_string())
        .unwrap();
    assert_ne!(returned, second);
}

/// The date formatter, against a known instant: no calendar crate, so the
/// arithmetic is pinned here.
#[test]
fn the_date_header_is_rfc5322_without_a_calendar_crate() {
    assert_eq!(rfc5322_date(0), "Thu, 01 Jan 1970 00:00:00 +0000");
    assert_eq!(
        rfc5322_date(1_000_000_000),
        "Sun, 09 Sep 2001 01:46:40 +0000"
    );
    assert_eq!(rfc5322_date(951_782_400), "Tue, 29 Feb 2000 00:00:00 +0000");
    assert_eq!(domain_of("Name <a@example.com>"), Some("example.com"));
    assert_eq!(domain_of("a@example.com"), Some("example.com"));
    assert_eq!(domain_of("nobody"), None);
}

/// `pass_env` keeps the credential out of the file (vera `DRT_ASKS.md`
/// §18), and is read at startup: an unset variable is a refusal by name
/// there, and naming both forms is a refusal too.
#[test]
fn pass_env_is_read_at_startup_and_refused_by_name_when_unset() {
    let with = |extra: Vec<(rmpv::Value, rmpv::Value)>| {
        let mut m = vec![
            ("host".into(), "smtp.example.com".into()),
            ("user".into(), "vera".into()),
            ("from".into(), "vera@example.com".into()),
            (
                "allow".into(),
                rmpv::Value::Array(vec!["@example.com".into()]),
            ),
        ];
        m.extend(extra);
        Scope(rmpv::Value::Map(m))
    };
    let ty = SsmtpConnector::new().scope_type();
    let e = ty
        .validate(Some(&with(vec![(
            "pass_env".into(),
            "DRT_TEST_SMTP_PASS_UNSET".into(),
        )])))
        .unwrap_err();
    assert!(
        e.contains("DRT_TEST_SMTP_PASS_UNSET") && e.contains("not set"),
        "{e}"
    );
    let e = ty
        .validate(Some(&with(vec![
            ("pass".into(), "x".into()),
            ("pass_env".into(), "DRT_TEST_SMTP_PASS_SET".into()),
        ])))
        .unwrap_err();
    assert!(e.contains("both"), "{e}");
    std::env::set_var("DRT_TEST_SMTP_PASS_SET", "hunter2");
    ty.validate(Some(&with(vec![(
        "pass_env".into(),
        "DRT_TEST_SMTP_PASS_SET".into(),
    )])))
    .unwrap();
}

/// `scope_for` with a `reply_to` beside its `from`.
fn scope_answering_to(port: u16, reply_to: &str) -> Scope {
    let Scope(rmpv::Value::Map(mut pairs)) = scope_for(port, &["@example.com"]) else {
        unreachable!("scope_for builds a map")
    };
    pairs.push(("reply_to".into(), reply_to.into()));
    Scope(rmpv::Value::Map(pairs))
}

/// Issue #29: a deployment sending from a `no-reply@` names where answers
/// go, and that is a header only. The envelope sender, where bounces go,
/// stays the scope's `from`.
#[tokio::test]
async fn answers_go_to_the_scopes_reply_to_and_the_envelope_stays_from() {
    let (port, log) = fake_relay().await;
    SsmtpConnector::new()
        .call(
            "ssmtp/send",
            Some(args("someone@example.com".into(), "Hello", "a body\n")),
            Some(&scope_answering_to(
                port,
                "Michael <michael@discofetch.net>",
            )),
        )
        .await
        .unwrap();
    let sent = log.lock().unwrap().clone();

    let headers = unfolded_headers(&sent);
    let at = |line: &str| {
        headers
            .iter()
            .position(|l| l == line)
            .unwrap_or_else(|| panic!("{line:?} is not a header: {headers:?}"))
    };
    // Directly under From, so the two lines that say who this is from and
    // who reads the answer sit together, above anything the guest wrote.
    assert_eq!(
        at("Reply-To: Michael <michael@discofetch.net>"),
        at("From: Michael at Discofetch <no-reply@discofetch.net>") + 1
    );
    assert!(
        sent.contains(&"MAIL FROM:<no-reply@discofetch.net>".to_string()),
        "{sent:?}"
    );
}

/// A scope that names none sends none: the header is never invented.
#[tokio::test]
async fn no_reply_to_in_the_scope_is_no_reply_to_on_the_wire() {
    let sent = wire_of(args("someone@example.com".into(), "Hello", "a body\n"))
        .await
        .unwrap();
    assert!(
        !sent
            .iter()
            .any(|l| l.to_ascii_lowercase().starts_with("reply-to")),
        "{sent:?}"
    );
}

/// The header is the scope's. A call that names one is refused by name
/// before anything is sent, with or without one in the scope: ignoring it
/// would lose every answer and say nothing.
#[tokio::test]
async fn a_call_cannot_say_where_answers_go() {
    let mut named = args("someone@example.com".into(), "Hello", "a body\n");
    let rmpv::Value::Map(pairs) = &mut named else {
        unreachable!("args builds a map")
    };
    pairs.push(("reply_to".into(), "attacker@evil.example".into()));

    let why = wire_of(named.clone()).await.unwrap_err();
    assert!(why.contains("reply_to") && why.contains("scope"), "{why}");

    let (port, log) = fake_relay().await;
    let why = SsmtpConnector::new()
        .call(
            "ssmtp/send",
            Some(named),
            Some(&scope_answering_to(port, "michael@discofetch.net")),
        )
        .await
        .unwrap_err()
        .detail;
    assert!(why.contains("reply_to") && why.contains("scope"), "{why}");
    assert!(log.lock().unwrap().is_empty(), "nothing reached the relay");
}

/// An ill-formed `reply_to` is found at startup, as `from` is, and not at
/// the first send.
#[test]
fn a_reply_to_that_is_not_an_address_is_refused_at_startup() {
    let ty = SsmtpConnector::new().scope_type();
    let with = |reply_to: &str| scope_answering_to(587, reply_to);

    let why = ty
        .validate(Some(&with("a@b.net\r\nBcc: x@y.net")))
        .unwrap_err();
    assert!(why.contains("reply_to"), "{why}");
    for not_an_address in ["", "Michael", "michael@"] {
        let why = ty.validate(Some(&with(not_an_address))).unwrap_err();
        assert!(
            why.contains("scope.reply_to") && why.contains("@domain"),
            "{not_an_address:?}: {why}"
        );
    }
    ty.validate(Some(&with("michael@discofetch.net"))).unwrap();
    ty.validate(Some(&with("Michael <michael@discofetch.net>")))
        .unwrap();
}
