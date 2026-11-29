//! `drt tunnel`: SSH over WSS, as a dumb pipe with two halves.
//!
//! Discofetch fetchpoints live behind whatever NAT topology an endpoint
//! happens to have. Where hole-punching works (STUN/WebRTC), a direct path
//! exists; where it does not — CGNAT, address-and-port-dependent filtering —
//! the carrier that always works is an outbound WSS connection to something
//! reachable. SSH does not care what carries it: the protocol is
//! end-to-end over any reliable byte stream, so the honest design is a
//! **carrier bridge that never looks inside**:
//!
//! ```text
//! client half:  stdio       <-> wss://gate/fp     (ProxyCommand shape)
//! client half:  tcp listener <-> wss://gate/fp    (--local: one leg per
//!                                                  accepted connection)
//! server half:  ws listener <-> 127.0.0.1:22      (in front of any sshd)
//! ```
//!
//! The client half is deliberately the OpenSSH `ProxyCommand` contract —
//! bytes on stdio — because that is what buys "works like normal SSH"
//! without reimplementing any of it:
//!
//! ```text
//! ssh   -o ProxyCommand="drt tunnel wss://gate.example/fp" user@fp
//! rsync -e 'ssh -o ProxyCommand="drt tunnel wss://gate.example/fp"' …
//! sftp  -o ProxyCommand="drt tunnel wss://gate.example/fp" user@fp
//! ```
//!
//! rsync, sftp, `-L`/`-R` tunneling, agent forwarding — all of it is the
//! real ssh client's, inherited, because the bridge moves bytes and nothing
//! else. Host-key verification and auth stay end-to-end between the ssh
//! client and the sshd; a compromised gateway relaying the WSS leg can drop
//! the connection but reads only ciphertext. (TLS on the `wss://` leg is
//! then belt over braces — worth having so middleboxes see ordinary HTTPS,
//! not load-bearing for secrecy.)
//!
//! One known edge, and where it goes: the bridge tears down when **either**
//! direction ends, so a local EOF ends the session rather than half-closing
//! it. Under `ProxyCommand` — the case that matters — stdin stays open for
//! the ssh session's whole life, so this is invisible. It shows up only
//! when a script pipes a fixed input (`printf ... | drt tunnel <url>`),
//! where the answer can be lost to the teardown stdin's EOF triggers. A
//! real half-close needs a Close frame the peer can see. The migration to
//! tokio-tungstenite that this was waiting on has since landed — both
//! halves speak it now — so the blocker is gone and only the change
//! itself is outstanding: send Close on local EOF and keep reading until
//! the peer's Close comes back, rather than a timeout guessing when the
//! far side is finished.
//!
//! What this deliberately is not: an in-process SSH-over-WSS *client* for
//! the `host:ssh/exec` connector. That composition wants
//! `SshClientConnection` to accept an already-open stream, which is an
//! ego-transport seam (`russh` has `connect_stream`; ego-transport's
//! `connect` dials TCP itself today). Filed upstream; when it lands, the
//! ssh connector's scope grows a `via` and this file loses no code — the
//! bridge stays useful for the system ssh client forever. Until then the
//! composition is `--local` ([`local_to_ws`]): the connector dials a
//! local port, and each connection there is its own leg through the
//! relay.
//!
//! ## surface block
//!
//! - Entry points: [`Verb`] and [`verb`], `drt tunnel`'s flags and the
//!   function that runs them, a row of `verbs::VERBS`;
//!   [`service`], the block as a row of `services::SERVICES`;
//!   [`resolve`], the file's `tunnel` block and the flags
//!   merged into one [`Mode`]; [`run`], that mode carried out; and the
//!   four modes themselves, [`stdio_to_ws`], [`local_to_ws`],
//!   [`ws_to_tcp`] and [`park`], which `run` dispatches to and a test
//!   drives directly. [`serve_local`] and [`serve_ws_bridge`] are the
//!   accept loops behind two of them, over a listener the caller bound.
//! - Configurable: nothing of its own. How much is moved per read, and
//!   the subprotocol the listen half answers, are `crate::bridge`'s, whose
//!   splice every mode here uses.
//! - Fan-out: [`Mode`], the four things a tunnel can be, and the one
//!   match on it in [`run`]. [`Flags`] is the command line as typed and
//!   `drt_config::TunnelConfig` is the file; `resolve` is the only place
//!   the two are judged, so the refusals are one list in one vocabulary.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio_rustls::rustls::pki_types::CertificateDer;
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};

/// The WebSocket this module speaks, on both halves.
///
/// One client, not two. The caller half used to go through
/// ego-transport's `WebSocketNative` while the device half used
/// tokio-tungstenite directly, which meant two error vocabularies, two
/// sets of frame handling, and — the reason this changed — only one of
/// them could be handed a trust store. `WebSocketNative::connect` calls
/// `connect_async` with no connector hook, so an operator behind an
/// internal CA had no way in.
pub type Ws<S> = WebSocketStream<S>;

/// A WSS connection as the caller half makes one.
pub type WsClient = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

