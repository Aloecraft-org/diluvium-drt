//! The swarm: `dvs.c`'s semantics, ported faithfully over the [`Engine`]
//! seam (SPEC.md §8). `dvs.c` stays frozen upstream as the differential
//! reference until the ported capability suite passes against this.
//!
//! The six owned things are the whole of what lives here — instance table,
//! parentage, per-instance caps, lifecycle drain, budget enforcement,
//! snapshot cache + `wake_on_message`. There is still no supervisor type:
//! restart, backoff, and topology are programs holding the lifecycle
//! capability, and nothing here distinguishes such a program from any other.
//!
//! Deliberate deviations from `dvs.c`, each an addition rather than a
//! change in guest-visible behavior:
//!
//! - Capability sets are [`drt_caps::CapSet`]s with provenance — every
//!   set records who granted it, attenuated from what, back to the root.
//!   With no `deny` grants in play the checks reduce exactly to
//!   `dvs_holds`/`dvs_may_grant`; a root config that *does* carry denies has
//!   them carried onto every descendant automatically, so a spawn request
//!   (which names capabilities, nothing more) can never shed one.
//! - Bytecode spawns are refused by default (`allow_bytecode` is the
//!   opt-in): the verifier does not exist (GUARANTEES.md), so code arriving
//!   as a message is loaded as source, text-only. `dvs.c` accepted compiled
//!   chunks; a swarm that wants that behavior states it.
//! - The rate-limit "leave the request queued" trick uses a one-slot
//!   deferred buffer instead of a queue peek (the seam has no non-consuming
//!   peek): a throttled spawn is popped, held, and processed first on the
//!   next step. Order and rate are preserved; the only observable difference
//!   is the requester's own queue depth.
//! - Instances reach each other. `dvs.c` binds no endpoints, so its
//!   instances can only be pushed at by the host. Here a `spawned` event
//!   and the `ref` op hand out an endpoint reference (`crate::refs`), a
//!   program binds it with `endpoint.bind`, and every step the swarm moves
//!   what it pushed into the far end's `inbox`, sender attached. Holding
//!   a reference is the permission: siblings meet when something that
//!   holds both references introduces them.

use std::collections::HashMap;
use std::sync::Arc;

use drt_caps::{CapSet, Effect, Grant, Principal};
use drt_config::peer::{QueueAddress, Sender, SENDER_KEY};
use drt_config::project::{BadNodePath, NodePath};
use drt_config::{Budget, Numeric, Tier};

use crate::engine::{
    Engine, EngineError, Instance, LoadSpec, ProgramBytes, PushOutcome, QueueHandle, RestoreSpec,
    Step, UsageReport, WaitSet,
};
use crate::refs::EndpointRef;
use crate::InstanceId;

/// The capability that gates `system/lifecycle`.
pub const CAP_LIFECYCLE: &str = "lifecycle";

const DEFAULT_MAX_INSTANCES: u32 = 256;
const DEFAULT_SPAWN_RATE: u32 = 8;
const MAX_CAPS: usize = 32;
const MAX_CAP_LEN: usize = 96;
/// How many messages may wait for a non-resident instance. Bounded on
/// purpose: an unbounded wake buffer would be the one place in the system
/// where backpressure was invisible.
const MAX_PENDING: usize = 16;
const MAX_QNAME: usize = 64;
/// Event details are clamped exactly as `emit_event` clamps them.
const MAX_EVENT_DETAIL: usize = 191;
/// The queue an endpoint reference delivers into. One per instance: a
/// reference names an instance, and what it does with its inbox is the
/// program's business.
pub const INBOX: &str = "inbox";

/// The four-row delivery table's answers, plus the refusals around it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SwarmError {
    /// Dead, unknown, or cached without `wake_on_message`: from a sender's
    /// point of view, not there. Immediate, never blocking.
    #[error("gone")]
    Gone,
    /// No such instance.
    #[error("no such instance")]
    Unknown,
    /// The named queue does not exist on the destination.
    #[error("no such queue")]
    UnknownQueue,
    /// A bounded thing is full: the destination queue, the wake buffer, the
    /// instance table, or the capability count.
    #[error("{0}")]
    Limit(String),
    /// Everything else, worded to be read.
    #[error("{0}")]
    Error(String),
}

/// The outcome of driving one instance, reported by the host. The swarm
/// classifies a stop as `exceeded`/`faulted`/`exited` — three different
/// events because a supervisor's response to each is different.
#[derive(Debug)]
pub enum Driven {
    /// Still going (running or parked).
    Alive,
    /// Ran to completion.
    Exited,
    /// A guest error, with the message.
    Faulted(String),
}

/// The host vtable (11.5's shape, in Rust): the swarm cannot drive anything
/// by itself, because driving means something different in every
/// environment — a thread, a task, an orchestrator tick. The portable part
/// is bookkeeping.
///
/// `attached`/`detached` are `create`/`destroy` for whatever the host keeps
/// per instance: called on build and wake, and on hibernate and death. A
/// host that keeps nothing implements neither.
pub trait SwarmHost {
    /// `caps` is the instance's own attenuated set — what a host mediating
    /// its own resources (hostcalls above all) gates against, the same
    /// question the swarm asks about queues.
    fn drive(&mut self, id: InstanceId, caps: &CapSet, inst: &mut dyn Instance) -> Driven;
    /// The first half of a split drive (experimental, used when
    /// [`Swarm::set_drive_threads`] is above 1): the bookkeeping, on the
    /// swarm's thread. Answer [`Begin::Run`] with the one engine call the
    /// instance needs, and the swarm makes it, maybe on another thread,
    /// then hands the result to [`SwarmHost::end`]. The default drives
    /// whole, here, so a host that never splits is still correct, only
    /// never parallel.
    fn begin(&mut self, id: InstanceId, caps: &CapSet, inst: &mut dyn Instance) -> Begin {
        Begin::Driven(self.drive(id, caps, inst))
    }
    /// The second half: what the engine call `begin` asked for answered.
    /// Only ever called after a `begin` that returned [`Begin::Run`]; the
    /// default is what [`StepHost`] does with a step, minus its bookkeeping.
    fn end(
        &mut self,
        _id: InstanceId,
        _caps: &CapSet,
        _inst: &mut dyn Instance,
        step: Result<Step, EngineError>,
    ) -> Driven {
        match step {
            Ok(Step::Parked(_) | Step::Yielded) => Driven::Alive,
            Ok(Step::Done) => Driven::Exited,
            Err(e) => Driven::Faulted(e.to_string()),
        }
    }
    fn attached(&mut self, _id: InstanceId) {}
    fn detached(&mut self, _id: InstanceId) {}
    /// The slot is gone for good: death, a kill, a subtree torn down.
    /// `detached` cannot tell that from a hibernation, and a host holding
    /// something per instance that must outlive residency but not the
    /// instance — a hostcall answer still in flight — needs the difference.
    /// A host that holds nothing across residency implements neither.
    fn released(&mut self, _id: InstanceId) {}
    /// Instances whose **vital** resource has ended since the last step
    /// (`doc/Plan-0.7.0.md` §3.3), each with the host's sentence saying
    /// which. The swarm ends each one — resident or cached alike, since a
    /// parked service is exactly the owner this is for — and tells its
    /// parent with the `ended` event, its own variant, so a supervisor
    /// can tell a service that finished from one that trapped without
    /// reading a reason string. A host holding nothing vital reports
    /// nothing.
    fn ended(&mut self) -> Vec<(InstanceId, String)> {
        Vec::new()
    }
    /// Messages the host has for instances unprompted (`doc/Plan-0.7.0.md`
    /// §3.4): `(instance, queue, msgpack)`, each delivered as a push from
    /// the runtime at the top of the step. A push that fails — queue full,
    /// instance gone, or cached without `wake_on_message` — is dropped
    /// exactly as any such push is; the host says the thing again when it
    /// is true again. A host with nothing to say reports nothing.
    /// Does `child`, a scope a spawn states on `capability`, fit inside
    /// `parent`, the scope on the parent's grant (`None` for none)? Asked at
    /// spawn. A host with connectors asks the one wired for the family; one
    /// without lets a child restate its parent's scope exactly and nothing
    /// else, which is safe whatever the scope means.
    fn narrows(
        &self,
        capability: &str,
        parent: Option<&drt_caps::Scope>,
        child: &drt_caps::Scope,
    ) -> Result<(), String> {
        let _ = capability;
        drt_caps::identical_scope(parent, child)
    }

    fn notices(&mut self) -> Vec<(InstanceId, String, Vec<u8>)> {
        Vec::new()
    }
}

/// What [`SwarmHost::begin`] decided.
#[derive(Debug)]
pub enum Begin {
    /// Nothing for the engine to do, or the host did it already.
    Driven(Driven),
    /// This engine call, then [`SwarmHost::end`] with its result.
    Run(Resume),
}

/// The one engine call a drive comes down to. The only part of a drive
/// that touches nothing but its own instance, which is why it is the part
/// that may run on another thread.
#[derive(Debug, Clone, Copy)]
pub enum Resume {
    /// `run`: a fresh program's first step.
    Run,
    /// `resume` with the queue that fired.
    Fired(QueueHandle),
    /// `resume_timeout`: the wait's time ran out.
    Timeout,
    /// `continue_turn`: it used its turn last time and goes on.
    Continue,
}

impl Resume {
    pub fn apply(self, inst: &mut dyn Instance) -> Result<Step, EngineError> {
        match self {
            Resume::Run => inst.run(),
            Resume::Fired(q) => inst.resume(q),
            Resume::Timeout => inst.resume_timeout(),
            Resume::Continue => inst.continue_turn(),
        }
    }
}

