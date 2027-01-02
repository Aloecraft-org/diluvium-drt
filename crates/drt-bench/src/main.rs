//! `drt-bench` — diluvium's `swarm_bench` scenarios, run against the Rust
//! swarm port.
//!
//! Same scenarios, same flags, same JSON field names as
//! `test/swarm_bench.c`, so a run diffs directly against
//! `bench/c-swarm_bench-baseline.json`. Read `bench/README.md` for what is
//! genuinely comparable and what differs by construction.
//!
//! The doctrine is carried over verbatim: **counts and byte figures are
//! comparable; times are advisory.** A shared runner varies by more than
//! most regressions worth catching, so wall-clock alone cannot tell a slower
//! build from a busier machine. **Nothing is asserted** — this prints, and
//! fails only when a scenario stops making progress inside its deadline.

mod guests;
mod parallel;

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::BTreeMap;
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::Parser;

use drt_caps::Grant;
use drt_config::Budget;
use drt_swarm::engine::diluvium_engine::DiluviumEngine;
use drt_swarm::swarm::{StepHost, Swarm};
use drt_swarm::InstanceId;

/// The bench harness is the runtime driving its own instances, so every
/// message it pushes comes from the runtime and not from a node.
fn bench_sender() -> drt_config::peer::Sender {
    drt_config::peer::Sender::runtime(drt_config::project::NodePath::root())
}

/// Counts allocations so "allocation churn" can be measured rather than
/// asserted. The C harness's equivalent number is zero on the timed path:
/// it encodes its payload once before the loop and drains with a borrowed
/// `dv_queue_peek`, so every allocation counted here is one the C does not
/// make.
struct Counting;

static ALLOCS: AtomicU64 = AtomicU64::new(0);
static ALLOC_BYTES: AtomicU64 = AtomicU64::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        ALLOC_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        ALLOC_BYTES.fetch_add(new_size as u64, Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// RSS at process start, captured before any scenario runs.
///
/// `rss_bytes_per_agent` read from a whole-suite run is contaminated: by
/// the time `density` runs, earlier scenarios have left pages resident, and
/// the figure silently absorbs them. Reporting the delta from this baseline
/// alongside the absolute total makes the contamination visible instead.
static RSS_BASELINE: AtomicU64 = AtomicU64::new(0);

fn allocs() -> (u64, u64) {
    (
        ALLOCS.load(Ordering::Relaxed),
        ALLOC_BYTES.load(Ordering::Relaxed),
    )
}

type Case = BTreeMap<String, f64>;
type Swm = Swarm<StepHost>;
type Scenario = fn(&Args, Duration) -> Result<Case, Stalled>;

#[derive(Parser)]
#[command(
    name = "drt-bench",
    about = "The swarm benchmark, against the Rust port"
)]
struct Args {
    /// Machine-readable output: one JSON object with a `cases` map.
    #[arg(long)]
    json: bool,
    /// Multiply every scenario's default sizes by this.
    #[arg(long, default_value_t = 1.0)]
    scale: f64,
    /// Run one scenario.
    #[arg(long)]
    only: Option<String>,
    /// RNG seed for churn traffic; fix it and a run reproduces exactly.
    #[arg(long, default_value_t = 7)]
    seed: u64,
    /// Arm the instruction hook and report VM instructions per op. A
    /// separate run by design: arming the count hook slows the timed path,
    /// so counted and uncounted timings are not comparable.
    #[arg(long)]
    count: bool,
    /// Wall-clock cap per scenario before it is called stalled.
    #[arg(long, default_value_t = 120.0)]
    deadline: f64,
    /// Run each scenario this many times and report the field-wise median.
    ///
    /// Single samples do not resolve the message path on a shared runner:
    /// the 16-byte round trip was measured spanning 3.88-6.75 us across five
    /// back-to-back runs of an identical binary, so any difference smaller
    /// than that band is noise wearing a number. Deterministic fields are
    /// unaffected — their median is their value.
    #[arg(long, default_value_t = 1)]
    repeat: usize,
}

