//! The XML stream, as much of it as a client needs (RFC 6120 §4, §11).
//!
//! ## surface block
//!
//! - [`Reader::next`]: the next [`Frame`] off a byte stream, waiting for
//!   bytes until one is whole.
//! - [`Element`]: a stanza or a feature, as a small tree.
//! - [`escape`]: the one place text goes into XML.
//! - Configurable: [`crate::STANZA_MAX`], the most one frame may be.
//! - Fan-out: [`Frame`], the three things a stream says.
//!
//! **Restricted XML (§11.1).** A comment, a processing instruction or a
//! DTD fails the stream: an entity a DTD declares is the billion-laughs
//! vector, and no server sends any of the three. Only the five predefined
//! entities and character references are expanded.
//!
//! **Names are local.** `stream:features` is `features`; the prefix is
//! dropped and `xmlns` stays an attribute. A client of one server on
//! `jabber:client` meets no two children of one element that differ only
//! by namespace, and the few places a namespace matters say which.

use quick_xml::errors::{Error as XmlError, SyntaxError};
use quick_xml::events::{BytesStart, Event};
use tokio::io::{AsyncRead, AsyncReadExt};

/// What a stream says next.
#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    /// `<stream:stream ...>`: its attributes, no children.
    Open(Element),
    /// One whole top-level element: a stanza, a feature list, an answer.
    Element(Element),
    /// `</stream:stream>`: the far end is done.
    Close,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Element {
    /// The local name: `message`, `features`, `bind`.
    pub name: String,
    /// As written, unescaped: `("type", "chat")`, `("xmlns", "...")`.
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Element>,
    /// The element's own text, its text nodes joined.
    pub text: String,
}

impl Element {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|c| c.name == name)
    }

    /// The text of a child, when there is one.
    pub fn child_text(&self, name: &str) -> Option<&str> {
        self.child(name).map(|c| c.text.as_str())
    }
}

/// Bytes read and not yet framed. One per stream, renewed at each restart
/// (§4.3.3: TLS and SASL each start a new stream).
#[derive(Default)]
pub struct Reader {
    buf: Vec<u8>,
}

impl Reader {
    pub fn new() -> Self {
        Reader::default()
    }

    /// The next frame. Cancel-safe: the bytes a cancelled read took are in
    /// `buf` already, so a `select!` that drops this loses nothing.
    pub async fn next<R: AsyncRead + Unpin>(&mut self, r: &mut R) -> Result<Frame, String> {
        loop {
            if let Some((frame, used)) = parse(&self.buf)? {
                self.buf.drain(..used);
                return Ok(frame);
            }
            if self.buf.len() > crate::STANZA_MAX {
                return Err(format!(
                    "the server sent a stanza bigger than the host's cap ({} bytes)",
                    crate::STANZA_MAX
                ));
            }
            let mut chunk = [0u8; 8192];
            let n = r.read(&mut chunk).await.map_err(|e| format!("read: {e}"))?;
            if n == 0 {
                return Err("the server closed the connection".into());
            }
            self.buf.extend_from_slice(&chunk[..n]);
        }
    }
}

/// One frame from the front of `buf` and how many bytes it took, or `None`
/// when the front is not whole yet.
// depth: framing over quick-xml's pull parser
pub fn parse(buf: &[u8]) -> Result<Option<(Frame, usize)>, String> {
    // The stream's own close has no start in what this parser sees (it
    // begins after `<stream:stream>`), and quick-xml refuses an end tag it
    // never saw open, so it is read here, before quick-xml is asked.
    let lead = buf.iter().take_while(|b| b.is_ascii_whitespace()).count();
    if buf[lead..].starts_with(b"</") {
        let Some(end) = buf[lead..].iter().position(|b| *b == b'>') else {
            return Ok(None);
        };
        let name = std::str::from_utf8(&buf[lead + 2..lead + end])
            .unwrap_or("")
            .trim();
        if local(name.as_bytes()) == "stream" {
            return Ok(Some((Frame::Close, lead + end + 1)));
        }
        return Err("the server closed an element it never opened".into());
    }
    let mut reader = quick_xml::Reader::from_reader(buf);
    // Off: the reader starts after `<stream:stream>`, so the stream's own
    // close has no start it can match. Names are checked below instead.
    reader.config_mut().check_end_names = false;
    let mut open: Vec<Element> = Vec::new();
    loop {
        let event = match reader.read_event() {
            Ok(e) => e,
            // Every "unclosed" syntax error is a frame cut short by the
            // read boundary, not a bad one: wait for the rest.
            Err(XmlError::Syntax(SyntaxError::InvalidBangMarkup)) => {
                return Err("the server sent malformed XML".into())
            }
            Err(XmlError::Syntax(_)) => return Ok(None),
            Err(e) => return Err(format!("the server sent malformed XML: {e}")),
        };
        let used = reader.buffer_position() as usize;
        match event {
            Event::Decl(_) if open.is_empty() => {}
            Event::Start(start) => {
                let el = start_element(&start)?;
                if open.is_empty() && el.name == "stream" {
                    return Ok(Some((Frame::Open(el), used)));
                }
                open.push(el);
            }
            Event::Empty(start) => {
                let el = start_element(&start)?;
                match open.last_mut() {
                    Some(parent) => parent.children.push(el),
                    None => return Ok(Some((Frame::Element(el), used))),
                }
            }
            Event::End(end) => match open.pop() {
                Some(el) if local(end.name().as_ref()) != el.name => {
                    return Err(format!(
                        "the server closed <{}> with the wrong name",
                        el.name
                    ))
                }
                Some(el) => match open.last_mut() {
                    Some(parent) => parent.children.push(el),
                    None => return Ok(Some((Frame::Element(el), used))),
                },
                None if local(end.name().as_ref()) == "stream" => {
                    return Ok(Some((Frame::Close, used)))
                }
                None => return Err("the server closed an element it never opened".into()),
            },
            Event::Text(text) => {
                let text = text
                    .unescape()
                    .map_err(|e| format!("the server sent malformed XML: {e}"))?;
                match open.last_mut() {
                    Some(el) => el.text.push_str(&text),
                    // Whitespace between stanzas is a keepalive (§4.6.1).
                    None if text.trim().is_empty() => {
                        if used == buf.len() {
                            return Ok(Some((Frame::Element(Element::keepalive()), used)));
                        }
                    }
                    None => return Err("the server sent text outside any stanza".into()),
                }
            }
            Event::CData(data) => {
                let text = std::str::from_utf8(&data)
                    .map_err(|_| "the server sent CDATA that is not UTF-8".to_string())?;
                match open.last_mut() {
                    Some(el) => el.text.push_str(text),
                    None => return Err("the server sent CDATA outside any stanza".into()),
                }
            }
            Event::Comment(_) | Event::PI(_) | Event::DocType(_) | Event::Decl(_) => {
                return Err("the server sent XML a stream may not carry (RFC 6120 §11.1)".into())
            }
            Event::Eof => return Ok(None),
        }
    }
}

