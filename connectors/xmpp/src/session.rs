//! One logged-in XMPP stream: opened, secured, authenticated and bound
//! ([`login`]), then carried by a task until it ends ([`run`]).
//!
//! ## surface block
//!
//! - [`run`]: the connection task, spawned once per `xmpp/connect`.
//! - [`Dial`]: what it is told; [`Shared`] and [`State`]: what it tells.
//! - [`Out`]: what the owner's calls hand it to put on the wire.
//! - Fan-out: [`run`]'s `select!` is every way an open stream moves; the
//!   stanzas it reads are sorted in [`incoming`].
//!
//! **TLS names the domain, not the host.** The certificate an XMPP server
//! presents is for the JID's domain (RFC 6120 §13.7.2.1), whichever host
//! the scope dials, so a scope naming `xmpp.internal` for `example.com`
//! still checks `example.com`.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, Notify};

use crate::sasl;
use crate::xml::{escape, Element, Frame, Reader};
use crate::{reply, Jid, Transport, INBOX_MAX};

/// Where a session is. The task moves it forward; nothing moves it back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Dialing, TLS, SASL or bind.
    Connecting,
    /// Bound, as this full JID.
    Open(String),
    /// Never opened: why, in a sentence.
    Failed(String),
    /// Opened and then ended: why.
    Closed(String),
}

/// What the task and the calls share.
pub struct Shared {
    pub state: State,
    pub inbox: VecDeque<rmpv::Value>,
    /// Told when the owner drains a full inbox, so the task reads again.
    pub drained: Arc<Notify>,
}

impl Default for Shared {
    fn default() -> Self {
        Shared {
            state: State::Connecting,
            inbox: VecDeque::new(),
            drained: Arc::new(Notify::new()),
        }
    }
}

/// What a call asks the task to do.
pub enum Out {
    /// A stanza, already serialized and checked.
    Stanza(String),
    /// Go unavailable, close the stream, end.
    Close,
}

/// Everything the task needs, taken from the scope and the call.
pub struct Dial {
    pub jid: Jid,
    pub password: String,
    pub host: String,
    pub port: u16,
    pub transport: Transport,
    pub tls: Arc<rustls::ClientConfig>,
    pub resource: Option<String>,
    pub presence: bool,
    pub timeout: Duration,
}

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn set(shared: &Mutex<Shared>, state: State) {
    lock(shared).state = state;
}

/// The connection task: log in within the timeout, then carry stanzas both
/// ways until the far end, the network or the owner ends it.
pub async fn run(dial: Dial, shared: Arc<Mutex<Shared>>, mut out_rx: mpsc::Receiver<Out>) {
    let (io, mut reader, jid) = match tokio::time::timeout(dial.timeout, login(&dial)).await {
        Ok(Ok(open)) => open,
        Ok(Err(why)) => return set(&shared, State::Failed(why)),
        Err(_) => {
            return set(
                &shared,
                State::Failed(format!(
                    "connect: not logged in after {} ms",
                    dial.timeout.as_millis()
                )),
            )
        }
    };
    let (mut rd, mut wr) = tokio::io::split(io);
    if dial.presence {
        if let Err(why) = write(&mut wr, "<presence/>").await {
            return set(&shared, State::Failed(why));
        }
    }
    let drained = lock(&shared).drained.clone();
    set(&shared, State::Open(jid.clone()));

    let ended = loop {
        let full = lock(&shared).inbox.len() >= INBOX_MAX;
        tokio::select! {
            out = out_rx.recv() => match out {
                Some(Out::Stanza(s)) => {
                    if let Err(why) = write(&mut wr, &s).await {
                        break why;
                    }
                }
                // The owner closed it, or dropped the handle (released).
                Some(Out::Close) | None => {
                    let _ = tokio::time::timeout(Duration::from_secs(2), async {
                        let _ = write(&mut wr, "<presence type='unavailable'/></stream:stream>").await;
                        let _ = wr.shutdown().await;
                    })
                    .await;
                    break "closed by its owner".into();
                }
            },
            _ = drained.notified(), if full => {}
            frame = reader.next(&mut rd), if !full => match frame {
                Ok(Frame::Element(el)) => match incoming(&el) {
                    Incoming::Event(event) => lock(&shared).inbox.push_back(event),
                    Incoming::Answer(stanza) => {
                        if let Err(why) = write(&mut wr, &stanza).await {
                            break why;
                        }
                    }
                    Incoming::StreamError(why) => break why,
                    Incoming::Nothing => {}
                },
                Ok(Frame::Close) => break "the server closed the stream".into(),
                Ok(Frame::Open(_)) => break "the server opened a second stream".into(),
                Err(why) => break why,
            },
        }
    };
    set(&shared, State::Closed(ended));
}