/// A scenario that stopped making progress. Not a slow machine — a stall.
struct Stalled(String);

fn engine() -> Arc<DiluviumEngine> {
    Arc::new(DiluviumEngine::new().expect("the linked diluvium speaks dv ABI v1"))
}

/// Resident set size, for the figure that sits *outside* the guest heap.
fn rss_bytes() -> f64 {
    let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
        return 0.0;
    };
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let kb: f64 = rest
                .split_whitespace()
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or(0.0);
            return kb * 1024.0;
        }
    }
    0.0
}

/// Step until `done` or the deadline. A scenario that never satisfies its
/// condition is a stall, and a benchmark without a deadline turns the worst
/// class of defect into a job that never finishes.
fn step_until(
    sw: &mut Swm,
    what: &str,
    deadline: Duration,
    mut done: impl FnMut(&mut Swm) -> bool,
) -> Result<usize, Stalled> {
    let started = Instant::now();
    let mut steps = 0;
    while !done(sw) {
        if started.elapsed() > deadline {
            return Err(Stalled(format!(
                "{what}: no progress in {:.1}s ({steps} steps, {} alive)",
                deadline.as_secs_f64(),
                sw.alive()
            )));
        }
        sw.step();
        steps += 1;
    }
    Ok(steps)
}

fn worker_ids(sw: &Swm, root: InstanceId) -> Vec<InstanceId> {
    sw.ids().into_iter().filter(|id| *id != root).collect()
}

/// Bring `n` workers up under a supervisor and return the roster.
/// The C's `COUNT_BUDGET`: large enough to never trip, set only to arm the
/// instruction hook, because `dv_usage` counts nothing at all unless a
/// budget is set. Counted and uncounted timings are not comparable — arming
/// the hook slows the timed path — which is why `--count` is a separate run.
const COUNT_BUDGET: u64 = 1 << 50;

fn fanout(
    worker: &str,
    n: usize,
    rate: u32,
    wake: bool,
    deadline: Duration,
    worker_budget: u64,
) -> Result<(Swm, InstanceId, usize), Stalled> {
    fanout_on(worker, n, rate, wake, deadline, worker_budget, 1)
}

/// [`fanout`] with the swarm's drive threads set (the experimental split
/// drive, `Swarm::set_drive_threads`). 1 is the classic loop.
fn fanout_on(
    worker: &str,
    n: usize,
    rate: u32,
    wake: bool,
    deadline: Duration,
    worker_budget: u64,
    threads: usize,
) -> Result<(Swm, InstanceId, usize), Stalled> {
    let mut sw = Swarm::with_limits(engine(), StepHost::new(), (n + 8) as u32, rate);
    sw.set_drive_threads(threads);
    let src = guests::supervisor(
        n,
        worker,
        &["queue:work/*", "queue:log"],
        worker_budget,
        wake,
    );
    let root = sw
        .root(
            src.as_bytes(),
            vec![
                Grant::grant("lifecycle"),
                Grant::grant("queue:work/*"),
                Grant::grant("queue:log"),
            ],
            Budget::default(),
        )
        .map_err(|e| Stalled(format!("the supervisor would not start: {e}")))?;
    let steps = step_until(&mut sw, "fanout", deadline, |sw| sw.alive() > n)?;
    Ok((sw, root, steps))
}

// ---------------------------------------------------------------- density --

