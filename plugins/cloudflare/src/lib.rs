//! The `cloudflare` family, as a plugin: a Cloudflare quick tunnel
//! (`https://<words>.trycloudflare.com`) to a port on this machine, opened
//! when asked for and closed when asked to, by `cloudflare-quick-tunnel`
//! in a process of its own. Native only, as every plugin is.
//!
//! ## surface block
//!
//! - Entry points: [`run`], the whole `main` of the plugin, and [`wire`],
//!   the connector for a scope. The calls, which is [`CALLS`]:
//!
//! ```text
//! cloudflare/open   {port}  -> {id, url, location}
//! cloudflare/status {id}    -> {id, url, location, port, streams, bytes_in, bytes_out, reconnects}
//! cloudflare/close  {id}    -> true
//! cloudflare/list   {}      -> [{id, url, location, port}, ...]
//! ```
//!
//! - Configurable values: [`OPEN_TIMEOUT`], how long `open` waits for the
//!   edge; [`CLOSE_GRACE`], how long `close` lets streams drain;
//!   [`MAX_OPEN_DEFAULT`], tunnels open at once when the scope names no
//!   `max_open`; [`HA_CONNECTIONS`].
//! - Fan-out: [`CALLS`], call name to function.
//!
//! ## The scope is which ports may be published
//!
//! ```text
//! {"ports": [8080], "max_open": 4}
//! ```
//!
//! `ports` is required and is the deployment's to state, never a
//! program's: a quick tunnel publishes `127.0.0.1:<port>` to anyone who
//! has the URL, with no sign-in in front of it. `open` refuses any other
//! port. `max_open` bounds how many tunnels this process holds at once.
//!
//! ## What a tunnel is
//!
//! - **HTTP only.** The edge carries HTTP/1.1 requests and WebSocket
//!   upgrades to the port. Something that speaks raw TCP (SSH, RDP) needs
//!   an HTTP or WebSocket front on that port, such as `drt`'s `bridge`.
//! - **Cloudflare carries every byte.** This is a relay by Cloudflare,
//!   asked for by name; nothing in `drt` opens one by default.
//! - **The URL is the only key.** Quick tunnels are anonymous: whoever
//!   learns the URL reaches the port until the tunnel is closed.
//! - **It warms up.** A new hostname can answer 530 for a minute or so
//!   while Cloudflare's routing learns it.
//! - **A lost tunnel is not reported.** `cloudflare-quick-tunnel`
//!   reconnects, and after ten failures in a row stops without saying so
//!   on its handle, so `status` still answers for a tunnel that is gone.
//! - A tunnel lives until `close`, or until this process ends (the node
//!   that wired it goes, or `drt` exits).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cloudflare_quick_tunnel::{QuickTunnelHandle, QuickTunnelManager};
use drt_caps::{Scope, ScopeType};
use drt_connector::{CallError, CallResult, Connector};
use drt_plugin::plugin::About;

/// What the plugin says about itself: it takes a scope and says nothing
/// unprompted.
pub const ABOUT: About = About {
    family: "cloudflare",
    takes_scope: true,
    pushes: false,
};

/// How long `open` waits for a hostname and a registered connection. Under
/// the plugin channel's 30 s call deadline, and under a signalling
/// server's 30 s hold, so a caller waiting on a park hears why.
pub const OPEN_TIMEOUT: Duration = Duration::from_secs(20);
/// How long `close` lets requests in flight finish.
pub const CLOSE_GRACE: Duration = Duration::from_secs(5);
/// Tunnels open at once, when the scope does not say.
pub const MAX_OPEN_DEFAULT: usize = 4;
/// QUIC connections each tunnel keeps to the edge: two, so one edge
/// location dropping does not drop the tunnel.
pub const HA_CONNECTIONS: u8 = 2;

type Call = fn(&CloudflareConnector, Option<&rmpv::Value>) -> CallResult;

/// Every call the family answers.
const CALLS: &[(&str, Call)] = &[
    ("cloudflare/open", open),
    ("cloudflare/status", status),
    ("cloudflare/close", close),
    ("cloudflare/list", list),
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
        .thread_name("cloudflare")
        .enable_all()
        .build()
        .map_err(|e| format!("the cloudflare plugin could not start its runtime: {e}"))?;
    Ok(Arc::new(CloudflareConnector {
        allowed,
        runtime,
        tunnels: Mutex::default(),
        next: AtomicU64::new(1),
    }))
}

