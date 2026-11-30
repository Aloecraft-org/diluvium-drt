//! The echo fixture: a real plugin, for the channel's tests to exec.
//!
//! # Surface
//!
//! Entry point: `main`. Obtains a byte stream, reads frames from it,
//! answers on it, and exits when the host closes it.
//!
//! Configurable values: none. Behaviour is chosen per call by `target`.
//!
//! Fan-out, two of them.
//!
//! **How the stream is obtained**, which is the whole difference between
//! the transports this fixture serves:
//!
//! - `fd 3` — the `process` transport put it there before exec. Unix only,
//!   because there is no fd 3 anywhere else.
//! - dial-back — the `spawn` transport passed `--drt-plugin-dial
//!   127.0.0.1:PORT` and a secret in the environment, and the plugin
//!   connects and presents the secret. Every native target.
//!
//! `doc/Plugins.md` §4.1 claims "a plugin written for fd 3 becomes a `tcp`
//! or `spawn` plugin by changing where it reads and writes and nothing
//! else". `serve` below is that claim: one function, generic over
//! `Read + Write`, and the two ways in are `drt_plugin::plugin::connect`,
//! the same call any plugin makes.
//!
//! **The `target` match** in `answer`:
//!
//! - `echo/say` — answer with the args, unchanged.
//! - `echo/pid` — answer with this process's id, so a test can tell one
//!   instance from another. Which is the only way to check scope: `root`
//!   means two callers get one pid back and `node` means they get two.
//! - `echo/fail` — answer with a `plugin`-class error.
//! - `echo/sentence` — the same with no code, as a connector served as a
//!   plugin fails: the message is the whole of what the guest reads.
//! - `drt/hello` — the host handing over a scope. Kept, and refused when
//!   the scope is the word `refuse`, so a test can see both answers.
//! - `echo/scope` — answer with whether a hello arrived and the scope it
//!   carried, which is how a test tells "handed nil" from "never greeted".
//! - `echo/notify` — push the args as a notice for the queue `inbox`,
//!   then answer. `echo/end` — push an ending, then answer. Whether the
//!   host said it listens is not checked, on purpose: that is how a test
//!   sees what a host does with a push nobody announced.
//! - `echo/stall` — stay alive and never answer, so the host's call
//!   deadline is what ends the call.
//! - `echo/quit` — exit without answering, so the host sees a plugin that
//!   died mid-call.
//! - `echo/junk` — write bytes that are not a frame, so the host sees a
//!   desynchronised stream.
//! - anything else — answer with a `capability`-class error, which is what
//!   a plugin says about a target it does not serve. Never `denied`: that
//!   word is the dispatcher's.
//!
//! **This fixture blocks, and that is correct.** The non-blocking rule is
//! the *host's*, because the host has a drive loop full of other guests to
//! serve. A plugin has one job and may wait on its own socket.
//!
//! It encodes with this crate's own codec rather than by hand. That makes
//! it a test of the channel — fd passing, the dial-back, process lifetime,
//! backpressure — and not an independent check of the wire;
//! `doc/Plugins.md` §2 names a from-scratch C fixture for that, and it
//! lives on the diluvium side.

use std::io::{Read, Write};

use drt_plugin::frame::{
    self, ErrorClass, PluginError, Reply, ReplyBody, Request, PROTOCOL_VERSION,
};

fn main() {
    // Either way in, obtained the way any plugin obtains it. Only the loop
    // below is the fixture's own, because it misbehaves on request and
    // `plugin::serve` will not.
    let mut stream = drt_plugin::plugin::connect()
        .unwrap_or_else(|e| panic!("the fixture could not reach its host: {e}"));
    serve(&mut stream);
}

