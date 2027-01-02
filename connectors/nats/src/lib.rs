//! The nats connector: connections to one NATS server, held by handle,
//! with the server's secret kept out of the guest and the subjects a
//! program may use listed by its deployment. And, where the deployment
//! says so and a program asks, the server itself.
//!
//! ```text
//!   nats/serve       {vital?}                               -> {handle, addr}
//!   nats/connect     {name?, timeout_ms?, vital?, wake?}    -> {handle, server}
//!   nats/publish     {handle, subject, data?, reply?, headers?} -> nil
//!   nats/subscribe   {handle, subject, queue?}              -> {sid}
//!   nats/unsubscribe {handle, sid, after?}                  -> nil
//!   nats/request     {handle, subject, data?, headers?, timeout_ms?}
//!                                                           -> {subject, data, headers}
//!   nats/recv        {handle, wait?}       -> {events = {...}, closed = <why> | nil}
//!   nats/close       {handle}                               -> nil
//! ```
//!
//! `close` takes either kind of handle: it ends a connection or stops a
//! server.
//!
//! An event is `{subject, sid, reply, data, headers}`: `sid` is the
//! subscription it came through, `reply` is where an answer goes if the
//! publisher asked for one, `headers` is a table of name to value or nil.
//!
//! ## surface block
//!
//! - Entry points: the calls above, dispatched in [`CALLS`];
//!   [`NatsConnector::wired`], which resolves the secret once;
//!   [`NatsScopeType`] for the wiring.
//! - Configurable: [`INBOX_MAX`], [`REPLIES_MAX`], [`CONNECT_MS`],
//!   [`REQUEST_MS`], [`WAIT_MS_MAX`], [`NAME_MAX`], [`DEFAULT_PORT`].
//! - Fan-out: [`CALLS`], every call; [`Held`], the two things a handle
//!   can be.
//!
//! **The server and the secret are the scope's.** `url` names one server.
//! `token`, or `user` and `password`, are [`Secret`]s resolved once when
//! the connector is wired; no call takes one and no answer carries one.
//!
//! **The subjects are the scope's too.** `publish` and `subscribe` are
//! lists of subjects, with NATS's own wildcards (`*` one token, `>` the
//! rest). A `publish` or `request` to a subject no `publish` entry reaches
//! is refused before it is sent, and so is a `subscribe` that could see a
//! subject no `subscribe` entry reaches. One exception: a program may
//! answer a message it received, once, on that message's `reply` subject,
//! whatever `publish` lists. That is what lets a responder be scoped to
//! the subjects it serves without being handed every requester's inbox.
//! The inbox `request` listens on is the connector's own and needs no
//! entry.
//!
//! **A server runs only when it is asked for twice.** The scope's `serve`
//! says a program may start one and where it listens: `true` is
//! [`nats_server::DEFAULT_ADDR`], loopback, and a string is an address.
//! Then a program calls `nats/serve`. Without both, nothing listens: this
//! connector never starts a server on its own, and nothing else in DRT
//! falls back to one. The server is `nats-server-rs`, in this process. It
//! asks its clients for the scope's own `token`, or `user` and `password`,
//! and an address other machines can reach is refused unless the scope has
//! one. It stops, and closes its clients' connections, on `close` or when
//! its owner goes. A scope with `serve` and no `url` connects to the
//! server its own caller started.
//!
//! **Plain text, so loopback only.** The client has no TLS, and the secret
//! and every message would cross the network readable. So `url`'s host
//! must be `localhost` or a loopback address, checked when the scope is
//! read and again when the name is resolved, as `ws://` is. A server on
//! another machine is reached through something that carries the bytes
//! safely, such as a `drt p2p` forward. TLS is not built.
//!
//! **Node-owned, as `ws`'s and `xmpp`'s connections are.** A connection
//! lives while its owner does and closes when its owner is released.
//! `vital` ties the owner's life to it. `wake` pushes `{handle, ready =
//! "recv"}` to the owner's queue when messages or the end arrive, once,
//! re-armed by the next `recv`.
//!
//! **A program that does not `recv` loses its connection, not its
//! messages.** [`INBOX_MAX`] messages are held for it; past that the
//! connection stops reading and the server closes it as a slow consumer,
//! which the next `recv` reports.
//!
//! **No reconnect, no TLS, no JetStream.** A connection that ends is
//! ended, and `recv` says why.
//!
//! **Not in plain dlua.** This is a DRT host family: diluvium's local host
//! has no nats calls.

use std::collections::VecDeque;
use std::future::{poll_fn, Future};
use std::net::SocketAddr;
use std::sync::Mutex;
use std::task::Poll;
use std::time::Duration;

use serde::Deserialize;
use tokio::sync::mpsc;

