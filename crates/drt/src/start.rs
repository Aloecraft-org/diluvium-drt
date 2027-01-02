//! `drt start`: run the deployment — the root program and its swarm —
//! foreground, until it drains (SPEC.md §13a: one process per deployment,
//! a process supervisor backgrounds it, and there is deliberately no
//! `--detach`).
//!
//! The host here is [`DeployHost`]: `StepHost`'s drive discipline plus the
//! one thing a deployment owes its programs that the clockless bench host
//! does not — **park timeouts are honoured on this process's clock**. The
//! swarm itself owns no clock (that is `dvs.h` doctrine and `StepHost`
//! keeps it), but a deployment is precisely the someone-else whose job the
//! timeout is. Without it, `queue.wait({q}, 100)` in a deployment would be
//! a park nothing ever answers.
//!
//! Listeners are served (`crate::listen`, the C host's queue-bridge
//! contract), and the residency policy is real: a config naming
//! `residency.max_resident` gets [`enforce_residency`]'s LRU each pass.
//!
//! **A park deadline outlives residency** (`doc/Plan-0.7.0.md` §6): a
//! hibernated instance whose timeout elapses is woken — never killed — and
//! sees the timeout on its own wait, the way a resident one does. That
//! makes a guest's timeout a wake rate for a parked node, so a deployment
//! with a residency policy carries a floor (`residency.park_floor_ms`) and
//! a park under it is refused when it is armed. A deadline still dies with
//! the process; the snapshot-store half is a different release (§6.1).
//!
//! The root program's **arguments** arrive the one way anything arrives here: a
//! message on a queue. The merged table is pushed onto
//! `drt_config::resolve::ARGS_QUEUE` once the program declares it, held until
//! then by the same reasoning the listener's requests are held -- a program that
//! does real work before its first park has declared nothing yet, and refusing
//! a delivery for arriving early would be refusing it for the program's shape.
//! What `start` does not do yet, stated rather than implied: **the control
//! endpoint** — `ps`/`pause`/`stop` reach a running deployment over the
//! sshd subsystem (SPEC.md §13a), and until that lands the only controls
//! are the terminal's.

use std::collections::HashMap;
use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use drt_caps::CapSet;
use drt_config::RootConfig;
use drt_connector::Dispatcher;
use drt_platform::clock::Instant;
use drt_swarm::engine::diluvium_engine::DiluviumEngine;
use drt_swarm::engine::{EngineError, Instance, QueueStatus, Step, WaitSet};
use drt_swarm::pump::PumpHost;
use drt_swarm::swarm::{Begin, Driven, Resume, Swarm, SwarmHost};

/// Who the runtime itself is, when it delivers into the root node.
///
/// The args table and an ingress request both arrive from drt rather than
/// from another node, and seam 2 says every delivered message carries a
/// sender — so this one says "the runtime, into the root node" rather than
/// naming a node that did not send it.
///
/// `PeerRef::Runtime` rather than this root's id because `start` reaches
/// here on the no-root path too, where there is no id to name. A root that
/// has one is not distinguished yet: nothing reads the field, and inventing
/// the distinction before the wire exists is how it ends up wrong.
pub(crate) fn runtime_sender() -> drt_config::peer::Sender {
    drt_config::peer::Sender::runtime(drt_config::project::NodePath::root())
}
use drt_swarm::InstanceId;

use crate::drive::{Next, Outcome};
#[cfg(feature = "listen")]
use crate::listen::Acceptor;

/// How long the drive loop sleeps when a step moved nothing. Latency is
/// bounded by it; idle cost is one step per tick. Event-driven wakeups
/// arrive with the listeners, which is when a socket exists to select on.
pub const IDLE_TICK: Duration = Duration::from_millis(1);

/// The environment variable that turns on the experimental parallel drive
/// for `drt start` and `drt run`: a thread count above 1.
pub const DRIVE_THREADS_ENV: &str = "DRT_DRIVE_THREADS";

/// `StepHost` with a clock: resume a parked instance when a waited queue is
/// ready, or when its own stated timeout has elapsed — whichever comes
/// first. Unlike `StepHost`'s, the wait cache does **not** follow
/// residency: a park stays armed through hibernation and is dropped only
/// with the slot, so a hibernated instance's deadline still fires
/// ([`DeployHost::due`] is how the driver hears of it).
#[derive(Default)]
pub struct DeployHost {
    parked: HashMap<u32, Park>,
    /// A drive counter, and when each instance last did work (ran or was
    /// resumed — an idle "still parked" check is not activity). The
    /// residency policy's LRU order, kept here because the host is the
    /// only place that sees work happen.
    tick: u64,
    active: HashMap<u32, u64>,
    /// The shortest timeout a park may arm, when the deployment has a
    /// residency policy — the only case anything hibernates, and so the
    /// only case a timeout is a wake rate (§6.4). `None`: no floor, and a
    /// short wait works as it always has.
    park_floor: Option<Duration>,
    /// Instances that used their turn (`drt_swarm::TURN_CHECKS`) and
    /// go on at their next drive. While any do, the driver does not sleep.
    yielded: std::collections::HashSet<u32>,
}