/// A host whose `drive` is one `run` or `resume` — the single-threaded
/// legitimate host `dvs.h` describes, not a stub. A parked instance is
/// resumed when one of its waited queues is ready; otherwise it stays parked
/// (the swarm owns no clock, so a timeout is someone else's to honour —
/// unlike the C bench harness, which times its own parks).
///
/// **Ready** is not the same question for both kinds of park. A program
/// waiting for a *message* is ready when its queue is non-empty; one waiting
/// for *space* in a full queue is ready when the queue has room. Answering
/// the wrong one resumes a program straight back into a push that fails
/// again, which is why `dv.h` §8.3 makes the host say which it means and why
/// [`WaitSet::for_space`] exists.
#[derive(Default)]
pub struct StepHost {
    /// The wait set each parked instance was last handed.
    ///
    /// `run` and `resume` already return the park as `Step::Parked`, so
    /// asking `current_wait()` for it again on the next step is asking the
    /// engine to repeat itself — a second `dv_waitset_get` across the FFI
    /// per message round trip, where the C harness's `host_drive` makes
    /// exactly one. An entry is dropped whenever residency changes, because
    /// queue handles are interned per residency and a woken instance's are
    /// not the ones it parked on.
    parked: HashMap<u32, WaitSet>,
    /// Instances that used their turn last drive and go on at the next.
    yielded: std::collections::HashSet<u32>,
}

impl StepHost {
    pub fn new() -> StepHost {
        StepHost::default()
    }
}

impl SwarmHost for StepHost {
    fn drive(&mut self, id: InstanceId, caps: &CapSet, inst: &mut dyn Instance) -> Driven {
        match self.begin(id, caps, inst) {
            Begin::Driven(driven) => driven,
            Begin::Run(resume) => {
                let step = resume.apply(inst);
                self.end(id, caps, inst, step)
            }
        }
    }

    fn begin(&mut self, id: InstanceId, _caps: &CapSet, inst: &mut dyn Instance) -> Begin {
        if self.yielded.remove(&id.0) {
            return Begin::Run(Resume::Continue);
        }
        // Cached, or asked for — the second is the restored-instance path,
        // whose park was never returned by anything here.
        let wait = match self.parked.get(&id.0) {
            Some(wait) => Some(*wait),
            None => inst.current_wait(),
        };
        match wait {
            None => Begin::Run(Resume::Run),
            Some(wait) => {
                let ready = |info: crate::engine::QueueStatus| {
                    if wait.for_space {
                        info.len < info.capacity
                    } else {
                        info.len > 0
                    }
                };
                let fired = wait
                    .queues()
                    .iter()
                    .copied()
                    .find(|&q| inst.queue_info(q).map(ready).unwrap_or(false));
                match fired {
                    Some(q) => Begin::Run(Resume::Fired(q)),
                    None => Begin::Driven(Driven::Alive),
                }
            }
        }
    }

    fn end(
        &mut self,
        id: InstanceId,
        _caps: &CapSet,
        _inst: &mut dyn Instance,
        step: Result<Step, EngineError>,
    ) -> Driven {
        match step {
            Ok(Step::Parked(wait)) => {
                self.parked.insert(id.0, wait);
                Driven::Alive
            }
            Ok(Step::Yielded) => {
                self.parked.remove(&id.0);
                self.yielded.insert(id.0);
                Driven::Alive
            }
            Ok(Step::Done) => {
                self.parked.remove(&id.0);
                Driven::Exited
            }
            Err(e) => {
                self.parked.remove(&id.0);
                Driven::Faulted(e.to_string())
            }
        }
    }

    // Build, wake, hibernate and death all change residency, and handles do
    // not survive it.
    fn attached(&mut self, id: InstanceId) {
        self.parked.remove(&id.0);
        self.yielded.remove(&id.0);
    }

    fn detached(&mut self, id: InstanceId) {
        self.parked.remove(&id.0);
        self.yielded.remove(&id.0);
    }
}

struct Pending {
    queue: String,
    msg: Vec<u8>,
}

struct Slot {
    /// 0 when the slot is free. A handle is never reused.
    id: u32,
    parent: u32,
    /// Where this instance sits in the tree: `root`, `root/intake`,
    /// `root/intake/worker`. **Derived at spawn from the parent's path**,
    /// never declared by the spawning program beyond the last segment, which
    /// is what makes it usable as the subject of an audit record.
    ///
    /// A free slot's path is never read; it holds the root path rather than an
    /// `Option` so that every read is a path and not an unwrap.
    path: NodePath,
    inst: Option<Box<dyn Instance>>,
    caps: Arc<CapSet>,
    budget: Budget,
    numeric: Numeric,
    unsafe_stdlib: bool,
    unsafe_debug: bool,
    wake_on_message: bool,
    alive: bool,
    /// Scratch, used only by `kill_subtree`.
    doomed: bool,
    /// The cache: the instance's whole state while it is not resident.
    snap: Option<Vec<u8>>,
    /// What arrived for it in the meantime, oldest first.
    pending: Vec<Pending>,
    /// A lifecycle request popped but throttled: processed first next step.
    deferred: Option<Vec<u8>>,
    /// Messages this instance pushed through an endpoint whose far end had
    /// no room (or no inbox yet), at most one per far end, retried first
    /// every step. Holding one stops that endpoint draining, so the
    /// sender's own endpoint queue fills and its push answers "full":
    /// backpressure the sender can see, not a buffer that grows. Keyed by
    /// far end rather than token, because tokens are per residency.
    held: Vec<(u32, Vec<u8>)>,
    /// Whether this instance has been handed something that may carry an
    /// endpoint reference (a `spawned` or `ref` event, a routed message),
    /// so its engine instance binds them: set once, and re-applied to the
    /// fresh instance every wake builds.
    endpoints: bool,
    /// Queue handles already resolved for *this residency*. A handle is
    /// runtime identity — valid only for the instance that issued it — so
    /// this is cleared wherever `inst` changes: build, hibernate, wake.
    /// A short `Vec` rather than a map: an instance uses a handful of queue
    /// names, and a map's allocation would cost more than the scan saves.
    handles: Vec<(String, QueueHandle)>,
}

impl Slot {
    fn free() -> Self {
        Slot {
            id: 0,
            parent: 0,
            path: NodePath::root(),
            inst: None,
            caps: CapSet::root(Vec::new()),
            budget: Budget::default(),
            numeric: Numeric::default(),
            unsafe_stdlib: false,
            unsafe_debug: false,
            wake_on_message: false,
            alive: false,
            doomed: false,
            snap: None,
            pending: Vec::new(),
            deferred: None,
            held: Vec::new(),
            endpoints: false,
            handles: Vec::new(),
        }
    }
}

pub struct Swarm<H: SwarmHost> {
    engine: Arc<dyn Engine>,
    host: H,
    slots: Vec<Slot>,
    /// Handle to slot index. `dvs.c` scans the table on every call that
    /// takes a handle — its own bench notes that "a host walking its own
    /// roster is quadratic in the swarm size" — and `Swarm::push` pays that
    /// scan for every message. A slot never moves (the `Vec` only grows,
    /// and `release` blanks in place), so an index is safe to hold.
    index: HashMap<u32, usize>,
    max_instances: usize,
    next_id: u32,
    spawn_rate: u32,
    spawns_this_step: u32,
    allow_hibernation: bool,
    allow_bytecode: bool,
    unsafe_stdlib: bool,
    unsafe_debug: bool,
    host_identity: Option<String>,
    /// How many threads drive instances within a step. 1, the default, is
    /// the classic one-at-a-time loop, unchanged. Above 1 the step uses the
    /// split drive ([`SwarmHost::begin`] / [`SwarmHost::end`]), and the
    /// engine calls between them run on [`crate::parallel`]'s pool where
    /// the build has one.
    drive_threads: usize,
    pool: Option<crate::parallel::Pool>,
}

impl<H: SwarmHost> Swarm<H> {
    pub fn new(engine: Arc<dyn Engine>, host: H) -> Self {
        Self::with_limits(engine, host, 0, 0)
    }

    /// `0` means the built-in defaults rather than no limit — an unbounded
    /// default is the wrong shape for something whose failure mode is a
    /// fork bomb.
    pub fn with_limits(
        engine: Arc<dyn Engine>,
        host: H,
        max_instances: u32,
        spawns_per_step: u32,
    ) -> Self {
        Swarm {
            engine,
            host,
            slots: Vec::new(),
            index: HashMap::new(),
            max_instances: if max_instances != 0 {
                max_instances as usize
            } else {
                DEFAULT_MAX_INSTANCES as usize
            },
            next_id: 1,
            spawn_rate: if spawns_per_step != 0 {
                spawns_per_step
            } else {
                DEFAULT_SPAWN_RATE
            },
            spawns_this_step: 0,
            allow_hibernation: true,
            allow_bytecode: false,
            unsafe_stdlib: false,
            unsafe_debug: false,
            host_identity: None,
            drive_threads: 1,
            pool: None,
        }
    }

    /// Drive instances on up to `threads` threads within each step
    /// (experimental). `1` restores the classic loop exactly. A build
    /// without threads (the `parallel` feature off, or wasm) still takes
    /// the split-drive path above 1 but runs it inline, which is how that
    /// path is tested where there are no threads.
    ///
    /// What does not change: every step still ends with every driven
    /// instance back in its slot, so lifecycle, endpoint routing, wakes and
    /// the hostcall pump stay on the calling thread, in slot order. What
    /// does: a stop (exit, fault, budget) is acted on after every instance
    /// in the step was driven, not between drives, so a child its parent
    /// kills this step may be driven once more first.
    pub fn set_drive_threads(&mut self, threads: usize) {
        self.drive_threads = threads.max(1);
        self.pool = crate::parallel::Pool::new(self.drive_threads);
    }

    pub fn drive_threads(&self) -> usize {
        self.drive_threads
    }

    /// Hibernation is on by default; this is a host's opt-out, refused by
    /// name at the call rather than merely unused.
    pub fn allow_hibernation(&mut self, allow: bool) {
        self.allow_hibernation = allow;
    }

    /// Let spawn requests carry compiled chunks. Off by default: the
    /// bytecode verifier does not exist, so this is the GUARANTEES.md
    /// decision, made once per deployment rather than per request.
    pub fn allow_bytecode(&mut self, allow: bool) {
        self.allow_bytecode = allow;
    }

