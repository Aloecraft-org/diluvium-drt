//! Scenarios for the experimental split drive (`Swarm::set_drive_threads`).
//! Not in diluvium's `swarm_bench`, so nothing here has a C baseline: the
//! comparison is the same swarm at 1 thread (the classic loop) against 2
//! and 4, inside one run, one after another.
//!
//! Surface:
//! - [`cpu`]: CPU-bound agents, every one with work: the multi-core gain.
//! - [`neighbour`]: one long job beside small ones: how long the small
//!   ones wait for an answer.
//! - [`light`]: the 16-byte echo round trip: what the split drive costs
//!   when there is almost nothing to run.
//!
//! Configurable values: [`THREADS`], [`CPU_ITERATIONS`],
//! [`BUSY_ITERATIONS`], [`JOBS_PER_AGENT`].

use std::time::{Duration, Instant};

use crate::{bench_sender, drain_done, fanout_on, scaled, worker_ids, Args, Case, Stalled};

/// Thread counts compared, in the order they run.
pub const THREADS: [usize; 3] = [1, 2, 4];
/// Loop iterations in one `cpu` job.
pub const CPU_ITERATIONS: i64 = 200_000;
/// Loop iterations in `neighbour`'s one long job.
pub const BUSY_ITERATIONS: i64 = 4_000_000;
/// Jobs queued on each agent before the clock starts. The agent's inbox
/// and outbox both hold this many.
pub const JOBS_PER_AGENT: usize = 8;

/// An agent that answers each number it is sent with the result of a loop
/// that long. A job of 1 is an echo.
pub const WORKER_CPU: &str = "local inbox = queue.declare('work', {capacity = 8})\n\
     local done  = queue.declare('done', {capacity = 8, exported = true})\n\
     while true do\n\
       local id, n = queue.wait({inbox})\n\
       local acc = 0\n\
       for i = 1, n do acc = (acc + i * 7) % 1000003 end\n\
       queue.push(done, acc)\n\
     end\n";

fn encode(n: i64) -> Vec<u8> {
    let mut out = Vec::new();
    rmpv::encode::write_value(&mut out, &rmpv::Value::from(n)).expect("an integer encodes");
    out
}

// depth: scenarios

pub fn cpu(a: &Args, deadline: Duration) -> Result<Case, Stalled> {
    let agents = scaled(a, 8);
    let job = encode(CPU_ITERATIONS);
    let mut c = Case::new();
    c.insert("agents".into(), agents as f64);
    c.insert("jobs".into(), (agents * JOBS_PER_AGENT) as f64);
    let mut base = 0.0;
    for threads in THREADS {
        let (mut sw, root, _) = fanout_on(WORKER_CPU, agents, 64, false, deadline, 0, threads)?;
        let workers = worker_ids(&sw, root);
        let started = Instant::now();
        let mut want = 0;
        for id in &workers {
            for _ in 0..JOBS_PER_AGENT {
                if sw.push(*id, "work", &bench_sender(), &job).is_ok() {
                    want += 1;
                }
            }
        }
        let mut got = 0;
        while got < want {
            sw.step();
            got += drain_done(&mut sw, &workers);
            if started.elapsed() > deadline {
                return Err(Stalled(format!(
                    "cpu: {threads} threads, {got}/{want} jobs"
                )));
            }
        }
        let secs = started.elapsed().as_secs_f64();
        let rate = got as f64 / secs;
        if threads == 1 {
            base = rate;
        }
        c.insert(format!("t{threads}_jobs_per_s"), rate);
        c.insert(format!("t{threads}_speedup"), rate / base);
    }
    Ok(c)
}

pub fn neighbour(a: &Args, deadline: Duration) -> Result<Case, Stalled> {
    let small = scaled(a, 8);
    let busy = encode(BUSY_ITERATIONS);
    let echo = encode(1);
    let mut c = Case::new();
    c.insert("small_agents".into(), small as f64);
    for threads in THREADS {
        let (mut sw, root, _) = fanout_on(WORKER_CPU, small + 1, 64, false, deadline, 0, threads)?;
        let workers = worker_ids(&sw, root);
        let (long, rest) = workers.split_first().expect("at least two agents");
        let started = Instant::now();
        sw.push(*long, "work", &bench_sender(), &busy)
            .map_err(|e| Stalled(format!("neighbour: {e}")))?;
        for id in rest {
            sw.push(*id, "work", &bench_sender(), &echo)
                .map_err(|e| Stalled(format!("neighbour: {e}")))?;
        }
        let mut small_done = None;
        let mut long_done = None;
        let mut got_small = 0;
        while small_done.is_none() || long_done.is_none() {
            sw.step();
            got_small += drain_done(&mut sw, rest);
            if small_done.is_none() && got_small >= rest.len() {
                small_done = Some(started.elapsed());
            }
            if long_done.is_none() && drain_done(&mut sw, std::slice::from_ref(long)) > 0 {
                long_done = Some(started.elapsed());
            }
            if started.elapsed() > deadline {
                return Err(Stalled(format!("neighbour: {threads} threads")));
            }
        }
        let ms = |d: Option<Duration>| d.map(|d| d.as_secs_f64() * 1e3).unwrap_or(0.0);
        c.insert(format!("t{threads}_small_answered_ms"), ms(small_done));
        c.insert(format!("t{threads}_long_answered_ms"), ms(long_done));
    }
    Ok(c)
}

pub fn light(a: &Args, deadline: Duration) -> Result<Case, Stalled> {
    let agents = scaled(a, 64);
    let rounds = scaled(a, 64);
    let mut payload = Vec::new();
    rmpv::encode::write_value(&mut payload, &rmpv::Value::Binary(vec![0x5a; 16]))
        .expect("a bench payload encodes");
    let mut c = Case::new();
    c.insert("agents".into(), agents as f64);
    for threads in THREADS {
        let (mut sw, root, _) = fanout_on(
            crate::guests::WORKER_ECHO,
            agents,
            64,
            false,
            deadline,
            0,
            threads,
        )?;
        let workers = worker_ids(&sw, root);
        let started = Instant::now();
        let (mut pushed, mut got) = (0, 0);
        for _ in 0..rounds {
            for id in &workers {
                if sw.push(*id, "work", &bench_sender(), &payload).is_ok() {
                    pushed += 1;
                }
            }
            sw.step();
            got += drain_done(&mut sw, &workers);
        }
        while got < pushed {
            sw.step();
            got += drain_done(&mut sw, &workers);
            if started.elapsed() > deadline {
                return Err(Stalled(format!("light: {threads} threads")));
            }
        }
        let us = started.elapsed().as_secs_f64() * 1e6 / got as f64;
        c.insert(format!("t{threads}_us_per_roundtrip"), us);
    }
    Ok(c)
}