struct Park {
    /// The wait set as the instance issued it. `None` after a wake: queue
    /// handles are runtime identity, valid for one residency
    /// (`drt_swarm::engine::QueueHandle`), so a restored instance is asked
    /// again at its next drive. The deadline is what outlives residency.
    wait: Option<WaitSet>,
    /// When the wait's timeout elapses, on our clock. `None` for a park
    /// with no timeout — those wait for a message and nothing else.
    deadline: Option<Instant>,
}

impl DeployHost {
    pub fn new() -> DeployHost {
        DeployHost::default()
    }

    /// A host that refuses to arm a park shorter than `floor`
    /// (`residency.park_floor_ms`).
    pub fn with_park_floor(floor: Duration) -> DeployHost {
        DeployHost {
            park_floor: Some(floor),
            ..DeployHost::default()
        }
    }

    /// Every instance whose park deadline has passed as of `now`, resident
    /// or not. The driver's question about the hibernated ones: a resident
    /// instance's deadline is answered in [`SwarmHost::drive`], a
    /// hibernated one is not driven at all, so it is woken first.
    pub fn due(&self, now: Instant) -> Vec<InstanceId> {
        self.parked
            .iter()
            .filter(|(_, p)| p.deadline.is_some_and(|d| now >= d))
            .map(|(id, _)| InstanceId(*id))
            .collect()
    }

    /// The wait `id` is parked on, if it is parked and resident. `None`
    /// for an instance that is running, gone, or hibernated (its handles
    /// died with the residency). A host that feeds one queue asks this to
    /// tell "waiting for my line" from "waiting for something else".
    pub fn wait_of(&self, id: InstanceId) -> Option<WaitSet> {
        self.parked.get(&id.0).and_then(|p| p.wait)
    }

    /// The earliest park deadline, on our clock: how long a host may
    /// sleep before something is due.
    pub fn next_deadline(&self) -> Option<Instant> {
        next_deadline(self)
    }

    /// The deadline for a wait, or the refusal: a timeout under the floor
    /// is refused here, when it is armed, naming both (acceptance 22).
    fn arm(&self, wait: &WaitSet) -> Result<Option<Instant>, String> {
        let Some(timeout) = wait.timeout else {
            return Ok(None);
        };
        if let Some(floor) = self.park_floor {
            if timeout < floor {
                return Err(format!(
                    "a park with a {}ms timeout is under this deployment's park floor of {}ms \
                     (residency.park_floor_ms): a parked instance's deadline is a wake rate, \
                     and one re-armed that often is a rebuild loop",
                    timeout.as_millis(),
                    floor.as_millis()
                ));
            }
        }
        Ok(Some(Instant::now() + timeout))
    }

    fn note(&mut self, id: InstanceId, step: Step) -> Driven {
        match step {
            Step::Parked(wait) => match self.arm(&wait) {
                Ok(deadline) => {
                    self.parked.insert(
                        id.0,
                        Park {
                            wait: Some(wait),
                            deadline,
                        },
                    );
                    Driven::Alive
                }
                Err(why) => self.fault(id, why),
            },
            Step::Yielded => {
                self.parked.remove(&id.0);
                self.yielded.insert(id.0);
                Driven::Alive
            }
            Step::Done => {
                self.parked.remove(&id.0);
                Driven::Exited
            }
        }
    }

    /// A deployment that loses an instance says so. The swarm reports the
    /// fault to the parent's system/events queue, which is right for
    /// supervised children — but the root has no supervisor but this
    /// process, and a deployment that drains silently after a root fault
    /// reads as a mystery exit, not a diagnosis.
    fn fault(&mut self, id: InstanceId, why: String) -> Driven {
        self.parked.remove(&id.0);
        let _ = writeln!(
            drt_platform::stdio::stderr(),
            "drt: instance {} faulted: {why}",
            id.0
        );
        Driven::Faulted(why)
    }
}

fn ready(wait: &WaitSet, info: QueueStatus) -> bool {
    if wait.for_space {
        info.len < info.capacity
    } else {
        info.len > 0
    }
}

impl SwarmHost for DeployHost {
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
            self.tick += 1;
            self.active.insert(id.0, self.tick);
            return Begin::Run(Resume::Continue);
        }
        let park = match self.parked.get(&id.0) {
            Some(Park {
                wait: Some(wait),
                deadline,
            }) => Some((*wait, *deadline)),
            // Woken: the deadline it armed survived residency; the handles
            // did not, so the restored instance is asked for its wait
            // again. Not re-armed — the floor was checked when it parked.
            Some(Park {
                wait: None,
                deadline,
            }) => inst.current_wait().map(|wait| (wait, *deadline)),
            // The restored-instance path with no park kept: never seen by
            // anything here, so ask. A fresh instance answers `None` and
            // runs.
            None => match inst.current_wait() {
                None => None,
                Some(wait) => match self.arm(&wait) {
                    Ok(deadline) => Some((wait, deadline)),
                    Err(why) => return Begin::Driven(self.fault(id, why)),
                },
            },
        };
        self.tick += 1;
        match park {
            None => {
                self.active.insert(id.0, self.tick);
                Begin::Run(Resume::Run)
            }
            Some((wait, deadline)) => {
                let fired = wait
                    .queues()
                    .iter()
                    .copied()
                    .find(|&q| inst.queue_info(q).map(|i| ready(&wait, i)).unwrap_or(false));
                match fired {
                    Some(q) => {
                        self.active.insert(id.0, self.tick);
                        Begin::Run(Resume::Fired(q))
                    }
                    // A queue firing beats the timeout when both are true on
                    // the same tick — the message was there first as far as
                    // anyone can observe, and answering it loses nothing.
                    None if deadline.is_some_and(|d| Instant::now() >= d) => {
                        self.active.insert(id.0, self.tick);
                        Begin::Run(Resume::Timeout)
                    }
                    None => {
                        // Arm it, if this is the first sight of it (the
                        // restored path); for a park already kept this is
                        // the same entry again, with the wait re-issued.
                        self.parked.insert(
                            id.0,
                            Park {
                                wait: Some(wait),
                                deadline,
                            },
                        );
                        Begin::Driven(Driven::Alive)
                    }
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
            Ok(step) => self.note(id, step),
            Err(e) => self.fault(id, e.to_string()),
        }
    }

    // `detached` keeps the park: hibernation is not the end of a wait, and
    // a woken instance resumes the wait it parked on with the deadline it
    // armed — not a fresh one (§6). Ids are never reused, so a build finds
    // nothing under its id to clear.

    /// A wake (or a build, which finds nothing). The deadline stays; the
    /// wait's handles were the old residency's and are dropped, so the
    /// next drive asks the restored instance for its wait again.
    fn attached(&mut self, id: InstanceId) {
        if let Some(park) = self.parked.get_mut(&id.0) {
            park.wait = None;
        }
    }

    /// The slot is gone for good; so is its park.
    fn released(&mut self, id: InstanceId) {
        self.parked.remove(&id.0);
        self.yielded.remove(&id.0);
    }
}

