//! The `sshtunnel` family, as a plugin: a public HTTPS address for a port
//! on this machine, from a service that gives one to anybody who connects
//! over SSH. Pinggy and localhost.run do, with no account. Opened when
//! asked for and closed when asked to, by a process of its own that
//! carries its own SSH client. Native only, as every plugin is.
//!
//! ## surface block
//!
//! - Entry points: [`run`], the whole `main` of the plugin, and [`wire`],
//!   the connector for a scope. The calls, which is [`CALLS`]:
//!
//! ```text
//! sshtunnel/open   {service, port} -> {id, url, service}
//! sshtunnel/status {id}            -> {id, url, service, port, up, streams}
//! sshtunnel/close  {id}            -> true
//! sshtunnel/list   {}              -> [{id, url, service, port, up}, ...]
//! ```
//!
//! - Configurable values: [`OPEN_TIMEOUT`], how long `open` waits for an
//!   address; [`KEEPALIVE`] and [`KEEPALIVE_MAX`], how soon a dead
//!   connection is noticed; [`MAX_OPEN_DEFAULT`], tunnels open at once when
//!   the scope names no `max_open`.
//! - Fan-out: [`CALLS`], call name to function; [`SERVICES`], one entry per
//!   service.
//!
//! ## The scope is which ports may be published, and by whom
//!
//! ```text
//! {"ports": [8080], "services": ["pinggy"], "max_open": 4,
//!  "host_keys": {"pinggy": ["SHA256:..."]}}
//! ```
//!
//! `ports` is required, for the reason `plugins/cloudflare` gives: a tunnel
//! publishes `127.0.0.1:<port>` to anyone who has the URL. `services` left
//! out allows every one in [`SERVICES`]. `host_keys` replaces the keys a
//! service is known by, for when it changes them.
//!
//! ## What a tunnel is
//!
//! - **The service carries every byte, and reads it.** TLS ends there.
//! - **The host key is pinned.** A server that shows another one is refused,
//!   so nobody on the way can pose as the service. Neither service
//!   publishes its keys: the ones here are what their servers showed when
//!   this was written.
//! - **A chunked request arrives with a length instead** (`request.rs`),
//!   because drt's listener takes no other and Pinggy makes them.
//! - **The URL is the only key**, and Pinggy's has this machine's public
//!   IP address in it.
//! - **It ends.** Pinggy closes a free tunnel after 60 minutes. `status`
//!   then says `up: false`; nothing reopens it.
//! - **The address can change.** localhost.run gives a connected tunnel a
//!   new one now and then. `status` has the current one.
//! - A tunnel lives until `close`, or until this process ends.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use drt_caps::{Scope, ScopeType};
use drt_connector::{CallError, CallResult, Connector};
use drt_plugin::plugin::About;
use russh::client::{self, ChannelOpenHandle, Handle, Msg, Session};
use russh::keys::ssh_key::{Algorithm, HashAlg, PrivateKey};
use russh::keys::{PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh::{Channel, ChannelMsg, Disconnect};
use tokio::io::AsyncWriteExt;
use tokio::sync::watch;

mod request;

/// What the plugin says about itself: it takes a scope and says nothing
/// unprompted.
pub const ABOUT: About = About {
    family: "sshtunnel",
    takes_scope: true,
    pushes: false,
};

/// How long `open` waits for the service to print an address. Under the
/// plugin channel's 30 s call deadline.
pub const OPEN_TIMEOUT: Duration = Duration::from_secs(20);
/// How often a quiet connection is asked whether it is there, and how many
/// unanswered asks end it.
pub const KEEPALIVE: Duration = Duration::from_secs(10);
pub const KEEPALIVE_MAX: usize = 3;
/// Tunnels open at once, when the scope does not say.
pub const MAX_OPEN_DEFAULT: usize = 4;

/// A service that gives an address to whoever forwards a port to it.
#[derive(Debug, Clone, Copy)]
pub struct Service {
    pub name: &'static str,
    host: &'static str,
    port: u16,
    user: &'static str,
    /// The address and port it is asked to forward, which say what kind of
    /// tunnel it is and not where it listens.
    forward: (&'static str, u32),
    /// Its host keys, as `ssh-keygen -l` shows them.
    keys: &'static [&'static str],
    /// The domain its addresses are under. Other URLs it prints are help.
    domain: &'static str,
}

/// Every service `open` knows by name.
pub const SERVICES: &[Service] = &[
    Service {
        name: "pinggy",
        host: "free.pinggy.io",
        port: 443,
        user: "http",
        forward: ("localhost", 0),
        keys: &["SHA256:nFd5rfJMGuZXvfeRzJ/BtT3TfksAxTWMajcrHRcI7AM"],
        domain: "pinggy-free.link",
    },
    Service {
        name: "localhost.run",
        host: "localhost.run",
        port: 22,
        user: "nokey",
        forward: ("localhost", 80),
        keys: &[
            "SHA256:pG6qrBxubYfWa1Zadu/V0NUgjEDiBds/7e2xzte/QNM",
            "SHA256:FV8IMJ4IYjYUTnd6on7PqbRjaZf4c1EhhEBgeUdE94I",
        ],
        domain: "lhr.life",
    },
];

type Call = fn(&SshTunnelConnector, Option<&rmpv::Value>) -> CallResult;

/// Every call the family answers.
const CALLS: &[(&str, Call)] = &[
    ("sshtunnel/open", open),
    ("sshtunnel/status", status),
    ("sshtunnel/close", close),
    ("sshtunnel/list", list),
];

/// Be the plugin: print the manifest when asked to, and otherwise serve.
pub fn run() -> std::io::Result<()> {
    drt_plugin::served::run(&ABOUT, wire)
}

/// The connector for a scope, or why that scope will not do.
pub fn wire(scope: Option<&Scope>) -> Result<Arc<dyn Connector>, String> {
    let allowed = Allowed::parse(scope)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("sshtunnel")
        .enable_all()
        .build()
        .map_err(|e| format!("the sshtunnel plugin could not start its runtime: {e}"))?;
    Ok(Arc::new(SshTunnelConnector {
        allowed,
        runtime,
        tunnels: Mutex::default(),
        next: AtomicU64::new(1),
    }))
}

pub struct SshTunnelConnector {
    allowed: Allowed,
    /// Each tunnel's connection runs here after `open` has answered.
    runtime: tokio::runtime::Runtime,
    tunnels: Mutex<Tunnels>,
    next: AtomicU64,
}

#[derive(Default)]
struct Tunnels {
    open: BTreeMap<String, Tunnel>,
    /// `open` calls still waiting, which count against `max_open` so that
    /// calls made together cannot pass it together.
    opening: usize,
}

#[async_trait::async_trait]
impl Connector for SshTunnelConnector {
    fn scope_type(&self) -> Box<dyn ScopeType> {
        Box::new(Ports)
    }

    async fn call(
        &self,
        call: &str,
        args: Option<rmpv::Value>,
        _scope: Option<&Scope>,
    ) -> CallResult {
        match CALLS.iter().find(|(name, _)| *name == call) {
            Some((_, answer)) => answer(self, args.as_ref()),
            None => Err(CallError::new(format!(
                "the sshtunnel plugin has no call '{call}'"
            ))),
        }
    }

    /// The host is done with this process: hang up on every service.
    fn finish(&self) -> Vec<String> {
        let open = std::mem::take(&mut lock(&self.tunnels).open);
        self.runtime.block_on(async {
            for tunnel in open.into_values() {
                tunnel.close().await;
            }
        });
        Vec::new()
    }
}

// depth: the calls

// Each call runs on a thread of its own (`drt_plugin::served`), outside any
// runtime, so waiting on the tunnels' runtime here blocks only this call.

fn open(c: &SshTunnelConnector, args: Option<&rmpv::Value>) -> CallResult {
    const CALL: &str = "sshtunnel/open";
    let port = field(args, "port")
        .and_then(port_number)
        .ok_or_else(|| CallError::new(format!("{CALL}: args.port must be a port number")))?;
    let name = field(args, "service")
        .and_then(rmpv::Value::as_str)
        .unwrap_or_default();
    let service = SERVICES
        .iter()
        .find(|s| s.name == name)
        .ok_or_else(|| CallError::new(format!("{CALL}: args.service must be {}", names())))?;
    if !c.allowed.ports.contains(&port) {
        return Err(CallError::new(format!(
            "{CALL}: port {port} is not in this plugin's scope (ports: {:?})",
            c.allowed.ports
        )));
    }
    if !c.allowed.services.contains(&service.name) {
        return Err(CallError::new(format!(
            "{CALL}: {name} is not in this plugin's scope (services: {:?})",
            c.allowed.services
        )));
    }
    {
        let mut tunnels = lock(&c.tunnels);
        if tunnels.open.len() + tunnels.opening >= c.allowed.max_open {
            return Err(CallError::new(format!(
                "{CALL}: {} tunnels are open, the most this scope allows; close one first",
                c.allowed.max_open
            )));
        }
        tunnels.opening += 1;
    }
    let started = c
        .runtime
        .block_on(Tunnel::start(*service, port, c.allowed.keys(service)));
    let mut tunnels = lock(&c.tunnels);
    tunnels.opening -= 1;
    let tunnel = started
        .map_err(|e| CallError::new(format!("{CALL}: {name} did not open a tunnel: {e}")))?;
    let id = format!("ssh-{}", c.next.fetch_add(1, Ordering::Relaxed));
    let answer = map(vec![
        ("id", id.clone().into()),
        ("url", tunnel.url().into()),
        ("service", name.into()),
    ]);
    tunnels.open.insert(id, tunnel);
    Ok(answer)
}

fn status(c: &SshTunnelConnector, args: Option<&rmpv::Value>) -> CallResult {
    let id = id(args, "sshtunnel/status")?;
    let tunnels = lock(&c.tunnels);
    let tunnel = tunnels
        .open
        .get(&id)
        .ok_or_else(|| CallError::new(format!("sshtunnel/status: no tunnel '{id}' is open")))?;
    let mut said = tunnel.describe(&id);
    said.push(("streams", tunnel.streams.load(Ordering::Relaxed).into()));
    Ok(map(said))
}

fn close(c: &SshTunnelConnector, args: Option<&rmpv::Value>) -> CallResult {
    let id = id(args, "sshtunnel/close")?;
    let tunnel = lock(&c.tunnels)
        .open
        .remove(&id)
        .ok_or_else(|| CallError::new(format!("sshtunnel/close: no tunnel '{id}' is open")))?;
    c.runtime.block_on(tunnel.close());
    Ok(true.into())
}

fn list(c: &SshTunnelConnector, _args: Option<&rmpv::Value>) -> CallResult {
    let tunnels = lock(&c.tunnels);
    Ok(rmpv::Value::Array(
        tunnels
            .open
            .iter()
            .map(|(id, tunnel)| map(tunnel.describe(id)))
            .collect(),
    ))
}

fn id(args: Option<&rmpv::Value>, call: &str) -> Result<String, CallError> {
    field(args, "id")
        .and_then(rmpv::Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| CallError::new(format!("{call}: args.id must be a string")))
}

fn field<'a>(args: Option<&'a rmpv::Value>, key: &str) -> Option<&'a rmpv::Value> {
    match args? {
        rmpv::Value::Map(entries) => entries
            .iter()
            .find(|(k, _)| k.as_str() == Some(key))
            .map(|(_, v)| v),
        _ => None,
    }
}

