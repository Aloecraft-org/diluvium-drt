//! `drt netcheck`: what can this network do, and what should you do about it.
//!
//! Implements discofetch's `doc/NETCHECK-SPEC.md`. The design constraint
//! from that spec governs everything here: **the output is a verdict, not a
//! report.** A tool that prints observations makes the user the expert. So
//! every measurement below exists to select one of four verdicts and to
//! justify it, and a measurement that cannot change the verdict is not
//! taken.
//!
//! The verb itself is [`Verb`] and [`verb`], a row of `verbs::VERBS`: the
//! flags, and the function that gathers, decides and prints. The
//! `netcheck` block under `drt start` is [`service`], a row of
//! `services::SERVICES`.
//!
//! ## The split, and why it is the whole file
//!
//! [`Measurements`] is data. [`decide`] is a pure function over it, driven
//! by [`RULES`] — a table, not nested branches. The network lives in
//! [`gather`] and nowhere else.
//!
//! That split is not tidiness. The verdict tree is the part that will be
//! wrong first: real home networks will surprise us, and being wrong here
//! means confidently telling someone to forward a port that will never
//! answer. A table is edited and re-tested; control flow is argued about.
//! It also keeps the eventual move of the tree into `.dlua` (discofetch's
//! `doc/NETCHECK.md` proposes it, so the tree can be corrected without
//! cutting a DRT release) a port rather than a rewrite. We do not build
//! for that move; we decline to build against it.
//!
//! ## The one place this is easy to get wrong
//!
//! **Punchability is a UDP question.** A NAT can be endpoint-independent
//! for TCP and symmetric for UDP, and it is the UDP behaviour that decides
//! whether a hole punch lands. So the UDP mapping — two STUN servers, one
//! socket, via `ego_transport::stun::detect_mapping` — is decisive, and the
//! TCP mapping read from two reflect edges is informational only. A verdict
//! built on the TCP half would be confidently wrong on exactly the networks
//! where this matters most. `tcp_independent_udp_symmetric` in the tests
//! below is that case, and it is real.

use std::fmt;
use std::net::IpAddr;

/// What this network is, and what to do about it. Exactly one is emitted.
///
/// Ordered best-day-first, which is also the order the rule table is
/// searched: the first rule that matches wins, so a more specific verdict
/// must sit above a more general one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// A public address reaches this machine inbound.
    Direct,
    /// A routable v6 address answers and v4 is hopeless. Different advice,
    /// and an increasingly common situation.
    V6Direct,
    /// No inbound, but the UDP mapping is endpoint-independent, so a
    /// rendezvous gets peers a direct path.
    Punchable,
    /// Symmetric mapping or CGNAT. Nothing punches; traffic is relayed.
    Relay,
}

impl Verdict {
    /// The short name, which is also what `--json` emits and what a script
    /// matches on.
    pub fn name(self) -> &'static str {
        match self {
            Verdict::Direct => "direct",
            Verdict::V6Direct => "v6-direct",
            Verdict::Punchable => "punchable",
            Verdict::Relay => "relay",
        }
    }

    /// The sentence of advice. One sentence, in the second person, naming
    /// the next action rather than the network's taxonomy — the person
    /// reading this wants to know what to do.
    pub fn advice(self) -> &'static str {
        match self {
            Verdict::Direct => "point a name at this address and forward the port",
            Verdict::V6Direct => "use the IPv6 address; this network's IPv4 has no inbound path",
            Verdict::Punchable => "use a rendezvous; peers will connect to you directly",
            Verdict::Relay => "use a tunnel",
        }
    }
}

impl fmt::Display for Verdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// How a NAT assigns UDP mappings, as observed across two STUN servers.
///
/// Mirrors `ego_transport::stun::NatMapping` rather than re-using it so
/// that this module — and every fixture in the tests — stays compilable
/// without the `stun` feature. [`gather`] converts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UdpMapping {
    /// No NAT in the path: the socket's own address is what the world sees.
    Open,
    /// One mapping reused for every destination. Punchable.
    Independent,
    /// A fresh mapping per destination ("symmetric"). What a STUN server
    /// reports says nothing about what a peer would see.
    Symmetric,
}

/// The result of asking an edge to connect back to the caller's own
/// observed address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Inbound {
    Connected,
    Refused,
    Timeout,
}

/// One edge's view of the caller: which vantage answered, and the source
/// port it terminated.
///
/// `port` is `Option` on purpose. `x-real-port` may be absent — an edge
/// that has not rolled the header out, or a path that never had one — and
/// the spec is explicit that absence means *not measured*, never zero. A
/// zero here would read as a real port and produce a wrong comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdgeView {
    pub edge: String,
    pub port: Option<u16>,
    /// The destination this view was gathered from, as `addr:port`.
    ///
    /// **This, and not `edge`, is what makes two views a comparison.**
    /// Endpoint-independence is about the destination, and two vantages can
    /// share an edge name: `NETCHECK-SPEC.md` §2 offers "a second listen
    /// port on gate1 for the same reflect path" as the cheap intermediate
    /// before a second box, and both of those answer `edge: "gate1"`.
    /// Keying on the name would refuse that measurement; keying on the
    /// destination takes it.
    pub dest: String,
}

/// Whether any reflect view was gathered from `at`, comparing the parsed
/// address and not the text. `dest` renders a v6 address as `[addr]:port`,
/// and a text prefix test also takes `10.0.0.1` for `10.0.0.12`.
pub fn contacted(views: &[EdgeView], at: IpAddr) -> bool {
    views.iter().any(|v| {
        v.dest
            .parse::<std::net::SocketAddr>()
            .is_ok_and(|dest| dest.ip() == at)
    })
}

/// Everything measured, and nothing derived. `decide` reads only this.
///
/// Every field is optional or explicitly-absent-able because a diagnostic
/// that refuses to answer when one probe fails is a diagnostic nobody runs.
/// The rules below are written to degrade rather than abstain.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Measurements {
    /// The v4 address the edges observed, if any answered.
    pub observed_address: Option<IpAddr>,
    /// A routable v6 address on a local interface — not link-local
    /// (`fe80::/10`), not ULA (`fc00::/7`).
    pub routable_v6: Option<IpAddr>,
    /// UDP mapping across two STUN servers. The decisive measurement.
    pub udp_mapping: Option<UdpMapping>,
    /// The mapped port each STUN server reported, for the evidence block.
    pub udp_ports: Vec<(String, u16)>,
    /// Why the UDP mapping is absent, when it is. Rendered beside "not
    /// measured", because the decisive measurement failing is the one
    /// failure an operator has to be able to act on: servers down, DNS
    /// unresolvable, UDP blocked on the path and "you gave me one server"
    /// are four different problems with four different fixes, and a bare
    /// "not measured" sends the reader to guess between them.
    pub udp_why: Option<String>,
    /// What each reflect edge saw. Informational: the TCP half.
    pub tcp_views: Vec<EdgeView>,
    /// Whether every entry in `tcp_views` was gathered from the **same
    /// local source port**. Without that, comparing their ports compares
    /// nothing — see [`tcp_agrees`](Self::tcp_agrees).
    pub tcp_same_source_port: bool,
    /// Why an edge is missing from `tcp_views`, when one is. One entry per
    /// edge that was asked and did not answer, so "not measured" says which
    /// and why rather than leaving the reader to guess between a rate limit,
    /// a name that would not resolve, and an edge that is simply down.
    pub reflect_why: Vec<String>,
    /// Every port the probe was asked about, in the order asked.
    /// `inbound` is the one the verdict reads; this is what is rendered.
    pub inbound_all: Vec<(u16, Inbound)>,
    /// Why the inbound test did not happen. Most often the client
    /// obligation below being unmeetable, which is a refusal to measure
    /// rather than a failure to reach anything.
    pub inbound_why: Option<String>,
    /// An opaque blob a reflect edge handed over, carried to the probe and
    /// never parsed.
    ///
    /// No minting exists yet. When it does it is one more query parameter
    /// and the response shape is unchanged, so this slot is the whole cost
    /// of being ready: a parser for `<expiry>:<address>` would couple DRT to
    /// a format discofetch may rotate, which the 0.5.0 ask asked us not to
    /// build.
    pub probe_token: Option<String>,
    /// A vantage that saw a different address from the one already
    /// measured, rendered beside it.
    ///
    /// Its own field rather than an entry in `reflect_why`, because it
    /// belongs on a different line: `reflect_why` explains an absence in
    /// `tcp map`, and this explains a presence in `address`. Recorded in
    /// `reflect_why` instead, it was written down and never shown, which is
    /// the same as not recording it.
    pub address_why: Option<String>,
    /// The inbound test. Filled by a caller that can arrange an
    /// unsolicited inbound connect; nothing in this build can, so it is
    /// always `None` here and the renderer says "not measured" rather
    /// than naming a flag the binary does not accept.
    pub inbound: Option<(u16, Inbound)>,
    /// Where the STUN pair and the vantages came from, in one sentence, or
    /// what to name when nothing was (issue #25).
    ///
    /// Rendered first in the evidence block because it explains the rest
    /// of it: a reader deciding whether to trust `udp map` needs to know
    /// whether the servers were the ones they typed or the ones the edge
    /// answered with. `None` when there is nothing to say -- servers named
    /// by hand and no edge asked.
    pub config: Option<String>,
}

/// What a reflect answer may say about how to measure against it.
///
/// The one-flag invocation (issue #25): `drt netcheck --reflect <url>`,
/// and the edge answers with the STUN pair to use and the vantage
/// addresses to pin, so the operator is no longer the transport for values
/// the service already knows and a released binary carries none of them.
/// Anyone standing up their own reflect endpoint gets the same behaviour
/// against their own URL, which compiled-in defaults never could.
///
/// Read from a `measure` block beside `observed`; absent is empty, and
/// each key falls back on its own -- a block naming servers and no
/// vantages configures the servers and leaves the vantages to `--reflect-at`.
/// Keys this reader does not know are ignored, so the block can grow
/// without a version negotiation. The two rules the flags live under --
/// fewer than two servers is a refusal, and a probe vantage must be one
/// the run did not contact -- apply to these values exactly as to typed
/// ones, because they are merged into the same arguments before either
/// rule looks; the answer cannot weaken either.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Measure {
    /// STUN servers, `host:port`, in the order to try.
    pub stun: Vec<String>,
    /// Vantage addresses, never names: distinctness has to be decidable
    /// without a resolution step that could collapse two into one.
    pub vantages: Vec<String>,
}

impl Measure {
    /// The `measure` block of a reflect answer, or empty. A key whose value
    /// is not a list of strings reads as absent rather than as an error,
    /// because the flags are still there to fall back on and a diagnostic
    /// that refuses to run over a malformed hint is a diagnostic nobody
    /// runs.
    pub fn from_answer(answer: &serde_json::Value) -> Measure {
        let strings = |key: &str| -> Vec<String> {
            answer
                .get("measure")
                .and_then(|m| m.get(key))
                .and_then(|v| v.as_array())
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|v| v.as_str())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default()
        };
        Measure {
            stun: strings("stun"),
            vantages: strings("vantages"),
        }
    }
}

impl Measurements {
    /// Whether the observed address is inside CGNAT space (`100.64.0.0/10`).
    ///
    /// This short-circuits to `relay` regardless of mapping behaviour: a
    /// carrier-grade NAT can present an endpoint-independent mapping and
    /// still give you no way to be reached, because the address is shared
    /// and you do not control the box that owns it.
    pub fn is_cgnat(&self) -> bool {
        match self.observed_address {
            Some(IpAddr::V4(v4)) => {
                let o = v4.octets();
                o[0] == 100 && (64..=127).contains(&o[1])
            }
            _ => false,
        }
    }

    /// Whether any measurement here involved actually asking the network.
    ///
    /// This is what the exit status turns on, and `routable_v6` is
    /// deliberately not in it. `routable_v6()` reads the routing table and
    /// sends nothing (see [`gather`]), so a machine that holds a v6 address
    /// and could not reach a single STUN server has measured *nothing* —
    /// but the old rule counted the v6 address and exited 0, reporting
    /// success for a run whose decisive probe failed. Every evidence line
    /// but one said `not measured` directly above it.
    ///
    /// A verdict that rests on a real measurement still exits 0, `relay`
    /// included: `v6-direct` requires [`v4_ruled_out`](Self::v4_ruled_out),
    /// which requires an observed address or a symmetric mapping, and both
    /// of those cost a packet.
    pub fn probed_anything(&self) -> bool {
        self.udp_mapping.is_some() || self.observed_address.is_some() || self.inbound.is_some()
    }

