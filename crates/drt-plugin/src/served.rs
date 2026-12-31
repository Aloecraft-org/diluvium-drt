//! A connector, served as a plugin: the trait a builtin implements, put
//! behind the frames.
//!
//! ## surface block
//!
//! - Entry points: [`run`], which is the whole `main` of a plugin that is a
//!   [`Connector`]: it prints the manifest when asked to and otherwise
//!   serves. [`serve_connector`] is the serving alone, and
//!   [`serve_connector_on`] the same over a [`Connection`] obtained some
//!   other way.
//! - Configurable values: [`REPOLL`], how long a waiting call sleeps
//!   between looks at a connector that did not wake it; [`PUSH_EVERY`],
//!   how often the connector is asked what it has to say unprompted.
//! - Fan-out: none. Every call goes to the one connector, as [`OWNER`].
//!
//! # Why this is here
//!
//! A connector written for this binary and a plugin answer the same thing,
//! a call with a value or a failure, and differed only in who drove them:
//! the dispatcher polls a connector's future, and a plugin's handler
//! returned. This is the driver, so a family is written once as a
//! [`Connector`] and where it runs is a packaging decision.
//!
//! # What crosses, and what does not
//!
//! - **Calls**, each on its own thread, so one that waits (a `recv` with
//!   nothing to read) does not hold up the next. How many run at once is
//!   the host's bound, the manifest's `max_inflight`.
//! - **The wiring scope.** The host's hello carries it; `wire` builds the
//!   connector from it, the connector's own [`ScopeType`] judges it, and
//!   every call is then handed it, as a builtin's calls are. A scope that
//!   will not do is refused in the connector's words.
//! - **Notices and endings**, as pushes, when the manifest says `"pushes":
//!   true` and the host listens. Otherwise they are not asked for.
//! - **Not grant scopes.** [`Asker::grants`] is empty here: the frames
//!   carry a call and its arguments, and what the calling instance was
//!   granted stays in the host. A connector that narrows a call by its
//!   grants cannot be served this way yet.
//! - **Not the caller.** One plugin process belongs to one instance, so
//!   inside it there is one caller, [`OWNER`].
//! - **Not `timeout`.** A [`CallError`] that says the host stopped waiting
//!   arrives as an `error` with the same words.
//!
//! [`ScopeType`]: drt_caps::ScopeType
//! [`CallError`]: drt_connector::CallError

use std::future::Future;
use std::io::{self, Read};
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};
use std::time::Duration;

use drt_caps::Scope;
use drt_connector::{Asker, Caller, Connector};

use crate::frame::{self, PluginError, Reply, ReplyBody, Request, HELLO_TARGET, PROTOCOL_VERSION};
use crate::plugin::{self, About, Connection, Pusher, Writer};

/// How long a waiting call sleeps before it looks at its future again
/// without having been woken. A connector that wakes its caller is
/// answered at once; one that expects to be polled is answered within
/// this.
pub const REPOLL: Duration = Duration::from_millis(5);

/// How often the connector is asked for its notices and endings.
pub const PUSH_EVERY: Duration = Duration::from_millis(20);

/// Who every call is made as. A plugin's process belongs to one instance,
/// which is this process's whole world.
pub const OWNER: Caller = Caller::Root;

/// Be a plugin that is a [`Connector`] and ships as a program of its own:
/// print the manifest when run with [`plugin::MANIFEST_FLAG`], and
/// otherwise [`serve_connector`].
pub fn run<W>(about: &About, wire: W) -> io::Result<()>
where
    W: FnOnce(Option<&Scope>) -> Result<Arc<dyn Connector>, String>,
{
    if plugin::printed_manifest(about)? {
        return Ok(());
    }
    serve_connector(wire)
}