fn port_number(v: &rmpv::Value) -> Option<u16> {
    v.as_u64()
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p > 0)
}

fn names() -> String {
    let names: Vec<_> = SERVICES.iter().map(|s| format!("'{}'", s.name)).collect();
    names.join(" or ")
}

fn map(entries: Vec<(&str, rmpv::Value)>) -> rmpv::Value {
    rmpv::Value::Map(entries.into_iter().map(|(k, v)| (k.into(), v)).collect())
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// depth: one tunnel

struct Tunnel {
    service: Service,
    port: u16,
    connection: Handle<Forwarder>,
    /// What the service has printed: the address, and the last line that
    /// had none, which is where a refusal says why.
    printed: watch::Receiver<Printed>,
    streams: Arc<AtomicU64>,
}

#[derive(Default)]
struct Printed {
    url: Option<String>,
    last: String,
}

impl Tunnel {
    async fn start(service: Service, port: u16, keys: Vec<String>) -> Result<Tunnel, String> {
        tokio::time::timeout(OPEN_TIMEOUT, Tunnel::connect(service, port, keys))
            .await
            .unwrap_or_else(|_| {
                Err(format!(
                    "no address after {} seconds",
                    OPEN_TIMEOUT.as_secs()
                ))
            })
    }

    async fn connect(service: Service, port: u16, keys: Vec<String>) -> Result<Tunnel, String> {
        let failed = |what: &'static str| move |e: russh::Error| format!("{what}: {e}");
        let config = Arc::new(client::Config {
            keepalive_interval: Some(KEEPALIVE),
            keepalive_max: KEEPALIVE_MAX,
            nodelay: true,
            ..Default::default()
        });
        let streams = Arc::new(AtomicU64::new(0));
        let refused = Arc::new(Mutex::new(None));
        let forwarder = Forwarder {
            port,
            streams: streams.clone(),
            keys,
            refused: refused.clone(),
        };
        let mut connection = client::connect(config, (service.host, service.port), forwarder)
            .await
            .map_err(|e| match lock(&refused).take() {
                Some(key) => format!(
                    "{} showed a host key that is not its own: {key}",
                    service.host
                ),
                None => format!("connecting: {e}"),
            })?;
        // Both services let anybody in. One of them may still want to be
        // shown a key, so it is shown one made for this connection.
        let mut let_in = connection
            .authenticate_none(service.user)
            .await
            .map_err(failed("signing in"))?
            .success();
        if !let_in {
            let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)
                .map_err(|e| format!("making a key: {e}"))?;
            let_in = connection
                .authenticate_publickey(
                    service.user,
                    PrivateKeyWithHashAlg::new(Arc::new(key), None),
                )
                .await
                .map_err(failed("signing in"))?
                .success();
        }
        if !let_in {
            return Err("it refused the sign-in".into());
        }
        let (address, number) = service.forward;
        connection
            .tcpip_forward(address, number)
            .await
            .map_err(failed("asking for the forward"))?;
        let session = connection
            .channel_open_session()
            .await
            .map_err(failed("opening a session"))?;
        session
            .request_shell(true)
            .await
            .map_err(failed("opening a session"))?;
        let (tell, mut printed) = watch::channel(Printed::default());
        tokio::spawn(read(session, service.domain, tell));
        if printed.wait_for(|p| p.url.is_some()).await.is_err() {
            let last = printed.borrow().last.clone();
            return Err(format!("it hung up with no address, saying '{last}'"));
        }
        Ok(Tunnel {
            service,
            port,
            connection,
            printed,
            streams,
        })
    }

    fn url(&self) -> String {
        self.printed.borrow().url.clone().unwrap_or_default()
    }

    /// Whether the service still has the connection and its session.
    fn up(&self) -> bool {
        !self.connection.is_closed() && self.printed.has_changed().is_ok()
    }

    fn describe(&self, id: &str) -> Vec<(&'static str, rmpv::Value)> {
        vec![
            ("id", id.into()),
            ("url", self.url().into()),
            ("service", self.service.name.into()),
            ("port", u64::from(self.port).into()),
            ("up", self.up().into()),
        ]
    }

    async fn close(self) {
        let _ = self
            .connection
            .disconnect(Disconnect::ByApplication, "", "en")
            .await;
    }
}