    /// `io`/`os`/`package` for this swarm's instances. The root takes this,
    /// children inherit and may narrow (`sealed = true` in a spawn request),
    /// never widen.
    /// The whole `debug` library rather than the narrowed one, for
    /// instances built after this call. See [`LoadSpec::unsafe_debug`] for
    /// what it puts back and what that costs; a debugger wants it and a
    /// deployment does not.
    pub fn allow_unsafe_debug(&mut self, allow: bool) {
        self.unsafe_debug = allow;
    }

    pub fn allow_unsafe_stdlib(&mut self, allow: bool) {
        self.unsafe_stdlib = allow;
    }

    /// Give this swarm an identity, and every snapshot it takes carries it:
    /// a foreign or missing stamp is then refused at wake. Set it once,
    /// before anything hibernates. `None` clears it.
    pub fn set_host_identity(&mut self, identity: Option<&str>) {
        self.host_identity = match identity {
            Some(s) if !s.is_empty() => Some(s.to_string()),
            _ => None,
        };
    }

    // ---------------------------------------------------------- the table --

    fn find(&self, id: InstanceId) -> Option<usize> {
        if id.0 == 0 {
            return None;
        }
        self.index.get(&id.0).copied()
    }

    fn claim(&mut self) -> Option<usize> {
        let index = match self.slots.iter().position(|s| s.id == 0) {
            Some(i) => i,
            None if self.slots.len() < self.max_instances => {
                self.slots.push(Slot::free());
                self.slots.len() - 1
            }
            None => return None,
        };
        self.slots[index] = Slot::free();
        self.slots[index].id = self.next_id;
        self.index.insert(self.next_id, index);
        self.next_id += 1;
        Some(index)
    }

    fn release(&mut self, index: usize) {
        let id = self.slots[index].id;
        // A cached instance's host context was already detached when it
        // hibernated — the same contract a spawn has, in reverse.
        if self.slots[index].inst.is_some() {
            self.host.detached(InstanceId(id));
        }
        self.host.released(InstanceId(id));
        self.index.remove(&id);
        self.slots[index] = Slot::free();
        // The slot is free; the handle is not reused.
    }

    /// Make, load and budget an instance for an already-claimed slot.
    fn build(&mut self, index: usize, code: &[u8]) -> Result<(), String> {
        let slot = &self.slots[index];
        let spec_budget = slot.budget;
        let spec_numeric = slot.numeric;
        let unsafe_stdlib = slot.unsafe_stdlib;
        let unsafe_debug = slot.unsafe_debug;
        let program = match std::str::from_utf8(code) {
            Ok(text) => ProgramBytes::Source(text),
            Err(_) if self.allow_bytecode => ProgramBytes::Bytecode(code),
            Err(_) => {
                return Err(
                    "the code is not source text, and bytecode spawns are switched off for \
                     this swarm (allow_bytecode)"
                        .to_string(),
                )
            }
        };
        let inst = self
            .engine
            .load(LoadSpec {
                program,
                name: "=agent",
                budget: spec_budget,
                numeric: spec_numeric,
                unsafe_stdlib,
                unsafe_debug,
            })
            .map_err(|e| format!("the program would not load: {e}"))?;
        let slot = &mut self.slots[index];
        slot.inst = Some(inst);
        slot.handles.clear();
        slot.alive = true;
        let id = slot.id;
        self.host.attached(InstanceId(id));
        Ok(())
    }

    /// Put a program in as the root. Its capabilities are whatever the
    /// caller grants and are the ceiling for everything below; a root
    /// granted nothing gets a swarm that can never spawn, which is a
    /// legitimate configuration and not a mistake.
    pub fn root(
        &mut self,
        code: &[u8],
        caps: Vec<Grant>,
        budget: Budget,
    ) -> Result<InstanceId, SwarmError> {
        self.root_with_numeric(code, caps, budget, Numeric::default())
    }

    /// The root, with numeric bounds. `root` is this with none stated,
    /// which is the ceiling every child then attenuates from -- a root
    /// stating nothing is a deployment that has not bounded numeric work,
    /// exactly as a root stating no budget has not bounded instructions.
    pub fn root_with_numeric(
        &mut self,
        code: &[u8],
        caps: Vec<Grant>,
        budget: Budget,
        numeric: Numeric,
    ) -> Result<InstanceId, SwarmError> {
        check_grant_names(&caps).map_err(SwarmError::Error)?;
        let index = self.claim().ok_or_else(|| {
            SwarmError::Limit(format!(
                "the instance table is full ({})",
                self.max_instances
            ))
        })?;
        {
            let slot = &mut self.slots[index];
            slot.parent = 0;
            slot.path = NodePath::root();
            slot.caps = CapSet::root_held_by(Principal(slot.path.to_string()), caps);
            slot.budget = budget;
            slot.numeric = numeric;
            slot.unsafe_stdlib = self.unsafe_stdlib;
            slot.unsafe_debug = self.unsafe_debug;
        }
        match self.build(index, code) {
            Ok(()) => Ok(InstanceId(self.slots[index].id)),
            Err(why) => {
                self.release(index);
                Err(SwarmError::Error(why))
            }
        }
    }

    /// The host, for state the host itself keeps — a deployment reading
    /// its own pending deadlines, a test reading its counters. In `dvs.c`
    /// the host owns the `ud` it registered and never lost sight of it;
    /// here the swarm holds the host, so the sight line is this accessor.
    pub fn host(&self) -> &H {
        &self.host
    }

    /// The host, mutably: for what the host accumulates between steps and
    /// hands over — a pump's report of what a dead node's connectors lost.
    pub fn host_mut(&mut self) -> &mut H {
        &mut self.host
    }

    pub fn alive(&self) -> usize {
        self.slots.iter().filter(|s| s.id != 0 && s.alive).count()
    }

    /// Every live handle, in table order — the roster `drt ps` walks.
    pub fn ids(&self) -> Vec<InstanceId> {
        self.slots
            .iter()
            .filter(|s| s.id != 0 && s.alive)
            .map(|s| InstanceId(s.id))
            .collect()
    }

    /// One slot's cost. Unlike `dvs.c`, which allocates `max_instances`
    /// slots up front, the table here grows to what has been claimed — so
    /// the memory a swarm reserves is [`Swarm::slots_allocated`] × this,
    /// not the bound × this.
    pub const fn slot_bytes() -> usize {
        std::mem::size_of::<Slot>()
    }

    /// How many slots the table actually holds, used or free.
    pub fn slots_allocated(&self) -> usize {
        self.slots.len()
    }

    /// Where an instance sits in the tree. The subject of a GSR request, and
    /// the identity a grant attaches to -- consent.md §7 binds a grant to the
    /// node path rather than to the instance, so a restart does not re-prompt.
    pub fn path(&self, id: InstanceId) -> Option<&NodePath> {
        let index = self.find(id)?;
        Some(&self.slots[index].path)
    }

    pub fn parent(&self, id: InstanceId) -> Option<InstanceId> {
        let index = self.find(id)?;
        Some(InstanceId(self.slots[index].parent))
    }

    /// Live instance access, for a host that pumps queues directly.
    pub fn instance_mut(&mut self, id: InstanceId) -> Option<&mut (dyn Instance + '_)> {
        let index = self.find(id)?;
        self.slots[index].inst.as_deref_mut().map(|inst| inst as _)
    }

    pub fn resident(&self, id: InstanceId) -> bool {
        self.find(id)
            .map(|i| self.slots[i].alive && self.slots[i].inst.is_some())
            .unwrap_or(false)
    }

    /// What this instance has spent and holds right now.
    ///
    /// `None` for a hibernated instance, and that is an answer rather than
    /// a gap: a parked instance is not running and holds no heap, so there
    /// is no "now" to report. What it consumed before parking travels in
    /// its snapshot and comes back with it, because a budget spans
    /// residencies.
    ///
    /// Until this existed, these numbers reached the outside only inside a
    /// lifecycle event a *guest* triggered by querying a descendant, so a
    /// host driving the swarm could not see what its own instances cost.
    pub fn usage(&self, id: InstanceId) -> Option<UsageReport> {
        self.find(id)
            .and_then(|i| self.slots[i].inst.as_deref())
            .map(|inst| inst.usage())
    }

    /// Whether a message can bring this instance back from the cache. The
    /// four-row delivery table makes a cached instance *without* this flag
    /// `Gone` to every sender, so a host residency policy that hibernates
    /// one is not saving memory, it is disconnecting a mailbox.
    pub fn wake_on_message(&self, id: InstanceId) -> bool {
        self.find(id)
            .map(|i| self.slots[i].wake_on_message)
            .unwrap_or(false)
    }

    /// The bytes a hibernated instance was snapshotted to, for a test that
    /// asserts what a snapshot does *not* contain — a key the host derived
    /// on the instance's behalf must be in neither its heap nor here.
    /// `None` while the instance is resident.
    pub fn snapshot(&self, id: InstanceId) -> Option<&[u8]> {
        self.find(id).and_then(|i| self.slots[i].snap.as_deref())
    }

    pub fn cached_size(&self, id: InstanceId) -> usize {
        self.find(id)
            .and_then(|i| self.slots[i].snap.as_ref().map(Vec::len))
            .unwrap_or(0)
    }

    pub fn budget(&self, id: InstanceId) -> Option<Budget> {
        self.find(id).map(|i| self.slots[i].budget)
    }

    /// One instance's numeric bounds, as enforcement runs on them -- the
    /// resolved pair, not the requested one. The roster question beside
    /// [`Swarm::budget`].
    pub fn numeric(&self, id: InstanceId) -> Option<Numeric> {
        self.find(id).map(|i| self.slots[i].numeric)
    }