/// Obtain the stream the host offered and serve the connector `wire`
/// builds, until the host closes it.
///
/// `wire` is given the scope the deployment wrote for this plugin, or
/// `None` when it wrote none, and answers with the connector or with why
/// that scope will not do. It is what a builtin's row in `drt`'s own table
/// does, so the two can be the same function.
pub fn serve_connector<W>(wire: W) -> io::Result<()>
where
    W: FnOnce(Option<&Scope>) -> Result<Arc<dyn Connector>, String>,
{
    serve_connector_on(&mut plugin::connect()?, wire)
}

/// [`serve_connector`], over a connection obtained some other way.
pub fn serve_connector_on<W>(connection: &mut Connection, wire: W) -> io::Result<()>
where
    W: FnOnce(Option<&Scope>) -> Result<Arc<dyn Connector>, String>,
{
    let writer = connection.writer.clone();
    let mut wire = Some(wire);
    let mut serving: Option<Serving> = None;
    let mut pending = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        loop {
            let (request, used) = match frame::decode::<Request>(&pending) {
                Ok(Some(frame)) => frame,
                Ok(None) => break,
                Err(e) => return Err(io::Error::new(io::ErrorKind::InvalidData, e.to_string())),
            };
            pending.drain(..used);
            let Request {
                id, target, args, ..
            } = request;
            if let Some(serving) = &serving {
                serving.answer(id, target, args);
                continue;
            }
            // The first frame. A hello is answered for itself; any other
            // call is a host that greets nobody (diluvium's own), so there
            // is no scope and nobody listening for a push.
            let greeted = target == HELLO_TARGET;
            let (scope, listens) = if greeted {
                (
                    frame::hello_scope(args.clone()).map(Scope),
                    frame::hello_push(args.as_ref()),
                )
            } else {
                (None, false)
            };
            let wired = wire
                .take()
                .ok_or_else(|| "the scope was refused".to_string())
                .and_then(|wire| wire(scope.as_ref()))
                .and_then(|c| c.scope_type().validate(scope.as_ref()).map(|()| c));
            match wired {
                Ok(connector) => {
                    let started = Serving::start(connector, scope, listens, writer.clone());
                    if greeted {
                        reply(&writer, id, Ok(rmpv::Value::Nil))?;
                    } else {
                        started.answer(id, target, args);
                    }
                    serving = Some(started);
                }
                Err(why) => {
                    // The connector's sentence, with no code in front
                    // of it, as its call failures are.
                    reply(&writer, id, Err(PluginError::declined("", why.clone())))?;
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("the scope this plugin was handed will not do: {why}"),
                    ));
                }
            }
        }
        match connection.reader.read(&mut chunk)? {
            0 => break,
            n => pending.extend_from_slice(&chunk[..n]),
        }
    }
    if let Some(serving) = serving {
        serving.finish();
    }
    Ok(())
}

// depth: one connector, being served

/// The connector, what its calls are handed, and the push pump running
/// beside the read loop.
struct Serving {
    connector: Arc<dyn Connector>,
    scope: Arc<Option<Scope>>,
    writer: Writer,
    pump: Option<Pump>,
}

struct Pump {
    stop: Arc<AtomicBool>,
    thread: thread::JoinHandle<()>,
}

impl Serving {
    fn start(
        connector: Arc<dyn Connector>,
        scope: Option<Scope>,
        listens: bool,
        writer: Writer,
    ) -> Serving {
        let pump = listens.then(|| Pump::start(connector.clone(), writer.clone()));
        Serving {
            connector,
            scope: Arc::new(scope),
            writer,
            pump,
        }
    }

