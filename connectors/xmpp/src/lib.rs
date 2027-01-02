//! The xmpp connector: an XMPP client session a node holds by handle, as
//! one account the deployment names and whose password the guest never
//! holds.
//!
//! ```text
//!   xmpp/connect  {resource?, presence?, timeout_ms?, vital?, wake?}
//!                                           -> {handle, jid}
//!   xmpp/send     {handle, to, body, type?, subject?, thread?, id?}
//!                                           -> {id}
//!   xmpp/presence {handle, to?, type?, show?, status?, priority?} -> nil
//!   xmpp/recv     {handle, wait?}           -> {events = {...}, closed = <why> | nil}
//!   xmpp/close    {handle}                  -> nil
//! ```
//!
//! An event is `{kind = "message", from, type, id, body, subject, thread,
//! error}` or `{kind = "presence", from, type, show, status, priority}`;
//! a field the stanza did not carry is nil. A presence's `type` is
//! `available` when the stanza named none; a subscription request is a
//! presence of type `subscribe`, answered with `xmpp/presence {to, type =
//! "subscribed"}`. Messages with neither body nor subject (chat states,
//! receipts) are not handed over, and an error message carries its
//! condition in `error`.
//!
//! ## surface block
//!
//! - Entry points: the five calls above, dispatched in
//!   [`Connector::call_as`]; [`XmppConnector::wired`], which resolves the
//!   password once; [`XmppScopeType`] for the wiring.
//! - Configurable: [`STANZA_MAX`], [`BODY_MAX`], [`STATUS_MAX`],
//!   [`ID_MAX`], [`INBOX_MAX`], [`OUTBOX_MAX`], [`CONNECT_MS`],
//!   [`CONNECT_MS_MAX`], [`PORT_STARTTLS`], [`PORT_DIRECT`].
//! - Fan-out: [`Transport`], the three ways a stream is opened;
//!   [`MESSAGE_TYPES`], [`PRESENCE_TYPES`] and [`SHOWS`], what a call may
//!   name; [`session::State`], the four states a session is in.
//! - Beside it: [`session`], the login and the connection task; [`sasl`];
//!   [`xml`], the stream's framing.
//!
//! **The account is the scope's.** `jid` and `password` are the
//! deployment's; a program picks at most a resource. The password is a
//! [`Secret`], resolved once when the connector is wired, and nothing a
//! call answers carries it. So a program speaks as one account and cannot
//! become another, `ssmtp`'s `from` rule for chat.
//!
//! **Who a program may write to is the scope's too.** `allow` lists bare
//! JIDs, `@domain` for a whole domain, or `*` for anyone; a `send` or a
//! directed `presence` to anyone else is refused before it is queued.
//! What arrives is not filtered: who may write to the account is the
//! server's roster and privacy business, not a host's.
//!
//! **TLS, and plain text only to loopback.** `tls` is `starttls` (the
//! default, port 5222), `direct` (XEP-0368's TLS from the first byte, port
//! 5223) or `none`, which is refused at boot unless `host` is loopback and
//! dials only loopback addresses whatever the name resolves to. STARTTLS
//! is required, not attempted: a server that does not offer it fails the
//! connect rather than getting the password in the clear.
//!
//! **No SRV lookup.** `host` defaults to the JID's domain; a deployment
//! whose server lives elsewhere names it. The certificate is checked for
//! the domain either way ([`session`]).
//!
//! **Node-owned, as `ws`'s connections are** (`doc/Plan-0.7.0.md` §2-3):
//! a session lives while its owner does, goes unavailable and closes when
//! its owner is released, and survives its owner's hibernation. `vital`
//! ties the owner's life to it. `wake` pushes `{handle, ready = "recv"}`
//! to the owner's queue when events or the end arrive, once, re-armed by
//! the next `recv`. The session runs on the connector's own runtime, so it
//! answers the server's pings while its owner is parked.
//!
//! **What waits, waits in the host.** `connect` answers once the stream is
//! bound (or failed), `recv` once there is an event or the end, `send` once
//! the stanza is queued. `recv {wait = false}` answers at once.
//!
//! **No reconnect, no roster, no MUC join, no history.** A session that
//! ends is ended, and `recv` says why. The first cut is log in, write and
//! read messages, and presence; a groupchat message can be sent to a room
//! the account already sits in, but joining one is not built.
//!
//! **Not in plain dlua.** This is a DRT host family, like `ldap` and `ws`:
//! diluvium's local host has no xmpp calls.
//!
//! Replay: a reply is a message like any other, logged and replayed. A
//! replay does not re-dial or re-send.