/// What one stanza from the server comes to.
enum Incoming {
    /// Something for the owner's `recv`.
    Event(rmpv::Value),
    /// Something the client must answer itself (RFC 6120 §8.2.3).
    Answer(String),
    /// The stream is over, and why.
    StreamError(String),
    /// Nothing to do: an iq result, a keepalive, a message with no body.
    Nothing,
}

// depth: sorting what the server sends

fn incoming(el: &Element) -> Incoming {
    let opt = |v: Option<&str>| v.map(rmpv::Value::from).unwrap_or(rmpv::Value::Nil);
    match el.name.as_str() {
        "message" => {
            let kind = el.attr("type").unwrap_or("normal");
            let error = (kind == "error").then(|| condition(el)).flatten();
            // A chat-state notification or a receipt carries no body; the
            // first cut hands the owner what a person wrote and errors.
            if el.child("body").is_none() && el.child("subject").is_none() && error.is_none() {
                return Incoming::Nothing;
            }
            Incoming::Event(reply(vec![
                ("kind", "message".into()),
                ("from", opt(el.attr("from"))),
                ("type", kind.into()),
                ("id", opt(el.attr("id"))),
                ("body", opt(el.child_text("body"))),
                ("subject", opt(el.child_text("subject"))),
                ("thread", opt(el.child_text("thread"))),
                ("error", opt(error.as_deref())),
            ]))
        }
        "presence" => {
            let priority = el
                .child_text("priority")
                .and_then(|p| p.trim().parse::<i64>().ok())
                .map(rmpv::Value::from)
                .unwrap_or(rmpv::Value::Nil);
            Incoming::Event(reply(vec![
                ("kind", "presence".into()),
                ("from", opt(el.attr("from"))),
                ("type", el.attr("type").unwrap_or("available").into()),
                ("show", opt(el.child_text("show"))),
                ("status", opt(el.child_text("status"))),
                ("priority", priority),
            ]))
        }
        "iq" => match el.attr("type") {
            Some("get") | Some("set") => {
                let id = escape(el.attr("id").unwrap_or(""));
                let to = el
                    .attr("from")
                    .map(|f| format!(" to='{}'", escape(f)))
                    .unwrap_or_default();
                // XEP-0199: a ping is answered; the server pings to see
                // whether the client is still there.
                if el.child("ping").is_some() {
                    return Incoming::Answer(format!("<iq type='result' id='{id}'{to}/>"));
                }
                // §8.2.3: a get or set must be answered, and one this client
                // does not serve is answered so.
                Incoming::Answer(format!(
                    "<iq type='error' id='{id}'{to}><error type='cancel'>\
                     <service-unavailable xmlns='urn:ietf:params:xml:ns:xmpp-stanzas'/>\
                     </error></iq>"
                ))
            }
            _ => Incoming::Nothing,
        },
        "error" => Incoming::StreamError(format!(
            "the server ended the stream: {}",
            stream_condition(el)
        )),
        _ => Incoming::Nothing,
    }
}

/// A stanza error's condition: `item-not-found`, `service-unavailable`.
fn condition(el: &Element) -> Option<String> {
    let error = el.child("error")?;
    error
        .children
        .iter()
        .find(|c| c.name != "text")
        .map(|c| c.name.clone())
        .or_else(|| Some("undefined-condition".into()))
}

/// A stream error's condition, and its text when the server gave one.
fn stream_condition(el: &Element) -> String {
    let name = el
        .children
        .iter()
        .find(|c| c.name != "text")
        .map(|c| c.name.as_str())
        .unwrap_or("undefined-condition");
    match el.child_text("text") {
        Some(text) if !text.is_empty() => format!("{name} ({text})"),
        _ => name.to_string(),
    }
}

// depth: logging in