use drt_caps::{Scope, ScopeType};
use drt_config::secret::{Prompter, Secret};
use drt_connector::{Asker, CallError, CallResult, Caller, Connector, HandleId, Handles, Notice};
use nats_server::client::{Client, Message, Options};
use nats_server::{subject, Auth};

/// Messages held for an owner that has not called `recv`.
pub const INBOX_MAX: usize = 1024;
/// Reply subjects remembered per connection, each good for one answer.
/// Past it the oldest is forgotten.
pub const REPLIES_MAX: usize = 1024;
/// How long `connect` may take by default.
pub const CONNECT_MS: u64 = 10_000;
/// How long `request` waits for its answer by default.
pub const REQUEST_MS: u64 = 5_000;
/// The most a call may ask either to wait.
pub const WAIT_MS_MAX: u64 = 120_000;
/// The longest connection name.
pub const NAME_MAX: usize = 128;
/// NATS's port, for a `url` that names none.
pub const DEFAULT_PORT: u16 = 4222;

/// Every call, as [`Connector::call_as`] sends them.
pub const CALLS: &[&str] = &[
    "nats/serve",
    "nats/connect",
    "nats/publish",
    "nats/subscribe",
    "nats/unsubscribe",
    "nats/request",
    "nats/recv",
    "nats/close",
];

/// The server this connector reaches, as whom, and on which subjects.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NatsScope {
    /// `nats://host[:port]`, loopback only. Without it, `connect` reaches
    /// the server the caller started with `serve`.
    #[serde(default)]
    pub url: Option<String>,
    /// Whether a program may start a server, and where it listens.
    #[serde(default)]
    pub serve: Option<Serve>,
    /// The server's token. A string, or `{"env"}`, `{"file"}` or
    /// `{"prompt"}` (`drt_config::Secret`), resolved once at wiring.
    #[serde(default)]
    pub token: Option<Secret>,
    /// Or a user and its password.
    #[serde(default)]
    pub user: Option<String>,
    #[serde(default)]
    pub password: Option<Secret>,
    /// Subjects a program may publish and send requests to.
    #[serde(default)]
    pub publish: Vec<String>,
    /// Subjects a program may subscribe to.
    #[serde(default)]
    pub subscribe: Vec<String>,
}

/// The scope's `serve`: `true` for the default address, or an address.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum Serve {
    Default(bool),
    Addr(String),
}

impl NatsScope {
    pub fn parse(scope: Option<&Scope>) -> Result<NatsScope, String> {
        let Some(Scope(value)) = scope else {
            return Err(
                "scope is required: {url?, serve?, publish, subscribe, token?, user?, password?}"
                    .into(),
            );
        };
        // Through JSON, as xmpp's: `Secret`'s `{"prompt": "hidden"}` is an
        // enum spelled as a string, which `rmpv::ext` reads only as an index.
        let parsed: NatsScope = serde_json::to_value(value)
            .and_then(serde_json::from_value)
            .map_err(|e| format!("the nats scope does not parse: {e}"))?;
        parsed.validate()?;
        Ok(parsed)
    }

    fn validate(&self) -> Result<(), String> {
        let listens = self.listen()?;
        match (&self.url, listens) {
            (Some(_), _) => {
                self.server()?;
            }
            (None, Some(_)) => {}
            (None, None) => {
                return Err(
                    "the nats scope names no server: give it a url, or serve to let a program start one".into(),
                )
            }
        }
        if let Some(addr) = listens.filter(|a| !a.ip().is_loopback()) {
            if self.token.is_none() && self.password.is_none() {
                return Err(format!(
                    "the nats scope's serve is {addr}, which other machines can reach, and it has no token or password for them to present"
                ));
            }
        }
        match (&self.token, &self.user, &self.password) {
            (_, Some(_), None) | (_, None, Some(_)) => {
                return Err("the nats scope's user and password go together".into())
            }
            (Some(_), Some(_), _) => {
                return Err(
                    "the nats scope has a token and a user; a server takes one or the other".into(),
                )
            }
            _ => {}
        }
        if self.url.is_some() && self.publish.is_empty() && self.subscribe.is_empty() {
            return Err(
                "the nats scope lists no subjects, so every call would be refused; name them in publish and subscribe (\">\" is all of them)".into(),
            );
        }
        for (list, entries) in [("publish", &self.publish), ("subscribe", &self.subscribe)] {
            if let Some(bad) = entries.iter().find(|e| !subject::valid_filter(e)) {
                return Err(format!(
                    "the nats scope's {list} entry '{bad}' is not a subject"
                ));
            }
        }
        Ok(())
    }

