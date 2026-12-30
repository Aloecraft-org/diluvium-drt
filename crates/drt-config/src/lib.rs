//! The config schema (SPEC.md §5). These serde types are the **source of
//! truth**: LuaCATS defs for editor support are *generated* from them (a
//! build-tool seam, not yet built), never authored by hand.
//!
//! The keystone: **one config shape at every depth**. An instance takes the
//! same configuration whether it is the root or ten generations deep; the
//! host is simply the root's parent, so host-config and spawn-request are the
//! same serde object ([`InstanceConfig`]), and attenuation is the only rule.
//!
//! The root config is a property of the OS process — file + flags + env
//! merged into one [`RootConfig`]. Merging lives with the `drt` binary; the
//! shape lives here. The on-disk format is deliberately not fixed by this
//! crate: everything is plain serde, so msgpack (the tests), JSON, TOML, or a
//! `.dlua` surface all read into the same object.
//!
//! ## The root's own files, and who else reads them
//!
//! Beside the instance shape, this crate holds the formats a **root** is
//! described by, and the logic that resolves them. Those are shared with
//! `dollup`, which depends on this crate; nothing here depends on anything of
//! dollup's, because drt must work where dollup is not installed.
//!
//! - [`project`] — `project.json`: the root descriptor and the declared
//!   ceiling, plus the reserved names, the profile filename rule, and
//!   [`project::NodePath`].
//! - [`consent`] — `consent.json`: the operator acknowledging that ceiling,
//!   and the one relation that decides whether a change prompts.
//! - [`gsr`] — grant signing requests and the decisions about them.
//! - [`envelope`] — the computed record of what a root has committed, written
//!   by `commit` and signed by `push`. The only computed thing a root carries
//!   that travels.
//! - [`resolve`] — what `start` would do, as a pure function, so `dollup
//!   audit` and `stdlib:preflight` report the runtime's answer rather than an
//!   approximation of it.
//! - [`canon`] — canonical JSON and the one hash type, [`canon::Hash`].
//! - [`sign`] — ed25519 over canonical bytes.
//! - [`id`], [`time`] — the two primitive wire values, each minted or read by
//!   the caller rather than by this crate.
//! - [`realm`] — the consent noun, which is emphatically not
//!   [`drt_caps::Scope`].

pub mod canon;
pub mod comments;
pub mod envelope;
pub mod id;
/// The module-name rule `require` and `dollup pull` both apply.
pub mod modules;
pub mod peer;
pub mod project;
pub mod realm;
pub mod resolve;
pub mod secret;
pub mod time;
pub mod version;

// Signatures, and the two formats that carry them. Off for the browser tier
// alone: a page is always on the no-root path, where consent does not apply,
// and `ed25519-dalek` is weight a page has no use for. On for every native
// build including slim -- "slim" never comes to mean "no consent check".
#[cfg(feature = "consent")]
pub mod consent;
#[cfg(feature = "consent")]
pub mod gsr;
#[cfg(feature = "consent")]
pub mod sign;

pub use secret::Secret;

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use drt_caps::{AttenuationError, Grant};

/// Quantitative limits. `None` means "no limit stated", which under
/// attenuation means "inherit the parent's" — a child may state a smaller
/// number, never a larger one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Budget {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_kb: Option<u64>,
}

/// How much numeric work an instance may do, and how exactly it must be
/// done (`doc/Plan-2026-09.md` §3.4, the numeric spec §4).
///
/// Bounded per instance and attenuated at spawn for the same reason
/// [`Budget`] is: a kernel's cost is not the guest's instruction count, and
/// a child that could raise its own ceiling has no ceiling. `None` on
/// either field means "no bound stated", which under attenuation means
/// "inherit the parent's".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Numeric {
    /// The most elements one kernel call may process. `None` is no bound;
    /// `Some(0)` is a bound of zero, which is a real configuration -- an
    /// instance that may hold arrays and may not compute over them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_elements: Option<u64>,
    /// The loosest determinism tier a kernel may run at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tier: Option<Tier>,
}

/// What a kernel implementation promises about its results, from the
/// numeric spec §4. The order is looseness, and it is what attenuation
/// compares: `exact` promises most, `fast` promises nothing across targets.
///
/// - `exact`: integer, NTT, decQuad. Bit-identical by construction on every
///   target.
/// - `reproducible`: bit-identical to the portable kernel on every target.
/// - `fast`: no cross-target guarantee.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    Exact,
    Reproducible,
    Fast,
}

impl Tier {
    /// How loose this tier is. Higher permits more, so a child's rank may
    /// not exceed its parent's -- the same shape as a budget, where a
    /// child's number may not exceed its parent's.
    pub fn rank(self) -> u8 {
        match self {
            Tier::Exact => 0,
            Tier::Reproducible => 1,
            Tier::Fast => 2,
        }
    }

    /// The name this tier carries in a config and in a report.
    pub fn name(self) -> &'static str {
        match self {
            Tier::Exact => "exact",
            Tier::Reproducible => "reproducible",
            Tier::Fast => "fast",
        }
    }

    pub fn parse(name: &str) -> Option<Tier> {
        match name {
            "exact" => Some(Tier::Exact),
            "reproducible" => Some(Tier::Reproducible),
            "fast" => Some(Tier::Fast),
            _ => None,
        }
    }
}

impl Numeric {
    pub fn is_unbounded(&self) -> bool {
        *self == Numeric::default()
    }

    /// A child's numeric bounds fit when neither is looser than its
    /// parent's. Unstated inherits, and inheriting fits by being equal.
    pub fn fits_within(&self, parent: &Numeric) -> bool {
        let elements = match (self.max_elements, parent.max_elements) {
            (_, None) | (None, _) => true,
            (Some(c), Some(p)) => c <= p,
        };
        let tier = match (self.max_tier, parent.max_tier) {
            (_, None) | (None, _) => true,
            (Some(c), Some(p)) => c.rank() <= p.rank(),
        };
        elements && tier
    }

    /// Resolve unstated bounds to the parent's -- what enforcement runs on.
    pub fn resolved_against(&self, parent: &Numeric) -> Numeric {
        Numeric {
            max_elements: self.max_elements.or(parent.max_elements),
            max_tier: self.max_tier.or(parent.max_tier),
        }
    }
}

/// Where a program's source comes from. Config never carries the
/// application's own filenames as *scopes* — this is the program itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Program {
    /// A `.dlua`/`.lua` file, resolved against the process working directory
    /// for the root; spawn requests carry source, not paths.
    Path(PathBuf),
    /// Inline source text.
    Source(String),
}

/// The one config shape: host-config and spawn-request are this same object.
/// A child's config must fit inside its parent's —
/// [`InstanceConfig::check_attenuation`] is that rule, checked identically
/// whether the parent is the process or another instance.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct InstanceConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<Program>,
    /// The capability grants: `effect × capability × scope` each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub caps: Vec<Grant>,
    #[serde(default, skip_serializing_if = "Budget::is_unlimited")]
    pub budget: Budget,
    /// How much numeric work this instance may do. Beside `budget` rather
    /// than inside it: the two bound different things -- instructions the
    /// guest executes, and elements a kernel processes on its behalf -- and
    /// a kernel charges the instruction budget too (§3.4).
    #[serde(default, skip_serializing_if = "Numeric::is_unbounded")]
    pub numeric: Numeric,
}

impl Budget {
    fn is_unlimited(&self) -> bool {
        *self == Budget::default()
    }

    /// A child budget fits when every bound it states is no looser than the
    /// parent's; an unstated bound inherits the parent's ceiling, which fits
    /// by being equal to it.
    pub fn fits_within(&self, parent: &Budget) -> bool {
        fn fits(child: Option<u64>, parent: Option<u64>) -> bool {
            match (child, parent) {
                (_, None) | (None, _) => true,
                (Some(c), Some(p)) => c <= p,
            }
        }
        fits(self.instructions, parent.instructions) && fits(self.memory_kb, parent.memory_kb)
    }

    /// Resolve unstated bounds to the parent's — what enforcement runs on.
    pub fn resolved_against(&self, parent: &Budget) -> Budget {
        Budget {
            instructions: self.instructions.or(parent.instructions),
            memory_kb: self.memory_kb.or(parent.memory_kb),
        }
    }
}