    /// Answer one call on a thread of its own, so a call that waits holds
    /// up nothing behind it.
    fn answer(&self, id: u64, target: String, args: Option<rmpv::Value>) {
        let connector = self.connector.clone();
        let scope = self.scope.clone();
        let writer = self.writer.clone();
        let call = move || {
            let asker = Asker {
                caller: OWNER,
                grants: &[],
                unscoped: false,
            };
            let called = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                block_on(connector.call_as(&asker, &target, args, scope.as_ref().as_ref()))
            }));
            let answer = match called {
                // No code of its own: a builtin's failure is a sentence,
                // and the host hands a sentence with no code over as it is.
                Ok(result) => result.map_err(|e| PluginError::failed("", e.detail)),
                Err(_) => Err(PluginError::failed(
                    "panicked",
                    format!("the plugin panicked answering '{target}'"),
                )),
            };
            // A host that has gone is nobody to tell.
            let _ = reply(&writer, id, answer);
        };
        if let Err(e) = thread::Builder::new().name("call".into()).spawn(call) {
            let _ = reply(
                &self.writer,
                id,
                Err(PluginError::failed(
                    "no_thread",
                    format!("the plugin could not start a thread for the call: {e}"),
                )),
            );
        }
    }

    /// The host closed the stream, so nobody is left to answer: the
    /// connector is told its owner is gone, which is what closes whatever
    /// it held. A call still running is not waited for.
    fn finish(self) {
        if let Some(pump) = self.pump {
            pump.stop.store(true, Ordering::Relaxed);
            let _ = pump.thread.join();
        }
        self.connector.release(&OWNER);
        self.connector.finish();
    }
}

impl Pump {
    /// Ask the connector what it has to say unprompted, every
    /// [`PUSH_EVERY`], and say it. A connector addresses a notice to an
    /// owner; here there is one, so every notice is the node's.
    fn start(connector: Arc<dyn Connector>, writer: Writer) -> Pump {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let pusher = Pusher { writer };
        let thread = thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                for notice in connector.notices() {
                    if pusher.notice(&notice.queue, notice.message).is_err() {
                        return;
                    }
                }
                for (_, why) in connector.ended() {
                    if pusher.ended(&why).is_err() {
                        return;
                    }
                }
                thread::sleep(PUSH_EVERY);
            }
        });
        Pump { stop, thread }
    }
}

fn reply(writer: &Writer, id: u64, answer: plugin::Answer) -> io::Result<()> {
    let body = match answer {
        Ok(value) => ReplyBody::Ok { value },
        Err(error) => ReplyBody::Err { error },
    };
    plugin::send(
        writer,
        &Reply {
            version: PROTOCOL_VERSION,
            id,
            is_final: true,
            body,
        },
    )
}

// depth: driving a future on a plain thread

