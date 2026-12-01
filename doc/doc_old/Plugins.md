# Plugins: adding a hostcall family without a release

**Status:** assessment, written 2026-09-03 against v0.4.2, before any of
it is built. The decisions in §5 are open and the owner's. Where a claim
rests on code it names the file.

> **Unreconciled, as of the peer groundwork.** `doc/Peers.md` §1 makes a
> plugin a *peer*: reached by a queue write, bound in `consent.json`, with
> the runtime verifying its identity the way it verifies a root's. This
> document's §1 verdict is a connector *backing* behind the existing
> `Connector` trait. Those are different designs, not two descriptions of
> one, and nothing here has been changed to match. Neither is superseded
> yet; reconciling them belongs to whoever scopes the endpoint slice, and
> that slice lands after root-to-root delivery.

**The ask.** Add a hostcall capability after the fact, without building a
new `drt`. Distinguish the connectors compiled into the binary from ones
connected later, and define the interface the later ones use.

---

> **Scope superseded, 2026-09-14.** §1's verdict — the plugin channel as
> a connector backing behind the existing `Connector` trait — stands and is
> being built. What this document assumes about *instance scope* does not:
> it inherits the C host's one-process-serving-many-callers shape, from a
> host that had no nodes to own anything. `doc/Plan-0.7.0.md` §2.3 settles
> it the other way: a plugin *declares* its scope, `node` or `root`, and
> absent a declaration it is `node` — an instance per calling node. `root`
> stays available for a genuine singleton and costs what it always cost,
> that such a plugin cannot tell its callers apart. Read `max_inflight`
> below as per-instance.

## 1. The verdict

Implement the plugin channel the C host already specified
(`doc/BUILD8.md` §2 in diluvium) as a new connector *backing* behind the
existing `Connector` trait. Do not design a second protocol. The one
piece of real engineering is a hostcall pump that can defer a reply, and
that exists: `drt_swarm::pump` (doc/Wasm.md M3), written for the browser
and merged here 2026-09-03. This assessment was made against it as a
branch; nothing below waits on it any more.

Rust's lack of dynamic linking is not the obstacle it sounds like. The
release artifact is static musl, so `dlopen` was never available, and an
in-process native plugin would share the address space and freeze a Rust
ABI. The C host rejected in-process plugins for the same reasons; its
README says that if a plugin ever needs a header, the channel has become
a C API. Subprocess plus msgpack is the better design, not a workaround.

## 2. What is already in place

- **The trait is the abstraction.** Capability gating, token echo and the
  answered-always guarantee live in the dispatcher once
  (`crates/drt-connector/src/lib.rs`). A plugin is one more `impl
  Connector` and never sees an ungranted call. The mock backing already
  proves a guest cannot tell backings apart; the plugin backing inherits
  that acceptance test.
- **The protocol exists, argued through.** Exec an absolute path, hand it
  a socketpair as fd 3, speak `u32` big-endian length-prefixed msgpack
  frames. A request is `{version, id, target, args}`; a reply is
  `{version, id, final, value}` or `{version, id, final, error: {class,
  code, message}}` with `class` one of `transport`, `plugin`,
  `capability`. The manifest `<name>.plugin.json` holds flat metadata the
  host reads (`exec`, `checksum`, `transport`, `max_inflight`,
  `call_timeout_ms`, per-capability `name` and `wake`) and schemas it
  skips. The hard calls were made there: the wire id is host-global
  because guest tokens collide across instances; stdout is not the
  channel because one stray log line desyncs framing forever. Fixtures
  exist: `test/plugin_echo.c` (the protocol from scratch, no headers) and
  `plugins/rest/rest_plugin.mjs` (the same frames over fd 3 under Node, or
  over `postMessage` in a Worker).