impl DeployHost {
    /// When the instance last did work, in drive ticks. An instance the
    /// host never drove reads 0 — the oldest possible, which is right: it
    /// has done nothing since it arrived.
    pub fn last_active(&self, id: InstanceId) -> u64 {
        self.active.get(&id.0).copied().unwrap_or(0)
    }
}

/// Hold the residency budget: hibernate the least-recently-active
/// instances past it. The same LRU the churn harness carries (ties evict
/// the highest id, matching the C's `<=` scan), applied with the
/// deployment's own exemptions:
///
/// - The **root** is exempt — it holds the request queues, and a
///   deployment whose front door hibernates is not saving memory, it is
///   closed.
/// - An instance without **`wake_on_message`** is exempt: the delivery
///   table makes a cached instance without that flag `Gone` to every
///   sender, so hibernating one would disconnect its mailbox, not park
///   it. Such an instance's memory is what its spawner chose for it.
///
/// A hibernate the swarm refuses (the instance is mid-run) is skipped, as
/// the churn harness skips it: it will be evicted on a later pass.
pub fn enforce_residency(sw: &mut Deployment, root: InstanceId, max_resident: usize) {
    let mut candidates: Vec<(u64, u32, InstanceId)> = sw
        .ids()
        .into_iter()
        .filter(|id| *id != root && sw.resident(*id) && sw.wake_on_message(*id))
        .map(|id| (sw.host().inner().last_active(id), id.0, id))
        .collect();
    if candidates.len() <= max_resident {
        return;
    }
    // Oldest activity first; among ties, the highest id.
    candidates.sort_by_key(|(at, raw, _)| (*at, std::cmp::Reverse(*raw)));
    let mut over = candidates.len() - max_resident;
    for (_, _, id) in candidates {
        if over == 0 {
            break;
        }
        if sw.hibernate(id).is_ok() {
            over -= 1;
        }
    }
}

/// The earliest pending deadline across every park, resident or hibernated,
/// so the idle sleep never overshoots a timeout an instance asked for.
fn next_deadline(host: &DeployHost) -> Option<Instant> {
    host.parked.values().filter_map(|p| p.deadline).min()
}

/// The deployment, driven one step at a time (doc/Wasm.md D6): the swarm,
/// its residency policy, and the clock arithmetic that says how long the
/// host may sleep before the next step is due. Never sleeps itself — the
/// native loops in this file do, and a page schedules a timer.
pub struct DeployDriver {
    sw: Deployment,
    root: InstanceId,
    max_resident: Option<usize>,
    /// The root program's arguments, on their way in.
    ///
    /// On the **driver** and not on the two loops in this file, because the
    /// driver is what a page drives (doc/Wasm.md D6) and a test drives
    /// directly. Putting the delivery in the loops meant a page never got its
    /// arguments and a test that drove `step` never saw them -- found by a test
    /// that drove `step`, which is the only reason it was found at all.
    args: ArgsDelivery,
}

impl DeployDriver {
    pub fn new(config: &RootConfig, dispatcher: Dispatcher) -> Result<Self, String> {
        let (sw, root) = deployment(config, dispatcher)?;
        Ok(DeployDriver {
            sw,
            root,
            max_resident: config.residency.map(|r| r.max_resident),
            args: ArgsDelivery::new(config),
        })
    }

    /// One step of the swarm, and the residency policy after it. Returns
    /// how many instances are alive, which is the loop's own termination
    /// condition.
    pub fn step(&mut self) -> usize {
        self.wake_due();
        let alive = self.sw.step();
        // What a dead node's connectors lost, attributed to it: the release
        // report (doc/Plan-0.7.0.md §2.5) reaches stderr here, in the one
        // place every drive loop passes through.
        for (id, what) in self.sw.host_mut().take_lost() {
            let _ = writeln!(
                drt_platform::stdio::stderr(),
                "drt: instance {} lost {what}",
                id.0
            );
        }
        // After the step, because the step is the only thing that can have
        // declared the queue -- the held-request shape, for the held-request
        // reason.
        self.args.deliver(&mut self.sw, self.root);
        if let Some(max_resident) = self.max_resident {
            enforce_residency(&mut self.sw, self.root, max_resident);
        }
        alive
    }

