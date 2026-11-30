# WireGuard in DRT

**Written 2026-09-06, against `claude/wireguard-gotatun`; revised
2026-09-10 for the userspace mode (issue #27).** What landed, what it
cost, what it does not do yet, and the measurements behind each.

**On hole punching, up front:** what is built is the deployment-side half
— measure our own mapping, be told where a peer is, talk to it — and it is
tested without a NAT anywhere in the path. The punch itself relies on
WireGuard's own handshake retransmission, which is sound and is not
something this repository has measured. §2 is the long version, and it is
the section to read first.

DRT already had a ladder for reaching a host that is not directly
reachable: `netcheck` says what a network can do, `stun` measures the
mapping that decides it, the relay carries what cannot be reached
directly, `turn` carries what a browser needs. Every rung answers the same
question — *can these two hosts exchange packets* — and none of them
answered *and then what*. The answer was a WSS tunnel per TCP connection,
which works, and which puts a relay in the path of every byte.

This is the other answer. Once two hosts can exchange UDP datagrams,
which is exactly what `netcheck`'s `punchable` verdict means, carrying
arbitrary traffic between them is a solved problem, and the solution is
about 4000 lines of very well-studied protocol with no per-stream setup,
no relay in the path, and roaming for free. A deployment gets an address
for a fetchpoint, and `ssh/exec`, `rest` and `listen` reach it with no new
plumbing at all — because it is just an IP address.

---

## surface block

1. What shipped, and how to configure it.
2. The punch, which is the reason the block has a reply queue.
3. What it cost: four measurements.
4. What it does not do.

---

## 1. What shipped

A `wireguard` block, a `drt wg` verb, and a bridge inside `drt start`,
all on [gotatun](https://github.com/mullvad/gotatun) — Mullvad's
maintained fork of Cloudflare's boringtun, MPL-2.0, audited.

The block is `wg-quick`'s field names on purpose. An operator who has
written a `[Interface]`/`[Peer]` pair should transcribe rather than
translate, and a key pasted from one should work in the other:

```lua
return {
  supervisor = "sup.lua",
  wireguard = {
    listen_port     = 51820,          -- required; never 0, see below
    interface       = "drt0",
    address         = "10.9.0.1/24",  -- put on the interface; no `ip addr` needed
    mtu             = 1420,           -- not 1500: WireGuard's overhead is 60-80
    private_key     = { env = "WG_KEY" },  -- or { file = … }, { prompt = "hidden" }, or the key
    stun            = { "stun1.example:3478", "stun2.example:3478" },
    turn_fallback   = true,           -- may be asked to relay; see §2
    queue           = "wg_in",        -- reports land here
    reply_queue     = "wg_out",       -- commands are read here (see §2)
    report_ms       = 10000,
    peers = {
      {
        public_key  = "…base64…",
        allowed_ips = { "10.9.0.2/32" },
        endpoint    = "203.0.113.7:51820",   -- optional; see §2
        keepalive   = 25,
      },
    },
  },
}
```

`drt wg keygen` prints a fresh pair — private key on the first line, its
public key on the second — so setting up a peer never needs
`wireguard-tools` installed, which was the point. `drt wg pubkey` is the
half it cannot give you: a key that already exists, in a secret store or a
`[Interface]` stanza, still has to be nameable to a peer, and this reads one
on stdin and prints its public half. `drt wg check` reads a config, says
what is wrong with it, and stops — everything `drt wg` does before it
touches the interface, so a config can be written and checked on a laptop
and only deployed where the privilege is. It also answers a second
question, in different words, because printing `ok` and then failing to
create the interface is what issue #21 watched happen twice in one
evening:

```
ok:   drt0 on port 51821, 0 peer(s)          -- the config
here: /dev/net/tun: No such file or directory (os error 2). …
here: this process does not hold CAP_NET_ADMIN, …
```

`ok` is the config; `here` is this machine, and **the exit code follows
the config**, because a config is checked where it is written and deployed
where the privilege is, and a laptop with no tun node is not a bad config.
`here` covers the two of the four errnos above that can be established
without creating anything: whether the node opens (which is what returns
`ENOENT` and `EACCES`), and whether `CapEff` carries `CAP_NET_ADMIN`. The
`TUNSETIFF` that returns `EPERM` is also the call that would create an
interface, which is the one thing `check` promises not to do — so the
capability is read from the mask instead of tried. Silence from `here` is
two facts established, not a promise. `drt wg` runs the
device in the foreground and prints the public key, because a peer cannot
be configured without it. Inside `drt start` the same device reports peer
stats on the timer, and endpoint changes and first handshakes as they
happen — polled every 250 ms, because watching a punch means watching for
a handshake that either lands within a second or two or never lands at
all.

**`listen_port` is required and may not be zero.** gotatun answers
`listen_port()` with the port it was *configured* with rather than the one
it bound, so an ephemeral port could not be read back to tell a peer; and
a NAT mapping belongs to a port, so a peer that wants to be reached must
own a stable one. Refused at startup with that reason rather than
defaulted quietly.

**The interface comes up ready.** `address` and `mtu` are set on it and
the link is brought up, so the common case needs no `ip` commands at all.
Without an `address` the interface would appear, hold no address, and stay
down — an interface nothing can use, which is the `wg-quick` work this
block exists to replace.

**The privilege, and the mode that needs none.** Creating the tunnel
interface needs `CAP_NET_ADMIN` (or root) on Linux, root on macOS, and
`wintun.dll` beside the binary on Windows. That is the *whole* privilege:
no kernel module, no `wg` tools, no `wg-quick`, no second daemon.

And it is only the interface. Everything in the punch path -- STUN, the
rendezvous, the punch, the protocol -- was unprivileged all along, and
`CAP_NET_ADMIN` bought exactly one thing: an adapter in the kernel's
stack. `mode = "userspace"` does without the adapter. The device's IP
side, which is a trait, is handed the channel pair the tests already
drive it with, and a TCP/IP stack (smoltcp, pure Rust) sits on the far
end inside the process. Nothing is created on the machine and no
privilege is asked for; the tunnel is reached through two lists instead
of an address:

```json
{
  "wireguard": {
    "mode": "userspace",
    "listen_port": 51820,
    "address": "10.9.0.2/24",
    "private_key": { "env": "WG_KEY" },
    "forward": [ { "bind": "127.0.0.1:2222", "to": "10.9.0.1:22" } ],
    "expose":  [ { "tunnel": "10.9.0.2:22", "to": "127.0.0.1:22" } ],
    "peers": [ { "public_key": "…", "allowed_ips": ["10.9.0.1/32"] } ]
  }
}
```

`forward` is a port on localhost that reaches an address inside the
tunnel -- `ssh -p 2222 127.0.0.1`, with nothing configured on the client.
`expose` is an address inside the tunnel that reaches a local port, and
it exists because the mode is half a product without it: in kernel mode
the kernel delivers `10.9.0.2:22` to the box's own sshd, but nothing
listens inside a userspace stack unless the config says what does. Same
pump, opposite ends. The local address is `bind`, as every other block
spells it; `local`, which the spec first proposed, is a reserved word in
Lua and did not parse.

`mode` is explicit and defaults to `kernel`: a config that did not ask is
not steered into the other mode by a missing privilege. `interface` is
not read in userspace mode. The stack answers on the block's `address`
and nothing else, carries a default route so a peer whose `allowed_ips`
sits outside the prefix still routes (there is nobody to run `ip route
add`), and terminates TCP only -- ssh needs nothing else, and UDP
forwards arrive as their own ask if something needs them.

What a program sees is unchanged. `wireguard_mapping`, `endpoint`, `add`,
`relay`, `remap` behave identically, so a rendezvous program cannot tell
the modes apart from the queue. One addition: `wireguard_forward`, once
per entry at startup, with the address actually bound -- `bind =
"127.0.0.1:0"` asks for an ephemeral port and the report is how a program
learns which. A forward whose dial inside the tunnel fails is a
`wireguard_error` naming the entry, in words that tell "no peer is
allowed it, or its tunnel is down" (the dial timed out, at fifteen
seconds) from "a peer answered, and nothing listens there" (it was
refused).

The pump under it has six rules, stated at the top of
`crates/drt-net/src/userspace.rs` so they are not re-learned: claim first
and splice second, so a refused dial closes the local socket at once;
half-close is real in both directions, so `printf … | ssh` gets its
answer; bytes move only when the stack can take them, 64 KiB each way; a
dead tunnel is a timeout and never a hang; an expose dials lazily, on
the SYN; and a smoltcp listening socket is one-shot, so an expose re-arms
the moment one leaves LISTEN. `drt wg check` says `userspace`, lists what
the mode reaches from the config alone, binds nothing, and prints no
`here:` lines, since it touches neither `/dev/net/tun` nor `CapEff`.

**Proven without privilege.** `a_forward_reaches_an_expose_through_two_userspace_stacks`
runs two userspace devices in one process, a forward on one reaching an
expose on the other: every byte crossed a real handshake and a real
smoltcp connection at each end, and it is the first wireguard test that
moves TCP in CI at all. Beside it: half-close survives, the re-armed
listener takes a second connection, a refused dial is EOF at once, an
unexposed port is answered with a RST rather than black-holed, and the
dead tunnel times out at the stated value. `examples/24-wireguard-userspace`
carries a request end to end in the gate with no `--privileged` -- which
two kernel interfaces on one host cannot do, because the kernel routes
between them directly.

**And it is not the only way that fails.** For a year that paragraph was
attached to *every* error the interface could return, which made two
failures it is false for read as privilege problems (issue #21): a
container started without `--device /dev/net/tun`, already running as
root and told to go and get a capability it held; and `/dev/net/tun` at
mode `0600`, where the process held `cap_net_admin=ep` and a file mode
does not care. The second cost an operator an hour and produced the
conclusion "the capability isn't taking effect", which nearly got a
working design abandoned. Four errnos, four answers, each measured by
making it happen:

| errno | what actually failed | what fixes it |
|---|---|---|
| `ENOENT` (2) | no `/dev/net/tun` | `--device /dev/net/tun`, or `modprobe tun` |
| `EACCES` (13) | the node is there and will not open | its mode — a capability does not override one |
| `EPERM` (1) | the node opened, the kernel refused | this one is `CAP_NET_ADMIN` |
| `EBUSY` (16) | the interface name is taken | `ip link del` the leftover |

An errno outside that table gets **no** sentence rather than a guess. The
asymmetry is the whole point: an errno printed bare is a thing to look up,
and an errno printed under a confident wrong cause is an hour lost.

**Every refusal is at startup**, with the thing that was wrong named: a
key that is not 32 base64 bytes, a CIDR that is not a network, a *network*
address where a host address belongs (`10.9.0.0/24` — the commonest slip,
and it yields an interface that answers to nothing), an endpoint that is
not a `host:port`, a peer with no `allowed_ips` (which can neither be
routed to nor accepted from), one STUN server where two are needed, an
unset environment variable, a port already held, an interface this process
may not create. The two silent failures worth refusing loudest are a
truncated key (a device nobody can reach) and a swapped public and private
key (a device anybody can be), and neither announces itself at run time —
`a_key_that_is_not_a_key_is_refused_by_name`,
`a_config_that_cannot_work_is_refused_before_anything_binds`.

---

## 2. The punch: what is built, and how far it is proven

**Read this section before believing anything about hole punching.**

### What a punch needs, and who does each part

1. **Both peers learn their own public mapped address.** STUN. DRT does
   this — see "the measurement" below.
2. **The mapping must be endpoint-independent.** If the NAT allocates a
   fresh mapping per destination ("symmetric"), the address a STUN server
   saw says nothing about what a peer would see, and no punch is possible
   from that side. DRT classifies this and says so — and when the answer is
   no, there is somewhere to go: the TURN fallback below.
3. **They exchange addresses through a rendezvous.** A program's job, over
   the relay that already exists. **DRT does not do this**, and §4 says so.
4. **Both sides send to each other, repeatedly, at about the same time.**
   This is the punch itself. A's first packet to B's public address is
   dropped by B's NAT (no mapping yet) but creates A's; B's first packet
   then finds A's mapping open. **WireGuard does this by itself**: a peer
   with an endpoint and no session retransmits a handshake initiation
   every 5 seconds for 90 seconds, so once both sides have each other's
   endpoint the simultaneous-open falls out of the protocol's own
   behaviour. This is the property the whole approach rests on, and it is
   WireGuard's, not DRT's.

   One thing the lab run below taught, which explains a punch that
   "succeeds" and then never handshakes: **the far peer's first
   unsolicited probe must be dropped, not answered.** A Linux NAT with an
   *open* INPUT chain confirms the conntrack entry for that probe and then
   remaps the outbound flow off the port STUN measured (51820 became 65038
   in the lab), so the address both sides just exchanged is stale before
   either uses it. A router's default-drop is what makes port preservation
   hold. This is a property of the network in the path, not something DRT
   can arrange.

   A second conntrack finding, from a later run of the same lab, is worth
   knowing because it looks like a DRT bug and is not: **a conntrack entry
   outlives a change to the rule that created it.** A NAT switched to
   symmetric keeps answering the *old* port-preserving mapping for the
   flows it was already carrying — so a device that had measured through
   that NAT reads `punchable` and believes it, correctly, about a NAT that
   no longer behaves that way. In a lab it means rebuilding before the
   symmetric scene. In the field it is a router that changes behaviour
   under load, and it is the clearest argument for `remap` being a command
   a program can issue on evidence rather than a measurement taken once at
   startup: the mapping is not a property of the network, it is a property
   of the network *and* the flows already through it.
5. **Keepalives hold the mapping open.** A punched mapping with no traffic
   closes in tens of seconds. `keepalive = 25` — settable in the config
   and in the same command that sets the endpoint.

### What is actually tested

`crates/drt/tests/wireguard.rs` proves the deployment-side plumbing:

- Two devices carry a real IPv4 packet, both ways, over a real handshake.
- A peer with **no endpoint** is measurably unreachable, and one
  `endpoint` command later the packet arrives and the handshake is
  reported.
- A peer the config **never named** is added at run time and then reached
  — the case a rendezvous actually produces.
- The reports a rendezvous cannot start without survive a queue that has
  not been declared yet, and `report_ms` ticks for a device with no peers
  — both found by the lab run below, both recorded in issue #15.

**Every one of them runs on loopback. There is no NAT in any of them.**
So they test that DRT can be told where a peer is and will then talk to
it. They do **not** test that a hole gets punched through two real NATs,
because nothing in this repository has two NATs to punch through. Step 4
above is WireGuard's well-established behaviour, and it is the step this
repository's own tests do not reach.

Calling this "the hole punch, end to end" — as an earlier version of this
document and its commit message did — was an overstatement. In this
repository it is the deployment-side half, tested without a NAT.

### The measurement, and its honest limit

The `stun` field measures this device's own mapping **on `listen_port`,
immediately before the device binds it**, and reports it as
`wireguard_mapping` with the address to publish and whether publishing it
is worth anything.

This exists because `netcheck --udp-port 51820` **cannot do this job**
once a deployment is running: the device already holds the port, so the
probe cannot bind it, and measuring a different port measures a different
mapping. An earlier version of this document claimed DRT "hands the device
the socket `netcheck` measured". It does not. The UDP side of gotatun's
device *is* a trait, so that remains possible, but what is implemented is:

> measure the mapping of a probe socket on the same local port,
> microseconds before the device binds that port for real.

On an endpoint-independent NAT the external mapping is a function of the
internal port, so the answer holds for the device's own socket. On a
symmetric NAT it does not — which is exactly the case the measurement
reports as `punchable: false`, where the relay is the path and no punch
was ever going to work.

**The report also carries `local`** — this machine's own addresses, one
per family, as a peer on the same network would reach them. The mapped
address is a server-reflexive candidate and nothing else; two machines
behind one router publishing only that must hairpin through it, and
plenty of routers refuse, so two machines on one LAN could not punch to
each other from the report alone (issue #25). `local` is the host
candidate ICE uses for exactly that. It is the address the routing table
picks toward the internet, per family — not an interface enumeration —
so a multi-homed machine reports its primary and no more, and a machine
with no route reports an empty list, never nil. Raw and unfiltered:
whether to publish a LAN address is the program's decision, since it
discloses topology, and `remap` refreshes it along with the rest.

### What a program does with it

```lua
-- Learn where we are, from the deployment itself.
if msg.event == "wireguard_mapping" then
  if msg.punchable then rendezvous_publish(msg.address)
  else use_the_relay_instead(msg.why) end
end

-- The rendezvous answered: here is the peer, and where it turned out to be.
queue.push(wg_out, {
  command     = "add",
  public_key  = their_key,
  allowed_ips = { "10.9.0.2/32" },
  endpoint    = their_address,
  keepalive   = 25,
})

-- Did it work? A handshake is the answer; an endpoint with none is an
-- address nobody answered at.
if msg.event == "wireguard" and msg.peers[1].last_handshake_ms then ... end

-- And if the command was wrong, the program that wrote it is told.
if msg.event == "wireguard_error" then log(msg.command, msg.reason) end
```

**`last_handshake_ms` is an age, and an age is a fact about the moment the
snapshot was sent — do not assume one keeps arriving.** A program that
watches link health by comparing each snapshot's `last_handshake_ms`
against a threshold goes quiet exactly when the link is deadest: with the
peer gone the device eventually stops reporting an age at all, and a check
that reads only the field has nothing left to compare. Convert the age to a
wall-clock time when it arrives, and decide staleness with no snapshot in
hand. discofetch lost an afternoon to this (issue #17), and the shape of
the bug is general: every field here that reports an age has it.

**And pick the threshold above WireGuard's rekey interval.** A live link
re-handshakes about every 120 s and not sooner, so a threshold under that
detects an outage every time WireGuard is merely behaving, and remaps in a
loop. Their floor is 150 s.

`reply_queue` is empty by default: a config that did not ask to be steered
is not steerable, and a queue read by mistake would be a program's own
messages consumed by a subsystem.

**Clearing an endpoint is said out loud** — `clear = true`. The first
version read an absent `endpoint` field as "forget where the peer is",
which made one mistyped field name tear down a working tunnel in silence.

**`remap` is how a machine that moved says so.** `wireguard_endpoint`
reports a *peer* roaming; nothing reported us roaming, so a laptop that
went from home Wi-Fi to a phone hotspot had a published endpoint that was
wrong and no event saying so (issue #17 §2).

```lua
-- The network changed under us. Ask again, and re-join the room.
queue.push(wg_out, { command = "remap" })
if msg.event == "wireguard_mapping" then rendezvous_publish(msg.address) end
```

It re-runs the measurement `start` runs and re-emits `wireguard_mapping`,
with the same caveat about the probe's socket. **It costs a rehandshake**,
and it has to: a mapping belongs to a port, measuring one means binding
the port the running device is holding, so the sequence is suspend,
measure, resume — and `resume` resets every peer's session on purpose. For
the case it exists for that is free, because a device whose network just
changed has dead sessions already. It is a command and not an interval for
the same reason.

One measured detail, in case it ever moves: `suspend` returns *before*
gotatun's I/O tasks drop their sockets — about 6 ms — so `remap` waits for
the port to actually come free (`PORT_RELEASE_MS`) rather than measuring
into "address already in use".
`suspending_gives_the_port_back_and_resuming_takes_it_again` is the test
that pins that behaviour, and it is the one that goes red first if gotatun
changes it.

**Two things that fall out of that window**, both found by driving this
against real NATs (issue #17):

- **A device mid-`remap` holds no socket at all**, for `PORT_RELEASE_MS`
  plus the measurement. Anything that finds a deployment *by its port* —
  `fuser -k`, a health check that probes `listen_port`, a supervisor that
  restarts what is not listening — will miss it and may conclude it is
  gone. Stop and check a deployment by pid.
- **A relayed device stays relayed across a `remap`.** The allocation
  lives on the transport factory, not on the socket pair `suspend` drops,
  so `resume` hands the rebuilt pair the same one. `remap` while relaying
  therefore measures the *direct* path, which is exactly what makes it
  useful there: it is how a program learns the relay is no longer needed.
  Held by the last act of
  `wireguard_traffic_can_fall_back_through_a_turn_allocation`.

**The queue is safe to declare late, and `report_ms` is a clock.** Both
were found the hard way (issue #15), by a rendezvous whose first line
after `queue.declare` was a wait for `wireguard_mapping`:

- Reports that are said **once** — the mapping, a roam, a relay taken or
  lost, a refusal — are held until a push lands, so the mapping is still
  there when a program declares its queue on its second line rather than
  its first. Only the `wireguard` snapshot is dropped on a refused push,
  because the next one carries the running totals. The hold is bounded;
  a queue that stays full is a sizing problem the deployment should see.
- `report_ms` ticks whether or not anything changed, including for a
  device with **no peers at all** — which is exactly the config a
  rendezvous starts from. A program can wait on the queue and get its
  interval. Changes still arrive early, ahead of the timer.

### The examples

`examples/21-wireguard` is everything that needs no privilege — `drt wg
keygen`, the two mirrored peer configs, and the refusals a config earns.
`examples/22-wireguard-interface` is the other half: it brings the interface
up and reads `/sys` to show the kernel really made it with the MTU the config
named, and that it goes away with the process. That one is marked
`needs_privilege` and the gate skips it without `--privileged`, loudly,
because a skip is never a pass.

Neither carries traffic between two peers, and `22`'s README says why: two
WireGuard interfaces on one host have local addresses at both ends, so the
kernel routes between them directly and nothing enters the tunnel. The
packet-crossing is proven in `crates/drt/tests/wireguard.rs` instead, where
the IP side is a pair of channels and no privilege is needed at all.

### When the punch cannot work: the TURN fallback

`punchable: false` is not the end of the road, it is a fork in it. A peer
behind a symmetric NAT can take a **TURN allocation** and publish *that*
address to the rendezvous instead of the measured one. Its WireGuard traffic
then goes through the relay, and the far side never learns the difference:
it has an endpoint, and packets arrive from it.

The program decides, because the program is what read `punchable: false`:

```lua
if msg.event == "wireguard_mapping" and not msg.punchable then
  -- The credential is crypto/turn_credential's; the wireguard block
  -- never holds a TURN secret.
  local c = host.call("crypto/turn_credential", { user = me, ttl = 3600 })
  queue.push(wg_out, {
    command  = "relay",
    server   = "203.0.113.5:3478",
    username = c.username,
    password = c.password,
  })
end

-- What comes back is the address to publish, in place of the measured one.
if msg.event == "wireguard_relay" then rendezvous_publish(msg.address) end
```

`{command = "relay", clear = true}` gives the allocation up again, so a
deployment that later gets a direct path can stop paying for the relay.

**A wrong or expired credential is refused with the wrong code**, and it
is not DRT's to fix: the `turn` crate answers 400 where RFC 8489 §9.2.4
says 401 with a fresh NONCE, so a browser's ICE agent — which retries a
401 and gives up on a 400 — cannot recover from a credential that lapsed.
`doc/TURN-401-Upstream.md` is the brief, and
`a_forged_credential_is_refused_with_the_wrong_code_for_now` is the
tripwire that goes red when upstream fixes it.

**The allocation does not outlive the credential, and nothing warns you.**
The `relay` command carries one username and password, and the refresh
loop inside the TURN client refreshes with that same pair. A
`<expiry>:<user>` credential stops verifying at its expiry, so the first
refresh after that is refused and the allocation — and the tunnel through
it — goes with it. A program that wants a relayed session longer than its
credential's TTL should mint a longer one up front. This follows from the
design and has **not** been measured: the lab run lasted minutes and the
TTL was an hour. Issue #17 §3 tracks making it survivable rather than
merely documented.

**What it costs, and the one flag.** `turn_fallback = true` on the block is
what makes a device able to do this at all, and it is off by default because
it is not free: a device that may relay gives up gotatun's batched
`recvmmsg` read, since a batch parked on the direct socket would starve the
relayed path. A device that will never relay should not pay for the option.

**A relay that fails must not take the tunnel with it.** gotatun's buffered
receive loop is `let Ok(()) = recv_many_from(..) else { return }` — one
error ends that task, silently and for good. A transport that propagated a
failed allocation would therefore kill a device whose direct socket was fine
all along, over a TURN server that restarted. So the transport never
propagates one: it drops the allocation, says so on stderr, keeps reading
the socket, and the drive loop tells the deployment (`wireguard_error`) so
the program can allocate again. The test drives the same path through
`clear` and then sends a packet directly, because both go through the same
drop and the same wake.

**Both paths stay live.** With an allocation installed, sends go through it
and receives listen on the direct socket *and* the relay. That is ICE's own
shape — the direct path is not torn down when a relayed one appears, so a
peer that later becomes reachable directly is still heard. It is also what
the first version got wrong: a receiver parked on the direct socket before
the allocation existed waited there forever while every packet arrived on
the path it was not watching, which showed up as a handshake the far side
answered and this one never heard. The allocation is a `watch` now, so
installing one wakes the receiver.

`wireguard_traffic_can_fall_back_through_a_turn_allocation` proves it end to
end against DRT's own TURN server: an allocation taken with a
`crypto/turn_credential`-shaped credential, a real WireGuard handshake
across it, and a real packet out the far side. Loopback and unprivileged, so
— as everywhere else here — it proves the plumbing, not that it beats a real
symmetric NAT.

### The punch, measured — elsewhere, and in a lab

This section used to say a punch would be proven by "two hosts behind two
different NATs, a rendezvous between them, and a packet across with no
relay in the path", and that until someone ran it the punch was
*plausible on well-understood grounds* rather than measured.

**Someone ran it.** Not here: discofetch drove its own rendezvous program
(`deploy/tunnel/wg-rendezvous.dlua`) against this block, with two hosts in
network namespaces behind two netfilter MASQUERADE NATs and a router with
a default-drop firewall. Recorded in issue #15, scoped in issue #17:

- **Direct, through two NATs, no relay in the path.** Handshakes at 247 ms
  and 1747 ms, packets across both ways.
- **Past a symmetric NAT** (`MASQUERADE --random-fully`), with
  `turn_fallback = true` and a `turn` block serving on the segment: mapping
  classified symmetric from two disagreeing STUN answers, allocation
  taken, handshake at 739 ms, packet across.

That is step 4 of the ladder above, measured, and the TURN fallback
measured as the thing it exists for. It also found two bugs that no
loopback test could have — the dropped one-shot reports and the peerless
device that never ticked — which is the strongest argument that the run
was worth more than the tests here.

**What it still does not settle.** The NATs were netfilter on one
machine, not consumer or carrier-grade hardware on the open internet, so
it says nothing about NAT implementations DRT has not seen, real RTTs,
or the middleboxes between two houses. The conntrack finding in step 4 is
exactly the kind of thing that varies by device. Treat the punch as
**measured against Linux NATs in a lab, and plausible on well-understood
grounds everywhere else** — which is a materially stronger claim than
this document could make a day ago, and still not "it works on your
router".

## 3. What it cost

Four measurements, all from this machine on 2026-09-06.

| | |
|---|---|
| `full` before | 6,153,752 bytes |
| `full` with `wireguard` | 6,535,576 bytes |
| delta | **+381,824 bytes, +6.2%** |
| new dependencies | 105 crates in gotatun's tree, most already here |

**No new C toolchain.** `default-features = false` drops gotatun's
default `aws-lc-rs` for `ring`, which rustls already links. That matters
beyond size: `aws-lc-sys` needs cmake and a C toolchain per target, and
that is what kept `full` off Windows and linux aarch64 at the time --
since ego-transport 0.1.4 nothing in the tree builds it at all. Taking it
on for WireGuard would have spread the problem instead of containing it.

**It cross-compiles to Windows.** `slim,wireguard` for
`x86_64-pc-windows-gnu` with mingw builds clean, which was not obvious
and is the reason Windows is a maybe rather than a no (§4).

**Rust 1.95 is the floor**, from gotatun. Only for this feature: `slim`
and every other profile still build on older toolchains, and a build
without the feature on 1.94 says so precisely —
`gotatun@0.9.2 requires rustc 1.95`. CI's `stable` is well past it.

**The userspace mode, measured 2026-09-10.** The same profile,
`release-small` of `full`, on `x86_64-unknown-linux-gnu` because that
was the toolchain at hand -- the musl static binary the release ships is
smaller in absolute terms, and the delta is what matters:

| | |
|---|---|
| `full` before the mode (`f9e5dfc`) | 8,075,192 bytes |
| `full` with the mode | 8,300,504 bytes |
| delta | **+225,312 bytes, +2.8%** |
| new dependencies | 4 crates: `smoltcp`, `heapless`, `hash32`, `managed` |

Pure Rust, so "no new C toolchain" still holds, and the cross-builds
that carry `wireguard` carry the mode. Inside the `wireguard` feature
rather than a sub-feature of it, on purpose: a `wireguard-userspace`
nobody enables is the mode nobody has, and the user who needs it is the
one holding the release binary.

**And it works.** `crates/drt/tests/wireguard.rs` runs two devices in one
process — two loopback UDP sockets, a real handshake, a real IPv4 packet
in one end and the same bytes out the other, in both directions. Nothing
below the tunnel is mocked: if the handshake or the cryptokey routing
were wrong, no packet would arrive.

That test needs no privilege, which is the whole reason gotatun was worth
choosing over linking a tunnel daemon. Its `Device` is generic over
**both** transports:

- The **UDP side** is a trait, so DRT can hand the device the socket
  `netcheck` measured rather than have it bind its own behind our back
  and get a different mapping.
- The **IP side** is a trait, so `drt start` gives it a kernel interface
  and the tests give it a pair of channels. Same device, same code path,
  proven in CI.

A second test covers the punch itself: a peer with no endpoint is
measurably unreachable, one `endpoint` command later the packet arrives,
and the report shows the handshake —
`a_peer_with_no_endpoint_is_unreachable_until_the_endpoint_command_arrives`.

---

## 4. What it does not do

- **A device built with no peers does not route.** Measured on gotatun
  0.9.2: build one with an empty peer list, add a peer at run time, send
  to its allowed IP, and nothing leaves; add any peer at build time and
  the identical runtime add works. That is exactly the config a
  rendezvous writes, so `apply` forces the connection to rebuild when the
  first peer arrives, and
  `a_peer_the_config_never_named_can_be_added_and_then_reached` holds the
  fix in place. Worth reporting upstream; the workaround costs nothing,
  since a device with no peers has no session to tear down.

- **No rendezvous.** §2 step 3 is a shape, not a service. The exchange is
  a program's, over the relay.
- **No route management, but no longer in silence.** DRT creates the
  interface, gives it the `address` and MTU the block names, and brings it
  up — so the common case (one subnet of peers, routed by the address's own
  prefix) works with no `ip` commands at all. A second address, or a route
  to something outside that prefix, is still `ip addr add` /
  `ip route add` -- in kernel mode. The userspace stack carries a default
  route of its own, and its warning is about a `forward.to` no peer is
  allowed instead; that is not a position on whether DRT owns kernel
  routes.

  What changed is that a peer whose `allowed_ips` no route will reach is
  **named at startup**, with the command that fixes it. That case — a
  tunnel that comes up, reports a handshake, and silently carries nothing —
  is the one this gap actually produces, and both numbers are in the config,
  so it can be a sentence instead of an afternoon with tcpdump. A warning
  and not a refusal: a hub whose whole job is to reach subnets outside its
  own prefix is a legitimate config, and it works the moment the route
  exists.

  Real route management means netlink on Linux, `PF_ROUTE` on macOS and the
  IP Helper API on Windows — three implementations, which is why `wg-quick`
  is a per-platform shell script. Not started, and it should be a decision
  about whether DRT owns routes at all rather than a drive-by.
- **No SOCKS, no UDP forwards.** The userspace mode (§1) is a forward
  list, because that is `ssh -p 2222 127.0.0.1` with no client
  configuration; SOCKS5 is additive later on the same stack, and UDP
  forwards arrive as their own ask. The kernel mode still wants
  `CAP_NET_ADMIN`, and that is now a choice rather than the only option.
  That was §8's "reliable stream over the UDP hole" from
  `doc/Ask-Discofetch-Reply.md`, answered with WireGuard instead of QUIC.
- **On Windows, in userspace mode.** `drt_windows_x86_64.exe` (the
  `windows` profile, `full` minus `exec`) carries `wg` and the
  `wireguard` block, and the examples gate drives the userspace example
  on a Windows runner before the binary ships. `wintun.dll` beside the
  binary is a kernel-mode need only: the userspace mode makes the
  artifact useful without it. `doc/Platforms.md` has the state of that.
- **Not in `wasi` or `web`.** Neither has a tunnel interface, and the
  wasm targets have no threads to drive one.