/// Why a child config does not fit inside its parent's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    Caps(AttenuationError),
    /// The child states a budget looser than the parent's ceiling.
    BudgetExceedsParent,
    /// The child states a larger `max_elements` than the parent's.
    NumericElementsExceedParent,
    /// The child states a looser `max_tier` than the parent's -- asking to
    /// be allowed results its parent would not accept.
    NumericTierExceedsParent,
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::Caps(e) => e.fmt(f),
            ConfigError::BudgetExceedsParent => {
                f.write_str("the budget exceeds the parent's; a budget may only narrow")
            }
            ConfigError::NumericElementsExceedParent => f.write_str(
                "numeric.max_elements exceeds the parent's; a child may state a smaller \
                 element bound than its parent's, never a larger",
            ),
            ConfigError::NumericTierExceedsParent => f.write_str(
                "numeric.max_tier is looser than the parent's; a child may state a stricter \
                 tier than its parent's, never a looser one",
            ),
        }
    }
}

impl std::error::Error for ConfigError {}

impl InstanceConfig {
    /// Attenuation, the only rule in the system: every grant covered by the
    /// parent set, every parent deny kept, budget no looser. The caps check
    /// is [`drt_caps::CapSet::attenuate`]'s; this wrapper exists so a spawn
    /// request is validated as one object.
    pub fn check_attenuation(&self, parent: &InstanceConfig) -> Result<(), ConfigError> {
        let parent_set = drt_caps::CapSet::root(parent.caps.clone());
        parent_set
            .attenuate(
                drt_caps::Principal("attenuation-check".into()),
                self.caps.clone(),
            )
            .map_err(ConfigError::Caps)?;
        if !self.budget.fits_within(&parent.budget) {
            return Err(ConfigError::BudgetExceedsParent);
        }
        // Checked one bound at a time so the refusal names which one moved:
        // "your numeric block is wrong" is not an answer anyone can act on.
        let elements_only = Numeric {
            max_elements: self.numeric.max_elements,
            max_tier: None,
        };
        if !elements_only.fits_within(&parent.numeric) {
            return Err(ConfigError::NumericElementsExceedParent);
        }
        if !self.numeric.fits_within(&parent.numeric) {
            return Err(ConfigError::NumericTierExceedsParent);
        }
        Ok(())
    }
}

/// How one connector is wired for this process: which backing this build
/// resolves the name to, and the *scope* the host grants it — a place (a
/// directory for `fs`, a directory for `sql`, a key), never the
/// application's filenames. Programs name resources within the scope.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ConnectorWiring {
    /// Names a registered backing when a build carries more than one
    /// (real vs mock, native vs browser). Default: the registry's default
    /// backing for the connector's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backing: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<drt_caps::Scope>,
}

/// A plugin family this deployment wires: which manifest describes it, and
/// what place it is given to work in.
///
/// Separate from [`ConnectorWiring`] because the two say different things.
/// A connector's wiring names a *backing* this build already carries; a
/// plugin's names a *file on disk* describing a program this build has
/// never seen. The manifest is the publisher's claim about their own
/// program -- its family, its transport, its scope, its limits -- and the
/// deployment's half is only where that file is and what scope, if any, to
/// hand over.
///
/// **A scope handed to a plugin is a promise, not an enforcement**
/// (`drt_plugin::manifest::Wiring` says it at length). For a builtin the
/// host makes the request, so an allowlist binds the party doing the work;
/// a plugin makes its own requests, so the same allowlist binds only a
/// publisher who chose to honour it. The key is spelled the same for both
/// so a config reads uniformly, and the difference is real and is stated
/// rather than hidden by the spelling.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct PluginWiring {
    /// The `<name>.plugin.json` that describes this plugin, resolved the
    /// way every other path in a config is. Left out, the plugin is the
    /// `drt-plugin-<family>` beside the running `drt`, where `install.sh
    /// --plugin <family>` puts it, and it is asked for its manifest.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub manifest: String,
    /// The wiring scope handed over, if any. Absent is the C host's
    /// behaviour: no scope at all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<drt_caps::Scope>,
    /// Calls one session may have outstanding, over the manifest's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_inflight: Option<usize>,
    /// How long one call may take, over the manifest's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_timeout_ms: Option<u64>,
    /// How long `spawn` waits to be greeted, over the manifest's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dial_back_timeout_ms: Option<u64>,
}

/// A listener: a network surface published on purpose (GUARANTEES.md). The
/// `http` scheme is `dhost_http.c`'s contract — a queue bridge, where
/// requests land on a named root queue and replies drain from another —
/// with the same field names and the same defaults, so a deployment moves
/// between the C host and DRT by moving its config.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Listener {
    /// `http`, the queue bridge below, or `ssh`, the REPL over SSH
    /// (SPEC.md §9): a PTY gets a REPL instance holding its key's grants,
    /// with `identity.host_key_path` as the host key. The queue and HTTP
    /// fields mean nothing to `ssh`.
    pub scheme: String,
    /// e.g. `127.0.0.1:8080`. The C defaults its bind to the loopback —
    /// the LB's side — and so should configs here: the edge terminates
    /// TLS and sets the trusted headers, and a listener facing the world
    /// directly is a deliberate act, not a default.
    pub address: String,
    /// Requests land here, on the root program.
    #[serde(default = "default_request_queue")]
    pub queue: String,
    /// Responses drain from here. Two listeners may share one.
    #[serde(default = "default_reply_queue")]
    pub reply_queue: String,
    /// Refuse bigger request bodies (413).
    #[serde(default = "default_max_body")]
    pub max_body: usize,
    /// The host-side timeout, per connection: a program that has not
    /// answered by then gets its connection a 504 and the late reply is
    /// consumed without a reader. `deadline_ms` is the C host's spelling,
    /// accepted so a `.host.lua` maps without a rename.
    #[serde(default = "default_conn_deadline_ms", alias = "deadline_ms")]
    pub conn_deadline_ms: u64,
    #[serde(default = "default_max_conns")]
    pub max_conns: usize,
    /// How long a request waits for `queue` to *exist* before the host
    /// answers 503 on the program's behalf.
    ///
    /// A listener accepts from the moment the process binds it, which is
    /// before the program has run a line — so a request can arrive for a
    /// queue the program has not declared yet. Answering that at once is
    /// a definitive answer to a question the deployment has not finished
    /// hearing, and it lands hardest on a caller that handshakes exactly
    /// once at startup: it takes the refusal as the answer and never asks
    /// again (issue #11).
    ///
    /// So the request waits, and the wait is bounded rather than open:
    /// past this, a program that has declared nothing is a program that
    /// declares nothing, and 503 is the truth. `0` restores the immediate
    /// refusal. A value at or past `conn_deadline_ms` cannot be reached —
    /// the connection's own deadline answers 504 first.
    #[serde(default = "default_admit_grace_ms")]
    pub admit_timeout_ms: u64,
    /// The request-header allowlist, lowercased: a header the deployment
    /// does not name never reaches the program. The bound is the C's
    /// `DH_MAX_HDRS` (16) per direction.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<String>,
    /// The response-header allowlist: a name a guest reply uses that is
    /// not here is dropped whole — never truncated, never cleaned.
    /// `response_headers` is the C host's config spelling.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        alias = "response_headers"
    )]
    pub resp_headers: Vec<String>,
    /// Whether a reply may open a streamed response: `stream = true` sends
    /// the head, later `chunk` replies send the body as they arrive, and
    /// `done` ends it. Off by default, because a streamed response holds
    /// its connection, and one of `max_conns`, for as long as it runs. DRT's
    /// own; the C host has no streaming.
    #[serde(default)]
    pub streaming: bool,
    /// How long a streamed response may go without a chunk before the
    /// host closes it and tells the program. `0` is no limit, which leaves
    /// a stream the program forgets open until the client leaves.
    #[serde(default = "default_stream_idle_ms")]
    pub stream_idle_ms: u64,
    /// `ssh` only: an `authorized_keys` file whose keys get the REPL with
    /// what `drt repl` here would hold. `~/.ssh/authorized_keys` when
    /// unset and present, which is the stance sshd takes: the account's
    /// own list of who may act as it. `principals` grant per key instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authorized_keys: Option<PathBuf>,
}

fn default_request_queue() -> String {
    "http_in".into()
}
fn default_reply_queue() -> String {
    "http_out".into()
}
fn default_max_body() -> usize {
    65536
}
fn default_conn_deadline_ms() -> u64 {
    10_000
}
fn default_max_conns() -> usize {
    64
}
/// A minute: past the keepalive interval of any event stream worth
/// holding open (an SSE comment every 15 to 30 seconds is the custom), so
/// only a stream the program has stopped writing to reaches it.
fn default_stream_idle_ms() -> u64 {
    60_000
}
/// Two seconds: long enough to cover a program's declare-before-serve
/// boot (measured in tens of milliseconds on a real deployment), short
/// enough that a deployment which never declares the queue is still told
/// so while an operator is watching. Deliberately its own number rather
/// than `RelayConfig`'s equal one: the two answer different questions and
/// should be free to move apart.
fn default_admit_grace_ms() -> u64 {
    2000
}

