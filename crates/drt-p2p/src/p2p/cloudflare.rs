//! A Cloudflare quick tunnel, asked for through a signalling server: the
//! caller sends a request in place of its record, and a park that offers
//! one (`--cloudflare`) answers with the tunnel's URL in place of its
//! record. The caller then reaches the park's forward at that URL, through
//! Cloudflare, with no session between the two.
//!
//! Cloudflare carries every byte of what goes through the tunnel, so it is
//! a relay. Both ends ask for it by name: a park without `--cloudflare`
//! answers a request with a refusal, and a caller only sends one with
//! `--cloudflare`. Nothing falls back to it.
//!
//! ## surface block
//!
//! - Entry points: [`is_request`], whether a call's record asks for a
//!   tunnel; [`request`], the caller's body; [`answer`] and [`refusal`],
//!   the park's two replies; [`read_answer`], the caller reading one;
//!   [`Offer`], the park's side, which holds the plugin and the tunnel.
//! - Configurable: [`KEY`], the record key both sides look for;
//!   [`FAMILY`], the plugin family a park calls; [`IDLE`] and [`SWEEP`],
//!   when a tunnel nobody uses is closed.
//! - Fan-out: the two replies a park sends, a URL or a refusal; the calls
//!   [`Offer`] makes, `open`, `status` and `close` (`plugins/cloudflare`).
//!
//! ## The wire
//!
//! ```text
//! caller -> park   {"cloudflare":1}
//! park -> caller   {"cloudflare":1,"url":"https://<words>.trycloudflare.com"}
//!                  {"cloudflare":1,"error":"<why not>"}
//! ```
//!
//! Neither is a record (`doc/doc_old/BrowserAccess.md` §2: no `v`), so a
//! park that predates this refuses the request as it refuses any bad
//! record, answering with its own, and the caller says what that means. The signalling
//! server reads neither: it carries them as it carries records.

#[cfg(feature = "cloudflare")]
pub use offer::Offer;

/// The key both bodies carry, with the version `1`.
pub const KEY: &str = "cloudflare";
/// The plugin family a park calls for its tunnel.
pub const FAMILY: &str = "cloudflare";
/// A tunnel with no new request and no new stream for this long is closed;
/// the next request opens another, with a new URL.
pub const IDLE: std::time::Duration = std::time::Duration::from_secs(15 * 60);
/// How often a park looks at whether its tunnel is idle.
pub const SWEEP: std::time::Duration = std::time::Duration::from_secs(60);

/// Whether a call's body asks for a tunnel rather than a session.
pub fn is_request(body: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(body.trim())
        .map(|v| v.get(KEY).is_some() && v.get("v").is_none())
        .unwrap_or(false)
}

/// What a caller sends in place of its record.
pub fn request() -> String {
    serde_json::json!({ KEY: 1 }).to_string()
}

/// A park's answer: the tunnel's URL.
pub fn answer(url: &str) -> String {
    serde_json::json!({ KEY: 1, "url": url }).to_string()
}

/// A park's answer when it has no tunnel to give, and why.
pub fn refusal(why: &str) -> String {
    serde_json::json!({ KEY: 1, "error": why }).to_string()
}

/// The URL in a park's answer, or why there is none. `from` names the
/// park in the sentence.
pub fn read_answer(body: &str, from: &str) -> Result<String, String> {
    let value: serde_json::Value = serde_json::from_str(body.trim())
        .map_err(|_| format!("{from} answered something that is not a tunnel's answer"))?;
    if value.get(KEY).is_none() {
        return Err(format!(
            "{from} answered with a record, not a tunnel: it does not know --cloudflare \
             (an older drt)"
        ));
    }
    if let Some(why) = value["error"].as_str() {
        return Err(format!("{from} has no tunnel to give: {why}"));
    }
    match value["url"].as_str() {
        Some(url) if url.starts_with("https://") => Ok(url.to_string()),
        _ => Err(format!("{from} answered a tunnel with no https:// url")),
    }
}

