//! The capability audit: a root program watching every hostcall made below it.
//!
//! # Surface
//!
//! Entry points:
//! - `capabilities/audit` (the call, [`crate::CAPABILITIES_AUDIT`]), answered
//!   by the dispatcher. `{queue = 'audit'}` starts a watch, `{stop = true}`
//!   ends it. Options: `refused_only` (only refusals), `args` (copy each
//!   call's arguments into its event).
//! - [`Audit::watch`] / [`Audit::unwatch`] — what the call does.
//! - [`Audit::ticket`] — taken by the dispatcher for every routed call;
//!   `None` when nobody is watching that caller, which is nearly always.
//! - [`Ticket::settle`] — the call's answer is known; queue its event.
//! - [`Audit::notices`] — the events, as [`Notice`]s on each watcher's queue.
//!
//! Configurable values:
//! - [`MAX_PENDING`] — events held between two swarm steps before the oldest
//!   are dropped and counted.
//!
//! Fan-out: an event's `verdict` is `allowed` or `refused`, and `stage` says
//! who decided: `grant` (the capability set), `wiring` (nothing wired for
//! the family), `request` (unreadable), or `connector` (the call was
//! granted and the connector answered, possibly `denied` about what the
//! call named, as `fs` does for a path outside the grant's scope).
//!
//! # Who may watch
//!
//! The holder of `host:capabilities/audit` whose set is a provenance root:
//! the swarm's root program. A child holding it through a pattern
//! (`host:*`) is still refused, so it can never be passed down. A watcher
//! sees every node whose provenance chain runs through it, and not itself:
//! its own calls are not "below" it, and reporting them would make every
//! read of the queue an event about reading the queue.
//!
//! Events arrive as messages on the watcher's own queue, the same way a
//! connector's readiness notice does, so a root parked with
//! `wake_on_message` wakes on the first one.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use drt_caps::CapSet;
use drt_hostcall::Status;

use crate::{Caller, Notice};

/// Events held between two swarm steps. The swarm drains notices every
/// step, so reaching this means a storm of calls inside one step; the
/// oldest go, and the next event delivered says how many.
pub const MAX_PENDING: usize = 4096;

struct Watcher {
    owner: Caller,
    holder: String,
    queue: String,
    refused_only: bool,
    args: bool,
}

#[derive(Default)]
struct State {
    watchers: Vec<Watcher>,
    pending: std::collections::VecDeque<Notice>,
    dropped: u64,
    seq: u64,
}

/// One per dispatcher. Cheap when unwatched: [`Audit::ticket`] reads one
/// atomic and returns.
#[derive(Default)]
pub struct Audit {
    watching: AtomicUsize,
    state: Mutex<State>,
}

/// Where one call's event goes, taken when the call was routed and settled
/// when its answer is known.
pub struct Ticket {
    audit: Arc<Audit>,
    node: String,
    id: Option<u32>,
    call: String,
    capability: String,
    args: Option<rmpv::Value>,
    to: Vec<(Caller, String, bool, bool)>,
}

impl Audit {
    /// Start (or restate) `owner`'s watch. Refused unless `caps` may watch.
    pub fn watch(
        &self,
        owner: Caller,
        caps: &CapSet,
        args: Option<&rmpv::Value>,
    ) -> Result<rmpv::Value, String> {
        let holder = may_watch(caps)?;
        let queue = field(args, "queue")
            .and_then(|v| v.as_str().map(str::to_string))
            .ok_or("capabilities/audit takes {queue = '<name>'} to start, or {stop = true}")?;
        let refused_only = flag(args, "refused_only");
        let copy_args = flag(args, "args");
        let mut state = self.state.lock().unwrap();
        state.watchers.retain(|w| w.owner != owner);
        state.watchers.push(Watcher {
            owner,
            holder,
            queue: queue.clone(),
            refused_only,
            args: copy_args,
        });
        self.watching.store(state.watchers.len(), Ordering::Release);
        Ok(rmpv::Value::Map(vec![
            ("queue".into(), queue.into()),
            ("refused_only".into(), refused_only.into()),
            ("args".into(), copy_args.into()),
        ]))
    }

    /// End `owner`'s watch, and the watch of any node that has died.
    pub fn unwatch(&self, owner: &Caller) {
        let mut state = self.state.lock().unwrap();
        state.watchers.retain(|w| &w.owner != owner);
        state.pending.retain(|n| &n.owner != owner);
        self.watching.store(state.watchers.len(), Ordering::Release);
    }