use std::future::poll_fn;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::Duration;

use serde::Deserialize;
use tokio::sync::mpsc;

use drt_caps::{Scope, ScopeType};
use drt_config::secret::{Prompter, Secret};
use drt_connector::{Asker, CallError, CallResult, Caller, Connector, HandleId, Handles, Notice};

pub mod sasl;
pub mod session;
pub mod xml;

use session::{Out, Shared, State};

/// The most one stanza from the server may be: 256 KiB. Past it the
/// session fails, so a server cannot grow this process without bound.
pub const STANZA_MAX: usize = 256 * 1024;
/// The longest body a `send` may carry: 64 KiB, which is more than any
/// server's default stanza limit leaves room for.
pub const BODY_MAX: usize = 64 * 1024;
/// The longest subject, thread, status or resource.
pub const STATUS_MAX: usize = 1024;
/// The longest stanza id a call may name.
pub const ID_MAX: usize = 128;
/// Events held for an owner that has not called `recv`. Past it the
/// session stops reading until the owner drains, so a flood backs up into
/// the server rather than into this process.
pub const INBOX_MAX: usize = 256;
/// Stanzas queued to go out before `send` waits.
pub const OUTBOX_MAX: usize = 64;
/// How long `connect` may take by default, and the most a call may ask.
pub const CONNECT_MS: u64 = 15_000;
pub const CONNECT_MS_MAX: u64 = 120_000;
/// RFC 6120's client port, and XEP-0368's direct-TLS one.
pub const PORT_STARTTLS: u16 = 5222;
pub const PORT_DIRECT: u16 = 5223;

pub const MESSAGE_TYPES: &[&str] = &["chat", "normal", "groupchat", "headline"];
/// `nil` (absent) is available; these are the rest a program may send.
pub const PRESENCE_TYPES: &[&str] = &[
    "unavailable",
    "subscribe",
    "subscribed",
    "unsubscribe",
    "unsubscribed",
];
pub const SHOWS: &[&str] = &["away", "chat", "dnd", "xa"];

/// The account this connector logs in as, and whom it may write to.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct XmppScope {
    /// The account, bare: `bot@example.com`.
    pub jid: String,
    /// A string, or `{"env"}`, `{"file"}` or `{"prompt"}`
    /// (`drt_config::Secret`), resolved once at wiring.
    pub password: Secret,
    /// The server to dial. Default: the JID's domain.
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    /// `starttls` (default), `direct`, or `none` (loopback only).
    #[serde(default)]
    pub tls: Option<String>,
    /// PEM files trusted beside webpki's roots, as ldap's and rest's.
    #[serde(default)]
    pub extra_roots: Vec<PathBuf>,
    /// Bare JIDs, `@domain`, or `*`. Empty is a boot refusal.
    pub allow: Vec<String>,
}

/// How a stream is opened, decided once from `tls` and `host`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    /// Plain TCP upgraded with STARTTLS before anything else is said.
    StartTls,
    /// TLS from the first byte (XEP-0368).
    Direct,
    /// Plain TCP to this machine, for a local server and tests.
    PlainLoopback,
}

/// A JID, split. The resource is kept only where one was given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Jid {
    pub local: String,
    pub domain: String,
    pub resource: Option<String>,
}

impl Jid {
    /// RFC 7622's shape, checked loosely: a domain, an optional local part
    /// and resource, no whitespace or control characters, and the
    /// characters RFC 7622 forbids in a local part refused there.
    pub fn parse(text: &str) -> Result<Jid, String> {
        let bad = || format!("'{text}' is not a JID");
        if text.is_empty()
            || text.len() > 3071
            || text.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return Err(bad());
        }
        let (bare, resource) = match text.split_once('/') {
            Some((b, r)) if !r.is_empty() => (b, Some(r.to_string())),
            Some(_) => return Err(bad()),
            None => (text, None),
        };
        let (local, domain) = match bare.split_once('@') {
            Some((l, d)) if !l.is_empty() => (l.to_string(), d),
            Some(_) => return Err(bad()),
            None => (String::new(), bare),
        };
        if domain.is_empty()
            || domain.contains(['@', '/'])
            || local.contains(['"', '&', '\'', ':', '<', '>', '@'])
        {
            return Err(bad());
        }
        Ok(Jid {
            local,
            domain: domain.to_ascii_lowercase(),
            resource,
        })
    }

    pub fn bare(&self) -> String {
        if self.local.is_empty() {
            self.domain.clone()
        } else {
            format!("{}@{}", self.local, self.domain)
        }
    }
}

