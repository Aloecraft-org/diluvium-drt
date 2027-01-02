//! A plugin behind the `Connector` trait, so a guest cannot tell.
//!
//! ## surface block
//!
//! - Entry points: [`PluginConnector::new`], which takes a name and a
//!   manifest and starts nothing; and the [`Connector`] impl, whose `call` is the
//!   whole of the runtime behaviour. [`PluginConnector::family`] is what
//!   the registry wires it under.
//! - Configurable values: none of this file's own. Every bound -- the call
//!   deadline, the number of calls that may be outstanding -- is the
//!   manifest's, read once at construction and enforced here.
//! - Fan-out: [`start`], the match from `manifest::Transport` to a channel.
//!   Three arms today, and the only place this file knows transports apart.
//!   [`Greeting`], where a started plugin stands with the scope it was
//!   handed. The match on `manifest::Wiring` in `scope_type`, which is
//!   what a deployment may write as this plugin's scope.
//!
//! # What this is
//!
//! `doc/Plugins.md` §1: the plugin channel is a connector *backing* behind
//! the existing trait, not a second protocol. Everything a builtin
//! connector gets from the dispatcher -- capability gating, token echo, the
//! answered-always rule, replay -- this inherits by being an ordinary
//! `Connector`. A plugin cannot say `denied`; that word is the
//! dispatcher's, and a plugin that tries gets its answer relayed as an
//! ordinary error.
//!
//! # Nothing here may block
//!
//! A call is answered by a future the drive loop polls with a no-op waker
//! (`drt_swarm::pump`), so this file may never wait on anything: a read
//! that blocks holds every guest in the deployment. [`Session`] is
//! non-blocking by construction and the future below is a loop of "poll
//! once, look, yield", where yielding means returning `Pending` and being
//! re-polled on the drive loop's next tick. [`Yield`] is that, and it is
//! the only unusual thing in the file.
//!
//! The one place this does wait is starting the plugin, which happens once
//! on the first call and is the same blocking-at-startup the transports
//! already do (`tcp`'s `connect`, `spawn`'s dial-back). A deployment feels
//! it as a slow first call, which is honest, and never as a stalled loop
//! afterwards.
//!
//! # Scope is a key, and that is the whole of it
//!
//! `doc/Plan-0.7.0.md` §7.3: the dispatcher routed **family → connector**,
//! and this makes it **(family, scope key) → instance**. The family half
//! is the registry's, above this file. The scope key is here, and it is
//! one function: [`PluginConnector::key_for`], which maps a caller to the
//! instance that serves it.
//!
//! - `root` — every caller maps to one key, so there is one process for
//!   the whole root. It serves several nodes and **cannot tell them
//!   apart**, which is the cost the manifest states in those words. Any
//!   per-caller policy is the host's to enforce before the call.
//! - `node` — each caller maps to itself, so there is a process per
//!   calling node, and it dies when that node does. This is the default,
//!   because an implicitly shared process is an ambient singleton and that
//!   is the thing the node model exists to avoid.
//!
//! Instances start on first call, per key, and [`Connector::release`]
//! takes one away when its owner dies. A `root` instance is not released
//! by any one node dying, because it is not that node's; it goes at
//! [`Connector::finish`] with everything else.
//!
//! # The other scope: what the deployment handed over
//!
//! The manifest's `scope` above is whose process it is. Its `wiring` is a
//! different thing with an unlucky name in common: the *place* a
//! deployment bounds the plugin to, the `scope` key of its `plugins`
//! entry. A plugin whose manifest says it takes one (`"takes": "own"`) is
//! sent it before anything else, as a call to [`frame::HELLO_TARGET`] that
//! no guest can make, and no guest's call goes out until the plugin has
//! answered. An `ok` is the plugin accepting the scope; an error is the
//! plugin refusing it, and that sentence is every later call's answer.
//!
//! A plugin whose manifest declares no wiring is sent no hello at all,
//! which is the C host's behaviour and what keeps a plugin written for
//! that host working here unchanged.
//!
//! # What a plugin says unprompted
//!
//! A builtin that holds something for a node -- a socket, a connection --
//! tells the node when it becomes readable, and ends the node when what
//! it exists to serve is gone ([`Connector::notices`],
//! [`Connector::ended`]). A plugin whose manifest says `"pushes": true`
//! does the same with a [`frame::Push`], and it is addressed to the node
//! its process belongs to: that is the only node a plugin can speak to,
//! and the reason only a `node` plugin may push. Both are asked every
//! step, so [`PluginConnector::gather`] is a look and never a wait.
//!
//! What qualifies as a scope is the plugin's to say, because the host
//! cannot express it: a CAN plugin's scope names interfaces and frame
//! ids, and nothing compiled into this binary knows what those are. So
//! the host checks only that a plugin which takes no scope is given none,
//! at load, and the plugin checks the shape, at its first call.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use drt_caps::{Scope, ScopeType};
use drt_connector::{Asker, CallError, CallResult, Caller, Connector, Notice};