/// The four things a tunnel can be. Which one is told by which keys are
/// present -- in the file, on the command line, or merged from both --
/// and never by a mode flag of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// `drt tunnel <url>`: stdio to the URL, OpenSSH's `ProxyCommand` shape.
    Stdio { claim: String },
    /// `drt tunnel <url> --local <bind>`: a local port, one fresh leg per
    /// accepted connection.
    Local { claim: String, bind: String },
    /// `drt tunnel --listen <addr> --to <target>`: WebSockets in, TCP out,
    /// in front of any sshd, or any TCP service a browser client reaches
    /// the websockify way (see `crate::bridge::SUBPROTOCOL`).
    Listen { listen: String, to: String },
    /// `drt tunnel --park <url> --to <target>`: the device side of the
    /// relay, dialing `to` lazily when a caller claims the leg.
    Park { park: String, to: String },
    /// `drt tunnel rtc:<peer> [--to <service or host:port>]`: stdio over a
    /// WebRTC session instead of a relay, which is `drt p2p <peer> -p :<to>`
    /// now (`doc/P2P.md` §9) and runs as that. `to` defaults to the
    /// service `ssh`.
    Rtc { peer: String, to: String },
}

/// `drt tunnel`'s flags, as typed. Each is one key of the `tunnel` block
/// under its command-line name; [`resolve`] merges them over the file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Flags {
    /// The positional URL: the block's `claim`.
    pub url: Option<String>,
    /// `--local`: the block's `bind`.
    pub local: Option<String>,
    /// `--listen`.
    pub listen: Option<String>,
    /// `--to`.
    pub to: Option<String>,
    /// `--park`.
    pub park: Option<String>,
    /// `--extra-root`, repeatable: the block's `extra_roots`.
    pub extra_root: Vec<PathBuf>,
    /// `--header`, repeatable, one `Name: value` each: the block's
    /// `headers`.
    pub header: Vec<String>,
}

/// What [`resolve`] settles: the mode, and the PEM files to trust beside
/// the public roots, with the name a refusal about one of them should use
/// (`--extra-root` when they came from the flag, `tunnel.extra_roots` when
/// from the file).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub mode: Mode,
    pub extra_roots: Vec<PathBuf>,
    pub extra_roots_key: &'static str,
    /// Headers for the handshake of every leg this tunnel dials, merged
    /// per name: the file's `headers` map, then each `--header` over it.
    pub headers: Vec<(String, String)>,
}

/// Where a key came from, so a conflict can say which line and which flag
/// disagree rather than only that two keys do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    File,
    Flag,
}

/// A key's name as the operator wrote it: the block's key in the file,
/// the flag on the command line.
fn spelled(key: &str, source: Source) -> String {
    match source {
        Source::File => format!("`tunnel.{key}` in the config"),
        Source::Flag => match key {
            "claim" => "the URL on the command line".to_string(),
            "bind" => "`--local`".to_string(),
            other => format!("`--{other}`"),
        },
    }
}

/// A URL as a line on stderr shows it: without its query, which is
/// where a `?k=` key lives. A device runs from a file precisely so the
/// key is in a 0600 file and not in `ps` or a paste, and a line that
/// echoed it would put it back; `--header` moves the key out of the URL
/// altogether, and the URL form should not undo that in a log.
pub fn shown(url: &str) -> String {
    match url.split_once('?') {
        Some((head, _)) => format!("{head}?…"),
        None => url.to_string(),
    }
}

/// One handshake header as the operator wrote it, checked the way the
/// request will check it: a name HTTP allows, a value with no control
/// bytes. Trimmed, since `Name: value` is how a person writes one.
fn header_pair(name: &str, value: &str) -> Result<(String, String), String> {
    use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue};
    let name = name.trim();
    let value = value.trim();
    if name.is_empty() {
        return Err("the header has no name".into());
    }
    HeaderName::from_bytes(name.as_bytes())
        .map_err(|_| format!("`{name}` is not a header name"))?;
    HeaderValue::from_str(value)
        .map_err(|_| format!("the value of `{name}` is not a header value"))?;
    Ok((name.to_string(), value.to_string()))
}