/// Follows what the service prints until its session ends. Dropping `tell`
/// is what says that it did.
async fn read(mut session: Channel<Msg>, domain: &str, tell: watch::Sender<Printed>) {
    const LINE_MAX: usize = 4096;
    let mut line = Vec::new();
    while let Some(message) = session.wait().await {
        let data = match message {
            ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => data,
            ChannelMsg::Close => break,
            _ => continue,
        };
        for &byte in data.iter() {
            if byte != b'\n' && byte != b'\r' {
                if line.len() < LINE_MAX {
                    line.push(byte);
                }
                continue;
            }
            let text = String::from_utf8_lossy(&line).trim().to_string();
            line.clear();
            if let Some(url) = address(&text, domain) {
                tell.send_modify(|p| p.url = Some(url));
            } else if text.bytes().any(|b| b.is_ascii_alphabetic()) && !text.contains('\u{1b}') {
                tell.send_modify(|p| p.last = text.chars().take(200).collect());
            }
        }
    }
}

/// The first `https://` origin in `text` that is under `domain`.
fn address(text: &str, domain: &str) -> Option<String> {
    text.split("https://").skip(1).find_map(|rest| {
        let host: &str = rest
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '-'))
            .next()?;
        let host = host.trim_end_matches('.');
        let name = host.strip_suffix(domain)?.strip_suffix('.')?;
        (!name.is_empty()).then(|| format!("https://{host}"))
    })
}