    /// Whether IPv4 was **measured** and found to have no inbound path —
    /// the precondition for advising v6 instead.
    ///
    /// The distinction this exists to make: an address that came back and
    /// is not publicly reachable is a finding; an address that never came
    /// back is not. `has_public_v4()` cannot tell them apart, because
    /// `None` and "a private address" both answer `false`, and reading the
    /// first as the second is how an unmeasured network got the tree's most
    /// specific verdict.
    pub fn v4_ruled_out(&self) -> bool {
        // Either an address came back and is unreachable, or the mapping
        // came back symmetric — both are measurements. Neither being
        // present means nothing is known and nothing should be claimed.
        (self.observed_address.is_some() && !self.has_public_v4())
            || matches!(self.udp_mapping, Some(UdpMapping::Symmetric))
    }

    /// Whether the observed v4 address is a public one — not CGNAT, not
    /// RFC1918, not loopback or link-local. **`false` also when nothing was
    /// observed**, which is why [`v4_ruled_out`](Self::v4_ruled_out) exists
    /// and why a rule must not ask this question on its own.
    pub fn has_public_v4(&self) -> bool {
        match self.observed_address {
            Some(IpAddr::V4(v4)) => {
                !self.is_cgnat()
                    && !v4.is_private()
                    && !v4.is_loopback()
                    && !v4.is_link_local()
                    && !v4.is_unspecified()
            }
            _ => false,
        }
    }

    /// Whether the TCP mapping agrees across the edges that answered with a
    /// port. `None` when fewer than two did — which is the state until a
    /// second gate exists, and is reported as "not measured" rather than
    /// guessed.
    pub fn tcp_agrees(&self) -> Option<bool> {
        // The guard that makes this mean anything. Each reflect fetch is a
        // separate TCP connection with its own ephemeral source port, so two
        // edges asked over two connections report two different ports on
        // *every* network — and reading that as "per-destination" would be a
        // confident statement about a NAT built on nothing.
        //
        // `REFLECT-NAT.md` §5 is explicit that the measurement is "same-
        // local-port connections to reflect through both edges". Until DRT
        // can pin an outbound source port (doc/Next.md; it needs `socket2`),
        // nothing sets this and this method answers `None` — which the
        // renderer prints as the non-comparison it is.
        if !self.tcp_same_source_port {
            return None;
        }
        // And it must be two *destinations*. Endpoint-independent means the
        // same external port regardless of where you are going, so two
        // connections to one destination measure nothing about it -- every
        // NAT, symmetric ones included, ordinarily reuses a mapping for a
        // second connection to a destination it already has one for. That
        // run answered `independent` once, which would have told a symmetric
        // NAT it punches; what it really measures is
        // [`tcp_mapping_stable`](Self::tcp_mapping_stable).
        //
        // Destination and not edge NAME, because two vantages may share a
        // name: `NETCHECK-SPEC.md` §2's cheap intermediate is a second
        // listen port on gate1, and both ports answer `edge: "gate1"`.
        if self.distinct_destinations() < 2 {
            return None;
        }
        let ports: Vec<u16> = self.tcp_views.iter().filter_map(|v| v.port).collect();
        if ports.len() < 2 {
            return None;
        }
        Some(ports.windows(2).all(|w| w[0] == w[1]))
    }

    /// How many distinct destinations the TCP views came from.
    pub fn distinct_destinations(&self) -> usize {
        let mut seen: Vec<&str> = self.tcp_views.iter().map(|v| v.dest.as_str()).collect();
        seen.sort_unstable();
        seen.dedup();
        seen.len()
    }

    /// Whether one edge, asked twice from one pinned source port, saw the
    /// same external port both times.
    ///
    /// A different question from [`tcp_agrees`](Self::tcp_agrees) and a
    /// useful one on its own: it says whether the NAT holds a mapping
    /// across two sequential connections at all. If it does not — a fresh
    /// external port for every connection, even to the same destination —
    /// then the two-edge comparison can *never* answer `independent`
    /// whatever the NAT's real mapping behaviour is, and standing up a
    /// second vantage to run it would buy nothing.
    ///
    /// So it is worth measuring before there is a second edge, with one.
    pub fn tcp_mapping_stable(&self) -> Option<bool> {
        if !self.tcp_same_source_port {
            return None;
        }
        if self.distinct_destinations() != 1 {
            return None;
        }
        let ports: Vec<u16> = self.tcp_views.iter().filter_map(|v| v.port).collect();
        if ports.len() < 2 {
            return None;
        }
        Some(ports.windows(2).all(|w| w[0] == w[1]))
    }
}

/// How many ports one run may ask about. The prober rate-limits per
/// observed address (30/min by default) and a diagnostic that walks a range
/// is the thing that limit exists for.
pub const MAX_PROBE_PORTS: usize = 8;

/// One row of the verdict table: a predicate, the verdict it selects, and
/// the sentence that justifies it.
///
/// `why` is not decoration. The day someone disputes the answer, "symmetric
/// NAT: 51823→51823 via gate1, 51823→40119 via gate2" is the sentence that
/// ends the argument, and a verdict that cannot say why it was chosen is a
/// verdict nobody trusts twice.
pub struct Rule {
    pub verdict: Verdict,
    pub why: &'static str,
    pub matches: fn(&Measurements) -> bool,
}

/// The verdict tree, as a table. **First match wins**, so order is part of
/// the logic and each rule may assume every rule above it failed.
pub static RULES: &[Rule] = &[
    // CGNAT first, above everything. A carrier NAT can look
    // endpoint-independent and still be unreachable and unforwardable, so
    // this must outrank both the inbound test and the mapping.
    Rule {
        verdict: Verdict::Relay,
        why: "the observed address is inside CGNAT space (100.64.0.0/10), so there is no address to be reached at and no router of yours to forward it",
        matches: |m| m.is_cgnat(),
    },
    // A connection that actually arrived outranks every inference about
    // what might arrive. Guarded on a public address so that a
    // `connected` observed against an RFC1918 address — which means the
    // prober and the caller share a network — cannot be read as reachable
    // from the internet.
    Rule {
        verdict: Verdict::Direct,
        why: "an edge connected inbound to the observed address",
        matches: |m| {
            m.has_public_v4() && matches!(m.inbound, Some((_, Inbound::Connected)))
        },
    },
    // The decisive UDP read, and it outranks v6. Symmetric before
    // independent, because symmetric is the one that forecloses on hole
    // punching.
    Rule {
        verdict: Verdict::Punchable,
        why: "the UDP mapping is endpoint-independent, so the address a STUN server sees is the address a peer can reach",
        matches: |m| {
            matches!(
                m.udp_mapping,
                Some(UdpMapping::Independent) | Some(UdpMapping::Open)
            )
        },
    },
    // v6 sits BELOW punchable and ABOVE relay-by-symmetric, which is the
    // only place it belongs, and it was above both until a real network
    // said otherwise.
    //
    // On a machine with a routable v6 and no reflect edge, the old rule
    // answered `v6-direct` while the UDP mapping said `independent` --
    // an inference overriding a measurement, in a module whose first
    // premise is that it does not do that. `routable_v6` reads the routing
    // table and sends nothing (see `gather`), so v6 reachability is never
    // measured here at all; a routable address behind a v6 firewall is
    // common on consumer gear. Punching over v4 was *measured* and works.
    //
    // The second half is `v4_ruled_out`. The old rule asked
    // `!has_public_v4()`, which is false when `observed_address` is `None`
    // -- so "no edge answered" was read as "v4 is hopeless", and the module
    // gave its most specific verdict on a network it had measured nothing
    // about. Not measured is not a finding. With nothing measured this now
    // falls through to relay, which is the answer that works everywhere.
    Rule {
        verdict: Verdict::V6Direct,
        why: "a routable IPv6 address is present and IPv4 has no inbound path",
        matches: |m| {
            m.routable_v6.is_some()
                && m.v4_ruled_out()
                && !matches!(m.inbound, Some((_, Inbound::Connected)))
        },
    },
    Rule {
        verdict: Verdict::Relay,
        why: "the UDP mapping is per-destination (symmetric), so what a STUN server sees says nothing about what a peer would see",
        matches: |m| matches!(m.udp_mapping, Some(UdpMapping::Symmetric)),
    },
];

/// The fallback when no rule matches — which happens when the UDP mapping
/// could not be measured at all.
///
/// `relay` is the right default because it is the verdict that always
/// works: following it on a network that could have punched costs a relay
/// hop, while the opposite mistake costs a connection that never forms. The
/// reason says the measurement is missing rather than claiming a finding.
const UNMEASURED: (Verdict, &str) = (
    Verdict::Relay,
    "the UDP mapping could not be measured, and relay is the answer that works on every network",
);

/// The verdict and the sentence that justifies it. Pure: no clock, no
/// network, no environment.
pub fn decide(m: &Measurements) -> (Verdict, &'static str) {
    for rule in RULES {
        if (rule.matches)(m) {
            return (rule.verdict, rule.why);
        }
    }
    UNMEASURED
}

/// What a `drt p2p` failure says about the network it ran on: the clause
/// `doc/P2P.md` §1 adds after the path and the reason. Pure, like
/// [`decide`], so the wording is tested without a network.
///
/// It is one side's network, and it says so: the far side's NAT is the
/// other half of whether a direct path exists, and this side cannot
/// measure it. A run that measured nothing says that rather than the
/// [`UNMEASURED`] fallback, because "relay" from ignorance is advice, not
/// a finding, and a failure message is where a reader looks for findings.
pub fn failure_note(m: &Measurements) -> String {
    if !m.probed_anything() {
        return match &m.udp_why {
            Some(why) => format!("this side's network: not measured ({why})"),
            None => "this side's network: not measured".to_string(),
        };
    }
    let (verdict, why) = decide(m);
    match verdict {
        Verdict::Relay => format!(
            "this side's network: relay ({why}); --fallback <relay> or --relay <relay> asks for a \
             carrier"
        ),
        _ => format!(
            "this side's network: {verdict} ({why}), so the far side's network or the answerer is \
             the likelier cause"
        ),
    }
}