/// Spawn N idle agents and measure what each costs awake, what each costs
/// parked, and how long the transition takes in each direction.
fn density(a: &Args, deadline: Duration) -> Result<Case, Stalled> {
    let n = scaled(a, 512);
    let rss_before = rss_bytes();
    let (mut sw, root, _) = fanout(guests::WORKER_IDLE, n, 64, false, deadline, 0)?;
    let workers = worker_ids(&sw, root);

    let mut resident_now = 0.0;
    let mut resident_peak = 0.0;
    for id in &workers {
        if let Some(inst) = sw.instance_mut(*id) {
            let u = inst.usage();
            resident_now += u.bytes_now as f64;
            resident_peak += (u.memory_kb_peak * 1024) as f64;
        }
    }
    let supervisor_bytes = sw
        .instance_mut(root)
        .map(|i| i.usage().bytes_now as f64)
        .unwrap_or(0.0);
    // Absolute, not a delta: on the second and later repetitions the pages
    // are already resident, so a delta reads zero and its median lies. The
    // process total is what a capacity plan actually pays anyway.
    let _ = rss_before;
    let rss_total = rss_bytes();
    let rss_baseline = RSS_BASELINE.load(Ordering::Relaxed) as f64;

    let started = Instant::now();
    let mut hibernated: f64 = 0.0;
    for id in &workers {
        if sw.hibernate(*id).is_ok() {
            hibernated += 1.0;
        }
    }
    let hibernate_us_each = started.elapsed().as_secs_f64() * 1e6 / n as f64;
    let cached: f64 = workers.iter().map(|id| sw.cached_size(*id) as f64).sum();

    let started = Instant::now();
    for id in &workers {
        let _ = sw.wake(*id);
    }
    let wake_us_each = started.elapsed().as_secs_f64() * 1e6 / n as f64;

    let per_agent = resident_now / n as f64;
    let cached_each = cached / hibernated.max(1.0);
    let mut c = Case::new();
    c.insert("agents".into(), n as f64);
    c.insert("slot_table_bytes_per_slot".into(), Swm::slot_bytes() as f64);
    // Unlike dvs.c, the table grows to what is claimed rather than to the
    // bound, so this is the figure a capacity plan actually pays.
    c.insert(
        "slot_table_bytes_allocated".into(),
        (sw.slots_allocated() * Swm::slot_bytes()) as f64,
    );
    c.insert("resident_bytes_per_agent".into(), per_agent);
    c.insert("resident_peak_per_agent".into(), resident_peak / n as f64);
    c.insert("supervisor_bytes".into(), supervisor_bytes);
    c.insert("rss_bytes_total".into(), rss_total);
    c.insert("rss_bytes_per_agent".into(), rss_total / n as f64);
    // What *this* scenario added, which is the figure that means something
    // when the suite has been running for a while.
    c.insert("rss_baseline_bytes".into(), rss_baseline);
    c.insert(
        "rss_bytes_over_baseline_per_agent".into(),
        (rss_total - rss_baseline).max(0.0) / n as f64,
    );
    c.insert("hibernated".into(), hibernated);
    c.insert("cached_bytes_per_agent".into(), cached_each);
    c.insert(
        "resident_over_cached".into(),
        per_agent / cached_each.max(1.0),
    );
    c.insert("hibernate_us_each".into(), hibernate_us_each);
    c.insert("wake_us_each".into(), wake_us_each);
    c.insert(
        "wake_over_hibernate".into(),
        wake_us_each / hibernate_us_each.max(f64::MIN_POSITIVE),
    );
    c.insert(
        "agents_per_GiB_resident".into(),
        (1024.0 * 1024.0 * 1024.0) / per_agent.max(1.0),
    );
    c.insert(
        "agents_per_GiB_cached".into(),
        (1024.0 * 1024.0 * 1024.0) / cached_each.max(1.0),
    );
    Ok(c)
}

// ------------------------------------------------------------------ spawn --

