//! Where the split drive's engine calls run (experimental).
//!
//! Surface:
//! - [`Pool::new`]: a pool of `threads` workers, or `None` where this
//!   build has no threads to give (the `parallel` feature off, or wasm).
//! - [`run`]: every [`Job`] in a batch answered, on the pool when there is
//!   one and the batch has two or more jobs, inline otherwise.
//!
//! Implementations behind [`Pool`], chosen at compile time:
//! - native with `parallel`: a `rayon` pool of fixed size, owned by the
//!   swarm, so a step pays a work-steal handoff rather than thread spawns.
//! - everything else: no pool; `run` calls each job in slot order on the
//!   calling thread.
//!
//! Only the engine call runs here. It touches nothing but its own
//! instance (`Instance: Send` on native is the property relied on), so the
//! order jobs finish in is not observable: results go back to the swarm,
//! which hands them to the host in slot order.

use crate::engine::{EngineError, Instance, Step};
use crate::swarm::Resume;

/// One instance's engine call for this step, and where its answer goes.
pub struct Job<'a> {
    pub id: u32,
    pub inst: &'a mut dyn Instance,
    pub resume: Resume,
    pub step: Option<Result<Step, EngineError>>,
}

#[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
pub struct Pool(std::sync::Arc<rayon::ThreadPool>);

#[cfg(not(all(feature = "parallel", not(target_arch = "wasm32"))))]
pub struct Pool(());

impl Pool {
    pub fn new(threads: usize) -> Option<Pool> {
        if threads <= 1 {
            return None;
        }
        #[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
        {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .thread_name(|i| format!("drt-drive-{i}"))
                .build()
                .ok()
                .map(|pool| Pool(std::sync::Arc::new(pool)))
        }
        #[cfg(not(all(feature = "parallel", not(target_arch = "wasm32"))))]
        {
            None
        }
    }
}

pub fn run(pool: Option<&Pool>, jobs: &mut [Job<'_>]) {
    #[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
    if let (Some(pool), true) = (pool, jobs.len() >= 2) {
        use rayon::prelude::*;
        pool.0.install(|| {
            jobs.par_iter_mut().for_each(|job| {
                job.step = Some(job.resume.apply(&mut *job.inst));
            })
        });
        return;
    }
    let _ = pool;
    for job in jobs.iter_mut() {
        job.step = Some(job.resume.apply(&mut *job.inst));
    }
}
