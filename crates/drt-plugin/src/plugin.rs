//! The plugin's side of the channel: obtain the stream, answer the calls.
//!
//! ## surface block
//!
//! - Entry points: [`serve`], which is a plugin's whole `main`: it obtains
//!   the stream the host offered and answers each call with a handler.
//!   [`serve_scoped`] is the same for a plugin whose manifest says it
//!   takes a scope: the handler is built from the scope, or the scope is
//!   refused. [`connect`] is the first half alone, for a plugin that
//!   drives its own loop, and [`serve_on`] and [`serve_scoped_on`] the
//!   second, over a stream obtained some other way.
//! - Configurable values: none. Where to dial and the secret to present
//!   are the host's, handed over as [`DIAL_FLAG`] and [`SECRET_ENV`].
//! - Fan-out: the two ways in, in [`connect`]. Dial-back when the host
//!   passed [`DIAL_FLAG`], which is the `spawn` transport on every native
//!   target; fd 3 otherwise, which is the `process` transport and unix
//!   only. They differ in how the stream is obtained and in nothing after.
//!
//! # Why this is here
//!
//! The host's half of the channel had a library and the plugin's half had
//! a fixture: `plugin-echo` spelled the dial-back, the secret and the
//! frame loop by hand, and the next plugin would have copied it. A plugin
//! author has one thing to say, which is what each call answers, and
//! [`serve`] is the rest.
//!
//! # This blocks, and that is correct
//!
//! The non-blocking rule is the host's, because the host has a drive loop
//! full of other guests to serve. A plugin has one job and may wait on its
//! own socket. Calls are answered one at a time, in the order they
//! arrive; a plugin that wants to work on several at once drives its own
//! loop over [`connect`].

use std::io::{self, Read, Write};

use crate::frame::{self, PluginError, Reply, ReplyBody, Request, HELLO_TARGET, PROTOCOL_VERSION};
use crate::spawn::{DIAL_FLAG, SECRET_ENV};

/// What a handler answers one call with: the value the guest receives, or
/// the failure it reads. Never `denied`, which is the dispatcher's word
/// and was decided before the call reached the plugin.
pub type Answer = Result<rmpv::Value, PluginError>;

/// The byte stream to the host, whichever way it was obtained.
pub trait Stream: Read + Write + Send {}

impl<T: Read + Write + Send> Stream for T {}

/// Be a plugin: obtain the stream and answer every call with `handler`
/// until the host closes it. A plugin's `main` is this and its handler.
///
/// `handler` is given the full call name (`"greet/hello"`), as the guest
/// spelled it and after the dispatcher gated it, and the call's arguments.
///
/// `Ok` is the host having closed the stream, which is how a plugin is
/// told it is done. `Err` is a stream that could not be obtained or that
/// failed, in words for the plugin's own stderr.
pub fn serve<H>(handler: H) -> io::Result<()>
where
    H: FnMut(&str, Option<rmpv::Value>) -> Answer,
{
    serve_on(&mut connect()?, handler)
}

/// Be a plugin that takes a scope (`"wiring": {"takes": "own"}` in its
/// manifest): obtain the stream, then build the handler from the scope
/// the deployment wrote.
///
/// `init` is given that scope, `None` when the deployment wrote none, and
/// answers with the handler every later call reaches, or with why the
/// scope will not do. A refusal is sent to the host, which answers every
/// guest's call with it, and ends the plugin with an `Err` saying the
/// same.
///
/// A host that sends no hello, as diluvium's own does, is a host with no
/// scope to hand over: `init` is then given `None` on the first call.
pub fn serve_scoped<I, H>(init: I) -> io::Result<()>
where
    I: FnOnce(Option<rmpv::Value>) -> Result<H, PluginError>,
    H: FnMut(&str, Option<rmpv::Value>) -> Answer,
{
    serve_scoped_on(&mut connect()?, init)
}

/// Obtain the stream the host offered this process.
pub fn connect() -> io::Result<Box<dyn Stream>> {
    let mut args = std::env::args();
    if args.by_ref().any(|a| a == DIAL_FLAG) {
        let addr = args.next().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{DIAL_FLAG} was given without an address"),
            )
        })?;
        return dial_back(&addr);
    }
    from_fd_three()
}

/// Answer every call on `channel` with `handler` until the host closes it.
pub fn serve_on<C, H>(channel: &mut C, mut handler: H) -> io::Result<()>
where
    C: Read + Write + ?Sized,
    H: FnMut(&str, Option<rmpv::Value>) -> Answer,
{
    answer_each(channel, |target, args| (handler(target, args), true))
}