/// The host-side residency policy (`doc/Hibernate.md` §9.1.2: the policy
/// belongs to the host, never the swarm — the swarm's table bounds how many
/// instances *exist*, resident or cached alike). With a budget set, `drt
/// start` hibernates the least-recently-active instances past it; a
/// deployment that states none keeps everything resident, bounded by the
/// instance table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Residency {
    /// How many non-root instances may be resident at once. The root is
    /// exempt: it holds the request queues, and a deployment whose front
    /// door hibernates is not saving memory, it is closed.
    pub max_resident: usize,
    /// The shortest park timeout an instance may arm, in milliseconds. A
    /// park deadline outlives hibernation (`doc/Plan-0.7.0.md` §6), so a
    /// guest's choice of timeout is a wake rate for a parked node, and a
    /// short one re-armed after every wake is a rebuild loop. Thirty
    /// seconds: three orders of magnitude above a rebuild, far under the
    /// minutes-to-hours deadlines the feature exists for (§6.4). A park
    /// under it is refused when it is armed. Here and not on the root
    /// config because this is the only block under which anything
    /// hibernates.
    #[serde(default = "default_park_floor_ms")]
    pub park_floor_ms: u64,
}

fn default_park_floor_ms() -> u64 {
    30_000
}

/// The rendezvous relay (`drt relay`): parked WSS legs paired by label and
/// spliced. Keys are **per label**, not global, because tickets later
/// replace the key *values* and not this shape — and because per-label
/// revocation is what a leaked device key needs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct RelayConfig {
    /// e.g. `127.0.0.1:8090` — behind the edge, which terminates TLS and
    /// routes `<label>--tunnel.<zone>` here.
    pub bind: String,
    /// Label → its two keys. A label absent here has no route at all, and
    /// an empty key is a closed door: the relay carries bytes to someone's
    /// sshd, so absence must fail rather than open.
    #[serde(default)]
    pub labels: BTreeMap<String, RelayLabel>,
    /// Where the relay's control events land on the root program, when the
    /// relay runs inside a deployment (`drt start`). Presence, session
    /// open/close, and the byte counts a meter needs all arrive here as
    /// ordinary queue messages — the same bridge the http listener uses,
    /// so the supervisor learns about tunnels without new mechanism.
    #[serde(default = "default_relay_queue")]
    pub queue: String,
    /// Where the relay reads *answers*, which is what turns observation
    /// into arbitration.
    ///
    /// **Empty means no arbitration**, and that is the default: the static
    /// per-label key is the only gate, exactly as it is today. Naming a
    /// reply queue is how a deployment opts in to being asked — and once
    /// it has, a question it does not answer within `admit_timeout_ms` is
    /// a refusal, because absence must fail for the same reason an empty
    /// key does. Opting in is therefore also opting into answering.
    #[serde(default)]
    pub reply_queue: String,
    /// How long the relay waits for an admit answer before refusing.
    #[serde(default = "default_admit_timeout_ms")]
    pub admit_timeout_ms: u64,
}

/// The STUN binding server, as `drt start` and `drt stun` run it.
///
/// DRT's own, like `relay`: the C host has no STUN, so this is an
/// extension rather than a dialect match. It exists for the same reason
/// the relay does — a fetchpoint behind CGNAT has to learn its own
/// reflexive address from somewhere, and depending on a third party's
/// STUN service to find out puts a stranger on the path of your own NAT
/// traversal.
///
/// Two servers are the useful deployment, not one: `stun.detect_mapping`
/// classifies a NAT by asking two or more servers about the *same* socket
/// and comparing what they saw, and refuses with `NotEnoughServers`
/// below two. A `stun1`/`stun2` pair on separate addresses is what makes
/// that classification available to anyone pointed at them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct StunConfig {
    /// e.g. `0.0.0.0:3478`, or a bare host paired with `port`. Unlike the
    /// relay and the http listener, a STUN server is *meant* to face the
    /// world — its whole job is reporting the address the world sees — so
    /// there is no loopback default to inherit here. The config says where.
    pub bind: String,
    /// Where the server's counters land on the root program when it runs
    /// inside a deployment (`drt start`), as ordinary queue messages on
    /// the same bridge the relay's control plane uses.
    #[serde(default = "default_stun_queue")]
    pub queue: String,
    /// How often to report. A binding server is stateless and has no
    /// events to speak of — only counters — so it reports on a timer
    /// rather than per datagram: a busy server would otherwise spend the
    /// deployment's queue on telemetry about itself.
    #[serde(default = "default_stun_report_ms")]
    pub report_ms: u64,
}

fn default_stun_queue() -> String {
    "stun_in".into()
}
/// Ten seconds: often enough for a health panel, rare enough that the
/// report is never the busiest thing on the queue.
fn default_stun_report_ms() -> u64 {
    10_000
}

/// A websockify-style bridge, as `drt start` runs it: WebSockets accepted
/// on `bind`, each one spliced to the one TCP target `to` names.
///
/// For a browser client whose sockets are WebSockets, an Emscripten build
/// such as FreeRDP's in a page, that needs something on the far end to
/// turn each one into TCP. The target is this block's and never the
/// client's: a page reaches `to` and nothing else, whatever URL or path it
/// opened. Nothing here is a relay; the bridge is a hop the operator runs
/// in front of a service they can already reach.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct BridgeConfig {
    /// Where WebSockets are accepted, `ip:port`: `127.0.0.1:6080` for a
    /// page on the same machine, a public address behind a TLS-terminating
    /// proxy for one that is not. Plain `ws://`; TLS here is not built.
    pub bind: String,
    /// The one target every accepted connection is spliced to: a
    /// `host:port` (`10.0.0.5:3389` in front of an RDP host), or a
    /// `drt://…` peer, called over p2p as `drt p2p --listen-ws` calls it
    /// (needs the `p2p` feature).
    pub to: String,
    /// Where `opened` and `closed`, one each per connection, land on the
    /// root program, as ordinary queue messages on the same bridge the
    /// relay's control plane uses.
    #[serde(default = "default_bridge_queue")]
    pub queue: String,
}

fn default_bridge_queue() -> String {
    "bridge_in".into()
}

/// The TURN relay, as `drt start` and `drt turn` run it: the last rung of
/// the traversal ladder, for the peers `stun` says cannot punch.
///
/// DRT's own, like `stun`, and for the same reason: a fetchpoint whose
/// mapping changes per destination has no direct path, and the relay
/// that carries it should be one the deployment runs rather than a
/// stranger's. Credentials are coturn's `use-auth-secret` scheme byte
/// for byte -- `<expiry>:<principal>`, and a password that is the
/// HMAC-SHA1 of that under a shared secret -- which is what
/// `crypto/turn_credential` mints under `connectors.crypto.turn`. The
/// same secret in both blocks is the whole deployment, and a credential
/// minted here verifies against coturn too, so either can stand behind
/// the same `--ice` answer (issue #12).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct TurnConfig {
    /// e.g. `0.0.0.0:3478`, or a bare host paired with `port`. Faces the
    /// world, as `stun` does, so there is no loopback default: the config
    /// says where.
    pub bind: String,
    /// The address peers are told to send relayed traffic to -- on a host
    /// behind a NAT, its public address, which is not the bound one.
    /// Defaults to `bind`'s address when that names a specific one, and
    /// must be given when `bind` is a wildcard: a relay handing out an
    /// address nobody can reach fails after authentication, which is the
    /// worst place to fail.
    #[serde(default)]
    pub relay_address: String,
    /// The local address the relay sockets themselves bind to.
    #[serde(default = "default_turn_relay_bind")]
    pub relay_bind: String,
    /// The authentication realm, echoed to clients.
    #[serde(default = "default_turn_realm")]
    pub realm: String,
    /// The shared secret: a string, or `{"env": ..}`, `{"file": ..}` or
    /// `{"prompt": ..}` ([`Secret`]). Required: none is an open relay,
    /// which refuses to bind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<Secret>,
    /// Deprecated: `"key": {"file": ..}`. Read for one release with a
    /// warning, and before `key_env` and `key` when more than one is set,
    /// as it always was ([`TurnConfig::key_source`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_file: Option<PathBuf>,
    /// Deprecated: `"key": {"env": ..}`. Read as `key_file` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_env: Option<String>,
    /// Hard cap on simultaneous allocations. Past it a request is refused
    /// and counted, never queued: a relay is a buffering machine, and this
    /// is its bound.
    #[serde(default = "default_turn_max_allocations")]
    pub max_allocations: usize,
    /// Where the server's reports land on the root program inside
    /// `drt start`: a counter snapshot on the timer below, and one
    /// `turn_closed` per allocation as it closes, with the principal and
    /// the bytes it relayed -- the message a meter reads.
    #[serde(default = "default_turn_queue")]
    pub queue: String,
    /// How often the counters are reported. Closes are reported as they
    /// happen whatever this says, because a short allocation that opened
    /// and closed between two snapshots would otherwise take its byte
    /// count with it.
    #[serde(default = "default_turn_report_ms")]
    pub report_ms: u64,
}