/// The far side of every connection the service hands over: a connection
/// to the port on this machine.
struct Forwarder {
    port: u16,
    streams: Arc<AtomicU64>,
    keys: Vec<String>,
    /// The host key that was refused, for the error to name.
    refused: Arc<Mutex<Option<String>>>,
}

impl client::Handler for Forwarder {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let shown = match key {
            PublicKeyOrCertificate::PublicKey { key, .. } => {
                key.fingerprint(HashAlg::Sha256).to_string()
            }
            _ => "a certificate".into(),
        };
        let known = self.keys.contains(&shown);
        if !known {
            *lock(&self.refused) = Some(shown);
        }
        Ok(known)
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<Msg>,
        _connected_address: &str,
        _connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        self.streams.fetch_add(1, Ordering::Relaxed);
        let port = self.port;
        // Dropping the channel, when the port refuses, closes it.
        tokio::spawn(async move {
            let Ok(mut local) = tokio::net::TcpStream::connect(("127.0.0.1", port)).await else {
                return;
            };
            let mut public = channel.into_stream();
            let Ok(request) = request::first(&mut public).await else {
                return;
            };
            if local.write_all(&request).await.is_ok() {
                let _ = tokio::io::copy_bidirectional(&mut public, &mut local).await;
            }
        });
        Ok(())
    }
}

