//! The plugin's side of the channel: obtain the stream, answer the calls.
//!
//! ## surface block
//!
//! - Entry points: [`serve`], which is a plugin's whole `main`: it obtains
//!   the stream the host offered and answers each call with a handler.
//!   [`serve_with`] is the same for a plugin whose manifest declares a
//!   scope or pushes: the handler is built from the host's [`Hello`], or
//!   the scope is refused. [`Pusher`] is how such a plugin says something
//!   unprompted. [`connect`] is the first half alone, for a plugin that
//!   drives its own loop, and [`serve_on`] and [`serve_with_on`] the
//!   second, over a [`Connection`] obtained some other way. [`run`] is
//!   [`serve_with`] for a plugin that ships as a program of its own: it
//!   also answers [`MANIFEST_FLAG`] by printing the manifest an [`About`]
//!   describes. A plugin that is a `Connector` uses `served::run` instead.
//! - Configurable values: [`MANIFEST_FLAG`]. Where to dial and the secret
//!   to present are the host's, handed over as [`DIAL_FLAG`] and
//!   [`SECRET_ENV`].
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
//! loop over [`connect`], or is written as a `Connector` and served by
//! `served`, which answers each call on a thread of its own.
//!
//! A push is the exception to "one at a time", and the reason the stream
//! is held as two halves: something a plugin says unprompted is said from
//! whichever thread noticed it, while the loop is waiting on a read. The
//! writing half is shared and locked for a whole frame, so a push and a
//! reply never interleave.

use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};

use crate::frame::{
    self, PluginError, Push, Reply, ReplyBody, Request, HELLO_TARGET, PROTOCOL_VERSION,
};
use crate::spawn::{DIAL_FLAG, SECRET_ENV};

/// What a handler answers one call with: the value the guest receives, or
/// the failure it reads. Never `denied`, which is the dispatcher's word
/// and was decided before the call reached the plugin.
pub type Answer = Result<rmpv::Value, PluginError>;

/// What a plugin's program is run with to print its manifest and exit,
/// instead of serving.
pub const MANIFEST_FLAG: &str = "--manifest";

/// The writing half of the stream, shared by the replies and the pushes.
pub(crate) type Writer = Arc<Mutex<Box<dyn Write + Send>>>;

/// The byte stream to the host, whichever way it was obtained.
///
/// `Read` and `Write`, for a plugin that drives its own loop over raw
/// frames. Each `write` takes the lock for itself alone, so a plugin that
/// also pushes from another thread writes whole frames in one call.
pub struct Connection {
    pub(crate) reader: Box<dyn Read + Send>,
    pub(crate) writer: Writer,
}

/// What a plugin says about itself, which is what its manifest states.
///
/// A plugin that ships as a program knows these three things and one more
/// that only the installed copy knows: where it is. [`About::manifest`]
/// puts them together, so nobody writes an absolute path by hand.
pub struct About {
    /// The family it answers: `greet` in `greet/hello`.
    pub family: &'static str,
    /// Whether a deployment may write it a scope (`"wiring": {"takes":
    /// "own"}`). A plugin that says so is handed the scope, or told there
    /// is none, before any call.
    pub takes_scope: bool,
    /// Whether it says things unprompted (`"pushes": true`).
    pub pushes: bool,
}

impl About {
    /// The manifest for this copy of the plugin: the `spawn` transport,
    /// and `exec` naming the running program by its absolute path.
    pub fn manifest(&self) -> io::Result<String> {
        let exec = std::env::current_exe()?;
        let exec = exec.to_str().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "this program's own path is not UTF-8, and a manifest is JSON",
            )
        })?;
        let mut manifest = serde_json::json!({
            "family": self.family,
            "transport": "spawn",
            "exec": exec,
        });
        if self.takes_scope {
            manifest["wiring"] = serde_json::json!({ "takes": "own" });
        }
        if self.pushes {
            manifest["pushes"] = true.into();
        }
        serde_json::to_string_pretty(&manifest)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))
    }
}

/// Whether this process was started to print its manifest
/// ([`MANIFEST_FLAG`]), and if so, print it.
pub(crate) fn printed_manifest(about: &About) -> io::Result<bool> {
    if !std::env::args().any(|a| a == MANIFEST_FLAG) {
        return Ok(false);
    }
    println!("{}", about.manifest()?);
    Ok(true)
}