    /// Whether a fast-tier numeric kernel has actually run in one instance.
    ///
    /// The roster's half of `dv_numeric_touched_fast`: `drt ps` walks
    /// [`Swarm::ids`] and asks this of each, the way it asks
    /// [`Swarm::budget`]. `None` for an id that is not in the roster;
    /// `Some(false)` for one that is resident and has run no fast kernel,
    /// and for a hibernated one, whose flag went with its instance.
    pub fn numeric_touched_fast(&self, id: InstanceId) -> Option<bool> {
        let index = self.find(id)?;
        Some(
            self.slots[index]
                .inst
                .as_deref()
                .map(|inst| inst.numeric_touched_fast())
                .unwrap_or(false),
        )
    }

    /// The capability set, with its provenance — for a host that logs or
    /// audits. Enforcement asks [`Swarm::holds`]; auditability needs the set
    /// readable out.
    pub fn caps(&self, id: InstanceId) -> Option<Arc<CapSet>> {
        self.find(id).map(|i| Arc::clone(&self.slots[i].caps))
    }

    pub fn holds(&self, id: InstanceId, cap: &str) -> bool {
        self.find(id)
            .map(|i| self.slots[i].caps.holds(cap))
            .unwrap_or(false)
    }

    /// Attenuation only, no exceptions: granting is holding.
    pub fn may_grant(&self, parent: InstanceId, cap: &str) -> bool {
        self.holds(parent, cap)
    }

    // -------------------------------------------------------------- events --

    /// Push an event into an instance's `system/events`, if it declared one.
    /// Monitor semantics only, one-directional: a parent hears about a
    /// child; a child hears nothing about a parent. A full events queue is
    /// not an error and not a retry — a supervisor that does not drain its
    /// events has chosen to miss them.
    /// A stop event, with the audit trail's flag on it.
    ///
    /// `touched_fast` rides beside the fate rather than in it because they
    /// answer different questions: `exceeded`/`faulted`/`exited` is how the
    /// instance ended, and this is whether anything it computed carries a
    /// cross-target guarantee. A supervisor deciding whether to trust a
    /// result needs both, and needs them in the one message that says the
    /// instance is gone.
    ///
    /// Omitted when false, so the event a deployment without numeric work
    /// sees is byte-identical to the one it saw before this existed.
    fn emit_stop(
        &mut self,
        to: u32,
        what: &str,
        about: u32,
        detail: Option<&str>,
        touched_fast: bool,
    ) {
        self.emit_with(to, what, about, detail, touched_fast);
    }

    fn emit(&mut self, to: u32, what: &str, about: u32, detail: Option<&str>) {
        self.emit_with(to, what, about, detail, false);
    }

    /// An event with fields beyond the fixed four: the endpoint reference
    /// on `spawned` and `ref`.
    fn emit_extra(
        &mut self,
        to: u32,
        what: &str,
        about: u32,
        detail: Option<&str>,
        extra: &[(&str, rmpv::Value)],
    ) {
        self.emit_fields(to, what, about, detail, false, extra);
    }

    fn emit_with(
        &mut self,
        to: u32,
        what: &str,
        about: u32,
        detail: Option<&str>,
        touched_fast: bool,
    ) {
        self.emit_fields(to, what, about, detail, touched_fast, &[]);
    }

    fn emit_fields(
        &mut self,
        to: u32,
        what: &str,
        about: u32,
        detail: Option<&str>,
        touched_fast: bool,
        extra: &[(&str, rmpv::Value)],
    ) {
        if !extra.is_empty() {
            self.enable_endpoints(to);
        }
        let Some(index) = self.find(InstanceId(to)) else {
            return;
        };
        let Some(inst) = self.slots[index].inst.as_deref_mut() else {
            return;
        };
        let Some(q) = inst.queue("system/events") else {
            return; // it did not declare one; nothing to say
        };
        let mut map = vec![
            ("event".into(), rmpv::Value::from(what)),
            ("id".into(), rmpv::Value::from(about)),
        ];
        if let Some(detail) = detail {
            let clamped = clamp_utf8(detail, MAX_EVENT_DETAIL);
            map.push(("detail".into(), rmpv::Value::from(clamped)));
        }
        if touched_fast {
            map.push(("numeric_touched_fast".into(), rmpv::Value::Boolean(true)));
        }
        for (key, value) in extra {
            map.push(((*key).into(), value.clone()));
        }
        let mut buf = Vec::new();
        if rmpv::encode::write_value(&mut buf, &rmpv::Value::Map(map)).is_ok() {
            let _ = inst.push(q, &buf);
        }
    }

    // -------------------------------------------------------- subtree kill --