    /// Where `serve` lets a server listen, if it lets one.
    pub fn listen(&self) -> Result<Option<SocketAddr>, String> {
        let addr = match &self.serve {
            None | Some(Serve::Default(false)) => return Ok(None),
            Some(Serve::Default(true)) => nats_server::DEFAULT_ADDR,
            Some(Serve::Addr(addr)) => addr,
        };
        addr.parse().map(Some).map_err(|_| {
            format!("the nats scope's serve '{addr}' is not true or an address, ip:port")
        })
    }

    /// The host and port `url` names. `None` without a `url`.
    pub fn server(&self) -> Result<Option<(String, u16)>, String> {
        let Some(url) = &self.url else {
            return Ok(None);
        };
        let bad = |why: &str| format!("the nats scope's url '{url}' {why}");
        let rest = match url.split_once("://") {
            Some(("nats", rest)) => rest,
            Some(("tls" | "wss" | "ws", _)) => {
                return Err(bad(
                    "asks for TLS or WebSocket, which are not built; it is nats://host[:port]",
                ))
            }
            _ => return Err(bad("is not nats://host[:port]")),
        };
        if rest.contains('@') {
            return Err(bad("carries a login; the secret goes in token or password"));
        }
        let (host, port) = match rest.rsplit_once(':') {
            // `[::1]` alone ends in `]`, so its last colon is not a port's.
            Some((h, p)) if !p.ends_with(']') => (
                h,
                p.parse()
                    .map_err(|_| bad("has a port that is not a number"))?,
            ),
            _ => (rest, DEFAULT_PORT),
        };
        let host = host.trim_start_matches('[').trim_end_matches(']');
        if host.is_empty() || host.contains(['/', '?', '#', ' ']) {
            return Err(bad("is not nats://host[:port]"));
        }
        if !loopback_name(host) {
            return Err(bad(
                "is off this machine, and this client has no TLS: the secret and every message would cross the network readable. It reaches loopback only",
            ));
        }
        Ok(Some((host.to_string(), port)))
    }

    /// Whether a program may publish to `subject`.
    pub fn may_publish(&self, subject: &str) -> bool {
        self.publish.iter().any(|f| subject::matches(f, subject))
    }

    /// Whether a program may subscribe to `filter`: some entry reaches
    /// everything it would.
    pub fn may_subscribe(&self, filter: &str) -> bool {
        self.subscribe.iter().any(|f| subject::covers(f, filter))
    }
}