use crate::channel::{Channel, ChannelError};
use crate::frame::{self, PushBody, Reply, ReplyBody};
use crate::manifest::{Manifest, Scope as PluginScope, Transport, Wiring};
use crate::session::{Session, SessionError};

/// A plugin family, served by one process this host starts on first use.
pub struct PluginConnector {
    /// What `capabilities/list` reports as the family's owner: the
    /// `<name>` in `<name>.plugin.json`, which is how a deployment's
    /// `plugins` block names this plugin.
    name: String,
    manifest: Manifest,
    /// Scope key to the process serving it. Empty until the first call:
    /// one entry for a `root` plugin, one per calling node for a `node`
    /// one, and a `BTreeMap` rather than a hash so that `finish`'s report
    /// comes out in a stable order.
    instances: Mutex<BTreeMap<Caller, Instance>>,
    /// What the plugin's processes have said unprompted and the runtime
    /// has not collected yet. Locked after `instances`, never before.
    unprompted: Mutex<Unprompted>,
}

/// Pushes gathered off every instance, sorted by which question of the
/// runtime's they answer.
#[derive(Default)]
struct Unprompted {
    notices: Vec<Notice>,
    ended: Vec<(Caller, String)>,
}

/// One running plugin process, and where it stands with its scope.
struct Instance {
    session: Session<Box<dyn Channel + Send>>,
    greeting: Greeting,
}

/// Whether a plugin has taken the scope it was handed.
enum Greeting {
    /// Nothing is owed: the manifest declares no wiring scope, so no
    /// hello was sent, or one was and the plugin answered `ok`.
    Done,
    /// The hello went out under this wire id and is not answered yet. No
    /// guest's call is sent before it is.
    Sent(u64),
    /// The plugin refused its scope, or never answered, in these words.
    /// Terminal for the instance, for the reason a failed session is:
    /// every later call gets the same sentence rather than a second
    /// process started to refuse the same scope.
    Refused(String),
}

impl PluginConnector {
    /// Take a manifest and start nothing.
    ///
    /// Starting is deferred to the first call on purpose: a deployment
    /// that wires six plugins and uses two should pay for two. What is
    /// *not* deferred is the refusal -- a manifest this host cannot serve
    /// is rejected here, at load, rather than at 3am on the first call.
    pub fn new(name: impl Into<String>, manifest: Manifest) -> Result<Self, String> {
        if manifest.transport.starts_the_program() && manifest.exec.is_none() {
            return Err(format!(
                "the plugin '{}' names no `exec` to start",
                manifest.family
            ));
        }
        // A transport this build cannot serve is refused *here*, at load,
        // for the same reason a missing `exec` is: an operator is watching
        // now and will not be on the first call. `start` spells the same
        // refusals for a connector built some other way, from the same
        // two functions, so the two paths cannot drift apart.
        if matches!(manifest.transport, Transport::Tcp) {
            return Err(tcp_has_no_address(&manifest.family));
        }
        #[cfg(not(unix))]
        if matches!(manifest.transport, Transport::Process) {
            return Err(process_is_unix_only(&manifest.family));
        }
        Ok(Self {
            name: name.into(),
            manifest,
            instances: Mutex::new(BTreeMap::new()),
            unprompted: Mutex::new(Unprompted::default()),
        })
    }

