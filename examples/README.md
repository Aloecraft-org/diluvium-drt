# DRT examples

A run-through for someone who has a `drt` binary and has never run anything
with it. Forty-four sittings — forty-five directories, because `05` has a
live twin — meant in order: one idea each, a command block you can paste, and
an `expected.txt` that is the real output of running it rather than a
transcription of what it ought to say. A **drt app** is a config plus a
program; the first two examples are that sentence taken apart, and most of the
rest are one program run under two or three configs, so every difference
between the outputs is the config's doing and not the program's. This is not a
reference. Everything here is v0.8.1.

| directory | what it teaches | the command |
|---|---|---|
| [`00-install-methods`](00-install-methods) | Getting a binary, then asking it what it is with `buildinfo` instead of trusting the filename. | `drt buildinfo` |
| [`01-hello`](01-hello) | A single `.dlua` file is a runnable app. With no config, `time` answers and every other family replies `denied`. | `drt run app.dlua` |
| [`02-capabilities`](02-capabilities) | One program, two apps. What a config wires, what it does not, and why `denied` and `error` are different words. | `drt run --config with-fs.json` |
| [`03-writing-dlua`](03-writing-dlua) | The language: what `drt run` seals off, the additions to Lua, and why the clock is `host.time()` and not `time.now()`. | `drt run app.dlua` |
| [`04-files`](04-files) | `fs/read`, `fs/write`, `fs/list`, `fs/remove` against one granted directory, and the four separate things a scope constrains. | `drt run --config readwrite.json` |
| [`05-calling-a-rest-api`](05-calling-a-rest-api) | The `rest` scope is an origin allowlist, and a URL outside it is refused by name before an address is looked up. | `drt run --config allowlist.json` |
| [`05-calling-a-rest-api-live`](05-calling-a-rest-api-live) | The other half: the URL the allowlist permits, over a real socket, carrying a header the deployment injects and the program can neither set nor read. Needs a network. | `drt run --config allowlist.json` |
| [`06-budgets`](06-budgets) | What a budget bounds (VM instructions, VM memory), what it does not (wall time, spawns), and what running out looks like from outside. | `drt run --config tight.json` |
| [`07-sql`](07-sql) | `sql/query` reads and `sql/exec` writes; the scope is a directory, and the database is a name the program picks inside it. | `drt run --config readwrite.json` |
| [`08-spawn-and-hibernation`](08-spawn-and-hibernation) | A program starting another: a child holds a subset of its parent's grants and nothing more, and parks itself when it has nothing to do. | `drt start --config app.json` |
| [`09-netcheck`](09-netcheck) | One of four verdicts about the network in front of you, and the measurements that produced it. | `drt netcheck` |
| [`10-ssh-exec`](10-ssh-exec) | `ssh/exec` leaves the sandbox for another machine, so the scope pins the destination: host, user, key, trust anchor. | `drt run --config deploy.json` |
| [`11-tunnel-and-relay`](11-tunnel-and-relay) | Two machines that cannot reach each other both dial out to a relay, which splices their legs into one pipe that ssh rides over. | `drt tunnel` |
| [`12-under-the-hood`](12-under-the-hood) | What every `host.*` call is underneath: the `host/calls` and `host/replies` pair, a token the host echoes back, and a reply of four fields. | `drt run app.dlua` |
| [`13-stun-server`](13-stun-server) | Run two STUN binding servers and classify this machine's NAT from what they answer. One server is never enough. | `./demo.sh` |
| [`14-ssh-through-a-tunnel`](14-ssh-through-a-tunnel) | Use your own `ssh` client through DRT with OpenSSH's `ProxyCommand`. `scp`, `rsync`, `sftp` and `-L` come free. | `drt p2p` |
| [`15-sending-mail`](15-sending-mail) | Send mail without holding the relay's password, and without being able to choose who the mail is from. | `./demo.sh` |
| [`16-exec`](16-exec) | `exec/run` runs a local command: a vector, never a shell string; the exit is an answer; and a deadline, a byte cap and an allow list are the deployment's. | `drt run --config deploy.json` |
| [`17-serving-http`](17-serving-http) | The inbound half: `start` binds the port a config names and hands each request to the program as a queue message; the reply on another queue is the response, and headers cross only by allowlist. | `./demo.sh` |
| [`18-capability-menu`](18-capability-menu) | `capabilities/list` answers what the deployment wired and what *this* instance may reach. It is gated on its own capability, so an auditor holding that and nothing else can report a swarm's whole reach. | `drt run --config auditor.json` |
| [`19-a-tunnel-a-program-can-use`](19-a-tunnel-a-program-can-use) | The relay end to end on one machine: `--local` turns the caller half into a local port, so anything that speaks TCP reaches a device with no inbound address. One fresh leg per connection. | `./demo.sh` |
| [`20-turn-relay`](20-turn-relay) | A TURN relay and the credential a program mints for it: one shared secret in two blocks, never held by the guest. A relay with no secret is an open relay and refuses to bind. | `./demo.sh` |
| [`21-wireguard`](21-wireguard) | The `wireguard` block with no privilege: `wg keygen` and `wg pubkey` replace wireguard-tools, and `wg check` says whether a config can work without touching an interface. | `./demo.sh` |
| [`22-wireguard-interface`](22-wireguard-interface) | The half that needs `CAP_NET_ADMIN`: the interface is really created, with the address and MTU the config names, and it goes away with the process. Asked of the kernel through `/sys`, not taken on DRT's word. | `./demo.sh` |
| [`23-reading-parquet`](23-reading-parquet) | The `data` connector: parquet columns cross as raw bytes and text crosses dictionary-encoded, so a million-row column is a million bytes rather than a million Lua values. | `drt run --config app.json` |
| [`24-wireguard-userspace`](24-wireguard-userspace) | `mode = "userspace"` puts a TCP/IP stack in the process instead of an interface on the machine, so two peers cross a real tunnel with no `CAP_NET_ADMIN`, no sudo and no wintun.dll. | `./demo.sh` |
| [`25-modules`](25-modules) | A program in more than one file. Every `.dlua` beside the entry is a module the host compiled before the program started, so `require` reads no filesystem and costs no capability. | `drt run app.dlua` |
| [`26-arrays`](26-arrays) | The `array` library: a typed buffer the core owns rather than a Lua table, elementwise arithmetic with a scalar broadcast, and why the contents print as IEEE bits and never as decimals. | `drt run app.dlua` |
| [`27-reductions-and-grouping`](27-reductions-and-grouping) | The three rules that make a reduction answer the same thing on every target: a canonical summation order, one total ordering with NaN last, and first-appearance group ids. | `drt run app.dlua` |
| [`28-fft`](28-fft) | `rfft` on a real signal, printed as `real:imag` bit patterns. The example where a compiler flag that failed to reach one target shows up as a differing hex digit. | `drt run app.dlua` |
| [`29-browser-access`](29-browser-access) | Signalling is a program: the host answers `doc/doc_old/DRT-Signalling.md`'s caller request with its own record, and the browser then reaches the host's scope directly over WebRTC. | `./demo.sh` |
| [`30-signaling-room`](30-signaling-room) | The reference server for `doc/doc_old/DRT-Signalling.md`: a caller's request is held until an answerer that cannot take requests, such as a page, reads it by cursor and answers. Its event stream says when to read. | `./demo.sh` |
| [`31-streaming-responses`](31-streaming-responses) | Server-Sent Events from a program: a reply with `stream = true` sends the head at once, the body follows in pieces, and a client that leaves is reported back. | `./demo.sh` |
| [`32-kv`](32-kv) | A key-value store on the signalling server: every key has a version a write can name, a TTL key lives while it is refreshed, and `drt kv`, `curl` and a program reach the same keys. | `./demo.sh` |
| [`33-second-factor-and-jwks`](33-second-factor-and-jwks) | TOTP and EdDSA with every key in the host: enrol a label as an `otpauth://` URI, accept its code once, and sign a token whose public half is a JWK. | `drt run --config app.json` |
| [`34-jwks`](34-jwks) | `stdlib:jwks` keeps each signing key's public JWK in a topic's kv and serves the set at `/.well-known/jwks.json`, old and new keys together; PyJWT verifies a token from the URL alone, by its kid. | `./demo.sh` |
| [`35-drt-js`](35-drt-js) | `drt.js` in a page: an xterm.js terminal running `drt` with no config and no files, and an Alpine panel for the instances of what it runs. | `python3 -m http.server` |
| [`36-post-quantum`](36-post-quantum) | ML-DSA signatures and ML-KEM encryption with every private key a label in the host: the public half is text a program hands out, and the grants on `sign` and `decrypt` name the labels it may use. | `drt run --config app.json` |
| [`37-page-connectors`](37-page-connectors) | A page answers a connector family drt does not carry with a JavaScript object: what it returns is the reply, what it throws is an `error`, and the config gates it like any family. Runs in a browser. | `python3 -m http.server` |
| [`38-chat-over-xmpp`](38-chat-over-xmpp) | The xmpp connector logs in as the deployment's account, whose password the program never holds: a session is a handle to `send`, `recv` and `presence` on, and whom it may write to is the scope's allowlist. | `./demo.sh` |
| [`39-slow-work-in-a-worker`](39-slow-work-in-a-worker) | A server that stays quick while one request is slow: the slow work is pushed to a spawned worker, its answer lands on the parent's inbox, and other requests are answered in between. | `./demo.sh` |
| [`40-reaching-a-peer-directly`](40-reaching-a-peer-directly) | `drt p2p` with no relay: a device parks a name at a signalling server, a caller maps a local port to what it forwards, and the session runs between the two. A name nobody parked is a refusal that says so. | `./demo.sh` |
| [`41-scram-login`](41-scram-login) | The server's half of a SCRAM-SHA-256 login: `crypto/scram_credential` makes the record a server stores, `crypto/scram_verify` checks a proof against it, and neither needs a key in the host. | `drt run --config app.json` |
| [`42-a-plugin`](42-a-plugin) | A hostcall family `drt` was not built with, as a program it starts on the first call: a `main` of one call, a manifest the plugin prints, a `plugins` entry with a scope, and calls gated like a builtin's. | `./demo.sh` |
| [`43-websocket-bridge`](43-websocket-bridge) | `drt p2p --listen-ws` puts a WebSocket in front of one TCP target, as websockify does. The deployment names the target and the client cannot. The client is a program on the `ws` connector. | `./demo.sh` |