impl XmppScope {
    pub fn parse(scope: Option<&Scope>) -> Result<XmppScope, String> {
        let Some(Scope(value)) = scope else {
            return Err("scope is required: {jid, password, allow, ...}".into());
        };
        // Through JSON, as ldap's: `Secret`'s `{"prompt": "hidden"}` is an
        // enum spelled as a string, which `rmpv::ext` reads only as an index.
        let parsed: XmppScope = serde_json::to_value(value)
            .and_then(serde_json::from_value)
            .map_err(|e| format!("the xmpp scope does not parse: {e}"))?;
        parsed.validate()?;
        Ok(parsed)
    }

    fn validate(&self) -> Result<(), String> {
        let jid = self.account()?;
        if jid.resource.is_some() || jid.local.is_empty() {
            return Err(format!(
                "the xmpp scope's jid must be a bare account, user@domain, not '{}'",
                self.jid
            ));
        }
        if self.allow.is_empty() {
            return Err(
                "the xmpp scope allows no one, so every send would be refused; name bare JIDs, \"@domain\", or \"*\"".into(),
            );
        }
        for entry in &self.allow {
            if entry == "*" {
                continue;
            }
            let check = entry.strip_prefix('@').unwrap_or(entry);
            match Jid::parse(check) {
                Ok(j) if j.resource.is_none() && (entry.starts_with('@') == j.local.is_empty()) => {}
                _ => {
                    return Err(format!(
                        "the xmpp scope's allow entry '{entry}' is not a bare JID, \"@domain\" or \"*\""
                    ))
                }
            }
        }
        let transport = self.transport()?;
        tls_config(&self.extra_roots, transport == Transport::Direct)?;
        Ok(())
    }

    pub fn account(&self) -> Result<Jid, String> {
        Jid::parse(&self.jid).map_err(|e| format!("the xmpp scope's jid: {e}"))
    }

    pub fn host(&self) -> String {
        match &self.host {
            Some(h) => h.clone(),
            None => self.account().map(|j| j.domain).unwrap_or_default(),
        }
    }

    pub fn transport(&self) -> Result<Transport, String> {
        match self.tls.as_deref() {
            None | Some("starttls") => Ok(Transport::StartTls),
            Some("direct") => Ok(Transport::Direct),
            Some("none") if loopback_name(&self.host()) => Ok(Transport::PlainLoopback),
            Some("none") => Err(format!(
                "the xmpp scope's tls is \"none\" for {}, which is off this machine; plain text goes to loopback only",
                self.host()
            )),
            Some(other) => Err(format!(
                "the xmpp scope's tls is '{other}'; it is starttls, direct or none"
            )),
        }
    }

    fn port(&self) -> u16 {
        self.port.unwrap_or(match self.transport() {
            Ok(Transport::Direct) => PORT_DIRECT,
            _ => PORT_STARTTLS,
        })
    }

    /// Whether `to` is someone this scope lets a program write to. Judged
    /// on the bare JID, so any resource of an allowed account is allowed.
    pub fn permits(&self, to: &Jid) -> bool {
        let bare = to.bare();
        self.allow.iter().any(|entry| {
            entry == "*"
                || match entry.strip_prefix('@') {
                    Some(domain) => !to.local.is_empty() && to.domain.eq_ignore_ascii_case(domain),
                    None => entry.eq_ignore_ascii_case(&bare),
                }
        })
    }
}