    /// The plugin's name, which is not its family: the family is what a
    /// guest calls, and this is who answers it.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Which instance serves `caller`.
    ///
    /// The one place scope means anything at runtime. A `root` plugin
    /// folds every caller onto [`Caller::Root`], which is what "one
    /// process for the whole root" is when it is written down; a `node`
    /// plugin keeps the caller it was given.
    fn key_for(&self, caller: &Caller) -> Caller {
        match self.manifest.scope {
            PluginScope::Root => Caller::Root,
            PluginScope::Node => *caller,
        }
    }

    /// The family this connector answers, which is what it is wired under.
    pub fn family(&self) -> &str {
        &self.manifest.family
    }

    /// The manifest, for a caller that reports what is wired.
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Step every instance once and file what each has pushed, under the
    /// node it belongs to. A look and never a wait: both of the runtime's
    /// questions reach here every step.
    ///
    /// A session that fails while being stepped says so to its next call,
    /// as it would have: the failure is sticky, and this is not a caller.
    fn gather(&self) {
        if !self.manifest.pushes {
            return;
        }
        let (Ok(mut table), Ok(mut said)) = (self.instances.lock(), self.unprompted.lock()) else {
            return;
        };
        for (key, instance) in table.iter_mut() {
            let _ = instance.session.poll();
            for push in instance.session.pushed() {
                match push.body {
                    PushBody::Notice { queue, message } => said.notices.push(Notice {
                        owner: *key,
                        queue,
                        message,
                    }),
                    PushBody::Ended(why) => said.ended.push((*key, why)),
                }
            }
        }
    }

    /// How many processes are running, for the `Debug` impl.
    fn running(&self) -> usize {
        self.instances.lock().map(|t| t.len()).unwrap_or(0)
    }
}

/// Written by hand rather than derived: a derived one would need `Debug`
/// on the session and through it on every transport, and would print the
/// plugin's buffered bytes. What a reader wants here is which family, how
/// it is reached, and whether it is running.
impl std::fmt::Debug for PluginConnector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginConnector")
            .field("family", &self.manifest.family)
            .field("transport", &self.manifest.transport)
            .field("scope", &self.manifest.scope)
            .field("running", &self.running())
            .finish()
    }
}

#[async_trait::async_trait]
impl Connector for PluginConnector {
    /// A plugin, named. This is the only method on the trait whose answer
    /// differs from a builtin's, and the only place `capabilities/list`
    /// can tell them apart -- a call cannot, by design.
    fn backing(&self) -> drt_connector::Backing {
        drt_connector::Backing::Plugin {
            name: self.name.clone(),
        }
    }

    /// What a deployment may write as this plugin's scope, by what the
    /// manifest says it takes. The shape itself is the plugin's to check
    /// (see the module header), so this gates only whether there may be
    /// one.
    fn scope_type(&self) -> Box<dyn ScopeType> {
        match &self.manifest.wiring {
            Wiring::None => Box::new(drt_caps::NoScope),
            Wiring::Own => Box::new(OwnScope),
            Wiring::Inherit { from } => Box::new(InheritedScope {
                describe: format!("a scope shaped like '{from}'s, which is not built"),
                from: from.clone(),
            }),
        }
    }