/// A supervisor brings N workers up through lifecycle messages, timed end to
/// end, at two program sizes and two rate limits; then the whole subtree is
/// killed from the top.
fn spawn(a: &Args, deadline: Duration) -> Result<Case, Stalled> {
    let n = scaled(a, 512);
    let large = guests::worker_large(3657);
    let mut c = Case::new();
    for (prefix, worker, rate) in [
        ("small", guests::WORKER_IDLE, 64u32),
        ("large", large.as_str(), 64),
        ("rate8", guests::WORKER_IDLE, 8),
    ] {
        let started = Instant::now();
        let (mut sw, root, steps) = fanout(worker, n, rate, false, deadline, 0)?;
        let elapsed = started.elapsed().as_secs_f64();
        c.insert(format!("{prefix}_spawns_per_s"), n as f64 / elapsed);
        c.insert(format!("{prefix}_us_per_spawn"), elapsed * 1e6 / n as f64);
        c.insert(format!("{prefix}_steps"), steps as f64);
        c.insert(format!("{prefix}_source_bytes"), worker.len() as f64);

        let started = Instant::now();
        sw.kill(root).ok();
        let kill = started.elapsed().as_secs_f64();
        c.insert(format!("{prefix}_subtree_kill_ms"), kill * 1e3);
        c.insert(
            format!("{prefix}_subtree_kill_us_each"),
            kill * 1e6 / (n + 1) as f64,
        );
    }
    Ok(c)
}

// ------------------------------------------------------------------ queue --

/// One message in and its reply out: a host push, a guest `queue.wait`, a
/// guest push, a host drain. This is the host path — the swarm layer has no
/// guest-to-guest routing.
/// Drain every worker's `done` queue and count what came back — the
/// harness's half of a round trip.
///
/// The C's `drain_done` peeks a borrowed span and releases it; the seam has
/// no non-consuming peek, so `pop` hands over an owned `Vec`. That is one
/// allocation and one payload copy per reply that the C does not make, and
/// it is inside the timed region on this side only. It shows up as
/// `p*_allocs_drain`, and it is a gap in the seam rather than in the swarm.
fn drain_done(sw: &mut Swm, workers: &[InstanceId]) -> usize {
    let mut got = 0;
    for id in workers {
        // Absent means cached, and its replies wait with it.
        let Some(inst) = sw.instance_mut(*id) else {
            continue;
        };
        let Some(q) = inst.queue("done") else {
            continue;
        };
        while matches!(inst.pop(q), Ok(Some(_))) {
            got += 1;
        }
    }
    got
}

/// Total VM instructions across the root and every worker — `total_insns`
/// in the C harness, summed identically so the derived figure compares.
fn total_insns(sw: &mut Swm, root: InstanceId, workers: &[InstanceId]) -> u64 {
    let mut total = 0;
    for id in std::iter::once(&root).chain(workers) {
        if let Some(inst) = sw.instance_mut(*id) {
            total += inst.usage().instructions;
        }
    }
    total
}