fn default_turn_relay_bind() -> String {
    "0.0.0.0".into()
}
fn default_turn_realm() -> String {
    "drt".into()
}
/// ego-transport's own default, and coturn-scale for one box.
fn default_turn_max_allocations() -> usize {
    256
}
fn default_turn_queue() -> String {
    "turn_in".into()
}
fn default_turn_report_ms() -> u64 {
    10_000
}

/// A WireGuard peer, as the `wireguard` block names it.
///
/// The fields are `wg-quick`'s, deliberately: an operator who has written a
/// `[Peer]` stanza should be able to write this without learning anything,
/// and a key pasted from one should work in the other. Keys are base64, the
/// tool's own encoding, not hex.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WireguardPeer {
    /// The peer's public key, base64. Its identity: there is no other name
    /// for a peer in this protocol.
    pub public_key: String,
    /// What may be routed to and accepted from this peer, as CIDR. Both
    /// directions at once, which is WireGuard's cryptokey routing: a packet
    /// arriving from this peer with a source outside these networks is
    /// dropped, not merely unroutable.
    #[serde(default)]
    pub allowed_ips: Vec<String>,
    /// Where to send to, before the peer has been heard from. Optional
    /// because a punched peer has no endpoint until the rendezvous supplies
    /// one, which is what the `endpoint` command on the reply queue is for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    /// Seconds between keepalives, or none. This is the field a punched
    /// hole depends on: a NAT mapping with no traffic through it closes in
    /// tens of seconds, and 25 is the interval the tooling settled on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keepalive: Option<u16>,
    /// An optional symmetric key mixed into the handshake, base64, from an
    /// environment variable. Post-quantum belt and braces, and per peer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preshared_key_env: Option<String>,
}

/// Which stack terminates the tunnel's IP side.
///
/// `kernel`: an interface this process creates, which needs
/// `CAP_NET_ADMIN` (root on macOS, `wintun.dll` on Windows) and is reached
/// by address like any other. `userspace`: a TCP/IP stack inside this
/// process, needing no privilege at all and reached only through
/// [`WireguardConfig::forward`] and [`WireguardConfig::expose`]. Explicit
/// and never inferred from a missing privilege, by this repository's rule
/// that a config which did not ask is not steered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum WireguardMode {
    #[default]
    Kernel,
    Userspace,
}

impl WireguardMode {
    /// The name as the config spells it.
    pub fn as_str(self) -> &'static str {
        match self {
            WireguardMode::Kernel => "kernel",
            WireguardMode::Userspace => "userspace",
        }
    }

    /// The config's spelling, or `None` for anything else -- the `.host.lua`
    /// loader's half of the same two names serde reads from JSON.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "kernel" => Some(WireguardMode::Kernel),
            "userspace" => Some(WireguardMode::Userspace),
            _ => None,
        }
    }
}

/// A local port that reaches an address inside the tunnel, in
/// `mode = "userspace"`: `ssh -p 2222 127.0.0.1` with nothing configured on
/// the client. The caller half; `tunnel`'s `bind` is the same shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WireguardForward {
    /// The local `ip:port` to listen on. Port `0` takes an ephemeral one,
    /// and the `wireguard_forward` report is how a program learns which.
    pub bind: String,
    /// The `ip:port` inside the tunnel that each accepted connection dials,
    /// from the stack's own address. An address, not a name: there is no
    /// resolver inside a tunnel.
    pub to: String,
}

/// An address inside the tunnel that reaches a local port, in
/// `mode = "userspace"`: what a peer dials to reach this machine's sshd.
/// The device half; without it nothing listens inside a userspace stack,
/// where in kernel mode the kernel would deliver to the box's own sshd.
/// `tunnel --park --to`'s shape: dialed lazily, on the first connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WireguardExpose {
    /// The `ip:port` a peer dials. The address is the block's own
    /// `address`, because the stack answers on that and nothing else.
    pub tunnel: String,
    /// The local `host:port` each inbound connection is dialed to,
    /// `127.0.0.1:22` in front of an sshd.
    pub to: String,
}

/// The WireGuard peer this deployment is, as `drt start` and `drt wg` run
/// it.
///
/// DRT's own, like `relay`, `stun` and `turn`, and the rung above all
/// three: `netcheck` says whether a direct path can exist, `stun` measures
/// the mapping that decides it, `turn` carries what cannot be punched --
/// and this is what runs *over* the path once there is one. In the process,
/// on gotatun, so a deployment that has a fetchpoint's address gets an
/// encrypted link to it without a kernel module, `wg-quick`, or root on
/// anything but the interface.
///
/// The connection to hole punching is the whole point of the block's shape:
/// `listen_port` is the port `netcheck --udp-port` measures, peers may
/// start with no endpoint at all, and the endpoint is settable at runtime
/// over `reply_queue`. So the rendezvous a program already runs over the
/// relay -- trade the two measured endpoints, tell both sides -- completes
/// here without a second daemon holding the socket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WireguardConfig {
    /// The UDP port to listen on. **Required, and never zero**: gotatun
    /// reports the port it was *configured* with rather than the one it
    /// bound, so an ephemeral port could not be read back and named to a
    /// peer; and a NAT mapping is measured per port, so a peer that wants
    /// to be punched to must own a stable one. 51820 is the convention.
    #[serde(default = "default_wireguard_port")]
    pub listen_port: u16,
    /// The address to put on the interface, as CIDR -- `10.9.0.1/24`.
    /// Without one the interface comes up with no address and nothing can
    /// use it, which is the `ip addr add` this block exists to avoid.
    ///
    /// One address, because that is what the tun layer takes; a second
    /// (an IPv6 address beside an IPv4 one, say) is still `ip addr add`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// The interface MTU. 1420 by default, not 1500: WireGuard's own
    /// overhead is 60 bytes over IPv4 and 80 over IPv6, and an interface
    /// left at the ethernet default fragments every full-size packet.
    #[serde(default = "default_wireguard_mtu")]
    pub mtu: u16,
    /// Whether this device may be asked, at run time, to send through a
    /// TURN allocation — the fallback for a NAT `stun` says cannot be
    /// punched.
    ///
    /// Off by default, and the cost of turning it on is a real one: a
    /// device that may relay gives up gotatun's batched `recvmmsg` read,
    /// because a batch parked on the direct socket would starve the relayed
    /// path. A device that will never relay should not pay for the option.
    ///
    /// No credential here: `crypto/turn_credential` mints one under a
    /// secret the guest cannot read, and the program hands it over on
    /// [`WireguardConfig::reply_queue`] when the mapping comes back
    /// `punchable: false`. So the decision is the program's, and the
    /// `wireguard` block never holds a TURN secret.
    #[serde(default)]
    pub turn_fallback: bool,
    /// STUN servers to measure this device's own mapping with, **on
    /// `listen_port`, immediately before the device binds it**.
    ///
    /// This is the one piece that makes a punch measurable rather than
    /// hoped for. `netcheck --udp-port` cannot do it once a deployment is
    /// running -- the device already holds the port, so the measurement
    /// would refuse to bind, and measuring a *different* port measures a
    /// different mapping. Measuring here, microseconds before the same
    /// local port is bound for real, is as close as a userspace program
    /// gets to asking about the socket it is going to use.
    ///
    /// Two servers minimum on separate addresses, because one server can
    /// report an address and only two can say whether it *changed* --
    /// which is the fact that decides whether a punch can work at all.
    /// Empty means do not measure.
    #[serde(default)]
    pub stun: Vec<String>,
    /// The tunnel interface to create: `drt0`, `wg0`, `utun` on macOS.
    /// Creating one needs privilege (CAP_NET_ADMIN on Linux, root on macOS,
    /// wintun.dll on Windows), and that is the whole privilege this needs:
    /// no module, no `wg` tools, no `wg-quick`. Not read in
    /// `mode = "userspace"`, which creates nothing.
    #[serde(default = "default_wireguard_interface")]
    pub interface: String,
    /// Kernel interface or in-process stack. `kernel` unless the config
    /// says otherwise; see [`WireguardMode`].
    #[serde(default)]
    pub mode: WireguardMode,
    /// `mode = "userspace"` only: local ports that reach into the tunnel.
    /// In kernel mode the interface is reached by address and a forward
    /// here is refused, since it is a config that believes it is in the
    /// other mode.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forward: Vec<WireguardForward>,
    /// `mode = "userspace"` only: addresses inside the tunnel that reach
    /// local ports. A userspace stack with neither this nor `forward` is
    /// refused: a device nothing can reach terminates traffic nobody can
    /// hand it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expose: Vec<WireguardExpose>,
    /// This peer's private key, base64: a string, or `{"env": ..}`,
    /// `{"file": ..}` or `{"prompt": ..}` ([`Secret`]). Required, since a
    /// device without a key has no identity and can complete no handshake.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private_key: Option<Secret>,
    /// Deprecated: `"private_key": {"file": ..}`. Read for one release with
    /// a warning, and before `private_key_env` and `private_key` when more
    /// than one is set, as it always was
    /// ([`WireguardConfig::private_key_source`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private_key_file: Option<PathBuf>,
    /// Deprecated: `"private_key": {"env": ..}`. Read as `private_key_file`
    /// is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private_key_env: Option<String>,
    /// The peers. May be empty: a deployment that learns its peers at
    /// runtime adds them over `reply_queue`.
    #[serde(default)]
    pub peers: Vec<WireguardPeer>,
    /// Where the device's reports land on the root program inside
    /// `drt start`: a peer snapshot on the timer below, and an endpoint
    /// change as it happens.
    #[serde(default = "default_wireguard_queue")]
    pub queue: String,
    /// Where the device reads commands, which is what makes a punch
    /// possible from inside a program: `endpoint` to point a peer at an
    /// address the rendezvous just learned, `keepalive` to hold the hole
    /// open. **Empty means the device takes no commands**, and that is the
    /// default: a config that does not ask to be steered is not steerable.
    #[serde(default)]
    pub reply_queue: String,
    /// How often the peer snapshot is reported. An endpoint change is
    /// reported as it happens whatever this says: a peer that roamed
    /// between two snapshots is the event a punch is waiting for.
    #[serde(default = "default_wireguard_report_ms")]
    pub report_ms: u64,
}