    /// Answer one call from an unnamed caller.
    ///
    /// The trait's required method, and what a harness or the process's
    /// own bookkeeping reaches. It is [`Caller::Root`]'s call, which for a
    /// `root` plugin is the only instance there is and for a `node` one is
    /// the root's own.
    async fn call(
        &self,
        call: &str,
        args: Option<rmpv::Value>,
        scope: Option<&Scope>,
    ) -> CallResult {
        let asker = Asker {
            caller: Caller::Root,
            grants: &[],
            unscoped: false,
        };
        self.call_as(&asker, call, args, scope).await
    }

    /// Answer one call, routed to the instance that serves its caller.
    ///
    /// The asker decides which process answers and nothing else: a plugin
    /// is not told who called it, because `root` scope could not honour
    /// that and a `node` plugin does not need it -- it has a process to
    /// itself, which is the same fact expressed where it cannot be got
    /// wrong.
    async fn call_as(
        &self,
        asker: &Asker<'_>,
        call: &str,
        args: Option<rmpv::Value>,
        scope: Option<&Scope>,
    ) -> CallResult {
        let key = self.key_for(&asker.caller);

        // Start on first use for this key. The start and the hello happen
        // under one lock and neither yields while holding it: a second
        // caller for the same key cannot race in and start a second
        // process, because the table is locked throughout.
        {
            let mut table = self.instances.lock().map_err(|_| poisoned(self.family()))?;
            if let std::collections::btree_map::Entry::Vacant(e) = table.entry(key) {
                e.insert(self.start(scope)?);
            }
        }

        let deadline = Instant::now() + Duration::from_millis(self.manifest.call_timeout_ms);
        // The call's wire id, once it has gone out. It waits for the
        // plugin to answer its hello, so a plugin never sees a guest's
        // call before the scope that bounds it.
        let mut sent: Option<u64> = None;
        let mut args = args;
        loop {
            {
                let mut table = self.instances.lock().map_err(|_| poisoned(self.family()))?;
                // The instance can go while a call is outstanding: its
                // owner died and `release` took it. That is not a hang and
                // not a plugin failure, so it is said as what it is.
                let Some(instance) = table.get_mut(&key) else {
                    return Err(CallError::new(format!(
                        "the plugin '{}' serving {key} was released while '{call}' was \
                         outstanding",
                        self.family()
                    )));
                };
                // Before the session is asked anything: a plugin that
                // refused its scope may have exited since, and "it is
                // gone" would hide the reason it went.
                if let Greeting::Refused(why) = &instance.greeting {
                    return Err(CallError::new(why.clone()));
                }
                // One step, and its failure held for a moment: a reply
                // that landed ahead of the stream ending is still the
                // answer, so what arrived is looked at before the failure
                // is said.
                let polled = instance.session.poll();
                let greeted = match self.greeted(instance) {
                    Ok(greeted) => greeted,
                    Err(refusal) if matches!(instance.greeting, Greeting::Refused(_)) => {
                        return Err(refusal)
                    }
                    Err(other) => return Err(polled.err().map_or(other, |e| self.said(e))),
                };
                if let Some(id) = sent {
                    if let Ok(Some(reply)) = instance.session.take(id) {
                        return relay(reply);
                    }
                }
                // A failed session is terminal, and the failure is the
                // answer: the plugin is gone, and saying so beats waiting
                // out a deadline for a process that will never reply.
                polled.map_err(|e| self.said(e))?;
                if greeted && sent.is_none() {
                    sent = Some(
                        instance
                            .session
                            .begin(call, args.take())
                            .map_err(|e| self.said(e))?,
                    );
                    // Straight round again, with no yield: the call goes
                    // out on this tick, as it did when it was begun before
                    // the loop.
                    continue;
                }
                if Instant::now() >= deadline {
                    let Some(id) = sent else {
                        // The hello is what was not answered. Terminal,
                        // like a refusal: a plugin that will not take its
                        // scope is not sent calls without one.
                        let why = format!(
                            "the plugin '{}' did not answer the scope it was handed within \
                             {} ms (`call_timeout_ms`)",
                            self.family(),
                            self.manifest.call_timeout_ms
                        );
                        instance.greeting = Greeting::Refused(why.clone());
                        return Err(CallError::timed_out(why));
                    };
                    // Stop waiting, and make sure a late reply is not read
                    // as an answer to the next question.
                    instance.session.abandon(id);
                    // `timed_out`, not `new`: this reaches the guest as
                    // `Status::Timeout` rather than `error`, because a
                    // caller deciding whether to retry or fall back to
                    // another provider needs to know the work may still be
                    // running. The detail names the call and the budget so
                    // that decision, and the record of it, can say why.
                    return Err(CallError::timed_out(format!(
                        "the plugin '{}' did not answer '{call}' within {} ms \
                         (`call_timeout_ms`)",
                        self.family(),
                        self.manifest.call_timeout_ms
                    )));
                }
            }
            Yield::once().await;
        }
    }