fn queue(a: &Args, deadline: Duration) -> Result<Case, Stalled> {
    let agents = scaled(a, 64);
    let rounds = scaled(a, 64);
    let mut c = Case::new();
    c.insert("agents".into(), agents as f64);
    c.insert("rounds".into(), rounds as f64);

    for size in [16usize, 256, 4096] {
        let (mut sw, root, _) = fanout(
            guests::WORKER_ECHO,
            agents,
            64,
            false,
            deadline,
            if a.count { COUNT_BUDGET } else { 0 },
        )?;
        let workers = worker_ids(&sw, root);
        // Encoded once, before the clock starts — the C does the same, and
        // re-encoding per message measured this harness rather than the
        // swarm.
        let mut payload = Vec::new();
        rmpv::encode::write_value(&mut payload, &rmpv::Value::Binary(vec![0x5a; size]))
            .expect("a bench payload encodes");
        let mut refused = 0.0;
        let mut pushed = 0usize;
        let mut delivered = 0usize;

        let insns_at_start = a.count.then(|| total_insns(&mut sw, root, &workers));
        let (allocs_before, bytes_before) = allocs();
        // Split the count by phase, so "where do the allocations come from"
        // is answered rather than guessed at.
        let mut push_allocs = 0u64;
        let mut step_allocs = 0u64;
        let mut drain_allocs = 0u64;
        let started = Instant::now();
        for _ in 0..rounds {
            let mark = allocs().0;
            for id in &workers {
                if sw.push(*id, "work", &bench_sender(), &payload).is_ok() {
                    pushed += 1;
                } else {
                    refused += 1.0;
                }
            }
            push_allocs += allocs().0 - mark;
            // One step carries every echo through wait → push.
            let mark = allocs().0;
            sw.step();
            step_allocs += allocs().0 - mark;
            let mark = allocs().0;
            delivered += drain_done(&mut sw, &workers);
            drain_allocs += allocs().0 - mark;
            if started.elapsed() > deadline {
                return Err(Stalled(format!(
                    "queue: payload {size} exceeded the deadline"
                )));
            }
        }
        // Let what is in flight land, so the count is of round trips
        // *completed* and not of messages abandoned mid-flight. The C
        // harness settles the same way, and for the same reason: dividing
        // the elapsed time by a count of pushes rather than of replies
        // measures a different thing on each side.
        for _ in 0..64 {
            if delivered >= pushed {
                break;
            }
            sw.step();
            delivered += drain_done(&mut sw, &workers);
        }
        let elapsed = started.elapsed().as_secs_f64();
        let (allocs_after, bytes_after) = allocs();
        let trips = delivered as f64;
        c.insert(
            format!("p{size}_allocs_per_roundtrip"),
            (allocs_after - allocs_before) as f64 / trips,
        );
        c.insert(format!("p{size}_allocs_push"), push_allocs as f64 / trips);
        c.insert(format!("p{size}_allocs_step"), step_allocs as f64 / trips);
        c.insert(format!("p{size}_allocs_drain"), drain_allocs as f64 / trips);
        c.insert(
            format!("p{size}_alloc_bytes_per_roundtrip"),
            (bytes_after - bytes_before) as f64 / trips,
        );
        c.insert(format!("p{size}_roundtrips_per_s"), trips / elapsed);
        c.insert(format!("p{size}_us_per_roundtrip"), elapsed * 1e6 / trips);
        c.insert(
            format!("p{size}_MiB_per_s"),
            // Both directions: the payload goes in and the echo comes back,
            // which is what the C harness counts.
            (trips * size as f64 * 2.0) / elapsed / (1024.0 * 1024.0),
        );
        c.insert(format!("p{size}_refused_pushes"), refused);
        // Emitted only when something was actually counted. What this
        // instrument established is a limit on itself: the C's own --count
        // reads a flat ~1000 total here — startup-scale against 4,096
        // round trips — so instruction counting cannot see the echo loop
        // on either side, and guest parity rests on the stronger fact the
        // fidelity gate already asserts: snapshots are byte-identical.
        if let Some(at_start) = insns_at_start {
            let total = total_insns(&mut sw, root, &workers) as f64;
            if total > 0.0 {
                c.insert(format!("p{size}_insns_per_roundtrip"), total / trips);
                c.insert(
                    format!("p{size}_insns_per_roundtrip_steady"),
                    (total - at_start as f64) / trips,
                );
            }
        }
    }
    Ok(c)
}

// ------------------------------------------------------------------ churn --

/// The C harness's xorshift64*, verbatim, so the traffic pattern is the
/// same sequence of picks for the same seed: a differing hit rate is then a
/// differing *policy*, never a differing die.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(2685821657736338717) % n as u64) as usize
    }
}

/// Oversubscription: more agents than the residency budget, work arriving
/// at a uniformly random one — the worst case for any cache, and the honest
/// one to quote. The swarm has no residency cap of its own (its table
/// bounds how many *exist*); the policy is the host's, and this harness
/// carries the same LRU the C harness does: swap out the least recently
/// used when a wake would pass the budget.
fn churn(a: &Args, deadline: Duration) -> Result<Case, Stalled> {
    let total = scaled(a, 256).max(8);
    let ops = scaled(a, 1024).max(16);
    let mut c = Case::new();
    c.insert("agents".into(), total as f64);
    c.insert("ops".into(), ops as f64);
    for (label, resident) in [
        ("all_resident", total),
        ("half_resident", total / 2),
        ("eighth_resident", total / 8),
    ] {
        churn_at(a, &mut c, total, resident, ops, label, deadline)?;
    }
    Ok(c)
}