fn loopback_name(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

pub struct XmppScopeType;

impl ScopeType for XmppScopeType {
    fn describe(&self) -> &str {
        "{jid, password, allow, host?, port?, tls?: starttls|direct|none, extra_roots?}: one account and whom it may write to"
    }

    fn validate(&self, scope: Option<&Scope>) -> Result<(), String> {
        XmppScope::parse(scope).map(|_| ())
    }
}

/// The connector. One table of sessions, each keyed by who holds it, and
/// the account's password, resolved when it was wired.
pub struct XmppConnector {
    password: String,
    sessions: Handles<Sess>,
    /// Owners whose vital session they closed themselves, reported on the
    /// next [`Connector::ended`] with the ones that ended on their own.
    ended: Mutex<Vec<(Caller, String)>>,
}

impl XmppConnector {
    /// Judge `scope` and resolve its password now, with `prompt` for a
    /// `{"prompt": ..}` value.
    pub fn wired(scope: Option<&Scope>, prompt: Prompter<'_>) -> Result<XmppConnector, String> {
        let parsed = XmppScope::parse(scope)?;
        let password = parsed
            .password
            .resolve("connectors.xmpp.scope.password", prompt)?;
        Ok(XmppConnector::with_password(password))
    }

    /// A connector holding an already-resolved password: what a caller that
    /// resolves once and wires many registries hands each one.
    pub fn with_password(password: String) -> XmppConnector {
        XmppConnector {
            password,
            sessions: Handles::new("xmpp"),
            ended: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait::async_trait]
impl Connector for XmppConnector {
    fn scope_type(&self) -> Box<dyn ScopeType> {
        Box::new(XmppScopeType)
    }

    async fn call(
        &self,
        call: &str,
        args: Option<rmpv::Value>,
        scope: Option<&Scope>,
    ) -> CallResult {
        let asker = Asker {
            caller: Caller::Root,
            grants: &[],
            unscoped: false,
        };
        self.call_as(&asker, call, args, scope).await
    }

    async fn call_as(
        &self,
        asker: &Asker<'_>,
        call: &str,
        args: Option<rmpv::Value>,
        scope: Option<&Scope>,
    ) -> CallResult {
        let caller = asker.caller;
        let scope = XmppScope::parse(scope).map_err(CallError::new)?;
        match call {
            "xmpp/connect" => self.connect(caller, &scope, args).await,
            "xmpp/send" => self.send(caller, &scope, args).await,
            "xmpp/presence" => self.presence(caller, &scope, args).await,
            "xmpp/recv" => self.recv(caller, args).await,
            "xmpp/close" => self.close(caller, args),
            other => Err(CallError::new(format!(
                "'{other}' is not an xmpp call; the calls are xmpp/connect, xmpp/send, xmpp/presence, xmpp/recv, xmpp/close"
            ))),
        }
    }

    fn release(&self, caller: &Caller) -> Vec<String> {
        self.sessions
            .release(*caller)
            .into_iter()
            .filter_map(|(_, s)| s.lost())
            .collect()
    }

    fn ended(&self) -> Vec<(Caller, String)> {
        let mut ended = std::mem::take(&mut *lock(&self.ended));
        for (owner, _, s) in self.sessions.take_where(|_, _, s| s.vital && s.has_ended()) {
            ended.push((
                owner,
                format!("its vital xmpp session as {} {}", s.account, s.how()),
            ));
        }
        ended
    }

    fn notices(&self) -> Vec<Notice> {
        let mut out = Vec::new();
        self.sessions.each(|owner, handle, s| {
            if let Some(queue) = s.became_ready() {
                out.push(Notice {
                    owner,
                    queue,
                    message: reply(vec![("handle", handle.0.into()), ("ready", "recv".into())]),
                });
            }
        });
        out
    }

    fn finish(&self) -> Vec<String> {
        self.sessions
            .drain_root()
            .into_iter()
            .filter_map(|(_, s)| s.lost())
            .collect()
    }
}

// depth: what the host holds behind a handle

/// One session, as its owner's handle sees it. Dropping it drops the
/// sender, which is the task's cue to go unavailable and close.
struct Sess {
    shared: Arc<Mutex<Shared>>,
    out: mpsc::Sender<Out>,
    /// The bare account, for sentences.
    account: String,
    vital: bool,
    wake: Option<String>,
    notified: bool,
    /// Whether `recv` has handed the owner the end.
    end_seen: bool,
}

impl Sess {
    fn state(&self) -> State {
        lock(&self.shared).state.clone()
    }

    fn has_ended(&self) -> bool {
        matches!(self.state(), State::Closed(_) | State::Failed(_))
    }

    fn how(&self) -> String {
        match self.state() {
            State::Closed(why) => format!("ended: {why}"),
            State::Failed(why) => format!("failed: {why}"),
            _ => "ended".into(),
        }
    }

    fn became_ready(&mut self) -> Option<String> {
        let queue = self.wake.clone()?;
        if self.notified || self.end_seen {
            return None;
        }
        let ready = {
            let s = lock(&self.shared);
            !s.inbox.is_empty() || matches!(s.state, State::Closed(_) | State::Failed(_))
        };
        if !ready {
            return None;
        }
        self.notified = true;
        Some(queue)
    }

    fn lost(self) -> Option<String> {
        matches!(self.state(), State::Open(_))
            .then(|| format!("an xmpp session as {}, closed", self.account))
    }
}

// depth: the verbs

impl XmppConnector {
    async fn connect(
        &self,
        caller: Caller,
        scope: &XmppScope,
        args: Option<rmpv::Value>,
    ) -> CallResult {
        let args = args.unwrap_or_else(|| rmpv::Value::Map(Vec::new()));
        let resource = match string_field(&args, "resource")? {
            Some(r) if r.is_empty() || r.len() > STATUS_MAX || !xml::xml_safe(r) => {
                return Err(CallError::new(format!(
                    "args.resource must be 1..={STATUS_MAX} bytes of text"
                )))
            }
            other => other.map(String::from),
        };
        let presence = match field(&args, "presence") {
            None | Some(rmpv::Value::Nil) => true,
            Some(v) => v
                .as_bool()
                .ok_or_else(|| CallError::new("args.presence must be a boolean"))?,
        };
        let timeout = ms_field(&args, "timeout_ms")?.unwrap_or(CONNECT_MS);
        if timeout == 0 || timeout > CONNECT_MS_MAX {
            return Err(CallError::new(format!(
                "args.timeout_ms must be 1..={CONNECT_MS_MAX}"
            )));
        }
        let jid = scope.account().map_err(CallError::new)?;
        let transport = scope.transport().map_err(CallError::new)?;
        let dial = session::Dial {
            jid: jid.clone(),
            password: self.password.clone(),
            host: scope.host(),
            port: scope.port(),
            transport,
            tls: tls_config(&scope.extra_roots, transport == Transport::Direct)
                .map_err(CallError::new)?,
            resource,
            presence,
            timeout: Duration::from_millis(timeout),
        };
        let shared = Arc::new(Mutex::new(Shared::default()));
        let (out, out_rx) = mpsc::channel(OUTBOX_MAX);
        own_runtime().spawn(session::run(dial, shared.clone(), out_rx));
        let handle = self.sessions.insert(
            caller,
            Sess {
                shared,
                out,
                account: jid.bare(),
                vital: field(&args, "vital").and_then(|v| v.as_bool()) == Some(true),
                wake: wake_arg(&args),
                notified: false,
                end_seen: false,
            },
        );
        let opened = self
            .until_ready(caller, handle, |s| match s.state() {
                State::Connecting => Ok(None),
                State::Open(jid) => Ok(Some(jid)),
                State::Failed(why) => Err(CallError::new(why)),
                State::Closed(why) => Err(CallError::new(format!(
                    "the session ended as it opened: {why}"
                ))),
            })
            .await;
        match opened {
            Ok(jid) => Ok(reply(vec![
                ("handle", handle.0.into()),
                ("jid", jid.into()),
            ])),
            Err(e) => {
                let _ = self.sessions.remove(caller, handle);
                Err(e)
            }
        }
    }

    async fn send(
        &self,
        caller: Caller,
        scope: &XmppScope,
        args: Option<rmpv::Value>,
    ) -> CallResult {
        let handle = handle_arg(args.as_ref())?;
        let args = args.expect("handle_arg read it");
        let to = recipient(scope, &args, true)?.expect("required");
        let body = string_field(&args, "body")?
            .ok_or_else(|| CallError::new("args.body must be a string"))?;
        text_arg("body", body, BODY_MAX)?;
        let kind = string_field(&args, "type")?.unwrap_or("chat");
        if !MESSAGE_TYPES.contains(&kind) {
            return Err(CallError::new(format!(
                "args.type must be one of {}",
                MESSAGE_TYPES.join(", ")
            )));
        }
        let id = match string_field(&args, "id")? {
            Some(id) => {
                text_arg("id", id, ID_MAX)?;
                id.to_string()
            }
            None => new_id()?,
        };
        let mut stanza = format!(
            "<message to='{}' type='{kind}' id='{}'><body>{}</body>",
            xml::escape(&to),
            xml::escape(&id),
            xml::escape(body)
        );
        for name in ["subject", "thread"] {
            if let Some(v) = string_field(&args, name)? {
                text_arg(name, v, STATUS_MAX)?;
                stanza.push_str(&format!("<{name}>{}</{name}>", xml::escape(v)));
            }
        }
        stanza.push_str("</message>");
        self.queue(caller, handle, stanza).await?;
        Ok(reply(vec![("id", id.into())]))
    }

    async fn presence(
        &self,
        caller: Caller,
        scope: &XmppScope,
        args: Option<rmpv::Value>,
    ) -> CallResult {
        let handle = handle_arg(args.as_ref())?;
        let args = args.expect("handle_arg read it");
        let mut stanza = String::from("<presence");
        if let Some(to) = recipient(scope, &args, false)? {
            stanza.push_str(&format!(" to='{}'", xml::escape(&to)));
        }
        if let Some(kind) = string_field(&args, "type")? {
            if !PRESENCE_TYPES.contains(&kind) {
                return Err(CallError::new(format!(
                    "args.type must be nil (available) or one of {}",
                    PRESENCE_TYPES.join(", ")
                )));
            }
            stanza.push_str(&format!(" type='{kind}'"));
        }
        stanza.push('>');
        if let Some(show) = string_field(&args, "show")? {
            if !SHOWS.contains(&show) {
                return Err(CallError::new(format!(
                    "args.show must be one of {}",
                    SHOWS.join(", ")
                )));
            }
            stanza.push_str(&format!("<show>{show}</show>"));
        }
        if let Some(status) = string_field(&args, "status")? {
            text_arg("status", status, STATUS_MAX)?;
            stanza.push_str(&format!("<status>{}</status>", xml::escape(status)));
        }
        match field(&args, "priority") {
            None | Some(rmpv::Value::Nil) => {}
            Some(v) => {
                let p = v
                    .as_i64()
                    .filter(|p| (-128..=127).contains(p))
                    .ok_or_else(|| {
                        CallError::new("args.priority must be a whole number, -128..=127")
                    })?;
                stanza.push_str(&format!("<priority>{p}</priority>"));
            }
        }
        stanza.push_str("</presence>");
        self.queue(caller, handle, stanza).await?;
        Ok(rmpv::Value::Nil)
    }

    /// Hand a checked stanza to the session, waiting for room.
    async fn queue(
        &self,
        caller: Caller,
        handle: HandleId,
        stanza: String,
    ) -> Result<(), CallError> {
        let mut stanza = Some(stanza);
        self.until_ready(caller, handle, |s| {
            match s.state() {
                State::Open(_) => {}
                State::Connecting => return Ok(None),
                _ => return Err(CallError::new(format!("the session {}", s.how()))),
            }
            let Some(text) = stanza.take() else {
                return Ok(Some(()));
            };
            match s.out.try_send(Out::Stanza(text)) {
                Ok(()) => Ok(Some(())),
                Err(mpsc::error::TrySendError::Full(Out::Stanza(text))) => {
                    stanza = Some(text);
                    Ok(None)
                }
                Err(_) => Err(CallError::new(format!("the session {}", s.how()))),
            }
        })
        .await
    }

    async fn recv(&self, caller: Caller, args: Option<rmpv::Value>) -> CallResult {
        let handle = handle_arg(args.as_ref())?;
        let wait = args
            .as_ref()
            .and_then(|a| field(a, "wait"))
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        self.until_ready(caller, handle, |s| {
            s.notified = false;
            let mut sh = lock(&s.shared);
            let was_full = sh.inbox.len() >= INBOX_MAX;
            let events: Vec<rmpv::Value> = sh.inbox.drain(..).collect();
            if was_full {
                sh.drained.notify_one();
            }
            let closed = match &sh.state {
                State::Closed(why) | State::Failed(why) => Some(why.clone()),
                _ => None,
            };
            drop(sh);
            if events.is_empty() && closed.is_none() && wait {
                return Ok(None);
            }
            if closed.is_some() {
                s.end_seen = true;
            }
            Ok(Some(reply(vec![
                ("events", rmpv::Value::Array(events)),
                (
                    "closed",
                    closed.map(rmpv::Value::from).unwrap_or(rmpv::Value::Nil),
                ),
            ])))
        })
        .await
    }

    fn close(&self, caller: Caller, args: Option<rmpv::Value>) -> CallResult {
        let handle = handle_arg(args.as_ref())?;
        let s = self
            .sessions
            .remove(caller, handle)
            .map_err(|e| CallError::new(e.to_string()))?;
        if s.vital {
            lock(&self.ended).push((
                caller,
                format!(
                    "its vital xmpp session as {} was closed by its owner",
                    s.account
                ),
            ));
        }
        let _ = s.out.try_send(Out::Close);
        Ok(rmpv::Value::Nil)
    }

    /// One look at the caller's session per poll, as `ws` does: `Ok(None)`
    /// leaves the call pending for the next step.
    async fn until_ready<T>(
        &self,
        caller: Caller,
        handle: HandleId,
        mut op: impl FnMut(&mut Sess) -> Result<Option<T>, CallError> + Send,
    ) -> Result<T, CallError> {
        poll_fn(|_| match self.sessions.with(caller, handle, &mut op) {
            Ok(Ok(Some(value))) => Poll::Ready(Ok(value)),
            Ok(Ok(None)) => Poll::Pending,
            Ok(Err(e)) => Poll::Ready(Err(e)),
            Err(no_such) => Poll::Ready(Err(CallError::new(no_such.to_string()))),
        })
        .await
    }
}

/// `args.to`, parsed and judged against the scope's `allow`.
fn recipient(
    scope: &XmppScope,
    args: &rmpv::Value,
    required: bool,
) -> Result<Option<String>, CallError> {
    let Some(to) = string_field(args, "to")? else {
        return if required {
            Err(CallError::new("args.to must be a JID"))
        } else {
            Ok(None)
        };
    };
    let jid = Jid::parse(to).map_err(|e| CallError::new(format!("args.to: {e}")))?;
    if !scope.permits(&jid) {
        return Err(CallError::new(format!(
            "{} is not someone this instance may write to (the scope's allow)",
            jid.bare()
        )));
    }
    Ok(Some(to.to_string()))
}

fn text_arg(name: &str, value: &str, max: usize) -> Result<(), CallError> {
    if value.len() > max {
        return Err(CallError::new(format!(
            "args.{name} is {} bytes; {max} is the bound",
            value.len()
        )));
    }
    if !xml::xml_safe(value) {
        return Err(CallError::new(format!(
            "args.{name} holds a control character XML cannot carry"
        )));
    }
    Ok(())
}

fn new_id() -> Result<String, CallError> {
    let mut raw = [0u8; 9];
    drt_platform::entropy::fill(&mut raw).map_err(|e| CallError::new(e.to_string()))?;
    Ok(format!(
        "drt-{}",
        raw.iter().map(|b| format!("{b:02x}")).collect::<String>()
    ))
}

// depth: TLS and the runtime

/// webpki's roots and the scope's, and for direct TLS XEP-0368's ALPN
/// `xmpp-client`, which a server sharing 443 with HTTPS routes on.
fn tls_config(extra_roots: &[PathBuf], direct: bool) -> Result<Arc<rustls::ClientConfig>, String> {
    use rustls::pki_types::{pem::PemObject, CertificateDer};
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    for path in extra_roots {
        let name = path.display();
        let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(path)
            .map_err(|e| format!("extra_roots '{name}': {e}"))?
            .collect::<Result<_, _>>()
            .map_err(|e| format!("extra_roots '{name}': {e}"))?;
        if certs.is_empty() {
            return Err(format!("extra_roots '{name}': no certificate in it"));
        }
        for cert in certs {
            roots
                .add(cert)
                .map_err(|e| format!("extra_roots '{name}': {e}"))?;
        }
    }
    let mut config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| format!("tls: {e}"))?
    .with_root_certificates(roots)
    .with_no_client_auth();
    if direct {
        config.alpn_protocols = vec![b"xmpp-client".to_vec()];
    }
    Ok(Arc::new(config))
}

/// The connector's own runtime, for ws's reasons: `drt run` drives calls
/// with no reactor, and a session outlives the call that opened it.
fn own_runtime() -> &'static tokio::runtime::Runtime {
    static RT: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("drt-xmpp")
            .enable_all()
            .build()
            .expect("a tokio runtime for the xmpp connector")
    })
}