fn default_wireguard_interface() -> String {
    "drt0".into()
}
fn default_wireguard_port() -> u16 {
    51820
}
fn default_wireguard_mtu() -> u16 {
    1420
}
fn default_wireguard_queue() -> String {
    "wg_in".into()
}
fn default_wireguard_report_ms() -> u64 {
    10_000
}

fn default_relay_queue() -> String {
    "relay_in".into()
}
fn default_admit_timeout_ms() -> u64 {
    2000
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct RelayLabel {
    /// Presented by the device parking a leg (`/park/<label>?k=…`).
    #[serde(default)]
    pub park_key: String,
    /// Presented by the caller claiming one (`/s/<label>?k=…`). Distinct
    /// from `park_key` on purpose: the device's key is long-lived on a
    /// laptop, the caller's is the one handed to whoever is connecting.
    #[serde(default)]
    pub caller_key: String,
}

/// `drt tunnel`, from a file: `drt --config device.json tunnel`.
///
/// One key per flag the verb takes, and the mode is told by which keys are
/// present, exactly as the flags tell it: `park` with `to` is the device
/// side of the relay, `claim` with `bind` is a local port that claims one
/// leg per connection, `claim` alone is the stdio bridge (OpenSSH's
/// `ProxyCommand` shape), and `listen` with `to` is a WebSocket acceptor
/// in front of any sshd. Two of those in one block is a refusal by name,
/// as is a key that belongs to another mode.
///
/// Why a file at all: the `?k=` in a park or claim URL is a credential.
/// On a command line it is in `ps`, in shell history, and in every "run
/// this" someone pastes; in a 0600 file it is in none of them. The rest is
/// that a device's tunnel becomes one file a setup script writes and a
/// unit runs, which is the shape everything else on a box already has.
///
/// Flags merge over the file **per key**: a flag naming a key the file
/// also names replaces it, and a flag naming a different mode than the
/// file is the same conflict two flags would be. Nothing here changes
/// when the tunnel later takes a direct path: the same two files, and
/// whether a session went direct or through the relay is DRT's to know.
///
/// `claim`, because that is what the relay calls the act (`Parked::Claimed`,
/// "claim first, splice second") and the positional flag has no name of
/// its own. `bind`, as every other block spells the local address it
/// listens on. `park`, `to` and `listen` as the flags are.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct TunnelConfig {
    /// The `ws://` or `wss://` URL the caller half dials: the relay's
    /// `/s/<label>?k=…`, or a gate straight in front of a `listen`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim: Option<String>,
    /// With `claim`: serve this local address instead of stdio, one fresh
    /// leg per accepted connection. `127.0.0.1:2222`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bind: Option<String>,
    /// The device side of the relay: hold a parked leg at this `/park/`
    /// URL and dial `to` lazily when a caller claims it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub park: Option<String>,
    /// The other half: accept WebSocket connections here and bridge each
    /// to `to`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listen: Option<String>,
    /// Where `park` and `listen` deliver: a `host:port` this process can
    /// dial, `127.0.0.1:22` in front of an sshd.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// PEM files to trust beside the public roots, never instead of them --
    /// spelled as `connectors.rest`'s `extra_roots` is, for its reason. An
    /// internal CA in front of the gate, typically.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_roots: Vec<PathBuf>,
    /// Headers for the handshake of every leg this tunnel dials, by name:
    /// a credential the far end reads instead of the URL's `?k=`, typically
    /// `{"Authorization": "Bearer …"}`, so the URL carries no secret into
    /// the request line every proxy and access log records. `--header`
    /// is the same one flag at a time, and a flag naming a header this
    /// map also names replaces it. Sent on a dial only: a `listen` accepts,
    /// and naming headers beside one is refused.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
}