/// Dial, secure, authenticate and bind: RFC 6120 §5, §6 and §7 in order.
async fn login(dial: &Dial) -> Result<(Box<dyn Io>, Reader, String), String> {
    let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((dial.host.as_str(), dial.port))
        .await
        .map_err(|e| format!("dns: {e}"))?
        .collect();
    // Plain text goes nowhere but this machine, whatever the name said.
    let addrs: Vec<_> = match dial.transport {
        Transport::PlainLoopback => addrs.into_iter().filter(|a| a.ip().is_loopback()).collect(),
        _ => addrs,
    };
    if addrs.is_empty() {
        return Err(format!(
            "dns: '{}' resolves to nothing this connector may dial",
            dial.host
        ));
    }
    let mut last = String::from("connect: no address to try");
    let mut tcp = None;
    for addr in &addrs {
        match tokio::net::TcpStream::connect(addr).await {
            Ok(t) => {
                tcp = Some(t);
                break;
            }
            Err(e) => last = format!("connect {addr}: {e}"),
        }
    }
    let tcp = tcp.ok_or(last)?;
    let _ = tcp.set_nodelay(true);
    let domain = dial.jid.domain.clone();

    let mut io: Box<dyn Io> = match dial.transport {
        Transport::Direct => Box::new(tls(dial, tcp).await?),
        _ => Box::new(tcp),
    };
    let mut reader = Reader::new();
    let mut features = open_stream(&mut io, &mut reader, &domain).await?;

    if dial.transport == Transport::StartTls {
        if features.child("starttls").is_none() {
            return Err(
                "the server offers no STARTTLS, and this scope logs in over TLS only".into(),
            );
        }
        write(
            &mut io,
            "<starttls xmlns='urn:ietf:params:xml:ns:xmpp-tls'/>",
        )
        .await?;
        match next_element(&mut io, &mut reader).await? {
            el if el.name == "proceed" => {}
            el => return Err(format!("the server refused STARTTLS (<{}>)", el.name)),
        }
        io = Box::new(tls(dial, io).await?);
        reader = Reader::new();
        features = open_stream(&mut io, &mut reader, &domain).await?;
    }

    let offered: Vec<String> = features
        .child("mechanisms")
        .map(|m| {
            m.children
                .iter()
                .filter(|c| c.name == "mechanism")
                .map(|c| c.text.trim().to_string())
                .collect()
        })
        .unwrap_or_default();
    let mechanism = sasl::choose(&offered).ok_or_else(|| {
        format!(
            "the server offers no SASL mechanism this client speaks (it offers {}; this client speaks SCRAM-SHA-256, SCRAM-SHA-1 and PLAIN)",
            if offered.is_empty() { "none".into() } else { offered.join(", ") }
        )
    })?;
    let mut sasl = sasl::Login::new(mechanism, &dial.jid.local, &dial.password)?;
    write(
        &mut io,
        &format!(
            "<auth xmlns='urn:ietf:params:xml:ns:xmpp-sasl' mechanism='{}'>{}</auth>",
            mechanism.name(),
            sasl::b64(&sasl.first())
        ),
    )
    .await?;
    loop {
        let el = next_element(&mut io, &mut reader).await?;
        let payload = decode(&el.text)?;
        match el.name.as_str() {
            "challenge" => {
                let answer = sasl.respond(&payload)?;
                write(
                    &mut io,
                    &format!(
                        "<response xmlns='urn:ietf:params:xml:ns:xmpp-sasl'>{}</response>",
                        sasl::b64(&answer)
                    ),
                )
                .await?;
            }
            "success" => {
                sasl.finish(&payload)?;
                break;
            }
            "failure" => {
                let why = el
                    .children
                    .iter()
                    .find(|c| c.name != "text")
                    .map(|c| c.name.as_str())
                    .unwrap_or("no reason given");
                return Err(format!(
                    "the server refused the login for {} ({why})",
                    dial.jid.bare()
                ));
            }
            other => return Err(format!("the server answered SASL with <{other}>")),
        }
    }

    reader = Reader::new();
    let features = open_stream(&mut io, &mut reader, &domain).await?;
    if features.child("bind").is_none() {
        return Err("the server offers no resource binding".into());
    }
    let resource = dial
        .resource
        .as_ref()
        .map(|r| format!("<resource>{}</resource>", escape(r)))
        .unwrap_or_default();
    write(
        &mut io,
        &format!(
            "<iq type='set' id='bind'><bind xmlns='urn:ietf:params:xml:ns:xmpp-bind'>{resource}</bind></iq>"
        ),
    )
    .await?;
    let bound = next_iq(&mut io, &mut reader, "bind").await?;
    let jid = bound
        .child("bind")
        .and_then(|b| b.child_text("jid"))
        .map(|j| j.trim().to_string())
        .ok_or("the server bound a resource and did not say which")?;

    // RFC 3921's session, which RFC 6121 dropped: established only when the
    // server still says it is required.
    if let Some(session) = features.child("session") {
        if session.child("optional").is_none() {
            write(
                &mut io,
                "<iq type='set' id='session'><session xmlns='urn:ietf:params:xml:ns:xmpp-session'/></iq>",
            )
            .await?;
            next_iq(&mut io, &mut reader, "session").await?;
        }
    }
    Ok((io, reader, jid))
}