    /// Wake every hibernated instance whose park deadline has passed, so
    /// the step that follows drives it and the existing timeout path in
    /// [`DeployHost`] hands the guest the timeout on its own wait (§6.5:
    /// the deadline wakes its owner; it does not kill it).
    ///
    /// **Before** the step, for the swarm's own reason for waking on a
    /// message first: a woken instance gets a whole step in the same pass.
    /// Woken after it, the instance would meet [`enforce_residency`] with
    /// its activity still stale and be hibernated again undriven — at
    /// budget, forever. A resident instance's deadline is not this
    /// function's: `drive` answers it.
    ///
    /// A snapshot that will not restore is the one wake that fails, and it
    /// is the swarm's own fatal case on the message path, for its reason:
    /// the alternative is a handle alive, non-resident and permanently
    /// unreachable. Reported like any fault, then the instance is killed.
    fn wake_due(&mut self) {
        let now = Instant::now();
        for id in self.sw.host().inner().due(now) {
            if self.sw.resident(id) {
                continue;
            }
            if let Err(e) = self.sw.wake(id) {
                let _ = writeln!(
                    drt_platform::stdio::stderr(),
                    "drt: instance {} faulted: its park deadline passed and it will not wake: {e}",
                    id.0
                );
                let _ = self.sw.kill(id);
            }
        }
    }

    /// One line, if this profile declared arguments and the root program never
    /// declared a queue to read them from. Called by whoever owns the loop,
    /// when the swarm drains.
    pub fn note_undelivered_args(&self) {
        self.args.note_if_undelivered();
    }

    /// How long the host may sleep before the next step is due: until the
    /// earliest park deadline, and never longer than [`IDLE_TICK`].
    pub fn idle(&self) -> Duration {
        // A program mid-computation is not idle: it goes on at once.
        if !self.sw.host().inner().yielded.is_empty() {
            return Duration::ZERO;
        }
        next_deadline(self.sw.host().inner())
            .map(|d| d.saturating_duration_since(Instant::now()).min(IDLE_TICK))
            .unwrap_or(IDLE_TICK)
    }

    /// [`DeployDriver::step`] and [`DeployDriver::idle`] as one answer, for
    /// a host with nothing to do between steps but wait.
    pub fn tick(&mut self) -> Next {
        if self.step() == 0 {
            Next::Done(Outcome::Exited)
        } else {
            Next::Sleep(self.idle())
        }
    }

    pub fn root(&self) -> InstanceId {
        self.root
    }

    /// The swarm, for a host that pumps its queues directly — the listener
    /// bridge, the relay's control plane, an observer.
    pub fn deployment_mut(&mut self) -> &mut Deployment {
        &mut self.sw
    }

    pub fn dispatcher(&self) -> &Dispatcher {
        self.sw.host().dispatcher()
    }
}

/// The deployment, ready to be driven by a host that owns the loop — a
/// page (doc/Wasm.md §5). Listeners are refused: a host that cannot bind
/// a port must not run a deployment that asked for one and silently not
/// bind it, which is the same refusal a build without `listen` makes.
pub fn prepare(config: &RootConfig, dispatcher: Dispatcher) -> Result<DeployDriver, String> {
    if !config.listeners.is_empty() {
        return Err(no_listeners_here(config.listeners.len()));
    }
    DeployDriver::new(config, dispatcher)
}

#[cfg(feature = "sshd")]
fn ssh_listener(
    config: &RootConfig,
    listener: &drt_config::Listener,
) -> Result<std::net::SocketAddr, String> {
    crate::sshd::spawn(config, listener)
}

#[cfg(all(feature = "listen", not(feature = "sshd")))]
fn ssh_listener(
    _config: &RootConfig,
    listener: &drt_config::Listener,
) -> Result<std::net::SocketAddr, String> {
    Err(format!(
        "the listener on {} is `ssh`, and this build does not carry `sshd` (it is \
         in `full`)",
        listener.address
    ))
}

fn no_listeners_here(count: usize) -> String {
    format!(
        "this config names {count} listener(s), and this build does not carry \
         `listen` — running the deployment while silently not binding the \
         port the config asked for is the worst of both. Build with the \
         `listen` feature, or remove the `listeners` block"
    )
}

/// Run the deployment to completion. Returns when the swarm drains — every
/// instance exited — which for a server-shaped root program is never, and
/// foreground-forever is the contract.
pub fn start(config: &RootConfig, dispatcher: Dispatcher) -> Result<(), String> {
    start_observed(config, dispatcher, |_, _| {})
}