/// The human rendering: verdict, one sentence of advice, then the evidence.
///
/// Evidence lines are emitted for measurements that were *not* taken too —
/// "not measured" is a finding, and a silently missing line reads as a
/// measurement that passed.
pub fn render_text(m: &Measurements, verdict: Verdict, why: &'static str) -> String {
    let mut out = String::new();
    out.push_str(&format!("{} — {}\n", verdict, why));
    out.push_str(&format!("  use: {}\n\n", verdict.advice()));
    out.push_str("evidence\n");

    // First, because it qualifies everything under it.
    if let Some(config) = &m.config {
        out.push_str(&format!("  config     {config}\n"));
    }

    match m.observed_address {
        Some(a) => out.push_str(&format!(
            "  address    {}{}{}\n",
            a,
            if m.is_cgnat() { " (CGNAT)" } else { "" },
            match &m.address_why {
                Some(why) => format!(" ({why})"),
                None => String::new(),
            }
        )),
        None => {
            out.push_str("  address    not measured (no STUN server or reflect edge answered)\n")
        }
    }

    match m.routable_v6 {
        Some(a) => out.push_str(&format!("  v6         {a}\n")),
        None => out.push_str("  v6         none routable\n"),
    }

    if m.udp_ports.is_empty() {
        match &m.udp_why {
            Some(why) => out.push_str(&format!("  udp map    not measured ({why})\n")),
            None => out.push_str("  udp map    not measured\n"),
        }
    } else {
        let pairs: Vec<String> = m
            .udp_ports
            .iter()
            .map(|(s, p)| format!("{p} ({s})"))
            .collect();
        let label = match m.udp_mapping {
            Some(UdpMapping::Symmetric) => "  SYMMETRIC",
            Some(UdpMapping::Independent) => "  independent",
            Some(UdpMapping::Open) => "  open",
            None => "",
        };
        out.push_str(&format!("  udp map    {}{}\n", pairs.join(", "), label));
    }

    if m.tcp_views.is_empty() {
        match m.reflect_why.first() {
            Some(why) => out.push_str(&format!("  tcp map    not measured ({why})\n")),
            None => out.push_str("  tcp map    not measured\n"),
        }
    } else {
        let pairs: Vec<String> = m
            .tcp_views
            .iter()
            .map(|v| match v.port {
                Some(p) => format!("{p} ({})", v.edge),
                None => format!("absent ({})", v.edge),
            })
            .collect();
        let label = match m.tcp_agrees() {
            // Named with its caveat, because the two connections were
            // sequential and a NAT can rebind between them. A reader
            // deciding whether to trust this needs to know that.
            Some(true) => "  independent (pinned source port, sequential)",
            Some(false) => "  per-destination (pinned source port, sequential)",
            // Two vantages over two connections is still not a comparison,
            // and saying so is the difference between this line and a wrong
            // answer about the network.
            // One edge asked more than once is a different measurement, and
            // it is the one that says whether a second edge would be worth
            // standing up.
            None if m.tcp_mapping_stable() == Some(true) => {
                "  one edge twice: the mapping held (a second vantage would measure something)"
            }
            None if m.tcp_mapping_stable() == Some(false) => {
                "  one edge twice: the mapping CHANGED, so no two-edge comparison can succeed here"
            }
            None if m.tcp_views.len() > 1 => {
                "  (separate connections, so separate source ports; not a comparison)"
            }
            None => "  (one vantage; not a comparison)",
        };
        // An edge that did not answer beside one that did is the reason a
        // comparison became one vantage, and it used to be recorded and
        // never shown -- rendered only when NO edge answered. With pinning
        // the default, a lost bind would have read as a network with one
        // vantage and no hint that a second was asked.
        let unanswered = if m.reflect_why.is_empty() {
            String::new()
        } else {
            format!("  (unanswered: {})", m.reflect_why.join("; "))
        };
        out.push_str(&format!(
            "  tcp map    {}{}{}\n",
            pairs.join(", "),
            label,
            unanswered
        ));
    }

    let name = |r: Inbound| match r {
        Inbound::Connected => "connected",
        Inbound::Refused => "refused",
        Inbound::Timeout => "timeout",
    };
    if !m.inbound_all.is_empty() {
        let each: Vec<String> = m
            .inbound_all
            .iter()
            .map(|(p, r)| format!("port {p}: {}", name(*r)))
            .collect();
        out.push_str(&format!("  inbound    {}\n", each.join(", ")));
    } else {
        match &m.inbound_why {
            Some(why) => out.push_str(&format!("  inbound    not measured ({why})\n")),
            None => out.push_str("  inbound    not measured (no --port given)\n"),
        }
    }

    out
}

/// The machine-readable form: the same evidence the text carries, as
/// structured pairs, under a `schema` a script can refuse.
///
/// `--json` used to emit `verdict`, `why` and `advice` and nothing else --
/// less than the person got. discofetch's punch tool re-implemented STUN
/// in eighty lines to recover the mapped port the text output already
/// printed, and its ask (`DRT_ASKS.md` §1) quotes the spec's own sentence
/// back: *"Evidence is part of the output."* Every line of [`render_text`]
/// has a field here; a value the text calls "not measured" is `null`, and
/// the `why` beside it is the same sentence the text shows in parentheses.
pub fn render_json(m: &Measurements, verdict: Verdict, why: &'static str) -> String {
    use serde_json::json;
    let mapping = m.udp_mapping.map(|u| match u {
        UdpMapping::Open => "open",
        UdpMapping::Independent => "independent",
        UdpMapping::Symmetric => "symmetric",
    });
    let inbound = |r: Inbound| match r {
        Inbound::Connected => "connected",
        Inbound::Refused => "refused",
        Inbound::Timeout => "timeout",
    };
    let doc = json!({
        "schema": 1,
        // False when nothing cost a packet: the verdict is then `relay` as
        // the fallback that works everywhere, not as a finding, and the
        // verb exits non-zero. The field says so without a script having to
        // re-derive it from which evidence is null.
        "measured": m.probed_anything(),
        "verdict": verdict.to_string(),
        "why": why,
        "advice": verdict.advice(),
        "evidence": {
            "config": m.config,
            "address": {
                "ip": m.observed_address.map(|a| a.to_string()),
                "cgnat": m.is_cgnat(),
                "why": m.address_why,
            },
            "v6": m.routable_v6.map(|a| a.to_string()),
            "udp": {
                "mapping": mapping,
                "ports": m.udp_ports.iter()
                    .map(|(server, port)| json!({"server": server, "port": port}))
                    .collect::<Vec<_>>(),
                "why": m.udp_why,
            },
            "tcp": {
                "views": m.tcp_views.iter()
                    .map(|v| json!({"edge": v.edge, "port": v.port, "dest": v.dest}))
                    .collect::<Vec<_>>(),
                "same_source_port": m.tcp_same_source_port,
                "agrees": m.tcp_agrees(),
                "stable": m.tcp_mapping_stable(),
                "why": m.reflect_why,
            },
            "inbound": {
                "results": m.inbound_all.iter()
                    .map(|(port, r)| json!({"port": port, "result": inbound(*r)}))
                    .collect::<Vec<_>>(),
                "why": m.inbound_why,
            },
        },
    });
    // Compact, one line, trailing newline: what a script reads with one
    // `read()`, and what the three-field form was.
    let mut out = doc.to_string();
    out.push('\n');
    out
}

