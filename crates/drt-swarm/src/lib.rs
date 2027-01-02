//! The swarm (SPEC.md §8): a faithful port of `dvs.c` semantics, reaching
//! instances through the [`engine::Engine`] seam.
//!
//! The six owned things, exhaustive by design — anything proposed for this
//! layer that does not reduce to one of them belongs in a program:
//!
//! 1. An instance table, because endpoints resolve against it.
//! 2. One parent field per instance, for subtree kill and attenuation.
//! 3. The capability set per instance, for enforcement.
//! 4. Draining `system/lifecycle` and calling back into the runtime.
//! 5. Enforcing per-instance budgets — the numbers, never the policy.
//! 6. The snapshot cache and `wake_on_message` delivery, including what
//!    one instance pushes at another through a bound endpoint reference.
//!
//! There is still no supervisor type: restart, backoff, and topology for
//! guest agents are programs holding the lifecycle capability, and
//! orchestration strategies never touch guest agents.
//!
//! Semantics to preserve exactly, differential-tested against `dvs.c` via the
//! ported capability suite: attenuation-only grants, subtree kill,
//! self-initiated hibernation (a program parks after pushing
//! `{op="hibernate"}`; nothing swaps an instance out behind its back), the
//! four-row `dvs_push` delivery table, the bounded wake buffer (a `LIMIT`
//! refusal, never growth), the spawn rate limit, and the 32KB request cap.
//!
//! The port lives in [`swarm`], over the [`engine`] seam ([`Engine`'s one
//! v1 impl is current diluvium, statically linked). [`pump`] adds the
//! per-instance capability-gated hostcall pump; [`snapshot`] is the durable
//! store behind the in-memory cache; [`refs`] is the endpoint encoding —
//! mandatory from day one because refs are captured inside snapshots, and a
//! process-local index would make every stored snapshot untranslatable.

pub mod engine;
pub mod parallel;
pub mod pump;
pub mod refs;
pub mod snapshot;
pub mod swarm;

/// An instance handle. 0 is never valid, and a handle is never reused —
/// `dvs_id`'s contract, kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct InstanceId(pub u32);

/// The request-size cap `dvs.c` enforces (32KB), kept as a named constant so
/// the differential tests can assert against one number.
pub const REQUEST_CAP_BYTES: usize = 32 * 1024;

/// Distinct endpoint references one residency may bind. Past it
/// `endpoint.bind` raises "the host refused this reference". Each bound
/// reference is a queue the swarm visits every step, so the bound is on
/// that work, not on memory, which the instance's own budget already
/// covers.
pub const MAX_ENDPOINTS: usize = 256;

/// Checks an instance makes before it hands the swarm its thread back,
/// parked or not (diluvium's `dv_set_turn`). Diluvium makes a check at each
/// loop back-jump and each call to a Lua function, so recursion with no
/// loop is caught too. What it buys: a program that never waits still lets
/// the rest of the step happen, and a kill asked for meanwhile lands within
/// one turn. What it costs: a counter going down at each check, no hook, and
/// one step per turn for a program that computes for longer than this.
pub const TURN_CHECKS: u64 = 100_000;
