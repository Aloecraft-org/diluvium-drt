//! `drt-ego-actor-bench`: one diluvium instance run as an
//! ego-proc actor (`ego_proc::actor::Foreign`), outside any swarm. It puts
//! numbers on what SPEC.md §9's ForeignActor plan would cost, beside the
//! swarm's own figures from the `queue` and `cpu` scenarios.
//!
//! Surface:
//! - [`actor`]: the scenario. Round trips at the stock 10 ms tick and with
//!   ego-proc's `wake_on_data`, then the `cpu` workload on one actor per
//!   agent over a multi-thread tokio runtime of [`WORKERS`] threads.
//! - [`Solo`]: the `ForeignActor` for one `Instance`.
//!
//! - `main`: prints one JSON object, the same shape as a drt-bench case.
//!
//! Configurable values: [`WORKERS`], [`TRIPS`], and the workload below,
//! copied from `crates/drt-bench/src/parallel.rs` and `guests.rs`. They
//! must stay equal to those, or the numbers stop comparing.
//!
//! What this is not: a swarm. No lifecycle, no caps, no endpoints, no
//! hostcalls; the actor is driven only by the messages sent here.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use drt_config::{Budget, Numeric};
use drt_swarm::engine::{Engine, Instance, LoadSpec, ProgramBytes, PushOutcome, Step, WaitSet};
use ego_proc::actor::{
    Actor, Delivery, Drove, Foreign, ForeignActor, ForeignMetrics, PortMsg, WaitHint,
};
use tokio::sync::{broadcast, mpsc};

use std::collections::BTreeMap;
use std::sync::Arc;

use drt_swarm::engine::diluvium_engine::DiluviumEngine;

type Case = BTreeMap<String, f64>;
struct Stalled(String);

/// The agent counts, as drt-bench's at `--scale 1`.
const AGENTS: usize = 8;

/// The same programs and sizes as drt-bench's `parallel` scenarios.
mod parallel {
    pub const CPU_ITERATIONS: i64 = 200_000;
    pub const BUSY_ITERATIONS: i64 = 4_000_000;
    pub const JOBS_PER_AGENT: usize = 8;
    pub const WORKER_CPU: &str = "local inbox = queue.declare('work', {capacity = 8})\n\
         local done  = queue.declare('done', {capacity = 8, exported = true})\n\
         while true do\n\
           local id, n = queue.wait({inbox})\n\
           local acc = 0\n\
           for i = 1, n do acc = (acc + i * 7) % 1000003 end\n\
           queue.push(done, acc)\n\
         end\n";
    pub const WORKER_ECHO: &str = "local inbox = queue.declare('work', {capacity = 8})\n\
         local done  = queue.declare('done', {capacity = 8, exported = true})\n\
         while true do\n\
           local id, v = queue.wait({inbox})\n\
           queue.push(done, v)\n\
         end\n";
}

fn engine() -> Arc<DiluviumEngine> {
    Arc::new(DiluviumEngine::new().expect("the linked diluvium speaks this dv ABI"))
}

fn main() -> std::process::ExitCode {
    match actor(Duration::from_secs(120)) {
        Ok(case) => {
            let out =
                serde_json::json!({ "tool": "drt_ego_actor_bench", "cases": { "ego": case } });
            println!("{}", serde_json::to_string_pretty(&out).unwrap());
            std::process::ExitCode::SUCCESS
        }
        Err(Stalled(why)) => {
            eprintln!("drt-ego-actor-bench: {why}");
            std::process::ExitCode::FAILURE
        }
    }
}

/// tokio worker threads for the actors.
pub const WORKERS: usize = 4;
/// Round trips timed per mode.
pub const TRIPS: usize = 200;

/// One instance as a `ForeignActor`. The `Mutex` is there only because
/// ego-proc asks for `Send + Sync` and a diluvium instance is `Send` and
/// not `Sync`; every method has `&mut self`, so it is never contended.
pub struct Solo {
    inst: Mutex<Box<dyn Instance>>,
    started: bool,
    wait: Option<WaitSet>,
}