/// Why a park cannot offer a tunnel to this forward, or the port it would
/// publish. A quick tunnel reaches `127.0.0.1:<port>` and nothing else.
pub fn port_of(forward: &super::peer::ForwardSpec) -> Result<u16, String> {
    use super::peer::ForwardSpec;
    match forward {
        ForwardSpec::One(e)
            if matches!(e.host.as_str(), "127.0.0.1" | "localhost")
                && matches!(e.scheme.as_str(), "tcp" | "http") =>
        {
            Ok(e.port)
        }
        _ => Err(
            "--cloudflare publishes one port on this machine: --forward 127.0.0.1:<port>, \
             where something speaks HTTP or WebSocket"
                .into(),
        ),
    }
}

// depth: the park's side

#[cfg(feature = "cloudflare")]
mod offer {
    use std::future::Future;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use drt_caps::Scope;
    use drt_config::RootConfig;
    use drt_connector::Connector;
    use drt_plugin::connector::PluginConnector;
    use drt_plugin::manifest::{Manifest, Overrides};

    use super::{FAMILY, IDLE};

    /// The park's side: the plugin, the port it may publish, and the
    /// tunnel while one is open. Every request while it is open gets the
    /// same URL.
    pub struct Offer {
        connector: Arc<dyn Connector>,
        scope: Scope,
        port: u16,
        /// [`IDLE`], but for a test.
        idle: Duration,
        held: tokio::sync::Mutex<Option<Held>>,
    }

    struct Held {
        id: String,
        url: String,
        /// The last request, or the last look that found traffic.
        used: Instant,
        /// Streams and bytes so far, summed: bytes too, because one
        /// WebSocket is one stream for as long as it stays open.
        traffic: u64,
    }