// depth: reading the request

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// `wake = true` is the owner's `inbox`; `wake = "<queue>"` is that queue.
fn wake_arg(args: &rmpv::Value) -> Option<String> {
    match field(args, "wake") {
        Some(rmpv::Value::Boolean(true)) => Some("inbox".into()),
        Some(rmpv::Value::String(s)) => s.as_str().map(String::from),
        _ => None,
    }
}

fn handle_arg(args: Option<&rmpv::Value>) -> Result<HandleId, CallError> {
    args.and_then(|a| field(a, "handle"))
        .and_then(|v| v.as_u64())
        .map(HandleId)
        .ok_or_else(|| CallError::new("args.handle must be a handle number"))
}

fn ms_field(args: &rmpv::Value, name: &str) -> Result<Option<u64>, CallError> {
    match field(args, name) {
        None | Some(rmpv::Value::Nil) => Ok(None),
        Some(v) => v
            .as_u64()
            .map(Some)
            .ok_or_else(|| CallError::new(format!("args.{name} must be a whole number of ms"))),
    }
}

fn string_field<'a>(map: &'a rmpv::Value, name: &str) -> Result<Option<&'a str>, CallError> {
    match field(map, name) {
        None | Some(rmpv::Value::Nil) => Ok(None),
        Some(rmpv::Value::String(s)) => s
            .as_str()
            .map(Some)
            .ok_or_else(|| CallError::new(format!("args.{name} must be UTF-8 text"))),
        Some(_) => Err(CallError::new(format!("args.{name} must be a string"))),
    }
}