impl Solo {
    fn load(source: &str) -> Solo {
        let inst = engine()
            .load(LoadSpec {
                program: ProgramBytes::Source(source),
                name: "ego-actor",
                budget: Budget::default(),
                numeric: Numeric::default(),
                unsafe_stdlib: false,
                unsafe_debug: false,
            })
            .expect("the bench program loads");
        Solo {
            inst: Mutex::new(inst),
            started: false,
            wait: None,
        }
    }
}

impl ForeignActor for Solo {
    fn drive(&mut self) -> anyhow::Result<Drove> {
        let inst = self.inst.get_mut().expect("never poisoned");
        let step = if !self.started {
            self.started = true;
            inst.run()
        } else {
            let Some(wait) = self.wait else {
                return Ok(Drove::Done);
            };
            let fired = wait.queues().iter().copied().find(|&q| {
                inst.queue_info(q)
                    .map(|i| {
                        if wait.for_space {
                            i.len < i.capacity
                        } else {
                            i.len > 0
                        }
                    })
                    .unwrap_or(false)
            });
            match fired {
                Some(q) => inst.resume(q),
                None => return Ok(Drove::Parked(WaitHint { timeout: None })),
            }
        };
        match step {
            Ok(Step::Parked(wait)) => {
                self.wait = Some(wait);
                Ok(Drove::Progressed)
            }
            Ok(Step::Done) => Ok(Drove::Done),
            Err(e) => Ok(Drove::Failed(anyhow::anyhow!("{e}"))),
        }
    }

    fn deliver(&mut self, port: &str, bytes: &[u8]) -> Delivery {
        let inst = self.inst.get_mut().expect("never poisoned");
        let Some(q) = inst.queue(port) else {
            return Delivery::Full; // not declared yet: try again next tick
        };
        match inst.push(q, bytes) {
            Ok(PushOutcome::Accepted | PushOutcome::DroppedOldest) => Delivery::Accepted,
            Ok(PushOutcome::Full) => Delivery::Full,
            _ => Delivery::Refused,
        }
    }

    fn drain(&mut self, sink: &mut dyn FnMut(&str, &[u8])) {
        let inst = self.inst.get_mut().expect("never poisoned");
        let Some(q) = inst.queue("done") else { return };
        while let Ok(Some(bytes)) = inst.pop(q) {
            sink("done", &bytes);
        }
    }

    fn metrics(&self) -> ForeignMetrics {
        ForeignMetrics::default()
    }

    fn passivate(&mut self) -> Option<Vec<u8>> {
        None
    }
}

struct Running {
    data: mpsc::Sender<PortMsg>,
    _control: mpsc::Sender<ego_proc::ControlSignal>,
}

fn start(source: &str, wake: bool, out: mpsc::Sender<(uuid::Uuid, PortMsg)>) -> Running {
    let state = Foreign::new(Solo::load(source)).with_wake_on_data(wake);
    let (control, control_rx) = mpsc::channel(4);
    let (health_tx, _) = broadcast::channel(4);
    let (data, data_rx) = mpsc::channel(64);
    let actor = Actor::new(state, control_rx, health_tx, data_rx, out);
    ego_platform::spawn(actor.run());
    Running {
        data,
        _control: control,
    }
}

fn msg(bytes: Vec<u8>) -> PortMsg {
    PortMsg {
        port: "work".into(),
        bytes,
    }
}

// depth: the scenario