#[allow(clippy::too_many_arguments)]
fn churn_at(
    a: &Args,
    c: &mut Case,
    total: usize,
    resident: usize,
    ops: usize,
    label: &str,
    deadline: Duration,
) -> Result<(), Stalled> {
    let (mut sw, root, spin_up) = fanout(guests::WORKER_IDLE, total, 64, true, deadline, 0)?;
    let ids = worker_ids(&sw, root);
    let n = ids.len();
    let mut is_resident = vec![true; n];
    let mut used_at = vec![0u64; n];
    // The C's step counter runs from swarm creation, fanout spin-up
    // included; count the same steps or the field reads five short.
    let mut steps = spin_up as u64;

    // Down to the residency budget before the clock starts, so the
    // measurement is of the steady state and not of the descent into it.
    for i in 0..n.saturating_sub(resident) {
        if sw.hibernate(ids[i]).is_ok() {
            is_resident[i] = false;
        }
    }

    let mut msg = Vec::new();
    rmpv::encode::write_value(&mut msg, &rmpv::Value::from(1u64)).unwrap();
    let mut rng = Rng(a.seed);
    let (mut woke, mut swapped, mut hits, mut misses, mut refused) = (0u64, 0u64, 0u64, 0u64, 0u64);
    let started = Instant::now();
    let mut ran = ops;
    for i in 0..ops {
        let pick = rng.below(n);
        if is_resident[pick] {
            hits += 1;
        } else {
            misses += 1;
        }
        match sw.push(ids[pick], "work", &bench_sender(), &msg) {
            Ok(()) => {}
            Err(drt_swarm::swarm::SwarmError::Limit(_)) => refused += 1,
            Err(_) => {
                misses -= 1;
                refused += 1;
            }
        }
        used_at[pick] = i as u64;
        if !is_resident[pick] {
            // The swarm restores it on the next step, ahead of any live
            // push.
            sw.step();
            steps += 1;
            if sw.resident(ids[pick]) {
                is_resident[pick] = true;
                woke += 1;
            }
        } else if i & 7 == 0 {
            sw.step();
            steps += 1;
        }
        // Hold the residency budget: evict the least recently used.
        let mut live = is_resident.iter().filter(|r| **r).count();
        while live > resident {
            // The C's scan keeps replacing on `<=`, so among ties it
            // evicts the *highest* index. `min_by_key` would take the
            // lowest, and that one-line difference measurably shifts the
            // hit pattern (six wakes over 1,024 ops at half residency).
            let mut oldest = None;
            let mut oldest_at = u64::MAX;
            for j in 0..n {
                if is_resident[j] && used_at[j] <= oldest_at {
                    oldest_at = used_at[j];
                    oldest = Some(j);
                }
            }
            let Some(oldest) = oldest else { break };
            if sw.hibernate(ids[oldest]).is_ok() {
                is_resident[oldest] = false;
                swapped += 1;
                live -= 1;
            } else {
                break; // still running: it will be evicted later
            }
        }
        if started.elapsed() > deadline {
            ran = i + 1;
            break;
        }
    }
    for _ in 0..32 {
        sw.step();
        steps += 1;
        drain_done(&mut sw, &ids);
    }
    let elapsed = started.elapsed().as_secs_f64();

    let (cached_total, cached_n) = ids
        .iter()
        .map(|id| sw.cached_size(*id))
        .filter(|sz| *sz > 0)
        .fold((0usize, 0usize), |(t, k), sz| (t + sz, k + 1));

    c.insert(format!("{label}_ops_per_s"), ran as f64 / elapsed);
    c.insert(format!("{label}_hit_rate"), hits as f64 / ran as f64);
    c.insert(format!("{label}_wakes"), woke as f64);
    c.insert(format!("{label}_hibernates"), swapped as f64);
    c.insert(
        format!("{label}_us_per_wake"),
        if woke > 0 {
            elapsed * 1e6 / woke as f64
        } else {
            0.0
        },
    );
    c.insert(format!("{label}_refused_pushes"), refused as f64);
    c.insert(
        format!("{label}_cached_bytes_each"),
        if cached_n > 0 {
            cached_total as f64 / cached_n as f64
        } else {
            0.0
        },
    );
    c.insert(format!("{label}_steps"), steps as f64);
    c.insert(format!("{label}_us_per_op"), elapsed * 1e6 / ran as f64);

    // The wake buffer's bound, measured rather than quoted: a cached agent
    // that asked to be woken takes messages into a bounded host buffer, and
    // a full one is refused — bounded queues exist so backpressure is
    // visible, and an unbounded wake buffer would be the one place it was
    // not. Pushing hard at one sleeping agent without stepping is the only
    // way to reach it.
    if n > 0 {
        let victim = ids
            .iter()
            .copied()
            .find(|id| !sw.resident(*id))
            .unwrap_or_else(|| {
                let last = ids[n - 1];
                let _ = sw.hibernate(last);
                last
            });
        let (mut accepted, mut denied) = (0u64, 0u64);
        for _ in 0..64 {
            match sw.push(victim, "work", &bench_sender(), &msg) {
                Ok(()) => accepted += 1,
                Err(_) => denied += 1,
            }
        }
        c.insert(format!("{label}_wake_buffer_accepted"), accepted as f64);
        c.insert(format!("{label}_wake_buffer_refused_of_64"), denied as f64);
    }
    let _ = misses;
    Ok(())
}