fn field<'a>(map: &'a rmpv::Value, name: &str) -> Option<&'a rmpv::Value> {
    map.as_map()?
        .iter()
        .find(|(k, _)| k.as_str() == Some(name))
        .map(|(_, v)| v)
}

pub(crate) fn reply(entries: Vec<(&str, rmpv::Value)>) -> rmpv::Value {
    rmpv::Value::Map(
        entries
            .into_iter()
            .map(|(k, v)| (rmpv::Value::from(k), v))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(json: &str) -> Result<XmppScope, String> {
        let value: serde_json::Value = serde_json::from_str(json).unwrap();
        let value: rmpv::Value = rmpv::ext::to_value(value).unwrap();
        XmppScope::parse(Some(&Scope(value)))
    }

    #[test]
    fn a_scope_is_one_bare_account_and_a_nonempty_allow() {
        let ok = scope(r#"{"jid":"bot@example.com","password":"x","allow":["@example.com","*","alice@other.org"]}"#).unwrap();
        assert_eq!(ok.transport().unwrap(), Transport::StartTls);
        assert_eq!(ok.port(), PORT_STARTTLS);
        assert_eq!(ok.host(), "example.com");
        for bad in [
            r#"{"jid":"bot@example.com/res","password":"x","allow":["*"]}"#,
            r#"{"jid":"example.com","password":"x","allow":["*"]}"#,
            r#"{"jid":"bot@example.com","password":"x","allow":[]}"#,
            r#"{"jid":"bot@example.com","password":"x","allow":["alice@x/res"]}"#,
            r#"{"jid":"bot@example.com","password":"x","allow":["@a@b"]}"#,
            r#"{"jid":"bot@example.com","password":"x","allow":["*"],"tls":"none"}"#,
            r#"{"jid":"bot@example.com","password":"x","allow":["*"],"tls":"maybe"}"#,
            r#"{"jid":"bot@example.com","password":"x","allow":["*"],"extra":1}"#,
        ] {
            assert!(scope(bad).is_err(), "{bad}");
        }
        let local =
            scope(r#"{"jid":"bot@localhost","password":"x","allow":["*"],"tls":"none"}"#).unwrap();
        assert_eq!(local.transport().unwrap(), Transport::PlainLoopback);
        let direct = scope(r#"{"jid":"bot@example.com","password":"x","allow":["*"],"tls":"direct","host":"xmpp.example.net"}"#).unwrap();
        assert_eq!(
            (direct.port(), direct.host()),
            (PORT_DIRECT, "xmpp.example.net".into())
        );
    }

    #[test]
    fn allow_judges_the_bare_jid() {
        let s = scope(r#"{"jid":"bot@example.com","password":"x","allow":["@example.com","alice@other.org"]}"#).unwrap();
        let ok = |t: &str| s.permits(&Jid::parse(t).unwrap());
        assert!(ok("carol@example.com"));
        assert!(ok("carol@EXAMPLE.com/phone"));
        assert!(ok("alice@other.org/laptop"));
        assert!(!ok("bob@other.org"));
        assert!(
            !ok("example.com"),
            "a domain entry is the domain's accounts, not the server"
        );
        assert!(!ok("x@sub.example.com"));
    }

    #[test]
    fn jids_parse_loosely_and_refuse_what_rfc_7622_forbids() {
        let j = Jid::parse("Alice@Example.COM/phone 1".replace(' ', "").as_str()).unwrap();
        assert_eq!(
            (j.local.as_str(), j.domain.as_str(), j.resource.as_deref()),
            ("Alice", "example.com", Some("phone1"))
        );
        for bad in ["", "@x", "a@", "a b@x", "a@x/", "a<b@x", "a@b@c"] {
            assert!(Jid::parse(bad).is_err(), "{bad}");
        }
    }
}