fn actor(deadline: Duration) -> Result<Case, Stalled> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(WORKERS)
        .enable_all()
        .build()
        .map_err(|e| Stalled(format!("ego: no runtime: {e}")))?;
    let mut c = Case::new();
    // The round trip once more on one thread: what is left when no wake
    // crosses between threads.
    let local = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| Stalled(format!("ego: no runtime: {e}")))?;
    local.block_on(async {
        let mut payload = Vec::new();
        rmpv::encode::write_value(&mut payload, &rmpv::Value::Binary(vec![0x5a; 16]))
            .expect("a bench payload encodes");
        let (out, mut replies) = mpsc::channel(64);
        let actor = start(parallel::WORKER_ECHO, true, out);
        tokio::time::sleep(Duration::from_millis(30)).await;
        let trips = TRIPS * 10;
        let started = Instant::now();
        for _ in 0..trips {
            actor.data.send(msg(payload.clone())).await.ok();
            tokio::time::timeout(deadline, replies.recv())
                .await
                .map_err(|_| Stalled("ego: one-thread round trip stalled".into()))?;
        }
        let us = started.elapsed().as_secs_f64() * 1e6 / trips as f64;
        c.insert("wake_one_thread_us_per_roundtrip".into(), us);
        Ok::<(), Stalled>(())
    })?;
    rt.block_on(async {
        let mut payload = Vec::new();
        rmpv::encode::write_value(&mut payload, &rmpv::Value::Binary(vec![0x5a; 16]))
            .expect("a bench payload encodes");
        for (name, wake) in [("tick10ms", false), ("wake", true)] {
            let (out, mut replies) = mpsc::channel(64);
            let actor = start(parallel::WORKER_ECHO, wake, out);
            tokio::time::sleep(Duration::from_millis(30)).await; // let it declare
            let trips = if wake { TRIPS * 10 } else { TRIPS };
            let started = Instant::now();
            for _ in 0..trips {
                actor.data.send(msg(payload.clone())).await.ok();
                tokio::time::timeout(deadline, replies.recv())
                    .await
                    .map_err(|_| Stalled(format!("ego: {name} round trip stalled")))?;
            }
            let us = started.elapsed().as_secs_f64() * 1e6 / trips as f64;
            c.insert(format!("{name}_us_per_roundtrip"), us);
        }

        let agents = AGENTS;
        let mut job = Vec::new();
        rmpv::encode::write_value(&mut job, &rmpv::Value::from(parallel::CPU_ITERATIONS))
            .expect("an integer encodes");
        let (out, mut replies) = mpsc::channel(1024);
        let actors: Vec<Running> = (0..agents)
            .map(|_| start(parallel::WORKER_CPU, true, out.clone()))
            .collect();
        tokio::time::sleep(Duration::from_millis(30)).await;
        let started = Instant::now();
        let want = agents * parallel::JOBS_PER_AGENT;
        for actor in &actors {
            for _ in 0..parallel::JOBS_PER_AGENT {
                actor.data.send(msg(job.clone())).await.ok();
            }
        }
        for _ in 0..want {
            tokio::time::timeout(deadline, replies.recv())
                .await
                .map_err(|_| Stalled("ego: cpu stalled".into()))?;
        }
        c.insert(
            format!("cpu_w{WORKERS}_jobs_per_s"),
            want as f64 / started.elapsed().as_secs_f64(),
        );

        // The `neighbour` workload: one long job and small ones beside it,
        // each on its own actor. Nothing joins them, so the small ones need
        // not wait for the long one.
        let mut busy = Vec::new();
        rmpv::encode::write_value(&mut busy, &rmpv::Value::from(parallel::BUSY_ITERATIONS))
            .expect("an integer encodes");
        let mut one = Vec::new();
        rmpv::encode::write_value(&mut one, &rmpv::Value::from(1)).expect("an integer encodes");
        let (out, mut replies) = mpsc::channel(64);
        let long = start(parallel::WORKER_CPU, true, out.clone());
        let small: Vec<Running> = (0..agents)
            .map(|_| start(parallel::WORKER_CPU, true, out.clone()))
            .collect();
        tokio::time::sleep(Duration::from_millis(30)).await;
        let started = Instant::now();
        long.data.send(msg(busy)).await.ok();
        for actor in &small {
            actor.data.send(msg(one.clone())).await.ok();
        }
        let (mut seen, mut small_seen, mut small_done) = (0, 0, None);
        while seen < agents + 1 {
            let Ok(Some((_, reply))) = tokio::time::timeout(deadline, replies.recv()).await else {
                return Err(Stalled("ego: neighbour stalled".into()));
            };
            seen += 1;
            // A small job answers 7 (1 * 7 mod p); the long one does not.
            let v = rmpv::decode::read_value(&mut reply.bytes.as_slice()).ok();
            if v.and_then(|v| v.as_i64()) == Some(7) {
                small_seen += 1;
                if small_seen == agents {
                    small_done = Some(started.elapsed());
                }
            }
        }
        let small_ms = small_done.unwrap_or(started.elapsed()).as_secs_f64() * 1e3;
        c.insert("neighbour_small_answered_ms".into(), small_ms);
        c.insert(
            "neighbour_long_answered_ms".into(),
            started.elapsed().as_secs_f64() * 1e3,
        );
        Ok::<(), Stalled>(())
    })?;
    Ok(c)
}