    /// Kill an instance and everything below it, by mark and sweep over the
    /// flat table — no recursion, so unbounded delegation depth cannot meet
    /// the stack, and a parentage cycle cannot hang it.
    fn kill_subtree(&mut self, id: InstanceId, notify_parent: bool) {
        let Some(target) = self.find(id) else { return };
        let parent = self.slots[target].parent;
        for slot in &mut self.slots {
            slot.doomed = false;
        }
        self.slots[target].doomed = true;
        loop {
            let mut changed = false;
            for i in 0..self.slots.len() {
                let slot = &self.slots[i];
                if slot.id == 0 || slot.doomed || slot.parent == 0 {
                    continue;
                }
                let parent_doomed = self
                    .find(InstanceId(slot.parent))
                    .map(|p| self.slots[p].doomed)
                    .unwrap_or(false);
                if parent_doomed {
                    self.slots[i].doomed = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        // Release after marking, never during: a slot freed mid-walk would
        // break the parent lookups the walk still depends on.
        for i in 0..self.slots.len() {
            if self.slots[i].id != 0 && self.slots[i].doomed {
                self.release(i);
            }
        }
        if notify_parent && parent != 0 {
            self.emit(parent, "exited", id.0, Some("killed"));
        }
    }

    pub fn kill(&mut self, id: InstanceId) -> Result<(), SwarmError> {
        if self.find(id).is_none() {
            return Err(SwarmError::Unknown);
        }
        self.kill_subtree(id, true);
        Ok(())
    }

    // ---------------------------------------------------- hibernate / wake --

    /// Swap an instance out to the cache. It must be parked; a running or
    /// already non-resident instance is refused rather than forced.
    pub fn hibernate(&mut self, id: InstanceId) -> Result<(), SwarmError> {
        let Some(index) = self.find(id) else {
            return Err(SwarmError::Gone);
        };
        if !self.slots[index].alive {
            return Err(SwarmError::Gone);
        }
        if !self.allow_hibernation {
            return Err(SwarmError::Error(
                "hibernation is switched off for this swarm: this host called \
                 allow_hibernation(false). Call it with true to switch it back on."
                    .to_string(),
            ));
        }
        if self.slots[index].inst.is_none() {
            return Ok(()); // already cached; asking twice is not an error
        }
        let identity = self.host_identity.clone();
        let inst = self.slots[index]
            .inst
            .as_deref_mut()
            .expect("checked above");
        let snap = inst
            .snapshot(identity.as_deref())
            .map_err(|e| SwarmError::Error(format!("instance {} will not hibernate: {e}", id.0)))?;
        let slot = &mut self.slots[index];
        slot.snap = Some(snap);
        // The host's context goes with the instance; waking calls `attached`
        // again, the same contract a spawn has. The handles go with it too:
        // they named queues in an instance that no longer exists.
        slot.inst = None;
        slot.handles.clear();
        self.host.detached(id);
        Ok(())
    }

    pub fn wake(&mut self, id: InstanceId) -> Result<(), SwarmError> {
        let Some(index) = self.find(id) else {
            return Err(SwarmError::Gone);
        };
        if !self.slots[index].alive {
            return Err(SwarmError::Gone);
        }
        if self.slots[index].inst.is_some() {
            return Ok(()); // already resident
        }
        let Some(snap) = self.slots[index].snap.take() else {
            return Err(SwarmError::Error(format!(
                "instance {} has no cached snapshot",
                id.0
            )));
        };
        let identity = self.host_identity.clone();
        let budget = self.slots[index].budget;
        let numeric = self.slots[index].numeric;
        let unsafe_stdlib = self.slots[index].unsafe_stdlib;
        let unsafe_debug = self.slots[index].unsafe_debug;
        let mut inst = match self.engine.restore(RestoreSpec {
            snapshot: &snap,
            host_stamp: identity.as_deref(),
            budget,
            numeric,
            unsafe_stdlib,
            unsafe_debug,
        }) {
            Ok(inst) => inst,
            Err(e) => {
                // Put the bytes back: the caller decides the instance's fate.
                self.slots[index].snap = Some(snap);
                return Err(SwarmError::Error(format!(
                    "instance {} will not restore: {e}",
                    id.0
                )));
            }
        };
        if self.slots[index].endpoints {
            inst.enable_endpoints();
        }
        // The buffer drains here, before any live push can reach the
        // instance. A message refused now is dropped rather than kept: the
        // queue it names is bounded, the sender was already told Ok, and
        // holding it would be an unbounded buffer wearing a different name.
        for pending in self.slots[index].pending.drain(..) {
            if let Some(q) = inst.queue(&pending.queue) {
                let _ = inst.push(q, &pending.msg);
            }
        }
        self.slots[index].inst = Some(inst);
        self.slots[index].handles.clear();
        self.host.attached(id);
        Ok(())
    }

    // ----------------------------------------------------------- delivery --

    /// Resolve a queue by name for a resident instance, remembering the
    /// answer. Every message would otherwise pay a `dv_queue_lookup` (a
    /// string lookup inside the guest) plus the engine's own intern scan —
    /// measured at 20-25% of a round trip (`bench/README.md`).
    fn resolve_queue(&mut self, index: usize, queue: &str) -> Option<QueueHandle> {
        if let Some((_, handle)) = self.slots[index]
            .handles
            .iter()
            .find(|(name, _)| name == queue)
        {
            return Some(*handle);
        }
        let handle = self.slots[index].inst.as_deref_mut()?.queue(queue)?;
        self.slots[index].handles.push((queue.to_string(), handle));
        Some(handle)
    }

    /// Deliver, saying who from.
    ///
    /// The host's side of the delivery table: resident → the queue; dead or
    /// unknown → [`SwarmError::Gone`], immediately; cached with
    /// `wake_on_message` → a bounded buffer, drained ahead of live pushes on
    /// the next step; cached without → gone.
    ///
    /// **Never blocks.** A full queue is [`SwarmError::Limit`] straight
    /// back to the caller, which decides inside its own deadline whether to
    /// retry; a consumer that is gone and one that is full look the same
    /// from here, which is the property that keeps a request from hanging
    /// on a wedged consumer. The guest's own park for space is a different
    /// thing entirely and is the engine's (`dv.h` §8.3).
    ///
    /// `addr` may not name a peer in this build; [`Swarm::push_to`] is
    /// where that is refused, and this function is the local half it calls.
    pub fn push(
        &mut self,
        id: InstanceId,
        queue: &str,
        from: &Sender,
        msg: &[u8],
    ) -> Result<(), SwarmError> {
        let msg: &[u8] = &attach_sender(msg, from);
        let Some(index) = self.find(id) else {
            return Err(SwarmError::Gone);
        };
        if !self.slots[index].alive {
            return Err(SwarmError::Gone);
        }
        if self.slots[index].inst.is_some() {
            let Some(q) = self.resolve_queue(index, queue) else {
                return Err(SwarmError::UnknownQueue);
            };
            let inst = self.slots[index]
                .inst
                .as_deref_mut()
                .expect("checked above");
            return match inst.push(q, msg) {
                Ok(PushOutcome::Accepted) => Ok(()),
                Ok(_) => Err(SwarmError::Limit(format!(
                    "'{queue}' did not accept the message"
                ))),
                Err(e) => Err(SwarmError::Error(e.to_string())),
            };
        }
        // Cached. An agent that did not ask to be woken is, from a sender's
        // point of view, not there.
        if !self.slots[index].wake_on_message {
            return Err(SwarmError::Gone);
        }
        if queue.is_empty() || queue.len() >= MAX_QNAME {
            return Err(SwarmError::Error(format!(
                "'{queue}' is not a usable queue name"
            )));
        }
        if self.slots[index].pending.len() >= MAX_PENDING {
            return Err(SwarmError::Limit(format!(
                "the wake buffer holds {MAX_PENDING} messages and is full"
            )));
        }
        self.slots[index].pending.push(Pending {
            queue: queue.to_string(),
            msg: msg.to_vec(),
        });
        Ok(())
    }

    /// Deliver to an address, which may name a peer.
    ///
    /// The entry point a node's write goes through, so that the shape of a
    /// cross-peer write is settled before one is possible. A peer component
    /// is refused by name here and nowhere else; a local address is
    /// [`Swarm::push`].
    pub fn push_to(
        &mut self,
        id: InstanceId,
        addr: &QueueAddress,
        from: &Sender,
        msg: &[u8],
    ) -> Result<(), SwarmError> {
        let queue = addr
            .deliverable()
            .map_err(|e| SwarmError::Error(e.to_string()))?;
        self.push(id, queue, from, msg)
    }

    // ----------------------------------------------- draining the lifecycle --

    /// Run the swarm one step: wake anything with buffered messages, drain
    /// every instance's `system/lifecycle`, then drive each resident
    /// instance once. One step rather than a loop — there is no scheduler in
    /// here, and a host that wants one writes it. Returns how many instances
    /// are alive, so a caller's loop condition is obvious.
    pub fn step(&mut self) -> usize {
        self.spawns_this_step = 0;
        // Vital resources first, before any wake: an owner whose reason to
        // exist is gone is ended where it lies, cached or resident, with
        // no guest rebuilt to notice.
        for (id, why) in self.host.ended() {
            let Some(index) = self.find(id) else { continue };
            if !self.slots[index].alive {
                continue;
            }
            let parent = self.slots[index].parent;
            self.kill_subtree(id, false);
            if parent != 0 {
                self.emit(parent, "ended", id.0, Some(&why));
            }
        }
        // Then what the host has to say, before the wake loop, so a cached
        // instance woken by a notice gets its whole step in the step the
        // notice arrived in — the readiness push (§3.4) is this.
        let notices = self.host.notices();
        if !notices.is_empty() {
            let from = Sender::runtime(NodePath::root());
            for (id, queue, msg) in notices {
                let _ = self.push(id, &queue, &from, &msg);
            }
        }
        // What instances pushed at each other last step, before the wake
        // loop for the notices' reason: a parked far end with
        // `wake_on_message` is woken in the step its message arrives.
        self.route_endpoints();
        // Waking first, so a woken instance gets a whole step in the same
        // step its message arrived in. A wake that fails is fatal: the
        // alternative is a handle alive, non-resident, and permanently
        // unreachable.
        for i in 0..self.slots.len() {
            let slot = &self.slots[i];
            if slot.id == 0 || !slot.alive || slot.inst.is_some() || slot.pending.is_empty() {
                continue;
            }
            let id = InstanceId(slot.id);
            let parent = slot.parent;
            if let Err(e) = self.wake(id) {
                let why = e.to_string();
                self.kill_subtree(id, false);
                if parent != 0 {
                    self.emit(parent, "faulted", id.0, Some(&why));
                }
            }
        }
        for i in 0..self.slots.len() {
            if self.slots[i].id != 0 && self.slots[i].alive {
                self.drain(i);
            }
        }
        if self.drive_threads > 1 {
            self.drive_split();
        } else {
            self.drive_each();
        }
        self.alive()
    }

    /// The classic drive: one instance at a time, each stop acted on
    /// before the next instance is driven.
    fn drive_each(&mut self) {
        for i in 0..self.slots.len() {
            let slot = &self.slots[i];
            // A cached instance is not driven: there is nothing to drive. It
            // is still alive and counted, because a handle that names a
            // snapshot is a handle a sender may legitimately push to.
            if slot.id == 0 || !slot.alive || slot.inst.is_none() {
                continue;
            }
            let id = slot.id;
            let driven = {
                let (host, slots) = (&mut self.host, &mut self.slots);
                let caps = Arc::clone(&slots[i].caps);
                let inst = slots[i].inst.as_deref_mut().expect("checked above");
                host.drive(InstanceId(id), &caps, inst)
            };
            self.settle_driven(id, driven);
        }
    }

    // depth: the split drive (experimental)

    /// The split drive: ask the host what each resident instance needs
    /// (`begin`, on this thread, in slot order), run every engine call that
    /// needs running at once on the pool, then hand each result back
    /// (`end`, this thread, slot order) and act on the stops.
    fn drive_split(&mut self) {
        let mut outcomes: Vec<(u32, Option<Driven>, Option<Resume>)> = Vec::new();
        for i in 0..self.slots.len() {
            let slot = &self.slots[i];
            if slot.id == 0 || !slot.alive || slot.inst.is_none() {
                continue;
            }
            let id = slot.id;
            let (host, slots) = (&mut self.host, &mut self.slots);
            let caps = Arc::clone(&slots[i].caps);
            let inst = slots[i].inst.as_deref_mut().expect("checked above");
            match host.begin(InstanceId(id), &caps, inst) {
                Begin::Driven(driven) => outcomes.push((id, Some(driven), None)),
                Begin::Run(resume) => outcomes.push((id, None, Some(resume))),
            }
        }
        // The jobs borrow their instances out of the table for the length
        // of the batch; nothing else touches the table meanwhile.
        let mut steps: Vec<Option<Result<Step, EngineError>>> = Vec::new();
        {
            let index = &self.index;
            let mut wanted: HashMap<usize, Resume> = HashMap::new();
            for (id, _, resume) in &outcomes {
                if let (Some(resume), Some(&at)) = (resume, index.get(id)) {
                    wanted.insert(at, *resume);
                }
            }
            let mut jobs: Vec<crate::parallel::Job<'_>> = self
                .slots
                .iter_mut()
                .enumerate()
                .filter_map(|(at, slot)| {
                    let resume = *wanted.get(&at)?;
                    let inst = slot.inst.as_deref_mut()?;
                    Some(crate::parallel::Job {
                        id: slot.id,
                        inst,
                        resume,
                        step: None,
                    })
                })
                .collect();
            crate::parallel::run(self.pool.as_ref(), &mut jobs);
            let mut by_id: HashMap<u32, Result<Step, EngineError>> = jobs
                .into_iter()
                .filter_map(|job| Some((job.id, job.step?)))
                .collect();
            for (id, _, _) in &outcomes {
                steps.push(by_id.remove(id));
            }
        }
        for ((id, driven, _), step) in outcomes.into_iter().zip(steps) {
            let driven = match (driven, step) {
                (Some(driven), _) => driven,
                (None, Some(step)) => {
                    let Some(i) = self.find(InstanceId(id)) else {
                        continue;
                    };
                    let (host, slots) = (&mut self.host, &mut self.slots);
                    let caps = Arc::clone(&slots[i].caps);
                    let Some(inst) = slots[i].inst.as_deref_mut() else {
                        continue;
                    };
                    host.end(InstanceId(id), &caps, inst, step)
                }
                (None, None) => continue,
            };
            self.settle_driven(id, driven);
        }
    }

    /// Act on what driving one instance said: nothing if it is alive,
    /// otherwise route what it pushed, end its subtree, and tell its parent.
    fn settle_driven(&mut self, id: u32, driven: Driven) {
        // Driving can free slots (a supervisor may kill its own subtree
        // through a later host call); re-find before acting.
        let Some(index) = self.find(InstanceId(id)) else {
            return;
        };
        match driven {
            Driven::Alive => {}
            outcome => {
                let parent = self.slots[index].parent;
                let inst = self.slots[index].inst.as_deref();
                let over = inst.map(|inst| inst.exceeded()).unwrap_or(false);
                // Read here, with the instance still alive: the flag is
                // the instance's and goes with it, and a supervisor
                // asking afterwards would be asking about nothing.
                let touched_fast = inst
                    .map(|inst| inst.numeric_touched_fast())
                    .unwrap_or(false);
                let (what, why) = match (&outcome, over) {
                    (_, true) => ("exceeded", None),
                    (Driven::Faulted(msg), false) => ("faulted", Some(msg.clone())),
                    _ => ("exited", None),
                };
                // What it pushed before it stopped still goes. A held
                // message, if any, is lost with the slot.
                self.route_slot(index);
                self.kill_subtree(InstanceId(id), false);
                if parent != 0 {
                    self.emit_stop(parent, what, id, why.as_deref(), touched_fast);
                }
            }
        }
    }

    /// Drain one instance's lifecycle queue. The capability check is here
    /// and not at declare time: a program without the lifecycle capability
    /// may declare the queue and write to it all it likes, and nothing will
    /// ever read it — refusal by mechanism, not by special case.
    fn drain(&mut self, index: usize) {
        let id = self.slots[index].id;
        if self.slots[index].inst.is_none() || !self.slots[index].alive {
            return;
        }
        if !self.slots[index].caps.holds(CAP_LIFECYCLE) {
            return;
        }
        loop {
            // A throttled spawn from a previous step goes first, in order.
            let msg: Vec<u8> = if let Some(deferred) = self.slots[index].deferred.take() {
                deferred
            } else {
                let Some(inst) = self.slots[index].inst.as_deref_mut() else {
                    return;
                };
                let Some(q) = inst.queue("system/lifecycle") else {
                    return; // it never declared one
                };
                match inst.pop(q) {
                    Ok(Some(msg)) => msg,
                    _ => return,
                }
            };
            if msg.len() > crate::REQUEST_CAP_BYTES {
                self.emit(id, "denied", 0, Some("the request is too large"));
                continue;
            }
            let request = read_request(&msg);
            let op = match request.as_ref().and_then(|r| field_str(r, "op")) {
                Some(op) => op,
                None => {
                    self.emit(id, "denied", 0, Some("no op in the request"));
                    continue;
                }
            };
            // The rate limit is a rate, not a filter: a spawn the limit
            // refuses is held and re-tried next step, in order, and one
            // "throttled" event per step tells the requester to back off.
            if op == "spawn" && self.spawns_this_step >= self.spawn_rate {
                self.slots[index].deferred = Some(msg);
                self.emit(id, "throttled", 0, Some("spawn rate limit"));
                return;
            }
            let request = request.expect("op was read from it");
            match op.as_str() {
                "spawn" => self.do_spawn(index, &request),
                "kill" => self.do_kill(index, &request),
                "query" => self.do_query(index, &request),
                "hibernate" => self.do_hibernate(index, &request),
                "ref" => self.do_ref(index, &request),
                other => self.emit(id, "denied", 0, Some(other)),
            }
            // Acting on a request may have freed this slot or swapped its
            // instance out (a program may hibernate itself). Re-check.
            let slot = &self.slots[index];
            if slot.id != id || !slot.alive || slot.inst.is_none() {
                return;
            }
        }
    }

    fn do_spawn(&mut self, parent_index: usize, request: &rmpv::Value) {
        let parent_id = self.slots[parent_index].id;
        if self.spawns_this_step >= self.spawn_rate {
            // Normally unreachable (drain defers first), kept because a
            // limit enforced only in the caller is one refactor from gone.
            self.emit(parent_id, "denied", 0, Some("spawn rate limit"));
            return;
        }
        let Some(code) = field_bytes(request, "code") else {
            self.emit(parent_id, "denied", 0, Some("no code in the spawn request"));
            return;
        };
        let mut grants = match field_caps(request) {
            Ok(grants) => grants,
            Err(()) => {
                self.emit(parent_id, "denied", 0, Some("malformed caps"));
                return;
            }
        };
        // Attenuation, before anything is built: a denied spawn costs
        // nothing and leaves nothing behind. The named capability comes back
        // in the event so the requester knows which grant was refused.
        // Parent denies are carried automatically: a spawn request names
        // capabilities, and a name must never shed a deny.
        grants.extend(
            self.slots[parent_index]
                .caps
                .grants()
                .iter()
                .filter(|g| g.effect == Effect::Deny)
                .cloned(),
        );
        // The child's position in the tree, derived from its parent's. The
        // request may name the last segment -- a stateful node wants a stable
        // name -- and may not name anything else: reserved names are refused
        // here, which is what "`drt` is a privileged name" actually means, and
        // a name carrying a separator would be a node claiming a position it
        // was not given.
        let requested_name = field_str(request, "name");
        let child_path = match derive_path(
            &self.slots[parent_index].path,
            requested_name.as_deref(),
            self.next_id,
        ) {
            Ok(path) => path,
            Err(e) => {
                self.emit(parent_id, "denied", 0, Some(&e.to_string()));
                return;
            }
        };
        let parent_caps = Arc::clone(&self.slots[parent_index].caps);
        // A scope the child states is checked by whoever knows what the
        // scope means: the host, which for a pump is the connector wired
        // for that family.
        let host = &self.host;
        let child_caps = match parent_caps.attenuate_scoped(
            Some(Principal(child_path.to_string())),
            Principal(self.slots[parent_index].path.to_string()),
            grants,
            &|capability, parent, child| host.narrows(capability, parent, child),
        ) {
            Ok(set) => set,
            Err(drt_caps::AttenuationError::NotHeldByParent { capability }) => {
                self.emit(parent_id, "denied", 0, Some(&capability));
                return;
            }
            Err(e) => {
                self.emit(parent_id, "denied", 0, Some(&e.to_string()));
                return;
            }
        };
        // Budgets attenuate, exactly as capabilities do, and for the same
        // reason: to a program a budget refusal and a capability refusal are
        // the same kind of event, so they arrive the same way -- `denied`,
        // with the reason named. `GUARANTEES.md` promises "a child holds a
        // subset of its parent's grants and nothing more"; before this,
        // that was true of caps and false of budgets.
        //
        // Two halves, and the second is the one easier to miss. A child that
        // *states* a looser bound is refused. A child that states nothing
        // resolves to the parent's ceiling rather than to unlimited -- saying
        // nothing was the cheaper escape of the two, because it needed no
        // intent at all. `fits_within` already reads an unstated bound as
        // inheriting, and `resolved_against` is what makes that true of the
        // budget actually enforced.
        let parent_budget = self.slots[parent_index].budget;
        let requested = field_budget(request);
        if !requested.fits_within(&parent_budget) {
            self.emit(
                parent_id,
                "denied",
                0,
                Some(
                    "budget: a child may state a smaller budget than its parent's, never a larger",
                ),
            );
            return;
        }
        let budget = requested.resolved_against(&parent_budget);
        // The same two halves once more, for the bound a budget does not
        // cover: a kernel's cost is elements processed, not instructions
        // the guest executed, so an instance that may spawn a child with a
        // looser element bound or a looser tier has no bound at all
        // (`doc/Plan-2026-09.md` §3.4). Refused the same way and through
        // the same channel, with the field named.
        let parent_numeric = self.slots[parent_index].numeric;
        let requested_numeric = field_numeric(request);
        if !requested_numeric.fits_within(&parent_numeric) {
            let which = if requested_numeric
                .max_elements
                .zip(parent_numeric.max_elements)
                .is_some_and(|(c, p)| c > p)
            {
                "numeric.max_elements: a child may state a smaller element bound than its \
                 parent's, never a larger"
            } else {
                "numeric.max_tier: a child may state a stricter tier than its parent's, never \
                 a looser one"
            };
            self.emit(parent_id, "denied", 0, Some(which));
            return;
        }
        let numeric = requested_numeric.resolved_against(&parent_numeric);
        let Some(child_index) = self.claim() else {
            self.emit(parent_id, "denied", 0, Some("the instance table is full"));
            return;
        };
        // Flags attenuate: inherit the parent's set; `sealed = true` drops
        // the stdlib, and nothing adds it.
        let child_stdlib = self.slots[parent_index].unsafe_stdlib && !field_bool(request, "sealed");
        // `sealed` drops both: a child that asked to be sealed did not ask
        // to keep the half of it that hands back unforgeable references.
        let child_debug = self.slots[parent_index].unsafe_debug && !field_bool(request, "sealed");
        {
            let slot = &mut self.slots[child_index];
            slot.parent = parent_id;
            slot.path = child_path;
            slot.caps = child_caps;
            slot.budget = budget;
            slot.numeric = numeric;
            slot.wake_on_message = field_bool(request, "wake_on_message");
            slot.unsafe_stdlib = child_stdlib;
            slot.unsafe_debug = child_debug;
        }
        match self.build(child_index, &code) {
            Ok(()) => {
                self.spawns_this_step += 1;
                let child_id = self.slots[child_index].id;
                let reference = self.reference(child_id);
                self.emit_extra(parent_id, "spawned", child_id, None, &[("ref", reference)]);
            }
            Err(why) => {
                let gone = self.slots[child_index].id;
                self.release(child_index);
                self.emit(parent_id, "faulted", gone, Some(&why));
            }
        }
    }

    /// Only an ancestor may act on another instance. Parentage is the only
    /// relation this layer knows, and "any instance may kill any other"
    /// would make the capability set meaningless.
    fn is_ancestor(&self, ancestor: u32, of: usize) -> bool {
        let mut walk = self.slots[of].parent;
        while walk != 0 {
            if walk == ancestor {
                return true;
            }
            walk = self
                .find(InstanceId(walk))
                .map(|i| self.slots[i].parent)
                .unwrap_or(0);
        }
        false
    }

    fn do_kill(&mut self, parent_index: usize, request: &rmpv::Value) {
        let parent_id = self.slots[parent_index].id;
        let Some(target) = field_id(request, "id") else {
            self.emit(
                parent_id,
                "denied",
                0,
                Some("no usable id in the kill request"),
            );
            return;
        };
        let Some(target_index) = self.find(InstanceId(target)) else {
            self.emit(parent_id, "denied", target, Some("no such instance"));
            return;
        };
        if self.is_ancestor(parent_id, target_index) {
            self.kill_subtree(InstanceId(target), true);
        } else {
            self.emit(parent_id, "denied", target, Some("not a descendant"));
        }
    }

    /// `{op = "hibernate"}` swaps the requester out; with an `id`, a
    /// descendant — who still chooses the moment by choosing when to park.
    fn do_hibernate(&mut self, parent_index: usize, request: &rmpv::Value) {
        let parent_id = self.slots[parent_index].id;
        let parent_parent = self.slots[parent_index].parent;
        let mut who = parent_id;
        if let Some(target) = field_id(request, "id") {
            if target != parent_id {
                let Some(target_index) = self.find(InstanceId(target)) else {
                    self.emit(parent_id, "denied", target, Some("no such instance"));
                    return;
                };
                if !self.is_ancestor(parent_id, target_index) {
                    self.emit(parent_id, "denied", target, Some("not a descendant"));
                    return;
                }
                who = target;
            }
        }
        // `wake_on_message` may be set here as well as at spawn time, and
        // this is the better place: the program going to sleep is what knows
        // whether it wants to be woken. Absent, the spawn-time value stands.
        if field_bool(request, "wake_on_message") {
            if let Some(subject) = self.find(InstanceId(who)) {
                self.slots[subject].wake_on_message = true;
            }
        }
        if let Err(e) = self.hibernate(InstanceId(who)) {
            // The event goes to the requester: the thing that needs to know
            // is whatever asked.
            let why = e.to_string();
            self.emit(parent_id, "denied", who, Some(&why));
            return;
        }
        // An instance that hibernated itself is about to stop reading, so
        // its own parent is told instead.
        if who != parent_id {
            self.emit(parent_id, "hibernated", who, None);
        } else if parent_parent != 0 {
            self.emit(parent_parent, "hibernated", who, None);
        }
    }

    fn do_query(&mut self, parent_index: usize, request: &rmpv::Value) {
        let parent_id = self.slots[parent_index].id;
        let Some(target) = field_id(request, "id") else {
            self.emit(parent_id, "denied", 0, Some("no usable id in the query"));
            return;
        };
        let Some(target_index) = self.find(InstanceId(target)) else {
            self.emit(parent_id, "status", target, Some("gone"));
            return;
        };
        let slot = &self.slots[target_index];
        let (state, usage) = match slot.inst.as_deref() {
            None => ("cached", None),
            Some(inst) => (
                if slot.alive { "alive" } else { "dead" },
                Some(inst.usage()),
            ),
        };
        let usage = usage.unwrap_or_default();
        let detail = format!(
            "{state} insns={} mem_kb={}",
            usage.instructions, usage.memory_kb_peak
        );
        self.emit(parent_id, "status", target, Some(&detail));
    }

    /// `{op = "ref", id = n?}`: an endpoint reference to the requester
    /// itself (no `id`, or its own) or to a descendant, answered as
    /// `{event = "ref", id, ref}`. Ancestry gates it like every other op:
    /// a reference is the permission to push, so handing out one to a
    /// stranger would be the "any instance may reach any other" this layer
    /// refuses. A sibling's reference reaches you only from something that
    /// already holds it.
    fn do_ref(&mut self, index: usize, request: &rmpv::Value) {
        let me = self.slots[index].id;
        let target = match field(request, "id") {
            None => me,
            Some(_) => match field_id(request, "id") {
                Some(target) => target,
                None => {
                    self.emit(me, "denied", 0, Some("no usable id in the ref request"));
                    return;
                }
            },
        };
        if target != me {
            let Some(target_index) = self.find(InstanceId(target)) else {
                self.emit(me, "status", target, Some("gone"));
                return;
            };
            if !self.is_ancestor(me, target_index) {
                self.emit(me, "denied", target, Some("not a descendant"));
                return;
            }
        }
        let reference = self.reference(target);
        self.emit_extra(me, "ref", target, None, &[("ref", reference)]);
    }

    /// The endpoint reference that names instance `id`'s inbox, stamped
    /// with this swarm's identity so a snapshot woken somewhere else does
    /// not bind it to whatever has the same number there.
    fn reference(&self, id: u32) -> rmpv::Value {
        EndpointRef::local(format!("{id}/{INBOX}"), self.host_identity.clone()).to_value()
    }
}

// depth: routing what instances push at each other

impl<H: SwarmHost> Swarm<H> {
    /// Move every message waiting in a bound endpoint to its far end's
    /// inbox. Held messages go first and keep their endpoint closed to new
    /// ones until they land; a far end that is gone closes the endpoint, so
    /// the sender's next push answers "gone".
    fn route_endpoints(&mut self) {
        for i in 0..self.slots.len() {
            self.route_slot(i);
        }
    }

    /// One instance's share of [`Swarm::route_endpoints`]. Also called on
    /// an instance that has just finished, before its slot is released:
    /// "push, then return" is the ordinary last act of a worker, and the
    /// pushes would otherwise go down with the queue they sit in.
    fn route_slot(&mut self, i: usize) {
        {
            if self.slots[i].id == 0 || !self.slots[i].alive {
                return;
            }
            if !self.slots[i].held.is_empty() {
                let from = Sender::runtime(self.slots[i].path.clone());
                let held = std::mem::take(&mut self.slots[i].held);
                for (target, msg) in held {
                    self.enable_endpoints(target);
                    if let Err(SwarmError::Limit(_) | SwarmError::UnknownQueue) =
                        self.push(InstanceId(target), INBOX, &from, &msg)
                    {
                        self.slots[i].held.push((target, msg));
                    }
                    // Gone: dropped here, and the endpoint closes the next
                    // time it has something to send.
                }
            }
            let count = match self.slots[i].inst.as_deref() {
                Some(inst) => inst.endpoint_count(),
                None => return,
            };
            if count == 0 {
                return;
            }
            let from = Sender::runtime(self.slots[i].path.clone());
            for token in 1..=count {
                self.route_one(i, token, &from);
            }
        }
    }

    fn route_one(&mut self, index: usize, token: u32, from: &Sender) {
        let Some(inst) = self.slots[index].inst.as_deref_mut() else {
            return;
        };
        let Some(queue) = inst.endpoint_queue(token) else {
            return; // destroyed by the program
        };
        // Cheap before it is resolved: most endpoints are empty most steps.
        if !matches!(inst.queue_info(queue), Ok(info) if info.len > 0) {
            return;
        }
        let Some(target) = inst
            .endpoint_ref(token)
            .and_then(|bytes| self.resolve_reference(&bytes))
        else {
            self.close_endpoint(index, queue);
            return;
        };
        // A message already waiting on this far end goes first; until it
        // lands, nothing more leaves the endpoint.
        if self.slots[index].held.iter().any(|(t, _)| *t == target) {
            return;
        }
        self.enable_endpoints(target);
        loop {
            let inst = self.slots[index].inst.as_deref_mut().expect("resident");
            let msg = match inst.pop(queue) {
                Ok(Some(msg)) => msg,
                _ => return,
            };
            match self.push(InstanceId(target), INBOX, from, &msg) {
                Ok(()) => {}
                Err(SwarmError::Limit(_) | SwarmError::UnknownQueue) => {
                    self.slots[index].held.push((target, msg));
                    return;
                }
                Err(_) => {
                    self.close_endpoint(index, queue);
                    return;
                }
            }
        }
    }

    /// The instance a reference names, if it is one this swarm minted:
    /// scheme `local`, this swarm's identity, `<id>/inbox`.
    fn resolve_reference(&self, payload: &[u8]) -> Option<u32> {
        let value = rmpv::Value::Ext(crate::refs::ENDPOINT_EXT_TYPE, payload.to_vec());
        let reference = EndpointRef::from_value(&value).ok()?;
        if reference.scheme != crate::refs::SCHEME_LOCAL || reference.identity != self.host_identity
        {
            return None;
        }
        let (id, queue) = reference.address.split_once('/')?;
        if queue != INBOX {
            return None;
        }
        id.parse::<u32>().ok().filter(|id| *id != 0)
    }

    /// Mark instance `id` as one that binds references, and switch it on
    /// now if it is resident (a wake switches on the rest).
    fn enable_endpoints(&mut self, id: u32) {
        let Some(index) = self.find(InstanceId(id)) else {
            return;
        };
        self.slots[index].endpoints = true;
        if let Some(inst) = self.slots[index].inst.as_deref_mut() {
            inst.enable_endpoints();
        }
    }

    fn close_endpoint(&mut self, index: usize, queue: QueueHandle) {
        if let Some(inst) = self.slots[index].inst.as_deref_mut() {
            let _ = inst.endpoint_close(queue);
        }
    }
}

// ------------------------------------------------------- request reading --

/// Read one msgpack value; trailing bytes are tolerated, exactly as the C
/// cursor tolerates them.
fn read_request(msg: &[u8]) -> Option<rmpv::Value> {
    let mut cursor = msg;
    rmpv::decode::read_value(&mut cursor).ok()
}

fn field<'a>(request: &'a rmpv::Value, key: &str) -> Option<&'a rmpv::Value> {
    request
        .as_map()?
        .iter()
        .find(|(k, _)| k.as_str() == Some(key))
        .map(|(_, v)| v)
}

/// A child's path: the parent's, plus the name the request asked for, or the
/// instance id when it asked for none.
///
/// Two kinds of node, and the spawner chooses which by whether it names one.
/// A **stateful** node wants a stable name so its directory survives a
/// restart; an **ephemeral** one does not care and gets its id, which is
/// unique for the life of the swarm because handles are never reused. Neither
/// is declared as a kind anywhere -- the presence of a name is the whole
/// distinction, which keeps it from becoming a third thing to configure.
fn derive_path(
    parent: &NodePath,
    requested: Option<&str>,
    id: u32,
) -> Result<NodePath, BadNodePath> {
    match requested {
        Some(name) => parent.child(name),
        None => parent.child(&id.to_string()),
    }
}

fn field_str(request: &rmpv::Value, key: &str) -> Option<String> {
    match field(request, key)? {
        rmpv::Value::String(s) => Some(String::from_utf8_lossy(s.as_bytes()).into_owned()),
        _ => None,
    }
}

/// A string field's raw bytes: a compiled chunk is full of zeroes and need
/// not be UTF-8, so the length is the length and never `strlen`.
fn field_bytes(request: &rmpv::Value, key: &str) -> Option<Vec<u8>> {
    match field(request, key)? {
        rmpv::Value::String(s) => Some(s.as_bytes().to_vec()),
        _ => None,
    }
}

/// Integers, and floats too: a budget written `5e6` arrives as a float,
/// which is what the design's own example shows.
fn field_int(request: &rmpv::Value, key: &str) -> Option<u64> {
    match field(request, key)? {
        rmpv::Value::Integer(n) => n.as_u64(),
        rmpv::Value::F64(f) if *f >= 0.0 && *f < 1e18 => Some(*f as u64),
        rmpv::Value::F32(f) if *f >= 0.0 => Some(*f as u64),
        _ => None,
    }
}

/// An instance handle: 32 bits on a wire that carries 64, so a value that
/// does not survive the round trip is refused rather than truncated onto
/// a different live instance. Zero is refused here too.
fn field_id(request: &rmpv::Value, key: &str) -> Option<u32> {
    let v = field_int(request, key)?;
    if v == 0 || v > u64::from(u32::MAX) {
        return None;
    }
    Some(v as u32)
}

fn field_bool(request: &rmpv::Value, key: &str) -> bool {
    matches!(field(request, key), Some(rmpv::Value::Boolean(true)))
}

/// The budget, read the way the design writes it: nested
/// `budget = {instructions=…, memory_kb=…}` wins; the flat top-level form is
/// still accepted because it was understood historically.
fn field_budget(request: &rmpv::Value) -> Budget {
    let mut instructions = field_int(request, "instructions");
    let mut memory_kb = field_int(request, "memory_kb");
    if let Some(nested) = field(request, "budget") {
        if nested.is_map() {
            instructions = field_int(nested, "instructions").or(instructions);
            memory_kb = field_int(nested, "memory_kb").or(memory_kb);
        }
    }
    Budget {
        instructions,
        memory_kb,
    }
}

/// The `numeric` block of a spawn request: `numeric = {max_elements=…,
/// max_tier=…}`.
///
/// Nested only, unlike `field_budget`, which also accepts a flat form for
/// history's sake. There is no history here, and one spelling is better
/// than two. An unreadable value is read as unstated rather than refused:
/// unstated inherits the parent's bound, which is the strict reading, so a
/// malformed request is bounded by its parent rather than unbounded.
fn field_numeric(request: &rmpv::Value) -> Numeric {
    let Some(block) = field(request, "numeric") else {
        return Numeric::default();
    };
    if !block.is_map() {
        return Numeric::default();
    }
    Numeric {
        max_elements: field_int(block, "max_elements"),
        max_tier: field(block, "max_tier")
            .and_then(|v| v.as_str())
            .and_then(Tier::parse),
    }
}

/// The `caps` array. Absent is an empty set; so is an empty map, because an
/// empty Lua table is a map on the wire. An entry is a capability name, or
/// a grant in the root config's shape, `{capability, scope?, effect?}`, so
/// a spawn states a scope the way a root does (issue 172). A non-empty
/// map, a non-array, an entry of neither shape, an over-long name, or too
/// many entries is malformed — refused rather than silently taken as
/// nothing.
fn field_caps(request: &rmpv::Value) -> Result<Vec<Grant>, ()> {
    let Some(value) = field(request, "caps") else {
        return Ok(Vec::new());
    };
    if let Some(map) = value.as_map() {
        return if map.is_empty() {
            Ok(Vec::new())
        } else {
            Err(())
        };
    }
    let Some(entries) = value.as_array() else {
        return Err(());
    };
    if entries.len() > MAX_CAPS {
        return Err(());
    }
    let mut grants = Vec::with_capacity(entries.len());
    for entry in entries {
        let grant = match entry {
            rmpv::Value::String(s) => {
                Grant::grant(String::from_utf8_lossy(s.as_bytes()).into_owned())
            }
            rmpv::Value::Map(_) => rmpv::ext::from_value::<Grant>(entry.clone()).map_err(|_| ())?,
            _ => return Err(()),
        };
        if grant.capability.is_empty() || grant.capability.len() >= MAX_CAP_LEN {
            return Err(());
        }
        grants.push(grant);
    }
    Ok(grants)
}

fn check_grant_names(grants: &[Grant]) -> Result<(), String> {
    if grants.len() > MAX_CAPS {
        return Err(format!(
            "a capability set of {} is beyond the {MAX_CAPS} this layer holds",
            grants.len()
        ));
    }
    for grant in grants {
        let n = grant.capability.len();
        if n == 0 || n >= MAX_CAP_LEN {
            return Err(format!("a capability name of {n} characters is not usable"));
        }
    }
    Ok(())
}

// depth: attaching the sender to a delivered message
//
// Seam 2: a node reads a queue and finds who sent it, without asking a
// second question and without ever seeing a signature. The sender rides
// under the reserved `from` key rather than in a wrapper, so a program
// that already reads its own fields out of the map keeps working and one
// that wants the sender reads one more key.
//
// **Only a map carries it.** Every message this system sends is a msgpack
// map -- the lifecycle events, the hostcall request and reply, everything
// a node pushes -- so the rule costs nothing in practice. A message that
// is not a map is delivered untouched rather than being wrapped in one,
// because wrapping would change what every existing reader sees in order
// to add a field none of them asked for.
//
// **This is the hot path, and it is measured.** `queue.pN_allocs_per_-
// roundtrip` has a ceiling of 5.0 against a baseline near 3.06
// (`bench/check-fidelity.py`), so decoding to an `rmpv::Value` tree and
// re-encoding is not available: doing that cost three allocations a
// message and broke the ceiling outright. Instead the map *header* is
// read, a new one is written with the count raised by one, and the
// original body is copied after the sender's pre-encoded bytes. One
// allocation, and none at all when there is nothing to attach to.

/// The reserved key as msgpack: `fixstr`, length 4, `from`.
const SENDER_KEY_BYTES: &[u8] = b"\xa4from";

/// A msgpack map's entry count and where its body starts, or `None` when
/// `msg` does not begin with a map.
///
/// Reads the header and nothing else — no allocation, and no walk of a
/// body that may be megabytes of column data.
fn map_header(msg: &[u8]) -> Option<(u32, usize)> {
    match *msg.first()? {
        b @ 0x80..=0x8f => Some(((b & 0x0f) as u32, 1)),
        0xde => {
            let n = u16::from_be_bytes(msg.get(1..3)?.try_into().ok()?);
            Some((n as u32, 3))
        }
        0xdf => {
            let n = u32::from_be_bytes(msg.get(1..5)?.try_into().ok()?);
            Some((n, 5))
        }
        _ => None,
    }
}

/// A map header for `count` entries, appended to `out`.
fn write_map_header(out: &mut Vec<u8>, count: u32) {
    match count {
        0..=15 => out.push(0x80 | count as u8),
        16..=0xffff => {
            out.push(0xde);
            out.extend_from_slice(&(count as u16).to_be_bytes());
        }
        _ => {
            out.push(0xdf);
            out.extend_from_slice(&count.to_be_bytes());
        }
    }
}

/// `msg` with `from` attached, borrowed unchanged when it is not a map.
///
/// The runtime is the authority on who sent something, so a `from` a guest
/// wrote itself must not survive. Finding one exactly would mean walking
/// every top-level value; instead the message is scanned for the encoded
/// key as a byte sequence, which cannot miss one — a false positive costs
/// only the slower path, never correctness.
///
/// Public because the slice that delivers across a peer needs the same
/// encoding — a second implementation of it is two things to keep in step
/// — and because what a node ends up seeing is worth asserting directly.
pub fn attach_sender<'a>(msg: &'a [u8], from: &Sender) -> std::borrow::Cow<'a, [u8]> {
    let Some((count, body_at)) = map_header(msg) else {
        return std::borrow::Cow::Borrowed(msg);
    };
    let mut encoded = Vec::with_capacity(64);
    encoded.extend_from_slice(SENDER_KEY_BYTES);
    if rmpv::encode::write_value(&mut encoded, &from.to_value()).is_err() {
        // A sender that will not encode is a bug in `Sender`, not a reason
        // to drop the message the caller actually wrote.
        return std::borrow::Cow::Borrowed(msg);
    }

    if contains(msg, SENDER_KEY_BYTES) {
        return std::borrow::Cow::Owned(rebuild_without_forged_sender(msg, &encoded));
    }
    let body = &msg[body_at..];
    let mut out = Vec::with_capacity(msg.len() + encoded.len() + 5);
    write_map_header(&mut out, count.saturating_add(1));
    out.extend_from_slice(&encoded);
    out.extend_from_slice(body);
    std::borrow::Cow::Owned(out)
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// The slow path, taken only when the encoded key appears somewhere in the
/// message: decode, drop any `from` the guest wrote, and put the real one
/// back. Exact, and its cost is paid by the message that earned it.
fn rebuild_without_forged_sender(msg: &[u8], encoded_pair: &[u8]) -> Vec<u8> {
    let Ok(rmpv::Value::Map(mut pairs)) = rmpv::decode::read_value(&mut &msg[..]) else {
        return msg.to_vec();
    };
    pairs.retain(|(k, _)| k.as_str() != Some(SENDER_KEY));
    let mut out = Vec::with_capacity(msg.len() + encoded_pair.len() + 5);
    write_map_header(&mut out, (pairs.len() as u32).saturating_add(1));
    out.extend_from_slice(encoded_pair);
    for (k, v) in &pairs {
        if rmpv::encode::write_value(&mut out, k).is_err()
            || rmpv::encode::write_value(&mut out, v).is_err()
        {
            return msg.to_vec();
        }
    }
    out
}

/// Clamp to at most `max` bytes on a character boundary — a lie about the
/// length would be worse than a shorter detail.
fn clamp_utf8(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}