/// What the host said before any call: the scope the deployment wrote for
/// this plugin, and whether the host listens for what it says unprompted.
pub struct Hello {
    /// The `scope` of this plugin's `plugins` entry, as the deployment
    /// wrote it. `None` when it wrote none, or when the manifest does not
    /// say this plugin takes one.
    pub scope: Option<rmpv::Value>,
    /// How to say something unprompted, when the manifest says
    /// `"pushes": true` and the host listens. `None` otherwise, and then
    /// nothing may be pushed: a host that does not listen reads a push as
    /// a broken stream.
    pub push: Option<Pusher>,
}

/// How a plugin says something unprompted to the node its process belongs
/// to. Cheap to clone and safe to use from any thread.
#[derive(Clone)]
pub struct Pusher {
    pub(crate) writer: Writer,
}

impl Pusher {
    /// Put `message` on one of the node's queues, by the name the node
    /// declared it under. This is what wakes a node parked waiting on it.
    pub fn notice(&self, queue: &str, message: rmpv::Value) -> io::Result<()> {
        send(&self.writer, &Push::notice(queue, message))
    }

    /// Say that what the node exists to serve has ended. The runtime ends
    /// the node and tells its parent `why`.
    pub fn ended(&self, why: &str) -> io::Result<()> {
        send(&self.writer, &Push::ended(why))
    }
}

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

/// Be a plugin whose manifest declares a scope (`"wiring": {"takes":
/// "own"}`) or pushes (`"pushes": true`): obtain the stream, then build
/// the handler from what the host said first.
///
/// `init` is given the [`Hello`] and answers with the handler every later
/// call reaches, or with why the scope will not do. A refusal is sent to
/// the host, which answers every guest's call with it, and ends the
/// plugin with an `Err` saying the same.
///
/// A host that sends no hello, as diluvium's own does, has no scope to
/// hand over and listens for no pushes: `init` is then given an empty
/// [`Hello`] on the first call.
pub fn serve_with<I, H>(init: I) -> io::Result<()>
where
    I: FnOnce(Hello) -> Result<H, PluginError>,
    H: FnMut(&str, Option<rmpv::Value>) -> Answer,
{
    serve_with_on(&mut connect()?, init)
}

/// Be a plugin that ships as a program of its own: print the manifest
/// when run with [`MANIFEST_FLAG`], and otherwise [`serve_with`].
///
/// ```sh
/// drt-plugin-greet --manifest > greet.plugin.json
/// ```
///
/// is how a deployment gets a manifest whose `exec` is right for the
/// machine it is on.
pub fn run<I, H>(about: &About, init: I) -> io::Result<()>
where
    I: FnOnce(Hello) -> Result<H, PluginError>,
    H: FnMut(&str, Option<rmpv::Value>) -> Answer,
{
    if printed_manifest(about)? {
        return Ok(());
    }
    serve_with(init)
}

/// Obtain the stream the host offered this process.
pub fn connect() -> io::Result<Connection> {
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

impl Connection {
    /// A connection over two halves obtained some other way.
    pub fn new(reader: impl Read + Send + 'static, writer: impl Write + Send + 'static) -> Self {
        Connection {
            reader: Box::new(reader),
            writer: Arc::new(Mutex::new(Box::new(writer))),
        }
    }
}

/// Answer every call on `connection` with `handler` until the host closes
/// it.
pub fn serve_on<H>(connection: &mut Connection, mut handler: H) -> io::Result<()>
where
    H: FnMut(&str, Option<rmpv::Value>) -> Answer,
{
    answer_each(connection, |target, args| (handler(target, args), true))
}

/// [`serve_with`], over a connection obtained some other way.
pub fn serve_with_on<I, H>(connection: &mut Connection, init: I) -> io::Result<()>
where
    I: FnOnce(Hello) -> Result<H, PluginError>,
    H: FnMut(&str, Option<rmpv::Value>) -> Answer,
{
    let writer = connection.writer.clone();
    let mut init = Some(init);
    let mut handler: Option<H> = None;
    let mut refused: Option<String> = None;
    answer_each(connection, |target, args| {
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
        // The hello is answered for itself. Any other first call is a
        // host that greets nobody: no scope, no pushes, and the call is
        // the handler's to answer.
        let greeted = target == HELLO_TARGET;
        let hello = if greeted {
            Hello {
                push: frame::hello_push(args.as_ref()).then(|| Pusher {
                    writer: writer.clone(),
                }),
                scope: frame::hello_scope(args.clone()),
            }
        } else {
            Hello {
                scope: None,
                push: None,
            }
        };
        match init(hello) {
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

/// Read calls off `connection` and write back what `answer` says to each,
/// until the host closes the stream or `answer` says to stop (`false`).
fn answer_each<F>(connection: &mut Connection, mut answer: F) -> io::Result<()>
where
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
            send(
                &connection.writer,
                &Reply {
                    version: PROTOCOL_VERSION,
                    id: request.id,
                    is_final: true,
                    body,
                },
            )?;
            if !go_on {
                return Ok(());
            }
        }
        match connection.reader.read(&mut chunk)? {
            0 => return Ok(()),
            n => pending.extend_from_slice(&chunk[..n]),
        }
    }
}

/// One whole frame onto the shared writer, under its lock from the first
/// byte to the flush, so a reply and a push never interleave.
pub(crate) fn send<T: serde::Serialize>(writer: &Writer, frame: &T) -> io::Result<()> {
    let bytes = frame::encode(frame)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    let mut writer = writer.lock().map_err(|_| poisoned())?;
    writer.write_all(&bytes)?;
    writer.flush()
}

fn poisoned() -> io::Error {
    io::Error::other("a thread of this plugin panicked while writing to the host")
}

impl Read for Connection {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reader.read(buf)
    }
}

impl Write for Connection {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.writer.lock().map_err(|_| poisoned())?.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.writer.lock().map_err(|_| poisoned())?.flush()
    }
}