/// Serve frames over whatever stream the caller obtained.
///
/// The one function both transports share, and the point of the fixture:
/// nothing below this line knows how the bytes arrive.
fn serve<C: Read + Write + ?Sized>(channel: &mut C) {
    let mut pending = Vec::new();
    let mut chunk = [0u8; 4096];
    // The scope a hello carried: `None` until one arrives.
    let mut greeted: Option<rmpv::Value> = None;

    loop {
        while let Some((request, used)) = decode(&pending) {
            pending.drain(..used);
            if !answer(channel, request, &mut greeted) {
                return;
            }
        }
        match channel.read(&mut chunk) {
            Ok(0) | Err(_) => return, // the host is gone.
            Ok(n) => pending.extend_from_slice(&chunk[..n]),
        }
    }
}

/// A frame off the front, or `None` for "not yet". A body this fixture
/// cannot read is the host's bug, and dying loudly is the right answer.
fn decode(buf: &[u8]) -> Option<(Request, usize)> {
    match frame::decode::<Request>(buf) {
        Ok(frame) => frame,
        Err(e) => panic!("the host sent a frame the fixture cannot read: {e}"),
    }
}

/// Answer one call. `false` means stop serving.
fn answer<C: Read + Write + ?Sized>(
    channel: &mut C,
    request: Request,
    greeted: &mut Option<rmpv::Value>,
) -> bool {
    let body = match request.target.as_str() {
        frame::HELLO_TARGET => {
            let scope = frame::hello_scope(request.args).unwrap_or(rmpv::Value::Nil);
            if scope.as_str() == Some("refuse") {
                ReplyBody::Err {
                    error: PluginError::declined("scope_refused", "the fixture was told to refuse"),
                }
            } else {
                *greeted = Some(scope);
                ReplyBody::Ok {
                    value: rmpv::Value::Nil,
                }
            }
        }
        "echo/scope" => ReplyBody::Ok {
            value: rmpv::Value::Map(vec![
                ("greeted".into(), greeted.is_some().into()),
                ("scope".into(), greeted.clone().unwrap_or(rmpv::Value::Nil)),
            ]),
        },
        "echo/say" => ReplyBody::Ok {
            value: request.args.unwrap_or(rmpv::Value::Nil),
        },
        "echo/pid" => ReplyBody::Ok {
            value: rmpv::Value::from(std::process::id()),
        },
        "echo/fail" => ReplyBody::Err {
            error: PluginError {
                class: ErrorClass::Plugin,
                code: "asked_to_fail".into(),
                message: "the fixture was asked to fail".into(),
            },
        },
        "echo/sentence" => ReplyBody::Err {
            error: PluginError::failed("", "the fixture was asked to fail in a sentence"),
        },
        "echo/notify" | "echo/end" => {
            let push = if request.target == "echo/end" {
                frame::Push::ended("the fixture was asked to end")
            } else {
                frame::Push::notice("inbox", request.args.unwrap_or(rmpv::Value::Nil))
            };
            let bytes = frame::encode(&push).expect("a push this fixture built must encode");
            if channel.write_all(&bytes).is_err() {
                return false;
            }
            ReplyBody::Ok {
                value: rmpv::Value::Nil,
            }
        }
        "echo/quit" => return false,
        // Alive, reading, and never answering: the plugin that is working
        // on something and has not finished. `echo/quit` cannot stand in
        // for this -- a plugin that exits is noticed at once, which is a
        // different path from the one the deadline exists for.
        "echo/stall" => return true,
        "echo/junk" => {
            // Not a frame: a length that promises far more than follows,
            // so the host's next decode is reading a body as a header.
            let _ = channel.write_all(&[0xff, 0xff, 0xff, 0xf0, 0x01, 0x02]);
            let _ = channel.flush();
            return true;
        }
        other => ReplyBody::Err {
            error: PluginError {
                class: ErrorClass::Capability,
                code: "no_such_target".into(),
                message: format!("this plugin does not serve '{other}'"),
            },
        },
    };

    let reply = Reply {
        version: PROTOCOL_VERSION,
        id: request.id,
        is_final: true,
        body,
    };
    let bytes = frame::encode(&reply).expect("a reply this fixture built must encode");
    channel.write_all(&bytes).is_ok() && channel.flush().is_ok()
}