/// The file's `tunnel` block and the flags, merged into one [`Mode`].
///
/// **Flags win per key.** A flag naming a key the file also names replaces
/// it; every other key the file names stands. Then the merged keys are
/// judged as one set, so a flag naming a different mode than the file is
/// exactly the conflict two flags naming two modes would be, refused by
/// name and with where each came from -- the same rule `netcheck` shipped
/// for `--reflect` over a `measure` block.
///
/// Refused here, before anything is bound or dialed: two modes in one
/// tunnel (`park` beside `claim`, `listen` beside `claim`, `park` beside
/// `listen`); `park` or `listen` without `to`; `bind` without `claim`; `to`
/// without `park` or `listen`; and nothing at all, which says what to
/// name. A `bind` or `listen` address already held is refused by the
/// mode's own bind, and an unusable PEM by `roots::load_roots_named`, each
/// naming the key it read.
pub fn resolve(file: Option<&drt_config::TunnelConfig>, flags: &Flags) -> Result<Resolved, String> {
    // One key, one source, the flag's when both name it.
    let pick = |from_flag: &Option<String>, from_file: Option<&String>| match (from_flag, from_file)
    {
        (Some(v), _) => Some((v.clone(), Source::Flag)),
        (None, Some(v)) => Some((v.clone(), Source::File)),
        (None, None) => None,
    };
    let claim = pick(&flags.url, file.and_then(|f| f.claim.as_ref()));
    let bind = pick(&flags.local, file.and_then(|f| f.bind.as_ref()));
    let park = pick(&flags.park, file.and_then(|f| f.park.as_ref()));
    let listen = pick(&flags.listen, file.and_then(|f| f.listen.as_ref()));
    let to = pick(&flags.to, file.and_then(|f| f.to.as_ref()));
    let (extra_roots, extra_roots_key) = if !flags.extra_root.is_empty() {
        (flags.extra_root.clone(), "--extra-root")
    } else {
        (
            file.map(|f| f.extra_roots.clone()).unwrap_or_default(),
            "tunnel.extra_roots",
        )
    };

    // Handshake headers, merged per name: the file's map, then each
    // `--header` over it, a flag replacing the file's header of the same
    // name (compared as HTTP compares them, case aside) and adding
    // otherwise. Checked here, so a bad one is refused by name before
    // anything is dialed.
    let mut headers: Vec<(String, String)> = Vec::new();
    if let Some(file) = file {
        for (name, value) in &file.headers {
            let pair = header_pair(name, value)
                .map_err(|e| format!("tunnel: `tunnel.headers` in the config: {e}"))?;
            headers.push(pair);
        }
    }
    for spec in &flags.header {
        let (name, value) = spec
            .split_once(':')
            .ok_or_else(|| format!("tunnel: `--header '{spec}'` is not `Name: value`"))?;
        let (name, value) =
            header_pair(name, value).map_err(|e| format!("tunnel: `--header '{spec}'`: {e}"))?;
        match headers
            .iter_mut()
            .find(|(have, _)| have.eq_ignore_ascii_case(&name))
        {
            Some(entry) => *entry = (name, value),
            None => headers.push((name, value)),
        }
    }
    let headers_from = if !flags.header.is_empty() {
        Some("`--header`")
    } else if headers.is_empty() {
        None
    } else {
        Some("`tunnel.headers` in the config")
    };

    // Two modes in one tunnel, named by the keys that chose them.
    let modes: Vec<(&str, Source)> = [("claim", &claim), ("park", &park), ("listen", &listen)]
        .into_iter()
        .filter_map(|(name, key)| key.as_ref().map(|(_, source)| (name, *source)))
        .collect();
    if let [(a, sa), (b, sb), ..] = modes[..] {
        return Err(format!(
            "tunnel: {} and {} name two modes; a tunnel is one claim, one park, or one listen",
            spelled(a, sa),
            spelled(b, sb)
        ));
    }

    // A key that belongs to a mode this tunnel is not in, named as such
    // rather than ignored: in a file, a silently ignored key is exactly
    // the failure this loader exists to catch.
    let belongs = |key: &str, owner: &str, present: &Option<(String, Source)>| match present {
        Some((_, source)) => Err(format!(
            "tunnel: {} belongs with {owner}, and this tunnel has none",
            spelled(key, *source)
        )),
        None => Ok(()),
    };
    let needs = |key: &str, mode: &str, present: &Option<(String, Source)>| match present {
        Some((value, _)) => Ok(value.clone()),
        None => Err(format!(
            "tunnel: a {mode} needs `{key}`, the host:port it delivers to (`--{key}`, or \
             `tunnel.{key}` in the config)"
        )),
    };
    let mode = match (claim, park, listen) {
        (Some((claim, _)), None, None) if claim.starts_with("rtc:") => {
            belongs("bind", "a relay `claim`", &bind)?;
            rtc_mode(&claim, to.map(|(t, _)| t))?
        }
        (Some((claim, _)), None, None) => {
            belongs("to", "`park`, `listen` or an `rtc:` claim", &to)?;
            match bind {
                Some((bind, _)) => Mode::Local { claim, bind },
                None => Mode::Stdio { claim },
            }
        }
        (None, Some((park, _)), None) => {
            belongs("bind", "`claim`", &bind)?;
            let to = needs("to", "park", &to)?;
            Mode::Park { park, to }
        }
        (None, None, Some((listen, _))) => {
            belongs("bind", "`claim`", &bind)?;
            // A header is sent on a dial; a listen accepts. Refused rather
            // than ignored, for the file's reason.
            if let Some(from) = headers_from {
                return Err(format!(
                    "tunnel: {from} belongs with `claim` or `park`, and this tunnel has none"
                ));
            }
            let to = needs("to", "listen", &to)?;
            Mode::Listen { listen, to }
        }
        _ => {
            belongs("bind", "`claim`", &bind)?;
            belongs("to", "`park` or `listen`", &to)?;
            return Err(
                "name a URL to bridge stdio to (with --local to serve a local port \
                        instead), --listen with --to, or --park with --to; or `tunnel` in \
                        the --config file, which takes the same keys"
                    .into(),
            );
        }
    };
    Ok(Resolved {
        mode,
        extra_roots,
        extra_roots_key,
        headers,
    })
}