/// [`serve_scoped`], over a stream obtained some other way.
pub fn serve_scoped_on<C, I, H>(channel: &mut C, init: I) -> io::Result<()>
where
    C: Read + Write + ?Sized,
    I: FnOnce(Option<rmpv::Value>) -> Result<H, PluginError>,
    H: FnMut(&str, Option<rmpv::Value>) -> Answer,
{
    let mut init = Some(init);
    let mut handler: Option<H> = None;
    let mut refused: Option<String> = None;
    answer_each(channel, |target, args| {
        if let Some(handler) = handler.as_mut() {
            return (handler(target, args), true);
        }
        let Some(init) = init.take() else {
            // Unreachable while a refusal stops the loop, and answered
            // rather than assumed so.
            return (
                Err(PluginError::declined("no_scope", "the scope was refused")),
                false,
            );
        };
        // The hello carries the scope and is answered for itself. Any
        // other first call is a host that greets nobody: no scope, and
        // the call is the handler's to answer.
        let greeted = target == HELLO_TARGET;
        let scope = if greeted {
            frame::hello_scope(args.clone())
        } else {
            None
        };
        match init(scope) {
            Ok(built) => {
                let built = handler.insert(built);
                if greeted {
                    (Ok(rmpv::Value::Nil), true)
                } else {
                    (built(target, args), true)
                }
            }
            Err(error) => {
                refused = Some(format!("{}: {}", error.code, error.message));
                (Err(error), false)
            }
        }
    })?;
    match refused {
        None => Ok(()),
        Some(why) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("the scope this plugin was handed will not do: {why}"),
        )),
    }
}

// depth: the frame loop

/// Read calls off `channel` and write back what `answer` says to each,
/// until the host closes the stream or `answer` says to stop (`false`).
fn answer_each<C, F>(channel: &mut C, mut answer: F) -> io::Result<()>
where
    C: Read + Write + ?Sized,
    F: FnMut(&str, Option<rmpv::Value>) -> (Answer, bool),
{
    let mut pending = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        // Every whole frame already read, before reading again: the host
        // may put several calls on the stream in one write.
        loop {
            let (request, used) = match frame::decode::<Request>(&pending) {
                Ok(Some(frame)) => frame,
                Ok(None) => break,
                Err(e) => return Err(io::Error::new(io::ErrorKind::InvalidData, e.to_string())),
            };
            pending.drain(..used);
            let (answer, go_on) = answer(&request.target, request.args);
            let body = match answer {
                Ok(value) => ReplyBody::Ok { value },
                Err(error) => ReplyBody::Err { error },
            };
            let reply = Reply {
                version: PROTOCOL_VERSION,
                id: request.id,
                is_final: true,
                body,
            };
            let bytes = frame::encode(&reply)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
            channel.write_all(&bytes)?;
            channel.flush()?;
            if !go_on {
                return Ok(());
            }
        }
        match channel.read(&mut chunk)? {
            0 => return Ok(()),
            n => pending.extend_from_slice(&chunk[..n]),
        }
    }
}

// depth: the two ways in

/// The `spawn` transport: dial the address the host listens on and prove
/// who we are before any frame.
fn dial_back(addr: &str) -> io::Result<Box<dyn Stream>> {
    let secret = std::env::var(SECRET_ENV).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("the host dialed this plugin but set no {SECRET_ENV}"),
        )
    })?;
    let mut stream = std::net::TcpStream::connect(addr)?;
    // The secret first, raw, before any frame: the host reads exactly
    // this many bytes and will not look at a frame until it matches.
    stream.write_all(secret.as_bytes())?;
    stream.flush()?;
    Ok(Box::new(stream))
}

/// The `process` transport: the host put the channel on fd 3 before exec
/// (`process::PLUGIN_FD`).
#[cfg(unix)]
fn from_fd_three() -> io::Result<Box<dyn Stream>> {
    use std::os::unix::io::FromRawFd;
    // SAFETY: the host `dup2`'d the plugin's end of a socketpair onto fd 3
    // before exec, and nothing else in this process owns it.
    Ok(Box::new(unsafe {
        std::fs::File::from_raw_fd(crate::process::PLUGIN_FD)
    }))
}

