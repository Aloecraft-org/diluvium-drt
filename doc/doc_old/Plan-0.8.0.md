# 0.8.0: SSH in a browser, and the core it runs on

**Status:** the plan of record for the release after `0.7.0`. Written
2026-09-24 from a planning session with the owner; the decisions in §0.1
are the owner's, the measurements are this session's, and each one names
how it was taken so it can be re-taken rather than trusted. Nothing in
§3 or §4 is built yet except where §7 says so.

The headline is **SSH from a stock browser to a fetchpoint behind NAT**,
end to end: the SSH session runs in the page, so neither the relay nor
Discofetch ever holds plaintext. Everything else here either serves that
or rides along because it is small and ready.

## 0. What ships

| § | what | why it is here |
|---|---|---|
| §1 | **diluvium 0.17.1** (dv ABI 2) with `numeric` on in `full` and `web` | the core has moved two minors; the bump is proven locally and small |
| §2 | **SSH in the browser, over the relay** | the headline; works today's relay and device unchanged |
| §3 | **The WebRTC host** (str0m, in `full`), at least to the browser client's M0 | the direct path; relay stays the fallback |
| §4 | **Stock WireGuard interop in CI** | nothing tests DRT's WireGuard against anyone else's |
| §5 | Deferred to 0.9: pool depth, HTTP ingress on the relay, the key as a WebSocket subprotocol, Wisp over the relay | each edits frozen code (`doc/Plan-2026-09.md` §0.2) |

### 0.1 Decisions, by the owner, 2026-09-24

- **Browser SSH is the point of the release.** The native side stays stock
  `ssh`/`rsync`/`sftp` with `ProxyCommand="drt tunnel …"`; there is no
  native `drt ssh` verb, because there is nothing for one to add.
- **Browsers get no TURN.** When there is no direct path, the fallback is
  Discofetch plus `drt tunnel`, i.e. the relay.
- **WebRTC goes into `full` now**, on the library this session judged best
  (str0m, §3.1), and moves out to a plugin once plugins land. This is the
  owner's waiver of `doc/Plan-2026-09.md` §0.2's 1 MB rule for this
  dependency, at the measured +2.78 MB.
- **`numeric` is on** in the profiles that carry the core's numeric tier.
- **RSA is in** the browser SSH client.
- **Auth is a key generated in the page, or a password.** FIDO/WebAuthn
  is the goal and comes after the Discofetch launch.
- **The SSH page is one static HTML file** for now, embedded in other
  places later.
- **The browser access client** (Scramjet, AGPL) is built in another
  session. DRT owns the wire it speaks to the host: `doc/BrowserAccess.md`
  and its test vectors.

---

## 1. The core: diluvium 0.17.1, dv ABI 2, `numeric`

DRT 0.7.0 embeds diluvium `v0.15.1` (`7f952d8`, ABI 1). `v0.17.1`
(`d8497b0`) is ABI 2; its tree is 0.16.0's, which is where the ABI moved.
Diluvium's `main` was exactly `v0.17.1` on 2026-09-24, and its changelog
says the ABI 3 work reaches `main` when 0.18.0 ships.

**Measured on a trial bump** (`cargo update -p diluvium --precise d8497b0`,
since reverted): it builds; the workspace tests pass except the two guards
built to catch exactly this (`version_first` in
`crates/drt-swarm/tests/diluvium_engine.rs` asserting ABI 1, and
`the_hard_coded_core_facts_agree_with_the_changelog`); the examples gate
on `--features full` is 24 ok, 1 failed (`00-install-methods`, whose
`expected.txt` says `dv_abi: 1`), 2 skipped (network, privilege).

The work:

1. **Pin the tag**: `diluvium = { git = …, tag = "v0.17.1" }` in the
   workspace `Cargo.toml`. It follows the default branch unpinned today,
   and once 0.18.0 lands a routine `cargo update` would pull ABI 3.
2. **`DILUVIUM_VERSION` to `"0.17.1"`** (`crates/drt/src/cli.rs:129`).
   Found by the trial: the binary would otherwise report
   `diluvium_version: 0.15.1` over a 0.17.1 core. 0.17.1 has no
   `dv_version()`, so this stays hard-coded, and the changelog test is
   still what keeps it honest.