- **Config half-expects it.** `ConnectorWiring.backing`
  (`crates/drt-config/src/lib.rs`) is declared for a build carrying more
  than one backing, and nothing reads it. A `plugins` key is not read
  either -- and since the `.host.lua` loader went away it is no longer
  *refused* by name, it is simply ignored, which is worse: a config that
  wires plugins now loads and silently has none. The "swap the binary, edit
  no files" commitment is gone with that loader anyway; a C-host deployment
  moves to DRT by rewriting its config as JSON.
- **The menu is built, and knows about plugins.**
  `Dispatcher::capabilities` answers `capabilities/list` in the C host's
  entry shape, `{name, kind, owner, granted, visibility}`, plus `held` and
  `within_ceiling`. `kind` and `owner` come from the wired connector's
  `Backing`: `builtin` with no owner, or `plugin` naming the `<name>` in
  `<name>.plugin.json`. That listing is where a program sees the
  builtin/plugin distinction, and it is the only place -- a *call* cannot
  tell, which is the point of §3.1.
- **The pump defers.** `Dispatcher::route` returns a
  `PendingCall` that owns everything the connector needs, and
  `drt_swarm::pump::Pump` polls its future once per pump with a no-op
  waker, parks a pending one in an in-flight table, holds a reply owed to
  a hibernated instance and drops one owed to a dead instance. Written
  against the wasm branch when this was assessed and merged here since
  (doc/Wasm.md M3, landed 2026-09-03), so what follows can be built
  against it rather than sequenced after it. Before it, every hostcall
  path blocked inside the drive step and one slow connector stalled every
  instance (`doc/Failure-Modes.md`, the `rest` case).

## 3. The shape

### 3.1 Builtin and plugin, defined once

A **builtin** is compiled in, gated by a cargo feature, wired from its
row in `BUILTINS` (`crates/drt/src/connectors.rs`), listed by `drt buildinfo`. A
**plugin** is declared by a manifest, wired by a `plugins` block at
startup, listed by `capabilities/list` with `kind = "plugin"` and its
owner. One registry, one dispatcher, one resolve-by-family; a second
dispatch path would be the second runtime the README forbids.

A family has one answerer in a given build. A build that carries a
builtin refuses a plugin of the same name; a build that lacks it accepts
one, which is how `plugins/xmpp` (`drt-plugin-xmpp`) serves `xmpp` to a
`drt` built without that connector. A family no build carries, such as
`aloelite` (`plugins/aloelite`, `drt-plugin-aloelite`: aloelite's Mount
API on one volume file), is accepted by any build with `plugins`.
A release carries each plugin under `plugins/` for every platform it
carries `drt` for, as `drt_plugin_<name>_<platform>`
(`doc/doc_old/Release.md`).

The distinction shows in three places and nowhere in behaviour:

- **Config.** `plugins` beside `connectors`, not inside it, so a typo in a
  connector name still fails by name instead of becoming a plugin lookup.
  `manifest` resolves beside the config file, the way `program` does;
  `max_inflight`, `call_timeout_ms` and `dial_back_timeout_ms` override
  the manifest's (§4.6).
- **`capabilities/list`.** Kind and owner, per the C host's shape.
- **`buildinfo`.** It keeps describing the binary: a line naming the
  plugin *transports* the build carries (`process` natively), never the
  plugins a deployment wires, because that is a deployment fact.

It must not show in behaviour: same denial wording for an unwired
family, same status vocabulary, same token echo.

### 3.2 A `drt-plugin` crate, target-neutral

- Manifest types reading only flat metadata, the way the C host reads it.
- The frame codec as serde types, the way `drt-hostcall` does the guest
  encoding.
- `PluginConnector: Connector`, over a `Channel` trait with the platform
  code in leaf impls. `ProcessChannel` natively: fork and exec with the
  discipline `connectors/exec` already has (own process group, fd 3
  kept, absolute path, no `PATH`), and the frames driven by a polled
  state machine over the non-blocking socket, stepped from the drive loop
  (§4.1) -- not a reader thread, because the same state machine has to
  run where there are no threads. It needs no tokio, so the no-reactor
  failure class cannot reach it. A `tcp` channel obtains its stream by
  dialing instead of forking and shares everything else; a browser
  `Channel` later is a WebSocket or a Worker speaking the same frames.