    /// The nodes whose plugin said what they exist to serve has ended.
    fn ended(&self) -> Vec<(Caller, String)> {
        self.gather();
        self.unprompted
            .lock()
            .map(|mut said| std::mem::take(&mut said.ended))
            .unwrap_or_default()
    }

    /// What the plugin's processes have to tell their nodes.
    fn notices(&self) -> Vec<Notice> {
        self.gather();
        self.unprompted
            .lock()
            .map(|mut said| std::mem::take(&mut said.notices))
            .unwrap_or_default()
    }

    /// One node is gone; its plugin goes with it.
    ///
    /// Only a `node` plugin has anything here. A `root` instance is not
    /// this node's to end -- it serves every node, and ending it because
    /// one caller died would take the others' plugin away -- so it is left
    /// for [`Connector::finish`].
    ///
    /// Dropping the session drops its channel, which sweeps the process
    /// tree. Calls that were still outstanding are reported, one line
    /// each: the answer they were waiting for is not coming, and a
    /// connector that can lose work at teardown has to say so.
    fn release(&self, caller: &Caller) -> Vec<String> {
        if self.manifest.scope != PluginScope::Node {
            return Vec::new();
        }
        let Ok(mut table) = self.instances.lock() else {
            return vec![format!(
                "the plugin '{}' could not be released for {caller}: a panic left its \
                 table in an unknown state",
                self.family()
            )];
        };
        match table.remove(caller) {
            Some(instance) => lost(self.family(), caller, instance.session),
            None => Vec::new(),
        }
    }

    /// The process is going. Every plugin goes with it.
    fn finish(&self) -> Vec<String> {
        let Ok(mut table) = self.instances.lock() else {
            return vec![format!(
                "the plugin '{}' could not be shut down: a panic left its table in an \
                 unknown state",
                self.family()
            )];
        };
        std::mem::take(&mut *table)
            .into_iter()
            .flat_map(|(key, instance)| lost(self.family(), &key, instance.session))
            .collect()
    }
}

/// What one ending instance did not finish.
///
/// An empty answer is a claim and not a shrug, which is what the trait
/// asks for: a session with nothing outstanding really did lose nothing,
/// because a plugin holds no state this host promised to keep.
fn lost(family: &str, key: &Caller, session: Session<Box<dyn Channel + Send>>) -> Vec<String> {
    let outstanding = session.in_flight();
    drop(session);
    if outstanding == 0 {
        return Vec::new();
    }
    vec![format!(
        "the plugin '{family}' serving {key} ended with {outstanding} call(s) \
         outstanding; their answers are not coming"
    )]
}

/// The `tcp` transport carries no address, and nothing in a deployment
/// names one yet, so a manifest asking for it cannot be served.
fn tcp_has_no_address(family: &str) -> String {
    format!(
        "the plugin '{family}' asks for the `tcp` transport, whose address is the \
         deployment's to name and which nothing in a deployment names yet"
    )
}