pub struct CloudflareConnector {
    allowed: Allowed,
    /// Each tunnel's reactors run here after `open` has answered.
    runtime: tokio::runtime::Runtime,
    tunnels: Mutex<Tunnels>,
    next: AtomicU64,
}

#[derive(Default)]
struct Tunnels {
    open: BTreeMap<String, Open>,
    /// `open` calls waiting on the edge, which count against `max_open`
    /// so that calls made together cannot pass it together.
    opening: usize,
}

struct Open {
    port: u16,
    handle: QuickTunnelHandle,
}

#[async_trait::async_trait]
impl Connector for CloudflareConnector {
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
                "the cloudflare plugin has no call '{call}'"
            ))),
        }
    }

    /// The host is done with this process: unregister every tunnel, so the
    /// edge stops answering for it now and not when it notices.
    fn finish(&self) -> Vec<String> {
        let open = std::mem::take(&mut lock(&self.tunnels).open);
        self.runtime.block_on(async {
            let closing: Vec<_> = open
                .into_values()
                .map(|t| tokio::spawn(t.handle.shutdown_with(CLOSE_GRACE)))
                .collect();
            for one in closing {
                let _ = one.await;
            }
        });
        Vec::new()
    }
}

// depth: the calls

// Each call runs on a thread of its own (`drt_plugin::served`), outside any
// runtime, so waiting on the tunnel's runtime here blocks only this call.