- Error mapping is fixed by the wire: a `value` becomes `Reply::ok`; an
  `error` becomes `Reply::error` with class, code and message folded into
  `detail` exactly as `dhost_plugin.c`'s `fail_call` spells it, so
  `host.try` prints the same sentence on both hosts. `denied` stays the
  dispatcher's and is never a plugin's to say.
- The `Channel` trait takes the `MaybeSend` shape `engine.rs` uses, for
  the same browser reason.

### 3.3 One extension: a scope

The C protocol has nowhere to put a scope, so `rest` as a plugin there
was an unscoped outbound-HTTP primitive; `connectors/rest/src/lib.rs`
makes the argument. DRT's `plugins` block can carry `scope`, the manifest
can declare whether the plugin takes one, and a hello frame at startup
delivers it, additive under the existing `version` field and answered ok
or error so an ill-scoped plugin still fails at startup by name. This is
the one place to extend the protocol rather than adopt it.

### 3.4 Built on the deferred pump

The in-flight table (`drt_swarm::pump`), keyed by instance and token with
the future parked beside it, is the plugin ledger with one more column
for the wire id. `max_inflight`, per-call deadlines, sweeping entries when
an instance dies, and the `wake` policy all hang off that table. The C
host declares `wake` and consumes it nowhere; DRT has real hibernation,
so it can honour it. Two tables for the same thing would be the mistake.
A blocking `PluginConnector` in the style of `rest` is a fair stopgap for
`drt run` but not for a deployment.

## 4. Per target, and the transport that decides it

The first draft of this section said plugins were native-only because a
plugin is a process and wasip2 cannot spawn one. That is true and it is
the wrong conclusion. The protocol is frames over a byte stream; the
socketpair on fd 3 is one way to *obtain* the stream, and it is the
only part of the design that needs a fork. Separate the two and plugins
run everywhere the stream does.

### 4.1 The transports

| transport | obtains the stream by | who starts the plugin | works on |
|---|---|---|---|
| `socketpair` | DRT forks, execs an absolute path, hands over fd 3 | DRT, per deployment | native unix; the C host's, kept for its manifests |
| `spawn` | DRT listens on an ephemeral loopback port, spawns the plugin with the port and a secret as arguments, the plugin dials back | DRT, per deployment | native unix and native windows: no fd inheritance needed, `CreateProcess` is enough |
| `tcp` | DRT dials an address, loopback by default | the operator: a service, a sidecar, a Windows service | native unix, native windows, **wasip2 under wasmtime** |
| websocket | the page dials | the page | the browser tier, later |

### 4.6 Two budgets, and which one a slow plugin spends

A plugin has **two** separate waits, and confusing them is the most
likely way to ship a plugin that mysteriously will not start.

| budget | what it times | default |
|---|---|---|
| `dial_back_timeout_ms` | `spawn` only: from exec to the plugin saying hello | 10 s |
| `call_timeout_ms` | from a call being sent to its answer arriving | 30 s |

**A `spawn` plugin must dial back before it does any slow startup work.**
The dial-back budget is small because it is meant to cover an interpreter
starting cold, not a plugin doing its job. A plugin that loads a model,
opens a database or warms a cache *before* dialing back spends that time
against the wrong budget, and the host reports it as a plugin that failed
to start rather than one that is still getting ready. Dial back first,
load second, and the cost lands in `call_timeout_ms`, where an operator
can see it and where the first call is what waits.

**On `process`, cold start is already in the call budget.** That
transport hands over fd 3 and returns immediately -- it does not wait for
readiness -- so whatever the plugin does before reading its first request
is paid by the first call. A plugin with a one-minute warm-up needs a
`call_timeout_ms` that covers warm-up *plus* the slowest call it serves.