// depth: the two ways in

/// The `spawn` transport: dial the address the host listens on and prove
/// who we are before any frame.
fn dial_back(addr: &str) -> io::Result<Connection> {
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
    Ok(Connection::new(stream.try_clone()?, stream))
}

/// The `process` transport: the host put the channel on fd 3 before exec
/// (`process::PLUGIN_FD`).
#[cfg(unix)]
fn from_fd_three() -> io::Result<Connection> {
    use std::os::unix::io::FromRawFd;
    // SAFETY: the host `dup2`'d the plugin's end of a socketpair onto fd 3
    // before exec, and nothing else in this process owns it.
    let channel = unsafe { std::fs::File::from_raw_fd(crate::process::PLUGIN_FD) };
    Ok(Connection::new(channel.try_clone()?, channel))
}

/// There is no fd 3 off unix, so a host that started a plugin without
/// telling it where to dial has made a mistake worth naming.
#[cfg(not(unix))]
fn from_fd_three() -> io::Result<Connection> {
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
    use crate::frame::{ErrorClass, FromPlugin};

    /// What the plugin wrote back, kept where the test can read it.
    #[derive(Clone, Default)]
    struct ToHost(Arc<Mutex<Vec<u8>>>);

    impl Write for ToHost {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn the_manifest_a_plugin_prints_is_one_the_host_reads() {
        let about = About {
            family: "greet",
            takes_scope: true,
            pushes: true,
        };
        let manifest = crate::manifest::Manifest::parse(about.manifest().unwrap().as_bytes())
            .expect("the host reads it");
        assert_eq!(manifest.family, "greet");
        assert_eq!(manifest.transport, crate::manifest::Transport::Spawn);
        assert_eq!(manifest.wiring, crate::manifest::Wiring::Own);
        assert!(manifest.pushes);
        // `exec` is this program, by the absolute path the host insists on.
        let exec = manifest.exec.expect("an exec");
        assert_eq!(
            std::path::Path::new(&exec),
            std::env::current_exe().unwrap()
        );

        // And a plugin that takes nothing and says nothing declares neither.
        let plain = About {
            family: "greet",
            takes_scope: false,
            pushes: false,
        };
        let manifest =
            crate::manifest::Manifest::parse(plain.manifest().unwrap().as_bytes()).unwrap();
        assert_eq!(manifest.wiring, crate::manifest::Wiring::None);
        assert!(!manifest.pushes);
    }

    /// A connection with the host's bytes already in it.
    fn canned(from_host: Vec<u8>) -> (Connection, ToHost) {
        let to_host = ToHost::default();
        (
            Connection::new(io::Cursor::new(from_host), to_host.clone()),
            to_host,
        )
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

    /// Every frame the plugin sent, in order.
    fn sent(to_host: &ToHost) -> Vec<FromPlugin> {
        let bytes = to_host.0.lock().unwrap().clone();
        let mut out = Vec::new();
        let mut at = 0;
        while let Some((frame, used)) =
            frame::decode_from_plugin(&bytes[at..]).expect("a frame decodes")
        {
            out.push(frame);
            at += used;
        }
        out
    }

    fn replies(to_host: &ToHost) -> Vec<Reply> {
        sent(to_host)
            .into_iter()
            .map(|frame| match frame {
                FromPlugin::Reply(reply) => reply,
                FromPlugin::Push(push) => panic!("a push nobody expected: {push:?}"),
            })
            .collect()
    }

    /// Two calls in one write are both answered, in order, each under the
    /// id it arrived with, and the host closing the stream is the end.
    #[test]
    fn every_call_is_answered_under_its_own_id() {
        let mut from_host = request(7, "greet/hello", Some("ada".into()));
        from_host.extend(request(9, "greet/fail", None));
        let (mut connection, to_host) = canned(from_host);

        serve_on(&mut connection, |target, args| match target {
            "greet/hello" => Ok(args.unwrap_or(rmpv::Value::Nil)),
            _ => Err(PluginError::failed("asked_to_fail", "it was asked to")),
        })
        .expect("the host closing the stream is not an error");

        let replies = replies(&to_host);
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

    /// A plugin that greets with the one word its scope is, `hello` when
    /// it has none.
    fn greeter(from_host: Vec<u8>) -> (io::Result<()>, Vec<Reply>) {
        let (mut connection, to_host) = canned(from_host);
        let served = serve_with_on(&mut connection, |hello: Hello| {
            let word = match hello.scope {
                None => "hello".to_string(),
                Some(scope) => scope
                    .as_str()
                    .ok_or_else(|| PluginError::declined("bad_scope", "the scope is one word"))?
                    .to_string(),
            };
            Ok(move |_: &str, _: Option<rmpv::Value>| Ok(word.as_str().into()))
        });
        (served, replies(&to_host))
    }

    /// The hello is answered for itself, and the handler it built answers
    /// what follows with the scope it was built from.
    #[test]
    fn a_scope_builds_the_handler_before_the_first_call() {
        let scope = rmpv::Value::from("good day");
        let mut from_host = request(
            1,
            HELLO_TARGET,
            Some(frame::hello("greet", Some(&scope), false)),
        );
        from_host.extend(request(2, "greet/word", None));
        let (served, replies) = greeter(from_host);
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
        let (served, replies) = greeter(request(4, "greet/word", None));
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
        let mut from_host = request(
            1,
            HELLO_TARGET,
            Some(frame::hello("greet", Some(&scope), false)),
        );
        from_host.extend(request(2, "greet/word", None));
        let (served, replies) = greeter(from_host);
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

    /// A plugin is handed a way to push exactly when the host says it
    /// listens, and what it pushes is a whole frame beside its replies.
    #[test]
    fn a_plugin_pushes_only_to_a_host_that_listens() {
        let pushing = |listens: bool| {
            let mut from_host = request(1, HELLO_TARGET, Some(frame::hello("can", None, listens)));
            from_host.extend(request(2, "can/watch", None));
            let (mut connection, to_host) = canned(from_host);
            serve_with_on(&mut connection, |hello: Hello| {
                Ok(move |_: &str, _: Option<rmpv::Value>| match &hello.push {
                    Some(push) => {
                        push.notice("frames", "one".into())
                            .expect("a push is written");
                        push.ended("the bus went away").expect("a push is written");
                        Ok(true.into())
                    }
                    None => Ok(false.into()),
                })
            })
            .expect("served");
            sent(&to_host)
        };

        let said = pushing(true);
        assert_eq!(said.len(), 4, "{said:?}");
        assert_eq!(
            said[1],
            FromPlugin::Push(Push::notice("frames", "one".into()))
        );
        assert_eq!(said[2], FromPlugin::Push(Push::ended("the bus went away")));
        assert!(matches!(&said[3], FromPlugin::Reply(r) if r.id == 2));

        let said = pushing(false);
        assert_eq!(said.len(), 2, "no push to a host that is not listening");
    }

    /// Bytes that are not a frame end the plugin with an error that says
    /// so, rather than a guess at where the next frame starts.
    #[test]
    fn a_stream_that_is_not_frames_is_an_error() {
        let (mut connection, to_host) = canned(vec![0xff, 0xff, 0xff, 0xf0, 0x01, 0x02]);
        let err = serve_on(&mut connection, |_, _| Ok(rmpv::Value::Nil)).expect_err("a refusal");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(to_host.0.lock().unwrap().is_empty());
    }
}