/// `drt p2p`, from a file: `commands.p2p` in `drt --config mypc.json p2p`
/// (`doc/P2P.md` §8).
///
/// Every flag of the verb is a key here under the flag's name (`-p` is
/// `ports`, `-P` is `forward_ports`, `-A` is `all_ports`, `--H` is the
/// `headers` map), so a credential -- a signalling token in `headers`, a
/// caller token -- lives in a 0600 file, an environment variable, a
/// credential file or a prompt, and not in `ps` or a paste. Which
/// role this is (call, park, listen, match) is told by which keys are
/// present, exactly as the flags tell it, and two roles in one block are
/// refused by name. Flags merge over the file per key: a flag naming a key
/// the file also names replaces it, and a flag naming a different role than
/// the file is the conflict two flags would be.
///
/// One key has no flag: `identity_file`, the ICE credentials and DTLS
/// certificate a listening or parked peer keeps so its record and
/// fingerprint survive a restart (`~/.drt/p2p/identity.json` when absent).
/// `authorized_keys` is also the `--authorized-keys` flag.
///
/// The same block at the top level (`"p2p": {..}`) is read for one release
/// with a warning, and so is `tunnel`, each of its keys mapped to its
/// replacement here with a warning naming both.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct P2pConfig {
    /// The positional: the peer to call (`doc/P2P.md` §3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer: Option<String>,
    /// `-p`, repeatable: `<local>:<remote>`, `:<remote>`, or `<local>`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<String>,
    /// `--relay`: a peer that carries the session, by request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<String>,
    /// `--fallback`: `relay`, tried only when no direct path exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<String>,
    /// `--park`: the signalling server to answer calls at, by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub park: Option<String>,
    /// `--listen`: the UDP port to serve on, with a fixed record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listen: Option<u16>,
    /// `--listen-ws`: the TCP port to accept plain WebSockets on, each
    /// spliced to the one `forward` (`host:port` or `drt://…`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listen_ws: Option<u16>,
    /// `--match`: the TCP port to be a signalling server on.
    #[serde(default, rename = "match", skip_serializing_if = "Option::is_none")]
    pub match_port: Option<u16>,
    /// `--host`: an address to bind, `0.0.0.0`, or a CIDR to admit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// `--accept`, repeatable: the caller ranges a parked peer admits.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accept: Vec<String>,
    /// `--pair`: whom the signalling server may tell a parked peer to call
    /// (`doc/DRT-Signalling.md` §6.2): `*` for any name at the server it is
    /// parked at, or `drt://<server>/v1/<glob>`. Absent, no one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pair: Option<String>,
    /// `--cloudflare`: with `park`, answer a caller's request for a
    /// Cloudflare quick tunnel to the forward (the `cloudflare` plugin);
    /// with `peer`, ask for one. Absent, false: no tunnel is offered or
    /// asked for.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cloudflare: bool,
    /// `--forward`, repeatable: what a serving peer serves (`doc/P2P.md`
    /// §5). A list of `host:port` or `scheme://host:port` targets, of which
    /// a caller names one (`-p <local>:<host:port>`, a page's `to=`); one
    /// entry is today's single forward, and a string is that one entry.
    /// `[""]` is a bare `--forward`: a relay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forward: Option<ForwardTargets>,
    /// `-A`: every port of a one-entry `forward` that names a host only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub all_ports: bool,
    /// `-P`: ports of a one-entry `forward` that names a host only,
    /// `80,8080:8090,31200`. For ranges; a few single ports read better as
    /// `forward` entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forward_ports: Option<String>,
    /// `--signal`: a listening peer's own signalling port; 0 for one the
    /// system chooses, as the bare flag does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<u16>,
    /// `--stun`, repeatable: `host:port` servers asked for a public address.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stun: Vec<String>,
    /// `--fingerprint`: the answerer's DTLS fingerprint, `SHA256:…`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    /// `--H`, by name: HTTP headers for the signalling side. `auth` is
    /// shorthand for `Authorization: Bearer <value>`. Each value is a
    /// [`Secret`]: a string, or where to read it (`{"env": ..}`,
    /// `{"file": ..}`, `{"prompt": "hidden"}`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, Secret>,
    /// `--token-file`: a `park`'s token for the signalling server, read
    /// again before every request, so a replaced file (a renewed JWT)
    /// takes over without letting the name go.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_file: Option<PathBuf>,
    /// `--capacity`: names a `match` server holds at once; a topics file
    /// naming `capacity` replaces it, and changes it while the server runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capacity: Option<usize>,
    /// `--topics`: a `match` server's topics file, each topic with its
    /// tokens and their roles (`doc/P2P.md` §2.4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topics: Option<PathBuf>,
    /// `--kv`: the directory a `match` server keeps its kv database in
    /// (`doc/DRT-Signalling.md` §10). Absent, the server keeps no kv.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kv: Option<PathBuf>,
    /// `--status-token-file`: the token a `match` server's status
    /// (`GET /v1/status`, `doc/DRT-Signalling.md` §11) takes, as a
    /// [`Secret`]. Absent, the server serves no status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_token: Option<Secret>,
    /// `--extra-root`: PEM files trusted beside the public roots.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_roots: Vec<PathBuf>,
    /// `--authorized-keys`: the REPL default's key file, in place of the
    /// running user's `~/.ssh/authorized_keys`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authorized_keys: Option<PathBuf>,
    /// The ICE credentials and DTLS certificate a serving peer keeps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_file: Option<PathBuf>,
}

/// `p2p.forward`: one target as a string, or a list of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum ForwardTargets {
    /// One target, as `--forward` takes it.
    One(String),
    /// Several, each one `host:port` or `scheme://host:port`.
    List(Vec<String>),
}

impl ForwardTargets {
    /// The entries, a string being a list of one.
    pub fn entries(&self) -> Vec<String> {
        match self {
            ForwardTargets::One(one) => vec![one.clone()],
            ForwardTargets::List(list) => list.clone(),
        }
    }
}

/// `default`: values every command block starts from (`doc/P2P.md` §8).
///
/// The order is `default`, then the command's block under `commands`, then
/// the command line, each replacing the one before per key: a command block
/// that names `stun` replaces the default list rather than adding to it, as
/// a flag replaces the block's. Only keys more than one command reads
/// belong here, and a key this block does not know is refused, as
/// everywhere else, so a default never silently fails to apply.
///
/// Read by the commands under `commands` only. The deployment blocks a
/// `drt start` runs (`webrtc`, `wireguard`, `netcheck`) keep their own
/// lists, because an empty list there means "do not measure".
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct DefaultConfig {
    /// `host:port` STUN servers, for a command block that names none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stun: Vec<String>,
    /// PEM files trusted beside the public roots, for a command block that
    /// names none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_roots: Vec<PathBuf>,
}

impl DefaultConfig {
    fn is_empty(&self) -> bool {
        *self == DefaultConfig::default()
    }
}

/// `commands`: one block per verb, keyed by the verb's name, holding the
/// verb's flags as keys (`doc/P2P.md` §8).
///
/// Only `p2p` today. The blocks `drt start` runs as part of a deployment
/// (`relay`, `stun`, `turn`, `wireguard`, `webrtc`, `netcheck`) stay at the
/// top level: they describe a service, not one invocation. A verb not named
/// here is refused, as an unknown key is anywhere.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CommandsConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p2p: Option<P2pConfig>,
}

impl CommandsConfig {
    fn is_empty(&self) -> bool {
        *self == CommandsConfig::default()
    }
}

/// Process identity. The host key doubles as the node identity and the
/// snapshot stamp source (SPEC.md §§8–9).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Identity {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_key_path: Option<PathBuf>,
}

/// Authorized keys → capability grant sets: an SSH principal is an attenuated
/// node in the provenance tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct SshPrincipal {
    /// The public key, OpenSSH one-line format.
    pub key: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub caps: Vec<Grant>,
}

/// The root object the process merges file + flags + env into. The root
/// *instance* config is embedded flat — the same shape at depth zero — and
/// the process-level rest is what only the OS process can own: connector
/// wiring, listeners, identity, principals.
/// `netcheck`: the NAT diagnostic, inside a deployment.
///
/// The verb's flags as keys, plus the two every other reporting block here has.
/// A diagnostic a program can read is worth more than one a human reads once: a
/// rendezvous program deciding whether to offer a direct path or a relay is
/// asking exactly the question `netcheck` answers, and asking it from inside the
/// deployment means asking it about the deployment's own network rather than
/// about whatever shell ran the verb.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct NetcheckConfig {
    /// STUN servers, `host:port`. The decisive measurement is the UDP mapping,
    /// so two of these answer more than any number of anything else.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stun: Vec<String>,
    /// Reflect edges. An edge supplies what to measure against -- its own STUN
    /// list and vantages -- so one of these often replaces every other key.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reflect: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reflect_at: Vec<String>,
    /// Ports an inbound probe should try. Needs a `reflect` edge to derive the
    /// probe host from.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub port: Vec<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_at: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pin_source_port: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub udp_port: Option<u16>,
    /// Where the verdict lands, on the root program's queues.
    #[serde(default = "default_netcheck_queue")]
    pub queue: String,
    /// How often to measure again, in milliseconds. `0` is once, at start,
    /// which is what a deployment deciding its own topology wants; a number is
    /// for one that expects the network to move under it.
    #[serde(default)]
    pub report_ms: u64,
}

fn default_netcheck_queue() -> String {
    "netcheck".to_string()
}