async fn tls<S: AsyncRead + AsyncWrite + Unpin>(
    dial: &Dial,
    io: S,
) -> Result<tokio_rustls::client::TlsStream<S>, String> {
    let name = rustls::pki_types::ServerName::try_from(dial.jid.domain.clone()).map_err(|e| {
        format!(
            "tls: '{}' is not a name a certificate can carry: {e}",
            dial.jid.domain
        )
    })?;
    tokio_rustls::TlsConnector::from(dial.tls.clone())
        .connect(name, io)
        .await
        .map_err(|e| format!("tls with {} for {}: {e}", dial.host, dial.jid.domain))
}

/// Open a stream to `domain` and read the server's header and features.
async fn open_stream<S: AsyncRead + AsyncWrite + Unpin>(
    io: &mut S,
    reader: &mut Reader,
    domain: &str,
) -> Result<Element, String> {
    write(
        io,
        &format!(
            "<?xml version='1.0'?><stream:stream xmlns='jabber:client' \
             xmlns:stream='http://etherx.jabber.org/streams' to='{}' version='1.0'>",
            escape(domain)
        ),
    )
    .await?;
    match reader.next(io).await? {
        Frame::Open(_) => {}
        Frame::Element(el) if el.name == "error" => {
            return Err(format!(
                "the server refused the stream: {}",
                stream_condition(&el)
            ))
        }
        _ => return Err("the server did not open a stream".into()),
    }
    let features = next_element(io, reader).await?;
    if features.name != "features" {
        return Err(format!(
            "the server opened a stream with <{}>, not its features",
            features.name
        ));
    }
    Ok(features)
}

/// The next element during login. A stream error or close ends the login.
async fn next_element<S: AsyncRead + Unpin>(
    io: &mut S,
    reader: &mut Reader,
) -> Result<Element, String> {
    loop {
        match reader.next(io).await? {
            Frame::Element(el) if el.is_keepalive() => continue,
            Frame::Element(el) if el.name == "error" => {
                return Err(format!(
                    "the server ended the stream: {}",
                    stream_condition(&el)
                ))
            }
            Frame::Element(el) => return Ok(el),
            Frame::Close => return Err("the server closed the stream during login".into()),
            Frame::Open(_) => return Err("the server opened a second stream".into()),
        }
    }
}

/// The answer to the iq this client sent as `id`. Anything else the server
/// sends first is skipped: nothing else is owed before the stream is bound.
async fn next_iq<S: AsyncRead + Unpin>(
    io: &mut S,
    reader: &mut Reader,
    id: &str,
) -> Result<Element, String> {
    loop {
        let el = next_element(io, reader).await?;
        if el.name != "iq" || el.attr("id") != Some(id) {
            continue;
        }
        return match el.attr("type") {
            Some("result") => Ok(el),
            _ => Err(format!(
                "the server refused {id}: {}",
                condition(&el).unwrap_or_else(|| "no reason given".into())
            )),
        };
    }
}

fn decode(text: &str) -> Result<Vec<u8>, String> {
    let text = text.trim();
    // RFC 6120 §6.4.2: `=` is an empty payload.
    if text.is_empty() || text == "=" {
        return Ok(Vec::new());
    }
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .map_err(|_| "the server sent a SASL payload that is not base64".to_string())
}

async fn write<W: AsyncWrite + Unpin>(w: &mut W, text: &str) -> Result<(), String> {
    w.write_all(text.as_bytes())
        .await
        .map_err(|e| format!("write: {e}"))?;
    w.flush().await.map_err(|e| format!("write: {e}"))
}