/// `process` hands the plugin its channel on fd 3, which is a unix idea.
#[cfg(not(unix))]
fn process_is_unix_only(family: &str) -> String {
    format!(
        "the plugin '{family}' asks for the `process` transport, which hands the \
         plugin its channel on fd 3 and exists on unix only; `spawn` is the same \
         thing on this platform, and a manifest may name it instead"
    )
}

// depth: starting one, and relaying what it says

impl PluginConnector {
    /// The transport match: the one place this file knows them apart.
    ///
    /// A plugin that takes a scope is sent it here, before the instance
    /// is in the table, so there is no moment at which a guest's call
    /// could be queued ahead of it.
    fn start(&self, scope: Option<&Scope>) -> Result<Instance, CallError> {
        let channel: Box<dyn Channel + Send> = match self.manifest.transport {
            #[cfg(unix)]
            Transport::Process => Box::new(
                crate::process::ProcessChannel::spawn(&self.exec()?, &[])
                    .map_err(|e| self.would_not_start(e))?,
            ),
            #[cfg(not(unix))]
            Transport::Process => return Err(CallError::new(process_is_unix_only(self.family()))),
            Transport::Spawn => Box::new(
                crate::spawn::SpawnChannel::start(
                    &self.exec()?,
                    &[],
                    Duration::from_millis(self.manifest.dial_back_timeout_ms),
                )
                .map_err(|e| self.would_not_start(e))?,
            ),
            Transport::Tcp => return Err(CallError::new(tcp_has_no_address(self.family()))),
        };
        let mut session = Session::new(channel, self.manifest.max_inflight);
        if self.manifest.pushes {
            session = session.listening();
        }
        // A hello for a plugin that declared something a C-host plugin
        // does not have: a scope of its own, or pushes, which it must be
        // told this host listens for. No hello otherwise: the C host
        // sends none, and a plugin that declared neither was written
        // expecting none. `inherit` is refused a scope at load
        // (`InheritedScope`), so it has none to be sent.
        let greeting = if self.manifest.pushes || self.manifest.wiring == Wiring::Own {
            let scope = match self.manifest.wiring {
                Wiring::Own => scope.map(|s| &s.0),
                Wiring::None | Wiring::Inherit { .. } => None,
            };
            Greeting::Sent(
                session
                    .begin(
                        frame::HELLO_TARGET,
                        Some(frame::hello(self.family(), scope, self.manifest.pushes)),
                    )
                    .map_err(|e| self.said(e))?,
            )
        } else {
            Greeting::Done
        };
        Ok(Instance { session, greeting })
    }

    /// Whether `instance` has taken its scope, looking once and never
    /// waiting. A refusal is recorded and is this call's error.
    fn greeted(&self, instance: &mut Instance) -> Result<bool, CallError> {
        let id = match instance.greeting {
            Greeting::Done => return Ok(true),
            Greeting::Refused(ref why) => return Err(CallError::new(why.clone())),
            Greeting::Sent(id) => id,
        };
        let Some(reply) = instance.session.take(id).map_err(|e| self.said(e))? else {
            return Ok(false);
        };
        match reply.body {
            ReplyBody::Ok { .. } => {
                instance.greeting = Greeting::Done;
                Ok(true)
            }
            ReplyBody::Err { error } => {
                let why = format!(
                    "the plugin '{}' refused the scope it was given: {}",
                    self.family(),
                    said(&error)
                );
                instance.greeting = Greeting::Refused(why.clone());
                Err(CallError::new(why))
            }
        }
    }

    /// The manifest's `exec`, which `new` has already established is there
    /// for a transport that starts the program.
    fn exec(&self) -> Result<PathBuf, CallError> {
        self.manifest
            .exec
            .as_ref()
            .map(PathBuf::from)
            .ok_or_else(|| {
                CallError::new(format!("the plugin '{}' names no `exec`", self.family()))
            })
    }

    fn would_not_start(&self, e: ChannelError) -> CallError {
        CallError::new(format!(
            "the plugin '{}' would not start: {e}",
            self.family()
        ))
    }