/// The WebRTC host inside `drt start` (`doc/BrowserAccess.md` §8): a
/// browser reaches this process directly over a data channel, and the host
/// carries Wisp v1 streams to the targets `scope` names and to nothing else.
///
/// The block never learns how the two sides found each other. It reports
/// its own presence record on `queue` and takes a browser's on
/// `reply_queue`; the program does the signaling, as it does WireGuard's
/// rendezvous. `webrtc` and every event name are placeholders until the
/// owner names the feature (`doc/Plan-0.8.0.md` §6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct WebrtcConfig {
    /// The session socket. A wildcard is advertised as the address this box
    /// routes from; name an address on a box with several.
    #[serde(default = "default_webrtc_bind")]
    pub bind: String,
    /// The host's ICE credentials and DTLS certificate, kept so its record
    /// survives a restart. Created `0600` when missing; a file that exists
    /// and does not parse is refused, never replaced.
    pub identity_file: PathBuf,
    /// `host:port` STUN servers, asked from the session socket itself: a
    /// mapping only means something for the socket it was measured on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stun: Vec<String>,
    /// Seconds between STUN refreshes once a server has answered. Each one
    /// keeps the socket's NAT mapping alive between sessions and re-reports
    /// the record if the mapping moved; home routers drop an idle UDP
    /// mapping after 30 to 120 s.
    #[serde(default = "default_webrtc_stun_refresh_s")]
    pub stun_refresh_s: u64,
    /// Whether the record carries the host candidate, which is this box's
    /// LAN address, to everyone in the room. Off, two machines on one LAN
    /// meet through the router's public address, which works only where the
    /// router hairpins.
    #[serde(default = "default_true")]
    pub publish_host_candidates: bool,
    /// The label `hello` carries.
    #[serde(default)]
    pub service: String,
    /// Where a browser starts: one of `scope`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    /// `scheme://host[:port]` entries, and nothing a browser can reach
    /// besides. Empty is allowed and reaches nothing.
    #[serde(default)]
    pub scope: Vec<String>,
    /// Named services (`doc/BrowserAccess.md` §10.3): a name a peer can
    /// open a stream to, each an alias of one entry in `scope`, so
    /// `{"ssh": "ssh://127.0.0.1:22"}` lets a caller say `ssh` and reach
    /// exactly what that entry does.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub services: BTreeMap<String, String>,
    #[serde(default = "default_webrtc_max_sessions")]
    pub max_sessions: usize,
    #[serde(default = "default_webrtc_max_streams")]
    pub max_streams_per_session: usize,
    #[serde(default = "default_webrtc_idle_s")]
    pub idle_stream_timeout_s: u64,
    #[serde(default = "default_webrtc_connect_s")]
    pub connect_timeout_s: u64,
    /// Direct mode (`doc/BrowserAccess.md` §3.4): a caller holding this
    /// host's record makes a session with no signaling at all, by choosing
    /// its own ICE credentials. The record is then the whole grant, so a
    /// host that turns this on hands its record only to whoever may reach
    /// its scope. Signaled sessions work beside it either way.
    #[serde(default)]
    pub direct: bool,
    /// Whether `hello` shows the scope's entries and `default`. On by
    /// default for this block, as every v1 client was written against:
    /// a browser names its target by address, and the entries are what it
    /// may name. Off, `hello` sends `scope` empty and names the services
    /// only, which is `drt p2p`'s posture: the addresses behind a forward
    /// are this side's policy and, for a forward into a private network,
    /// a map of it for anyone admitted (`doc/P2P.md` §7.2).
    #[serde(default = "default_true")]
    pub hello_scope: bool,
    /// Reports: `webrtc_record`, `webrtc_session`, `webrtc_stream`.
    #[serde(default = "default_webrtc_queue")]
    pub queue: String,
    /// Commands: `{command = "open", peer, rtc}` answers a browser's record;
    /// `{command = "call", peer, rtc}` calls an answerer's, for a deployment
    /// its signalling told to call (`doc/DRT-Signalling.md` §6.2);
    /// `{command = "close", peer}`.
    #[serde(default = "default_webrtc_reply_queue")]
    pub reply_queue: String,
}

fn default_webrtc_bind() -> String {
    "0.0.0.0:0".to_string()
}
fn default_true() -> bool {
    true
}
fn default_webrtc_max_sessions() -> usize {
    12
}
fn default_webrtc_max_streams() -> usize {
    64
}
fn default_webrtc_idle_s() -> u64 {
    300
}
fn default_webrtc_stun_refresh_s() -> u64 {
    25
}
fn default_webrtc_connect_s() -> u64 {
    10
}
fn default_webrtc_queue() -> String {
    "webrtc".to_string()
}
fn default_webrtc_reply_queue() -> String {
    "webrtc_cmd".to_string()
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct RootConfig {
    #[serde(flatten)]
    pub root: InstanceConfig,
    /// Values every block under `commands` starts from.
    #[serde(
        default,
        rename = "default",
        skip_serializing_if = "DefaultConfig::is_empty"
    )]
    pub defaults: DefaultConfig,
    /// One block per verb, keyed by the verb.
    #[serde(default, skip_serializing_if = "CommandsConfig::is_empty")]
    pub commands: CommandsConfig,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub connectors: BTreeMap<String, ConnectorWiring>,
    /// Plugin families, by the family name a guest calls. Separate from
    /// `connectors` because a plugin is a program this build has never
    /// seen and a connector is a backing it carries, and because a reader
    /// of a config should be able to see at a glance which calls leave
    /// this process.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub plugins: BTreeMap<String, PluginWiring>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub listeners: Vec<Listener>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub residency: Option<Residency>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<RelayConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stun: Option<StunConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bridge: Option<BridgeConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<TurnConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wireguard: Option<WireguardConfig>,
    /// Deprecated: `commands.p2p`, which this is read as for one release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tunnel: Option<TunnelConfig>,
    /// Deprecated: `commands.p2p`, which this is read as for one release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub p2p: Option<P2pConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub netcheck: Option<NetcheckConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webrtc: Option<WebrtcConfig>,
    #[serde(default, skip_serializing_if = "Identity::is_default")]
    pub identity: Identity,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub principals: Vec<SshPrincipal>,
    /// Where this profile's source lives, relative to the root. Local
    /// authoring; `init/` is delivered content and `live/` is what runs.
    ///
    /// On `RootConfig` and **not** on [`InstanceConfig`], with `entry` and
    /// `args`, because §5's keystone is one config shape at every depth and a
    /// spawn request carries source rather than a path. Resolution turns
    /// `dlua_dir` + `entry` into the [`Program::Source`] the root instance
    /// loads; `program` stays the instance-level field it always was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dlua_dir: Option<String>,
    /// The root program: a file under `dlua_dir`, or `stdlib:<name>`. What
    /// the C host's config calls `supervisor`.
    ///
    /// **One file of a directory.** `dlua_dir` is a directory and this names
    /// a file in it; the loader may resolve the file's siblings from the same
    /// directory, which is what `require` reaches (`doc/Modules.md`). The
    /// `stdlib:` spelling is why `stdlib` is not a module name: a stdlib
    /// program is reached here and never by `require`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<resolve::Entry>,
    /// Defaults for the entry, and the declaration of this profile's own
    /// command line: the default's type is what parses an override
    /// ([`resolve::merge_args`]). This is what makes a downloaded,
    /// pre-populated profile a one-command setup with no second schema
    /// shipped beside it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub args: BTreeMap<String, resolve::ArgValue>,
}

impl Identity {
    fn is_default(&self) -> bool {
        *self == Identity::default()
    }
}

impl RootConfig {
    /// One line per deprecated spelling this config uses, naming the
    /// spelling that replaces it. The loader prints them; each still reads
    /// as it did, for one release.
    pub fn deprecations(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.p2p.is_some() {
            out.push("`p2p` at the top level is `commands.p2p` now".to_string());
        }
        if let Some(turn) = &self.turn {
            if turn.key_file.is_some() {
                out.push("`turn.key_file` is `turn.key` as {\"file\": ..} now".to_string());
            }
            if turn.key_env.is_some() {
                out.push("`turn.key_env` is `turn.key` as {\"env\": ..} now".to_string());
            }
        }
        if let Some(wg) = &self.wireguard {
            if wg.private_key_file.is_some() {
                out.push(
                    "`wireguard.private_key_file` is `wireguard.private_key` as {\"file\": ..} now"
                        .to_string(),
                );
            }
            if wg.private_key_env.is_some() {
                out.push(
                    "`wireguard.private_key_env` is `wireguard.private_key` as {\"env\": ..} now"
                        .to_string(),
                );
            }
        }
        out
    }
}

impl TurnConfig {
    /// The shared secret's one source: `key_file`, then `key_env`, then
    /// `key`, the order the three knobs always resolved in.
    pub fn key_source(&self) -> Option<Secret> {
        if let Some(path) = &self.key_file {
            return Some(Secret::From(secret::Source::File(path.clone())));
        }
        if let Some(var) = &self.key_env {
            return Some(Secret::From(secret::Source::Env(var.clone())));
        }
        self.key.clone()
    }
}