/// [`start`], with [`serve_with_observer`]'s hook: run once per pass on
/// the drive thread. A verb that assembles its own deployment (`drt p2p
/// --match`) watches its inputs here and hands the root what changed.
/// A build without `listen` drives no listener and never calls it.
pub fn start_observed(
    config: &RootConfig,
    dispatcher: Dispatcher,
    observe: impl FnMut(&mut Deployment, InstanceId),
) -> Result<(), String> {
    #[cfg(feature = "listen")]
    {
        // `ssh` listeners are the REPL over SSH, served beside the swarm on
        // the process's runtime; the queue bridge serves the rest.
        let (ssh, http): (Vec<_>, Vec<_>) = config
            .listeners
            .iter()
            .cloned()
            .partition(|l| l.scheme == "ssh");
        let mut endpoint = None;
        for listener in &ssh {
            let addr = ssh_listener(config, listener)?;
            endpoint.get_or_insert(addr);
        }
        // The control endpoint, where a `drt ps` in this project finds it
        // with nothing said (SPEC.md §13a): the first ssh listener, as an
        // address this machine can reach.
        let endpoint_file = endpoint.and_then(|addr| {
            let path = crate::control::endpoint_path()?;
            let reach = if addr.ip().is_unspecified() {
                std::net::SocketAddr::new(std::net::Ipv4Addr::LOCALHOST.into(), addr.port())
            } else {
                addr
            };
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            std::fs::write(&path, format!("ssh://{reach}\n")).ok()?;
            eprintln!(
                "drt start: control endpoint ssh://{reach}, written to {}",
                path.display()
            );
            Some(path)
        });
        let bound = crate::listen::bind(&http)?;
        for (listener, addr) in http.iter().zip(bound.addrs()) {
            eprintln!("drt start: {} listening on {addr}", listener.scheme);
        }
        let outcome = serve_with_observer(config, dispatcher, bound, observe);
        if let Some(path) = endpoint_file {
            let _ = std::fs::remove_file(path);
        }
        outcome
    }
    #[cfg(not(feature = "listen"))]
    {
        let _ = observe;
        serve_swarm_only(config, dispatcher)
    }
}

/// The deployment with its listeners: the drive loop, with the ingress
/// channel doubling as the idle sleep so a request never waits on a tick.
#[cfg(feature = "listen")]
pub fn serve<B: Acceptor>(
    config: &RootConfig,
    dispatcher: Dispatcher,
    bound: B,
) -> Result<(), String> {
    serve_with_observer(config, dispatcher, bound, |_, _| {})
}

/// [`serve`], with a hook run once per pass after the swarm has stepped
/// and everything pending has been delivered.
///
/// The embedding seam for a host that wants to watch its own deployment
/// without owning the loop: read an exported queue, sample usage, notice a
/// child that faulted. `drt ps` will want exactly this once the control
/// endpoint can ask for it, and a test wants it now for the same reason —
/// the loop owns the `Swarm`, so observing means being called by it.
///
/// The observer runs on the drive thread and blocks the next step, so it
/// should do bookkeeping, not work.
///
/// Generic over the acceptor so the polled one (wasi's) is driven by this
/// same loop natively, under test, and not only under wasmtime.
#[cfg(feature = "listen")]
pub fn serve_with_observer<B: Acceptor>(
    config: &RootConfig,
    dispatcher: Dispatcher,
    mut bound: B,
    mut observe: impl FnMut(&mut Deployment, InstanceId),
) -> Result<(), String> {
    // Before the first step, and held for the whole run: a connector that
    // awaits parks in the pump only if this thread has a runtime to ask
    // (src/runtime.rs). Without it every tokio-backed call blocks here.
    let _runtime = crate::runtime::enter();
    let mut driver = DeployDriver::new(config, dispatcher)?;
    let root = driver.root();
    // The control endpoint's end (SPEC.md §13a): questions from a REPL
    // served over SSH or from `drt ps`, answered once per pass below.
    let (control, control_inbox) = crate::control::channel();
    crate::control::install(control);

    // Everything the config names beside the program: the relay, STUN,
    // the bridge, TURN, WireGuard, WebRTC, netcheck and the tunnel, each on
    // its own runtime beside this loop (`services::SERVICES`). Their
    // reports and questions reach the root over the queue bridge -- the
    // same one the listener uses -- so presence, metering and arbitration
    // arrive as ordinary messages a supervisor already knows how to read.
    let mut services = crate::services::start(config)?;

    // Requests whose queue the program has not declared yet, oldest
    // first. Stepping before delivering (below) covers a program that
    // declares before its first park, and nothing more: a program that
    // does real work first parks with the queue still absent, and the
    // step has already happened. So an undelivered request waits here
    // instead of being refused -- see `retry_held`, which is the whole of
    // issue #11's fix.
    let mut held: std::collections::VecDeque<Held> = std::collections::VecDeque::new();
    // Which queues have been reported absent, so the note below is one
    // line per queue rather than one per request.
    let mut noted: Vec<String> = Vec::new();

    // Step before delivering, always: the first step runs the root to its
    // first park, so a queue declared before that park exists before the
    // first request is pushed at it. Delivering first would race the
    // program's own `queue.declare` and answer an early connection 503 for
    // arriving while the deployment was still clearing its throat.
    loop {
        let alive = driver.step();
        let sw = driver.deployment_mut();
        pump_replies(sw, root, &mut bound);
        // After the step, because the step is the only thing that can
        // have declared the queue, and before the sleep below, because a
        // request that can be delivered should not wait on a tick.
        retry_held(sw, root, &mut bound, &mut held);
        for service in services.iter_mut() {
            // Orders first, then reports: what the program said this pass
            // is applied before the report that will be read as evidence
            // it was.
            service.collect(&mut |queue| {
                let inst = sw.instance_mut(root)?;
                let q = inst.queue(queue)?;
                inst.pop(q).ok().flatten()
            });
            service.report(&mut |queue, msg| sw.push(root, queue, &runtime_sender(), msg).is_ok());
        }
        observe(sw, root);
        let stopping = crate::control::drain(&control_inbox, sw, root);
        if stopping {
            eprintln!("drt start: stop asked over the control endpoint; ending");
        }
        if alive == 0 || stopping {
            // The program chose to exit; ports serving a drained swarm
            // would answer 503 forever, and a supervisor should see the
            // exit instead. Anything still waiting for a queue is waiting
            // for a program that has gone, so it is told now rather than
            // left to its connection's deadline.
            for h in held.drain(..) {
                bound.answer(
                    h.ingress.token,
                    crate::listen::Outcome::refused(503, "the root instance is not resident\n"),
                );
            }
            driver.note_undelivered_args();
            return crate::run::finish(driver.dispatcher());
        }
        // Don't sleep past a held request's grace: this loop is what
        // answers it, so a loop asleep for the deployment's idle is a
        // loop that answers it late. The soonest of them rather than the
        // oldest -- two listeners may hold different graces.
        let sleep = match held.iter().map(|h| h.until).min() {
            Some(until) => driver
                .idle()
                .min(until.saturating_duration_since(Instant::now())),
            None => driver.idle(),
        };
        if let Some(ingress) = bound.next_within(sleep) {
            hold(
                deliver(driver.deployment_mut(), root, &mut bound, ingress),
                &mut bound,
                &mut held,
                &mut noted,
            );
        }
        while let Some(ingress) = bound.try_next() {
            hold(
                deliver(driver.deployment_mut(), root, &mut bound, ingress),
                &mut bound,
                &mut held,
                &mut noted,
            );
        }
    }
}