Sizing one number for both has a cost worth stating: a budget set to 90 s
to survive a cold start also means a genuinely wedged call takes 90 s to
be noticed, forever after. A plugin that can do its warm-up outside the
first call -- dialing back early on `spawn`, or answering a cheap
readiness call first -- keeps its timeout honest.

**A deployment may raise any of the three** (`max_inflight` too), because
their right value depends on the machine and the publisher cannot know
which machine an operator has. A zero is refused by name from either
source. Nothing else in a manifest is overridable: the family, transport
and scope are the publisher describing their own program, and a
deployment that disagreed about those would be describing a different
one.

**A call that runs out of `call_timeout_ms` reaches the guest as
`timeout`, not `error.`** The two ask different things: an error says the
work was attempted and failed, a timeout says nobody knows and the work
may still be running. A guest deciding whether to retry, fall back to
another provider, or give up needs to tell them apart, and the reply's
`detail` names the budget and its value so that decision can be recorded
and read back later. Under `Status`'s growth rule a guest built before
`timeout` existed reads it as an unknown status and treats it as an
error, which is the old behaviour exactly.
| worker | `postMessage` | the page | the browser tier, later |

The frame bodies are identical on every row, which is the claim
`rest_plugin.mjs` already makes for two of them. A plugin written for
fd 3 becomes a `tcp` or `spawn` plugin by changing where it reads and
writes and nothing else, and `spawn` keeps what `socketpair` had that
`tcp` lacks: DRT starts the process, owns its lifetime, sweeps it at
exit, and knows exactly who is on the other end, because the secret it
minted a moment ago is the first thing that arrives. `socketpair` then
exists for one reason, the C host's manifests, and `spawn` is the native
default.

**`tcp` is the one that reaches wasip2, and it is measured, not
inferred.** `doc/Wasm.md` §2.2 recorded `std::net` binding under
`wasmtime -S inherit-network=y -S tcp=y`, and M6 (landed here) serves a
deployment's listener from wasmtime through
non-blocking `std::net` sockets stepped from the drive loop, with no
`wasi:io/poll` crate and no threads -- `examples/17-serving-http` is that
deployment, curl'd through the wasip2 gate in CI. The plugin channel is that
acceptor's client half: a blocking `connect` at startup, so a plugin
that is not there is a refusal by name before anything runs; then
`set_nonblocking`, and one small state machine per plugin -- write
frames with the partial write retained until the socket takes the rest,
read frames as their length prefix completes, hand each reply to the
in-flight table -- polled every tick the way M6 polls its connections.
BUILD8 §2.6's non-blocking descriptor with partial-write retention is
already this design; the C host arrived at it for backpressure, and it
is also what a target with no threads needs.

That polled state machine is also the right native implementation. A
socketpair is a byte stream too; set it non-blocking and the same code
drives both transports, and the reader thread §3.2 proposed goes away.
One `FrameStream` over any non-blocking `Read + Write`, two ways to
obtain one today, and the browser's later.

### 4.2 What it buys

- **Windows without a native `drt`.** wasmtime runs on Windows, and
  `drt.wasm` under it carries the `wasi` profile. Every capability that
  profile lacks can be a plugin: a Node program, a Python program, a
  native helper, listening on loopback. That is the whole of the ask
  answered, if `wasi:sockets` under wasmtime on Windows behaves as it
  does on Linux -- expected, not measured, and the first thing to
  measure.
- **The connectors that cannot cross come back.** `rest`, `ssmtp`,
  `ssh`, `tunnel`, `relay`, `stun` and `netcheck` are gated off wasm by
  tokio (`doc/Wasm.md` §2.1). Served as plugins by a native process,
  they reach a wasm `drt` unchanged and unported. Upstream's C
  `rest_plugin` and its Node twin are such a process already.