fn open(c: &CloudflareConnector, args: Option<&rmpv::Value>) -> CallResult {
    const CALL: &str = "cloudflare/open";
    let port = field(args, "port")
        .and_then(rmpv::Value::as_u64)
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p > 0)
        .ok_or_else(|| CallError::new(format!("{CALL}: args.port must be a port number")))?;
    if !c.allowed.ports.contains(&port) {
        return Err(CallError::new(format!(
            "{CALL}: port {port} is not in this plugin's scope (ports: {:?})",
            c.allowed.ports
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
    let started = c.runtime.block_on(
        QuickTunnelManager::new(port)
            .with_timeout(OPEN_TIMEOUT)
            .with_ha_connections(HA_CONNECTIONS)
            .start(),
    );
    let mut tunnels = lock(&c.tunnels);
    tunnels.opening -= 1;
    let handle = started
        .map_err(|e| CallError::new(format!("{CALL}: Cloudflare did not open a tunnel: {e}")))?;
    let id = format!("cf-{}", c.next.fetch_add(1, Ordering::Relaxed));
    let answer = map(vec![
        ("id", id.clone().into()),
        ("url", handle.url.clone().into()),
        ("location", handle.location.clone().into()),
    ]);
    tunnels.open.insert(id, Open { port, handle });
    Ok(answer)
}

fn status(c: &CloudflareConnector, args: Option<&rmpv::Value>) -> CallResult {
    let id = id(args, "cloudflare/status")?;
    let tunnels = lock(&c.tunnels);
    let open = tunnels
        .open
        .get(&id)
        .ok_or_else(|| CallError::new(format!("cloudflare/status: no tunnel '{id}' is open")))?;
    let m = open.handle.metrics();
    Ok(map(vec![
        ("id", id.clone().into()),
        ("url", open.handle.url.clone().into()),
        ("location", open.handle.location.clone().into()),
        ("port", u64::from(open.port).into()),
        ("streams", m.streams_total.into()),
        ("bytes_in", m.bytes_in.into()),
        ("bytes_out", m.bytes_out.into()),
        ("reconnects", m.reconnects.into()),
    ]))
}

fn close(c: &CloudflareConnector, args: Option<&rmpv::Value>) -> CallResult {
    let id = id(args, "cloudflare/close")?;
    let open = lock(&c.tunnels)
        .open
        .remove(&id)
        .ok_or_else(|| CallError::new(format!("cloudflare/close: no tunnel '{id}' is open")))?;
    c.runtime
        .block_on(open.handle.shutdown_with(CLOSE_GRACE))
        .map_err(|e| CallError::new(format!("cloudflare/close: {e}")))?;
    Ok(true.into())
}

fn list(c: &CloudflareConnector, _args: Option<&rmpv::Value>) -> CallResult {
    let tunnels = lock(&c.tunnels);
    Ok(rmpv::Value::Array(
        tunnels
            .open
            .iter()
            .map(|(id, open)| {
                map(vec![
                    ("id", id.clone().into()),
                    ("url", open.handle.url.clone().into()),
                    ("location", open.handle.location.clone().into()),
                    ("port", u64::from(open.port).into()),
                ])
            })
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

fn map(entries: Vec<(&str, rmpv::Value)>) -> rmpv::Value {
    rmpv::Value::Map(entries.into_iter().map(|(k, v)| (k.into(), v)).collect())
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// depth: the scope

struct Ports;

impl ScopeType for Ports {
    fn describe(&self) -> &str {
        "the ports a tunnel may publish: {ports: [port, ...], max_open?}"
    }
    fn validate(&self, scope: Option<&Scope>) -> Result<(), String> {
        Allowed::parse(scope).map(|_| ())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Allowed {
    ports: Vec<u16>,
    max_open: usize,
}

impl Allowed {
    fn parse(scope: Option<&Scope>) -> Result<Allowed, String> {
        const SHAPE: &str = "the cloudflare plugin's scope is {ports: [port, ...], max_open?}: \
                             the local ports a tunnel may publish";
        let Some(Scope(rmpv::Value::Map(entries))) = scope else {
            return Err(SHAPE.into());
        };
        let mut ports = None;
        let mut max_open = MAX_OPEN_DEFAULT;
        for (key, value) in entries {
            match key.as_str() {
                Some("ports") => {
                    let list = value
                        .as_array()
                        .ok_or_else(|| format!("{SHAPE}; `ports` is not a list"))?;
                    let parsed = list
                        .iter()
                        .map(|p| {
                            p.as_u64()
                                .and_then(|p| u16::try_from(p).ok())
                                .filter(|p| *p > 0)
                                .ok_or_else(|| format!("{SHAPE}; `{p}` in `ports` is not a port"))
                        })
                        .collect::<Result<Vec<u16>, String>>()?;
                    if parsed.is_empty() {
                        return Err(format!("{SHAPE}; `ports` is empty"));
                    }
                    ports = Some(parsed);
                }
                Some("max_open") => {
                    max_open = value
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
        let ports = ports.ok_or_else(|| format!("{SHAPE}; `ports` is missing"))?;
        Ok(Allowed { ports, max_open })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(json: &str) -> Scope {
        let v: serde_json::Value = serde_json::from_str(json).unwrap();
        Scope(rmpv::ext::to_value(v).unwrap())
    }

    #[test]
    fn a_scope_names_its_ports() {
        let a = Allowed::parse(Some(&scope(r#"{"ports":[8080,9000],"max_open":2}"#))).unwrap();
        assert_eq!(
            a,
            Allowed {
                ports: vec![8080, 9000],
                max_open: 2
            }
        );
        let a = Allowed::parse(Some(&scope(r#"{"ports":[8080]}"#))).unwrap();
        assert_eq!(a.max_open, MAX_OPEN_DEFAULT);
    }

    #[test]
    fn a_scope_without_ports_is_refused() {
        for bad in [
            r#"{}"#,
            r#"{"ports":[]}"#,
            r#"{"ports":[0]}"#,
            r#"{"ports":[70000]}"#,
            r#"{"ports":"8080"}"#,
            r#"{"ports":[8080],"max_open":0}"#,
            r#"{"ports":[8080],"host":"x"}"#,
        ] {
            assert!(Allowed::parse(Some(&scope(bad))).is_err(), "{bad}");
        }
        assert!(Allowed::parse(None).is_err());
    }

    #[test]
    fn open_refuses_a_port_outside_the_scope_before_asking_cloudflare() {
        let c = wire(Some(&scope(r#"{"ports":[8080]}"#))).unwrap();
        let args = map(vec![("port", 22u64.into())]);
        let e = pollster::block_on(c.call("cloudflare/open", Some(args), None)).unwrap_err();
        assert!(
            e.detail.contains("not in this plugin's scope"),
            "{}",
            e.detail
        );
    }

    #[test]
    fn an_unknown_id_is_named() {
        let c = wire(Some(&scope(r#"{"ports":[8080]}"#))).unwrap();
        let args = map(vec![("id", "cf-9".into())]);
        let e = pollster::block_on(c.call("cloudflare/close", Some(args), None)).unwrap_err();
        assert!(e.detail.contains("no tunnel 'cf-9'"), "{}", e.detail);
        let listed = pollster::block_on(c.call("cloudflare/list", None, None)).unwrap();
        assert_eq!(listed, rmpv::Value::Array(vec![]));
    }
}