/// Taking the measurements. The only part of this module that touches a
/// network or the machine, which is what keeps [`decide`] testable.
///
/// Gated on `stun` because the decisive measurement is
/// `ego_transport::stun::detect_mapping`. The verdict table above compiles
/// and is tested without it.
///
/// Two tiers inside, and the inner one is not decoration. The UDP half
/// needs only STUN; the reflect half (`probe`, `reflect`, `one_edge`,
/// `configure`) reaches an HTTPS edge through [`crate::reflect`] and names
/// `tokio_rustls` in its signatures, and both of those live behind
/// `netcheck`. Gating that half on `stun` is what made `--features stun`
/// -- a profile this crate advertises, and the one a small deployment
/// running only the STUN server would pick -- fail to compile at all.
#[cfg(feature = "stun")]
pub mod gather {
    #[cfg(feature = "netcheck")]
    use super::{EdgeView, Inbound, MAX_PROBE_PORTS};
    use super::{Measurements, UdpMapping};
    use ego_transport::stun::{detect_mapping, NatMapping, ProbeConfig};
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};

    /// Ask two or more STUN servers what they see of **one** socket, and
    /// classify the mapping.
    ///
    /// One socket for every probe is the whole point: two sockets would
    /// have different mappings under any NAT and the comparison would mean
    /// nothing. `detect_mapping` owns that discipline, and refuses below two
    /// servers rather than guessing — so a caller that supplies one gets an
    /// error here and "not measured" in the evidence, never a confident
    /// wrong answer.
    /// The reflexive address every probe agreed on, or `None`.
    ///
    /// STUN's entire job is telling a caller the address the world sees, and
    /// this was being thrown away: only `.port()` was kept, `observed_address`
    /// stayed `None`, and the evidence line said "no reflect edge answered"
    /// while a STUN server had just answered exactly that question.
    ///
    /// That mattered far more than a missing line. [`Measurements::is_cgnat`]
    /// reads `observed_address`, and the CGNAT rule is the one that outranks
    /// every other — so in the only configuration this build supports, the
    /// highest-priority rule in the table could never fire, and a machine
    /// behind a carrier NAT was told `punchable`.
    ///
    /// **Only when every probe agrees.** Two servers reporting different
    /// addresses means different egress paths, and picking one would be a
    /// guess about which. This module does not guess.
    fn agreed_address(report: &ego_transport::stun::MappingReport) -> Option<IpAddr> {
        let mut seen = report.probes.iter().map(|p| p.reflexive.ip());
        let first = seen.next()?;
        seen.all(|a| a == first).then_some(first)
    }

    /// `udp_port` binds the probe socket to a chosen local port. A mapping
    /// is a fact about one flow: measured from an ephemeral port, the
    /// mapped port reported is not the one `udp/51820` will get, and on any
    /// NAT that is not port-preserving the verdict is right about the
    /// network and wrong about the flow that matters (discofetch
    /// `DRT_ASKS.md` §2). A port that cannot be bound is a refusal naming
    /// it, never a silent fall back to ephemeral -- that would be the same
    /// wrong answer with a confident face.
    pub async fn udp_mapping(
        servers: &[&str],
        udp_port: Option<u16>,
    ) -> Result<(UdpMapping, Vec<(String, u16)>, Option<IpAddr>), String> {
        if servers.len() < 2 {
            return Err(format!(
                "classifying a NAT mapping needs two servers on separate addresses; {} given",
                servers.len()
            ));
        }
        let config = ProbeConfig {
            bind_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), udp_port.unwrap_or(0)),
            ..ProbeConfig::default()
        };
        let report = detect_mapping(servers, &config)
            .await
            .map_err(|e| match udp_port {
                Some(port) => format!("--udp-port {port}: {e}"),
                None => e.to_string(),
            })?;
        let mapping = match report.mapping {
            NatMapping::Open => UdpMapping::Open,
            NatMapping::EndpointIndependent => UdpMapping::Independent,
            NatMapping::EndpointDependent => UdpMapping::Symmetric,
        };
        // Pair each server with the port it reported, in the order supplied,
        // because the evidence line names them and an unlabelled pair of
        // numbers settles no argument.
        let ports = servers
            .iter()
            .zip(report.probes.iter())
            .map(|(s, p)| ((*s).to_string(), p.reflexive.port()))
            .collect();
        Ok((mapping, ports, agreed_address(&report)))
    }

    /// A routable IPv6 address on a local interface, if there is one.
    ///
    /// "Routable" excludes link-local (`fe80::/10`), ULA (`fc00::/7`) and
    /// loopback: none of them is an address a peer on the internet can
    /// reach, and counting one would turn `v6-direct` into advice that
    /// cannot work.
    ///
    /// Determined by asking the routing table which source address it would
    /// use for a public destination — a connected UDP socket sends nothing,
    /// so this is a local operation, not a probe.
    pub fn routable_v6() -> Option<std::net::IpAddr> {
        use std::net::IpAddr;
        let local = source_toward("2001:4860:4860::8888".parse().ok()?)?;
        match local {
            IpAddr::V6(v6)
                if !v6.is_loopback()
                    && !v6.is_unspecified()
                    // link-local fe80::/10
                    && (v6.segments()[0] & 0xffc0) != 0xfe80
                    // ULA fc00::/7
                    && (v6.octets()[0] & 0xfe) != 0xfc =>
            {
                Some(IpAddr::V6(v6))
            }
            _ => None,
        }
    }

    /// The source address the routing table would pick toward `dest`.
    ///
    /// A connected UDP socket sends nothing; `connect()` only makes the
    /// kernel choose, so this is a local operation and not a probe.
    /// `dest` decides the family. `None` when there is no route at all,
    /// which an offline machine answers honestly rather than with
    /// loopback.
    fn source_toward(dest: std::net::IpAddr) -> Option<std::net::IpAddr> {
        use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
        let unspecified: IpAddr = match dest {
            IpAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
            IpAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
        };
        let sock = UdpSocket::bind(SocketAddr::new(unspecified, 0)).ok()?;
        // 8.8.8.8 and 2001:4860:4860::8888 are well-known public
        // destinations. Nothing is sent to either.
        sock.connect(SocketAddr::new(dest, 53)).ok()?;
        let local = sock.local_addr().ok()?.ip();
        (!local.is_loopback() && !local.is_unspecified()).then_some(local)
    }

    /// This machine's own addresses, one per family, as a peer on the same
    /// network would reach them (issue #25).
    ///
    /// The one candidate a mapping report could not carry. `wireguard_mapping`
    /// publishes the server-reflexive address -- what a STUN server saw --
    /// and two machines behind one router then have to hairpin through it,
    /// which plenty of routers refuse; so two machines on one LAN could not
    /// punch to each other from the report alone. A host candidate is what
    /// ICE uses for exactly that, and a guest cannot learn one on its own:
    /// no sockets, no `net`, an `fs` scope of one directory.
    ///
    /// Two addresses and not a list, on purpose. The address the routing
    /// table picks toward the internet *is* the one a same-LAN peer reaches,
    /// so the primary per family covers the case that was filed, and a
    /// dual-stack home roughly doubles the coverage for no interface
    /// enumeration and no new dependency. Multi-homed machines would want
    /// `getifaddrs`; that arrives with evidence they are common, not before.
    /// Raw: private, link-scoped, whatever the table answers. Whether to
    /// publish a LAN address at all is a program's decision, since it
    /// discloses topology.
    pub fn local_addresses() -> Vec<std::net::IpAddr> {
        ["8.8.8.8", "2001:4860:4860::8888"]
            .iter()
            .filter_map(|d| source_toward(d.parse().ok()?))
            .collect()
    }

    /// Fill in the measurements this build can take without an edge:
    /// the UDP mapping and the local v6 fact. Reflect and the prober are
    /// the edges' half and are supplied by the caller.
    ///
    /// A failed STUN probe leaves `udp_mapping` as `None`, which `decide`
    /// reads as "not measured" and answers `relay` — the verdict that works
    /// on every network — rather than abstaining.
    /// Ask a probe edge to connect back, filling [`Measurements::inbound`].
    ///
    /// **The client obligation, enforced rather than documented.**
    /// `NETCHECK-SPEC.md` §3: the original design was asymmetric on purpose
    /// -- *"request lands on one edge, SYN fires from the other"* -- and the
    /// asymmetry was the safety property. A SYN from the address the caller
    /// just contacted can traverse the mapping the caller's own request
    /// created and return a false `connected`. With a prober on both gates
    /// that hazard does not go away; avoiding it becomes the client's job.
    ///
    /// So the probe vantage must be one this run has **not** already
    /// contacted for reflect, and a run that cannot establish two distinct
    /// vantages reports `not measured` rather than trusting a same-edge
    /// probe. `connected` is the only result that reaches [`Verdict::Direct`],
    /// so a false one is the most expensive wrong answer available here.
    ///
    /// The token is carried and never parsed. No minting exists yet; when it
    /// does it is one more opaque query parameter and the response shape is
    /// unchanged, so nothing here has to know what it says.
    #[cfg(feature = "netcheck")]
    pub async fn probe(
        m: &mut Measurements,
        reflect_url: &str,
        probe_at: Option<&str>,
        ports: &[u16],
        extra_roots: &[tokio_rustls::rustls::pki_types::CertificateDer<'static>],
    ) {
        if ports.is_empty() {
            return;
        }
        let Some(url) = probe_url(reflect_url) else {
            m.inbound_why = Some("the reflect url has no label to derive a probe host from".into());
            return;
        };
        // Two distinct vantages, or nothing. `probe_at` names the probe's;
        // every reflect view names one already contacted.
        let Some(at) = probe_at else {
            m.inbound_why = Some(
                "no probe vantage named; --port needs --probe-at so the SYN comes from an edge \
                 this run did not just contact"
                    .into(),
            );
            return;
        };
        let Ok(at_ip) = at.parse::<IpAddr>() else {
            m.inbound_why = Some(format!("'{at}' is not an address"));
            return;
        };
        if super::contacted(&m.tcp_views, at_ip) {
            m.inbound_why = Some(format!(
                "the probe would come from {at}, which this run already contacted for reflect; \
                 a SYN from there can traverse the mapping our own request made"
            ));
            return;
        }
        if m.tcp_views.is_empty() {
            m.inbound_why =
                Some("no reflect edge answered, so there is no observed address to probe".into());
            return;
        }
        let addresses = match crate::reflect::addresses_at(&url, &[at]) {
            Ok(a) => a,
            Err(why) => {
                m.inbound_why = Some(why);
                return;
            }
        };
        let Some(dest) = addresses.first().copied() else {
            m.inbound_why = Some(format!("'{at}' named no address"));
            return;
        };

        // Sequential and bounded: the prober rate-limits per observed
        // address (30/min by default), and a client that walks a range
        // faster than a diagnostic needs is the thing that limit exists for.
        for port in ports.iter().take(MAX_PROBE_PORTS) {
            let query = match &m.probe_token {
                Some(token) => format!("{url}?port={port}&token={token}"),
                None => format!("{url}?port={port}"),
            };
            match crate::reflect::get(&query, dest, None, extra_roots).await {
                Ok((body, _)) => match parse_probe(&body) {
                    Ok(result) => m.inbound_all.push((*port, result)),
                    Err(why) => {
                        m.inbound_why.get_or_insert(why);
                    }
                },
                // A rate limit is silence. Rendering it as a closed port
                // would be a confidently wrong answer about the network,
                // which is the one thing this module exists not to do.
                Err(why) => {
                    m.inbound_why.get_or_insert(format!("port {port}: {why}"));
                }
            }
        }
        // The verdict reads one result, and `connected` is the only one that
        // can move it, so a connected port is the one to hand it.
        m.inbound = m
            .inbound_all
            .iter()
            .find(|(_, r)| matches!(r, Inbound::Connected))
            .or(m.inbound_all.first())
            .copied();
    }

    /// `reflect.discofetch.link` -> `reflect--probe.discofetch.link`.
    ///
    /// The `<label>--probe` shape is the prober's, and the same one the zone
    /// and mail pullers use (`deploy/probe/README.md`).
    #[cfg(feature = "netcheck")]
    fn probe_url(reflect_url: &str) -> Option<String> {
        let (scheme, rest) = reflect_url.split_once("://")?;
        let (authority, _) = rest.split_once('/').unwrap_or((rest, ""));
        let (host, port) = match authority.rsplit_once(':') {
            Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => {
                (h, format!(":{p}"))
            }
            _ => (authority, String::new()),
        };
        let (label, domain) = host.split_once('.')?;
        if label.is_empty() {
            return None;
        }
        Some(format!("{scheme}://{label}--probe.{domain}{port}/"))
    }

    #[cfg(feature = "netcheck")]
    fn parse_probe(body: &str) -> Result<Inbound, String> {
        let json: serde_json::Value =
            serde_json::from_str(body).map_err(|_| "the prober did not answer JSON".to_string())?;
        match json.get("result").and_then(|v| v.as_str()) {
            Some("connected") => Ok(Inbound::Connected),
            Some("refused") => Ok(Inbound::Refused),
            Some("timeout") => Ok(Inbound::Timeout),
            Some(other) => Err(format!("the prober answered result {other:?}")),
            None => Err("the prober answered without a result".into()),
        }
    }

    /// Ask each reflect edge what it saw, filling [`Measurements::tcp_views`]
    /// and — where STUN did not already answer — the observed address.
    ///
    /// **The JSON form, not `?format=addr-port`.** discofetch's
    /// `doc/REFLECT-NAT.md` §5 says to key these by the `edge` field, and
    /// `addr-port` does not carry one: it is `ADDRESS PORT` and nothing
    /// else. One JSON fetch gives address, port and edge together, so it is
    /// one request rather than two — and two requests would be two TCP
    /// connections reporting two different source ports, which is the
    /// measurement error this whole line is guarded against.
    ///
    /// An edge that does not answer becomes a line in
    /// [`Measurements::reflect_why`] and never a guess. A rate limit
    /// (HAProxy answers 429 here) is "not measured" like any other silence:
    /// rendering it as a closed port would be a confidently wrong answer
    /// about the user's network, which is the one thing this module exists
    /// not to do.
    #[cfg(feature = "netcheck")]
    pub async fn reflect(
        m: &mut Measurements,
        edges: &[&str],
        at: &[&str],
        force_pin: bool,
        extra_roots: &[tokio_rustls::rustls::pki_types::CertificateDer<'static>],
    ) {
        // The first fetch takes an ephemeral port and reports it; every
        // fetch after it leaves from that same port. Sequential on purpose
        // -- see `reflect::connect_from`.
        // An edge that does not resolve is asked nothing, and a run with
        // one of those is not a comparison whatever the rest of it did.
        let mut every_edge_resolved = true;
        // One name, every address it resolves to. `NETCHECK-SPEC.md` §2:
        // "One name, two A records. The client resolves
        // reflect.discofetch.link, connects to each returned address from
        // the same local port with the same Host, and reads observed.edge
        // to know which vantage answered."
        //
        // So one `--reflect` can be two vantages, and taking only the first
        // address -- which this did -- would ask one vantage and call it the
        // set.
        //
        // `at` overrides that resolution -- `curl --resolve` by another
        // name. It exists because the second A record is deliberately held
        // back until the measurement is trusted, so today the two vantages
        // are one name reached at two addresses. When the record lands, the
        // override stops being needed and nothing else changes.
        let mut targets: Vec<(&str, std::net::SocketAddr)> = Vec::new();
        for url in edges {
            let found = if at.is_empty() {
                crate::reflect::addresses(url).await
            } else {
                crate::reflect::addresses_at(url, at)
            };
            match found {
                Ok(found) => targets.extend(found.into_iter().map(|a| (*url, a))),
                Err(why) => {
                    every_edge_resolved = false;
                    m.reflect_why.push(format!("{url}: {why}"));
                }
            }
        }
        // Pinned whenever more than one fetch is planned, which is the only
        // time pinning measures anything: two vantages become a comparison,
        // one vantage asked twice becomes the stability check, and one
        // fetch alone is one vantage pinned or not. A caller used to have to
        // know a flag to get the measurement the run could plainly make,
        // and the alternative -- measuring both pinned and unpinned -- would
        // double the requests against edges that rate-limit, trading a
        // correct cheap outcome for a possibly-429'd expensive one (issue
        // #25). `force_pin` is the old flag, kept so a script that names it
        // keeps working; it changes nothing a bare run would not do.
        let pin = force_pin || targets.len() >= 2;
        // A pinned port can be lost between two sequential fetches: the
        // first releases it, and on a busy machine any other process may
        // take it as its own ephemeral port before the second binds it.
        // That is not a fact about the network, so the run starts again
        // from a fresh port, once, with the loss recorded. A second loss is
        // reported as any failed fetch is; two in a row is the machine
        // saying something, and hiding it under a third try would not be
        // measuring. Found by CI, where twenty of these run at once.
        let mut retried = false;
        loop {
            let views_before = m.tcp_views.len();
            let mut pinned: Option<u16> = None;
            let mut all_pinned = every_edge_resolved;
            let mut lost = false;
            for (url, dest) in &targets {
                let (url, dest) = (*url, *dest);
                match one_edge(url, dest, if pin { pinned } else { None }, extra_roots).await {
                    Ok((view, used_port)) => {
                        if pin {
                            match pinned {
                                None => pinned = Some(used_port),
                                // A bind that did not take is not a comparison.
                                Some(want) if want != used_port => all_pinned = false,
                                Some(_) => {}
                            }
                        }
                        // The address an edge saw over TCP. STUN's is over UDP,
                        // and a network may egress differently per protocol, so
                        // a disagreement is recorded rather than resolved.
                        if let Some(seen) = view.address {
                            match m.observed_address {
                                None => m.observed_address = Some(seen),
                                // Different protocols may egress differently,
                                // so this is a finding to show and not a
                                // conflict to resolve. First one wins the field;
                                // a second disagreement is the same story.
                                Some(known) if known != seen => {
                                    m.address_why.get_or_insert_with(|| {
                                        format!("{} saw {seen}, over TCP", view.edge)
                                    });
                                }
                                Some(_) => {}
                            }
                        }
                        if view.token.is_some() {
                            m.probe_token = view.token.clone();
                        }
                        m.tcp_views.push(EdgeView {
                            edge: view.edge,
                            port: view.port,
                            dest: dest.to_string(),
                        });
                    }
                    Err(why) if pin && !retried && why.contains(crate::reflect::PORT_LOST) => {
                        m.reflect_why.push(format!(
                            "{url} via {dest}: {why}; measured again from a fresh port"
                        ));
                        lost = true;
                        break;
                    }
                    Err(why) => {
                        all_pinned = false;
                        m.reflect_why.push(format!("{url} via {dest}: {why}"));
                    }
                }
            }
            if lost {
                // The views of the run that lost its port are not this
                // run's; the address they observed is the same edge's and
                // stays, since a second observation of it changes nothing.
                m.tcp_views.truncate(views_before);
                retried = true;
                continue;
            }
            // Only a run where EVERY view left from one port is a
            // comparison. One failed bind, one edge that did not answer,
            // or one that did not resolve, and these are separate
            // observations again.
            m.tcp_same_source_port = pin && all_pinned && m.tcp_views.len() > 1;
            break;
        }
        // A vantage that answered but names itself nothing new is still a
        // vantage; the destination is what counted it.
        let _ = &m.tcp_views;
    }

    /// What one edge answered.
    #[cfg(feature = "netcheck")]
    struct EdgeAnswer {
        edge: String,
        port: Option<u16>,
        address: Option<IpAddr>,
        token: Option<String>,
    }

    #[cfg(feature = "netcheck")]
    async fn one_edge(
        url: &str,
        dest: std::net::SocketAddr,
        from_port: Option<u16>,
        extra_roots: &[tokio_rustls::rustls::pki_types::CertificateDer<'static>],
    ) -> Result<(EdgeAnswer, u16), String> {
        let (body, used_port) = crate::reflect::get(url, dest, from_port, extra_roots).await?;
        let json: serde_json::Value =
            serde_json::from_str(&body).map_err(|_| "the edge did not answer JSON".to_string())?;
        let observed = json
            .get("observed")
            .ok_or("the edge answered JSON with no `observed` block")?;
        // Absent is not measured, never zero -- NETCHECK-SPEC.md is explicit
        // about the port, and the same rule is right for all three.
        let port = observed
            .get("port")
            .and_then(|v| v.as_u64())
            .and_then(|p| u16::try_from(p).ok());
        let address = observed
            .get("address")
            .and_then(|v| v.as_str())
            .and_then(|a| a.parse::<IpAddr>().ok());
        // An opaque blob, if the edge ever hands one over. Read as text and
        // never parsed: the shape is discofetch's to change.
        let token = observed
            .get("token")
            .or_else(|| json.get("token"))
            .and_then(|v| v.as_str())
            .map(str::to_string);
        // The edge names itself; where it does not, the URL is the only
        // honest name for the vantage and is better than inventing one.
        let edge = observed
            .get("edge")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| url.to_string());
        Ok((
            EdgeAnswer {
                edge,
                port,
                address,
                token,
            },
            used_port,
        ))
    }

    /// The configuration fetch: ask one reflect edge how to measure against
    /// it, **before** any measurement is taken (issue #25).
    ///
    /// Its own request rather than a reordering of the measurement ones.
    /// The UDP half runs before the reflect fetches on purpose -- STUN's
    /// address is the one the decisive measurement saw, and an edge that
    /// disagrees with it is recorded as a disagreement rather than
    /// overwriting it (`cli.rs`, and `Measurements::address_why`). Taking
    /// the STUN pair from a reflect answer would put reflect first and
    /// invert the order that rationale rests on; a separate unpinned fetch
    /// costs one request and moves nothing. Its answer is not kept as a
    /// view for the same reason: a value observed before STUN, on a mapping
    /// that then moved, would turn a real disagreement into a stale one.
    ///
    /// `at` is honoured when given, since a name may deliberately not
    /// resolve to the vantage an operator is pointing at.
    #[cfg(feature = "netcheck")]
    pub async fn configure(
        url: &str,
        at: &[&str],
        extra_roots: &[tokio_rustls::rustls::pki_types::CertificateDer<'static>],
    ) -> Result<super::Measure, String> {
        let found = if at.is_empty() {
            crate::reflect::addresses(url).await?
        } else {
            crate::reflect::addresses_at(url, at)?
        };
        let Some(dest) = found.first().copied() else {
            return Err("named no address".into());
        };
        let (body, _) = crate::reflect::get(url, dest, None, extra_roots).await?;
        let answer: serde_json::Value =
            serde_json::from_str(&body).map_err(|_| "the edge did not answer JSON".to_string())?;
        Ok(super::Measure::from_answer(&answer))
    }

    pub async fn local_and_udp(m: &mut Measurements, stun_servers: &[&str], udp_port: Option<u16>) {
        m.routable_v6 = routable_v6();
        match udp_mapping(stun_servers, udp_port).await {
            Ok((mapping, ports, address)) => {
                m.udp_mapping = Some(mapping);
                m.udp_ports = ports;
                // Only when a caller has not already supplied one: a reflect
                // edge is the richer source (it sees the TCP path too), so it
                // wins where both exist.
                m.observed_address = m.observed_address.or(address);
            }
            // Kept, not discarded. This used to be `if let Ok(..)`, and the
            // reason the decisive probe failed went nowhere -- so a run
            // against two real STUN servers that answered nothing looked
            // exactly like a run with no servers named.
            Err(why) => m.udp_why = Some(why),
        }
    }
}

// depth: one measurement run, for the verb and for the config block

/// What a measurement run needs, from wherever it came.
///
/// The verb fills this from flags and the `netcheck` config block fills it from
/// keys; [`run`] is then the only implementation of the order those things
/// happen in. The order matters and is not obvious -- the configuration fetch
/// before the measurements, UDP before reflect so STUN's address wins, the
/// inbound probe last because it needs the reflect views -- so having it twice
/// would mean having it wrong once.
#[cfg(feature = "netcheck")]
#[derive(Debug, Clone, Default)]
pub struct Inputs {
    pub stun: Vec<String>,
    pub reflect: Vec<String>,
    pub reflect_at: Vec<String>,
    /// The ports an inbound probe should try. `u16` because that is what the
    /// probe takes; the verb parses its flag into these, and a config block
    /// deserializes straight into them.
    pub port: Vec<u16>,
    pub probe_at: Option<String>,
    pub pin_source_port: bool,
    pub udp_port: Option<u16>,
}

/// One measurement run.
#[cfg(feature = "netcheck")]
pub async fn run(
    inputs: &Inputs,
    roots: &[tokio_rustls::rustls::pki_types::CertificateDer<'static>],
) -> Measurements {
    let mut m = Measurements::default();
    let edges: Vec<&str> = inputs.reflect.iter().map(String::as_str).collect();
    let typed_at: Vec<&str> = inputs.reflect_at.iter().map(String::as_str).collect();

    // The configuration fetch first, and only when an edge is named: what to
    // measure against comes from the thing being measured against, never from
    // this binary (issue #25). Merged per key, the typed value winning, and the
    // caller's own rules apply to the result -- so an answer naming one server
    // is still "1 given", and an answer's vantages still may not host the probe.
    let mut servers: Vec<String> = inputs.stun.clone();
    let mut at: Vec<String> = inputs.reflect_at.clone();
    let from = |what: &str, typed: bool, answered: usize| {
        if typed {
            format!(
                "{what} from --{}",
                if what == "stun" { "stun" } else { "reflect-at" }
            )
        } else if answered > 0 {
            format!("{what} from the answer ({answered})")
        } else {
            format!("no {what}")
        }
    };
    m.config = match edges.first() {
        Some(first) => match gather::configure(first, &typed_at, roots).await {
            Ok(answer) => {
                if servers.is_empty() {
                    servers = answer.stun.clone();
                }
                if at.is_empty() {
                    at = answer.vantages.clone();
                }
                Some(format!(
                    "{first}: {}, {}",
                    from("stun", !inputs.stun.is_empty(), answer.stun.len()),
                    from(
                        "vantages",
                        !inputs.reflect_at.is_empty(),
                        answer.vantages.len()
                    )
                ))
            }
            Err(why) => Some(format!("{first}: not read ({why}); flags only")),
        },
        None if inputs.stun.is_empty() => Some(
            "nothing named to measure against: --reflect <url> supplies the rest, or --stun twice"
                .into(),
        ),
        None => None,
    };

    let servers: Vec<&str> = servers.iter().map(String::as_str).collect();
    let at: Vec<&str> = at.iter().map(String::as_str).collect();
    gather::local_and_udp(&mut m, &servers, inputs.udp_port).await;
    // After the UDP half on purpose: STUN's address is the one the decisive
    // measurement saw, and an edge that disagrees with it is recorded as a
    // disagreement rather than overwriting it.
    gather::reflect(&mut m, &edges, &at, inputs.pin_source_port, roots).await;
    // Last: it needs the reflect views to know which vantages this run has
    // already contacted.
    if let Some(first) = edges.first() {
        gather::probe(
            &mut m,
            first,
            inputs.probe_at.as_deref(),
            &inputs.port,
            roots,
        )
        .await;
    } else if !inputs.port.is_empty() {
        m.inbound_why = Some("--port needs a --reflect edge to derive the probe host from".into());
    }
    m
}

// depth: the netcheck block inside `drt start`

/// [`render_json`]'s object, as msgpack bytes for a queue.
///
/// Through JSON rather than built twice, so the shape a program reads and the
/// shape an operator reads cannot drift: there is one renderer, and this is it
/// crossing a boundary that carries values instead of text.
#[cfg(feature = "netcheck")]
fn encode_verdict(m: &Measurements, verdict: Verdict, why: &'static str) -> Vec<u8> {
    let text = render_json(m, verdict, why);
    let value = match serde_json::from_str::<serde_json::Value>(&text) {
        Ok(value) => drt_config::canon::to_msgpack(&value),
        // `render_json` emits JSON by construction, so this is unreachable; a
        // string is a worse answer than a table and a better one than nothing.
        Err(_) => rmpv::Value::from(text.as_str()),
    };
    let mut bytes = Vec::new();
    let _ = rmpv::encode::write_value(&mut bytes, &value);
    bytes
}

/// The diagnostic, measured beside the drive loop and reported on a queue.
///
/// The arrangement `stun` and `turn` already have, and for their reason: the
/// measurement owns a runtime, the drive loop owns the swarm, and what crosses
/// between them is a message. What this pushes is [`render_json`]'s object --
/// the same bytes `drt netcheck --json` prints -- so a program reading the queue
/// and an operator reading a terminal are looking at one answer, not two
/// renderings of one measurement.
#[cfg(feature = "netcheck")]
pub struct NetcheckBridge {
    /// Verdicts the measurement thread has produced and the loop has not yet
    /// pushed. Bounded by the channel, which is what keeps a fast `report_ms`
    /// from growing a queue nobody drains.
    rx: std::sync::mpsc::Receiver<Vec<u8>>,
    queue: String,
    /// Held so the thread is not detached; dropped when the deployment ends.
    _runtime: std::thread::JoinHandle<()>,
}

#[cfg(feature = "netcheck")]
impl NetcheckBridge {
    /// Resolve the block, load its trust anchors, and start measuring.
    ///
    /// Everything that can be refused is refused here, before a socket is
    /// opened: an unusable PEM, and a block naming nothing to measure against.
    /// The second is a refusal rather than a verdict of "unknown", because a
    /// deployment that asked for a diagnostic and got an empty one would read
    /// the empty one as an answer.
    pub fn start(config: &drt_config::NetcheckConfig) -> Result<NetcheckBridge, String> {
        if config.stun.is_empty() && config.reflect.is_empty() {
            return Err(
                "the `netcheck` block names nothing to measure against: `reflect` supplies the \
                 rest from an edge, or name `stun` twice"
                    .to_string(),
            );
        }
        let inputs = Inputs {
            stun: config.stun.clone(),
            reflect: config.reflect.clone(),
            reflect_at: config.reflect_at.clone(),
            port: config.port.clone(),
            probe_at: config.probe_at.clone(),
            pin_source_port: config.pin_source_port,
            udp_port: config.udp_port,
        };
        let every = config.report_ms;
        // One slot. A measurement takes seconds and a verdict is a snapshot, so
        // a backlog of them is a backlog of stale answers: the thread blocks on
        // a full channel instead, which is the right backpressure for a
        // diagnostic.
        let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(1);
        let rt =
            tokio::runtime::Runtime::new().map_err(|e| format!("netcheck needs a runtime: {e}"))?;
        let runtime = std::thread::spawn(move || {
            // Inside the thread, because loading them is the one thing that can
            // fail per measurement and a failure should stop this thread rather
            // than the deployment.
            let roots = Vec::new();
            loop {
                let m = rt.block_on(run(&inputs, &roots));
                let (verdict, why) = decide(&m);
                // A queue carries msgpack, so the verdict crosses as a *value* a
                // program indexes -- `answer.verdict` -- and not as a line of
                // JSON text it would have to parse. Same object either way:
                // `render_json` is what `drt netcheck --json` prints, so a
                // program and an operator read one answer.
                if tx.send(encode_verdict(&m, verdict, why)).is_err() {
                    // The deployment is over.
                    break;
                }
                if every == 0 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(every));
            }
            // Leaked for the reason every verb here leaks one: tokio 1.53.1's
            // use-after-free in runtime teardown, and `detect_mapping` resolves
            // through `lookup_host`, so there is always a parked blocking worker
            // to race. See doc/Failure-Modes.md.
            std::mem::forget(rt);
        });
        Ok(NetcheckBridge {
            rx,
            queue: config.queue.clone(),
            _runtime: runtime,
        })
    }

    /// Push whatever the measurement has produced. Non-blocking, and silent
    /// when there is nothing: the drive loop must not wait on a network.
    ///
    /// A verdict whose queue the program has not declared is **dropped**, not
    /// held. That is the opposite of the listener's choice and deliberately so:
    /// a request is somebody waiting on an answer, and a verdict is a snapshot
    /// that the next one supersedes. Holding stale verdicts for a program that
    /// may never declare the queue would be holding them forever.
    pub fn report(&mut self, push: &mut dyn FnMut(&str, &[u8]) -> bool) {
        while let Ok(bytes) = self.rx.try_recv() {
            if !push(&self.queue, &bytes) {
                return;
            }
        }
    }
}

#[cfg(all(test, feature = "netcheck"))]
mod block {
    use super::*;

    /// A block naming nothing is refused at start, not answered with an empty
    /// verdict. A deployment that asked for a diagnostic and got "unknown" would
    /// read the "unknown" as the answer.
    #[test]
    fn a_block_naming_nothing_is_refused_by_name() {
        // No `unwrap_err`: a bridge owns a thread and a channel and has no
        // business being `Debug`.
        let Err(e) = NetcheckBridge::start(&drt_config::NetcheckConfig::default()) else {
            panic!("a block naming nothing cannot measure anything")
        };
        assert!(e.contains("names nothing to measure against"), "{e}");
        assert!(
            e.contains("reflect") && e.contains("stun"),
            "it names both ways out: {e}"
        );
    }

    /// The block's keys are the verb's flags, so a runbook written for one reads
    /// for the other, and the queue has the default every reporting block here
    /// has.
    #[test]
    fn the_block_reads_the_verbs_flags_as_keys() {
        let config: drt_config::NetcheckConfig = serde_json::from_str(
            r#"{"stun":["a:3478","b:3478"],"reflect":["https://edge/x"],
                "port":[443,8443],"pin_source_port":true,"udp_port":51820,
                "queue":"topology","report_ms":60000}"#,
        )
        .unwrap();
        assert_eq!(config.stun.len(), 2);
        assert_eq!(config.port, [443, 8443]);
        assert!(config.pin_source_port);
        assert_eq!(config.udp_port, Some(51820));
        assert_eq!(config.queue, "topology");

        // And the queue defaults rather than being required.
        let bare: drt_config::NetcheckConfig =
            serde_json::from_str(r#"{"stun":["a:3478"]}"#).unwrap();
        assert_eq!(bare.queue, "netcheck");
        assert_eq!(bare.report_ms, 0, "once, at start, unless asked otherwise");
    }

    /// The verdict crosses as a value a program indexes, not as a line of JSON
    /// text it would have to parse -- and it is `render_json`'s object, so a
    /// program and an operator read one answer.
    #[test]
    fn the_verdict_crosses_as_a_table() {
        let m = Measurements::default();
        let (verdict, why) = decide(&m);
        let bytes = encode_verdict(&m, verdict, why);
        let value = rmpv::decode::read_value(&mut bytes.as_slice()).expect("msgpack");

        let map = value.as_map().expect("a map, not a string of text");
        let field = |name: &str| {
            map.iter()
                .find(|(k, _)| k.as_str() == Some(name))
                .map(|(_, v)| v.clone())
        };
        assert_eq!(
            field("verdict").and_then(|v| v.as_str().map(str::to_string)),
            Some(verdict.name().to_string()),
            "the key the stdlib reader indexes"
        );
        // The same object the verb prints.
        let printed: serde_json::Value =
            serde_json::from_str(&render_json(&m, verdict, why)).unwrap();
        assert_eq!(drt_config::canon::from_msgpack(&value).unwrap(), printed);
    }
}

// depth: the `netcheck` block under `drt start`

#[cfg(feature = "netcheck")]
impl crate::services::Service for NetcheckBridge {
    // A dropped verdict is superseded by the next measurement, which is why
    // this drops rather than holds -- see `NetcheckBridge::report`.
    fn report(&mut self, push: &mut dyn FnMut(&str, &[u8]) -> bool) {
        NetcheckBridge::report(self, push);
    }
}

/// The `netcheck` block under `drt start`, if the config names one.
#[cfg(feature = "netcheck")]
pub fn service(
    config: &drt_config::RootConfig,
) -> Result<Option<Box<dyn crate::services::Service>>, String> {
    let Some(cfg) = &config.netcheck else {
        return Ok(None);
    };
    let bridge = NetcheckBridge::start(cfg)?;
    eprintln!("drt start: netcheck measuring, verdict on `{}`", cfg.queue);
    Ok(Some(Box::new(bridge)))
}

// depth: the `drt netcheck` verb

/// What can this network do, and what should you do about it.
///
/// Prints one of four verdicts — direct, v6-direct, punchable, relay —
/// with the measurements that produced it. Exit 0 on a verdict,
/// `relay` included: a network that needs a tunnel is a successful
/// measurement, not an error. Non-zero means nothing could be
/// measured: `relay` is still printed, as the answer that works on any
/// network rather than a finding, and `--json` says `"measured": false`.
#[cfg(feature = "netcheck")]
#[derive(clap::Args, Clone)]
pub struct Verb {
    /// A STUN server, repeatable. Two on separate addresses are needed
    /// to classify a mapping; `detect_mapping` refuses below two rather
    /// than guessing, so one server yields "not measured" and the
    /// relay fallback, never a confident wrong answer.
    ///
    /// An override. A `--reflect` edge that names its own pair in its
    /// answer supplies them, and this flag is for a network being
    /// diagnosed by hand; when both are given, this wins.
    #[arg(long = "stun", value_name = "HOST:PORT")]
    pub stun: Vec<String>,
    /// A reflect edge, repeatable. Fills the `address` and `tcp map`
    /// lines from what an edge saw over TCP, keyed by the `edge` it
    /// names itself. An edge that does not answer stays "not
    /// measured", with the reason — never a guess and never a zero.
    ///
    /// This is the one flag an ordinary run needs. The first edge is
    /// asked, before anything is measured, how to measure against it
    /// -- the STUN pair and the vantage addresses -- and the run
    /// configures itself from the answer. An edge that answers with
    /// nothing of the kind leaves the run to `--stun` and
    /// `--reflect-at`, exactly as before. The evidence block's first
    /// line says which happened.
    #[arg(long = "reflect", value_name = "URL")]
    pub reflect: Vec<String>,
    /// Ask `--reflect` at this address rather than at the one its name
    /// resolves to. Repeatable: each is one vantage, and the `Host`
    /// stays the name, so one fetchpoint answers from several edges.
    ///
    /// One `--reflect` is one vantage whatever its name resolves to,
    /// so a name with two A records still yields one view per run;
    /// naming each address here is what gets a comparison. It is
    /// `curl --resolve` by another name.
    ///
    /// An override, like `--stun`: an edge that lists its vantages in
    /// its answer supplies them, and this flag wins when both are given.
    #[arg(long = "reflect-at", value_name = "ADDRESS")]
    pub reflect_at: Vec<String>,
    /// Ask a probe edge to connect back to the address it observes,
    /// and report whether it reached this port.
    /// Repeatable, asked sequentially and bounded, because the prober
    /// rate-limits per address.
    ///
    /// Probes the service already listening on the port. It binds
    /// nothing: a diagnostic that opened a socket would be a different
    /// and more surprising thing, and would want a differently named
    /// flag saying so.
    ///
    /// Needs `--probe-at`. Where a prober is deployed is the edge's
    /// fact, not this text's: an earlier version of this sentence said
    /// "not deployed yet" long after one was.
    #[arg(long = "port", value_name = "N")]
    pub port: Vec<u16>,
    /// The edge the probe's SYN should come from — one this run has not
    /// contacted for reflect.
    ///
    /// `NETCHECK-SPEC.md` §3: with a prober on both gates the original
    /// asymmetry becomes a client obligation, because a SYN from an
    /// address the caller just contacted can traverse the mapping the
    /// caller's own request created and answer `connected` when nothing
    /// out there can reach them.
    #[arg(long = "probe-at", value_name = "ADDRESS")]
    pub probe_at: Option<String>,
    /// Send every `--reflect` request from the **same local source
    /// port**, which is what turns two edges into a TCP mapping
    /// comparison rather than two unrelated observations.
    ///
    /// On by default whenever more than one fetch is planned, which is
    /// the only time it measures anything, so a bare run gets the
    /// comparison it can make. This flag forces it for a single fetch
    /// -- where it measures nothing -- and exists so a script written
    /// when it was required keeps working. Sequential either way, so a
    /// NAT may rebind between the requests; the evidence line says so.
    #[arg(long = "pin-source-port")]
    pub pin_source_port: bool,
    /// Take the UDP mapping from **this local port** rather than an
    /// ephemeral one. A mapping is a fact about one flow: on a NAT that
    /// is not port-preserving, the port an ephemeral probe is mapped to
    /// says nothing about what `udp/51820` will get, so a tool that
    /// wants the answer for WireGuard's socket asks from WireGuard's
    /// port. A port that cannot be bound is reported by name under
    /// `udp map`, never quietly replaced.
    #[arg(long = "udp-port", value_name = "N")]
    pub udp_port: Option<u16>,
    /// Trust this PEM certificate in addition to the public roots --
    /// an intercepting proxy's CA, typically. Repeatable. Added, never
    /// substituted, the same rule and wording `drt tunnel` uses.
    ///
    /// This is the flag that makes `netcheck` usable on a corporate
    /// network, which is the network whose behaviour is hardest to
    /// guess and where "run netcheck" is most often the advice.
    /// Without it an intercepted `--reflect` fetch fails
    /// `UnknownIssuer` and the TCP half reads "not measured" -- an
    /// honest answer, but not the one the operator can act on.
    #[arg(long = "extra-root", value_name = "PEM")]
    pub extra_root: Vec<std::path::PathBuf>,
    /// Machine-readable output. The default is human text, because the
    /// primary consumer is a person deciding what to do next.
    #[arg(long)]
    pub json: bool,
}

/// Run `drt netcheck`. Reads nothing of the config.
#[cfg(feature = "netcheck")]
pub fn verb(args: &Verb, _config: &drt_config::RootConfig) -> std::process::ExitCode {
    use std::process::ExitCode;
    let Verb {
        stun,
        reflect,
        reflect_at,
        port,
        probe_at,
        pin_source_port,
        udp_port,
        extra_root,
        json,
    } = args.clone();
    // Before the runtime and before any measurement: a wrong path
    // should cost nothing and be named, not surface as a TLS error
    // partway through a diagnostic.
    let roots = match crate::roots::load_roots(&extra_root) {
        Ok(roots) => roots,
        Err(e) => {
            eprintln!("drt netcheck: {e}");
            return ExitCode::FAILURE;
        }
    };
    let ports: Vec<u16> = port.clone();
    let inputs = crate::netcheck::Inputs {
        stun,
        reflect,
        reflect_at,
        port: ports,
        probe_at,
        pin_source_port,
        udp_port,
    };
    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    // One implementation of the measurement order, shared with the
    // `netcheck` config block. The order is not obvious -- the
    // configuration fetch before the measurements, UDP before reflect so
    // STUN's address wins, the inbound probe last because it needs the
    // reflect views -- so having it twice would mean having it wrong
    // once.
    let m = runtime.block_on(crate::netcheck::run(&inputs, &roots));
    // The same leak as `stun`/`relay`/`tunnel`, for the same reason:
    // FM-1, tokio 1.53.1's use-after-free in runtime teardown, and
    // `detect_mapping` resolves through `lookup_host`, so there is
    // always a parked blocking worker to race. See doc/Failure-Modes.md.
    std::mem::forget(runtime);

    let (verdict, why) = crate::netcheck::decide(&m);
    if json {
        print!("{}", crate::netcheck::render_json(&m, verdict, why));
    } else {
        print!("{}", crate::netcheck::render_text(&m, verdict, why));
    }
    // A verdict is a success, `relay` included. Only "nothing could
    // be measured at all" is a failure, and that is the case where
    // there was no network to ask rather than a network that
    // answered badly.
    //
    // `probed_anything` and not `udp_mapping.is_none() &&
    // routable_v6.is_none()`, which is what this was: holding a
    // routable v6 address is read off the routing table and costs no
    // packet, so a machine with v6 whose STUN probes all failed
    // exited 0 while every evidence line that involved asking the
    // network said `not measured`. The exit status is what a script
    // reads, so it has to mean what it says.
    if !m.probed_anything() {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn view_at(dest: &str) -> EdgeView {
        EdgeView {
            edge: "gate".into(),
            port: Some(51823),
            dest: dest.into(),
        }
    }

    /// The false-`connected` guard holds for v6, whose `dest` is bracketed.
    #[test]
    fn contacted_matches_a_v6_vantage() {
        let views = [view_at("[2001:db8::1]:443")];
        assert!(contacted(&views, "2001:db8::1".parse().unwrap()));
        assert!(!contacted(&views, "2001:db8::2".parse().unwrap()));
    }

    /// An address is not a prefix: `10.0.0.1` was not contacted when
    /// `10.0.0.12` was.
    #[test]
    fn contacted_is_not_a_text_prefix() {
        let views = [view_at("10.0.0.12:443")];
        assert!(!contacted(&views, "10.0.0.1".parse().unwrap()));
        assert!(contacted(&views, "10.0.0.12".parse().unwrap()));
    }

    fn public_v4() -> Option<IpAddr> {
        Some(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 7)))
    }

    fn cgnat_v4() -> Option<IpAddr> {
        Some(IpAddr::V4(Ipv4Addr::new(100, 90, 1, 2)))
    }

    #[test]
    fn a_public_address_answering_inbound_is_direct() {
        let m = Measurements {
            observed_address: public_v4(),
            inbound: Some((22, Inbound::Connected)),
            udp_mapping: Some(UdpMapping::Independent),
            ..Default::default()
        };
        assert_eq!(decide(&m).0, Verdict::Direct);
    }

    #[test]
    fn cgnat_is_relay_whatever_else_is_true() {
        // Deliberately stacked in favour of a better verdict: an
        // independent mapping AND a successful inbound connect. CGNAT still
        // wins, because the address is not yours to be reached at.
        let m = Measurements {
            observed_address: cgnat_v4(),
            udp_mapping: Some(UdpMapping::Independent),
            inbound: Some((22, Inbound::Connected)),
            ..Default::default()
        };
        let (v, _) = decide(&m);
        assert_eq!(v, Verdict::Relay);
    }

    #[test]
    fn tcp_independent_udp_symmetric_is_relay() {
        // The trap the spec singles out, and the reason the UDP half is
        // decisive. A verdict read off the TCP columns would say punchable
        // here and be wrong.
        //
        // `tcp_same_source_port` because the fixture is describing a real
        // TCP finding, and endpoint-independent is only a finding when both
        // views came from one pinned source port. Two equal ports from two
        // separate connections would be a coincidence, not a measurement.
        let m = Measurements {
            observed_address: public_v4(),
            udp_mapping: Some(UdpMapping::Symmetric),
            udp_ports: vec![("stun1".into(), 51823), ("stun2".into(), 40119)],
            tcp_same_source_port: true,
            tcp_views: vec![
                EdgeView {
                    edge: "gate1".into(),
                    port: Some(51823),
                    dest: "203.0.113.1:443".into(),
                },
                EdgeView {
                    edge: "gate2".into(),
                    port: Some(51823),
                    dest: "203.0.113.2:443".into(),
                },
            ],
            ..Default::default()
        };
        assert_eq!(m.tcp_agrees(), Some(true));
        assert_eq!(decide(&m).0, Verdict::Relay);
    }

    /// `--json` carries the evidence the text carries, as pairs a script
    /// can read without re-measuring (discofetch `DRT_ASKS.md` §1).
    #[test]
    fn the_json_form_carries_the_evidence_as_structured_pairs() {
        let m = Measurements {
            observed_address: public_v4(),
            udp_mapping: Some(UdpMapping::Symmetric),
            udp_ports: vec![("stun1".into(), 51823), ("stun2".into(), 40119)],
            tcp_same_source_port: true,
            tcp_views: vec![
                EdgeView {
                    edge: "gate1".into(),
                    port: Some(51823),
                    dest: "203.0.113.1:443".into(),
                },
                EdgeView {
                    edge: "gate2".into(),
                    port: None,
                    dest: "203.0.113.2:443".into(),
                },
            ],
            inbound_why: Some("no --port given".into()),
            ..Default::default()
        };
        let (verdict, why) = decide(&m);
        let doc: serde_json::Value = serde_json::from_str(&render_json(&m, verdict, why)).unwrap();
        assert_eq!(doc["schema"], 1);
        assert_eq!(doc["verdict"], "relay");
        let ev = &doc["evidence"];
        assert_eq!(ev["udp"]["mapping"], "symmetric");
        assert_eq!(ev["udp"]["ports"][0]["server"], "stun1");
        assert_eq!(ev["udp"]["ports"][0]["port"], 51823);
        assert_eq!(ev["udp"]["ports"][1]["port"], 40119);
        assert_eq!(ev["tcp"]["views"][0]["edge"], "gate1");
        // Absent is null, never zero: the spec's rule, kept on the wire.
        assert!(ev["tcp"]["views"][1]["port"].is_null());
        assert_eq!(ev["tcp"]["same_source_port"], true);
        // The v6 line's "none routable" and inbound's "not measured".
        assert!(ev["v6"].is_null());
        assert!(ev["inbound"]["results"].as_array().unwrap().is_empty());
        assert_eq!(ev["inbound"]["why"], "no --port given");
        assert_eq!(ev["address"]["cgnat"], false);
    }

    #[test]
    fn an_independent_udp_mapping_with_no_inbound_is_punchable() {
        let m = Measurements {
            observed_address: public_v4(),
            udp_mapping: Some(UdpMapping::Independent),
            inbound: Some((22, Inbound::Timeout)),
            ..Default::default()
        };
        assert_eq!(decide(&m).0, Verdict::Punchable);
    }

    #[test]
    fn hopeless_v4_with_routable_v6_is_v6_direct() {
        let m = Measurements {
            observed_address: Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 5))),
            routable_v6: Some("2001:db8::1".parse().unwrap()),
            udp_mapping: Some(UdpMapping::Symmetric),
            ..Default::default()
        };
        assert_eq!(decide(&m).0, Verdict::V6Direct);
    }

    #[test]
    fn an_absent_edge_port_is_not_measured_never_zero() {
        // The spec's degradation case. One edge rolled the header out and
        // one did not: that is one vantage, which is not a comparison, and
        // must not be reported as agreement.
        let m = Measurements {
            observed_address: public_v4(),
            udp_mapping: Some(UdpMapping::Independent),
            tcp_views: vec![
                EdgeView {
                    edge: "gate1".into(),
                    port: Some(51823),
                    dest: "203.0.113.1:443".into(),
                },
                EdgeView {
                    edge: "gate2".into(),
                    port: None,
                    dest: "203.0.113.2:443".into(),
                },
            ],
            ..Default::default()
        };
        assert_eq!(m.tcp_agrees(), None, "one port is not a comparison");
        let text = render_text(&m, Verdict::Punchable, "x");
        assert!(text.contains("absent (gate2)"), "{text}");
        assert!(text.contains("not a comparison"), "{text}");
    }

    #[test]
    fn an_unmeasurable_network_falls_back_to_relay_and_says_so() {
        let (v, why) = decide(&Measurements::default());
        assert_eq!(v, Verdict::Relay);
        assert!(why.contains("could not be measured"), "{why}");
    }

    #[test]
    fn inbound_connected_from_a_private_address_is_not_direct() {
        // A `connected` against an RFC1918 address means the prober shares
        // a network with the caller, which says nothing about the internet.
        let m = Measurements {
            observed_address: Some(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 4))),
            inbound: Some((22, Inbound::Connected)),
            udp_mapping: Some(UdpMapping::Independent),
            ..Default::default()
        };
        assert_ne!(decide(&m).0, Verdict::Direct);
    }

    /// Both shapes a real machine with routable IPv6 produced, and both
    /// were wrong before. This is the tree being corrected by a network
    /// rather than by an argument, which is what the module header says
    /// will happen first.
    #[test]
    fn a_routable_v6_does_not_override_what_v4_actually_measured() {
        // What `examples/13` runs: a local STUN pair measures the UDP
        // mapping as independent, and no reflect edge answers. The old tree
        // said `v6-direct` — an inference about v6, which is never
        // measured here, beating a measurement of v4 that says punching
        // works.
        let punchable_with_v6 = Measurements {
            routable_v6: Some("2605:59ca:6632:a610::1".parse().unwrap()),
            udp_mapping: Some(UdpMapping::Independent),
            ..Default::default()
        };
        assert_eq!(decide(&punchable_with_v6).0, Verdict::Punchable);

        // What `examples/09` runs: nothing measured at all, on a machine
        // that happens to have v6. The old tree read "no edge answered" as
        // "v4 is hopeless" — because `has_public_v4()` answers false for
        // `None` — and gave its most specific verdict about a network it
        // knew nothing about. Relay is the answer that works everywhere,
        // and not measuring something is not a finding about it.
        let nothing_measured_with_v6 = Measurements {
            routable_v6: Some("2605:59ca:6632:a610::1".parse().unwrap()),
            ..Default::default()
        };
        assert_eq!(decide(&nothing_measured_with_v6).0, Verdict::Relay);

        // But a measured symmetric mapping *is* v4 ruled out, so v6 is the
        // better advice there and still wins over relay.
        let symmetric_with_v6 = Measurements {
            routable_v6: Some("2605:59ca:6632:a610::1".parse().unwrap()),
            udp_mapping: Some(UdpMapping::Symmetric),
            ..Default::default()
        };
        assert_eq!(decide(&symmetric_with_v6).0, Verdict::V6Direct);

        // And CGNAT still outranks everything, v6 included: the address is
        // shared and no v6 finding changes that.
        let cgnat_with_v6 = Measurements {
            observed_address: cgnat_v4(),
            routable_v6: Some("2605:59ca:6632:a610::1".parse().unwrap()),
            ..Default::default()
        };
        assert_eq!(decide(&cgnat_with_v6).0, Verdict::Relay);
    }

    /// The exit status has to mean what it says, on a machine with IPv6.
    #[test]
    fn holding_a_v6_address_is_not_a_measurement() {
        // The shape a real machine produced: routable v6, and every probe
        // that costs a packet failed. Verdict `relay` from ignorance, and
        // the old exit rule called that a success because v6 was present.
        let v6_only = Measurements {
            routable_v6: Some("2605:59ca:6632:a610::1".parse().unwrap()),
            udp_why: Some("no STUN response".into()),
            ..Default::default()
        };
        assert_eq!(decide(&v6_only).0, Verdict::Relay);
        assert!(
            !v6_only.probed_anything(),
            "reading the routing table is not asking the network"
        );

        // Anything that cost a packet is a measurement, whatever it found.
        for m in [
            Measurements {
                udp_mapping: Some(UdpMapping::Symmetric),
                ..Default::default()
            },
            Measurements {
                observed_address: public_v4(),
                ..Default::default()
            },
            Measurements {
                inbound: Some((22, Inbound::Refused)),
                ..Default::default()
            },
        ] {
            assert!(m.probed_anything(), "{m:?}");
        }

        // And the verdict that *does* rest on v6 still reports success,
        // because reaching it needs v4 measured and ruled out.
        let v6_direct = Measurements {
            routable_v6: Some("2605:59ca:6632:a610::1".parse().unwrap()),
            udp_mapping: Some(UdpMapping::Symmetric),
            ..Default::default()
        };
        assert_eq!(decide(&v6_direct).0, Verdict::V6Direct);
        assert!(v6_direct.probed_anything());
    }

    /// A p2p failure's clause: unmeasured says so and gives no verdict;
    /// relay names the carriers; anything better points away from this
    /// side.
    #[test]
    fn a_failure_note_is_a_finding_or_says_it_is_not_one() {
        let nothing = Measurements {
            udp_why: Some("no STUN response".into()),
            ..Default::default()
        };
        assert_eq!(
            failure_note(&nothing),
            "this side's network: not measured (no STUN response)"
        );
        assert_eq!(
            failure_note(&Measurements::default()),
            "this side's network: not measured"
        );

        let symmetric = Measurements {
            udp_mapping: Some(UdpMapping::Symmetric),
            ..Default::default()
        };
        let note = failure_note(&symmetric);
        assert!(note.starts_with("this side's network: relay ("), "{note}");
        assert!(
            note.contains("--fallback <relay> or --relay <relay>"),
            "{note}"
        );

        let punchable = Measurements {
            udp_mapping: Some(UdpMapping::Independent),
            ..Default::default()
        };
        let note = failure_note(&punchable);
        assert!(
            note.starts_with("this side's network: punchable ("),
            "{note}"
        );
        assert!(note.contains("the far side's network"), "{note}");
    }

    /// `--json` says whether anything was measured, so a script can tell
    /// the relay fallback from a relay finding.
    #[test]
    fn json_says_whether_the_verdict_rests_on_a_measurement() {
        let nothing = Measurements::default();
        let (v, why) = decide(&nothing);
        let doc: serde_json::Value = serde_json::from_str(&render_json(&nothing, v, why)).unwrap();
        assert_eq!(doc["measured"], false);
        assert_eq!(doc["verdict"], "relay");

        let symmetric = Measurements {
            udp_mapping: Some(UdpMapping::Symmetric),
            ..Default::default()
        };
        let (v, why) = decide(&symmetric);
        let doc: serde_json::Value =
            serde_json::from_str(&render_json(&symmetric, v, why)).unwrap();
        assert_eq!(doc["measured"], true);
    }

    /// A failed decisive probe says why. Four different problems with four
    /// different fixes used to render identically.
    #[test]
    fn an_unmeasured_udp_mapping_carries_its_reason() {
        let m = Measurements {
            udp_why: Some("could not resolve STUN server address 'stun1.example:3478'".into()),
            ..Default::default()
        };
        let (v, why) = decide(&m);
        let text = render_text(&m, v, why);
        assert!(
            text.contains("udp map    not measured (could not resolve"),
            "{text}"
        );

        // Absent reason, absent parenthetical — no empty "()" to explain.
        let silent = Measurements::default();
        let (v, why) = decide(&silent);
        assert!(render_text(&silent, v, why).contains("udp map    not measured\n"));
    }

    /// The CGNAT rule outranks everything, and until STUN's own answer was
    /// kept it could not fire at all in the only configuration this build
    /// supports — so a machine behind a carrier NAT was told `punchable`,
    /// which is the single most consequential wrong answer this tool can
    /// give. It is what the whole verdict table is ordered around.
    #[test]
    fn a_cgnat_address_from_stun_alone_is_relay_not_punchable() {
        // Exactly the shape a STUN-only run now produces: an endpoint-
        // independent mapping — which on its own reads `punchable` — and
        // the reflexive address the same probes reported.
        let behind_cgnat = Measurements {
            observed_address: cgnat_v4(),
            udp_mapping: Some(UdpMapping::Independent),
            ..Default::default()
        };
        assert_eq!(decide(&behind_cgnat).0, Verdict::Relay);
        assert!(behind_cgnat.is_cgnat());

        // The same mapping on a public address is genuinely punchable, so
        // the assertion above is measuring CGNAT and not refusing all
        // independent mappings.
        let public = Measurements {
            observed_address: public_v4(),
            udp_mapping: Some(UdpMapping::Independent),
            ..Default::default()
        };
        assert_eq!(decide(&public).0, Verdict::Punchable);

        // And the address is now a measurement, so a STUN-only run reports
        // success rather than "nothing could be asked".
        assert!(behind_cgnat.probed_anything());
        let rendered = {
            let (v, why) = decide(&behind_cgnat);
            render_text(&behind_cgnat, v, why)
        };
        assert!(rendered.contains("(CGNAT)"), "{rendered}");
    }

    /// Two vantages are not a comparison, and the line must not pretend
    /// otherwise.
    ///
    /// Each reflect fetch is its own TCP connection with its own ephemeral
    /// source port, so two edges report two different ports on *every*
    /// network. `tcp_agrees` used to read that as `Some(false)` —
    /// "per-destination" — which is a confident statement about a NAT built
    /// on nothing at all, in the module whose first premise is that it does
    /// not do that. Measured live: two fetches to the same edge answered
    /// ports 3075 and 56304.
    #[test]
    fn two_edges_over_two_connections_are_not_a_tcp_comparison() {
        let two_vantages = Measurements {
            tcp_views: vec![
                EdgeView {
                    edge: "gate1".into(),
                    port: Some(51823),
                    dest: "203.0.113.1:443".into(),
                },
                EdgeView {
                    edge: "gate2".into(),
                    port: Some(51999),
                    dest: "203.0.113.2:443".into(),
                },
            ],
            ..Default::default()
        };
        assert_eq!(
            two_vantages.tcp_agrees(),
            None,
            "different ports from different connections say nothing"
        );
        let (v, why) = decide(&two_vantages);
        let text = render_text(&two_vantages, v, why);
        assert!(
            text.contains("separate source ports; not a comparison"),
            "{text}"
        );
        assert!(
            !text.contains("per-destination"),
            "the one answer this must never give here: {text}"
        );

        // Pinned, the same two ports ARE the measurement, and differing
        // ports then genuinely mean per-destination.
        let pinned = Measurements {
            tcp_same_source_port: true,
            ..two_vantages.clone()
        };
        assert_eq!(pinned.tcp_agrees(), Some(false));

        // And pinned with equal ports is endpoint-independent.
        let agreeing = Measurements {
            tcp_same_source_port: true,
            tcp_views: vec![
                EdgeView {
                    edge: "gate1".into(),
                    port: Some(51823),
                    dest: "203.0.113.1:443".into(),
                },
                EdgeView {
                    edge: "gate2".into(),
                    port: Some(51823),
                    dest: "203.0.113.2:443".into(),
                },
            ],
            ..Default::default()
        };
        assert_eq!(agreeing.tcp_agrees(), Some(true));

        // One vantage is never a comparison however it was gathered.
        let one = Measurements {
            tcp_same_source_port: true,
            tcp_views: vec![EdgeView {
                edge: "gate1".into(),
                port: Some(51823),
                dest: "203.0.113.1:443".into(),
            }],
            ..Default::default()
        };
        assert_eq!(one.tcp_agrees(), None);
    }

    /// `direct` was unreachable from the CLI in v0.4.0 — the verdict that
    /// requires an inbound connect, with no flag that could produce one.
    /// `--port` is what closes that, so this asserts the whole path the
    /// verdict now has.
    #[test]
    fn an_inbound_connect_on_a_public_address_reaches_direct() {
        let m = Measurements {
            observed_address: public_v4(),
            inbound: Some((22, Inbound::Connected)),
            inbound_all: vec![(22, Inbound::Connected)],
            ..Default::default()
        };
        assert_eq!(decide(&m).0, Verdict::Direct);
        let (v, why) = decide(&m);
        assert!(render_text(&m, v, why).contains("inbound    port 22: connected"));

        // Refused and timeout match no rule, so they cannot inflate a
        // verdict — only `connected` can, and only behind a public address.
        for r in [Inbound::Refused, Inbound::Timeout] {
            let closed = Measurements {
                inbound: Some((22, r)),
                inbound_all: vec![(22, r)],
                ..m.clone()
            };
            assert_ne!(decide(&closed).0, Verdict::Direct);
        }

        // And a connect observed against a private address means the prober
        // shares our network, which is not reachability from the internet.
        let private = Measurements {
            observed_address: Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 5))),
            ..m.clone()
        };
        assert_ne!(decide(&private).0, Verdict::Direct);
    }

    /// The guard on `tcp_agrees`: two views must be two *destinations*.
    #[test]
    fn two_views_of_one_edge_are_not_an_endpoint_comparison() {
        let twice = |edge: &str| Measurements {
            tcp_same_source_port: true,
            tcp_views: vec![
                EdgeView {
                    edge: edge.into(),
                    port: Some(51823),
                    dest: "203.0.113.1:443".into(),
                },
                EdgeView {
                    edge: edge.into(),
                    port: Some(51823),
                    dest: "203.0.113.1:443".into(),
                },
            ],
            ..Default::default()
        };
        let same = twice("gate1");
        assert_eq!(
            same.tcp_agrees(),
            None,
            "one destination says nothing about endpoint-independence"
        );
        assert_eq!(
            same.tcp_mapping_stable(),
            Some(true),
            "but it does say the mapping held"
        );

        // A mapping that changed between two connections to one destination
        // means no two-edge comparison can ever succeed here.
        let moved = Measurements {
            tcp_views: vec![
                EdgeView {
                    edge: "gate1".into(),
                    port: Some(51823),
                    dest: "203.0.113.1:443".into(),
                },
                EdgeView {
                    edge: "gate1".into(),
                    port: Some(51999),
                    dest: "203.0.113.1:443".into(),
                },
            ],
            ..twice("gate1")
        };
        assert_eq!(moved.tcp_agrees(), None);
        assert_eq!(moved.tcp_mapping_stable(), Some(false));

        // Two distinct destinations are the measurement, and stability is
        // then not the question being asked.
        let two = Measurements {
            tcp_views: vec![
                EdgeView {
                    edge: "gate1".into(),
                    port: Some(51823),
                    dest: "203.0.113.1:443".into(),
                },
                EdgeView {
                    edge: "gate2".into(),
                    port: Some(51823),
                    dest: "203.0.113.2:443".into(),
                },
            ],
            ..twice("gate1")
        };
        assert_eq!(two.tcp_agrees(), Some(true));
        assert_eq!(two.tcp_mapping_stable(), None);

        // And the case the edge NAME would have refused: `NETCHECK-SPEC.md`
        // §2's cheap intermediate is a second listen port on gate1, so two
        // real vantages that both answer `edge: "gate1"`. Keying on the
        // destination takes the measurement; keying on the name would have
        // called it a stability check and thrown it away.
        let two_ports = Measurements {
            tcp_views: vec![
                EdgeView {
                    edge: "gate1".into(),
                    port: Some(51823),
                    dest: "203.0.113.1:443".into(),
                },
                EdgeView {
                    edge: "gate1".into(),
                    port: Some(51823),
                    dest: "203.0.113.1:8443".into(),
                },
            ],
            ..twice("gate1")
        };
        assert_eq!(two_ports.tcp_agrees(), Some(true));
        assert_eq!(two_ports.tcp_mapping_stable(), None);
    }

    /// An edge that did not answer says why, on the line where its absence
    /// shows — the same rule the udp line already follows.
    #[test]
    fn an_edge_that_did_not_answer_says_why() {
        let m = Measurements {
            reflect_why: vec!["https://reflect.example/: rate limited by the edge".into()],
            ..Default::default()
        };
        let (v, why) = decide(&m);
        let text = render_text(&m, v, why);
        assert!(
            text.contains("tcp map    not measured (https://reflect.example/: rate limited"),
            "{text}"
        );
        // A rate limit is silence, not a finding about the network. It must
        // not reach the verdict.
        assert_eq!(v, Verdict::Relay);
        assert!(
            !m.probed_anything(),
            "an edge that refused measured nothing"
        );
    }

    #[test]
    fn every_rule_is_reachable() {
        // A table whose row never fires is a row nobody maintains. Each
        // verdict must be selectable by some measurement set; this fails
        // loudly if a reordering shadows one entirely.
        let cases = [
            Measurements {
                observed_address: cgnat_v4(),
                ..Default::default()
            },
            Measurements {
                observed_address: public_v4(),
                inbound: Some((22, Inbound::Connected)),
                ..Default::default()
            },
            Measurements {
                observed_address: public_v4(),
                udp_mapping: Some(UdpMapping::Independent),
                ..Default::default()
            },
            // v6-direct needs v4 *measured* and ruled out, not merely
            // unmeasured — a private observed address is a measurement.
            Measurements {
                observed_address: Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 5))),
                routable_v6: Some("2001:db8::1".parse().unwrap()),
                ..Default::default()
            },
            Measurements {
                observed_address: public_v4(),
                udp_mapping: Some(UdpMapping::Symmetric),
                ..Default::default()
            },
        ];
        assert_eq!(cases.len(), RULES.len(), "one case per rule");
        for (i, m) in cases.iter().enumerate() {
            let (v, why) = decide(m);
            assert_eq!(v, RULES[i].verdict, "case {i} selected the wrong verdict");
            assert_eq!(why, RULES[i].why, "case {i} matched a different rule");
        }
    }
}

#[cfg(all(test, feature = "stun"))]
mod local_tests {
    /// Whatever the routing table answers is at most one address per
    /// family, and never one a peer could not reach. An offline machine
    /// answers nothing, which is the honest shape and must not panic.
    #[test]
    fn local_addresses_are_at_most_one_per_family_and_never_loopback() {
        let found = super::gather::local_addresses();
        assert!(found.len() <= 2, "{found:?}");
        let v4 = found.iter().filter(|a| a.is_ipv4()).count();
        let v6 = found.iter().filter(|a| a.is_ipv6()).count();
        assert!(v4 <= 1 && v6 <= 1, "one per family: {found:?}");
        for a in &found {
            assert!(!a.is_loopback() && !a.is_unspecified(), "{a}");
        }
    }
}