#[cfg(not(feature = "listen"))]
fn serve_swarm_only(config: &RootConfig, dispatcher: Dispatcher) -> Result<(), String> {
    let _runtime = crate::runtime::enter();
    let mut driver = prepare(config, dispatcher)?;
    loop {
        match driver.tick() {
            Next::Sleep(sleep) => {
                if !sleep.is_zero() {
                    std::thread::sleep(sleep);
                }
            }
            Next::Done(_) => {
                driver.note_undelivered_args();
                return crate::run::finish(driver.dispatcher());
            }
            Next::Input | Next::Stuck { .. } => unreachable!("a deployment asks only for time"),
            Next::Failed(why) => return Err(why),
        }
    }
}

/// The deployment's concrete swarm: the pump answering hostcalls, the
/// clocked host underneath.
pub type Deployment = Swarm<PumpHost<DeployHost>>;

// depth: the root program's arguments, delivered as a message

/// The merged `args` table, on its way to the root program.
///
/// Held rather than pushed once, for the listener's reason: a program that does
/// real work before its first park has declared nothing yet, so the first
/// attempt usually finds no queue and refusing the delivery for arriving early
/// would be refusing it for the program's own shape.
///
/// A profile with no `args` has nothing to deliver and this does nothing at all
/// — no queue is expected and none is missed.
struct ArgsDelivery {
    /// The encoded table, taken when it lands. `None` means delivered, or
    /// nothing to deliver.
    pending: Option<Vec<u8>>,
    /// How many keys were in it, for the one line at drain.
    keys: usize,
}

impl ArgsDelivery {
    fn new(config: &RootConfig) -> ArgsDelivery {
        if config.args.is_empty() {
            return ArgsDelivery {
                pending: None,
                keys: 0,
            };
        }
        let value = drt_config::resolve::args_to_msgpack(&config.args);
        let mut bytes = Vec::new();
        // An encode failure here cannot happen -- every `ArgValue` renders to a
        // value rmpv can write -- and if it somehow did, the deployment should
        // still run rather than refuse over an argument table. So it degrades to
        // "nothing to deliver", and the line at drain is what says so.
        let pending = rmpv::encode::write_value(&mut bytes, &value)
            .ok()
            .map(|()| bytes);
        ArgsDelivery {
            pending,
            keys: config.args.len(),
        }
    }

    /// One attempt. Cheap enough to run every pass: when the queue is absent
    /// this is a table lookup.
    fn deliver(&mut self, sw: &mut Deployment, root: InstanceId) {
        let Some(bytes) = &self.pending else { return };
        match sw.push(
            root,
            drt_config::resolve::ARGS_QUEUE,
            &runtime_sender(),
            bytes,
        ) {
            Ok(()) => self.pending = None,
            // Not declared yet, or declared and momentarily full. Either way,
            // try again next pass.
            Err(drt_swarm::swarm::SwarmError::UnknownQueue)
            | Err(drt_swarm::swarm::SwarmError::Limit(_)) => {}
            // Gone or unknown: the root is over, and there is nobody to tell.
            Err(_) => self.pending = None,
        }
    }

    /// One line, at drain, if a table was declared and never collected.
    ///
    /// Worth saying: a profile declaring `args` is promising that something
    /// reads them, so a program that never declares the queue means the profile
    /// is describing a command line it does not have -- and an operator who
    /// typed `--verbose` watched it do nothing.
    fn note_if_undelivered(&self) {
        if self.pending.is_some() {
            let _ = writeln!(
                std::io::stderr(),
                "drt start: this profile declares {} argument(s) and the root program never \
                 declared a `{}` queue to read them from",
                self.keys,
                drt_config::resolve::ARGS_QUEUE
            );
        }
    }
}