- **A future native Windows build needs `spawn` or `tcp` anyway.** There
  is no fd 3 on Windows; a Windows `drt` would start its plugins through
  `spawn` with dial-back from the first day, and §4.5 argues that build
  may be the better Windows answer than wasmtime.

### 4.3 What it costs, and what changes

- **The security posture moves, and the doc has to say so.** BUILD8 §2.7
  ships no plugin authentication because a socketpair has no other end:
  parentage is structural. A loopback port has other ends -- every
  process on the box -- so the `tcp` transport needs the one thing the
  socketpair did not: a shared secret, named by the `plugins` block
  (`secret_env` or `secret_file`, the way `crypto` names its key),
  presented in the hello frame of §3.3 and checked by the plugin before it
  answers anything else. Bind to loopback by default; a non-loopback
  address is a deliberate act the config spells out, and it is a network
  surface in GUARANTEES.md's sense.
- **Lifecycle is the operator's.** DRT started and reaped its socketpair
  plugins; a `tcp` plugin is a service something else supervises, which
  is the division SPEC.md §13a already draws for the process itself. A
  plugin that goes away mid-call answers `transport`-class errors to the
  calls in flight, which the C host's error classes were designed for;
  DRT reconnects with backoff and refuses by name if the plugin never
  returns.
- **The hello frame stops being optional.** It carries the secret and
  the scope, and it is the one addition to the C protocol. A plugin
  written against BUILD8 §2 that does not know it answers `bad_target`,
  which DRT reads as "no scope, no secret": legal for a `socketpair`
  plugin, refused for a `tcp` one.
- **The manifest grows one value.** `transport` already exists; `"tcp"`
  joins `"socketpair"`, and the address lives in the deployment's
  `plugins` block, not the manifest, because where a service listens is
  the operator's fact. The C host refuses an unknown transport by name,
  so a `tcp` manifest does not silently load there.

### 4.4 Sizing the wasip2 half

| piece | size |
|---|---|
| the `FrameStream` state machine over a non-blocking stream, shared by both transports | ~2 days, with M6's polled connection as the model |
| `tcp` in config and manifest, the hello frame with secret and scope, reconnect | ~1 day |
| a wasmtime test: the echo plugin as a loopback service, a `drt.wasm` calling it through the wasip2 gate CI already runs | ~1 day |
| the Windows measurement: wasmtime plus `-S tcp` on a Windows runner, one echo round trip | ~half a day, and it decides whether the claim above is true |

On top of §3's channel work, not instead of it; the codec, manifest and
`PluginConnector` are shared.

### 4.5 Spawning under wasmtime: what is impossible, and what restores it

**Two spawns, and only one is lost.** DRT's spawn is a program starting a
program: `host.spawn`, the swarm's lifecycle queue, attenuated grants,
hibernation. That is in-process and it works under wasmtime today --
`08-spawn-and-hibernation` passes through the wasip2 gate (`doc/Wasm.md`
§2.2) and in Chromium. What wasip2 lacks is the *OS* spawn: a process
API. As of September 2026 none is on WASI's standardization track --
0.3.0 (June 2026) is async streams and futures, and `wasi:thread-spawn`
is threads, not processes -- so this is the absence of an interface, not
a wasmtime flag, and waiting is not a plan. Two things in DRT need the
OS spawn: `exec/run`, and starting a plugin process.

**What restores it: one native helper per box, and it is a plugin.** A
launcher is a `tcp` plugin that answers two families over the same
frames:

- `exec/run`, exactly as `connectors/exec` answers it -- the vector, the
  deadline, the caps, the allow list, the group sweep -- served from
  outside the module. The scope arrives in the hello frame; the
  enforcement point moves from the connector to the launcher and the
  contract does not.
- `plugin/start {manifest}`: spawn a plugin from its manifest the way the
  `spawn` transport does natively, and answer with the address and secret
  DRT then dials. A wasm `drt` gains dynamically started plugins through
  one static one.