// ------------------------------------------------------------------- step --

/// The cost of one step with every agent parked and nothing to do, against
/// several table sizes. In `dvs.c` this walks every slot whether or not it
/// is in use, which is why its published 64×-headroom figure is labelled as
/// one that does not travel; here the table grows to what is claimed, so the
/// headroom rows should barely move.
fn step_cost(a: &Args, deadline: Duration) -> Result<Case, Stalled> {
    let n = scaled(a, 256);
    let mut c = Case::new();
    let reps = 32;
    for (prefix, agents, headroom) in [
        ("tight_table", n, 1usize),
        ("table_8x", n, 8),
        ("table_64x", n, 64),
        ("quarter_agents", n / 4, 1),
    ] {
        let mut sw = Swarm::with_limits(
            engine(),
            StepHost::new(),
            ((agents + 8) * headroom) as u32,
            64,
        );
        let src = guests::supervisor(
            agents,
            guests::WORKER_IDLE,
            &["queue:work/*", "queue:log"],
            0,
            false,
        );
        let root = sw
            .root(
                src.as_bytes(),
                vec![
                    Grant::grant("lifecycle"),
                    Grant::grant("queue:work/*"),
                    Grant::grant("queue:log"),
                ],
                Budget::default(),
            )
            .map_err(|e| Stalled(format!("step: {e}")))?;
        let _ = root;
        step_until(&mut sw, "step fanout", deadline, |sw| sw.alive() > agents)?;

        // Everything parked, nothing to do: this is fixed overhead.
        let started = Instant::now();
        for _ in 0..reps {
            sw.step();
        }
        let us_per_step = started.elapsed().as_secs_f64() * 1e6 / reps as f64;
        c.insert(format!("{prefix}_us_per_step"), us_per_step);
        c.insert(
            format!("{prefix}_us_per_step_per_agent"),
            us_per_step / agents.max(1) as f64,
        );
        c.insert(
            format!("{prefix}_slots_allocated"),
            sw.slots_allocated() as f64,
        );
    }
    Ok(c)
}