    impl std::fmt::Debug for Offer {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Offer").field("port", &self.port).finish()
        }
    }

    impl Offer {
        /// The plugin wired as `plugins.cloudflare` in the config, read now
        /// so a park that cannot offer says so before it parks. Its scope
        /// is the config's, or else the one port the forward names.
        pub fn new(config: &RootConfig, port: u16) -> Result<Offer, String> {
            let wiring = config.plugins.get(FAMILY).ok_or_else(|| {
                format!(
                    "--cloudflare needs the plugin: `drt-plugin-{FAMILY} --manifest > \
                     {FAMILY}.plugin.json`, then `\"plugins\": {{\"{FAMILY}\": {{\"manifest\": \
                     \"{FAMILY}.plugin.json\"}}}}` in the --config file"
                )
            })?;
            let bytes = std::fs::read(&wiring.manifest).map_err(|e| {
                format!(
                    "the plugin '{FAMILY}' names the manifest '{}', which cannot be read: {e}",
                    wiring.manifest
                )
            })?;
            let manifest = Manifest::parse(&bytes)
                .and_then(|m| {
                    m.with_overrides(Overrides {
                        max_inflight: wiring.max_inflight,
                        call_timeout_ms: wiring.call_timeout_ms,
                        dial_back_timeout_ms: wiring.dial_back_timeout_ms,
                    })
                })
                .map_err(|e| {
                    format!("the plugin '{FAMILY}' has a manifest this host cannot read: {e}")
                })?;
            if manifest.family != FAMILY {
                return Err(format!(
                    "`plugins.{FAMILY}` names '{}', whose manifest calls itself '{}'",
                    wiring.manifest, manifest.family
                ));
            }
            let scope = match &wiring.scope {
                Some(s) => s.clone(),
                None => Scope(rmpv::Value::Map(vec![(
                    "ports".into(),
                    rmpv::Value::Array(vec![u64::from(port).into()]),
                )])),
            };
            let connector = PluginConnector::new(FAMILY, manifest)?;
            connector
                .scope_type()
                .validate(Some(&scope))
                .map_err(|e| format!("`plugins.{FAMILY}.scope`: {e}"))?;
            Ok(Offer::with(Arc::new(connector), scope, port, IDLE))
        }

        fn with(connector: Arc<dyn Connector>, scope: Scope, port: u16, idle: Duration) -> Offer {
            Offer {
                connector,
                scope,
                port,
                idle,
                held: tokio::sync::Mutex::new(None),
            }
        }

        /// The port the tunnel publishes.
        pub fn port(&self) -> u16 {
            self.port
        }

        /// The open tunnel's URL, or a new tunnel's when none is open or
        /// the one held has gone.
        pub async fn url(&self) -> Result<String, String> {
            let mut held = self.held.lock().await;
            if let Some(h) = held.as_mut() {
                if self
                    .call("status", &[("id", h.id.clone().into())])
                    .await
                    .is_ok()
                {
                    h.used = Instant::now();
                    return Ok(h.url.clone());
                }
                eprintln!("drt p2p: the tunnel at {} has gone; opening another", h.url);
                // The plugin may only have been slow to say, and a tunnel
                // nobody holds an id for would stay up.
                let _ = self.call("close", &[("id", h.id.clone().into())]).await;
                *held = None;
            }
            let opened = self
                .call("open", &[("port", u64::from(self.port).into())])
                .await?;
            let field = |k: &str| opened_str(&opened, k);
            let (id, url) = (field("id")?, field("url")?);
            eprintln!(
                "drt p2p: opened {url} to 127.0.0.1:{} (Cloudflare {})",
                self.port,
                field("location").unwrap_or_default()
            );
            *held = Some(Held {
                id,
                url: url.clone(),
                used: Instant::now(),
                traffic: 0,
            });
            Ok(url)
        }

        /// Close the tunnel when nothing has asked for it, and nothing has
        /// gone through it, for the idle time.
        pub async fn sweep(&self) {
            let mut held = self.held.lock().await;
            let Some(h) = held.as_mut() else { return };
            let traffic = match self.call("status", &[("id", h.id.clone().into())]).await {
                Ok(status) => ["streams", "bytes_in", "bytes_out"]
                    .iter()
                    .map(|k| opened_u64(&status, k))
                    .fold(0, u64::saturating_add),
                // Unanswered is not idle: the next request finds out.
                Err(_) => return,
            };
            if traffic != h.traffic {
                h.traffic = traffic;
                h.used = Instant::now();
                return;
            }
            if h.used.elapsed() < self.idle {
                return;
            }
            if let Err(why) = self.call("close", &[("id", h.id.clone().into())]).await {
                eprintln!("drt p2p: closing {}: {why}", h.url);
                return;
            }
            eprintln!("drt p2p: closed {}, unused for {:?}", h.url, self.idle);
            *held = None;
        }

        async fn call(
            &self,
            name: &str,
            args: &[(&str, rmpv::Value)],
        ) -> Result<rmpv::Value, String> {
            let args =
                rmpv::Value::Map(args.iter().map(|(k, v)| ((*k).into(), v.clone())).collect());
            let target = format!("{FAMILY}/{name}");
            let (connector, scope) = (self.connector.clone(), self.scope.clone());
            tokio::task::spawn_blocking(move || {
                drive(connector.call(&target, Some(args), Some(&scope)))
            })
            .await
            .map_err(|e| format!("the {FAMILY} plugin's call did not finish: {e}"))?
            .map_err(|e| e.detail)
        }
    }

    fn opened_str(v: &rmpv::Value, key: &str) -> Result<String, String> {
        field(v, key)
            .and_then(rmpv::Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| format!("the {FAMILY} plugin answered with no `{key}`"))
    }

    fn opened_u64(v: &rmpv::Value, key: &str) -> u64 {
        field(v, key).and_then(rmpv::Value::as_u64).unwrap_or(0)
    }

    fn field<'a>(v: &'a rmpv::Value, key: &str) -> Option<&'a rmpv::Value> {
        v.as_map()?
            .iter()
            .find(|(k, _)| k.as_str() == Some(key))
            .map(|(_, v)| v)
    }

    /// A plugin call is a future polled the way the deployment's drive loop
    /// polls it: again and again, waking nothing (`drt_plugin::connector`).
    /// It is not `Send`, so it runs on a blocking thread of the park's
    /// runtime, a few milliseconds between looks.
    fn drive<F: Future>(fut: F) -> F::Output {
        let mut fut = std::pin::pin!(fut);
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        loop {
            if let std::task::Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
                return v;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use drt_connector::{CallError, CallResult};
        use std::sync::atomic::{AtomicU64, Ordering::SeqCst};

        /// The plugin's calls with no edge behind them: `cf-<n>` for the
        /// nth tunnel, only the last of which is open.
        #[derive(Default)]
        struct Fake {
            opened: AtomicU64,
            open: AtomicU64,
            bytes: AtomicU64,
        }

        #[async_trait::async_trait]
        impl Connector for Fake {
            async fn call(
                &self,
                call: &str,
                args: Option<rmpv::Value>,
                _: Option<&Scope>,
            ) -> CallResult {
                let open = self.open.load(SeqCst);
                let known = args
                    .as_ref()
                    .and_then(|a| field(a, "id"))
                    .is_some_and(|id| open > 0 && id.as_str() == Some(&format!("cf-{open}")));
                match call {
                    "cloudflare/open" => {
                        let n = self.opened.fetch_add(1, SeqCst) + 1;
                        self.open.store(n, SeqCst);
                        Ok(rmpv::Value::Map(vec![
                            ("id".into(), format!("cf-{n}").into()),
                            ("url".into(), format!("https://t{n}.example").into()),
                        ]))
                    }
                    "cloudflare/status" if known => Ok(rmpv::Value::Map(vec![(
                        "bytes_out".into(),
                        self.bytes.load(SeqCst).into(),
                    )])),
                    "cloudflare/close" if known => {
                        self.open.store(0, SeqCst);
                        Ok(true.into())
                    }
                    _ => Err(CallError::new("no such tunnel")),
                }
            }
        }

        fn offer(idle: Duration) -> (Arc<Fake>, Offer) {
            let fake = Arc::new(Fake::default());
            let offer = Offer::with(fake.clone(), Scope(rmpv::Value::Nil), 8080, idle);
            (fake, offer)
        }

        #[tokio::test]
        async fn requests_share_a_tunnel_until_it_is_gone() {
            let (fake, offer) = offer(IDLE);
            let (a, b) = tokio::join!(offer.url(), offer.url());
            assert_eq!(a, Ok("https://t1.example".to_string()));
            assert_eq!(b, a);
            fake.open.store(0, SeqCst);
            assert_eq!(offer.url().await, Ok("https://t2.example".to_string()));
        }

        #[tokio::test]
        async fn only_an_unused_tunnel_is_closed() {
            let (fake, offer) = offer(Duration::ZERO);
            offer.sweep().await;
            assert_eq!(fake.opened.load(SeqCst), 0, "a sweep opens nothing");
            offer.url().await.unwrap();
            // One long WebSocket: no new stream, but bytes still moving.
            fake.bytes.store(9, SeqCst);
            offer.sweep().await;
            assert_eq!(fake.open.load(SeqCst), 1);
            offer.sweep().await;
            assert_eq!(fake.open.load(SeqCst), 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_not_a_record() {
        assert!(is_request(&request()));
        assert!(is_request(" {\"cloudflare\":1} "));
        assert!(!is_request(r#"{"v":1,"u":"abcd","cloudflare":1}"#));
        assert!(!is_request(r#"{"v":1,"u":"abcd"}"#));
        assert!(!is_request("not json"));
    }

    #[test]
    fn a_caller_reads_each_answer() {
        assert_eq!(
            read_answer(&answer("https://a-b.trycloudflare.com"), "pc"),
            Ok("https://a-b.trycloudflare.com".to_string())
        );
        let e = read_answer(&refusal("this peer offers no tunnel"), "pc").unwrap_err();
        assert!(e.contains("offers no tunnel"), "{e}");
        let e = read_answer(r#"{"v":1,"u":"abcd","p":"x","f":"y","c":[]}"#, "pc").unwrap_err();
        assert!(e.contains("older drt"), "{e}");
        assert!(read_answer(r#"{"cloudflare":1,"url":"http://x"}"#, "pc").is_err());
    }

    #[test]
    fn only_a_local_port_is_published() {
        use super::super::peer::ForwardSpec;
        let one = |s: &str| ForwardSpec::parse(Some(&[s.to_string()]), None, false).unwrap();
        assert_eq!(port_of(&one("127.0.0.1:8080")), Ok(8080));
        assert_eq!(port_of(&one("localhost:8080")), Ok(8080));
        assert!(port_of(&one("10.0.0.5:8080")).is_err());
        assert!(port_of(&one("ssh://127.0.0.1:22")).is_err());
        assert!(port_of(&ForwardSpec::Repl).is_err());
    }
}