`drt run` executes one program to completion and exits — no swarm, no
listeners, no second instance — and it is what `01`–`07`, `10`, `12`, `15`,
`16`, `18`, `23`, `25`–`28`, `33`, `36`–`38`, `41` and `42` use (`37` in a
page).
`drt start` runs the whole deployment: `08` and `39` need it because a child
has nowhere to live under `drt run`, and `11`, `13`, `17`, `19`, `20`, `22`,
`24`, `29`–`31` and `40` need it because a config block that serves — `relay`,
`stun`, `turn`, `wireguard`, `webrtc`, `listen` — is a deployment and not a
verb. (`20`, `34` and `43` use both: `20` the relay under `start` and the
program that mints a credential for it under `run`, `34` the JWKS under
`start` and the issuer under `run`, `43` the service under `start` and its
client under `run`.)
`00`, `09`, `14` and `21` call neither: `buildinfo`, `netcheck`, `p2p` and
`wg` are verbs beside those two, not apps. `32`, `40` and `43` run `drt p2p`
as a server: `--match` and `--listen-ws` are roles of that verb.

## If you only do three

`01`, `02`, `04`. `01` is the cold start and the one idea the rest rests on —
a refusal is a reply, not an exception. `02` is that idea with a config around
it, so you see the deployment decide. `04` is a real grant doing real work,
with a directory that outlives the process. Add `03` before you write a
program of your own; it is the hour it saves you.