/// Carry out a [`Mode`]: the one match on it, and what `drt tunnel` runs
/// once [`resolve`] has spoken. Returns when the tunnel ends, which for
/// `Park` is never.
pub async fn run(
    mode: Mode,
    extra_roots: &[CertificateDer<'static>],
    headers: &[(String, String)],
) -> Result<(), String> {
    match mode {
        Mode::Stdio { claim } => stdio_to_ws(&claim, extra_roots, headers).await,
        Mode::Local { claim, bind } => local_to_ws(&bind, &claim, extra_roots, headers).await,
        Mode::Listen { listen, to } => ws_to_tcp(&listen, &to).await,
        Mode::Park { park: url, to } => park(&url, &to, extra_roots, headers).await,
        Mode::Rtc { .. } => Err("an `rtc:` claim runs as `drt p2p`, through cli.rs's alias".into()),
    }
}

/// An `rtc:` claim, as a mode. The peer is read by `drt p2p`, which runs it.
fn rtc_mode(claim: &str, to: Option<String>) -> Result<Mode, String> {
    let rest = &claim["rtc:".len()..];
    if rest.is_empty() {
        return Err("tunnel: `rtc:` names no peer".into());
    }
    Ok(Mode::Rtc {
        peer: rest.to_string(),
        to: to.unwrap_or_else(|| "ssh".to_string()),
    })
}

/// Dial a `ws://` or `wss://` URL, trusting `extra_roots` beside the
/// public ones, with `headers` on the handshake request.
///
/// A header is how a credential travels without being in the URL: the
/// relay reads `Authorization: Bearer <key>` as it reads `?k=`, and a URL
/// with no key in it puts none into the request line every proxy and
/// access log between here and there records.
///
/// With no extra roots the connector is tokio-tungstenite's default,
/// which is exactly what `connect_async` used — webpki's bundled roots,
/// by way of `rustls-tls-webpki-roots`. Supplying roots swaps
/// in a connector built from the same public set *plus* what was named:
/// **added, never substituted**, which is the rule the `rest` connector's
/// `extra_roots` already states and for its reason — a client that could
/// narrow its trust to one certificate is a footgun, and the case that
/// exists in the field is a CA that must be trusted beside the public
/// ones rather than instead of them.
pub async fn connect(
    url: &str,
    extra_roots: &[CertificateDer<'static>],
    headers: &[(String, String)],
) -> Result<WsClient, String> {
    use tokio_tungstenite::tungstenite::client::{uri_mode, IntoClientRequest};
    use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue};
    use tokio_tungstenite::tungstenite::stream::Mode;

    // The socket is dialed here rather than inside `connect_async`, which
    // has no hook between the connect and the handshake. Issue #33: a
    // tunnel is interactive by definition, and a socket with Nagle on
    // holds every second small write for the first one's ACK, which the
    // far end delays -- 40 ms on Linux, 200 on Windows -- once per hop.
    // TCP_NODELAY goes on before the stream is handed over, and every
    // other socket drt dials or accepts gets the same.
    let seen = shown(url);
    let mut request = url
        .into_client_request()
        .map_err(|e| format!("cannot reach {seen}: {e}"))?;
    for (name, value) in headers {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| format!("cannot reach {seen}: `{name}` is not a header name"))?;
        let value = HeaderValue::from_str(value).map_err(|_| {
            format!("cannot reach {seen}: the value of `{name}` is not a header value")
        })?;
        request.headers_mut().insert(name, value);
    }
    let host = request
        .uri()
        .host()
        .map(|h| h.trim_start_matches('[').trim_end_matches(']').to_string())
        .ok_or_else(|| format!("cannot reach {seen}: the url names no host"))?;
    let mode = uri_mode(request.uri()).map_err(|e| format!("cannot reach {seen}: {e}"))?;
    let port = request.uri().port_u16().unwrap_or(match mode {
        Mode::Plain => 80,
        Mode::Tls => 443,
    });
    let stream = tokio::net::TcpStream::connect((host.as_str(), port))
        .await
        .map_err(|e| format!("cannot reach {seen}: {e}"))?;
    stream
        .set_nodelay(true)
        .map_err(|e| format!("cannot reach {seen}: TCP_NODELAY: {e}"))?;
    let connector = if extra_roots.is_empty() {
        None
    } else {
        let config = tokio_rustls::rustls::ClientConfig::builder()
            .with_root_certificates(crate::roots::store(extra_roots))
            .with_no_client_auth();
        Some(Connector::Rustls(Arc::new(config)))
    };
    let (ws, _) = tokio_tungstenite::client_async_tls_with_config(request, stream, None, connector)
        .await
        .map_err(|e| format!("cannot reach {seen}: {e}"))?;
    Ok(ws)
}

/// Pump bytes both ways until either side closes: `bridge::pump`, whose
/// byte counts no tunnel mode reports.
pub(crate) async fn pump<S, T>(stream: S, ws: Ws<T>) -> Result<(), String>
where
    S: AsyncRead + AsyncWrite + Send + 'static,
    T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    crate::bridge::pump(stream, ws).await;
    Ok(())
}

/// The client half: dial the WSS url and pump this process's stdio through
/// it — the OpenSSH `ProxyCommand` contract. Runs until either side closes.
///
/// A person who typed this at a terminal is told the dial worked and what
/// this half is, because a bridge waiting on stdin looks exactly like one
/// that hung. Under a `ProxyCommand` stdin is ssh's pipe and ssh's own
/// banner is the sign; every ProxyCommand tool is silent there, and so is
/// this one — a line per `rsync` would be noise on the terminal ssh
/// relays stderr to.
pub async fn stdio_to_ws(
    url: &str,
    extra_roots: &[CertificateDer<'static>],
    headers: &[(String, String)],
) -> Result<(), String> {
    let ws = connect(url, extra_roots, headers).await?;
    if std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        eprintln!(
            "drt tunnel: connected to {}; stdin and stdout are the session \
             (ssh -o ProxyCommand=\"drt tunnel …\" runs it that way; --local <addr> \
             serves a port instead)",
            shown(url)
        );
    }
    let stdio = tokio::io::join(tokio::io::stdin(), tokio::io::stdout());
    pump(stdio, ws).await
}

/// The server half: accept WebSocket connections and bridge each to a TCP
/// connection to `target` — `drt tunnel --listen 127.0.0.1:8022 --to
/// 127.0.0.1:22` in front of any sshd. One task per connection; a target
/// that refuses closes that WS and nothing else.
pub async fn ws_to_tcp(listen: &str, target: &str) -> Result<(), String> {
    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .map_err(|e| format!("cannot bind {listen}: {e}"))?;
    eprintln!(
        "drt tunnel: ws on {} bridging to {target}",
        listener.local_addr().map_err(|e| e.to_string())?
    );
    serve_ws_bridge(listener, target).await
}