// ----------------------------------------------------------------- roster --

/// The cost of resolving instance handles, which is a linear scan of the
/// slot table on every call that takes one.
fn roster(a: &Args, deadline: Duration) -> Result<Case, Stalled> {
    let n = scaled(a, 256);
    let (sw, root, _) = fanout(guests::WORKER_IDLE, n, 64, false, deadline, 0)?;
    let ids = sw.ids();
    let reps = 1000;

    let started = Instant::now();
    let mut sink = 0usize;
    for _ in 0..reps {
        for id in &ids {
            if sw.resident(*id) {
                sink += 1;
            }
        }
    }
    let per_walk = started.elapsed().as_secs_f64() * 1e6 / reps as f64;
    std::hint::black_box(sink);

    // Derived from the walk, not measured against one handle — which is how
    // the C harness derives it (`elapsed / reps / n`). Timing a single
    // *last* handle instead measures the worst position against the C's
    // average, and reports a ~2x gap that is entirely the choice of index.
    let per_lookup = per_walk / ids.len().max(1) as f64;
    let _ = root;

    let mut c = Case::new();
    c.insert("agents".into(), n as f64);
    c.insert("us_per_full_walk".into(), per_walk);
    c.insert("us_per_lookup".into(), per_lookup);
    Ok(c)
}

// ------------------------------------------------------------------ driver --

fn scaled(a: &Args, base: usize) -> usize {
    ((base as f64 * a.scale).round() as usize).max(1)
}

/// Field-wise median over repeated runs. A field absent from some runs
/// takes the median of the runs that carry it.
fn median_of(runs: Vec<Case>) -> Case {
    let mut merged: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    for run in runs {
        for (k, v) in run {
            merged.entry(k).or_default().push(v);
        }
    }
    merged
        .into_iter()
        .map(|(k, mut vs)| {
            vs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            (k, vs[vs.len() / 2])
        })
        .collect()
}

fn main() -> ExitCode {
    let a = Args::parse();
    RSS_BASELINE.store(rss_bytes() as u64, Ordering::Relaxed);
    let deadline = Duration::from_secs_f64(a.deadline);
    let scenarios: Vec<(&str, Scenario)> = vec![
        ("density", density),
        ("churn", churn),
        ("spawn", spawn),
        ("queue", queue),
        ("step", step_cost),
        ("roster", roster),
        ("cpu", parallel::cpu),
        ("neighbour", parallel::neighbour),
        ("light", parallel::light),
    ];

    let mut cases: BTreeMap<String, Case> = BTreeMap::new();
    for (name, run) in scenarios {
        if let Some(only) = &a.only {
            if only != name {
                continue;
            }
        }
        if !a.json {
            eprintln!("== {name}");
        }
        let mut runs = Vec::with_capacity(a.repeat.max(1));
        let mut stalled = None;
        for _ in 0..a.repeat.max(1) {
            match run(&a, deadline) {
                Ok(case) => runs.push(case),
                Err(e) => {
                    stalled = Some(e);
                    break;
                }
            }
        }
        match stalled.map_or_else(|| Ok(median_of(runs)), Err) {
            Ok(case) => {
                if !a.json {
                    for (k, v) in &case {
                        eprintln!("   {k} = {v:.4}");
                    }
                }
                cases.insert(name.into(), case);
            }
            Err(Stalled(why)) => {
                eprintln!("drt-bench: {name} stalled: {why}");
                return ExitCode::FAILURE;
            }
        }
    }

    if a.json {
        let out = serde_json::json!({
            "tool": "drt_bench",
            "scale": a.scale,
            "seed": a.seed,
            "counted": a.count,
            "repeat": a.repeat,
            "cases": cases,
        });
        println!("{}", serde_json::to_string_pretty(&out).unwrap());
    }
    ExitCode::SUCCESS
}