/// Wakes the thread that is waiting on a call.
struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// Drive `future` to its answer on this thread. Woken when the connector
/// wakes it, and looking again every [`REPOLL`] regardless: the host
/// drives connectors by polling, so one may never wake anybody.
fn block_on<F: Future>(future: F) -> F::Output {
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
            return output;
        }
        thread::park_timeout(REPOLL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{ErrorClass, FromPlugin, PushBody};
    use drt_connector::{CallError, CallResult, Notice};
    use std::io::Write;
    use std::sync::{mpsc, Mutex};
    use std::time::Instant;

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

    impl ToHost {
        /// Every frame the plugin has sent so far, in order.
        fn sent(&self) -> Vec<FromPlugin> {
            let bytes = self.0.lock().unwrap().clone();
            let mut at = 0;
            let mut frames = Vec::new();
            while let Some((frame, used)) = frame::decode_from_plugin(&bytes[at..]).unwrap() {
                frames.push(frame);
                at += used;
            }
            frames
        }

        /// Wait until the plugin has sent a frame `wanted` accepts.
        fn wait_for<T>(&self, wanted: impl Fn(&FromPlugin) -> Option<T>) -> T {
            let until = Instant::now() + Duration::from_secs(10);
            loop {
                if let Some(found) = self.sent().iter().find_map(&wanted) {
                    return found;
                }
                assert!(Instant::now() < until, "the plugin never sent it");
                thread::sleep(Duration::from_millis(2));
            }
        }

        fn reply_to(&self, id: u64) -> ReplyBody {
            self.wait_for(|f| match f {
                FromPlugin::Reply(r) if r.id == id => Some(r.body.clone()),
                _ => None,
            })
        }
    }

    /// The host's end: bytes arrive when the test sends them, and the
    /// stream closes when the test drops the sender.
    struct FromHost(mpsc::Receiver<Vec<u8>>, Vec<u8>);

    impl Read for FromHost {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.1.is_empty() {
                match self.0.recv() {
                    Ok(bytes) => self.1 = bytes,
                    Err(_) => return Ok(0),
                }
            }
            let n = buf.len().min(self.1.len());
            buf[..n].copy_from_slice(&self.1[..n]);
            self.1.drain(..n);
            Ok(n)
        }
    }

    fn request(id: u64, target: &str, args: Option<rmpv::Value>) -> Vec<u8> {
        frame::encode(&Request {
            version: PROTOCOL_VERSION,
            id,
            target: target.into(),
            args,
        })
        .unwrap()
    }

    /// A connector with one call that waits until another call lets it go,
    /// and something to say unprompted.
    #[derive(Default)]
    struct Gate {
        open: AtomicBool,
        said: Mutex<Vec<Notice>>,
        released: AtomicBool,
    }

    struct WordScope;

    impl drt_caps::ScopeType for WordScope {
        fn describe(&self) -> &str {
            "a word"
        }
        fn validate(&self, scope: Option<&Scope>) -> Result<(), String> {
            match scope {
                Some(Scope(rmpv::Value::String(_))) | None => Ok(()),
                Some(_) => Err("the scope is a word".into()),
            }
        }
    }

    #[async_trait::async_trait]
    impl Connector for Gate {
        fn scope_type(&self) -> Box<dyn drt_caps::ScopeType> {
            Box::new(WordScope)
        }

        async fn call(
            &self,
            call: &str,
            _args: Option<rmpv::Value>,
            scope: Option<&Scope>,
        ) -> CallResult {
            match call {
                // Never wakes anybody: answered only because it is polled.
                "gate/wait" => {
                    std::future::poll_fn(|_| {
                        if self.open.load(Ordering::Relaxed) {
                            Poll::Ready(())
                        } else {
                            Poll::Pending
                        }
                    })
                    .await;
                    Ok("through".into())
                }
                "gate/open" => {
                    self.open.store(true, Ordering::Relaxed);
                    Ok(rmpv::Value::Nil)
                }
                "gate/scope" => Ok(scope.map(|s| s.0.clone()).unwrap_or(rmpv::Value::Nil)),
                "gate/say" => {
                    self.said.lock().unwrap().push(Notice {
                        owner: OWNER,
                        queue: "inbox".into(),
                        message: "hello".into(),
                    });
                    Ok(rmpv::Value::Nil)
                }
                other => Err(CallError::new(format!("'{other}' is not a gate call"))),
            }
        }

        fn notices(&self) -> Vec<Notice> {
            std::mem::take(&mut *self.said.lock().unwrap())
        }

        fn release(&self, _caller: &Caller) -> Vec<String> {
            self.released.store(true, Ordering::Relaxed);
            Vec::new()
        }
    }

    /// Serve a [`Gate`] on a thread; the test holds the host's two ends.
    fn served(
        gate: Arc<Gate>,
    ) -> (
        mpsc::Sender<Vec<u8>>,
        ToHost,
        thread::JoinHandle<io::Result<()>>,
    ) {
        let (to_plugin, from_host) = mpsc::channel();
        let to_host = ToHost::default();
        let mut connection = Connection::new(FromHost(from_host, Vec::new()), to_host.clone());
        let serving = thread::spawn(move || {
            serve_connector_on(&mut connection, |_| Ok(gate as Arc<dyn Connector>))
        });
        (to_plugin, to_host, serving)
    }

    #[test]
    fn a_call_that_waits_does_not_hold_up_the_next() {
        let (host, to_host, serving) = served(Arc::default());
        host.send(request(1, "gate/wait", None)).unwrap();
        host.send(request(2, "gate/open", None)).unwrap();
        // The second call is answered while the first still waits, and is
        // what lets the first go.
        assert!(matches!(to_host.reply_to(2), ReplyBody::Ok { .. }));
        assert_eq!(
            to_host.reply_to(1),
            ReplyBody::Ok {
                value: "through".into()
            }
        );
        drop(host);
        serving.join().unwrap().unwrap();
    }

    #[test]
    fn the_scope_in_the_hello_is_every_calls_scope() {
        let (host, to_host, serving) = served(Arc::default());
        host.send(request(
            1,
            HELLO_TARGET,
            Some(frame::hello("gate", Some(&"sesame".into()), false)),
        ))
        .unwrap();
        assert_eq!(
            to_host.reply_to(1),
            ReplyBody::Ok {
                value: rmpv::Value::Nil
            }
        );
        host.send(request(2, "gate/scope", None)).unwrap();
        assert_eq!(
            to_host.reply_to(2),
            ReplyBody::Ok {
                value: "sesame".into()
            }
        );
        drop(host);
        serving.join().unwrap().unwrap();
    }

    #[test]
    fn a_scope_the_connector_refuses_is_refused_in_its_words() {
        let (host, to_host, serving) = served(Arc::default());
        host.send(request(
            1,
            HELLO_TARGET,
            Some(frame::hello("gate", Some(&7.into()), false)),
        ))
        .unwrap();
        let ReplyBody::Err { error } = to_host.reply_to(1) else {
            panic!("the scope was accepted");
        };
        assert_eq!(error.class, ErrorClass::Capability);
        assert_eq!(error.message, "the scope is a word");
        // And the plugin ends: there is nothing it could serve.
        let ended = serving.join().unwrap().unwrap_err();
        assert!(ended.to_string().contains("the scope is a word"), "{ended}");
        drop(host);
    }

    #[test]
    fn a_host_that_greets_nobody_is_served_with_no_scope() {
        let (host, to_host, serving) = served(Arc::default());
        host.send(request(1, "gate/scope", None)).unwrap();
        assert_eq!(
            to_host.reply_to(1),
            ReplyBody::Ok {
                value: rmpv::Value::Nil
            }
        );
        drop(host);
        serving.join().unwrap().unwrap();
    }

    #[test]
    fn a_failure_crosses_as_the_connectors_sentence() {
        let (host, to_host, serving) = served(Arc::default());
        host.send(request(1, "gate/nothing", None)).unwrap();
        let ReplyBody::Err { error } = to_host.reply_to(1) else {
            panic!("the call was answered");
        };
        assert_eq!(error.class, ErrorClass::Plugin);
        assert_eq!(error.code, "");
        assert_eq!(error.message, "'gate/nothing' is not a gate call");
        drop(host);
        serving.join().unwrap().unwrap();
    }

    #[test]
    fn a_notice_is_pushed_when_the_host_listens() {
        let (host, to_host, serving) = served(Arc::default());
        host.send(request(
            1,
            HELLO_TARGET,
            Some(frame::hello("gate", None, true)),
        ))
        .unwrap();
        host.send(request(2, "gate/say", None)).unwrap();
        let (queue, message) = to_host.wait_for(|f| match f {
            FromPlugin::Push(p) => match &p.body {
                PushBody::Notice { queue, message } => Some((queue.clone(), message.clone())),
                PushBody::Ended(_) => None,
            },
            FromPlugin::Reply(_) => None,
        });
        assert_eq!(queue, "inbox");
        assert_eq!(message, rmpv::Value::from("hello"));
        drop(host);
        serving.join().unwrap().unwrap();
    }

    #[test]
    fn nothing_is_pushed_to_a_host_that_does_not_listen() {
        let gate = Arc::new(Gate::default());
        let (host, to_host, serving) = served(gate.clone());
        host.send(request(1, "gate/say", None)).unwrap();
        assert!(matches!(to_host.reply_to(1), ReplyBody::Ok { .. }));
        drop(host);
        serving.join().unwrap().unwrap();
        assert!(to_host
            .sent()
            .iter()
            .all(|f| matches!(f, FromPlugin::Reply(_))));
        // What it had to say is still its own, and it was told its owner
        // is gone.
        assert_eq!(gate.said.lock().unwrap().len(), 1);
        assert!(gate.released.load(Ordering::Relaxed));
    }
}