## Running them

```
cd examples/02-capabilities && drt run app.dlua   # one
cd examples && ./run-all.sh                       # all, skipping the networked one
cd examples && ./run-all.sh --net                 # all
```

Against a build rather than an installed `drt`, build with `--features
full`. A bare `cargo build` is a **slim** binary — no `sql`, `ssh`, `rest`,
`netcheck`, `p2p` or `relay` — and twenty-four of these need those, so they
are skipped and named rather than run:

```
cargo build --release --features full
cd examples && DRT=../target/release/drt ./run-all.sh
```

The same gate runs against the portable build, under wasmtime — the
wrapper puts the flags on ([`doc/doc_old/Wasm.md`](../doc/doc_old/Wasm.md)):

```
cargo build --profile release-small -p drt --no-default-features --features wasi --target wasm32-wasip2
cd examples && DRT=../script/drt-wasip2.sh ./run-all.sh
```

And against the browser build, in Chromium: the same `cmd` strings typed
at the in-page shell, the same `expected.txt`, by the runner in
[`crates/drt-web/browser-test`](../crates/drt-web/browser-test):

```
script/drt-web.sh                                   # fetches a wasi-sdk and the pinned wasm-bindgen
cd crates/drt-web/browser-test && npm ci && npx playwright install chromium && npm test
```