impl Element {
    /// What whitespace between stanzas frames as: an element with no name,
    /// which nothing matches and the reader skips.
    fn keepalive() -> Element {
        Element::default()
    }

    pub fn is_keepalive(&self) -> bool {
        self.name.is_empty()
    }
}

fn start_element(start: &BytesStart<'_>) -> Result<Element, String> {
    let mut el = Element {
        name: local(start.name().as_ref()).to_string(),
        ..Element::default()
    };
    for attr in start.attributes() {
        let attr = attr.map_err(|e| format!("the server sent a malformed attribute: {e}"))?;
        let key = std::str::from_utf8(attr.key.as_ref())
            .map_err(|_| "the server sent an attribute name that is not UTF-8".to_string())?
            .to_string();
        let value = attr
            .unescape_value()
            .map_err(|e| format!("the server sent a malformed attribute: {e}"))?
            .into_owned();
        el.attrs.push((key, value));
    }
    Ok(el)
}

fn local(name: &[u8]) -> &str {
    let name = std::str::from_utf8(name).unwrap_or("");
    name.rsplit(':').next().unwrap_or(name)
}

/// Text or an attribute value, escaped for either place.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

/// Whether `text` can go into XML 1.0 at all: no control characters but
/// tab, LF and CR. Escaping cannot carry the others, so a call naming one
/// is refused rather than mangled.
pub fn xml_safe(text: &str) -> bool {
    !text.chars().any(|c| {
        (c < ' ' && !matches!(c, '\t' | '\n' | '\r')) || matches!(c, '\u{FFFE}' | '\u{FFFF}')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(mut input: &[u8]) -> Vec<Frame> {
        let mut out = Vec::new();
        while let Some((frame, used)) = parse(input).unwrap() {
            if !matches!(&frame, Frame::Element(e) if e.is_keepalive()) {
                out.push(frame);
            }
            input = &input[used..];
        }
        out
    }

    #[test]
    fn a_stream_frames_into_its_header_its_stanzas_and_its_close() {
        let got = frames(
            b"<?xml version='1.0'?><stream:stream xmlns='jabber:client' \
              xmlns:stream='http://etherx.jabber.org/streams' id='s1' version='1.0'>\
              <stream:features><bind xmlns='urn:ietf:params:xml:ns:xmpp-bind'/></stream:features> \
              <message from='a@b/c' type='chat'><body>1 &lt; 2 &amp; &#x263A;</body></message>\
              </stream:stream>",
        );
        assert_eq!(got.len(), 4, "{got:?}");
        let Frame::Open(open) = &got[0] else { panic!() };
        assert_eq!(open.attr("id"), Some("s1"));
        let Frame::Element(features) = &got[1] else {
            panic!()
        };
        assert_eq!(features.name, "features");
        assert!(features.child("bind").is_some());
        let Frame::Element(msg) = &got[2] else {
            panic!()
        };
        assert_eq!(msg.child_text("body"), Some("1 < 2 & \u{263A}"));
        assert_eq!(got[3], Frame::Close);
    }

    #[test]
    fn a_stanza_cut_anywhere_waits_for_the_rest() {
        let whole = b"<message to='x@y'><body>hi there</body></message>";
        for cut in 1..whole.len() {
            assert_eq!(parse(&whole[..cut]).unwrap(), None, "cut at {cut}");
        }
        assert!(parse(whole).unwrap().is_some());
    }

    #[test]
    fn restricted_xml_fails_the_stream() {
        for bad in [
            &b"<!DOCTYPE x [<!ENTITY a 'aaaa'>]><x/>"[..],
            b"<!-- hi --><x/>",
            b"<?pi x?><x/>",
            b"<a><b></a>",
        ] {
            assert!(parse(bad).is_err(), "{}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn escape_round_trips_and_xml_safe_refuses_controls() {
        let text = "<a href=\"x\">it's & that</a>";
        let xml = format!("<body>{}</body>", escape(text));
        let Some((Frame::Element(el), _)) = parse(xml.as_bytes()).unwrap() else {
            panic!()
        };
        assert_eq!(el.text, text);
        assert!(xml_safe("tab\tand\nnewline"));
        assert!(!xml_safe("bell\u{7}"));
    }
}