/// There is no fd 3 off unix, so a host that started a plugin without
/// telling it where to dial has made a mistake worth naming.
#[cfg(not(unix))]
fn from_fd_three() -> io::Result<Box<dyn Stream>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        format!(
            "this plugin was started with no {DIAL_FLAG}, and there is no fd 3 on this \
             platform to fall back to"
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::ErrorClass;

    /// A stream with the host's bytes already in it, keeping what the
    /// plugin wrote back.
    struct Canned {
        from_host: io::Cursor<Vec<u8>>,
        to_host: Vec<u8>,
    }

    impl Read for Canned {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.from_host.read(buf)
        }
    }

    impl Write for Canned {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.to_host.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn request(id: u64, target: &str, args: Option<rmpv::Value>) -> Vec<u8> {
        frame::encode(&Request {
            version: PROTOCOL_VERSION,
            id,
            target: target.into(),
            args,
        })
        .expect("a request encodes")
    }

    fn replies(mut bytes: &[u8]) -> Vec<Reply> {
        let mut out = Vec::new();
        while let Some((reply, used)) = frame::decode::<Reply>(bytes).expect("a reply decodes") {
            out.push(reply);
            bytes = &bytes[used..];
        }
        out
    }

    /// Two calls in one write are both answered, in order, each under the
    /// id it arrived with, and the host closing the stream is the end.
    #[test]
    fn every_call_is_answered_under_its_own_id() {
        let mut from_host = request(7, "greet/hello", Some("ada".into()));
        from_host.extend(request(9, "greet/fail", None));
        let mut channel = Canned {
            from_host: io::Cursor::new(from_host),
            to_host: Vec::new(),
        };

        serve_on(&mut channel, |target, args| match target {
            "greet/hello" => Ok(args.unwrap_or(rmpv::Value::Nil)),
            _ => Err(PluginError::failed("asked_to_fail", "it was asked to")),
        })
        .expect("the host closing the stream is not an error");

        let replies = replies(&channel.to_host);
        assert_eq!(replies.len(), 2);
        assert_eq!(replies[0].id, 7);
        assert!(replies[0].is_final);
        assert_eq!(
            replies[0].body,
            ReplyBody::Ok {
                value: "ada".into()
            }
        );
        assert_eq!(replies[1].id, 9);
        assert_eq!(
            replies[1].body,
            ReplyBody::Err {
                error: PluginError {
                    class: ErrorClass::Plugin,
                    code: "asked_to_fail".into(),
                    message: "it was asked to".into(),
                }
            }
        );
    }

    fn scoped(from_host: Vec<u8>) -> (io::Result<()>, Vec<Reply>) {
        let mut channel = Canned {
            from_host: io::Cursor::new(from_host),
            to_host: Vec::new(),
        };
        let served = serve_scoped_on(&mut channel, |scope| {
            let word = match scope {
                None => "hello".to_string(),
                Some(scope) => scope
                    .as_str()
                    .ok_or_else(|| PluginError::declined("bad_scope", "the scope is one word"))?
                    .to_string(),
            };
            Ok(move |_: &str, _: Option<rmpv::Value>| Ok(word.as_str().into()))
        });
        (served, replies(&channel.to_host))
    }

    /// The hello is answered for itself, and the handler it built answers
    /// what follows with the scope it was built from.
    #[test]
    fn a_scope_builds_the_handler_before_the_first_call() {
        let scope = rmpv::Value::from("good day");
        let mut from_host = request(1, HELLO_TARGET, Some(frame::hello("greet", Some(&scope))));
        from_host.extend(request(2, "greet/word", None));
        let (served, replies) = scoped(from_host);
        served.expect("the host closing the stream is not an error");
        assert_eq!(replies.len(), 2);
        assert_eq!(
            replies[0].body,
            ReplyBody::Ok {
                value: rmpv::Value::Nil
            }
        );
        assert_eq!(
            replies[1].body,
            ReplyBody::Ok {
                value: "good day".into()
            }
        );
    }

    /// A host that sends no hello has no scope to hand over, and the
    /// first call is still answered.
    #[test]
    fn a_host_that_greets_nobody_is_served_with_no_scope() {
        let (served, replies) = scoped(request(4, "greet/word", None));
        served.expect("served");
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].id, 4);
        assert_eq!(
            replies[0].body,
            ReplyBody::Ok {
                value: "hello".into()
            }
        );
    }

    /// A scope that will not do is refused to the host in the plugin's
    /// words, and nothing after it is answered.
    #[test]
    fn a_refused_scope_is_said_and_ends_the_plugin() {
        let scope = rmpv::Value::from(5);
        let mut from_host = request(1, HELLO_TARGET, Some(frame::hello("greet", Some(&scope))));
        from_host.extend(request(2, "greet/word", None));
        let (served, replies) = scoped(from_host);
        let err = served.expect_err("a refusal");
        assert!(err.to_string().contains("bad_scope"), "{err}");
        assert_eq!(replies.len(), 1);
        assert_eq!(
            replies[0].body,
            ReplyBody::Err {
                error: PluginError::declined("bad_scope", "the scope is one word")
            }
        );
    }

    /// Bytes that are not a frame end the plugin with an error that says
    /// so, rather than a guess at where the next frame starts.
    #[test]
    fn a_stream_that_is_not_frames_is_an_error() {
        let mut channel = Canned {
            from_host: io::Cursor::new(vec![0xff, 0xff, 0xff, 0xf0, 0x01, 0x02]),
            to_host: Vec::new(),
        };
        let err = serve_on(&mut channel, |_, _| Ok(rmpv::Value::Nil)).expect_err("a refusal");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(channel.to_host.is_empty());
    }
}
