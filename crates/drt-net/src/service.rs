//! What a serving block is to `drt start`'s drive loop.
//!
//! ## surface block
//!
//! - Entry points: [`Service`], the one trait. Every block in this crate
//!   implements it, and so do the blocks that stay in `drt` (`bridge`,
//!   `tunnel`, `webrtc`).
//! - Configurable values: none.
//! - Fan-out: none here. The table of blocks is `drt`'s
//!   `services::SERVICES`.
//!
//! # What a service is
//!
//! Something with its own runtime on its own thread, beside the drive
//! loop, which is synchronous. It never touches the swarm. Once a pass the
//! loop hands it two closures over the root program's queues: `pop`, to
//! read what the program said to it, and `push`, to say something to the
//! program. Both are non-blocking, which is what lets a synchronous loop
//! serve an asynchronous relay without either waiting on the other.

/// A running block, as the drive loop sees it. Both methods are called
/// once per pass, `collect` first, and neither may wait.
///
/// The defaults do nothing, for a block that only carries: `tunnel` has no
/// counters to report and no questions to ask, and is held only so that it
/// lives as long as the deployment does.
pub trait Service {
    /// Read what the root program said to this service since last pass.
    /// `pop` takes one message off the named queue of the root, or `None`
    /// when the queue is empty or not declared.
    fn collect(&mut self, pop: &mut dyn FnMut(&str) -> Option<Vec<u8>>) {
        let _ = pop;
    }

    /// Say what this service has to say to the root program. `push` puts
    /// one message on the named queue of the root and answers whether it
    /// landed; a service decides for itself what a dropped one costs.
    fn report(&mut self, push: &mut dyn FnMut(&str, &[u8]) -> bool) {
        let _ = push;
    }
}