    /// A ticket for one call, or `None` when no watcher sits above `caps`.
    pub fn ticket(
        self: &Arc<Self>,
        caller: Caller,
        caps: &CapSet,
        call: &str,
        capability: &str,
        args: Option<&rmpv::Value>,
    ) -> Option<Ticket> {
        if self.watching.load(Ordering::Acquire) == 0 {
            return None;
        }
        let state = self.state.lock().unwrap();
        let to: Vec<_> = state
            .watchers
            .iter()
            .filter(|w| w.owner != caller && caps.chain().any(|(by, _)| by.0 == w.holder))
            .map(|w| (w.owner, w.queue.clone(), w.refused_only, w.args))
            .collect();
        drop(state);
        if to.is_empty() {
            return None;
        }
        let copy = to.iter().any(|t| t.3);
        Some(Ticket {
            audit: Arc::clone(self),
            node: caps
                .holder()
                .map(|p| p.0.clone())
                .unwrap_or_else(|| caller.to_string()),
            id: match caller {
                Caller::Node(id) => Some(id),
                Caller::Root => None,
            },
            call: call.to_string(),
            capability: capability.to_string(),
            args: if copy { args.cloned() } else { None },
            to,
        })
    }

    /// Everything queued since the last take.
    pub fn notices(&self) -> Vec<Notice> {
        if self.watching.load(Ordering::Acquire) == 0 {
            return Vec::new();
        }
        let mut state = self.state.lock().unwrap();
        state.pending.drain(..).collect()
    }
}

impl Ticket {
    /// The answer is in: `stage` decided it, with `status` and `detail`.
    pub fn settle(self, stage: &str, status: &Status, detail: Option<&str>) {
        let refused = *status == Status::Denied || *status == Status::Malformed;
        let mut state = self.audit.state.lock().unwrap();
        state.seq += 1;
        let seq = state.seq;
        let dropped = std::mem::take(&mut state.dropped);
        for (owner, queue, refused_only, args) in &self.to {
            if *refused_only && !refused {
                continue;
            }
            let mut m: Vec<(rmpv::Value, rmpv::Value)> = vec![
                ("event".into(), "capability".into()),
                ("seq".into(), seq.into()),
                ("node".into(), self.node.as_str().into()),
                ("call".into(), self.call.as_str().into()),
                ("capability".into(), self.capability.as_str().into()),
                (
                    "verdict".into(),
                    if refused { "refused" } else { "allowed" }.into(),
                ),
                ("stage".into(), stage.into()),
                ("status".into(), status_str(status).into()),
            ];
            if let Some(id) = self.id {
                m.push(("id".into(), id.into()));
            }
            if let Some(d) = detail {
                m.push(("detail".into(), d.into()));
            }
            if *args {
                if let Some(a) = &self.args {
                    m.push(("args".into(), a.clone()));
                }
            }
            if dropped > 0 {
                m.push(("dropped".into(), dropped.into()));
            }
            if state.pending.len() >= MAX_PENDING {
                state.pending.pop_front();
                state.dropped += 1;
            }
            state.pending.push_back(Notice {
                owner: *owner,
                queue: queue.clone(),
                message: rmpv::Value::Map(m),
            });
        }
    }
}

// depth: argument and permission helpers

/// The holder's path when `caps` may watch, else why not.
fn may_watch(caps: &CapSet) -> Result<String, String> {
    if !caps.holds(&drt_caps::call_capability(crate::CAPABILITIES_AUDIT)) {
        return Err("'capabilities/audit' is outside this instance's grants".into());
    }
    if caps.chain().next().is_some() {
        return Err(
            "'capabilities/audit' is the root program's alone; a spawned instance may not watch"
                .into(),
        );
    }
    caps.holder().map(|p| p.0.clone()).ok_or_else(|| {
        "this program is not in a swarm, so there is nothing below it to audit".into()
    })
}

fn field<'a>(args: Option<&'a rmpv::Value>, key: &str) -> Option<&'a rmpv::Value> {
    args?
        .as_map()?
        .iter()
        .find(|(k, _)| k.as_str() == Some(key))
        .map(|(_, v)| v)
}

fn flag(args: Option<&rmpv::Value>, key: &str) -> bool {
    field(args, key).and_then(|v| v.as_bool()).unwrap_or(false)
}

fn status_str(status: &Status) -> String {
    match status {
        Status::Ok => "ok".into(),
        Status::Denied => "denied".into(),
        Status::Error => "error".into(),
        Status::Malformed => "malformed".into(),
        Status::Timeout => "timeout".into(),
        Status::Other(s) => s.clone(),
    }
}