fn deployment(
    config: &RootConfig,
    dispatcher: Dispatcher,
) -> Result<(Deployment, InstanceId), String> {
    let source = root_source(config)?;
    let engine = Arc::new(DiluviumEngine::new().map_err(|e| e.to_string())?);
    // The floor belongs where hibernation is possible, and nothing
    // hibernates without a residency policy (§6.4).
    let host = match config.residency {
        Some(r) => DeployHost::with_park_floor(Duration::from_millis(r.park_floor_ms)),
        None => DeployHost::new(),
    };
    let mut sw = Swarm::new(engine, PumpHost::new(host, dispatcher));
    if let Some(threads) = drive_threads_from_env() {
        sw.set_drive_threads(threads);
    }
    let root = sw
        // The root's numeric bounds are the deployment's ceiling, and
        // every child attenuates from them -- the same shape as the budget
        // beside it, and the same shape as the capability set above it.
        .root_with_numeric(
            source.as_bytes(),
            crate::config::ceiling(config),
            config.root.budget,
            config.root.numeric,
        )
        .map_err(|e| format!("the root program would not start: {e}"))?;
    Ok((sw, root))
}

/// How many threads drive a step (`Swarm::set_drive_threads`). A build
/// with the `parallel` feature (the `full` profile carries it) uses one per
/// core unless `DRT_DRIVE_THREADS` says otherwise; `DRT_DRIVE_THREADS=1`
/// is the classic one-at-a-time drive. A build without the feature drives
/// one at a time unless the variable names more, and then drives the split
/// path inline. An environment variable rather than a config field on
/// purpose: this is experimental, and a config field would be a promise.
fn drive_threads_from_env() -> Option<usize> {
    let asked = std::env::var(DRIVE_THREADS_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok());
    let n = match asked {
        Some(n) => n,
        None if cfg!(feature = "parallel") => {
            std::thread::available_parallelism().map_or(1, |n| n.get())
        }
        None => 1,
    };
    Some(n).filter(|n| *n > 1)
}

/// The text a request that outlived its grace is refused with. The C's,
/// like the rest of them, so an operator's runbook matches either host.
#[cfg(feature = "listen")]
const NO_QUEUE_TEXT: &str = "the program declares no request queue\n";

/// A request waiting for its queue to be declared, and when that wait
/// runs out.
#[cfg(feature = "listen")]
struct Held {
    ingress: crate::listen::Ingress,
    until: Instant,
}

/// One parsed request onto the root's queue. The refusals and their texts
/// are `dhost_http.c`'s, so an operator's runbook matches either host.
///
/// Returns the request when its queue does not exist *yet* — the one
/// refusal that may be premature, and the only one the caller holds.
#[cfg(feature = "listen")]
fn deliver<B: Acceptor>(
    sw: &mut Deployment,
    root: InstanceId,
    bound: &mut B,
    ingress: crate::listen::Ingress,
) -> Option<crate::listen::Ingress> {
    use crate::listen::Outcome;
    use drt_swarm::swarm::SwarmError;
    let queue = bound.listeners()[ingress.listener].queue.clone();
    match sw.push(root, &queue, &runtime_sender(), &ingress.message) {
        Ok(_) => {} // parked in the queue; the reply pump answers
        // Not answered here. A queue absent now may be declared by the
        // next step, and the program's boot is exactly when it is absent.
        Err(SwarmError::UnknownQueue) => return Some(ingress),
        // These three are answers, not races. A root that is gone does not
        // come back, and a full queue is the C's "try again" by design --
        // holding either would turn a definite refusal into a hang.
        Err(SwarmError::Gone | SwarmError::Unknown) => bound.answer(
            ingress.token,
            Outcome::refused(503, "the root instance is not resident\n"),
        ),
        Err(SwarmError::Limit(_)) => bound.answer(
            ingress.token,
            Outcome::refused(503, "the request queue is full; try again\n"),
        ),
        Err(_) => bound.answer(ingress.token, Outcome::refused(500, "delivery failed\n")),
    }
    None
}

/// Park an undelivered request until its listener's `admit_timeout_ms`,
/// noting the absent queue once so an operator diagnosing a deployment
/// that declares nothing is not left reading response bodies.
///
/// A grace of zero is the old behaviour exactly: refused on the spot.
#[cfg(feature = "listen")]
fn hold<B: Acceptor>(
    undelivered: Option<crate::listen::Ingress>,
    bound: &mut B,
    held: &mut std::collections::VecDeque<Held>,
    noted: &mut Vec<String>,
) {
    use crate::listen::Outcome;
    let Some(ingress) = undelivered else { return };
    let rt = &bound.listeners()[ingress.listener];
    let grace = rt.admit();
    if grace.is_zero() {
        bound.answer(ingress.token, Outcome::refused(503, NO_QUEUE_TEXT));
        return;
    }
    if !noted.iter().any(|q| q == &rt.queue) {
        let queue = rt.queue.clone();
        eprintln!(
            "drt start: no queue '{queue}' yet; holding requests for it up to {}ms \
             (the listener's admit_timeout_ms)",
            grace.as_millis()
        );
        noted.push(queue);
    }
    held.push_back(Held {
        ingress,
        until: Instant::now() + grace,
    });
}