    /// A session failure, worded so the operator knows which plugin and
    /// what kind of wrong. Each of these is terminal for the session, and
    /// the connector's instance is left in place holding the failure so
    /// every subsequent call gets the same sentence rather than starting a
    /// second process to fail the same way.
    fn said(&self, e: SessionError) -> CallError {
        let family = self.family();
        match e {
            SessionError::Channel(ChannelError::Closed) => {
                CallError::new(format!("the plugin '{family}' is gone"))
            }
            SessionError::Saturated { in_flight } => CallError::new(format!(
                "the plugin '{family}' already has {in_flight} calls outstanding, its \
                 manifest's `max_inflight`; the call was not sent"
            )),
            other => CallError::new(format!("the plugin '{family}' failed: {other}")),
        }
    }
}

fn poisoned(family: &str) -> CallError {
    CallError::new(format!(
        "the plugin '{family}' was left in an unknown state by a panic and will not be \
         used again"
    ))
}

/// One plugin reply as a connector answer.
///
/// A plugin's `capability`-class error is still an ordinary error here.
/// `denied` is the dispatcher's word and a plugin does not get to borrow
/// it: a guest that was granted this call was granted it, and a plugin
/// disagreeing is the plugin's answer and not a permission decision.
fn relay(reply: Reply) -> CallResult {
    match reply.body {
        ReplyBody::Ok { value } => Ok(value),
        ReplyBody::Err { error } => Err(CallError::new(said(&error))),
    }
}

/// A plugin's failure, as the guest reads it: `code: message`, or the
/// message alone from a plugin that gave no code. A connector served as a
/// plugin (`served`) gives none, because a builtin's failure is a sentence
/// and the same family must read the same from either side of the frames.
fn said(error: &frame::PluginError) -> String {
    if error.code.is_empty() {
        error.message.clone()
    } else {
        format!("{}: {}", error.code, error.message)
    }
}

// depth: what a deployment may write as a plugin's scope

/// `"takes": "own"`: any shape, or none. The plugin says what qualifies,
/// in its answer to the hello.
struct OwnScope;

impl ScopeType for OwnScope {
    fn describe(&self) -> &str {
        "a scope of the plugin's own shape, which the plugin checks when it starts"
    }
    fn validate(&self, _scope: Option<&Scope>) -> Result<(), String> {
        Ok(())
    }
}

/// `"takes": "inherit"`: the manifest parses, and the handover it asks
/// for is not built, so a deployment that writes a scope for it is told
/// so at load rather than having the scope silently dropped.
struct InheritedScope {
    from: String,
    describe: String,
}

impl ScopeType for InheritedScope {
    fn describe(&self) -> &str {
        &self.describe
    }
    fn validate(&self, scope: Option<&Scope>) -> Result<(), String> {
        match scope {
            None => Ok(()),
            Some(_) => Err(format!(
                "its manifest asks to inherit '{}'s scope, and this host does not hand \
                 one over yet; `\"takes\": \"own\"` is the wiring that is built",
                self.from
            )),
        }
    }
}

// depth: yielding to the drive loop

/// Return `Pending` exactly once, so the drive loop takes the future back
/// and polls it again on its next tick.
///
/// The waker is a no-op in that loop, so nothing here may rely on being
/// woken; what makes this work is that the loop re-polls unconditionally.
/// A future that awaited something needing a real wake would simply never
/// be polled again, which is why this file waits on nothing else.
struct Yield(bool);

impl Yield {
    fn once() -> Self {
        Yield(false)
    }
}

impl std::future::Future for Yield {
    type Output = ();

    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<()> {
        if self.0 {
            std::task::Poll::Ready(())
        } else {
            self.0 = true;
            // Asked for, so that a loop which *does* wake properly still
            // behaves; harmless where the waker does nothing.
            cx.waker().wake_by_ref();
            std::task::Poll::Pending
        }
    }
}