Where a native `drt` exists, the launcher *is* `drt`: a `plugin-serve`
verb that puts any builtin connector behind the frame protocol on a
loopback port, so a wasm `drt` beside a native one has `exec`, `rest`,
`ssmtp` and `ssh` without those connectors crossing to wasm at all. The
verb is not built. Its library half is: `drt_plugin::served` serves
anything that implements `Connector` over the frames. On a
box with no native `drt` -- Windows before a build exists -- the launcher
is a small program in whatever runs there, with `connectors/exec` as its
specification and `plugin_echo.c` as its framing.

That composition is also SPEC.md §8's strong-isolation tier reached from
the other side: the untrusted program runs inside wasmtime, and
everything it can reach is a process the operator started under a scope
the config named.

**Accepted by the owner, 2026-09-03, as the shape.** Two observations
carried it: no `exec/run` inside wasmtime will surprise nobody, and a
plugin that runs something external on a box is already native to that
box, so a helper that starts it is what one would expect there anyway.
The helper is one per box, never one per plugin, and it exists in
exactly one configuration -- a wasm `drt` on a box -- which is also the
configuration that wants the program sandboxed and every capability
outside it. On a native `drt` the `spawn` transport starts plugins
directly and there is no helper at all. The decisions in §5 stay open.

**And the other answer for Windows is not wasmtime.** The
`x86_64-pc-windows-gnu` cross-build, with mingw as `$CC` for the C core,
ships from `release.yml` as `drt_windows_x86_64.exe` (`full` minus
`exec`) and `drt_windows_x86_64_slim.exe`. A native `drt` on Windows
spawns its plugins through the `spawn` transport and needs no launcher.
`doc/Platforms.md` has the matrix.

What stays impossible under wasmtime, so nobody plans around it:

- Spawning from inside the module. `socketpair` and `spawn` plugins and
  the builtin `exec` stay native-only; under wasmtime the launcher
  serves them.
- Loading a second component at runtime. A composed component --
  `drt.wasm` linked with a plugin component through `wac` -- is the route
  where WIT enters (SPEC.md §7), and it is static: the operator composes,
  the result is one component. It serves pure-logic plugins that can live
  inside WASI; it cannot serve a browser or anything else that needs a
  process. Later, and separately.
- The browser tier. A page has no TCP; its transports are the WebSocket
  and the Worker, with the same frames.

The order is unchanged and nothing in it waits any more: codec, manifest
and `FrameStream` first, testable against `plugin_echo.c` over a
socketpair with no drive-loop change; then config, the `plugins` key
and `capabilities/list`; then the in-flight integration and the `tcp`
transport, whose code -- M3's pump and M6's polled acceptor -- is in this
tree. The JS-host bridge files this assessment expected `drt-web` to
delete in M7 are gone, so a browser transport starts from the terminal
contract in `doc/Browser.md`: the module imports nothing but
wasm-bindgen's glue, and a JS function or Worker on the other side of
that boundary is the transport.

An acceptance test comes free: the same guest against builtin `rest` and
against upstream's C `rest_plugin` wired as a plugin, identical replies.
That is the `cap7_plugins` slice finally in scope.

## 5. Decisions, open

1. Adopt BUILD8 §2 verbatim, or a DRT-native protocol. Recommendation:
   verbatim; C-host compatibility is this repo's first priority and the
   fixtures exist.
2. The scope hello frame, or unscoped plugins as the C host has them.
3. Whether a package's `requires.connectors` may be satisfied by a
   plugin, or whether `buildinfo` stays strictly about the binary and the
   deployment's answer is `capabilities/list`.
4. Sequencing: plugins wait for M3, or the deferred pump is pulled forward
   as shared work.
5. Whether `tcp` ships in the first cut beside `socketpair`, or after it.
   Recommendation: beside it. The polled `FrameStream` serves both, and
   `tcp` is the transport every target after unix needs.

The first plugin, and the reason to build the channel now, is the
browser capability: `doc/Playwright.md`.