fn loopback_name(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

pub struct NatsScopeType;

impl ScopeType for NatsScopeType {
    fn describe(&self) -> &str {
        "{url?, serve?, publish, subscribe, token? | user?, password?}: one NATS server on this machine, the subjects a program may use, and whether it may start the server"
    }

    fn validate(&self, scope: Option<&Scope>) -> Result<(), String> {
        NatsScope::parse(scope).map(|_| ())
    }
}

/// The connector. One table of connections and servers, each keyed by who
/// holds it, and the login a server is told and a served one asks for,
/// resolved when it was wired.
pub struct NatsConnector {
    auth: Auth,
    held: Handles<Held>,
    /// Owners whose vital connection they closed themselves, reported on
    /// the next [`Connector::ended`] with the ones that ended on their own.
    ended: Mutex<Vec<(Caller, String)>>,
}

impl NatsConnector {
    /// Judge `scope` and resolve its secret now, with `prompt` for a
    /// `{"prompt": ..}` value. `field` is the scope's place in the config,
    /// such as `plugins.nats.scope`, for a refusal to name.
    pub fn wired(
        scope: Option<&Scope>,
        field: &str,
        prompt: Prompter<'_>,
    ) -> Result<NatsConnector, String> {
        let parsed = NatsScope::parse(scope)?;
        let auth = match (&parsed.token, &parsed.user, &parsed.password) {
            (Some(token), _, _) => Auth::Token(token.resolve(&format!("{field}.token"), prompt)?),
            (None, Some(user), Some(password)) => Auth::User {
                user: user.clone(),
                pass: password.resolve(&format!("{field}.password"), prompt)?,
            },
            _ => Auth::None,
        };
        Ok(NatsConnector::with_auth(auth))
    }

    /// A connector holding an already-resolved login.
    pub fn with_auth(auth: Auth) -> NatsConnector {
        NatsConnector {
            auth,
            held: Handles::new("nats"),
            ended: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait::async_trait]
impl Connector for NatsConnector {
    fn scope_type(&self) -> Box<dyn ScopeType> {
        Box::new(NatsScopeType)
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
        let scope = NatsScope::parse(scope).map_err(CallError::new)?;
        let args = args.unwrap_or_else(|| rmpv::Value::Map(Vec::new()));
        match call {
            "nats/serve" => self.serve(caller, &scope, &args).await,
            "nats/connect" => self.connect(caller, &scope, &args).await,
            "nats/publish" => self.publish(caller, &scope, &args).await,
            "nats/subscribe" => self.subscribe(caller, &scope, &args).await,
            "nats/unsubscribe" => self.unsubscribe(caller, &args).await,
            "nats/request" => self.request(caller, &scope, &args).await,
            "nats/recv" => self.recv(caller, &args).await,
            "nats/close" => self.close(caller, &args),
            other => Err(CallError::new(format!(
                "'{other}' is not a nats call; the calls are {}",
                CALLS.join(", ")
            ))),
        }
    }

    fn release(&self, caller: &Caller) -> Vec<String> {
        self.held
            .release(*caller)
            .into_iter()
            .filter_map(|(_, h)| h.lost())
            .collect()
    }

    fn ended(&self) -> Vec<(Caller, String)> {
        let mut ended = std::mem::take(&mut *lock(&self.ended));
        for (owner, _, h) in self.held.take_where(|_, _, h| h.vital_and_over()) {
            ended.push((owner, format!("its vital {} ended{}", h.name(), h.why())));
        }
        ended
    }

    fn notices(&self) -> Vec<Notice> {
        let mut out = Vec::new();
        self.held.each(|owner, handle, h| {
            let Held::Conn(c) = h else { return };
            if let Some(queue) = c.became_ready() {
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
        self.held
            .drain_root()
            .into_iter()
            .filter_map(|(_, h)| h.lost())
            .collect()
    }
}

// depth: what the host holds behind a handle

/// What a handle is.
enum Held {
    /// A connection to a server: `connect`.
    Conn(Conn),
    /// A server this connector runs: `serve`.
    Server(Srv),
}

impl Held {
    /// What it is, for sentences.
    fn name(&self) -> String {
        match self {
            Held::Conn(c) => format!("nats connection to {}", c.server),
            Held::Server(s) => format!("nats server on {}", s.addr),
        }
    }

    fn vital(&self) -> bool {
        match self {
            Held::Conn(c) => c.vital,
            Held::Server(s) => s.vital,
        }
    }

    fn over(&self) -> bool {
        match self {
            Held::Conn(c) => c.client.closed().is_some(),
            Held::Server(s) => s.task.is_finished(),
        }
    }

    fn vital_and_over(&self) -> bool {
        self.vital() && self.over()
    }

    /// Why it ended, to follow "ended".
    fn why(&self) -> String {
        match self {
            Held::Conn(c) => format!(": {}", c.client.closed().unwrap_or_default()),
            Held::Server(_) => String::new(),
        }
    }

    /// What its owner going took with it, if it was still up.
    fn lost(self) -> Option<String> {
        let what = match &self {
            Held::Conn(_) => "closed",
            Held::Server(_) => "stopped",
        };
        (!self.over()).then(|| format!("a {}, {what}", self.name()))
    }
}

/// One server. Dropping it drops `stop`, which is the server's cue to
/// stop listening and close its clients' connections.
struct Srv {
    addr: SocketAddr,
    _stop: tokio::sync::oneshot::Sender<()>,
    /// The server's whole run; finished early only if accepting failed.
    task: tokio::task::JoinHandle<()>,
    vital: bool,
}

/// One connection, as its owner's handle sees it.
struct Conn {
    client: Client,
    /// Where every subscription of this connection delivers.
    into: mpsc::Sender<Message>,
    inbox: mpsc::Receiver<Message>,
    /// Reply subjects of messages handed to the owner and not yet answered.
    replies: VecDeque<String>,
    /// `host:port`, for sentences.
    server: String,
    vital: bool,
    wake: Option<String>,
    notified: bool,
    /// Whether `recv` has handed the owner the end.
    end_seen: bool,
}

impl Conn {
    fn became_ready(&mut self) -> Option<String> {
        let queue = self.wake.clone()?;
        if self.notified || self.end_seen {
            return None;
        }
        if self.inbox.is_empty() && self.client.closed().is_none() {
            return None;
        }
        self.notified = true;
        Some(queue)
    }
}

impl Drop for Conn {
    /// However a connection leaves the table, the server is told.
    fn drop(&mut self) {
        self.client.close();
    }
}

// depth: the calls

impl NatsConnector {
    async fn connect(&self, caller: Caller, scope: &NatsScope, args: &rmpv::Value) -> CallResult {
        let name = string_field(args, "name")?;
        if name.is_some_and(|n| n.is_empty() || n.len() > NAME_MAX) {
            return Err(CallError::new(format!(
                "args.name must be 1..={NAME_MAX} bytes"
            )));
        }
        let timeout = wait_field(args, "timeout_ms", CONNECT_MS)?;
        // A named server is resolved and must be loopback; the caller's
        // own is dialed where it listens.
        let (server, own) = match scope.server().map_err(CallError::new)? {
            Some((host, port)) => (format!("{host}:{port}"), None),
            None => {
                let addr = self.own_server(caller)?;
                (addr.to_string(), Some(addr))
            }
        };
        let options = Options {
            name: name.map(String::from),
            auth: self.auth.clone(),
            connect_timeout: timeout,
            ..Options::default()
        };
        let dialed = server.clone();
        let client = on_runtime(async move {
            let addr = match own {
                Some(addr) => addr,
                None => loopback_addr(&dialed).await?,
            };
            Client::connect(&addr.to_string(), options)
                .await
                .map_err(|e| format!("connect to {dialed}: {e}"))
        })
        .await?
        .map_err(CallError::new)?;
        let said = client.info().server_name.clone();
        let (into, inbox) = mpsc::channel(INBOX_MAX);
        let handle = self.held.insert(
            caller,
            Held::Conn(Conn {
                client,
                into,
                inbox,
                replies: VecDeque::new(),
                server,
                vital: field(args, "vital").and_then(|v| v.as_bool()) == Some(true),
                wake: wake_arg(args),
                notified: false,
                end_seen: false,
            }),
        );
        Ok(reply(vec![
            ("handle", handle.0.into()),
            ("server", said.into()),
        ]))
    }

    /// Start the server the scope's `serve` allows, as this caller's.
    async fn serve(&self, caller: Caller, scope: &NatsScope, args: &rmpv::Value) -> CallResult {
        let Some(addr) = scope.listen().map_err(CallError::new)? else {
            return Err(CallError::new(
                "this instance may not start a nats server: the scope has no serve",
            ));
        };
        let config = nats_server::Config {
            addr,
            name: "drt".into(),
            auth: self.auth.clone(),
            ..nats_server::Config::default()
        };
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let (addr, task) = on_runtime(async move {
            let server = nats_server::Server::bind(config)
                .await
                .map_err(|e| format!("listen on {addr}: {e}"))?;
            let addr = server.local_addr().map_err(|e| e.to_string())?;
            let task = tokio::spawn(async move {
                // Stopped by the sender being dropped, with its `Srv`.
                let _ = server
                    .serve_until(async {
                        let _ = stopped.await;
                    })
                    .await;
            });
            Ok::<_, String>((addr, task))
        })
        .await?
        .map_err(CallError::new)?;
        let handle = self.held.insert(
            caller,
            Held::Server(Srv {
                addr,
                _stop: stop,
                task,
                vital: field(args, "vital").and_then(|v| v.as_bool()) == Some(true),
            }),
        );
        Ok(reply(vec![
            ("handle", handle.0.into()),
            ("addr", addr.to_string().into()),
        ]))
    }

    /// The server `caller` started, for a scope that names none.
    fn own_server(&self, caller: Caller) -> Result<SocketAddr, CallError> {
        let mut found = None;
        self.held.each(|owner, _, h| {
            if let (true, Held::Server(s)) = (owner == caller, &*h) {
                found.get_or_insert(s.addr);
            }
        });
        // A server on every address is reached on this machine's own.
        found
            .map(|a: SocketAddr| match a.ip() {
                std::net::IpAddr::V4(ip) if ip.is_unspecified() => {
                    SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, a.port()))
                }
                std::net::IpAddr::V6(ip) if ip.is_unspecified() => {
                    SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, a.port()))
                }
                _ => a,
            })
            .ok_or_else(|| {
                CallError::new(
                    "the scope names no url and this instance has started no server; call nats/serve first",
                )
            })
    }

    async fn publish(&self, caller: Caller, scope: &NatsScope, args: &rmpv::Value) -> CallResult {
        let handle = handle_arg(args)?;
        let subject = required(args, "subject")?.to_string();
        let reply_to = string_field(args, "reply")?.map(String::from);
        let fields = headers_arg(args)?;
        let data = data_arg(args)?;
        let client = self.with(caller, handle, |c| {
            if scope.may_publish(&subject) {
                return Ok(c.client.clone());
            }
            // An answer to a message this owner was handed, once.
            match c.replies.iter().position(|r| *r == subject) {
                Some(i) => {
                    c.replies.remove(i);
                    Ok(c.client.clone())
                }
                None => Err(CallError::new(format!(
                    "'{subject}' is not a subject this instance may publish to (the scope's publish)"
                ))),
            }
        })?;
        on_runtime(async move {
            client
                .publish_with(&subject, reply_to.as_deref(), &fields, &data)
                .await
        })
        .await?
        .map_err(said)?;
        Ok(rmpv::Value::Nil)
    }

    async fn subscribe(&self, caller: Caller, scope: &NatsScope, args: &rmpv::Value) -> CallResult {
        let handle = handle_arg(args)?;
        let filter = required(args, "subject")?.to_string();
        let queue = string_field(args, "queue")?.map(String::from);
        if subject::valid_filter(&filter) && !scope.may_subscribe(&filter) {
            return Err(CallError::new(format!(
                "'{filter}' is not a subject this instance may subscribe to (the scope's subscribe)"
            )));
        }
        let (client, into) =
            self.with(caller, handle, |c| Ok((c.client.clone(), c.into.clone())))?;
        let sid =
            on_runtime(async move { client.subscribe_into(&filter, queue.as_deref(), into).await })
                .await?
                .map_err(said)?;
        Ok(reply(vec![("sid", sid.into())]))
    }

    async fn unsubscribe(&self, caller: Caller, args: &rmpv::Value) -> CallResult {
        let handle = handle_arg(args)?;
        let sid = field(args, "sid")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| CallError::new("args.sid must be a subscription's number"))?;
        let after = match field(args, "after") {
            None | Some(rmpv::Value::Nil) => None,
            Some(v) => Some(v.as_u64().filter(|n| *n > 0).ok_or_else(|| {
                CallError::new("args.after must be a whole number of messages, 1 or more")
            })?),
        };
        let client = self.with(caller, handle, |c| Ok(c.client.clone()))?;
        on_runtime(async move { client.unsubscribe(sid, after).await })
            .await?
            .map_err(said)?;
        Ok(rmpv::Value::Nil)
    }

    async fn request(&self, caller: Caller, scope: &NatsScope, args: &rmpv::Value) -> CallResult {
        let handle = handle_arg(args)?;
        let subject = required(args, "subject")?.to_string();
        let fields = headers_arg(args)?;
        let data = data_arg(args)?;
        let timeout = wait_field(args, "timeout_ms", REQUEST_MS)?;
        if !scope.may_publish(&subject) {
            return Err(CallError::new(format!(
                "'{subject}' is not a subject this instance may publish to (the scope's publish)"
            )));
        }
        let client = self.with(caller, handle, |c| Ok(c.client.clone()))?;
        let answer = on_runtime(async move {
            client
                .request(&subject, &fields, &data, timeout)
                .await
                .map_err(|e| match e {
                    nats_server::client::Error::Timeout => CallError::new(format!(
                        "no answer from '{subject}' in {} ms",
                        timeout.as_millis()
                    )),
                    nats_server::client::Error::NoResponders => {
                        CallError::new(format!("no one is subscribed to answer '{subject}'"))
                    }
                    other => said(other),
                })
        })
        .await??;
        Ok(reply(vec![
            ("subject", answer.subject.as_str().into()),
            ("data", text_or_bytes(&answer.payload)),
            ("headers", headers_value(&answer.headers)),
        ]))
    }

    async fn recv(&self, caller: Caller, args: &rmpv::Value) -> CallResult {
        let handle = handle_arg(args)?;
        let wait = field(args, "wait")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        // One look per poll, as `ws` and `xmpp` do: `None` leaves the call
        // pending for the next step.
        poll_fn(|_| {
            let looked = self.with(caller, handle, |c| {
                c.notified = false;
                let mut events = Vec::new();
                while let Ok(m) = c.inbox.try_recv() {
                    if let Some(r) = &m.reply {
                        if c.replies.len() >= REPLIES_MAX {
                            c.replies.pop_front();
                        }
                        c.replies.push_back(r.clone());
                    }
                    events.push(event(&m));
                }
                let closed = c.client.closed();
                if events.is_empty() && closed.is_none() && wait {
                    return Ok(None);
                }
                c.end_seen |= closed.is_some();
                Ok(Some(reply(vec![
                    ("events", rmpv::Value::Array(events)),
                    (
                        "closed",
                        closed.map(rmpv::Value::from).unwrap_or(rmpv::Value::Nil),
                    ),
                ])))
            });
            match looked {
                Ok(Some(answer)) => Poll::Ready(Ok(answer)),
                Ok(None) => Poll::Pending,
                Err(e) => Poll::Ready(Err(e)),
            }
        })
        .await
    }

    fn close(&self, caller: Caller, args: &rmpv::Value) -> CallResult {
        let handle = handle_arg(args)?;
        let h = self
            .held
            .remove(caller, handle)
            .map_err(|e| CallError::new(e.to_string()))?;
        if h.vital() {
            lock(&self.ended).push((
                caller,
                format!("its vital {} was closed by its owner", h.name()),
            ));
        }
        Ok(rmpv::Value::Nil)
    }

    /// One look at the caller's connection.
    fn with<T>(
        &self,
        caller: Caller,
        handle: HandleId,
        mut op: impl FnMut(&mut Conn) -> Result<T, CallError>,
    ) -> Result<T, CallError> {
        self.held
            .with(caller, handle, |h| match h {
                Held::Conn(c) => op(c),
                Held::Server(_) => Err(CallError::new(format!(
                    "handle {} is a server, which takes only nats/close",
                    handle.0
                ))),
            })
            .map_err(|no_such| CallError::new(no_such.to_string()))?
    }
}

/// A message, as a program sees it.
fn event(m: &Message) -> rmpv::Value {
    reply(vec![
        ("subject", m.subject.as_str().into()),
        ("sid", m.sid.into()),
        (
            "reply",
            m.reply
                .as_deref()
                .map(rmpv::Value::from)
                .unwrap_or(rmpv::Value::Nil),
        ),
        ("data", text_or_bytes(&m.payload)),
        ("headers", headers_value(&m.headers)),
    ])
}

/// Text where the payload is text, bytes where it is not. A guest reads
/// both as one string.
fn text_or_bytes(payload: &[u8]) -> rmpv::Value {
    match std::str::from_utf8(payload) {
        Ok(text) => text.into(),
        Err(_) => rmpv::Value::Binary(payload.to_vec()),
    }
}

/// Name to value, or nil for none. A name sent twice keeps its last value.
fn headers_value(fields: &[(String, String)]) -> rmpv::Value {
    if fields.is_empty() {
        return rmpv::Value::Nil;
    }
    let mut out: Vec<(rmpv::Value, rmpv::Value)> = Vec::new();
    for (name, value) in fields {
        out.retain(|(k, _)| k.as_str() != Some(name));
        out.push((name.as_str().into(), value.as_str().into()));
    }
    rmpv::Value::Map(out)
}

/// A client's refusal, in its words.
fn said(e: nats_server::client::Error) -> CallError {
    CallError::new(e.to_string())
}

// depth: the runtime and the dial

/// Runs `work` on the connector's own runtime and waits for it. `drt run`
/// drives calls with no reactor, and the client's timers and sockets need
/// one; a connection also outlives the call that opened it.
async fn on_runtime<T: Send + 'static>(
    work: impl Future<Output = T> + Send + 'static,
) -> Result<T, CallError> {
    own_runtime()
        .spawn(work)
        .await
        .map_err(|e| CallError::new(format!("the nats connector's task ended: {e}")))
}