// depth: the scope

struct Ports;

impl ScopeType for Ports {
    fn describe(&self) -> &str {
        "the ports a tunnel may publish, and the services that may: \
         {ports: [port, ...], services?: [name, ...], max_open?, \
         host_keys?: {name: [fingerprint, ...]}}"
    }
    fn validate(&self, scope: Option<&Scope>) -> Result<(), String> {
        Allowed::parse(scope).map(|_| ())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Allowed {
    ports: Vec<u16>,
    services: Vec<&'static str>,
    max_open: usize,
    host_keys: BTreeMap<&'static str, Vec<String>>,
}

impl Allowed {
    fn keys(&self, service: &Service) -> Vec<String> {
        self.host_keys
            .get(service.name)
            .cloned()
            .unwrap_or_else(|| service.keys.iter().map(|k| k.to_string()).collect())
    }

    fn parse(scope: Option<&Scope>) -> Result<Allowed, String> {
        const SHAPE: &str = "the sshtunnel plugin's scope is {ports: [port, ...], \
                             services?: [name, ...], max_open?, \
                             host_keys?: {name: [fingerprint, ...]}}: the local ports a tunnel may \
                             publish, and the services that may";
        let Some(Scope(rmpv::Value::Map(entries))) = scope else {
            return Err(SHAPE.into());
        };
        let mut allowed = Allowed {
            ports: Vec::new(),
            services: SERVICES.iter().map(|s| s.name).collect(),
            max_open: MAX_OPEN_DEFAULT,
            host_keys: BTreeMap::new(),
        };
        let service = |v: &rmpv::Value| {
            SERVICES
                .iter()
                .map(|s| s.name)
                .find(|n| v.as_str() == Some(n))
                .ok_or_else(|| format!("{v} is not {}", names()))
        };
        let list = |key: &str, e: Option<String>| {
            let e = e.unwrap_or_else(|| "it is not a list with something in it".into());
            format!("{SHAPE}; `{key}`: {e}")
        };
        for (key, value) in entries {
            match key.as_str() {
                Some("ports") => {
                    allowed.ports = list_of(value, |p| {
                        port_number(p).ok_or_else(|| format!("{p} is not a port"))
                    })
                    .map_err(|e| list("ports", e))?;
                }
                Some("services") => {
                    allowed.services = list_of(value, service).map_err(|e| list("services", e))?;
                }
                Some("host_keys") => {
                    let entries = value
                        .as_map()
                        .ok_or_else(|| list("host_keys", Some("it is not a map".into())))?;
                    for (name, keys) in entries {
                        let name = service(name).map_err(|e| list("host_keys", Some(e)))?;
                        let keys = list_of(keys, |k| {
                            k.as_str()
                                .filter(|k| k.starts_with("SHA256:"))
                                .map(str::to_string)
                                .ok_or_else(|| format!("{k} is not a SHA256: fingerprint"))
                        })
                        .map_err(|e| list("host_keys", e))?;
                        allowed.host_keys.insert(name, keys);
                    }
                }
                Some("max_open") => {
                    allowed.max_open = value
                        .as_u64()
                        .and_then(|n| usize::try_from(n).ok())
                        .filter(|n| *n > 0)
                        .ok_or_else(|| format!("{SHAPE}; `max_open` is not a positive count"))?;
                }
                other => {
                    return Err(format!(
                        "{SHAPE}; `{}` is not one of its keys",
                        other.unwrap_or("?")
                    ))
                }
            }
        }
        if allowed.ports.is_empty() {
            return Err(format!("{SHAPE}; `ports` is missing"));
        }
        Ok(allowed)
    }
}

/// A list with something in it, each entry read by `each`. The error is
/// `each`'s, or none when `value` is no such list.
fn list_of<T>(
    value: &rmpv::Value,
    each: impl Fn(&rmpv::Value) -> Result<T, String>,
) -> Result<Vec<T>, Option<String>> {
    match value.as_array() {
        Some(list) if !list.is_empty() => list.iter().map(|v| each(v).map_err(Some)).collect(),
        _ => Err(None),
    }
}

#[cfg(test)]
mod tests;