/// The accept loop behind [`ws_to_tcp`], over a listener the caller bound —
/// which is also how a test gets the port back. `bridge::serve`, the same
/// loop the `bridge` block runs, with nobody listening for its events.
pub async fn serve_ws_bridge(
    listener: tokio::net::TcpListener,
    target: &str,
) -> Result<(), String> {
    crate::bridge::serve(
        listener,
        crate::bridge::Target::Tcp(target.to_string()),
        None,
        None,
    )
    .await
}

/// The program-shaped caller half (issue #13): a local TCP listener where
/// each accepted connection claims one fresh leg — its own WSS connection
/// to `url`, spliced until either side closes. `drt tunnel <url> --local
/// 127.0.0.1:2222`, and then `ssh/exec` scoped to that address, `rest`
/// dialing it, or a desktop client with no ProxyCommand support, all
/// reach a parked device through the relay from inside a program, which
/// the stdio half could not give them.
///
/// N concurrent local connections are N legs, and nothing is multiplexed
/// over one: a claim is one splice and the device replenishes on claim,
/// so the relay's accounting per leg stays true. A claim the far side
/// refuses — a wrong key or an unknown label is a 403 at upgrade time, a
/// relay that is down is a connect error — closes the accepted socket at
/// once, so a client sees a refused connection and never a half-open one
/// it sits on.
pub async fn local_to_ws(
    local: &str,
    url: &str,
    extra_roots: &[CertificateDer<'static>],
    headers: &[(String, String)],
) -> Result<(), String> {
    let listener = tokio::net::TcpListener::bind(local)
        .await
        .map_err(|e| format!("cannot bind {local}: {e}"))?;
    eprintln!(
        "drt tunnel: local {} claiming a leg per connection at {}",
        listener.local_addr().map_err(|e| e.to_string())?,
        shown(url)
    );
    serve_local(listener, url, extra_roots, headers).await
}

/// The accept loop behind [`local_to_ws`], over a listener the caller
/// bound — which is also how a test gets the port back.
pub async fn serve_local(
    listener: tokio::net::TcpListener,
    url: &str,
    extra_roots: &[CertificateDer<'static>],
    headers: &[(String, String)],
) -> Result<(), String> {
    loop {
        let Ok((conn, peer)) = listener.accept().await else {
            continue;
        };
        // Issue #33, as in `connect`: the caller's own socket is one hop.
        if let Err(e) = conn.set_nodelay(true) {
            eprintln!("drt tunnel: {peer}: cannot set TCP_NODELAY: {e}");
            continue;
        }
        let url = url.to_string();
        let roots = extra_roots.to_vec();
        let headers = headers.to_vec();
        tokio::spawn(async move {
            // Claim first, splice second: a refused claim returns here
            // with `conn` unread and drops it -- that drop is the local
            // close the caller sees, at once, in place of a leg that never
            // came. Each leg says when it is claimed and when it ends, so
            // a client that connected and saw nothing can be told apart
            // from a leg that never came.
            let ws = match connect(&url, &roots, &headers).await {
                Ok(ws) => ws,
                Err(e) => {
                    eprintln!("drt tunnel: {peer}: {e}");
                    return;
                }
            };
            eprintln!("drt tunnel: {peer}: leg claimed");
            if let Err(e) = pump(conn, ws).await {
                eprintln!("drt tunnel: {peer}: {e}");
            }
            eprintln!("drt tunnel: {peer}: leg ended");
        });
    }
}

/// Bridge one already-open byte stream to the WSS url — `stdio_to_ws` with
/// the stream supplied, which is what a test (or a later in-process caller)
/// uses in place of a terminal.
pub async fn stream_to_ws<S>(
    stream: S,
    url: &str,
    extra_roots: &[CertificateDer<'static>],
    headers: &[(String, String)],
) -> Result<(), String>
where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    let ws = connect(url, extra_roots, headers).await?;
    pump(stream, ws).await
}

// ---------------------------------------------------------------------------
// Park mode: the device side of the rendezvous relay
// ---------------------------------------------------------------------------

/// `drt tunnel --park <url> --to <host:port>`: hold a parked leg on the
/// relay and become a session when a caller claims it.
///
/// The state machine, and the two rules that are load-bearing:
///
/// - **The local dial is lazy.** A parked leg can sit for hours, and sshd
///   drops an idle connection at `LoginGraceTime` (120 s default) — so
///   `<host:port>` is dialed only when the first claimed bytes arrive, and
///   those bytes are replayed into it. Dial-at-park would make the first
///   session die confusingly hours later.
/// - **Replenish on claim, not on close.** The moment a parked leg sees its
///   first byte it has become a session; a fresh leg parks immediately, so
///   a second caller never waits for the first to hang up. Concurrency is
///   the pool's depth over time, and no control protocol exists to need.
///
/// The outer loop reconnects with capped exponential backoff forever — a
/// relay restart or a network blip re-parks on its own. This side uses
/// tokio-tungstenite directly, like the relay and for the relay's reasons
/// (split, whole messages, headers); the ego-transport modes above migrate
/// in their own change.
pub async fn park(
    url: &str,
    target: &str,
    extra_roots: &[CertificateDer<'static>],
    headers: &[(String, String)],
) -> Result<(), String> {
    let mut backoff = Duration::from_secs(1);
    // "parked" is said when the leg first parks and again after a failure,
    // never on the routine re-park a claim or the relay's idle close
    // brings: that close comes every five minutes, and a line each time
    // would be a heartbeat. Between lines, silence means parked.
    let mut announce = true;
    loop {
        match park_once(url, target, extra_roots, headers, announce).await {
            // A claim happened: the session runs detached; park again now.
            Ok(Parked::Claimed) => {
                backoff = Duration::from_secs(1);
                announce = false;
            }
            // Idle-timeout close from the relay, or a clean drop: re-park
            // promptly — an unparked label is a device that is not home.
            Ok(Parked::Dropped) => {
                backoff = Duration::from_secs(1);
                announce = false;
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            Err(e) => {
                eprintln!("drt tunnel --park: {e}; retrying in {backoff:?}");
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(60));
                announce = true;
            }
        }
    }
}

enum Parked {
    Claimed,
    Dropped,
}

async fn park_once(
    url: &str,
    target: &str,
    extra_roots: &[CertificateDer<'static>],
    headers: &[(String, String)],
    announce: bool,
) -> Result<Parked, String> {
    let Some((ws, first)) = park_leg(url, extra_roots, headers, announce).await? else {
        return Ok(Parked::Dropped);
    };
    // Claimed. The session runs detached so the caller of park() can
    // re-park immediately — replenish-on-claim is this line.
    eprintln!("drt tunnel: leg claimed, session to {target}");
    let target = target.to_string();
    tokio::spawn(async move {
        match run_session(ws, &target, first).await {
            Ok(()) => eprintln!("drt tunnel: session to {target} ended"),
            Err(e) => eprintln!("drt tunnel: session to {target} ended: {e}"),
        }
    });
    Ok(Parked::Claimed)
}

/// Park one leg and hold it until a caller claims it: the leg and the first
/// claimed bytes, or `None` when the relay dropped it unclaimed. The half
/// of a park that does not know what the leg will carry, so `drt p2p
/// --park wss://` runs it too.
pub(crate) async fn park_leg(
    url: &str,
    extra_roots: &[CertificateDer<'static>],
    headers: &[(String, String)],
    announce: bool,
) -> Result<Option<(WsClient, Vec<u8>)>, String> {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;

    let mut ws = connect(url, extra_roots, headers)
        .await
        .map_err(|e| format!("cannot park at {}: {e}", shown(url)))?;
    if announce {
        eprintln!("drt tunnel: parked at {}", shown(url));
    }

    // Hold, answering pings, until the first claimed bytes arrive.
    loop {
        match ws.next().await {
            Some(Ok(Message::Binary(b))) if !b.is_empty() => return Ok(Some((ws, b))),
            Some(Ok(Message::Ping(p))) => {
                let _ = ws.send(Message::Pong(p)).await;
            }
            Some(Ok(Message::Close(_))) | None => return Ok(None),
            Some(Ok(_)) => continue,
            Some(Err(e)) => return Err(format!("parked leg: {e}")),
        }
    }
}

/// One claimed session: dial the local target now (lazily, on purpose),
/// replay the first bytes, splice until either side closes.
async fn run_session(
    ws: tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    target: &str,
    first: impl Into<Vec<u8>>,
) -> Result<(), String> {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;

    let mut tcp = tokio::net::TcpStream::connect(target)
        .await
        .map_err(|e| format!("cannot reach {target}: {e}"))?;
    // Issue #33, as in `connect`: the service's own socket is the last hop.
    tcp.set_nodelay(true)
        .map_err(|e| format!("cannot reach {target}: TCP_NODELAY: {e}"))?;
    let (mut tcp_read, mut tcp_write) = tcp.split();
    tcp_write
        .write_all(&first.into())
        .await
        .map_err(|e| e.to_string())?;

    let (mut ws_out, mut ws_in) = ws.split();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        tokio::select! {
            read = tcp_read.read(&mut buf) => {
                match read {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if ws_out.send(Message::Binary(buf[..n].to_vec())).await.is_err() {
                            break;
                        }
                    }
                }
            }
            msg = ws_in.next() => {
                match msg {
                    Some(Ok(Message::Binary(b))) => {
                        if tcp_write.write_all(&b).await.is_err() { break; }
                    }
                    Some(Ok(Message::Ping(p))) => { let _ = ws_out.send(Message::Pong(p)).await; }
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                    Some(Ok(_)) => {}
                }
            }
        }
    }
    let _ = tcp_write.shutdown().await;
    Ok(())
}

// depth: the tunnel inside `drt start`

/// A tunnel served beside the drive loop, on its own runtime.
///
/// The arrangement `relay`, `stun`, `turn` and `wireguard` already have: the
/// block is in the config, `start` serves it, and the verb that used to be the
/// only way to reach it is not the thing that makes it work. A `park` leg on a
/// fetchpoint belongs in the deployment that fetchpoint *is*, not in a second
/// process somebody has to remember to launch beside it.
///
/// It reports nothing, deliberately. `stun` and `turn` have counters a meter
/// must not miss and `relay` has presence to announce; a tunnel's interesting
/// events are the relay's, already on that bridge, and inventing a second
/// stream of them here would mean two sources for one fact. Stated rather than
/// left to be noticed. What the verb says on stderr — bound, parked, a leg
/// claimed and ended — it says here too, in the same lines: that is the
/// tunnel talking to whoever is watching the process, not a report.
pub struct TunnelBridge {
    /// The thread owning the runtime. Dropped when the deployment ends, which
    /// is when the process is exiting anyway.
    _runtime: std::thread::JoinHandle<()>,
}

impl TunnelBridge {
    /// Resolve the block, load its trust anchors, and serve.
    ///
    /// Everything that can be refused is refused here, before a socket is
    /// bound or a host is dialed: two modes in one tunnel, a missing `to`, an
    /// unusable PEM. `resolve` is the verb's own, so a block that starts under
    /// `drt start` is exactly a block that starts under `drt tunnel` — the
    /// migration is a rename and not a second implementation.
    pub fn start(config: &drt_config::TunnelConfig) -> Result<TunnelBridge, String> {
        let resolved = resolve(Some(config), &Flags::default())?;
        let roots =
            crate::roots::load_roots_named(resolved.extra_roots_key, &resolved.extra_roots)?;
        let rt = tokio::runtime::Runtime::new()
            .map_err(|e| format!("the tunnel needs a runtime: {e}"))?;
        let mode = resolved.mode;
        let headers = resolved.headers;
        let runtime = std::thread::spawn(move || {
            if let Err(e) = rt.block_on(run(mode, &roots, &headers)) {
                eprintln!("drt start: tunnel stopped: {e}");
            }
            // Leaked for the reason every other verb here leaks one: tokio
            // 1.53.1 has a use-after-free in runtime teardown, and every mode
            // resolves a hostname through `spawn_blocking`, so there is always
            // a parked worker to race. See `cli.rs`'s note.
            std::mem::forget(rt);
        });
        Ok(TunnelBridge { _runtime: runtime })
    }
}

// depth: the `tunnel` block under `drt start`

// It only carries: no counters to report and no questions to ask, so both
// of the trait's defaults are the whole of its part in a pass. It is held
// for the deployment's life because dropping it stops the tunnel.
impl crate::services::Service for TunnelBridge {}

/// The `tunnel` block under `drt start`, if the config names one.
pub fn service(
    config: &drt_config::RootConfig,
) -> Result<Option<Box<dyn crate::services::Service>>, String> {
    let Some(cfg) = &config.tunnel else {
        return Ok(None);
    };
    let bridge = TunnelBridge::start(cfg)?;
    eprintln!("drt start: tunnel serving the `tunnel` block");
    Ok(Some(Box::new(bridge)))
}

// depth: the `drt tunnel` verb

/// Alias of `drt p2p` for one release: a call or a park prints the
/// `drt p2p` form of what it was given and runs as that. SSH over WSS,
/// as a dumb pipe. With a URL: bridge this process's stdio to it, the
/// OpenSSH ProxyCommand contract, so
/// `ssh -o ProxyCommand="drt tunnel wss://gate/fp" user@fp` (and rsync,
/// sftp, -L/-R through it) works like normal SSH over the WebSocket
/// carrier. With a URL and --local: serve a local port instead, one
/// fresh leg per accepted connection. With --listen/--to: accept
/// WebSocket connections and bridge each to a TCP target, in front of
/// any sshd; this runs as `drt p2p --listen-ws <port> --host <ip>
/// --forward <to>`. With --park/--to: the device side of the relay.
/// With `rtc:` in place of the URL: `drt p2p <peer> -p :<to>`.
///
/// Every flag is also a key of the `tunnel` block in --config, read as
/// the `commands.p2p` block for one release with a warning per key.
#[derive(clap::Args, Clone)]
pub struct Verb {
    /// The wss:// or ws:// URL to bridge stdio to, or `rtc:` and a
    /// record, a file holding one, or an http(s):// signaling endpoint.
    pub url: Option<String>,
    /// With a URL: bind this local address instead of using stdio,
    /// and give each accepted connection its own fresh leg to the URL
    /// -- one claim per connection, nothing multiplexed over one.
    /// `ssh/exec` scoped to this address, `rest` dialing it, or a
    /// desktop client with no ProxyCommand support, reach a parked
    /// device this way. A claim the relay refuses closes the local
    /// connection at once rather than leaving it half-open.
    ///
    /// What each flag requires and conflicts with is judged with the
    /// file's keys in `tunnel::resolve`, not here: a `requires` on
    /// the flag alone would refuse `--local` beside a `claim` the
    /// file supplies.
    #[arg(long, value_name = "HOST:PORT")]
    pub local: Option<String>,
    /// Serve the other half: accept WebSockets here, on any path,
    /// answering websockify's `binary` subprotocol when offered…
    #[arg(long)]
    pub listen: Option<String>,
    /// …and bridge each connection to this host:port (used by both
    /// --listen and --park).
    #[arg(long)]
    pub to: Option<String>,
    /// The device side of the rendezvous relay: hold a parked leg at
    /// this /park URL; when a caller claims it, dial --to lazily and
    /// splice, re-parking a fresh leg immediately. Reconnects forever.
    #[arg(long)]
    pub park: Option<String>,
    /// Trust this PEM certificate in addition to the public roots --
    /// an internal CA in front of the gate, typically. Repeatable.
    /// Added, never substituted: the public roots stay trusted, for
    /// the same reason `connectors.rest`'s `extra_roots` says so.
    #[arg(long = "extra-root", value_name = "PEM")]
    pub extra_root: Vec<std::path::PathBuf>,
    /// Send this header on the handshake of every leg this tunnel
    /// dials, `Name: value` -- a credential the relay reads instead of
    /// the URL's `?k=`, typically `Authorization: Bearer …`, so the URL
    /// carries no secret. Repeatable. The block's `headers` map in
    /// --config is the same thing in a 0600 file, which is where a
    /// credential belongs; a flag naming a header the file also names
    /// replaces it.
    #[arg(long = "header", value_name = "NAME: VALUE")]
    pub header: Vec<String>,
}

/// Run `drt tunnel`: the flags over the config's `tunnel` block.
pub fn verb(args: &Verb, config: &drt_config::RootConfig) -> std::process::ExitCode {
    use std::process::ExitCode;
    let Verb {
        url,
        local,
        listen,
        to,
        park,
        extra_root,
        header,
    } = args.clone();
    // The file's block and the flags, judged together and before
    // anything is bound: which mode this is, and which keys
    // disagree, by name.
    let resolved = match crate::tunnel::resolve(
        config.tunnel.as_ref(),
        &crate::tunnel::Flags {
            url,
            local,
            listen,
            to,
            park,
            extra_root,
            header,
        },
    ) {
        Ok(resolved) => resolved,
        Err(e) => {
            eprintln!("drt tunnel: {e}");
            return ExitCode::FAILURE;
        }
    };
    // Read and parse before anything is dialed, so a wrong path is
    // a refusal by name rather than a TLS error on the first
    // connection -- named as the flag or the config key, whichever
    // the operator wrote.
    let roots =
        match crate::roots::load_roots_named(resolved.extra_roots_key, &resolved.extra_roots) {
            Ok(roots) => roots,
            Err(e) => {
                eprintln!("drt tunnel: {e}");
                return ExitCode::FAILURE;
            }
        };
    // `drt tunnel` is `drt p2p` now (doc/P2P.md §9): every mode
    // prints its `drt p2p` form and runs as that, the WebSocket to
    // TCP bridge as `--listen-ws`. A `--listen` on a name rather
    // than ip:port has no such form and is served below.
    #[cfg(feature = "p2p")]
    if let Some((form, args)) = crate::p2p::from_tunnel(&resolved.mode, &resolved) {
        eprintln!("drt tunnel: this is `{form}` now; `drt tunnel` goes away in a release");
        return match crate::p2p::run(&args, config) {
            Ok(status) => ExitCode::from(status),
            Err(e) => {
                eprintln!("drt p2p: {e}");
                ExitCode::FAILURE
            }
        };
    }
    if matches!(resolved.mode, crate::tunnel::Mode::Listen { .. }) {
        eprintln!(
            "drt tunnel: the WebSocket to TCP bridge is `drt p2p --listen-ws` now, \
                     or the `bridge` block under `drt start`; `drt tunnel --listen` goes away \
                     in a release"
        );
    }
    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    let outcome = runtime.block_on(crate::tunnel::run(resolved.mode, &roots, &resolved.headers));
    // Leak the runtime rather than drop it. tokio 1.53.1 has a
    // use-after-free in runtime teardown — `BlockingPool::shutdown`
    // racing a worker's `park::Inner::unpark` into a freed Condvar
    // (backtrace in doc/Release.md) — and every one of these verbs
    // resolves a hostname through `lookup_host`, which is a
    // `spawn_blocking`, so there is always a parked blocking worker
    // to race. The process is exiting; the OS reclaims everything
    // drop would have. Leaking costs nothing and removes the whole
    // class from shipped code.
    std::mem::forget(runtime);
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("drt tunnel: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::shown;

    /// The query is where a key lives, and no line shows it; a URL with
    /// none is shown whole.
    #[test]
    fn a_shown_url_keeps_its_path_and_drops_its_query() {
        assert_eq!(
            shown("wss://rendezvous.example/park/xps?k=park-secret"),
            "wss://rendezvous.example/park/xps?…"
        );
        assert_eq!(
            shown("wss://rendezvous.example/s/xps"),
            "wss://rendezvous.example/s/xps"
        );
        assert_eq!(
            shown("ws://127.0.0.1:18490/s/fp?"),
            "ws://127.0.0.1:18490/s/fp?…"
        );
    }

    /// `rtc:` picks the WebRTC caller: `--to` is its target and defaults
    /// to the service `ssh`, and `--local` is a relay claim's alone.
    #[test]
    fn an_rtc_claim_is_its_own_mode() {
        use super::{resolve, Flags, Mode};
        let flags = |url: &str, to: Option<&str>, local: Option<&str>| Flags {
            url: Some(url.into()),
            to: to.map(Into::into),
            local: local.map(Into::into),
            ..Flags::default()
        };
        let mode = |f: Flags| resolve(None, &f).map(|r| r.mode);
        assert_eq!(
            mode(flags("rtc:https://box.example/v1/box/calls", None, None)),
            Ok(Mode::Rtc {
                peer: "https://box.example/v1/box/calls".into(),
                to: "ssh".into()
            })
        );
        let record = r#"{"v":1,"u":"abcd","p":"0123456789abcdefghijKL","f":"x","c":[]}"#;
        assert_eq!(
            mode(flags(&format!("rtc:{record}"), Some("127.0.0.1:22"), None)),
            Ok(Mode::Rtc {
                peer: record.into(),
                to: "127.0.0.1:22".into()
            })
        );
        let e = mode(flags(
            "rtc:https://box.example/v1/box/calls",
            None,
            Some("127.0.0.1:2222"),
        ))
        .unwrap_err();
        assert!(e.contains("belongs with a relay `claim`"), "{e}");
        // A relay claim still refuses `to`, and says an rtc: claim takes it.
        let e = mode(flags("wss://relay.example/s/box", Some("ssh"), None)).unwrap_err();
        assert!(e.contains("an `rtc:` claim"), "{e}");
    }
}