`17-serving-http` binds a port, which a page cannot, so the browser gate
skips it by name; the other two serve it, natively and from wasmtime, and
its `demo.sh` uses `curl` to be its own client.

Every directory is self-contained: it runs from inside itself and touches
nothing outside itself. Start with the `cd` — paths inside a config resolve
against the directory you are standing in, so a config naming `./workspace`
means somewhere else if you run it from somewhere else. Where you do see a
`..`, in `02` and `04`, it is a path the run refuses.

Some examples write a file: `04` removes what it wrote before it exits, `07`
leaves its database on disk and drops the table at the top of every run,
`13`, `15`, `40` and `43` leave a log beside the servers they start, and `42`
leaves the manifest its plugin printed. Each lists what it
writes in its own `.gitignore`, so a second run and a fresh checkout print
what the first run printed.

`run-all.sh --help` is the gate in full — what `meta.json` holds, why
`05-calling-a-rest-api-live` is skipped without `--net` and never counted as a
pass, and how the `normalise` expressions cover the few lines that legitimately
differ: a clock reading in `01` and `12`, a line number in `03`, and the one
line in `05-calling-a-rest-api-live` that depends on your network. Runs inside
`06`, `09`, `10` and `11` exit 1 on purpose, and that is in their expected
output.

## Not covered

Named rather than omitted, so you are not left looking for them.

- **Signing in.** `stdlib:session` (a directory password, then TOTP or a
  webhook, and forward auth for a proxy), the `ldap` connector and `drt ldap`
  all want a directory server, which an example cannot ship.
  `doc/doc_old/Session.md` is the recipe; `crates/drt/tests/session.rs` and
  `connectors/ldap/tests/openldap.rs` run them against a real slapd.
- **Topics.** A match server's `--topics` file, its roles, and a JWT as a
  topic token (`doc/doc_old/P2P.md` §2.4). `32` and `34` name a topic on a
  server that asks for no token.
- **Passkeys.** `plugins/webauthn` is a plugin like `42`'s, and its
  ceremonies want a browser's authenticator on the other end.
- **Cloudflare tunnels.** `plugins/cloudflare` and `drt p2p --cloudflare`
  (`doc/doc_old/P2P.md` §2.2) want Cloudflare on the other end.
- **`drt repl`** has a line editor (history, arrows, Tab on guest names) and
  is the subject of no example, because every example is a program.
- **`drt ps`** asks a deployment running under `drt start` with an `ssh`
  listener (SPEC.md §13a). No numbered example runs one, because it wants a
  second process holding a key.
- **The relay's control plane.** `11` and `19` are the tunnel and the relay
  themselves.
  The half only `drt start` has — the supervisor, the admit question asked
  before a leg proceeds, the STUN pair — is in [`rendezvous/`](rendezvous),
  which wants a machine on either side and so is neither numbered nor gated.
- **Your own API.** `05-calling-a-rest-api-live` reaches GitHub's because it
  has to name one origin. Pointing it elsewhere is an edit to
  `allowlist.json` and nothing else.

`hello.dlua`, `deployment.json` and `workspace/` sit loose beside the numbered
directories, predate them, and are what the repository README links. They
cover the same ground as `01` and `02` with paths written from the repository
root, so they run from there — the thing the numbered examples were built to
avoid. Prefer the numbered ones.