impl WireguardConfig {
    /// The private key's one source, in the order [`TurnConfig::key_source`]
    /// gives for the same reason.
    pub fn private_key_source(&self) -> Option<Secret> {
        if let Some(path) = &self.private_key_file {
            return Some(Secret::From(secret::Source::File(path.clone())));
        }
        if let Some(var) = &self.private_key_env {
            return Some(Secret::From(secret::Source::Env(var.clone())));
        }
        self.private_key.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use drt_caps::Grant;

    fn cfg(caps: Vec<Grant>, budget: Budget) -> InstanceConfig {
        InstanceConfig {
            program: None,
            caps,
            budget,
            numeric: Numeric::default(),
        }
    }

    #[test]
    fn host_config_and_spawn_request_are_one_shape() {
        // The root's instance config round-trips as msgpack and re-reads as a
        // spawn request unchanged: literally the same serde object.
        let root = RootConfig {
            root: cfg(
                vec![Grant::grant("host:fs/*")],
                Budget {
                    instructions: Some(1_000_000),
                    memory_kb: Some(4096),
                },
            ),
            ..RootConfig::default()
        };
        let bytes = rmp_serde::to_vec_named(&root.root).unwrap();
        let spawn: InstanceConfig = rmp_serde::from_slice(&bytes).unwrap();
        assert_eq!(spawn, root.root);
    }

    #[test]
    fn attenuation_checks_caps_and_budget_together() {
        let parent = cfg(
            vec![Grant::grant("host:fs/*")],
            Budget {
                instructions: Some(1000),
                memory_kb: None,
            },
        );
        let ok = cfg(
            vec![Grant::grant("host:fs/read")],
            Budget {
                instructions: Some(500),
                memory_kb: Some(64),
            },
        );
        assert_eq!(ok.check_attenuation(&parent), Ok(()));

        let wide_caps = cfg(vec![Grant::grant("host:exec")], Budget::default());
        assert!(matches!(
            wide_caps.check_attenuation(&parent),
            Err(ConfigError::Caps(_))
        ));

        let wide_budget = cfg(
            vec![Grant::grant("host:fs/read")],
            Budget {
                instructions: Some(2000),
                memory_kb: None,
            },
        );
        assert_eq!(
            wide_budget.check_attenuation(&parent),
            Err(ConfigError::BudgetExceedsParent)
        );

        // An unstated child bound inherits the parent's ceiling: it fits, and
        // resolution pins it to the number enforcement will use.
        let unstated = cfg(vec![], Budget::default());
        assert_eq!(unstated.check_attenuation(&parent), Ok(()));
        assert_eq!(
            unstated
                .budget
                .resolved_against(&parent.budget)
                .instructions,
            Some(1000)
        );
    }

    /// Numeric bounds attenuate like a budget: a child may narrow either,
    /// and may raise neither. Unstated inherits.
    #[test]
    fn numeric_bounds_attenuate_and_the_refusal_names_which_one() {
        let parent = InstanceConfig {
            numeric: Numeric {
                max_elements: Some(1_000_000),
                max_tier: Some(Tier::Reproducible),
            },
            ..cfg(vec![], Budget::default())
        };
        let child = |numeric: Numeric| InstanceConfig {
            numeric,
            ..cfg(vec![], Budget::default())
        };

        // Narrower on both: fine.
        assert_eq!(
            child(Numeric {
                max_elements: Some(1000),
                max_tier: Some(Tier::Exact),
            })
            .check_attenuation(&parent),
            Ok(())
        );

        // More elements than the parent allows.
        assert_eq!(
            child(Numeric {
                max_elements: Some(2_000_000),
                max_tier: None,
            })
            .check_attenuation(&parent),
            Err(ConfigError::NumericElementsExceedParent)
        );

        // A looser tier: `fast` promises less than `reproducible`, so
        // asking for it is asking to be allowed results the parent would
        // not accept. Named separately from the element bound, because
        // "your numeric block is wrong" is not actionable.
        assert_eq!(
            child(Numeric {
                max_elements: None,
                max_tier: Some(Tier::Fast),
            })
            .check_attenuation(&parent),
            Err(ConfigError::NumericTierExceedsParent)
        );

        // Unstated inherits, and resolution pins what enforcement runs on
        // -- the half that is easier to miss, because saying nothing needs
        // no intent at all.
        let unstated = child(Numeric::default());
        assert_eq!(unstated.check_attenuation(&parent), Ok(()));
        let resolved = unstated.numeric.resolved_against(&parent.numeric);
        assert_eq!(resolved.max_elements, Some(1_000_000));
        assert_eq!(resolved.max_tier, Some(Tier::Reproducible));

        // A parent that states nothing bounds nothing, so any child fits.
        let open = cfg(vec![], Budget::default());
        assert_eq!(
            child(Numeric {
                max_elements: Some(u64::MAX),
                max_tier: Some(Tier::Fast),
            })
            .check_attenuation(&open),
            Ok(())
        );
    }

    /// `max_elements: Some(0)` is a real configuration, not an absent one:
    /// an instance that may hold arrays and may not compute over them.
    #[test]
    fn a_zero_element_bound_is_a_bound_and_not_an_absence() {
        let parent = InstanceConfig {
            numeric: Numeric {
                max_elements: Some(0),
                max_tier: None,
            },
            ..cfg(vec![], Budget::default())
        };
        let child = InstanceConfig {
            numeric: Numeric {
                max_elements: Some(1),
                max_tier: None,
            },
            ..cfg(vec![], Budget::default())
        };
        assert_eq!(
            child.check_attenuation(&parent),
            Err(ConfigError::NumericElementsExceedParent)
        );
        assert!(!parent.numeric.is_unbounded());
    }

    /// The tier names are the ones the spec and the config use, and they
    /// round-trip through serde and through `parse`.
    #[test]
    fn tier_names_are_the_specs_three() {
        for (tier, name, rank) in [
            (Tier::Exact, "exact", 0u8),
            (Tier::Reproducible, "reproducible", 1),
            (Tier::Fast, "fast", 2),
        ] {
            assert_eq!(tier.name(), name);
            assert_eq!(tier.rank(), rank);
            assert_eq!(Tier::parse(name), Some(tier));
            let bytes = rmp_serde::to_vec_named(&tier).unwrap();
            assert_eq!(rmp_serde::from_slice::<Tier>(&bytes).unwrap(), tier);
        }
        assert_eq!(Tier::parse("quick"), None);
    }

    /// An instance stating no numeric block serializes without one, so a
    /// spawn request from a deployment that does no numeric work is the
    /// same bytes it was before this field existed.
    #[test]
    fn an_unstated_numeric_block_is_absent_from_the_wire() {
        let plain = cfg(vec![], Budget::default());
        let raw: rmpv::Value =
            rmp_serde::from_slice(&rmp_serde::to_vec_named(&plain).unwrap()).unwrap();
        let keys: Vec<&str> = raw
            .as_map()
            .unwrap()
            .iter()
            .filter_map(|(k, _)| k.as_str())
            .collect();
        assert!(!keys.contains(&"numeric"), "got {keys:?}");
    }

    /// `default` and `commands` refuse a key they do not know, as every
    /// block does: a default that silently failed to apply, or a verb's
    /// block that no verb reads, is issue #31 again.
    #[test]
    fn default_and_commands_refuse_an_unknown_key() {
        let read = |json: &str| serde_json::from_str::<RootConfig>(json).map_err(|e| e.to_string());
        assert!(read(r#"{"default":{"stun":["s:1"]},"commands":{"p2p":{}}}"#).is_ok());
        let e = read(r#"{"default":{"stunn":["s:1"]}}"#).unwrap_err();
        assert!(e.contains("stunn"), "{e}");
        let e = read(r#"{"commands":{"p2pp":{}}}"#).unwrap_err();
        assert!(e.contains("p2pp"), "{e}");
    }

    /// Each deprecated spelling is named with its replacement, and still
    /// reads as the one secret it always was, in the order it always was.
    #[test]
    fn deprecated_spellings_are_named_and_still_read() {
        let old: RootConfig = serde_json::from_str(
            r#"{
                "p2p": {},
                "turn": {"bind": "0.0.0.0:3478", "key": "inline", "key_env": "TURN_KEY"},
                "wireguard": {"private_key_file": "/k", "private_key": "inline"}
            }"#,
        )
        .unwrap();
        let warnings = old.deprecations().join("\n");
        for spelled in [
            "`p2p` at the top level is `commands.p2p`",
            "`turn.key_env` is `turn.key`",
            "`wireguard.private_key_file` is `wireguard.private_key`",
        ] {
            assert!(warnings.contains(spelled), "{warnings}");
        }
        assert_eq!(
            old.turn.unwrap().key_source(),
            Some(Secret::From(secret::Source::Env("TURN_KEY".into())))
        );
        assert_eq!(
            old.wireguard.unwrap().private_key_source(),
            Some(Secret::From(secret::Source::File("/k".into())))
        );

        let new: RootConfig = serde_json::from_str(
            r#"{"commands": {"p2p": {}}, "turn": {"bind": "0.0.0.0:3478", "key": {"file": "%d/turn"}}}"#,
        )
        .unwrap();
        assert!(new.deprecations().is_empty());
        assert_eq!(
            new.turn.unwrap().key_source(),
            Some(Secret::From(secret::Source::File("%d/turn".into())))
        );
    }

    #[test]
    fn root_config_defaults_are_empty_not_permissive() {
        let root = RootConfig::default();
        assert!(root.root.caps.is_empty());
        assert!(root.connectors.is_empty());
        // Locked out of the box: an empty config grants nothing.
        let set = drt_caps::CapSet::root(root.root.caps.clone());
        assert!(!set.holds("host:time"));
    }
}