/// Deliver what the last step may have made deliverable, and refuse what
/// has waited long enough.
///
/// Oldest first, and every pass: a request that arrived before the grace
/// began is not made to wait behind one that arrived after it. A request
/// whose connection has already given up (its own `conn_deadline_ms` is
/// the shorter wait) is dropped rather than answered -- `owner_of` is
/// `None` exactly then, on both acceptors.
#[cfg(feature = "listen")]
fn retry_held<B: Acceptor>(
    sw: &mut Deployment,
    root: InstanceId,
    bound: &mut B,
    held: &mut std::collections::VecDeque<Held>,
) {
    use crate::listen::Outcome;
    let now = Instant::now();
    for _ in 0..held.len() {
        let Some(h) = held.pop_front() else { break };
        if bound.owner_of(h.ingress.token).is_none() {
            continue;
        }
        match deliver(sw, root, bound, h.ingress) {
            None => {}
            Some(ingress) if now >= h.until => {
                bound.answer(ingress.token, Outcome::refused(503, NO_QUEUE_TEXT))
            }
            Some(ingress) => held.push_back(Held {
                ingress,
                until: h.until,
            }),
        }
    }
}

/// Drain every reply queue and finish the connections the replies name.
/// Two listeners may name the same reply queue (all ports feeding one
/// supervisor loop is a sane deployment), so a queue already drained this
/// pass is skipped. A reply naming no waiting connection is consumed all
/// the same.
#[cfg(feature = "listen")]
fn pump_replies<B: Acceptor>(sw: &mut Deployment, root: InstanceId, bound: &mut B) {
    let listeners: Vec<Arc<crate::listen::ListenerRt>> = bound.listeners().to_vec();
    let mut drained: Vec<&str> = Vec::new();
    for rt in &listeners {
        if drained.contains(&rt.reply_queue.as_str()) {
            continue;
        }
        drained.push(&rt.reply_queue);
        let Some(inst) = sw.instance_mut(root) else {
            return;
        };
        let Some(q) = inst.queue(&rt.reply_queue) else {
            continue;
        };
        while let Ok(Some(raw)) = inst.pop(q) {
            let token = crate::listen::reply_token(&raw);
            let Some(owner) = bound.owner_of(token) else {
                continue; // deadline beat the reply; consumed all the same
            };
            let outcome = crate::listen::parse_reply(&raw, &listeners[owner]);
            bound.answer(token, outcome);
        }
    }
}

/// The root program's source, from whichever of the three spellings the
/// config used.
///
/// `program` is the instance-level field and answers first. `entry` is the
/// root-level one -- a file under `dlua_dir`, or `stdlib:<name>` -- and a
/// `--config` run with no root has no `dlua_dir`, so only the stdlib half
/// can be answered here. That half is the one that matters: `stdlib:relay`
/// and its three siblings are what a `relay`, `stun`, `turn` or `wireguard`
/// block names now that those verbs are gone, and a verb replaced by a
/// program nothing could reach would not have been replaced.
fn root_source(config: &RootConfig) -> Result<String, String> {
    if config.root.program.is_none() {
        if let Some(entry) = &config.entry {
            return entry_source(entry);
        }
    }
    match &config.root.program {
        // Through `modules`, so a program with modules beside it gets the
        // chunk that carries them. A program without any is read and loaded
        // exactly as it was before modules existed.
        Some(drt_config::Program::Path(path)) => {
            crate::modules::program_load(path).map(|loaded| loaded.source)
        }
        // Inline source has no directory, so it has no modules. Same for a
        // stdlib program, which arrives here as source for that reason.
        Some(drt_config::Program::Source(src)) => Ok(src.clone()),
        // The one place a pointer to dollup belongs: the user has
        // nothing to run, which is the only moment "where do programs come
        // from" is the question they actually have. A missing `relay`
        // block or a program that failed to parse are different problems,
        // and answering them with a package manager would be noise.
        None => Err(
            "the config names no program, and a deployment is config + a \
             program (SPEC.md §5).\n  \
             name one:  \"program\": {\"path\": \"...\"}\n  \
             or fetch one: dollup fetches and verifies them — \
             https://dollup.aloecraft.org"
                .to_string(),
        ),
    }
}

/// `entry`, for a run with no root.
///
/// A file entry is a path under the profile's `dlua_dir`, and there is no
/// profile here -- so it is refused by name rather than guessed at against
/// the working directory, which would find the wrong file as readily as the
/// right one.
fn entry_source(entry: &drt_config::resolve::Entry) -> Result<String, String> {
    use drt_config::resolve::Entry;
    match entry {
        Entry::Stdlib(name) => match crate::stdlib::lookup(name) {
            Some(crate::stdlib::Kind::Source(source)) => Ok(source.to_string()),
            // Native programs are the host's to run; `preflight` is one, and
            // `drt run -p preflight` is how it is reached.
            Some(crate::stdlib::Kind::Native(_)) => Err(format!(
                "`stdlib:{name}` is run by drt itself and cannot be a deployment's program"
            )),
            None => Err(format!(
                "this build carries no stdlib program called `{name}`; it carries {}",
                crate::stdlib::names().join(", ")
            )),
        },
        Entry::File(path) => Err(format!(
            "`entry` names `{path}`, which is a path under a profile's \
             `dlua_dir`, and a --config run has no profile. Name the program \
             directly:  \"program\": {{\"path\": \"{path}\"}}"
        )),
    }
}