fn own_runtime() -> &'static tokio::runtime::Runtime {
    static RT: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("drt-nats")
            .enable_all()
            .build()
            .expect("a tokio runtime for the nats connector")
    })
}

/// A loopback address `server` resolves to. The scope already refused a
/// name that is not this machine's; this refuses one that resolves
/// elsewhere anyway.
async fn loopback_addr(server: &str) -> Result<SocketAddr, String> {
    let mut addrs = tokio::net::lookup_host(server)
        .await
        .map_err(|e| format!("resolve {server}: {e}"))?;
    addrs.find(|a| a.ip().is_loopback()).ok_or_else(|| {
        format!("'{server}' does not resolve to loopback, and this client goes nowhere else")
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

fn handle_arg(args: &rmpv::Value) -> Result<HandleId, CallError> {
    field(args, "handle")
        .and_then(|v| v.as_u64())
        .map(HandleId)
        .ok_or_else(|| CallError::new("args.handle must be a handle number"))
}

fn wait_field(args: &rmpv::Value, name: &str, default: u64) -> Result<Duration, CallError> {
    let ms = match field(args, name) {
        None | Some(rmpv::Value::Nil) => default,
        Some(v) => v
            .as_u64()
            .filter(|ms| (1..=WAIT_MS_MAX).contains(ms))
            .ok_or_else(|| {
                CallError::new(format!(
                    "args.{name} must be a whole number of ms, 1..={WAIT_MS_MAX}"
                ))
            })?,
    };
    Ok(Duration::from_millis(ms))
}

fn required<'a>(args: &'a rmpv::Value, name: &str) -> Result<&'a str, CallError> {
    string_field(args, name)?.ok_or_else(|| CallError::new(format!("args.{name} must be a string")))
}

/// `args.data`: a string of text or bytes. None is an empty message.
fn data_arg(args: &rmpv::Value) -> Result<Vec<u8>, CallError> {
    match field(args, "data") {
        None | Some(rmpv::Value::Nil) => Ok(Vec::new()),
        Some(rmpv::Value::String(s)) => Ok(s.as_bytes().to_vec()),
        Some(rmpv::Value::Binary(b)) => Ok(b.clone()),
        Some(_) => Err(CallError::new("args.data must be a string")),
    }
}

/// `args.headers`: a table of name to value.
fn headers_arg(args: &rmpv::Value) -> Result<Vec<(String, String)>, CallError> {
    let bad = || CallError::new("args.headers must be a table of name to value, both strings");
    match field(args, "headers") {
        None | Some(rmpv::Value::Nil) => Ok(Vec::new()),
        Some(rmpv::Value::Map(entries)) => {
            let mut fields = entries
                .iter()
                .map(|(k, v)| Some((k.as_str()?.to_string(), v.as_str()?.to_string())))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(bad)?;
            // A table has no order; the wire gets one that does not change.
            fields.sort();
            Ok(fields)
        }
        Some(_) => Err(bad()),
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

fn reply(entries: Vec<(&str, rmpv::Value)>) -> rmpv::Value {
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

    fn scope(json: &str) -> Result<NatsScope, String> {
        let value: serde_json::Value = serde_json::from_str(json).unwrap();
        let value: rmpv::Value = rmpv::ext::to_value(value).unwrap();
        NatsScope::parse(Some(&Scope(value)))
    }

    #[test]
    fn a_scope_is_one_loopback_server_and_some_subjects() {
        let ok = scope(r#"{"url":"nats://localhost","publish":["a.>"],"token":"t"}"#).unwrap();
        assert_eq!(
            ok.server().unwrap().unwrap(),
            ("localhost".into(), DEFAULT_PORT)
        );
        let ok = scope(r#"{"url":"nats://127.0.0.1:4333","subscribe":[">"]}"#).unwrap();
        assert_eq!(ok.server().unwrap().unwrap(), ("127.0.0.1".into(), 4333));
        let ok = scope(r#"{"url":"nats://[::1]:4333","subscribe":[">"]}"#).unwrap();
        assert_eq!(ok.server().unwrap().unwrap(), ("::1".into(), 4333));
        let ok = scope(r#"{"url":"nats://[::1]","subscribe":[">"]}"#).unwrap();
        assert_eq!(ok.server().unwrap().unwrap(), ("::1".into(), DEFAULT_PORT));
        for bad in [
            r#"{}"#,
            r#"{"publish":[">"]}"#,
            r#"{"serve":false,"publish":[">"]}"#,
            r#"{"serve":"localhost:4222"}"#,
            r#"{"serve":"0.0.0.0:4222"}"#,
            r#"{"url":"nats://localhost"}"#,
            r#"{"url":"nats://localhost","publish":[]}"#,
            r#"{"url":"nats://example.com","publish":[">"]}"#,
            r#"{"url":"nats://10.0.0.1:4222","publish":[">"]}"#,
            r#"{"url":"tls://localhost","publish":[">"]}"#,
            r#"{"url":"localhost:4222","publish":[">"]}"#,
            r#"{"url":"nats://u:p@localhost","publish":[">"]}"#,
            r#"{"url":"nats://localhost:port","publish":[">"]}"#,
            r#"{"url":"nats://localhost","publish":["a..b"]}"#,
            r#"{"url":"nats://localhost","subscribe":["a.>.b"]}"#,
            r#"{"url":"nats://localhost","publish":[">"],"user":"u"}"#,
            r#"{"url":"nats://localhost","publish":[">"],"password":"p"}"#,
            r#"{"url":"nats://localhost","publish":[">"],"token":"t","user":"u","password":"p"}"#,
            r#"{"url":"nats://localhost","publish":[">"],"extra":1}"#,
        ] {
            assert!(scope(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn serve_is_off_unless_the_scope_says_where() {
        let listen = |json: &str| scope(json).unwrap().listen().unwrap();
        assert_eq!(
            listen(r#"{"url":"nats://localhost","publish":[">"]}"#),
            None
        );
        assert_eq!(
            listen(r#"{"serve":true}"#),
            Some("127.0.0.1:4222".parse().unwrap())
        );
        assert_eq!(
            listen(r#"{"serve":"127.0.0.1:0","publish":["a"]}"#),
            Some("127.0.0.1:0".parse().unwrap())
        );
        assert_eq!(
            listen(r#"{"serve":"0.0.0.0:4222","token":"t"}"#),
            Some("0.0.0.0:4222".parse().unwrap())
        );
    }

    #[test]
    fn subjects_are_judged_with_natss_own_wildcards() {
        let s = scope(
            r#"{"url":"nats://localhost","publish":["orders.*","log"],"subscribe":["orders.>"]}"#,
        )
        .unwrap();
        assert!(s.may_publish("orders.new"));
        assert!(s.may_publish("log"));
        assert!(!s.may_publish("orders.eu.new"));
        assert!(!s.may_publish("users.new"));
        assert!(s.may_subscribe("orders.new"));
        assert!(s.may_subscribe("orders.*.eu"));
        assert!(s.may_subscribe("orders.>"));
        assert!(!s.may_subscribe(">"), "wider than what was listed");
        assert!(!s.may_subscribe("orders"));
        assert!(!s.may_subscribe("log"));
    }
}