3. **`features` read from the core.** `diluvium::library_features()`
   answers `dv_features()`; the four `CORE_FEATURES_*` tables and their
   `TODO(A0)`s go. Measured answers: `regex, json, msgpack, snapshot`,
   plus `numeric` with the feature on.
4. **`numeric` on** in `full` and `web`, through the `diluvium` crate's
   `numeric` feature. Measured: +75 KB stripped on a minimal native
   embedder (858 KB → 933 KB). The `web` cost is not measured yet and is
   measured before this lands, on the wasm artifact itself.
5. **Ignore `dv_build()`.** It returns a hard-coded 13 and upstream lists
   it as a known issue.
6. The two guard tests, `00-install-methods/expected.txt`,
   `doc/Release.md` §"The dv ABI rule" (the number moves; the rule does
   not), and the changelog entry.
7. Optional, and 0.8.1 if it is not ready: the `TODO(A0)` in
   `drt_hostcall::to_wire`, handing a connector's column to
   `dv_array_adopt` instead of copying it.

**Upgrade notes for the changelog** (from diluvium's own 0.16.0 entry):
snapshots taken under ABI 1 do not restore under ABI 2, so a deployment
holding hibernated instances drains or replays them first; `tostring` of a
table, function or coroutine prints `table: #N`, not an address; `pairs`
over object keys visits them in creation order. That is a guest-visible
change and a snapshot break, which is why this is 0.8.0 and not 0.7.1.

## 2. SSH in the browser, over the relay

```text
browser page (russh in wasm) ──wss /s/<label>──┐
                                               ├─► relay (unchanged) ◄── device: drt tunnel --park … --to 127.0.0.1:22 ──► stock sshd
ssh -o ProxyCommand="drt tunnel wss://…/s/…" ──┘
```

**One parked device serves both kinds of caller, and neither the device
nor the relay changes.** The page sends exactly the bytes a `ProxyCommand`
does. The relay already accepts a browser: binary frames only
(`crates/drt-net/src/relay.rs:436`), no subprotocol or Origin requirement, and
`?k=` is the one way a browser can present the key, since it cannot set
`Authorization` on a WebSocket.

### 2.1 The client

russh 0.63.1 (already in the lockfile) on its `ring` backend, compiled to
`wasm32-unknown-unknown`, driven over a WebSocket byte stream, with
xterm.js in raw mode. It lives in this repository as an Apache-2.0
module, so the AGPL browser access bundle can import it and not the
other way round.

**Measured** (a probe that really performs kex, password and key auth,
pty, shell, data and resize, so nothing is dead-code-eliminated; built
`opt-level = "z"`, fat LTO, then `wasm-opt -Oz`):

| part | raw | gzip |
|---|---|---|
| SSH client, Ed25519 | 920 KB | 338 KB |
| + RSA (in, per §0.1) | +85 KB | +32 KB |
| xterm.js 6.0 + css + fit addon | 497 KB | 124 KB |

**The single HTML file** carries the wasm as base64 of its gzip and
unpacks it with `DecompressionStream`: ~990 KB on disk with RSA, ~497 KB
over the wire when served gzipped. Plain base64 of the raw wasm is
~1.84 MB and ~620 KB. The page's own code and wasm-bindgen's glue are not
in those numbers.

### 2.2 What the page must do that `ssh` does for free

- **Host key trust**: trust on first use, kept in IndexedDB, and an
  optional pinned fingerprint in the link's fragment that must match.
- **Auth**: an Ed25519 key generated in the page (the user adds its public
  half to `authorized_keys` once), or a password. Keyboard-interactive is
  not built; nothing in 0.8.0 needs it.
- **Retry a 1013.** The device keeps one parked leg and re-parks after a
  claim (`tunnel.rs:685`), so two claims at once give one of them close
  1013 until the pool depth in §5 exists. The client retries with backoff.
- **Keepalive**, so the relay's idle close never ends a quiet session. An
  SSH keepalive, but on the page's timer: russh's own timers are
  `tokio::time`, which panics on `wasm32-unknown-unknown` (no clock std
  can reach), so the module runs none and exposes `keepalive()`.

**The link**: `https://<page>/ssh.html#url=<claim URL>&user=<name>&hostkey=SHA256:…`,
where the claim URL is the one `ProxyCommand` dials,
`wss://<relay>/s/<label>?k=<caller key>`. The fragment never reaches
whoever serves the page.

**The CI gate**: one job, one stock OpenSSH `sshd`, one relay, one parked
device; (a) stock `ssh` over `ProxyCommand`, (b) the page in Playwright
running a command and a resize, (c) both at once on one label, which is
the 1013 case.

## 3. The WebRTC host

The direct path: a browser and the DRT host connect over a WebRTC data
channel, signalled through Discofetch room presence, and the host carries
TCP streams to a locally configured scope using Wisp v1. The DRT side of
the spec is `drt-browser-access-spec.md`; the wire both sides implement
is **`doc/BrowserAccess.md`**, with test vectors both test suites load.
"Browser access" is a working name and is not in any public name here.

SSH joins it as one scope entry, `ssh://127.0.0.1:22`: the page opens a
Wisp stream instead of a relay leg, and nothing else about the SSH client
changes. The relay is the fallback when ICE fails.

### 3.1 The library: str0m 0.23, pure-Rust crypto

Both candidates were linked into a real `full` build answering an offer
with static ICE credentials on one muxed UDP socket and two negotiated
data channels (`--profile release-small`, x86_64 Linux gnu):

| | binary | added | added, gzip |
|---|---|---|---|
| `full` today | 8.78 MB | | |
| webrtc-rs 0.17 | 11.06 MB | +2.27 MB (+26%) | +0.99 MB |
| **str0m 0.23, `rust-crypto`** | 11.56 MB | **+2.78 MB (+32%)** | +1.26 MB |

str0m, although it is the larger:

- **The spec's socket model is its native model.** Every browser session
  answers to the same static host ufrag on one UDP socket.
  `Rtc::accepts` checks the local *and* the remote ufrag of a binding
  request, a binding response by transaction id, and DTLS by source
  address (`is-0.11.0/src/agent.rs:1089`), so routing is "offer the packet
  to each session until one accepts it". webrtc-rs's `UDPMuxDefault` keys
  on the local ufrag alone (`webrtc-ice-0.17.2/src/udp_mux/mod.rs:148`),
  so every session would collide on one connection, and its `UDPMux`
  trait is only ever asked for the local ufrag, so fixing that is a
  replacement mux.
- **No SDP on the host.** The direct API builds a session from the
  browser's record: `set_remote_ice_credentials`,
  `set_remote_fingerprint`, `add_remote_candidate`, `start_dtls(false)`,
  `start_sctp(false)`, `create_data_channel` with a negotiated id. The
  host never writes an answer, which is what the spec's "no answer round
  trip" means.
- **DRT owns the socket.** Server-reflexive candidates are only useful if
  they are the mapping of the socket the sessions use, so STUN gathering
  happens on that socket, in DRT, with `ego_transport::stun`'s sans-IO
  codec. It is also what lets the tests run without a network.
- When answering an `actpass` offer it takes `passive`
  (`src/change/sdp.rs:767`), which is the role the wire doc fixes.
- MIT OR Apache-2.0 throughout (str0m, `is`, `str0m-proto`,
  `str0m-rust-crypto`, `dimpl`), and pure Rust, so it builds on every
  release target with no cmake. It has no `ring` backend, which is most
  of why it costs 0.5 MB more: its crypto duplicates what `ring` already
  provides in the binary.
- The webrtc-rs in the lockfile is 0.17, pinned there by ego-transport,
  while upstream is at 0.21 (2026-09-19): adopting it would be adopting an
  old line.

### 3.2 Shape in DRT

A crate and a block, in the arrangement `turn` and `wireguard` already
have:

- **`crates/drt-rtc`**: the presence record codec, the Wisp v1 codec, and
  the host: one UDP socket, one `str0m::Rtc` per browser session, the
  Wisp server, and the TCP splice. Payload bytes never pass through Lua.
- **The `webrtc` block** (placeholder name, §6) served by `drt start` on
  its own runtime thread, with a report queue and a command queue:
  - reports `webrtc_record` (the host's own presence record, re-sent when
    a STUN answer changes its candidates), `webrtc_session`
    (`connected`, `closed`) and `webrtc_stream` (open, close, bytes each
    way, reason; never payload);
  - takes `{command = "open", peer, rtc}` and `{command = "close", peer}`.
- **Signaling is the program's**, over `rest`, exactly as WireGuard's
  rendezvous is (`doc/WireGuard.md` §4: "the exchange is a program's").
  The block never learns Discofetch's API, so the API can change without
  a DRT release, and the room credential lives where the program's
  secrets already do. This is the spec's M3 ("a dlua program on stock
  DRT") from the start.

### 3.3 Milestones

| | DRT | with |
|---|---|---|
| **M0** | record + Wisp codecs against the vectors; the host with a static scope from the block; a native str0m test client playing the browser (open, echo, out-of-scope refused, two concurrent sessions); a Chromium check that a locally built answer connects | the client's M0 (raw Wisp over the data channel, one page), against the mock signaling server |
| M1 | the policy hook: a CONNECT is asked of the program in the relay's `admit` shape before any TCP; audit events; the scope as a capability grant, so a buggy hook still cannot reach past it | client M1 (Scramjet) |
| M2 | limits, a node per session (the socket connector's `vital` / `transfer` handles), presence refresh, the spec's six tests | client M2 |
| M3 | SSH as a scope entry; the three-way CI job from §2.2 gains a fourth leg, the page over WebRTC | |
| M4 | the signaling program packaged for dollup | Discofetch service type |

**0.8.0 needs M0.** M1 onward ship when they are ready, in 0.8.x.

### 3.4 Things the spec leaves to be said

- **The scope must be checked after resolution too.** Scope matches a
  hostname string and the host resolves it afterwards, so a listed name
  that resolves to loopback, link-local or cloud metadata would get
  through. Unlisted special-purpose addresses are refused on the resolved
  address, as `connectors.rest` already does for the same reason.
- **A new capability, not a wider socket connector.** The socket
  connector deliberately has no `connect`, and a shipped connector's
  behaviour is not changed (§0.2 of the September plan). Outbound connect
  on a guest's behalf is its own grant.
- **Discofetch can intercept a session.** The fingerprints travel in
  presence, so whoever controls signaling could swap them; that is
  WebRTC's usual trust model. SSH still verifies its host key end to end,
  but a plain `http://` scope entry has nothing above it.
- **Host candidates publish the host's LAN addresses to the room.** A
  block setting publishes only server-reflexive candidates; the cost is
  that two machines on one LAN then connect through their router's
  public address, which only works where the router hairpins.

## 4. Stock WireGuard in CI

A Linux job with `wireguard-tools` and `wireguard-go` (or the kernel
module on a runner with `CAP_NET_ADMIN`) handshakes a stock peer against
DRT's userspace mode and carries traffic both ways. Tests only; no edit
under the WireGuard code. If it finds an incompatibility, that is the
release's first fix.

## 5. Deferred to 0.9, and why

Each of these edits code `doc/Plan-2026-09.md` §0.2 froze:

- **Pool depth on the device** (N parked legs), which ends the 1013 retry
  and is what makes serving a website through a fetchpoint reliable.
- **Hostname-routed HTTP ingress on the relay**, SNI passthrough so TLS
  stays end to end, and a way to admit anonymous visitors per label.
- **The key as a WebSocket subprotocol**, so a browser's key is not in the
  relay's request line.
- **Wisp over the relay**, which would give browser access the same
  fallback SSH has.
- **WebRTC as a tunnel carrier** (`webrtc://` in `drt tunnel`), with
  authenticated signaling rooms.

## 6. Open questions

- The `webrtc` block's name and its event names are placeholders until
  the owner confirms them; nothing public is named "browser access".
- Discofetch's real join and presence shapes, and whether presence is
  pushed or polled. M0 uses the mock in `doc/BrowserAccess.md` §7.
- Whether the SSH page's direct path imports the browser access client's
  connection module or carries its own (the answer decides whether the
  single HTML file stays single).
- Multiple services on one host socket, or one socket per service.
- Session caps: the host's `max_sessions`, Discofetch seats, or both.

## 7. Status

- 2026-09-24: this plan; `doc/BrowserAccess.md` and its vectors
  (`crates/drt-rtc/vectors/browser-access-v1.json`).
- 2026-09-24, **M0 (DRT side) done**, on `claude/drt-dlua-ssh-tunnel-cdflop`:
  - `crates/drt-rtc`: record and Wisp codecs against the vectors; the host
    on str0m with a static scope; `tests/host.rs`, a native client playing
    the browser: a scoped round trip, refusals before any connection
    (out of scope, a name for a literal, UDP, stream 0), two sessions on
    one socket, a session close closing its TCP socket, bad and duplicate
    records refused by name, and a 4 MiB download intact through str0m's
    128 KiB buffer.
  - The `webrtc` block in `drt start` (`crates/drt/src/webrtc.rs`), in
    `full` and in CI's lone-feature matrix; `identity_file` resolves
    against the config. The loader corpus snapshots each gained exactly
    `webrtc: None`.
  - **Chromium accepts a locally built answer** from the host's static
    record: `browser-check/check.mjs`, three sessions at once through one
    host socket and one host ufrag, each echoing through a Wisp stream,
    each with a record carrying no candidates. `check.mjs --drt` passes the
    same through `drt start`, `host.dlua` signaling over `rest` to
    `mock.mjs`.
  - Not proven: anything across a NAT (everything ran on one machine),
    and server-reflexive gathering against a real STUN server (the code is
    there; no test reaches one). Both need the browser client and a
    Discofetch room, which is the next pairing.
- 2026-09-24, **§1 done**: the pin names `tag = "v0.17.1"`; `numeric` is a
  `drt` feature in `full` and `web`, through `drt-swarm`'s; `buildinfo`'s
  `features` is `dv_features()`; `DILUVIUM_VERSION` is `0.17.1`; the
  config's numeric bounds reach the core and the fast-tier flag is the
  core's. The tree is `0.8.0` with an unreleased changelog entry, so dev
  builds from here are `v0.8.0-dev.N`. Measured: `numeric` costs the
  browser module +123.5 KB (3,284,888 → 3,408,417 bytes; +26.8 KB
  gzipped), `release-small`, wasi-sdk 27. Verified: both test suites, the
  native gate on `full`, the Chromium gate (12 ok, REPL parity included)
  and the wasmtime gate on `wasi` (10 ok). Item 7 (`dv_array_adopt` in
  `to_wire`) is not done and moves to 0.8.1 unless it is ready first.
- 2026-09-24, **PR #37's CI overflowed a 2 MiB test thread** in the 4 MiB
  download test. str0m's `Rtc::do_poll_output` recurses once per SCTP
  packet it hands to DTLS (24.7 KB a frame in debug), and the host ran on
  its caller's stack. Fixed in `f81dc97`: the host runs on its own thread
  with a 16 MiB stack, and the test drives its client from 512 KiB so it
  keeps proving the depth never lands on the caller. Worth an upstream
  issue: the recursion should be a loop.
- 2026-09-24, `sockets.rs`'s pin guard: acceptance 13 (a hibernated
  service keeps its socket and queue handles across a whole-instance
  snapshot, §3.5 of the 0.7.0 plan) re-proved on `d8497b0` and
  `DILUVIUM_VERIFIED` moved to it.
- Decisions made while building, per `doc/Plan-2026-09.md` §0.2:
  - `numeric.max_elements = 0` is withheld from the core rather than
    passed as dv's "no limit" 0; a known issue in the changelog, and an
    upstream ask for a sentinel.
  - `features` is reported in the core's own order, not sorted: `dv.h`
    fixes that order so two builds' strings compare directly.
  - The M0 rehearsal deployment lives in `crates/drt-rtc/browser-check/`,
    not `examples/`: `examples/` is a declared human surface, and a config
    there must join the loader corpus. It becomes an example when the
    signaling program is packaged (M4).
  - The spec's 1 MiB high-water mark is 96 KiB with a 32 KiB low-water
    mark, because str0m refuses writes past 128 KiB buffered.
  - UDP `CONNECT` is refused with `0x48`, the one departure from Wisp v1.
  - A browser must cap its wait for ICE gathering; the check uses 2 s.
- 2026-09-24, **§2 built, not yet in CI**:
  - `crates/drt-ssh-web`: russh 0.63.1 (`ring`, `rsa`) for
    `wasm32-unknown-unknown` behind `Ssh.connect / authPassword / authKey /
    shell / write / resize / keepalive / close` and `generateKey`. The
    host key is decided between key exchange and authentication: a pin
    that does not match fails the connect before anything authenticates.
    Every dependency is wasm-only, so native russh's features are
    unchanged.
  - `crates/drt-ssh-web/page/`: `ssh.html`, one file with xterm.js 5.5 and
    the module inlined (gzip, then base64). TOFU host keys and the page's
    own key live in IndexedDB; a close 1013 is retried with backoff.
    `script/drt-ssh-page.sh` builds it. Measured: 861,091 bytes on disk,
    472,562 gzipped; the module inside is 956,993 bytes.
  - `page/e2e.mjs` is the §2.2 gate: stock OpenSSH 9.6 sshd, `drt start`
    as the relay, `drt tunnel --park`, then stock `ssh` over
    `ProxyCommand`, the page signing in with a pinned key, a resize, a
    second page and stock `ssh` at once beside the open session, a wrong
    pin refused with nothing authenticated, TOFU shown and accepted, and
    `exit 3` reaching the page. **All 7 passed**, with the harness and
    sshd running as root.
  - Found since that pass, and fixed, and re-run through the page on
    2026-09-24 (see the entry below):
    the connect's failure paths dropped the socket's Rust handlers while
    the socket could still fire, so Chromium threw "closure invoked after
    being dropped" on a refused pin. The socket and its handlers are now
    one value that detaches them on drop, and the e2e gained an eighth
    check, that no page raised an uncaught error.
  - **The gate needs a root sshd.** An unprivileged OpenSSH cannot give a
    pty to the `tty` group or write login records, and closes every pty
    session; shown with stock `ssh -tt`, so it is sshd, not the page.
    `e2e.mjs` runs sshd through `sudo -n` when it is not root, with
    `UsePAM yes`, because a root sshd without PAM refuses a locked
    account and a fresh CI user's is locked.
- 2026-09-24, **browser access signaling moves to a socket** (the owner
  took it into 0.8.0):
  - `connectors/ws` is the `ws` connector, in `full`, under `rest`'s
    origin allowlist. It allows `wss://` only, with plain `ws://` to
    loopback alone, because the advertise token rides the upgrade.
  - `stdlib:browser-access` (`crates/drt/src/stdlib/browser_access.dlua`),
    carried in the binary, holds the socket.
  - `webrtc.stun_refresh_s` defaults to 25 s, the old constant, at the
    owner's word. `open`'s `peer` is capped at 64 bytes.
  - Amended to discofetch 36ad148: close codes 4000–4099 end the host
    (4001 replaced, 4003 credential refused), and there is no `answer`.
    The API adopts the §2 record and its limits, so there is no `v` bump.
  - The contract's seven host tests, plus a redial on any other close,
    pass in `crates/drt/tests/signal.rs`,
    against a `wss://` stub with the native client as the browser.
  - Not proven: the real API (not live yet), and a browser rather than
    the native client on this path.
  - Decisions:
    - `browser_access.signal` is `args.signal`, because args are flat.
    - `record` goes out as an object spliced from the host's own text, and
      comes in as an object or text. dlua's JSON turns `[]` into `{}`, so
      an object is rebuilt field by field.
    - A close in 4000–4099 ends `drt start`.
    - Reconnect policy is the program's, not the connector's: the
      connector reports how a connection ended and never redials.
- 2026-09-24, **the browser half ships as a library** (the owner asked
  for it with every dev build). Discofetch had read `drt_web.tar.gz` as
  the browser client's transport; it is the dlua runtime for a page and
  has no network connectors, and the browser half of
  `doc/BrowserAccess.md` needs none: it is the browser's own
  `RTCPeerConnection`.
  - `crates/drt-rtc/client/drt_browser_access.js` and `.d.ts`, one ES
    module with no dependencies, lifted from what `check.mjs` proved.
    §9 of the wire doc is its contract.
  - `check.mjs` now drives the shipped file. Per session: an echo, 1 MiB
    through Wisp credit intact, and an out-of-scope connect refused with
    `0x48`. It passes against both the `drt-rtc` example host (three
    sessions) and `drt start` (two).
  - The gate is `script/browser-access-client.sh`, run by CI (`--drt`)
    and by the release's `build-client`, dev builds included, which
    attaches the two files.
  - Not proven: the library against the real Discofetch API, and the
    whole path with `stdlib:browser-access` doing the signaling, since
    `signal.rs` plays the browser with the native client.
- 2026-09-24, **§2 finished: gated in CI and shipped.**
  - The page is rebuilt from the fixed module, and `e2e.mjs` passes all
    eight checks, twice, including "no page raised an uncaught error",
    which the page built before the fix fails with "closure invoked
    recursively or after being dropped".
  - `script/drt-ssh-page-gate.sh` builds the page and `drt`, then runs
    the gate. CI's `ssh-page` job runs it on every push; the release's
    `build-ssh-page` runs it, dev builds included, and only then attaches
    `ssh.html`. Publish requires it.
  - Proven here as root only. On a runner the gate runs as `runner` and
    starts sshd through `sudo -n`, with `UsePAM yes` for the locked
    account: that path is exercised first by CI.
- 2026-09-25, **the determinism corpus** (`tests/determinism/`), run by
  the native, wasmtime and Chromium gates through a new `EXAMPLES_DIR`,
  and natively on `slim` too. What it measured:
  - diluvium's numeric corpus is bit-identical through `drt` on native
    `full` and in Chromium (`web`), 103 of 103 lines.
  - `02-exact` agrees on all four builds: native `full` and `slim`,
    `wasi` under wasmtime, `web` in Chromium.
  - Two things hold only with `numeric`, by the core's design: `math`
    and `^` (native `slim` differs from the rest in one bit of
    `math.atan(π)`), and iteration over table and function keys (a
    rotation between builds with and without the feature).
  - Hibernation changes iteration over table and function keys: the
    snapshot does not carry key identities. Pinned by a twin test in
    `crates/drt-swarm/tests/swarm.rs`; `doc/Snapshot-Identity-Upstream.md`
    is the report.
  - `json` turns `-0.0` into the integer `0`; pinned in `02-exact`.
  - Not covered: Windows, macOS and arm64, which CI builds but only the
    release's Windows smoke runs; and release native builds are musl
    where this machine's `slim` is glibc.
- 2026-09-29, **SSH over browser access, and direct mode**, after the
  0.8.0 dev builds merged to `main` (#39). The target is
  `doc/ssh-transport-matrix.md`; this delivers its row 5.
  - `Ssh.connect` takes a `{readable, writable}` pair as well as a URL,
    so the page runs SSH over a browser access stream to an sshd in a
    `webrtc` block's scope. A refused stream fails the connect with the
    host's CLOSE byte as its `code`.
  - Direct mode, `doc/BrowserAccess.md` §3.4: `"direct": true` in the
    block, and a browser holding the record needs no signaling. It chooses
    one 32-character ICE value as ufrag and password; the host builds the
    session from the first binding request addressed to it and keeps it
    only when integrity verifies against the host's password. The
    browser's certificate goes unchecked by design, and SSH authenticates
    the ends. `drt_browser_access.js` has `direct()`, and `ssh.html`
    follows `#rtc=<record>&user=…`.
  - Verified: `tests/host.rs` 10 of 10 (four new: a session from the
    record alone; nothing without `direct`, with a wrong password, or with
    a short ufrag); the client's `test.mjs` 15 of 15 and its Chromium gate
    against both hosts; `e2e.mjs` 13 of 13, among them the stock sshd over
    WebRTC signaled through the mock, and in direct mode through the
    shipped page with its CSP. Chromium keeps ICE credentials the page
    chose, which direct mode rests on.
  - Not proven: anything across a NAT, as before. Direct mode's intended
    host is one the browser can reach (a VPS, a LAN), where that is moot.
- 2026-09-29, **SSH into a page, re-applied** from
  `claude/drt-wasm-port-planning-4ua6qk` (four commits of 2026-09-07,
  never merged). `doc/SshInBrowser.md` §8 is what changed on the way: one
  russh, the fork, workspace-wide; the relay as `drt start`; and the size
  measured again, +465 KB gzipped on `drt_web_bg.wasm`. Rows 6 to 8 of
  the transport matrix still need the page's server on WebRTC and a native
  WebRTC caller (`drt tunnel rtc:`); row 7, through a relay, is done.
- 2026-09-29, **Option A, by the owner's decision: symmetric, with named
  services** (`doc/BrowserAccess.md` §10). Stage 1 is the wire and both
  libraries: either peer serves, odd and even stream ids, `hello` from
  whichever side serves, named services (`CONNECT` with port 0), and a page
  answering a session. Stage 2 is row 8: the page's SSH server as the
  service `ssh`, reached from another page's `ssh.html` module over
  WebRTC, gated in the browser suite. Stage 3, the native caller
  (`drt tunnel rtc:`, rows 3 and 6), is next.
- 2026-09-29, **stage 3a: `drt tunnel rtc:`** (row 3). `drt_rtc::caller`
  is the caller natively, and `drt tunnel` takes `rtc:` with a record, a
  file or an `http(s)://` endpoint. Stock `ssh` reaches a stock sshd
  through it, in direct mode and through `examples/29-browser-access`.
  Stage 3b is row 6: a page answering a native caller needs signaling a
  page can take part in, since a page cannot host the endpoint.
- 2026-09-29, **stage 3b: row 6**, stock `ssh` to a page over WebRTC.
  `examples/30-signaling-room` holds a caller's `POST` until the page,
  polling, answers it, so `drt tunnel rtc:http://…/call` needs no change;
  the browser suite's `ssh-rtc-into-a-page` runs it. With this, every row
  of the transport matrix has a gated path: 1 and 7 through the relay, 2
  over WireGuard as before, and 3, 5, 6 and 8 over WebRTC with no relay.
  Row 4's WebSocket bridge is `websocat` or a relay, and untested here.
- Two process notes from this stage. The stage 1 to 3a pushes went red in
  CI's `test` job: the loader corpus snapshot for `examples/29` gained
  `services: {}` with the block, and a `sed` edit left a line rustfmt
  rewraps. Both are fixed together, and CI's `test` job is now run in
  full before a push.

- 2026-10-02, **after stage 3b, what 0.8.0 ships beyond this plan.** The
  record above stops at stage 3b; the release carries more, and some of
  §0 and §5 is overturned by it. `drt p2p` and its four roles (call,
  listen, park, match) with `--relay` and `--fallback` as carriers, which
  is the "WebRTC as a tunnel carrier" §5 deferred to 0.9, with
  `doc/DRT-Signalling.md` as the server a page or a `drt` parks at, and
  pairing (§6.2 there) on both told sides. `drt ssh` and `:ssh`, which §0.1
  said had nothing to add; the `ssh` listener and the `drt-sshd` crate;
  the control endpoint (`drt ps`, SPEC.md §13a). Half-close on the wire,
  `caps` and `granted` in the hello, the streaming `http` listener, the
  launcher pack (schema, npm package, `--show`). The pin moved to 0.17.2
  for diluvium-sys's Windows build script; the runtime is 0.17.1's. Of
  §3.3's milestones M3 is row 5 and M4 is `stdlib:browser-access`; M1
  (policy hook) and M2 (presence refresh) carry to 0.8.x. §0's "stock
  WireGuard interop in CI" did not land; it carries too. Of §6: presence
  shapes are decided (discofetch 36ad148), the SSH page inlines the client,
  services are named (§10.3), and session caps are `max_sessions` with
  `DRT-Accept`; the block's name is still the placeholder.
