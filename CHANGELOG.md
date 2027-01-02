# Changelog

All notable changes to DRT are recorded here.

Generated from `CHANGELOG.yaml`, which is the source of truth --
edit that file, then run `script/changelog.py generate`.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

DRT versions independently of diluvium and *records* the coupling
rather than encoding it: each entry names the dv ABI it speaks and
the diluvium revision it embeds, the same facts `BUILDINFO.txt`
carries in the release. See `doc/Release.md`.

## [0.8.1] - unreleased

`v0.8.1` &middot; dv ABI 2 &middot; diluvium `eb348fb33714` (v0.17.5-dev.28)

**Unreleased.** The follow-up to 0.8.0; the changes merged so far
are listed below.

### Connectors

- `full`: `time`, `fs`, `crypto`, `aloecrypt`, `sql`, `ssh`, `rest`, `ssmtp`, `ldap`, `xmpp`, `exec`, `data`, `socket`, `ws`, `net`, `kv`, `listen`
- `slim`: `time`, `fs`, `crypto`, `aloecrypt`, `listen`
- `wasi`: `time`, `fs`, `crypto`, `aloecrypt`, `sql`, `listen`
- `web`: `time`, `fs`, `crypto`, `aloecrypt`

### Core features

- `full`: `regex`, `json`, `msgpack`, `snapshot`, `numeric`
- `slim`: `regex`, `json`, `msgpack`, `snapshot`
- `wasi`: `regex`, `json`, `msgpack`, `snapshot`
- `web`: `regex`, `json`, `msgpack`, `snapshot`, `numeric`


## [0.8.0] - 2026-11-29

`v0.8.0` &middot; dv ABI 2 &middot; diluvium `da9bbdf77a48` (v0.17.4)

**A browser reaches a DRT host directly, two machines reach each
other with nothing in between, and the core is diluvium 0.17.4.**
The `webrtc` block lets a stock browser open a data channel to this
process and carry TCP streams to the targets the block names, with
the WebRTC stack in the binary and the signaling left to the
program. `drt p2p` makes the same session between two `drt`s, or a
`drt` and a page, through a signalling server that passes one
record each way and never sees the session; `drt ssh` rides it, and
`drt ps` reaches a running deployment over its new `ssh` listener.
Underneath it the embedded core moves from 0.15.1 to
0.17.4: dv ABI 2, the numeric tier on in `full` and `web`, and
`buildinfo` reading the core's features off the core. The plan is
`doc/Plan-0.8.0.md`; the wires are `doc/BrowserAccess.md`,
`doc/P2P.md` and `doc/DRT-Signalling.md`.

### Install

```sh
curl -fsSL https://software.aloecraft.org/releases/diluvium-drt/v0.8.0/install.sh | sh
```

### Connectors

- `full`: `time`, `fs`, `crypto`, `aloecrypt`, `sql`, `ssh`, `rest`, `ssmtp`, `ldap`, `xmpp`, `exec`, `data`, `socket`, `ws`, `net`, `kv`, `listen`
- `slim`: `time`, `fs`, `crypto`, `aloecrypt`, `listen`
- `wasi`: `time`, `fs`, `crypto`, `aloecrypt`, `sql`, `listen`
- `web`: `time`, `fs`, `crypto`, `aloecrypt`

### Core features

- `full`: `regex`, `json`, `msgpack`, `snapshot`, `numeric`
- `slim`: `regex`, `json`, `msgpack`, `snapshot`
- `wasi`: `regex`, `json`, `msgpack`, `snapshot`
- `web`: `regex`, `json`, `msgpack`, `snapshot`, `numeric`

### Added

- **`drt p2p --listen-ws <port> --forward <target>`: WebSockets in, one
  target out.** A fifth p2p role. Each plain WebSocket accepted on the
  port, on any path, is answered with the `binary` subprotocol and
  spliced to the one forward: a `host:port`, as websockify does, or a
  `drt://` peer, called over p2p, so a page reaches a machine behind
  NAT with one command. The target is this side's; a bare `--forward`,
  which lets the caller name one, is refused. `--host` says who may
  connect, `commands.p2p.listen_ws` is the config key, and the
  `bridge` block's `to` takes a `drt://` peer too. `drt tunnel
  --listen` runs as this role. Plain ws only: localhost, or behind a
  TLS terminator.
- **A match server takes topic and capacity changes without a
  restart, and a parked side renews its token without letting its
  name go.** `drt p2p --match --topics <file>` reads the file again
  when it changes: its tokens, groups, `jwt` block and a new
  `capacity` key (in place of `--capacity`) are in force from the
  next request, and a name held by a token that no longer parks is
  let go. A file that does not check leaves the settings in force.
  `drt p2p --park --token-file <file>` reads its bearer token before
  every request, so a renewed JWT written to the file is carried on
  the next poll and the name stays; refused, the park waits for a
  new file instead of exiting. The server now lets a name go when
  the JWT it was last parked with expires, and the status shows
  `reloads` and each holder's `expires_in_s`. Whatever renews the
  file is outside drt; a device credential is not built.
- **The `bridge` block: websockify's job under `drt start`.**
  `{"bridge": {"bind": "127.0.0.1:6080", "to": "10.0.0.5:3389"}}`
  accepts WebSockets on `bind`, on any path, answers the `binary`
  subprotocol, and splices each connection to the one `to` target, so
  a page whose sockets are WebSockets (FreeRDP's wasm build) can point
  at drt directly. The target is the block's, never the client's.
  `stdlib:bridge` prints an `opened` and a `closed` per connection,
  the close carrying `sent` and `received` byte counts; a program of
  its own reads them on `bridge_in`. New `bridge` feature, in `full`.
  Plain `ws://` only: TLS on `bind` and an Origin allow-list are not
  built. The block is `drt p2p --listen-ws` (above) under `drt start`.
- **`net` natively: two `drt start` processes link by address.**
  The `net` connector a page wires over its own transport is now in
  `full` with one built in (`connector-net`, issue #108): WebSocket
  both ways. `net/listen {address = "127.0.0.1:9400"}` serves plain
  `ws://` on that `ip:port`; `net/open {address = "ws://..."}` dials
  with the ws connector's client under its rules. The scope names
  both verbs, `{listen = ["ip:port", ...], open = <a ws scope>}`, and
  a verb it leaves out is refused. Node code that links with `net`
  in a page links unchanged between processes.
- **A kernel on a page is a REPL with a config (#105).** `kernel(sink,
  backings, config)` and `terminal(el, { backings, config })` take
  the root config as an object of the JSON file's shape, and every
  `drt run` and `drt repl` typed at that kernel runs under it with no
  `--config` on the line; a `--config` on the line names another
  and wins. `terminal(el, { repl: true })` opens straight into `drt
  repl` at `dv> ` instead of the `$ ` shell, which stays the default
  for typing README command lines. The REPL gained `:run <path>`,
  `drt run <path>` from the prompt under the session's config with
  the prompt back when it ends (^C stops it in a page), and `:load
  <path>`, a file evaluated into the session like `dofile`; `:help`
  lists both. A page's REPL now answers the colon commands at all:
  `:help`, `:quit` and the rest went to the guest as source before.
- **A match server shows its operator what it is doing.** `drt p2p
  --match --status-token-file <file>` answers `GET /v1/status` for a
  request bearing that token: uptime, names held and whether each is
  present, calls waiting, topics, kv, and counts of requests, calls
  and replies since start, naming holders by kind and never printing
  a token (`doc/DRT-Signalling.md` §11). Off without the flag; the
  `p2p` block's `status_token` takes a secret. `match-status.html`,
  a new release asset that `get-drt.sh status-page` downloads and
  verifies, renders it from `file://` or localhost.
- **A REPL says what it defined, and example 35 shows it and its
  files.** `repl.dlua`'s names snapshot now carries each of the
  session's own names with its type and a short value, or a
  function's arity; `DrtSession.variables()` hands it to a page as
  JSON. `terminal()` exposes `session` and `onCommand`. Example 35
  has a Variables panel over it and a Files panel: aloelite's own
  explorer over the kernel's volume, built from an aloelite checkout
  beside drt.min.js, so a file made there is one `drt run` sees and
  a file a program writes appears there.
- **A line at `drt repl` can spawn.** The REPL is now the root of a
  swarm of its own rather than a lone instance, so `host.spawn` is
  answered instead of timing out on a lifecycle queue nothing
  drained, and what a line spawns runs beside the REPL under the
  same ceiling and budget: while a line evaluates, between lines,
  and in a page while the next line is typed. With no config the
  REPL holds `lifecycle`; a config that names its ceiling decides
  for itself, as for `drt start`. In drt.js a REPL session's
  `hasSwarm()` and `ids()` now list the REPL and its children, so
  example 35's Instances panel shows them, and a step that wants a
  line carries `busy` while a child is alive.
- **`get-drt.js`: a release's drt.js in a page, picked the way
  `get-drt.sh` picks a release.** A release asset a page imports:
  `await getDrt()` loads the release that shipped that copy, and
  `getDrt('latest')`, `getDrt('dev')`, `getDrt('0.8.0')` or a tag
  pick another; `list()`, `listAll()`, `resolve()` and `version`
  answer what `list`, `list-all` and `--version` do. The bytes are
  checked against the release's `SHA256SUMS.txt` and run as fetched.
  GitHub release downloads send no CORS header, so a page cannot
  fetch them: get-drt.js reads the release mirror, then a GitHub
  Pages site that every publish now redeploys with each release's
  drt.js. Nothing in this repository loads drt that way; examples
  use the drt.js the checkout builds.
- **The page builds fetch their own tools.** `script/drt-web.sh`
  no longer needs `WASI_SDK_PATH` set: unset, `script/wasi-sdk.sh`
  fetches the pinned wasi-sdk 27 into `~/.cache/drt/` once and uses
  it from there. Set, the variable still wins. The native build
  never needed one, which is why there was nothing for the browser
  build to borrow. Likewise the wasm-bindgen CLI: `drt-web.sh` and
  `drt-ssh-page.sh` use the one on PATH when it is the version the
  crate pins, and otherwise `script/wasm-bindgen.sh` fetches that
  release beside the SDK, so another project's wasm-bindgen stays
  where it is.
- **`terminal(id)` in drt.js: the drt CLI live in an element.**
  `await terminal('cli')` renders an xterm.js terminal in that
  element with a `$ ` prompt whose command is the real `drt`, the
  native REPL's line editor (history, word motions, undo), and Tab
  over `drt`'s subcommands at `$ ` and the guest's names at `dv> `.
  It takes the kernel's `backings` (`{ fs }` included). xterm.js and
  its stylesheet are bundled, which takes drt.js from 2.9 MB to
  3.3 MB (2.08 MB to 2.16 MB gzipped).
- **Instances in a swarm reach each other.** A `spawned` event now
  carries `ref`, an endpoint reference to the child, and the
  lifecycle op `{op = "ref", id?}` answers one for the requester or
  a descendant. A program binds a reference with `endpoint.bind(ref,
  name)` and pushes to the handle it gets; each step the swarm moves
  those messages into the far end's `inbox` with `from` attached. A
  full inbox holds the message and stops that endpoint until it
  lands, so the sender sees `full` rather than losing anything; a
  far end that is gone, or a reference minted under another swarm
  identity, answers `gone`. Siblings meet when something holding
  both references introduces them; there is no lookup by name. Before
  this, only the host could push at an instance.
- **An fs scope can be an aloelite volume.** `{"volume_file":
  "app.fs", "volume": "notes", "mount_point": "/", "access":
  "readwrite"}` grants a volume inside one SQLite file where a
  directory was granted before, under the same jail, verbs and
  `max_bytes`, so a program cannot tell the two apart. The file and
  volume are made when absent, and a mount point the volume lacks, or
  a read-write mount another process holds, is a startup refusal by
  name. In `full` and `wasi` (the `aloelite` feature), and a file
  written natively opens under wasmtime. Encrypted volumes are not
  built.
- **A kernel's filesystem on an aloelite volume.** `new DrtTerm(sink,
  { fs })` reads programs, configs and every granted directory
  through a page object instead of an empty memory filesystem, and
  kernels handed the same object share its files, each with its own
  working directory. drt.js's `aloelite.open(engine, {store, name})`
  opens a volume file from aloelite-wasm, in memory or in OPFS
  (`busy` by name when another Worker holds it, a full pool named
  with `addCapacity`, `export`), and `aloelite.attach(file, {volume,
  mountPoint, access})` mounts a volume as that object. The page
  loads aloelite-wasm; drt.js does not carry it. A memory file
  exports and opens from an export too, with aloelite-wasm from
  `0a23703` on (its memory store took no bytes before).
- **`sql` in a page, over sql.js (#81).** A page that hands in a
  sql.js module (`{ sql: await initSqlJs() }`) gets `sql/query` and
  `sql/exec` with the native connector's scope, bounds, refusals and
  words: SQLite's own classification refuses a writing query, one
  statement per call, text back as bytes, a transaction left open
  rolled back by name. Each database is a SQLite file in the page's
  filesystem inside the granted directory, written back after every
  write outside a transaction, so the page and later commands see
  it. examples/07-sql runs unchanged in the browser suite. Bundled
  SQLite for the browser is not built.
- **Connectors a page hands in, and `net` over them (#80).** `new
  DrtTerm(sink, backings)` and `new DrtSwarm(..., backings)` take
  `{ family: object }`, wired like any builtin when the config names
  the family: gated, token-echoed, every request answered. `net` is a
  transport (`open`, `listen`, `send`, `close`) under the new net
  connector, whose handles follow the socket connector's rules: a
  connection is its owner's, closes when the owner is released,
  moves by `transfer` and `claim`, ends a `vital` owner, and pushes
  what arrives to a named queue or waits for `recv`. Any other family
  is a `{ call(name, args, node) }` object, answered synchronously or
  by a promise. drt.js adds `kernel(sink, backings)` and `bus()`, an
  in-page transport several kernels share. A family this build
  carries itself cannot be handed in. `examples/37-page-connectors`
  answers a `storage` family from `localStorage`.
- **`drt.js`, DRT in a page as one ES module a page imports from any
  origin.** The browser access client, the SSH client and the
  browser build, with both wasm modules inlined and unpacked on first
  use, so nothing beside the file is fetched. `call(peer, {token,
  headers, iceServers})` makes the caller's request to a parked or
  listening peer, or calls a record in direct mode, and adds no ICE
  server of its own; `connect` opens a stream, `ssh` signs in over
  one, `kv` speaks the store of doc/DRT-Signalling.md §10, and
  `session` reads a `stdlib:session` sign-in and its JWT. Released as
  `drt.js` and `drt.min.js` and in the npm package as
  `drt-browser/bundle`. Gated in Chromium importing it from another
  origin, served as `application/javascript` alone, against a peer
  parked at `drt p2p --match`, a stock sshd and the kv store
  (`script/drt-js-gate.sh`), and through the session check.
  The browser build's module is now shrunk with wasm-opt, as the SSH
  page's is (5.9 MB to 2.8 MB), so `drt.js` is about 2.1 MB.
  `examples/35-drt-js` is a page on it: an xterm.js terminal that
  runs `drt` with no config and no files, and an Alpine panel for
  the instances of what it runs. Its `drt repl` lines get the native
  REPL's editor in full: Tab over the guest's names and the line
  coloured by the same `Syntax` as it is typed. `DrtEditor.readLine`
  takes a second argument, `highlight` (default true), so a shell
  line is left plain.
- **`host:aloecrypt/*`, post-quantum signatures and encryption, in
  every profile.** aloecrypt_core (ML-DSA 44/65/87, ML-KEM
  512/768/1024 and its document envelope) is compiled in as the
  `aloecrypt` connector: `sign` and `verify` armored detached
  signatures, `encrypt` and `decrypt` armored documents to a
  recipient's public key, `public_key`, and `hash`, Keccak-256. Every
  private key is a label derived from the wiring's master, so a
  program never holds one, and the grants on `sign` and `decrypt`
  carry the label patterns it may use. With no scope the family is
  keyless and answers `verify`, `encrypt` and `hash`. It builds for
  the browser and wasip2 like every other target, and costs about
  150 KB at `release-small`. Public keys travel as aloecrypt's armored
  `SIGNER` and `RECIPIENT` documents. Pinned to aloecrypt_core
  v0.1.0. `examples/36-post-quantum` walks through it.
- **`stdlib:session`, a login portal and forward-auth endpoint
  (`doc/Session.md`).** A dlua program on four connectors: `ldap`
  binds the user, `crypto` checks a TOTP code (enrolment by policy:
  off, on first sign-in, or after the webhook) or `rest` asks a
  webhook to approve, deny or wait, and `kv` keeps the session in
  one topic with a TTL, named by an `HttpOnly; SameSite=Lax` cookie
  that may cover a parent domain. `/verify` answers a reverse proxy
  200 with `Remote-User`, `Remote-Groups`, `Remote-Name` and
  `Remote-Email`, 403 outside `?group=`, a 302 to the login for a
  browser, or 401. `/api/token` signs an EdDSA JWT from the session.
  A TOTP code works once across replicas, failures ban the user for
  a while, and a sign-in redirects only inside the cookie's domain.
  Tested against OpenLDAP, and in Chromium through Caddy's
  `forward_auth` (`script/session-browser.sh`, a CI job).
- **Signing out revokes the user's JWTs at the match server.**
  `POST /logout` writes `revoked/<user>` to the session's kv topic,
  holding the logout's Unix second, with a TTL of `jwt_ttl`. A match
  server whose `jwt` block reads its keys from kv reads revocations
  from the same topic (or `"revoked": {"kv": "<topic>"}`), refuses
  that subject's tokens issued at or before that second as
  `revoked`, and frees the names the subject parked with them. An
  admin revokes a user with `drt kv put`, and the TTL prunes the
  list. Tested end to end in `crates/drt/tests/auth_stack.rs`.
- **A JWKS for the tokens DRT signs: `stdlib:jwks`.** A deployment
  running it under `drt start` asks the crypto connector for each
  key's public JWK (`crypto/public_key`; the private key never leaves
  it), writes it to a topic's kv under `jwks/<kid>` (`~XX`-escaped) with a
  TTL, and
  serves every key the topic holds at `/.well-known/jwks.json`, with
  `Cache-Control` and CORS. `args.keys` lists the keys, old and new
  together for a rotation; each is refreshed every `ttl / 3`, so a key
  taken out of the list leaves the set within `ttl`. What is served is
  filtered: only public members of an `OKP`, `EC` or `RSA` key, never
  a symmetric key or one holding a private member, and one key per
  `kid`. The same set is also kept as one value under the kv key
  `args.set_key` (`jwks`), rewritten when it changes, for a reader
  that wants one key. A store that does not answer is 503, not an
  empty set.
  Verified against `jsonwebtoken` and PyJWT's `PyJWKClient`;
  `examples/34-jwks`. Under `drt` only: the plain `diluvium` host has
  no `kv` connector and no EdDSA.
- **`crypto/jwt_verify {token, jwks}` checks another issuer's tokens
  with its public keys alone, and a `{"verify_only": true}` scope
  holds no key.** The token must name a `kid`; the one usable Ed25519
  key in the set with that `kid` is taken, its header rebuilt and
  compared, and the strict signature check runs before the payload
  is parsed. The host's own keys are not consulted when `jwks` is
  given. `verify_only` answers `random`, `hash` and this call, and
  refuses every other by name.
- **TOTP and EdDSA in the crypto connector, every key still in the
  host.** `crypto/totp_verify` checks an RFC 6238 code (SHA-1 or
  SHA-256, 6 to 8 digits, a period and a window) and answers the step
  it matched, which passed back as `after` refuses the code again.
  `crypto/totp_enroll` answers a derived label's seed as base32 and
  an `otpauth://` URI, and `crypto/totp` the current code; each is
  its own grant, so a verifier never holds a seed. `crypto/derive
  {alg = "EdDSA"}` gives a label an Ed25519 key, and
  `crypto.signing_keys` configures one from PKCS#8 PEM, given as a
  string, `{"env"}` or `{"file"}` (not `{"prompt"}`: a connector's
  scope is read at its first call, with no terminal to ask on);
  `jwt_sign` signs EdDSA under
  either, and `jwt_verify` takes the algorithm from the key the `kid`
  names, never from the token. `crypto/public_key` answers the key's
  JWK, for a JWKS. Checked against the RFC 4226, 6238 and 8037
  vectors and against `totp-rs`, `jsonwebtoken`, PyJWT and pyotp.
  `examples/33-second-factor-and-jwks` is the walkthrough. The plain
  Diluvium host does not answer these calls.
- **The `ldap` connector: `host:ldap/bind`, `host:ldap/groups` and
  `host:ldap/search` against one directory, and `drt ldap`.** `full`
  only, on the `ldap3` crate over rustls. The scope names the server
  (`ldaps://`, or `ldap://` with StartTLS on by default), the
  `base_dn` every call stays inside, and a service account whose
  `bind_password` takes a string, `{"env"}`, `{"file"}` or
  `{"prompt"}`, resolved once at startup and never shown to the
  program. `ldap/bind {user, password}` finds the user with
  `user_filter`, binds as them and answers `{ok, dn, groups,
  group_dns}`; a wrong password, an unknown user and an ambiguous one
  all answer a bare `{ok = false}`, and an empty password is refused
  without reaching the server, since LDAP treats it as an anonymous
  bind. `ldap/groups {user}` is the group lookup alone. Plaintext is
  refused unless the server is on loopback. `drt ldap search`, `bind`
  and `groups` call the same connector from the config's
  `connectors.ldap`. Tested against OpenLDAP over plaintext, StartTLS
  and ldaps.
- **A key-value store on the signalling server, and `drt kv`
  (`doc/DRT-Signalling.md` §10).** `drt p2p --match <port> --kv
  <dir>` keeps one in SQLite at `/v1/<topic>/kv/<key>`, over plain
  HTTP with CORS: UTF-8 values up to 16 KiB, prefix listing by page,
  a version on every key (the server's revision) with
  compare-and-set through `If-Match` and `If-None-Match: *`, TTL keys
  that expire in wall time across restarts, and watch as an event
  stream or a held poll that resumes over the last 1024 changes, kept
  across restarts. With `--topics`, a topic's keys take its tokens:
  `read` to get, list and watch, `write` to put and delete. Without
  it whoever reaches the port may read and write, and the server
  says so when it starts.
  - **`drt kv get|put|rm|ls|watch <drt://…/v1/<topic>/kv/<key>>`**,
    with `--if-version`, `--ttl` and `--H`; exit 1 is a refusal (an
    absent key, a lost race), 2 no answer.
  - **The `kv` connector** (`full`): `host:kv/get|put|delete|list|
    watch` against the one topic URL its scope names, with an
    optional `token` sent as a bearer the program never sees. A lost
    race answers `{conflict = true, version}` rather than raising.
    A program reaches it with `host.call`; the diluvium binary does
    not answer `kv/*` itself.
  - `examples/32-kv`.
- **A config file has `default` and `commands` (`doc/P2P.md` §8).**
  `commands.p2p` is `drt p2p`'s block, one key per flag, and
  `default` holds `stun` and `extra_roots` for every block under
  `commands`. The order is `default`, then the command's block,
  then the command line, each replacing the one before per key. An
  unknown key in either is refused, as everywhere else.
- **A credential in the config can come from a variable, a file or a
  prompt.** Any secret-valued field takes a string, as before, or one
  of `{"env": "NAME"}`, `{"file": "/path"}` and
  `{"prompt": "hidden"|"visible"}`: `commands.p2p.headers` values,
  `turn.key` and `wireguard.private_key`. `{"file": "%d/name"}` is
  systemd's `LoadCredential=`. A prompt reads the controlling
  terminal, never stdin, and with no terminal (a systemd unit, a
  Windows scheduled task) it is refused at once, naming the field.
- **`drt p2p --forward` takes several targets.** Repeat the flag, or
  give `commands.p2p.forward` a list: each entry is `host:port` or
  `scheme://host:port`, and a caller names one by its address
  (`-p 13389:127.0.0.1:3389`, a page's `to=`). On one host a port
  alone is enough, as with `-P`; a non-`tcp` scheme is also its named
  service. A string is still one target.
- **`drt p2p`: one verb for peer-to-peer sessions (`doc/P2P.md`).**
  With no `--relay` and no `--fallback`, no machine other than the
  two ends carries a byte of the session; when no such path exists it
  fails and says so. Four roles: call, listen, park and match, with
  `--relay` and `--fallback` as the carriers, and `drt tunnel` as an
  alias that prints the `drt p2p` form of what it was given and runs
  it.
  - **Call:** `drt p2p <peer>` with a peer address of §3
    (`drt://host/v1/<name>`, `drt+<service>://…`, a bare host, an
    `http(s)://` URL, a record or a file holding one). Stdio is the
    session, as `ProxyCommand` wants; `-p <local>:<remote>` binds
    ports in `ssh -L`'s shape, `<remote>` a port, a service name or
    `host:port`. `--fingerprint SHA256:…` (also `--fingerp`) refuses
    a record whose DTLS fingerprint differs, the defence against a
    signalling server answering with its own. `--H name=value`
    (`auth=` for a bearer token) goes to the signalling side only;
    `--stun` gives the caller the public address the host already
    gathered.
  - **Listen:** `drt p2p --listen <port>` binds UDP with a fixed
    record and prints it with the command that calls it. `--forward`
    is one target, `ssh://host:port` as the service `ssh`, a host
    with `-P`/`-A` for its ports, `-` for this process's stdio, or
    `drt://…` for another peer; absent, the REPL: the built-in SSH
    server as the service `ssh` (keys from `principals` and
    `~/.ssh/authorized_keys`), and raw terminal bytes as the service
    `repl`, with the window reported over `control`, so a page
    attaches with no SSH client and no key. `--host` binds an
    address, `0.0.0.0`, or a CIDR that is also who may connect;
    `--signal [port]` answers the caller's request at `POST /` and
    `/v1/<any>/calls` with `access-control-allow-origin: *`.
  - **Park:** `drt p2p --park drt://host/v1/<name>` is the profile's
    answerer natively: it polls by cursor, holds the call
    notification stream when there is one, answers each call with
    its record, and serves the same `--forward`. `--accept <cidr>`
    travels as `DRT-Accept` and is checked on the packets themselves.
  - **Topics:** `drt p2p --match --topics <file>` declares topics,
    namespaces with their own tokens. A name inside one is
    `drt://<server>/v1/<topic>/<name>`; each token holds roles
    (`park`, `call`, `read`, `write`), and `read` lists the names
    present at `GET /v1/<topic>/names`. Bare `/v1/<name>` names,
    their answerer token and `DRT-Caller-Token` work as before.
    `write` writes the topic's keys when the server keeps kv.
  - **Topics admit JWTs, and directory groups decide the roles
    (`doc/P2P.md` §2.4).** A `jwt` block in the topics file names an
    issuer, an optional audience and its JWKS, written in the file or
    kept at a kv key on the same server (re-read after every kv
    change, so rotating a key is a kv write). A topic's `groups` map
    each name in a token's `groups` claim (what `ldap/bind` answers)
    to roles, so membership decides who parks, calls, reads and
    writes. The signature is EdDSA, checked against the public keys
    only; then `exp`, `nbf`, `iss`, `aud` and `sub`. A token that
    does not verify is 401 with the reason, one without the role
    403, alike in every topic. A JWT holds a name by its `sub`.
    Listed tokens and bare names are unchanged. Tested end to end
    against OpenLDAP: tokens issued by a dlua program from
    `ldap/bind` and `crypto/jwt_sign`, then a real park and call and
    kv reads and writes, each allowed and refused by group. Not
    built: renewing a parked side's token.
  - **The wire:** a Wisp `CONNECT` with an empty host asks for
    whatever the far side forwards to, at the port named or at none;
    `hello` names services and carries `scope` only when the
    `webrtc` block's new `hello_scope` asks; a `resize` message on
    `control` sizes a stream's terminal. Every host is upgraded with
    this, so nothing negotiates it.
  - **Match:** `drt p2p --match <port>` is the reference signalling
    server (`stdlib:p2p-match`, grown from example 30): names claimed
    by the first answerer token to poll them, a caller token and an
    admission range set on the claim, `--capacity` names at once, and
    `access-control-allow-origin: *` on every reply, since admission
    is by token and not origin.
  - **Carriers:** a peer with a bare `--forward` is a relay. The
    caller names the destination on `control`, the relay calls it and
    mirrors the two sessions' Wisp packets, reading none, and its
    `hello` says `forwarding`, so the caller prints `via relay`.
    `--fallback` tries direct first.
  - **`drt ssh`** takes a peer address in place of a host
    (`drt ssh me@drt+ssh://signal.example/v1/mypc`, a record, a
    file), `-u` beside `-l`, and `--relay`/`--fallback`.
  - **`hello.scope` is always an array.** dev.17 omitted it unless the
    new `hello_scope` was on, and a v1 client that indexes it threw on
    every default-configured host. The `webrtc` block shows its scope
    by default again, as before; `drt p2p` sends `scope` empty and
    names services only; `default` is absent when hidden.
  - **Pairing.** A signalling server that pairs two parked peers
    tells one to call (`doc/DRT-Signalling.md` §6.2): a `pair` array
    beside `calls` in the poll result and `event: pair` on the
    stream name whom to call, where, with what caller token. The
    told side calls and keeps serving, since the host now calls as
    well as answers, and posts the outcome back. `drt p2p --park
    --pair *` consents to any name at its own server, or
    `--pair drt://<server>/v1/<glob>`; without it a request is
    declined and the server told. `drt p2p --match` offers the ask:
    `POST /v1/<name>/pair {"name": other}`. A page is a told side
    too: `listen(base, {pair})` in the browser library follows a
    `pair` entry under the same consent value, calls with the
    entry's token, serves on the session and reports, with every
    outcome handed to `onPair`; proven in Chromium against `--match`
    and a parked `drt p2p`. A `webrtc` block's program, which does
    its own signalling, calls with `{command = "call", peer, rtc}`.
    A told side bounds the whole follow by the entry's `expires_in`,
    so a call that never connects is reported before the hold ends.
    Decided with Discofetch
    (`doc/Ask-Discofetch-Reply-2.md`). `doc/BrowserAccess.md` §5
    says a page's boundary is what it was opened for, not
    `hello.scope`. In the browser library, a session `answer` or
    `listen` hands out is ready once the caller's `hello` and credit
    are in, so a page a host called can `connect` at once; a caller
    that serves nothing settles it after `ANSWER_SETTLE_MS`.
  - **Half-close on the wire.** The Wisp profile gains `END` (0x05):
    the sender will write no more and still reads, TCP's half-close.
    A host says `half_close` in `hello`; a caller says it with a
    `features` message on `control`; each side sends `END` only to a
    peer that said so, and an older peer sees `CLOSE` as before. So
    `printf x | drt p2p <peer>` gets its answer, with no grace wait,
    and a closed `writable` in the browser library is a half-close.
  - **The control endpoint (SPEC.md §13a).** `drt ps [ssh://host:port]`
    reaches a running deployment over its ssh listener: the instance
    table, `--status`, `--caps <id>`, `--pause <id>` (hibernate a parked
    instance), `--resume <id>`, `--stop` (hibernate what is parked and
    end). Inside a project the endpoint `drt start` wrote under
    `.drt_root/live/control` is found unasked. The same questions are
    `:ps`, `:status`, `:caps`, `:pause`, `:resume` and `:stop` in a REPL
    the deployment serves. Any admitted key may ask; the orders need a
    key holding `host:*`. It signs in as `drt ssh` does (`-l`, `-i`,
    `--hostkey`, `--known-hosts`, `--strict`); `--json` is the answer
    for a program. The wire is the `drt` SSH subsystem carrying
    framed msgpack.
  - **`granted` on `control`.** Once a service knows what a stream
    holds (for the REPL behind a key, after sign-in) the host sends
    `{"t":"granted","stream":N,"caps":[…]}`; the browser library
    settles `stream.granted`. `hello.caps` is the ceiling; this is the
    session's own.
  - **A request's `peer`.** The `http` listener hands a program the
    client's `ip:port`, and `drt p2p --match` refuses a caller outside
    the answerer's `DRT-Accept` by it (403), before the parked side
    hears of the call. A caller shows the server's own refusal text.
  - **The REPL as bytes, in a page:** `DrtTerm.repl(cols, rows, sink,
    closed)` in the browser module is the in-page root's REPL as a byte
    stream with `input`, `resize` and `close`, the shape `drt p2p`'s
    named service `repl` has natively, so a launcher attaches a
    terminal to a root one way for both. `tests/p2p.rs` now runs on
    Windows in CI, with the C core built by MSYS2's mingw-w64, on
    diluvium 0.17.2, whose build script hands that compiler a plain
    path.
  - **For a launcher:** `hello` carries `caps`, the capability names a
    program or REPL behind the host may hold; `drt p2p --listen` inside
    a project writes its record to `.drt_root/live/p2p-<port>.record.json`;
    `drt p2p --show <peer>` prints a peer's one canonical form, and
    `canonicalPeer` in the browser library computes the same;
    `doc/drt-config.schema.json` is the config file's JSON Schema,
    generated from the serde types (`script/config-schema.sh`); and
    the web build ships as the npm package `drt-browser` beside
    `drt_web.tar.gz`, with the browser access client, the SSH client
    module and the schema inside.
  - **In the browser:** `session.connect()` with no target, or a port
    alone, asks for whatever the peer forwards to; `session.resize`
    reports a terminal's size on `control`; `offer().accept`,
    `accept` and `direct` take `fingerprint`, a `SHA256:…` to compare
    or a function asked before anything flows. `ssh.html#call=` takes
    `drt://` and `drt+ssh://` addresses and a `fingerprint`, and on
    every link the page opens a host's service `ssh` first, then `to`
    or its scope when the host shows one, else what it forwards to.
  - The `p2p` config block, every flag a key; `tunnel` is read as an
    alias for one release with a warning per key. `doc/P2P.md` is the
    design, `doc/ssh-transport-matrix.md` every row in its terms.
- **Streamed responses from the `http` listener.** With `streaming`
  set on a listener, a reply carrying `stream = true` sends the
  response head at once, each later reply with a `chunk` for the same
  `conn` is written as it arrives, and `done = true` ends the
  response. An event stream, or a download the program produces as it
  goes, reaches the client while the program is still writing it.
  - The body is chunked, and only `done` writes the terminating
    chunk, so a client can tell a stream that was cut from one that
    finished.
  - A stream that ends without `done` is reported on the request
    queue as `{conn, event = "closed", reason}`: `client` when the
    client left, `idle` after `stream_idle_ms` (default 60 s) with no
    chunk, and `backlog` when the program wrote over a megabyte ahead
    of a client that was not reading.
  - Off by default. A listener without `streaming` answers a stream
    500 and names the setting, and a `chunk` sent before a head is
    answered 500. Both acceptors serve it, so it works on `wasi` too.
  - `examples/31-streaming-responses` serves Server-Sent Events this
    way, and `doc/DRT-Signalling.md` §9 now puts the call notification
    stream on the same listener as the rest of the profile.
- **`doc/DRT-Signalling.md`, and `examples/30-signaling-room` as its
  reference server.** The profile is how a caller, an answerer and a
  signalling server written by different people still meet: plain
  HTTP under `/v1/<name>/`, a caller token and an answerer token, and
  records the server never reads.
  - A caller's `POST /v1/<name>/calls` is held until the answerer
    answers, and its reply is the answerer's record, so `drt tunnel
    rtc:http://…/v1/<name>/calls` works unchanged.
  - The answerer reads calls with `GET …/calls?since=<cursor>`, which
    never repeats or misses one, and answers with `POST
    …/calls/<id>/answer` or refuses with `DELETE`.
  - `GET …/events` is the call notification stream, Server-Sent
    Events on a streaming listener, saying only when to poll.
  - 503 when no answerer is present, 504 after the hold time, 410 to
    a refused caller, and 429 past sixteen waiting calls.
  The example is the whole profile in four `.dlua` files, and a test
  runs it for the refusals its demo does not show. With it, stock
  `ssh` reaches a page over WebRTC (row 6 of
  `doc/ssh-transport-matrix.md`); the browser suite runs exactly that
  in Chromium, with the example's program and config unchanged.
- **`listen` in `drt_browser_access.js`**: a page answers every call
  a signalling server holds for one name, with no signalling code of
  its own. `listen('https://…/v1/page', { token, services: { ssh } })`
  holds the call notification stream, polls by cursor once on
  connecting and once per notification, and polls every three
  seconds while it has no stream. Each call is answered and the
  page's record posted back. `accept` may refuse a call, which
  withdraws it, and `onSession` gets each session once it is up. The
  browser suite's row 6 now answers through it.
- **The REPL over SSH: `drt start`'s `ssh` listener** (SPEC.md §9).
  A stock `ssh` client that signs in with a known key gets a REPL
  instance of its own, holding that key's grants.
  - `{"scheme": "ssh", "address": "127.0.0.1:2222"}` in `listeners`,
    with `identity.host_key_path` as the host key.
  - A key in `principals` holds its principal's grants, which must
    sit inside the deployment's own; a principal granted more is
    refused at startup, by name. A key in the listener's
    `authorized_keys` file, `~/.ssh/authorized_keys` when it names
    none, holds what `drt repl` here would, the stance sshd takes. A
    line with options (`from=`, `command=`) is skipped with a
    warning rather than honoured without its restriction.
  - One REPL per session, on its own thread. `print` reaches the
    session that typed it, and `:ssh` is refused there, since it
    would take the server's terminal.
  - Not yet: a REPL attached to a running instance's state. The
    `drt` subsystem is the control endpoint's, below.
  The server is the page's, moved to its own crate, `drt-sshd`, so
  the page and native DRT share one SSH posture. Tested with stock
  OpenSSH `ssh` and with `drt ssh`: a session, `print`, state between
  lines, a principal's grants, an unknown key, and an overreaching
  principal.
- **`drt ssh`, and `:ssh` in the REPL**: an interactive SSH client on
  this terminal. The REPL hands its terminal to the session and gets
  it back, with the instance and its state as they were.
  - `drt ssh [user@]host[:port]` over TCP. Like OpenSSH, it trusts
    `~/.ssh/known_hosts` and asks about a host it has not seen, and
    refuses a changed key by name before anything signs in. It signs
    in with the agent, `~/.ssh`'s keys (asking for a passphrase),
    then a password. The remote shell's exit status is the command's,
    a resize reaches the remote end, and `~.` disconnects.
  - `--via` reaches the host the ways `drt p2p` does: a relay claim
    (`wss://…/s/<label>?k=…`), a record, a file holding one, or a
    signalling URL. `--hostkey` pins a key in place of known_hosts;
    `-i FILE` (repeatable) replaces `~/.ssh`'s keys, `--known-hosts`
    the file, `--strict` refuses a host not already there, `--to`
    names the service or address at the far end, and `--extra-root`
    trusts a PEM for the signalling side.
  - `:ssh <the same arguments>` in the native REPL is the same
    session.
  - `:ssh` alone is the config's new `host:ssh/shell`: the ssh
    connector's scope (host, user, key, pinned host key) as an
    interactive shell, granted by name beside `host:ssh/exec`. A
    program calls it with a long reply deadline, because the session
    lasts as long as the person wants.
  - In a page, `drt ssh` at the `$` prompt and `:ssh` in the REPL do
    the same with the client `ssh.html` uses, which `drt-term.js`
    takes as `attach(…, { ssh })`. A page cannot open TCP, so
    `--via` is required. While a session runs the keyboard is the
    session's, so nothing typed into the remote shell reaches the
    prompt afterwards. `drt_web.tar.gz` now carries
    `ssh-command.js` and the client module.
  - On Windows too, on the console of Windows 10 1809 or later: VT
    input and output, the console's size, and the agent on OpenSSH's
    named pipe, then Pageant.
  The native session is russh directly rather than ego-transport's
  client, so RSA servers and keys, the agent and passwords work, and
  the host key is decided before authentication. Tested against
  OpenSSH under a pseudo-terminal, including through `sudo` as CI runs
  it, and in Chromium from the page's shell and REPL.
- **`ssh.html#call=`**: the SSH page calls through a signalling
  server (`doc/DRT-Signalling.md`). Its record goes out in one
  `POST` to the link's URL, the answerer's comes back, and the page
  signs in over the session. A page that serves `ssh` is reached on
  that service, which is row 8 of `doc/ssh-transport-matrix.md`,
  browser to browser from a link. A DRT host is reached on its
  scope, as for `#rtc=`. A refused call says what its status means.
  The page's CSP now admits `fetch` to `http:` and `https:` for this
  one request. The browser suite opens the page as it ships, calls
  through `examples/30-signaling-room`, and signs in to a page
  answering with `listen`; the SSH page's gate does the same through
  `examples/29-browser-access` to sshd.
- **`drt tunnel rtc:`**, the relay's `ProxyCommand` over WebRTC
  instead (row 3 of `doc/ssh-transport-matrix.md`). The process is
  the caller in a browser access session and moves stdio over one
  stream; nothing between the ends carries a byte.
  - `rtc:<record>` or `rtc:<file>`: the answerer's record in hand,
    for a host in direct mode. No signaling at all.
  - `rtc:https://…/v1/<name>/calls`: `POST` this caller's record and
    read the answerer's back, the caller's request of
    `doc/DRT-Signalling.md`. A refusal is reported by its meaning in
    that profile: `503: no answerer is present`.
  - `--to` names the service or `host:port`; the service `ssh` if
    omitted. A refused stream says why: `blocked (0x48)`.
  Underneath it, `drt_rtc::caller` is the caller natively: its own
  record, a connection to an answerer's, and Wisp streams it opens
  with credit, as async byte streams. The SSH page's gate runs stock
  `ssh` through both forms to a stock sshd.
- **Either peer serves, and services have names**
  (`doc/BrowserAccess.md` §10). Browser access was one-way: a browser
  called, a DRT host answered, and only the browser opened streams,
  each to an address in the host's scope. Now:
  - **A page can answer a session**: `answer(callerRecord, {services})`
    in `drt_browser_access.js` takes a caller's record, answers it and
    returns the page's own record for signaling to carry back. Two
    pages connect with no DRT process between them; each side needs
    signaling, and across a network a STUN server.
  - **Either peer opens streams to what the other serves.** The caller
    opens odd stream ids and the answerer even ones; whichever side
    serves sends `hello` and its credit, as the host always has.
  - **Named services**: `session.connect('ssh')` is a `CONNECT` with
    port 0 and the name, and a peer's `hello` lists its `services`.
    A `webrtc` block names its own as aliases of scope entries:
    `"services": {"ssh": "ssh://127.0.0.1:22"}`.
  Compatible both ways within v1: a host that predates this refuses
  port 0 with 0x41, and a caller that predates it keeps working.
  Proven by `crates/drt-rtc/browser-check/pages.mjs`, two Chromium
  pages: a page answering a page, 1 MiB through a named service and
  the page's own credit, the answerer opening a stream back to the
  caller, and an unknown name refused with 0x48.
- **SSH into a page** (rows 6 to 8 of `doc/ssh-transport-matrix.md`,
  `doc/SshInBrowser.md`). The `web` module carries an SSH server: a
  standard `ssh` reaches the page's own shell, directly over a byte
  stream the page supplies (a WebSocket, an `RTCDataChannel`, a relay
  leg) or with `ProxyCommand="drt tunnel …"` through a relay the page
  parks on, and a session gets exactly what the page's shell exposes.
  - **Keys only.** No password method, and the authorized list has no
    "anyone" form, so an empty one admits nobody. Nothing listens
    until the page supplies a host key, a list and a socket.
  - **One russh, from a fork.** Upstream russh (0.63.3) does not
    build its server for wasm; `[patch.crates-io]` points the
    workspace at the fork carrying that one commit on 0.63.2, so the
    page's server, the SSH page's client and the native `ssh`
    connector share one crate.
  - **Its cost is in `web`:** `drt_web_bg.wasm` 3,409,303 ->
    5,486,220 bytes, +465 KB gzipped. It ships there so the artifact
    the browser suite gates is the one that ships.
  - `GUARANTEES.md` says where it stops. The browser suite runs
    OpenSSH into the page, and through a relay with `drt tunnel`, in
    Chromium; `drt-web`'s own tests hold the key posture natively.

  Carried over from `claude/drt-wasm-port-planning-4ua6qk`, written
  2026-09-07 before `main`'s history was rewritten and never merged.

  **Over WebRTC, as the named service `ssh`** (row 8): a page answers
  a session (§10.4) and serves `ssh` on it through
  `browser-test/stream-leg.js`, and a second page running the SSH
  page's module reaches the first page's shell with
  `Ssh.connect(session.connect('ssh'), pin)`. The browser suite runs
  exactly that in Chromium, with no DRT process between the pages.
- **`examples/29-browser-access`**: a host that does its own
  signalling. One `http` listener answers the profile's `POST
  /v1/box/calls` with the host's record and hands the caller's to
  the `webrtc` block as `open`; the browser then reaches the host's
  scope directly. No room and no third party. The SSH page's gate runs the example's
  program unchanged and signs in to a stock sshd through it.
- **Three numeric examples**: `26-arrays` (a typed buffer the core
  owns, elementwise arithmetic, contents printed as IEEE bits),
  `27-reductions-and-grouping` (summation order, NaN-last ordering,
  first-appearance group ids) and `28-fft` (`rfft`, as `real:imag`
  bit patterns). Each needs `numeric` and is skipped where the build
  lacks it; one `expected.txt` holds on every target that has it.
  A drt-swarm test checks what ABI 2 carries, not only its number:
  the feature list is the core's and a guest can call `array`.
- **A determinism corpus, run on every target DRT ships**
  (`tests/determinism/`). diluvium's own numeric corpus, vendored
  unchanged, plus DRT's: what every profile answers the same (integer
  arithmetic, float printing, the default random seed, iteration over
  scalar keys, sort with ties, floats through `json` and `msgpack`),
  and what holds wherever the core carries `numeric` (`math` and `^`
  through the vendored libm, iteration over table and function
  keys). CI runs it natively on `full` and `slim`, through wasmtime
  and in Chromium, with one expected output per corpus.
- **SSH in a browser, over the relay** (`doc/Plan-0.8.0.md` §2).
  `ssh.html` is one static file, shipped with every release and dev
  build: an SSH client (russh, compiled to wasm) and a terminal
  (xterm.js), inlined, with nothing fetched at run time. It claims a
  label on the relay exactly as `ssh -o ProxyCommand="drt tunnel …"`
  does, so the relay and the parked device are unchanged, and the
  session is end to end between the page and sshd: the relay
  carries ciphertext.
  - **The host key is decided before anything authenticates.** A
    pinned fingerprint that does not match fails the connect; with
    no pin, the key is shown and trusted on first use.
  - **Auth is an Ed25519 key the page generates and keeps**, or a
    password. RSA host keys are accepted.
  - A busy device (close 1013) is retried with backoff, and the page
    sends its own keepalive so a quiet session outlives the relay's
    idle close.

  Proven by `script/drt-ssh-page-gate.sh` against a stock OpenSSH
  sshd, in CI and before the release packages the page: stock `ssh`
  over ProxyCommand, the page signing in with a pinned key, a
  resize, a second page and stock `ssh` at once beside an open
  session, a wrong pin refused before anything authenticates, TOFU,
  an exit status, and no uncaught error in any page.
- **SSH in a browser, over browser access** (row 5 of
  `doc/ssh-transport-matrix.md`). The SSH module's `Ssh.connect`
  takes a `{readable, writable}` pair of Web Streams as well as a
  WebSocket URL, so a page runs SSH over a stream from
  `drt_browser_access.js` to an sshd in a `webrtc` block's scope:
  directly between the browser and the host, with no relay. Host-key
  pinning is unchanged, and a stream the host refuses fails the
  connect with the host's CLOSE byte as its `code` (0x48 for a target
  out of scope).

  The same gate proves it: a `webrtc` host scoped to the test sshd,
  signaling through the M0 mock, and the page's module signing in,
  running a command and returning its exit status over WebRTC; a
  wrong pin refused before anything authenticates; and a port out of
  scope refused with 0x48.
- **Direct mode** (`doc/BrowserAccess.md` §3.4): with the `webrtc`
  block's `direct` on, a browser holding the host's record makes a
  session with no signaling at all. The browser chooses one ICE
  value as its ufrag and password; the host makes the session from
  the first binding request addressed to it, and keeps it only when
  the request passes integrity against the host's password. The
  record is the whole grant, up to `max_sessions` and to the scope,
  and the browser's certificate is not checked, so whatever runs
  over the stream authenticates the ends. SSH does.
  - `drt_browser_access.js` gains `direct(hostRecord)`.
  - `ssh.html` follows `#rtc=<record>&user=…[&to=host:port]`, and has
    a host-record field beside the relay URL. The page grows to
    894,179 bytes (+26.7 KB, +9 KB gzipped) for the client it now
    inlines.
  - `drt-rtc`'s host tests cover a session from the record alone, and
    nothing without `direct`, with a wrong password, or with a
    browser's own short ufrag. The SSH page's gate reaches the stock
    sshd in direct mode, through the library and through the shipped
    page with its CSP.
- **The `webrtc` block** (`doc/BrowserAccess.md`). A browser builds
  its session from the host's presence record with no answer round
  trip, and the host carries Wisp v1 streams over the data channel
  to the block's `scope` and to nothing else: checked before any
  connection, and again on the resolved address, so a name in scope
  that resolves to loopback or a metadata address is refused. One
  UDP socket and one set of ICE credentials serve every session. The
  block reports its record, sessions and streams on a queue and
  takes `open` and `close` on another; how the two records met is
  the program's business, so Discofetch's API is not in the binary.
  On str0m 0.23 with its pure-Rust crypto, in `full` by the owner's
  decision at a measured +2.78 MB, until plugins can carry it.
  `webrtc` and its event names are working names.
- **The `ws` connector**, in `full`: an outbound WebSocket a node
  holds by handle, `host:ws/connect`, `send`, `recv` and `close`.
  Node-owned like `socket`'s handles, with `vital` and `wake` meaning
  what they mean there. The connection runs on the connector's own
  runtime, so it answers pings while its owner is parked, and
  `idle_ms` closes one that has gone silent. The scope is `rest`'s
  origin allowlist, parsed by `rest`'s own code:
  - `headers` go on the upgrade where the program cannot read them
  - the resolved address is checked before anything connects
  - `extra_roots` are trusted beside the public ones

  **`wss://` only, with plain `ws://` to loopback alone**, because
  the upgrade carries the credential. A plain origin off this
  machine is refused in the scope at boot, at connect, and again on
  the resolved address.
- **The browser access client library**, `drt_browser_access.js`
  with `drt_browser_access.d.ts`: the browser half of
  `doc/BrowserAccess.md` as one ES module with no dependencies,
  shipped with every release and every dev build. `offer()` makes
  the browser's record; `accept(hostRecord)` builds the answer from
  the host's record, object or text, and resolves on `hello`;
  `session.connect(host, port)` gives a TCP stream to the host's
  scope as a `readable`/`writable` pair of Web Streams, split at the
  16 KiB message cap and paced by Wisp credit. Signaling stays the
  page's: the module never opens a socket. Proven against the shared
  vectors, and in Chromium against a real host: three sessions at
  once, 1 MiB each through the echo intact, and an out-of-scope
  connect refused with `0x48`.
- **Browser access signals over a socket to the Discofetch API**
  (`doc/BrowserAccess.md` §7.1). `stdlib:browser-access`, a program
  the binary carries, does it:
  - takes a browser's record as a JSON object, as the API sends
    it, or as its text, and checks the same rules either way
  - holds one socket, authenticated with the advertise token: from
    `args.key` when set, else from an `authorization` header the
    `ws` scope injects, so the program never holds it
  - publishes the host's record on every connect and every change
  - opens a session only for a browser the API announced, and
    closes it on `bye`
  - reports one `outcome` per session
  - reconnects with jittered backoff from 1 s to 30 s, while
    sessions carry on without the socket
  - stops for good on a close code in 4000–4099 (4001 replaced,
    4003 credential refused), so `drt start` exits

  The contract's seven host tests run against a `wss://` stub of the
  API, in `crates/drt/tests/signal.rs`.
- **`webrtc.stun_refresh_s`**, default 25 as before: how often the
  host re-asks its STUN servers. This keeps the session socket's NAT
  mapping alive between sessions and re-reports the record when the
  mapping moves. It was a constant; a test can now shorten it.
- **The numeric tier**, on in `full` and `web`: `array`, its kernels,
  and the vendored libm that makes float results the same bits on
  every target. `slim` and `wasi` stay without it, byte for byte.
  The config's `numeric` bounds now reach the core
  (`dv_numeric_set_max_elements`, `dv_numeric_set_max_tier`), and the
  fast-tier audit flag is the core's own reading.
- **A `drt p2p` call with no path says what this side's network is**
  (`doc/P2P.md` §1). When the session does not come up, the failure
  ends with `drt netcheck`'s verdict for the caller's network,
  measured against the call's own `--stun` servers: `relay` names
  `--fallback` and `--relay`, a better verdict points at the far side,
  and a network that could not be measured says why (two `--stun`
  servers are needed). Only a call with no carrier measures; a refusal
  before the session, such as a fingerprint that differs, does not.
- **A program file may open with a `#!` line.** drt skips a first
  line starting with `#` when it reads a program or module file, as
  stock Lua's `loadfile` does, so a file that begins
  `#!/usr/bin/env -S drt run -f` runs as `./tool`. The line break
  stays, so tracebacks keep the file's own line numbers. Source that
  never was a file (`drt run -c`, stdin, guest `load`) is unchanged,
  as in Lua.
- **`drt completions <shell>` prints a tab-completion script.** For
  bash, zsh, fish, elvish and PowerShell, generated from the same
  command definition that parses the command line, so it completes
  exactly the verbs and flags the build carries. `eval "$(drt
  completions bash)"` in `~/.bashrc` turns it on. It completes verbs,
  flags and paths, not live values such as a deployment's name;
  PowerShell's completes verbs and flags but not a positional's
  values, such as the shell `drt completions` takes. CI
  checks it in bash on Linux, Windows (Git Bash) and macOS (its own
  bash 3.2), in Windows PowerShell 5.1 and pwsh 7, and that zsh loads
  it.
- **One installer, eight release assets: `start`, `install`, `get` and
  `help`.** Each release carries `start.sh`, `install.sh`, `get.sh` and
  `help.sh`, each also as `-drt.sh`; `help` prints the usage.
  `install.ps1` does the same on Windows, in PowerShell 5.1 and 7,
  and ships the same eight ways as `.ps1`. `start` installs the latest stable release; `install`
  and `get` act on the release that shipped them, `get` saving the
  verified binary in the current directory instead of installing it.
  Every copy takes `--version`/`-r`/`--release <version>` (alone, it
  prints the copy's release), `latest`, `dev`, `list`, `list-all`,
  `check`, `use <version>` and `remove [version]`. Releases install
  side by side under `<prefix>/share/drt/versions/`, with `bin/drt`
  linked to the one in use. When the mirror does not answer, the
  binaries come from GitHub Releases, and `latest` from GitHub or, last,
  `changelog.json` on main; dev builds, which the mirror does not carry, are found
  through the release log, `.github/release-log` on the `release-log`
  branch, which each publish rewrites (`doc/Release.md`, Installing).
  An install also sets up tab completion from the release's own
  `drt completions`: files under the prefix that bash-completion, zsh
  and fish find by themselves, and a `completion.ps1` on Windows. zsh
  outside `/usr/local` and PowerShell read only what a profile names,
  so the install prints the line to add rather than edit the profile.
- **`drt p2p <peer> -p <port> -- <cmd>` runs a client through the
  call in one command (`doc/P2P.md` §2.1).** Once the call is up and
  every `-p` port is bound, drt runs the command with this terminal's
  stdio; when it exits, drt exits with its status and the call ends,
  as with `ssh -L … host cmd`. It is for clients with no
  `ProxyCommand`, such as RDP:
  `drt p2p drt://match.example/v1/mypc -p 13389 -- xfreerdp /v:localhost:13389`.
  The command needs a bound `-p <local>`, belongs with a call only,
  and is a command-line argument, not a key of the `p2p` block.
- **The `ssmtp` scope takes `reply_to`, where answers go** (issue #29).
  A deployment that sends from a `no-reply@` nobody reads lost every
  answer, and the only way to get them was to put a read address in
  `from`. `reply_to`, beside `from`, is written as the `Reply-To:`
  header; the envelope sender stays `from`. It is the operator's and
  never the program's, for `from`'s reason: a program that could set it
  would send as the deployment with the answers diverted anywhere. An
  address with no `@domain`, or one carrying a line ending, is refused
  at startup.
- **An `xmpp` connector: a program chats as one account the deployment
  names.** `host:xmpp/connect` logs in (STARTTLS by default, direct TLS,
  or plain text to loopback only; SCRAM-SHA-256, SCRAM-SHA-1 or PLAIN)
  and answers a handle; `send`, `presence`, `recv` and `close` take it.
  The scope holds the JID, the password (a `Secret`, resolved once) and
  `allow`, whom a program may write to; the program holds neither the
  account nor the password. Sessions are node-owned with `vital` and
  `wake`, as `ws`'s are, and answer the server's pings while their owner
  is parked. `full` only. Not built: reconnect, roster, joining a
  multi-user chat room, SRV lookup. Example `38-chat-over-xmpp`.

### Changed

- **A dev build ships Linux arm64 beside x86_64.** The dev fast path
  built `drt_linux_x86_64_musl` alone; it now also builds
  `drt_linux_arm64_musl` and its `_slim`, natively on the arm64
  runner as a release does, so `install.sh -r dev` installs on a
  Raspberry Pi or an arm64 server. macOS, Windows and wasip2 stay
  behind `full`.
- **The SSH page has a setup form, connection states, and a hidden
  caller secret.** The form picks a peer, a host record or a relay,
  and names the user, the target on the peer (`to`), a STUN server
  (`stun`, which a peer on another network needs) and the pins. The
  caller secret has its own password field, and `k` in a link or a
  `?k=` in an address moves into it and out of the address bar. A
  ticked box remembers it per peer in this browser's IndexedDB, not a
  cookie, which would reach whatever server serves the page. The
  page tracks idle, calling, connecting, signing in, connected,
  closed and error: Disconnect (Cancel while connecting), and
  Reconnect after a logout, a lost connection or an error, work
  without a reload, and so does an edit to the link's fragment.
- **`DRT_PREFIX` names the install prefix, not the bin directory.**
  The binary goes under `$DRT_PREFIX/bin` and `$DRT_PREFIX/share/drt`,
  and `--prefix` says the same. An install from before this release
  left a plain file at `bin/drt`; the next install replaces it with
  the link.
- **`drt netcheck --json` says whether anything was measured.**
  `"measured": false` when no probe cost a packet: the verdict is then
  `relay` as the fallback that works on any network, not as a
  finding, and the verb exits non-zero, as its help now says. The
  text output is unchanged.
- **Plugins are wired, and have been since 0.7.0.** Behind the
  non-default `plugins` feature, `drt start` takes a `plugins` block
  and runs each family through `drt-plugin`, refusing a plugin that
  would shadow a builtin family. 0.7.0's notes did not say so;
  0.7.0-rc.2's "built as a crate and not wired" was true when written.
- **diluvium 0.15.1 -> 0.17.4, dv ABI 1 -> 2.** The pin names the
  tag, `v0.17.4`, rather than following diluvium's default branch,
  where ABI 3 lands when 0.18.0 ships. Over 0.17.1 it carries a
  build-script fix for `diluvium-sys` under a native Windows GCC,
  which drt's Windows CI row found (0.17.2), the fix for `export`
  writing past the code array, and the spawn handle's `child.ref`,
  `child.push` and `host.ref` that sibling instances meet through.
  The core now makes more objects at setup, so iteration order over
  table and function keys differs from 0.17.2's
  (`tests/determinism/03-reproducible` is re-captured); it still
  agrees across every `numeric` target, and a program relying on
  it was relying on the setup.
- **`buildinfo`'s `features` is read off the core** (`dv_features()`)
  instead of stated per profile, and says what the core says:
  `regex,json,msgpack,snapshot`, plus `numeric` where it is on, in
  the core's own order. A custom build reports its core's list rather
  than an empty one. `diluvium_version` is still stated, because
  0.17.4 has no `dv_version()`.
- **A serving peer keeps an identity file.** A listening or parked
  `drt p2p` writes `~/.drt/p2p/identity.json` (`p2p.identity_file`
  to put it elsewhere) and a `webrtc` block writes its
  `identity_file`, relative to the config file: the ICE credentials
  and DTLS certificate, created `0600` when missing, so the record
  and fingerprint survive a restart. A file that exists and does not
  parse is refused, never replaced.
- **What a release carries, and what its page says.** Beside the
  binaries: `ssh.html`, `drt_browser_access.js` and `.d.ts`,
  `drt-browser-<version>.tgz` (the npm form of `drt_web.tar.gz`,
  which now also holds the SSH client modules and the config schema)
  and `NOTES.md`, the whole entry as a file the mirror can vouch for.
  A release body opens with the entry's overview and links the full
  notes; a dev build's body is the newest entry's overview and the
  commits since the dev build before it. Dev builds carry the web
  build, the client and the page; they still skip wasip2 and Windows.
- **`connectors/ssh` is built from the russh fork** (0.63.2 plus one
  wasm-only commit, `Cargo.toml`'s `[patch.crates-io]`), so one
  russh serves the native connector, `drt ssh` and the page. Nothing
  changes off wasm.
- `drt tunnel --park`'s stderr line is `parked at <base>` and no
  longer names what it delivers to; `doc/Relay.md` follows.
- **A pull request records its change in `changelog.d/`, not in
  `CHANGELOG.yaml`.** Each PR adds one `changelog.d/<name>.yaml` of
  section keys and bullets. `render md --newest`, which a dev build's
  notes use, includes them; `fold` moves them into the newest entry in
  the release-prep commit, and `release-check --publish` refuses while
  any are left. Two open PRs no longer conflict in `changelog.json`.
- **`ssmtp/send` refuses a call that names `reply_to`.** It was ignored
  without a word, so a program that asked for one sent mail whose
  answers went nowhere. The refusal says the scope is where it is set.

### Deprecated

- **A top-level `p2p` block is read as `commands.p2p` for one
  release**, with a warning. `turn.key_file` and `turn.key_env` are
  `turn.key` as `{"file": ..}` and `{"env": ..}`, and
  `wireguard.private_key_file` and `private_key_env` are
  `wireguard.private_key` the same way; each still reads, in the
  order it always did, with a warning naming its replacement.
  Examples 11, 19, 20, 21 and 22 use the new spellings.
- **The `tunnel` config block is read as `commands.p2p` for one release**,
  each key warned about with its replacement: `claim` is `relay` (or
  `peer`, without the `rtc:`), `bind` is `ports` (the port only, on
  127.0.0.1), `to` is `forward`, `park` stays `park`, and `listen`
  (an ip:port) is `listen_ws` with `host`. Examples 11, 14 and 19 are
  spelled with the verb and the block.
- **`drt tunnel` is `drt p2p` now, and goes away in a release.** A
  call (`drt tunnel wss://…`, `--local`) or a park (`--park … --to`)
  prints the `drt p2p` form of what it was given on stderr and runs
  as that. `drt tunnel --listen`, the WebSocket to TCP bridge, runs
  as `drt p2p --listen-ws`, which the `bridge` block is under `drt
  start`.
- **`--header 'Name: value'` on the tunnel verbs is `--H name=value`
  on `drt p2p`**, with `auth=<token>` for a bearer token.

### Fixed

- **`drt tunnel --listen` answers websockify's `binary` subprotocol.**
  A browser client built with Emscripten (FreeRDP's wasm build is
  one) opens `new WebSocket(url, ['binary'])`, and Chromium fails a
  handshake that offered a subprotocol and got none back, so the
  bridge refused every such page. It now answers `binary` when
  offered and sends no header otherwise, which makes
  `drt tunnel --listen <addr> --to <host:port>` a drop-in for
  websockify in front of one fixed target. `base64` is not spoken.
- **A release commit gets no dev build beside its release.** The
  merge of a release-prep PR reached `main` before its tag, so
  `dev-build.yml` cut a dev tag on the same commit the real Release
  run was building. `script/release-commit.sh` recognises that commit
  (newest changelog entry released, and tagged there or released by
  it) and push and scheduled runs skip it; a dispatch still cuts.
- **Several `DrtTerm`s in one page are separate kernels.** The page's
  filesystem and output sink were module-wide, so a second terminal
  took both: the first one's commands read the second one's files
  and printed into its sink, and only one `repl` stream could run at
  a time. Each terminal now installs its own filesystem and sink for
  the length of every call that runs its commands, and the
  `two-kernels` browser check runs two at once (issue #82).
- **A root install runs for every user.** The installer built each
  version folder with `mktemp -d`, which makes it 0700, so after
  `curl ... | sudo sh` the bin link pointed into a folder only root
  could enter: other users got "command not found" and a systemd
  `DynamicUser` service failed with 203/EXEC. The folder is now 0755.
  On a machine installed before this, `sudo chmod 755
  /usr/local/share/drt/versions/*` repairs it.
- **The Windows installer says when the execution policy blocks the
  completion line it suggests,** and gives
  `Set-ExecutionPolicy -Scope CurrentUser RemoteSigned`.
- **Ctrl+Backspace deletes a word in `drt repl` on a native terminal.**
  Terminals send BS for it, and crossterm reported BS as Ctrl+H, which
  nothing binds, so the word stayed while Ctrl+arrows moved by words.
  The REPL now reads it as the page always has.
- **Browser access readers skip the candidate lines §2.1 says they
  skip** (issue #38). `Record::decode` and the client library's
  `parseRecord` kept every `candidate:` line, so a TCP or relay line
  in a record reached the answer SDP a browser applies. Both now drop
  a line that is not UDP, not `host`/`srflx`/`prflx`, names an mDNS
  `.local` address, or does not read as a candidate; the size and
  count limits still apply to the record as received. The vectors
  gain two records with such lines, and their expected answers.
- **`drt p2p --help` and `drt tunnel --help` name the config block as
  `commands.p2p`.** They said "the `p2p` block", which is the key 0.8.0
  deprecates at the top level.
- **`drt netcheck --probe-at` refuses a vantage this run already
  contacted, for v6 too.** The guard compared text, so a v6 address,
  which a view writes as `[addr]:443`, never matched, and the check
  that keeps a probe from reporting a false `connected` was off for
  v6. The same prefix test refused `10.0.0.1` when `10.0.0.12` had
  been contacted. It now compares parsed addresses.
- **A crypto call naming a key cannot take the process down.** An error
  that quoted a caller's key or label name cut it at 64 bytes, and a
  name with a multi-byte character across that cut made the host
  panic, ending every node under `drt start`. The quote is cut on a
  character boundary.
- **The `ldap` connector skips search result references.** A directory
  that answered one (a referral object under the base; Active Directory
  on a subtree search from a domain's root) made `bind`, `groups` and
  `search` panic the host. References are skipped, and still not
  followed.
- **`drt p2p --fallback` is taken only when no direct path exists.** It
  was taken on any failure of the direct attempt, so a `--fingerprint`
  that differed, or a signalling server's refusal, sent the call through
  the fallback, which cannot check a fingerprint. Such a call now fails
  with the refusal.
- **A relay never reads a caller's destination as a file.** `drt p2p
  <record file> --relay <peer>` sends the record the file holds, where
  it sent the path for the relay to look up on its own disk; a relay
  reads the destination as an address or a record only.
- **A backing or a plugin named `aloecrypt` is refused**, as one named
  for any other builtin family is; it was accepted and then lost to the
  builtin.

### Known issues

- **`numeric.max_elements = 0` is not handed to the core.** Here a
  stated zero is a real bound; in `dv.h` 0 means no limit, so passing
  it on would turn the tightest bound into none. It is withheld
  instead, which leaves the core at its default -- also no limit --
  and 0.17.4 enforces neither bound yet, so nothing behaves
  differently today. Needs a "no limit" sentinel upstream.
- **The `webrtc` block has only been proven on one machine.**
  Chromium connects to it, several sessions at once, through
  `drt start` and a signaling program; nothing has yet crossed a NAT,
  and server-reflexive gathering has not met a real STUN server.
- **Hibernation changes `pairs` order over table and function
  keys.** The core's snapshot does not carry the identities those
  keys hash by, so a restored instance iterates an untouched table
  in a different order, and the objects it makes after waking get
  offset identities. Scalar keys are unaffected. Pinned by a test
  and reported upstream (`doc/Snapshot-Identity-Upstream.md`).
- **Without `numeric`, `math` and `^` are the platform's.** `slim`
  and `wasi` keep the platform libm, so their float results are not
  guaranteed across targets: native `slim` on glibc answers
  `math.atan(π)` one bit away from the `numeric` builds. And
  iteration over table and function keys differs between builds
  with and without `numeric`. The claim, tier by tier, is
  `tests/determinism/README.md`.
- **`json` turns `-0.0` into the integer `0`.** The core writes an
  integral float without a fraction, and `-0` decodes as an integer.
  Same on every target; `msgpack` keeps sign and subtype.

### Upgrading

**Drain or replay hibernated instances before upgrading a
deployment that holds them.** A snapshot taken under dv ABI 1 does
not restore under ABI 2; that is the ABI bump doing its job.

**Two things a program can see change**, both from diluvium 0.16.0:
`tostring` of a table, function or coroutine prints `table: #N`, an
identity, where it printed an address; and `pairs` over keys that
are tables, functions, userdata or coroutines visits them in
creation order. A program that scraped the hex out of `tostring` was
scraping an address; `string.format("%p")` still gives one.

**`drt tunnel` is `drt p2p`.** Every old command still runs this
release and prints its new spelling on stderr; move units and
`~/.ssh/config` lines before the next one.

| 0.7.0 | 0.8.0 |
|---|---|
| `drt tunnel wss://…/s/<label>?k=…` | `drt p2p --relay wss://…/s/<label>?k=…` |
| `drt tunnel wss://… --local 127.0.0.1:2222` | `drt p2p --relay wss://… -p 2222` (127.0.0.1 only) |
| `drt tunnel --park wss://…/park/x?k=… --to 127.0.0.1:22` | `drt p2p --park wss://…/park/x?k=… --forward ssh://127.0.0.1:22` |
| `--header 'Authorization: Bearer T'` | `--H auth=T` |
| `drt tunnel --listen 0.0.0.0:8443 --to …` | `drt p2p --listen-ws 8443 --host 0.0.0.0 --forward …`, or the `bridge` block under `drt start` |

In a config, `tunnel` becomes `commands.p2p`: `claim` is `relay`, `bind` is
`ports`, `to` is `forward`, `park` is unchanged, `listen` is
`listen_ws` with `host`; a `tunnel` block is still read with one
warning per key.

**`drt buildinfo` says more.** `features` is
`regex,json,msgpack,snapshot`, plus `numeric` in `full` and `web`,
where it was `regex`; `verbs` gains `kv`, `ldap`, `p2p` and `ssh`;
`connectors` gains `aloecrypt` in every profile, and `ldap`, `xmpp`,
`ws`, `net` and `kv` in `full`. A package whose `requires.features` named
`regex` is still admitted. Anything that compares `buildinfo` output
needs the new lines.

**`drt ps` works now**, against a deployment with an `ssh` listener:
add `{"scheme": "ssh", "address": "127.0.0.1:2222"}` to `listeners`,
set `identity.host_key_path`, and put the asking key in `principals`
or `~/.ssh/authorized_keys`; `--pause`, `--resume` and `--stop` need
a key holding `host:*`.

**`host:ssh/shell` is a new capability**, granted by name; a grant
of `host:ssh/exec` does not include it.

**A serving `drt p2p` or a `webrtc` block writes an identity file**
(`~/.drt/p2p/identity.json`, or `webrtc.identity_file`, relative to
the config). Keep it: a new one is a new record and a new
fingerprint, and every peer or page holding the old record stops
reaching the host.

**Embedding the web build:** `drt_web_bg.wasm` grows from 3.4 MB to
5.5 MB for the in-page SSH server, and `drt_web.tar.gz` carries more
files; the same set is the npm package `drt-browser`. `drt-term.js`'s
`attach` is unchanged unless it is passed `ssh`.

**Scripts that list release assets:** `NOTES.md`, `ssh.html`,
`drt_browser_access.js` and `.d.ts`, and `drt-browser-<version>.tgz`
are new, and dev builds now carry the web pieces too.

**From a `v0.8.0-dev.*` build:** `hello.scope` is an array on every
`hello` again (dev.17 omitted it), `drt tunnel rtc:<peer> --to X` is
`drt p2p <peer> -p :X`, and the browser library's `answer` and
`listen` sessions resolve only once the caller's `hello` and credit
are in.


## [0.7.0] - 2026-09-21

`v0.7.0` &middot; dv ABI 1 &middot; diluvium `7f952d86ec7f` (v0.15.1)

**The old asset names stop shipping.** v0.6.0-rc.2 renamed every
artifact to `doc/ALIGNMENT.md` §4's spelling and carried the old
name beside the new one for the overlap the rule asks for. That
overlap ran three candidates, and this one ends it.

### Install

```sh
curl -fsSL https://software.aloecraft.org/releases/diluvium-drt/v0.7.0/install.sh | sh
```

### Connectors

- `full`: `time`, `fs`, `crypto`, `sql`, `ssh`, `rest`, `ssmtp`, `exec`, `data`, `socket`, `listen`
- `slim`: `time`, `fs`, `crypto`, `listen`
- `wasi`: `time`, `fs`, `crypto`, `sql`, `listen`
- `web`: `time`, `fs`, `crypto`

### Core features

- `full`: `regex`
- `slim`: `regex`
- `wasi`: `regex`
- `web`: `regex`

### Added

- **Every release's notes carry the command that installs it.**
  `curl -fsSL <mirror>/<tag>/install.sh | sh`, under an `Install`
  heading beside the summary, rendered from the changelog like
  everything else downstream of it. Releases published before this
  one get the same command with `DRT_VERSION=<tag>` on the `sh`,
  because their copy of the script predates the fix below and
  would otherwise install something else -- the rendered command
  is correct for every release in the file, not only the new ones.

  The `DRT_VERSION=` goes on `sh` rather than in front of `curl`,
  which is not a style choice: an environment prefix applies only
  to the command it precedes, so `DRT_VERSION=… curl … | sh` sets
  it for `curl` and the shell that reads the script never sees it.
  That spelling fails by installing the wrong version silently.
- **A dev build on every merge to `main`, published.** Which removes
  the reason to cut a candidate just to get a commit into someone's
  hands: `v<version>-dev.<n>` builds the Linux leg alone, skips the
  slow suites, carries no changelog entry, and is always a
  prerelease. The ten newest are kept and older ones pruned. A daily
  06:17 UTC run is the backstop for a push that failed or never
  queued, and on a quiet day it builds nothing.

  The number is allocated by creating the tag before anything
  builds, because the release tags at the *end* of a run that takes
  minutes -- so without that a second merge during a build would
  pick the same number.
- **The REPL prints values rather than addresses.** Every table came
  back as `table: 0x55c8…`, `host` included, which made the Tab
  completion built so `host.<Tab>` works into half a feature. `host`
  now shows its wired surface a dot deep. Rendering is bounded by
  depth, entry count and length; a table that holds itself renders
  `<cycle>`; the array part keeps its order and the rest is sorted,
  so one table prints one way.
- **A REPL error inside a function carries its stack**, and one
  raised at the prompt does not -- its message already says
  `repl:1:`, so frames under it would repeat the first line.
- **The REPL line is coloured as it is typed**, against Diluvium's
  own keywords: `global` is reserved here and is not in Lua, and an
  f-string opens `$"`. The browser REPL gets this too.
- **A cross-platform host-privilege probe** (#32),
  `drt_platform::privilege`. The `CAP_NET_ADMIN` read moves out of
  `wireguard.rs` and answers on every target: the capability mask on
  Linux, root on macOS, an elevated token on Windows, and "cannot be
  asked" everywhere else. Four states rather than a `bool`, because
  *cannot tell* collapsed into *no* is what cost an operator an hour
  in #21 -- and because only Linux reads the privilege itself, so
  macOS and Windows report `Likely` from a proxy rather than
  claiming to have established it. `drt wg check` gains a Windows
  arm: `wintun.dll` beside the binary, which is how kernel mode
  fails there, and the elevated token beside it.
- **The browser tier reports what an agent costs**, and a `drt
  start` session hands out the deployment it is driving. So an
  Instances panel beside a Terminal tool shows the agents that
  terminal started rather than a separate set of its own, and
  `usage(id)` gives instructions, peak kilobytes and bytes held now
  -- which reached the outside only inside an event a *guest*
  triggered, so a page driving the swarm could not see what its own
  instances cost. `allowUnsafeDebug` opens the whole `debug`
  library for a debugger, off by default everywhere.
- **`timeout` is a reply status.** A connected call the host stopped
  waiting for now says so rather than reporting `error`: an error
  says the work was attempted and failed, a timeout says nobody
  knows and the work may still be running, and a caller deciding
  whether to retry or fall back to another provider needs to tell
  them apart. Added under `Status`'s growth rule, so a guest built
  before it existed reads an unknown status and treats it as an
  error, which is the old behaviour exactly.
- **`drt tunnel` sends a credential as a header.** `--header
  'Authorization: Bearer …'`, repeatable, and `headers` in the
  `tunnel` block put a key on the handshake of every leg the tunnel
  dials instead of in the URL's `?k=`, so the URL carries no secret
  into the request line every proxy and access log records. Flags
  merge over the file per name, as every other tunnel key does, and
  a header beside a `listen` is refused as a key from another mode
  is. The relay reads `Authorization: Bearer <key>` at the same door
  as `?k=`: the header is the credential when present, a URL key
  that disagrees with it is refused, and a scheme it does not read
  is a bad key rather than an absent one.

### Changed

- **The REPL quotes strings.** `type(os)` printed `nil` and now
  prints `"nil"`, which is the point: the string `"nil"` and the
  value `nil` used to print the same three characters, and so did
  `"42"` and `42`. It also keeps one value printing one way whether
  or not it is inside a table.
- **Windows stops being a reduced platform, and the `windows`
  profile stops existing.** `exec` opened with a `compile_error!`
  calling itself unix-only because it needed process groups; that
  is now `drt_platform::process::Tree`, a process group on unix and
  a Job Object with kill-on-close on Windows, swept on drop so
  every exit path from a call that started a program is covered
  without each path remembering. So `exec` cross-builds with
  everything else, and Windows builds `full` and `slim` like every
  other native target: `drt_windows_x86_64.exe` is `full` now. The
  profile that existed only to mean "`full` minus `exec`" is
  deleted rather than redefined as a synonym, because a platform
  that needs its own profile is a platform that is behind, and the
  honest way to record that it caught up is for the profile to stop
  existing. Four differences are real and are named in the
  connector rather than papered over: `argv` is bytes on unix and
  UTF-8-checked text on Windows, with a refusal by name rather than
  a lossy conversion, since a replacement character in a path is a
  different path; `argv[0]` cannot be handed over separately from
  the file the child was started from; there is no executable bit,
  so the `PATH` search tries `PATHEXT`'s suffixes the way a shell
  does; and an exit is a code, never a signal. The 127 contract
  holds on both. CI also runs `cargo test` on Windows now, which
  nothing did before: a platform whose code is never executed on
  that platform is a platform that is only claimed to work.
- **`drt tunnel` says what it is doing.** A tunnel with nothing to
  do was silent, which is what a broken one looks like. Each half
  now says so on stderr: the device that it parked and to where,
  once and again after a failure, never on the routine re-park a
  claim or the relay's idle close brings; each leg claimed and each
  session ended; the `--local` and `--listen` halves every
  connection bridged or refused, by peer, where a refused one used
  to close without a word; and the `ProxyCommand` half, when a
  person runs it at a terminal, that it connected and what stdin is
  for -- under ssh it stays silent, as every ProxyCommand tool
  does. No line shows a URL's query, which is where a `?k=` key
  lives, and the dial's own errors drop it too.

### Removed

- **`drt_linux_static_x86_64`, `drt_slim_<platform>` and
  `drt_wasip2.wasm`.** The release carries only the §4 names:
  `drt_<os>_<arch>[_<libc>]`, the profile last, `drt_wasi.wasm`
  for the portable build. A consumer that still fetches by an old
  name gets a 404 at its own runtime, which is the failure the
  overlap existed to defer and not to prevent forever.
  `install.sh` keeps its fallback to the old name, since a pinned
  tag older than v0.6.0-rc.2 has only that one.

### Fixed

- **`install.sh` fetched from a release installs that release.**
  It defaulted to `latest` regardless of the directory it was
  served from, so `curl <mirror>/v0.7.0-rc.2/install.sh | sh`
  installed v0.4.2 -- the URL named one version, the binary was
  another, and nothing said so. The release workflow now stamps
  the copy it uploads with its own tag, so the script published
  with a release installs that release; the checkout's copy still
  says `latest`, and `DRT_VERSION` still overrides both.

  This also means `latest/install.sh` pins to whatever `latest`
  resolves to at the moment it is fetched, rather than re-resolving
  `latest` when it runs. For the `curl | sh` front door those are
  the same thing. For a saved copy they are not, and pinning is
  the better of the two: the script and the binary it fetches then
  come from one release instead of two.

  The stamp is checked in the workflow rather than assumed. A
  `sed` that matched nothing would publish exactly the script this
  replaces, so the step greps for the stamped line and fails the
  release if it is not there.
- **No socket drt dials or accepts keeps Nagle on** (#33). A tunnel
  is interactive by definition, and every pair of small writes on a
  socket with Nagle on paid a delayed ACK -- 40 ms on Linux, 200 on
  Windows -- once per hop: an RDP session through a parked leg on a
  LAN felt it as lag, and a two-write pair measured 48 ms on
  loopback with the client itself already `TCP_NODELAY`. The option
  is now set on every TCP stream the runtime creates or accepts:
  the tunnel's dials and accepts and the stream it hands the
  WebSocket client, the relay's accepts, the userspace WireGuard
  forwards, the HTTP listener's connections, the sockets the
  `socket` connector hands a program, and the `rest`, `ssmtp` and
  `netcheck` dials. Two tests pin it, at the bridge and at the
  socket connector, by measuring the pair.


## [0.7.0-rc.2] - 2026-09-17 (prerelease)

`v0.7.0-rc.2` &middot; dv ABI 1 &middot; diluvium `7f952d86ec7f` (v0.15.1)

**A newer language inside, and the version fact that goes with it.**
The embedded core moves to diluvium 0.15.1, which brings `continue`
in every loop form and a `_DILUVIUM` version global. The dv ABI is
unchanged at 1, so nothing a package requires of the ABI moves.

Diluvium stopped versioning as Lua's number plus a build counter,
and this release follows: the compatibility fact beside the embedded
revision is `diluvium_version` now, where it was `diluvium_build`.
A version orders at least as well as a counter and says more, which
was the whole job of the field.

### Install

```sh
curl -fsSL https://software.aloecraft.org/releases/diluvium-drt/v0.7.0-rc.2/install.sh \
  | DRT_VERSION=v0.7.0-rc.2 sh
```

### Connectors

- `full`: `time`, `fs`, `crypto`, `sql`, `ssh`, `rest`, `ssmtp`, `exec`, `data`, `socket`, `listen`
- `slim`: `time`, `fs`, `crypto`, `listen`
- `wasi`: `time`, `fs`, `crypto`, `sql`, `listen`
- `web`: `time`, `fs`, `crypto`
- `windows`: `time`, `fs`, `crypto`, `sql`, `ssh`, `rest`, `ssmtp`, `data`, `socket`, `listen`

### Core features

- `full`: `regex`
- `slim`: `regex`
- `wasi`: `regex`
- `web`: `regex`
- `windows`: `regex`

### Added

- **`crypto/hash` takes an `alg`.** `sha256` stays the default and
  every existing caller is unchanged; `sha1` is reachable by naming
  it. The `sha1` crate was already compiled into the connector and
  reachable only as TURN's HMAC, so the code shipped and the
  capability did not, and a program needing a git object id or a
  WebSocket accept key wrote SHA-1 in Lua inside the sandbox. It is
  an interop digest and signs nothing: `hmac`, `jwt_sign` and
  `derive` are untouched. An `alg` this host does not know is
  refused by name rather than falling back, because a program
  comparing hex against an external value would read a substituted
  digest as a mismatch and blame its own input.
- **A plugin manifest type, still wired to nothing.** `drt-plugin`
  can now read a `<name>.plugin.json`: the family it answers, how
  its byte stream is obtained, which instance its process belongs
  to, and the limits it asks for. Absent scope means `node`, so a
  plugin that says nothing about sharing does not get shared. A
  `tcp` manifest carries no address, since where a service listens
  is the deployment's fact. Nothing in a deployment reaches this
  yet; `doc/Plan-0.7.0.md` §7 is the sequence.
- **A `windows` profile, and an unprefixed Windows binary.**
  `drt_windows_x86_64.exe` is `full` minus `exec`: every connector
  and verb `full` carries except the one that is unix-only by
  `compile_error!`, so a Windows box gets `drt tunnel`, `drt
  netcheck`, `drt wg`, the relay, STUN and TURN blocks, and the
  ssh, sql, rest, ssmtp, data and socket connectors from a release
  binary rather than from a checkout. Named rather than left as
  `custom`, because a profile is what `requires.connectors` is
  admitted against and what the examples gate skips by.
  `drt_windows_x86_64_slim.exe` continues as the distribution-size
  profile, as on every other platform, and `BUILDINFO.txt` gains
  `profile.windows.connectors` and `profile.windows.features`, read
  off the binary on a Windows runner. Both binaries are run there
  before they are uploaded: `--version`, a program, `buildinfo`, a
  WireGuard key pair and its public half derived again, and the
  examples gate. The gate's `needs_build` now takes a list of the
  profiles an example's feature set is in (a lone string still
  names one), and fourteen examples that said `full` say `full` or
  `windows`, so the tunnel, relay, STUN, TURN, WireGuard, ssh, sql,
  rest, mail and parquet examples are driven on Windows rather than
  skipped by name; the three that stay `full`'s alone are
  `00-install-methods`, `16-exec` and `22-wireguard-interface`.
  What made the profile this wide is ego-transport 0.1.4, which
  moved russh onto the `ring` backend already in that tree:
  `aws-lc-sys` leaves DRT's dependency tree on every target, the
  four features that reached it through russh (`stun`, `netcheck`,
  `turn`, `ssh`) cross-build for windows-gnu with mingw-w64 alone,
  and no leg needs NASM or cmake.
- **Linux arm64, static musl.** `drt_linux_arm64_musl` and
  `drt_linux_arm64_musl_slim`: the `full` and `slim` profiles built
  natively on an arm64 runner, smoked and gated there the way the
  x86_64 leg is on its own machine, so a Raspberry Pi on a 64-bit
  OS gets the binary the x86_64 release is. `install.sh` installs
  it; before this it refused a Linux arm64 box by name, which was
  the right answer while there was nothing to hand it.
- **One crypto stack.** The ssh scheme rides ego-transport 0.1.4,
  which puts russh on `ring` rather than `aws-lc-rs`, so `full`
  links one crypto library for TLS and SSH instead of two, and no
  build on any target needs cmake or a C-and-assembly toolchain for
  `aws-lc-sys` any more. Six crates leave the lockfile.

### Fixed

- **The fidelity gate compares exactly now, and says what it is
  comparing.** Its "exact" band was `max(1, 0.1%)`, ninety-two
  bytes at the size of a guest heap, which had quietly absorbed a
  real difference since the pin moved to build14: DRT opens every
  source instance text-only, and from build14 the core answers that
  flag by wrapping the guest's own `load` in one C closure, 48 bytes
  the C swarm bench never pays because it cannot set the flag. The
  0.15.1 core then grew every sealed guest by `_DILUVIUM`, the sum
  crossed the band, and the gate went red for two reasons at once.
  The baseline is re-captured on 0.15.1 (`bench/README.md` says
  from what), the 48 bytes are a named term in `check-fidelity.py`
  rather than a tolerance, and a byte figure now has to match to
  the byte. DRT's per-agent heap equals the C swarm's in DRT's
  configuration on both cores, measured by patching the C bench to
  open its workers text-only.
- **A flake in the socket tests, not in the runtime.** The
  descriptor baseline counted a file glibc opens once at the
  previous test thread's teardown, after that thread had released
  the lock the tests serialise on. The tests count sockets now,
  which is what every assertion in that file is about.

### Upgrading

- **`drt buildinfo` no longer prints `diluvium_build`**, in either
  the plain or the JSON form; it prints `diluvium_version` instead,
  and `BUILDINFO.txt` in the release carries the same line. A
  consumer reading the old key finds nothing rather than a stale
  number, which is the failure worth having: this build is not
  build 14, and saying `14` would have been the quiet kind of wrong.
- **A package declaring `requires.diluvium_build` needs
  `requires.diluvium_version`.** Releases up to v0.7.0-rc.1 keep
  the old key in the changelog, because they really did embed a
  numbered build.


## [0.7.0-rc.1] - 2026-09-14 (prerelease)

`v0.7.0-rc.1` &middot; dv ABI 1 &middot; diluvium `2c2f920d7fcf` (build14)

**A node can own a socket.** A host-held resource now belongs to
exactly one instance, closes when that instance dies, survives its
hibernation, and can be handed to a child by an explicit verb. The
first resource is a stream socket: `listen`, `accept`, `read`,
`write`, `close`, and `transfer`/`claim` for the acceptor-per-root
pattern where each connection gets its own node. A handle declared
`vital` ends its owner when it ends — hibernating or not — and a
handle declared `wake` pushes readiness to the owner's queue, so a
service parks for hours and is rebuilt by the bytes that need it.
The same dimension gives `crypto/derive`, a runtime name for a key
the guest never sees; `kid` in the JWT header selects that key at
verify time; and a park deadline now outlives residency behind a
floor. `doc/Plan-0.7.0.md` is the plan; `doc/0.7.0-ledger.md` is
what landed against it and what did not: datagram sockets slipped,
plugins are built as a crate and not wired.

**Groundwork for peers, and nothing that talks to one.** A root can
declare the peers it expects, an address can name one, and every
delivered message says who it came from. Nothing in this build
reaches a peer: what landed is the shape the later slice needs, so
that slice changes who fills a field in rather than what the field
is. `doc/Peers.md` says what is reserved and what refuses by name.

Same core, same ABI as 0.6.1-rc.2. `full` gains the `socket`
connector; the other profiles' connector lists are unchanged.

### Install

```sh
curl -fsSL https://software.aloecraft.org/releases/diluvium-drt/v0.7.0-rc.1/install.sh \
  | DRT_VERSION=v0.7.0-rc.1 sh
```

### Connectors

- `full`: `time`, `fs`, `crypto`, `sql`, `ssh`, `rest`, `ssmtp`, `exec`, `data`, `socket`, `listen`
- `slim`: `time`, `fs`, `crypto`, `listen`
- `wasi`: `time`, `fs`, `crypto`, `sql`, `listen`
- `web`: `time`, `fs`, `crypto`

### Core features

- `full`: `regex`
- `slim`: `regex`
- `wasi`: `regex`
- `web`: `regex`

### Added

- **The `socket` connector, `full` only** (`connector-socket`):
  `socket/listen {addr}`, `accept {handle}`, `read {handle, max?}`,
  `write {handle, data}`, `close {handle}`, over non-blocking
  `std::net`. A call that must wait — `accept`, `read`, `write` —
  is pending in the hostcall pump rather than spinning in the guest.
  The wiring scope's `allow` names the `ip:port` literals a listen
  may bind (port 0 for any), checked at boot. No `connect`: a
  node-owned socket is for protocols the node serves.
- **Transfer, as offer and claim.** `socket/transfer {handle, to}`
  addresses an offer to an instance; the handle stays the holder's
  until `socket/claim {handle?}` moves it under the same number, and
  the holder is a stranger to it from then on. `claim {}` waits for
  the first offer addressed to the caller, so a per-connection child
  needs no message telling it its handle. One acceptor per root,
  one listener, a child per connection.
- **`vital` and `wake` on `listen`, `accept` and `claim`.** A vital
  handle ends its owner when it ends — the far end hangs up, or the
  owner closes it — and the kill works against a hibernating owner,
  with no guest rebuilt to notice. A `wake` handle pushes
  `{handle, ready = "read" | "accept"}` to the owner's `inbox` (or a
  named queue) when it becomes readable, once per edge, re-armed by
  the owner's own read or accept; the push is what wakes a node that
  hibernated with `wake_on_message`.
- **`ended`, a lifecycle event of its own.** A supervisor hears a
  vital-handle kill as `{event = "ended", id, detail}`, distinguishable
  from `faulted` and `exited` without reading a reason string.
- **`crypto/derive {label}`** registers a name for a key derived
  from the host's master, under the caller's `host:crypto/derive`
  scope (a label pattern such as `room:*`). `crypto/hmac {key =
  <label>}` and `jwt_sign {key = <label>}` then sign with that
  label's own subkeys — hmac and jwt distinct, so an hmac cannot mint
  a token — and the key is nowhere in the guest or its snapshot. Two
  owners deriving one label reach one key; a label dies with its
  owner; a label may not shadow a `crypto.secrets` name.
- **`kid` in the JWT header.** `jwt_sign {key = <label>}` writes
  `kid`, and `jwt_verify` selects the key from it: the header the
  named key would produce is rebuilt and compared byte-wise, so
  `alg` is never read from the token, and a token with two `kid`s or
  reordered members refuses. `jwt.accept_unkeyed` in the crypto scope
  (default `true`) keeps tokens with no `kid` verifying.
- **The ownership dimension, for connector authors.**
  `Connector::call_as` receives an `Asker { caller, grants }`;
  `release(caller)` runs on death and never on hibernation;
  `ended()` and `notices()` let a connector say, unprompted, that a
  vital resource ended or a handle became ready. `Handles<R>` keys
  any resource by `(Caller, HandleId)`, with `rekey` for transfer;
  a handle used by a node that does not own it reads `no such
  handle`, whether it exists elsewhere or not. Every method is
  defaulted: the nine existing connectors compile unedited.
- **`drt-plugin`, built and not wired.** The plugin channel's frames
  (length-prefixed msgpack), a polled `Session` over any `Channel`,
  and two transports: `ProcessChannel` (fork, exec, fd 3) and
  `TcpChannel` (dial, or adopt a stream). A `PluginConnector` behind
  the `Connector` trait is the next release's (`doc/Plan-0.7.0.md`
  §7); nothing in a deployment reaches this crate yet.
- **`residency.park_floor_ms`**, default 30 000: the shortest timed
  park a deployment under a residency policy may arm.
- **`QueueAddress`, with an optional peer component** that can name
  a root by id or a plugin by name, so the hostcall ABI does not
  change shape when peer delivery lands. Every write this build
  makes leaves it absent; one that sets it is refused by name.
- **`host:peer/<role>`, mapping to the realm `operator.peer`.** No
  hostcall grants it. A scope on a peer grant is refused: which
  queues a cap may narrow to is unsettled, and one accepted now
  could mean something else later.
- **A qualified node path, `<root_id>/root/intake`**, for addressing
  and nothing else. Hashed objects still carry the local form with
  `root_id` beside it, so the root is never hashed twice.

### Changed

- **A park deadline outlives residency.** A hibernated instance
  keeps the deadline it armed; when it passes, the instance is woken
  — never killed — and sees the timeout on its own wait. The wait
  set itself is re-asked of the restored instance, since queue
  handles are runtime identity for one residency.
- **`sql` states its one-database-per-node constraint** in its own
  documentation: one connection per database path for the whole
  root, so two nodes naming one database interleave on one
  transaction. Give each node its own database, or write one
  autocommitted statement at a time.
- **A dead node's connectors report what they lost**, attributed:
  `drt: instance N lost a connection with <peer>, cut` on stderr,
  from the one place every drive loop passes through.
- **The ceiling an operator consents to is `{caps, peers}`.**
  `project.json` gained `peers`, a list of expected peers by role,
  and it is hashed with `caps` — so declaring an inbound peer
  prompts exactly as adding a cap does. The widen relation gained a
  peers part and no others: an added role is a widening, a removed
  one a narrowing.
- **A `consent.json` from before this reads unchanged and is
  rewritten silently.** The stored ceiling is an object where it was
  a bare array; both spellings read, only the object is written.
  The preimage moved, so the hash moves, and identical caps with no
  peers is a no-op edit that lands on the silent narrowing path.
  Nothing prompts and no operator does anything.
- **Every delivered queue message carries `from: {peer, node}`.** A
  local sender names its own root, so a node reads one field rather
  than asking "was this one of mine?" as a separate question. The
  runtime writes the key and replaces one a guest wrote itself.
  Only a msgpack map carries it — every message in this system is
  one — and a non-map message is delivered untouched and unallocated.
  Delivery costs **one allocation per message**, measured: the map
  header is rewritten with the count raised and the body copied
  after the sender's bytes, rather than the whole message being
  decoded to a value tree and re-encoded. The tree cost three, which
  `bench/check-fidelity.py`'s ceiling of 5.0 on
  `queue.pN_allocs_per_roundtrip` refused outright at 6.06; the
  splice measures 4.06 against a 3.06 baseline. One allocation is
  the floor for adding a field to an immutable byte message.

### Fixed

- **A full queue is pinned as an immediate named failure** on the
  delivery surface, and a consumer that is gone looks the same to a
  sender as one that is full — which is what keeps a handler from
  hanging on a wedged consumer. The engine's own park for space is
  untouched: that is a guest parking on its own push (`dv.h` §8.3),
  and `drt run` already names it when nothing will drain.

### Known issues

- **The readiness push wakes only a node that hibernated with
  `wake_on_message`.** A node the residency policy swapped out
  without it is, to the push as to any message, not there — the
  connection it holds goes unserved until something else wakes it
  (`doc/Plan-0.7.0.md` §11 risk 4). Spawn a service node with
  `wake_on_message = true`.
- **Datagram sockets did not ship**, and neither did a plugin
  connector: `doc/Plan-0.7.0.md` §3.1's UDP verbs slipped with their
  launch consumer, and §7 defers `PluginConnector`. Acceptance 8, 9,
  10 and 12 of that plan are open.
- **Editing an existing peer role's `queues` does not prompt.** The
  widen relation is over role names, so such an edit moves the
  ceiling hash and lands on the silent narrowing path. Asserted as a
  decision rather than left to be found.

### Upgrading

- **A deployment with a `residency` policy refuses a timed park
  shorter than `residency.park_floor_ms` (default 30 000).** A parked
  node's deadline is now a wake rate, so a program under residency
  that waits with a short timeout faults at arm time with the
  timeout and the floor named. Lengthen the timeout, or lower the
  floor for that deployment. Without a residency policy nothing
  changes.
- **`jwt_verify` reads `kid`.** A token without one verifies as
  before while `jwt.accept_unkeyed` is on (the default); set it
  `false` in the crypto scope once every live token names its key.
- **`jwt_sign` refuses a `crypto.secrets` name as `key`.** Those
  bytes are shared with a peer and cannot back a token this host
  trusts; derive a label instead.


## [0.6.1-rc.2] - 2026-09-13 (prerelease)

`v0.6.1-rc.2` &middot; dv ABI 1 &middot; diluvium `2c2f920d7fcf` (build14)

A misspelled key in a config is a refusal by name again (#31). Under
the `.host.lua` mapper it always was; serde ignored one, and rc1
recorded the loss as a decision. discofetch then measured what it
costs: `creat` for `create` ran eleven tables of migrations into a
database that did not exist, in `journal_mode=delete`, which
Litestream cannot replicate, while `/health` answered 200. The
decision is reversed. Every block refuses a key it does not know,
every connector but `rest` refuses a scope key it does not know,
and the refusal names the key, the block it sits in, and the keys
that would have been taken.

**`_`-prefixed keys are comments everywhere**, with no exceptions:
in a struct, in a map of names such as `relay.labels` or
`connectors`, inside a connector's `scope`. They are removed before
anything reads the document, which is what makes the refusal
possible and what closes the map case #31 describes, where a comment
in `labels` was refused as a label of the wrong shape.

Same core, same ABI, same connector lists as rc.1. The old artifact
names ride along once more, as rc.1's did and for the same reason.

### Install

```sh
curl -fsSL https://software.aloecraft.org/releases/diluvium-drt/v0.6.1-rc.2/install.sh \
  | DRT_VERSION=v0.6.1-rc.2 sh
```

### Connectors

- `full`: `time`, `fs`, `crypto`, `sql`, `ssh`, `rest`, `ssmtp`, `exec`, `data`, `listen`
- `slim`: `time`, `fs`, `crypto`, `listen`
- `wasi`: `time`, `fs`, `crypto`, `sql`, `listen`
- `web`: `time`, `fs`, `crypto`

### Core features

- `full`: `regex`
- `slim`: `regex`
- `wasi`: `regex`
- `web`: `regex`

### Changed

- **`_`-prefixed keys are comments at every depth and in every kind
  of block**, stripped before the document is read
  (`drt_config::comments`, so dollup can apply the same rule to the
  same files). Until now a comment was legal in a struct, refused in
  a map of names, and data inside a connector's scope, and which was
  which was not visible from the file.
- **A refusal names a path as well as a line and column**:
  `relay.labels.abc.parkkey: unknown field `parkkey`, expected
  `park_key` or `caller_key` at line 12 column 17`. A comment key
  is dropped in
  stream order as the text is read, never by way of a
  `serde_json::Value`, whose object sorts its keys in one build and
  keeps them in another: the loader writes the same bytes it wrote
  in rc1, a connector's `scope` included, and the corpus snapshots
  hold it to that.

### Fixed

- **An unknown key in a JSON config is refused by name** (#31), in
  every block, a cap's grant included, and in every connector's
  scope but `rest`'s, with the block's path and the keys that would
  have been accepted: `numeric.max_element: unknown field
  `max_element`, expected `max_elements` or `max_tier``. The hole
  rc1 recorded under `removed` is closed, and
  `a_misspelled_key_is_refused_by_name_and_a_comment_key_is_not_a_typo`
  holds it. Not done from that issue: `rest`'s scope, which takes
  three shapes and still ignores a key it does not know inside one
  of them, and a report of what a `--config` run parsed. The
  refusal makes the report unnecessary for a typo; it stays a good
  idea for reading effective defaults.

### Upgrading

- **A config with a key DRT does not know no longer loads.** The
  refusal names the key and the keys it would have taken; fix the
  spelling. A key meant as a note must start with `_`.
- **A `_` key inside a connector's `scope` is a comment now**, not
  data. No connector ever read one, so nothing shipped depends on
  the old reading; the sentence saying otherwise in
  `examples/20-turn-relay/app.json` and in rc1's notes is
  superseded.


## [0.6.1-rc.1] - 2026-09-12 (prerelease)

`v0.6.1-rc.1` &middot; dv ABI 1 &middot; diluvium `2c2f920d7fcf` (build14)

The first line opened entirely under the Aloecraft alignment
(`doc/ALIGNMENT.md`). 0.6.0 carried one candidate in each spelling,
`0.6.0rc1` and `0.6.0-rc.2`; 0.6.1 starts clean, so every tag on the
line reads one way. The code is rc.2's, and the corpus now carries
the config `wg.sh` really writes.

The old artifact names ride along once more, beside the new ones and
in `SHA256SUMS.txt`, because nobody has yet confirmed that dollup and
discofetch fetch by the new names; the release after this one drops
them once they do. Same core, same ABI, same connector lists as
0.6.0-rc.2.

### Install

```sh
curl -fsSL https://software.aloecraft.org/releases/diluvium-drt/v0.6.1-rc.1/install.sh \
  | DRT_VERSION=v0.6.1-rc.1 sh
```

### Connectors

- `full`: `time`, `fs`, `crypto`, `sql`, `ssh`, `rest`, `ssmtp`, `exec`, `data`, `listen`
- `slim`: `time`, `fs`, `crypto`, `listen`
- `wasi`: `time`, `fs`, `crypto`, `sql`, `listen`
- `web`: `time`, `fs`, `crypto`

### Core features

- `full`: `regex`
- `slim`: `regex`
- `wasi`: `regex`
- `web`: `regex`

### Changed

- **The corpus carries what `wg.sh` writes, captured rather than
  reconstructed.** `crates/drt-config/tests/corpus/wg.json` was a
  reconstruction from `doc/WireGuard.md` §1, and it got the
  `wireguard` block right and everything around it wrong: the real
  program is `wg_rendezvous.dlua`, the caps and connectors carry
  `rest` and `fs`, and there is no `peers` list, because the
  rendezvous room supplies the peer at run time. Both shapes the
  script writes are in the corpus now, produced by running it
  against the rc1 binary (#25): kernel mode, and `wg-userspace.json`
  for `--userspace --forward`, which is the no-root mode arriving in
  a customer-facing script and a shape no example here exercised.

### Fixed

- **`wg.sh` writes JSON**, since discofetch `126b409`, which closes
  the known issue 0.6.0rc1 recorded: the config it leaves on a
  customer machine loads again. Nothing changed in DRT for it; the
  record is here because the issue was recorded here.


## [0.6.0-rc.2] - 2026-09-12 (prerelease)

`v0.6.0-rc.2` &middot; dv ABI 1 &middot; diluvium `2c2f920d7fcf` (build14)

The second candidate for 0.6.0, and the first release under the
Aloecraft alignment (`doc/ALIGNMENT.md`): the code rc1 shipped, plus
the release machinery that document asks every project for. Nothing
a program sees changes; what a box, a root and a mirror see does.

**The tag is spelled `v0.6.0-rc.2`**, and every other spelling
derives from it: the crates carry `0.6.0-rc.2`, so `drt --version`
and `buildinfo` say it, and a root's `drt` pin is compared to it. A
pin written the old way still matches a binary reporting the new one,
for this cycle. Tags before this one keep their spelling.

**Artifacts are named by platform**, profile last:
`drt_linux_x86_64_musl`, `drt_linux_x86_64_musl_slim`,
`drt_darwin_arm64_slim`, `drt_windows_x86_64_slim.exe`,
`drt_wasi.wasm`. This release carries the old names beside the new
ones, both in `SHA256SUMS.txt`; the next one drops the old names.

**The mirror is `software.aloecraft.org/releases/diluvium-drt/`**,
and it carries the newest candidate as well as the releases.
`BUILDINFO.txt` opens with `tag`, `version`, `commit`, `branch` and
`built`; `SHA256SUMS.txt` covers every asset, `install.sh` and
`BUILDINFO.txt` included; and a `v*-dev.*` tag is a fast path: the
suite, the Linux build, no changelog entry, always a prerelease.

Same core, same ABI, same connector lists as rc1.

### Install

```sh
curl -fsSL https://software.aloecraft.org/releases/diluvium-drt/v0.6.0-rc.2/install.sh \
  | DRT_VERSION=v0.6.0-rc.2 sh
```

### Connectors

- `full`: `time`, `fs`, `crypto`, `sql`, `ssh`, `rest`, `ssmtp`, `exec`, `data`, `listen`
- `slim`: `time`, `fs`, `crypto`, `listen`
- `wasi`: `time`, `fs`, `crypto`, `sql`, `listen`
- `web`: `time`, `fs`, `crypto`

### Core features

- `full`: `regex`
- `slim`: `regex`
- `wasi`: `regex`
- `web`: `regex`

### Added

- **A dev fast path.** A `v*-dev.*` tag, pushed or dispatched with
  `publish=true`, runs the suite and the Linux leg alone, skips
  wasip2, web and Windows, needs no changelog entry, publishes as a
  prerelease with a body that says what it is, and prunes dev
  releases beyond the ten newest. `script/dev-tag.sh` prints the next
  free tag, allocated from the tags that exist and never reused. No
  nightly yet.
- **`.technoproj`** holds the version a human edits and the changelog
  engine's declaration (`doc/ALIGNMENT.md` §2, §3). `consistency`
  holds the newest entry, the workspace manifests and it to one
  spelling, and `script/checks.py` carries the one check that is this
  repository's alone: the diluvium revision in `Cargo.lock` against
  the entry.

### Changed

- **The version scheme is `doc/ALIGNMENT.md` §1's.** A candidate is
  `vX.Y.Z-rc.N`, the changelog `version` is the tag body, and the
  crates carry it too, so `CARGO_PKG_VERSION` names the cut. Until
  now the crates stayed at `X.Y.Z` while the tag carried `rcN`, which
  is why the pin reads the tag; it still does, and the two agree on a
  tagged build.
- **`BUILDINFO.txt` opens with the five lines every Aloecraft release
  carries**: `tag`, `version` (the tag body), `commit`, `branch`
  (derived, since a tag push carries none) and `built`, then the
  facts it always carried.
- **A `drt` pin in the old spelling matches a binary in the new one**,
  through a normaliser in drt-config that rewrites the one legacy
  shape ever cut and nothing else. Removable once no root pins the
  old way.
- **The mirror is carried at
  `software.aloecraft.org/releases/diluvium-drt/`**, the address
  `install.sh` and the README name now, and the newest candidate is
  flagged for it, so `latest-prerelease/` resolves to a candidate
  rather than to the newest stable.
- **The install example asks the binary its version rather than
  expecting one.** The gate normalises `version:` the way it does the
  tag line, since the crates now carry a spelling that moves every
  cut.

### Removed

- **The planned 0.5.0 entry.** Nine candidates shipped and no stable
  did; the line closed with 0.6.0rc1, and the entry sat below it
  claiming a release that was not going to happen. `validate` refuses
  an unreleased entry that is not the newest.

### Fixed

- **`SHA256SUMS.txt` covers every asset.** `install.sh` and the web
  build's buildinfo were uploaded unmanifested, so the mirror could
  not vouch for them.

### Upgrading

- **Fetch by the new artifact name.** `drt_linux_static_x86_64` is
  `drt_linux_x86_64_musl`, `drt_slim_<platform>` is
  `drt_<platform>_slim`, and `drt_wasip2.wasm` is `drt_wasi.wasm`.
  Both names are on this release and on no later one. `install.sh`
  tries the new name and falls back to the old, so a pinned older tag
  still installs.
- **Pin either spelling this cycle.** A root that wants this
  candidate pins `0.6.0-rc.2`. The old spelling of it is accepted
  too, but do not write it: the normaliser goes away once no root
  pins the old way.
- **`DRT_MIRROR` moved.** A script that set it to
  `https://diluvium.aloecraft.org/drt` should drop the override, or
  point it at `https://software.aloecraft.org/releases/diluvium-drt`.


## [0.6.0rc1] - 2026-09-12 (prerelease)

`v0.6.0rc1` &middot; dv ABI 1 &middot; diluvium `2c2f920d7fcf` (build14)

The first candidate for 0.6.0: the numeric round
(`doc/Plan-2026-09.md`) --- a `features` compatibility fact, a
raw-buffer lane in the hostcall reply, a `data` connector for parquet
and CSV, and the config surface that bounds numeric work per instance
--- and the three things that landed while it was open.

**Configs are JSON, and a server is a deployment.** The `.host.lua`
dialect and the loader that read it are gone; every config in this
repository is JSON. The `relay`, `stun` and `turn` verbs and bare
`drt wg` are `drt start` with an `entry: stdlib:<name>`, the way every
other long-running thing already was.

**Modules.** `require`, for a guest that cannot open a file: every
`.dlua` or `.lua` beside the entry is a module, resolved by the host
before the program runs. No new hostcall, capability, format or ABI.

**diluvium 5.5.1_build14 is inside**, which carries
`DV_FLAG_TEXT_ONLY` through to the guest's own `load`; and a root's
`drt` pin is compared against the release tag rather than the crate
version, so `0.6.0rc1` is a version a root can name.

Minor rather than patch, by the rule this file's header states: the
config and verb surface changed, and the feature set is a new
compatibility fact checked by name. The connector lists are rc9's.
`dv_abi` stays 1.

### Install

```sh
curl -fsSL https://software.aloecraft.org/releases/diluvium-drt/v0.6.0rc1/install.sh \
  | DRT_VERSION=v0.6.0rc1 sh
```

### Connectors

- `full`: `time`, `fs`, `crypto`, `sql`, `ssh`, `rest`, `ssmtp`, `exec`, `data`, `listen`
- `slim`: `time`, `fs`, `crypto`, `listen`
- `wasi`: `time`, `fs`, `crypto`, `sql`, `listen`
- `web`: `time`, `fs`, `crypto`

### Core features

- `full`: `regex`
- `slim`: `regex`
- `wasi`: `regex`
- `web`: `regex`

### Added

- **A corpus of every config shape that is deployed or shipped**, in
  `crates/drt-config/tests/corpus/`, loaded through the real loader
  and diffed against what it parsed to before.

  `drt-config` is shared by everything, and this round adds fields to
  it. Every shipped install runs a config this loader wrote, and a
  regression there is caught by no other gate -- so the rule is that
  any loader change failing a corpus file is wrong regardless of what
  it enables. A refusal is snapshotted like any other outcome: three
  of the shapes in there are refused on purpose, and "it still
  refuses, for the same reason" is as much a fact about the loader as
  "it still parses to this".
- **`drt buildinfo` says which core is inside, not just which
  revision**: `features` (what the embedded diluvium carries --
  `regex` today, `numeric` when it lands) and `diluvium_build` (the N
  in `5.5.1_buildN`, which is the ordered half of a fact the revision
  states exactly). Both travel in `BUILDINFO.txt` and in this file,
  which is `doc/Release.md`'s rule: the compatibility fact travels
  with the bytes.
- **A `data` connector**: `read_parquet`, `write_parquet`, `read_csv`
  and `write_csv`, scoped to a granted directory exactly as `fs` is,
  and using `fs`'s own path jail rather than a second one.

  What it does not build is the point. A column crosses as raw bytes
  on the reply's blob lane, so a million rows is a million bytes and
  not a million Lua values; text crosses dictionary-encoded, `i64`
  codes plus each distinct string once. Nulls follow the numeric
  spec's Stage 4: an `f64` column says null with NaN, everything else
  carries a `u8` validity mask, and a column with no null carries
  nothing. Decoding runs on `spawn_blocking`, so the call parks the
  way `rest` parks -- a synchronous decode is `exec`'s shape, and it
  would stop every other instance in the deployment.

  `full` only. Four codecs -- snappy, gzip, lz4, zstd -- and not
  brotli, which this build does not carry, so a file using it is
  refused by name at read rather than mis-decoded.
- **A `numeric` block in the config**: `max_elements` and `max_tier`,
  per instance, attenuating at spawn under the same rule as budgets.
  A child may narrow either and raise neither, an unstated bound
  inherits the parent's rather than becoming unlimited, and the
  refusal names which of the two moved.

  Beside `budget`, not inside it, because they bound different
  things: instructions the guest executed, and elements a kernel
  processed on its behalf. Added beside the existing config fields,
  never through them -- the loader corpus is the proof, and it shows
  52 added lines and no changed ones across all thirteen shapes.

  `numeric_touched_fast` rides beside the fate on a stop event and is
  a roster question next to `budget`. It is `false` everywhere today,
  and that is a fact rather than a stub: no fast-tier backend exists
  in this workspace or in the pinned core, so no fast kernel can have
  run.
- **`needs_features` in an example's `meta.json`**, beside
  `needs_build`. A profile name says which connectors a binary has;
  it does not say which core is inside it, and an example that needs
  `numeric` is skipped by name on a build without it rather than
  producing a diff whose real content is "this build does not carry
  that". A core feature gets its own skip bucket and its own advice:
  no cargo flag adds one, so "rebuild with `--all-features`" would be
  a command that cannot help.
- **`doc/Numeric.md`**, which states what the three determinism tiers
  promise, the three different bounds on numeric work and which
  failure each has, and how a column crosses the hostcall boundary.
  Written for someone operating DRT rather than building the core.
- `examples/23-reading-parquet`, and the size ledger the plan asks for: `full` at `release-small` grows 1,349,408 bytes (+20.1%) for the `data` connector.
- **The root formats, and the resolution that reads them, in
  `drt-config`**: `project.json` with the declared ceiling,
  `consent.json`, grant signing requests and the decisions about them,
  canonical JSON, ed25519 signing, and `resolve` -- what `start` would
  do, as a pure function over inputs.

  In `drt-config` rather than in `drt` because `dollup` depends on this
  crate and `drt` never depends on anything of dollup's: drt has to
  work where dollup is not installed. That direction is what makes
  "audit reports what the runtime would do" a fact rather than an
  intention -- `dollup audit`, `drt start` and `stdlib:preflight` call
  one `resolve`, so they cannot drift within a release. Resolution
  opens no path: the caller has already read the files, which is also
  how a page reads them through `drt-platform` and a CLI reads the
  host's.

  Two shapes are load-bearing and worth stating. Every resolved field
  carries the rule that chose it (`debug (default_profile)` is a value
  and its provenance), because a setup report whose content is "which
  rule fired" cannot be built on bare values. And failures are typed
  values that accumulate rather than one error: `start` acts on the
  first blocking one, audit renders all of them, and both get the same
  wording because the wording is on the enum.

  Nothing is wired into the runtime yet -- no verb reads any of it.
  This is the shared crate landing first so the two repositories can
  proceed in parallel.
- **Consent, as the operator acknowledging a ceiling** -- not a grant,
  and it never creates one. The ceiling is `caps` in `project.json`,
  declared there and nowhere else, and every profile attenuates under
  it.

  The relation that decides whether a ceiling change prompts is
  `check_attenuation` and nothing else. An additive set difference
  would have been the obvious implementation and is wrong: attenuation
  treats the two effects asymmetrically -- allows may only shrink,
  denies may only grow -- so a ceiling that *drops a deny* adds
  nothing to the allow set and would be classified as a narrowing
  while actually widening what the root may do, silently. One relation,
  and the delta an operator reads is the objection itself rather than a
  second computation that can disagree with the first.

  `realm` is the consent noun and is deliberately not
  `drt_caps::Scope`, which is what a grant applies to. Realm coverage
  is `a == b || b.starts_with(a + ".")`, written once, and must not
  reuse `drt_caps::implies`: that is byte-prefix matching with no
  separator awareness, and pointed at dotted paths it makes
  `operator.net` cover `operator.network` -- a widening carrying a
  valid signature. That exact pair is a test.
- **Grant signing requests are content-addressed**: the identity is
  `{root_id, node, realm, ask, valid_from, valid_until}` hashed, and
  the pending file is named by it. `created_uuid7` and `reason` ride
  outside the hash.

  Three things fall out of that, and each is the answer to a bug
  somebody would otherwise write. A restart finds its standing
  approval, because the hash is recomputable from what the node asks
  again -- an identity including the moment of asking would lose the
  grant on every restart, and deleting the pending file would destroy
  the only preimage. Idempotency is one `stat` rather than comparison
  logic. And a node that rewords its plea keeps its grant.

  Verification is four steps, each a named failure, and `not_after` is
  checked **last** on purpose: never interpret unauthenticated data,
  and an expired-but-valid approval should say "expired" rather than
  "unknown key". The invariant is that an approval can only act within
  the consented ceiling and can never widen beyond it; without it the
  portal is an escalation path.
- **Canonical JSON that sorts structurally**, and does not trust
  `serde_json::Map`'s iteration order.

  `preserve_order` is a cargo feature and cargo unifies features across
  a workspace. dollup's workspace enables it and drt's does not, so the
  same helper shared by both would see two key orders and each
  repository's suite would pass in isolation while signatures failed
  between them -- the "signature failures nobody can debug" class,
  arriving by a route neither test suite can see. Keys are therefore
  collected and ordered by this crate, and CI runs the suite under both
  feature settings. Two further traps get explicit detection rather
  than hope: a non-finite float serializes as `null` without error, and
  a duplicate key is last-wins silently, so a guest's `ask` is checked
  at the msgpack boundary where both are still visible.
- **Golden fixtures in `crates/drt-config/tests/fixtures/`**: one
  canonical-JSON input with its exact bytes and digest, a valid
  `project.json`, a `consent.json` in each mode, and a signed request
  and decision pair. Both repositories assert against the same bytes
  instead of each writing their own and diverging, which is what makes
  a disagreement between `dollup audit` and `drt start` a diff rather
  than an investigation.
- **Node paths, derived at spawn.** An instance's place in the tree --
  `root`, `root/intake`, `root/intake/worker` -- composed from its
  parent's path and refused a reserved segment, which is what "`drt` is a
  privileged name" means in code: `root/drt` does not exist, and neither
  does `root/state`.

  The spawn request may name the last segment and nothing else. That
  presence is the whole stateful-versus-ephemeral distinction: a node
  that wants a stable name asks for one, and a node that does not gets
  its instance id, which is unique for the life of the swarm because
  handles are never reused. Neither is declared as a kind anywhere,
  which keeps it from becoming a third thing to configure.
- **`CapSet` records who holds it.** `Principal`'s doc has always said
  "who a capability set belongs to *or* was granted by"; provenance
  recorded the granter and this is the other half.

  It exists so a hostcall answered by the dispatcher knows which node is
  asking without a second identity channel threaded through every
  connector. `Connector::call` receives its wiring's scope and nothing
  about the instance -- deliberately, because a scope is a place and not
  an identity -- so the alternative was a parameter on nine connectors
  that eight of them would ignore. A holder is carried, never checked: a
  name is not an authority, and the attenuation refusals are identical
  either way.
- **Both hostcalls from consent.md §10.** `capabilities/list` gains
  `held` (which grants this instance actually holds under a family, with
  their effects) and `within_ceiling` (whether the root's declared
  ceiling could ever permit it). Added as fields on each entry rather
  than by reshaping the reply, so a program written against the C host
  reads the same `{name, kind, owner, granted, visibility}` and ignores
  the rest.

  `within_ceiling` is the one that earns its place: "not granted, ask"
  and "not granted, and this root will never allow it, reconfigure" are
  different messages, and only the second is worth failing early on.

  `capabilities/request_grant` is the other, under the same family so
  that `host:capabilities/list` alone reports without being able to ask
  -- an auditor and a petitioner are different grants. It answers
  `pending`, `granted` or `denied` as the reply **value** under
  `Status::Ok`: `doc/Hostcall.md` has no pending status on purpose, and a
  realm outside the ceiling comes back `ok` plus `denied` rather than
  `Status::Denied`, which means "you do not hold `host:...`" and would
  send a node looking for the wrong fix.
- **The grants desk**: `state/gsr/pending/` written, `state/gsr/decided/`
  read and verified, files only, no knowledge of HTTP or portals.

  The lookup order is stated rather than implied, because getting it
  wrong is invisible until a restart: compute the identity hash, check
  `decided/` for a *verified* decision, then check `pending/`, then and
  only then write. A restart recomputes the same hash and finds the
  standing decision with no second pending file, which is the property
  content-addressing bought and an identity carrying the moment of asking
  would have lost.

  Nothing is trusted because it is in `state/`: the four-step chain runs
  on every read, and `project.json` and `consent.json` are re-read per
  request rather than cached -- a ceiling the operator has since narrowed
  must bind, and a signer they have since added should not need a
  restart. A decision that fails verification is reported to the node
  with the step that failed and the file is left alone; deleting the
  evidence of a failed verification is the last thing this should do.
- **`drt start` serves the `tunnel` block.** The arrangement `relay`,
  `stun`, `turn` and `wg` already had: a `park` leg on a fetchpoint
  belongs in the deployment that fetchpoint *is*, not in a second process
  somebody has to remember to launch beside it. `tunnel::resolve` is the
  verb's own, so a block that starts under `drt start` is exactly a block
  that starts under `drt tunnel` -- a rename, not a second
  implementation. It reports nothing, deliberately: a tunnel's
  interesting events are the relay's and are already on that bridge.
- **Start-time consent**, and the asymmetry that is the point of it:
  `-y` accepts a **first** acceptance and nothing else. A `-y` that also
  accepted a widening would mean every systemd unit and CI job carried
  permanent pre-consent to every future ceiling the root might declare --
  the approval chain's invariant still true on paper and defeated in
  practice. Widening takes `--accept-changes`, typed by somebody who read
  the delta. No TTY and no applicable flag is a named failure: never
  hang, never assume yes.

  The delta goes to stderr and the objection is repeated on the refusal
  line. Under a supervisor those get read separately -- a scraper, a
  paged alert, a `systemctl status` tail -- so the line that killed the
  unit says what changed rather than only which flag would have allowed
  it.
- **Root discovery, with two walks that must not be merged.** Discovery
  does **not** walk up: `.drt_root/` is looked for in the working
  directory and nowhere else, so `cd build && drt start` inside a root is
  the no-root path rather than silently somebody else's deployment. The
  nesting check **does** walk up, and the inner root's `allow_nested`
  governs it, because the outer root's config cannot be relied on to be
  readable by whoever is running here. `--root` is what a systemd unit
  should use: systemd's default working directory is `/`, so a unit
  relying on discovery would find no root and not say so.
- **`drt start` reads a root.** `--root`, a profile name
  (`drt start debug`), `-y` and `--accept-changes`, and the order the
  three layers go in: resolve, gate on consent, then wire. The ceiling is
  checked before a connector exists, so a root whose consent has lapsed
  never reaches the point of binding a port.

  Two rules that were found by running it rather than by writing it. A
  **native stdlib entry reports instead of gating**: `drt start preflight`
  on a root nobody has consented to still prints, because telling an
  operator whether consent matches is the whole job, and the first shape
  of this gated first and so could not answer its own question. And start
  **says nothing about findings that do not stop it** -- they are in the
  resolution for `drt start preflight` and `dollup audit` to print, since
  "no drt version is pinned" is worth reporting and is not worth saying on
  every single start of an unpinned root.

  `--config` inside a root still runs, and attenuates under the root's
  ceiling: it is never a consent bypass, and the refusal is the same
  attenuation check a spawn makes.
- **`stdlib:<name>`, and `stdlib:preflight`.** A spelling that cannot
  collide with a filename, so it needs no place in `drt run`'s bare-token
  rules, and programs that run with no root, no cache and no dollup --
  which is what a verb that used to be a subcommand needs in order to stay
  reachable on a box holding one static binary.

  `preflight` is the one program here, and it is the report the design
  doc asks for: the profile that would run and the rule that chose it, the
  pin against the binary present, the ceiling and whether consent matches
  it, the entry, the merged args. It is the same `Resolution` that `start`
  acts on and `dollup audit` reports, so the three cannot disagree about
  what would happen.

  What is absent is absent rather than advertised: `tunnel` needs raw
  stdin as a guest-reachable byte stream and `netcheck` needs a config
  block whose verdict lands on a queue, so neither is listed. One
  registry, filtered, after a first version kept two lists that disagreed
  immediately and refused `preflight` with "it carries preflight".
- **`drt run` takes a file, a profile, code, stdin or a stdlib program**,
  decided in one fixed order: an explicit `-f`/`-c`/`-p`, then `-`, then a
  `stdlib:` prefix, then a leading `/` or `./`, then evidence of code,
  then a declared profile name, and a file otherwise.

  `drt run "print('hello!')"` works, which is what this was for.
  `drt run - <<'EOF'` works, so a heredoc needs no flag. Extensions are
  never consulted, so `drt run dlua-code.txt` runs. And the fallthrough is
  a **file**, not a refusal, so the error can name the way out: `no file
  'foo'; use -c to run it as code, -p for a profile, or -f to insist it is
  a file`.

  Evidence of code is a closed set — newline, parens, quotes, `=`, `;` —
  and whitespace is deliberately not in it, because a Windows path has
  spaces in it and `drt run "C:/my programs/app.dlua"` has to reach a
  file. Parens are path-legal too, which is exactly why `-f` exists: the
  set is evidence, not impossibility. A declared profile beats a file of
  the same name, and `-f` is the way past that as well.

  The rules are `drt_config::resolve::classify`, so they are stated once
  and the browser tier classifies identically — a page declares no
  profiles, so its bare tokens fall through to files, and stdin, profiles
  and stdlib names are refused there by name rather than silently read as
  paths.
- **`drt key new` and `drt key sign`.** The cryptography without dollup,
  and `key sign` is what turns consent.md §8's "a human with a text
  editor" from a claim into a path: the runtime cannot tell a portal from
  a person, but only if a person can actually produce a valid signature.

  `drt key new <path>` writes the private seed `0600` and prints the
  public half on **stdout** and nothing else, so `drt key new k > k.pub`
  leaves a file with one key in it. A key file is never overwritten —
  doing so loses the ability to re-make every signature it ever made.
  `drt key sign <key> <request> --key-id <id>` reads a request out of
  `state/gsr/pending/`, signs a decision, and writes it to
  `state/gsr/decided/`, with `--deny` for the other verdict and
  `--not-after` defaulting to an hour because revocation is out of scope
  and a forgotten approval is the failure mode. A decision that is already
  expired is refused at signing time rather than verifying and then
  failing step 4, which reads as a mystery.

  The key **file format** lives in `drt-config`, not here: dollup reads
  the same key out of `~/.dollup/keys/`, and two implementations of one
  format are two formats that agree until they do not.
- **`drt deploy`, `drt rm`, `drt commit`, and `start`'s deploy step.**

  ```text
    dlua_dir ──deploy──▶ live/<name> ──commit──▶ init/
       init/ ──deploy──▶
  ```

  **What runs is `live/`**, and only `live/`. Nothing loads out of
  `dlua_dir` or `init/` — they are where a deploy reads *from* — which is
  what makes `drt deploy` a step an operator can see rather than something
  `start` does invisibly, and what makes an edit not take effect until it
  is deployed. The first version of this resolved the entry straight out
  of `dlua_dir`, which worked and skipped the model entirely.

  `drt start` deploys and runs. On an already-deployed root it says so and
  stops, listing the three things the operator might have meant, because a
  deploy replaces rather than merges and `live/` is where a stateful node's
  directory survives restarts — overwriting it is destructive enough to be
  asked for, which is `--rm`. `drt run` is the verb that does *not* deploy:
  it runs `live/` as it stands, and says what to run when nothing is there.

  `commit` takes from `live/` and never from `dlua_dir`, so nothing reaches
  `init/` without having been visible in what runs and a supervisor can
  review a commit by looking at the deployment. `rm` deliberately does not
  go through resolution: it is how an operator gets out of a root that will
  not start, so it must not need the root to resolve.

  Bounded at 10,000 files and 256 MiB per copy, each a named refusal. The
  alternative to a bound is filling a disk and hearing about it from the
  kernel with a half-written `live/`.
- **The envelope**, in `drt-config` so dollup's audit reads the same type.
  `commit` is its single writer, so there is one current record to check,
  and `push` signs its hash rather than a file list it assembled itself.

  Both hashing regimes meet in that one file and the boundary is commented
  where it happens: a **file's** hash is over its bytes as they are, which
  is dollup's artifact regime — canonicalizing a `.dlua` would be absurd —
  while the **envelope object** is authored into a type and re-serialized
  before signing, so hashing it goes through canonical JSON like every
  other signed object. `files` is a `BTreeMap` for a reason that is not
  tidiness: an insertion-ordered map would hash differently on two
  filesystems that list a directory differently, so one tree would have two
  envelopes.

  `differences` answers with *what* differs rather than a boolean, because
  "your root does not match its envelope" is not something anyone can act
  on.
- **`RootInputs` gained an `init` listing**, beside `dlua_dir`. Which
  directory an entry must exist in is the profile's choice — one that sets
  `dlua_dir` deploys from there, one that does not deploys from `init/` —
  and checking `dlua_dir` either way reported every released root's entry
  as missing. Two listings, and the profile picks.
- **A profile's `args` reach the root program**, as a message on a queue —
  the one way anything reaches a program here. The merged table lands on
  `drt_config::resolve::ARGS_QUEUE`, held until the program declares it by
  the same reasoning the listener's requests are held: a program that does
  real work before its first park has declared nothing yet, and refusing a
  delivery for arriving early would be refusing it for the program's shape.

  Everything after the profile name on the command line belongs to the
  entry: `drt start --rm debug --verbose --port 9000 --stun a --stun b
  --label=gate`. drt's own flags come *before* the profile, which is what
  lets a profile declare its own command line without drt reserving names
  against it. The declared default's type does the parsing, so `--verbose`
  is a flag, `--port` takes an integer, a key whose default is `[]`
  accumulates, an undeclared key is a named failure listing what *is*
  declared, and a bare token with no key before it is refused rather than
  silently dropped.

  The delivery lives on `DeployDriver` and not in the two native loops,
  which is where a test caught it: the browser tier and any test drive the
  driver directly, so a page would never have received its arguments. One
  place, and every host gets it.

  A profile with no `args` delivers nothing and expects no queue — a
  program that takes no arguments must not have to declare one — and a
  profile that declares arguments nothing ever read says so once at drain,
  because that profile is describing a command line it does not have.
- **A `netcheck` block, and `stdlib:netcheck` to read it.** The verb's flags
  as config keys, measured beside the drive loop on its own runtime, with
  the verdict on the root program's queue — the arrangement `stun` and
  `turn` already have.

  A diagnostic a program can read is worth more than one a human reads
  once. A rendezvous program deciding whether to offer a direct path or a
  relay is asking exactly what `netcheck` answers, and asking it from inside
  the deployment asks it about the deployment's own network rather than
  about whatever shell ran the verb.

  The measurement order moved out of `cli.rs` into `netcheck::run`, because
  the verb and the block must not each have a copy of it: the configuration
  fetch before the measurements, UDP before reflect so STUN's address wins,
  the inbound probe last because it needs the reflect views. Not obvious, so
  having it twice would mean having it wrong once.

  The verdict crosses as a **table**, not a line of JSON text — a queue
  carries msgpack, and a program should index `answer.verdict` rather than
  parse. It is `render_json`'s own object, so a program reading the queue
  and an operator reading `drt netcheck --json` see one answer. A verdict
  whose queue the program has not declared is **dropped** rather than held,
  which is the opposite of the listener's choice and deliberate: a request
  is somebody waiting on an answer, a verdict is a snapshot the next one
  supersedes.

  `stdlib:netcheck` is nine lines and reimplements nothing. The measurement
  needs UDP sockets and a TLS stack, which no connector offers a guest, so
  it stays the host's and the stdlib program reads its answer. It is listed
  only on builds that carry the measurement, because a name resolving to a
  reader with nothing to read is worse than an absent name.

  A block naming nothing to measure against is refused at start rather than
  answered with an empty verdict: a deployment that asked for a diagnostic
  and got "unknown" would read the "unknown" as the answer.
- **`canon::to_msgpack`**, the inverse of `from_msgpack`. It cannot fail —
  every JSON value has a msgpack form, and the asymmetry runs the other way
  — and it lives in `canon` because the reason it exists is the boundary
  that module owns: a queue carries values, so anything the host renders as
  JSON and a program is meant to read has to cross as a value.
- **`--features turn` builds its own tests.** It did not, on any tree:
  `tests/turn.rs` was gated on the `turn` feature while importing the
  `turn` and `webrtc-util` *crates*, which only `wireguard` pulled in — so
  the TURN test needed a TURN client its own feature did not carry, and the
  combination failed to compile for anyone who tried it.

  `turn-client` names the client, `wireguard` names `turn-client` (its TURN
  fallback uses the same crates at runtime), and the test is gated on it. A
  feature rather than a dev-dependency because dev-dependencies cannot be
  optional and making these unconditional would build two crates on every
  `cargo test` of the slim profile for a test that compiles to nothing
  there; and not folded into `turn`, because a shipping feature must not
  carry crates only its tests use. The slim tree still carries neither.
- **Load-time modules: `require`, for a guest that cannot open a file.**
  Every `.dlua` beside the entry is a module, and `require("db.claims")`
  is `db/claims.dlua` in the node's own directory ---
  `live/<name>/` for a deployed entry, the config's directory for a
  `--config` run. No new hostcall, no new capability, no format change,
  no ABI change. `doc/Modules.md` is the mechanism and
  `examples/25-modules` is the shortest version of it.

  **Not `package.preload`, which does not exist here.** A sealed guest is
  opened without `LUA_LOADLIBK`, so there is no `package`, no
  `package.preload` and no `require`; those arrive only with `--unsafe`,
  where `require` is the filesystem one this exists to avoid. The ABI has
  no preload call either --- `dv_register_code` is snapshot dedup, and
  registering a chunk there does not make it reachable by name. What the
  seal does keep is `load`, deliberately: *"It compiles bytes the program
  already holds and reaches nothing."* So the host generates a chunk
  holding the modules' source, compiles each with `load`, installs a
  `require` over the result, and compiles and calls the entry.

  Each module is its own `load`, so a traceback names the module's own
  file and line, and Lua's 200-local ceiling --- which is per function ---
  is spent per module rather than per node. The entry is loaded inside
  the generated chunk rather than after it, under exactly the name it
  would have had otherwise: adding a module to a node does not shift its
  line numbers or change the shape of its errors. **A node with no
  modules beside it generates nothing and is loaded exactly as before.**

  Three corrections to the design note, recorded in `doc/Modules.md`:

  - `.dluac` is deferred. `engine.rs` loads source with
    `text_only(true)` --- "the verifier that does not exist yet" ---
    and until 5.5.1_build14 the guest's own `load` accepted a binary
    chunk under that flag. build14, embedded here, carries
    `DV_FLAG_TEXT_ONLY` through to it, so "source only" is one rule
    at both doors. What is still missing is the verifier, so a
    `.dluac` beside the entry is refused by name rather than ignored.
  - A bad name is refused at the **call**, not at load. The host never
    sees a call site, so a name that reaches `require` cannot be refused
    before the call that passes it.
  - Every module is its own chunk, not its own budget: `dv_set_budget`
    is per instance, so a node's chunks share one.

  The name rule lives in `drt_config::modules` as pure functions ---
  the charset, the reserved `stdlib` component, and the two directions
  between a name and a file --- because dollup applies the same one when
  it refuses a package at pull. One function rather than two copies, for
  the reason `project::RESERVED` is one list. The generated Lua is the
  copy that cannot be shared, since the host is not in the loop when a
  guest calls `require`; it is held identical instead, and
  `the_two_copies_of_the_name_rule_agree` fails if the two ever differ.

  **`.lua` is a module extension too**, not only `.dlua`. Both are guest
  source everywhere else in the format --- `RepoFormat.md` admits either
  in a package, dollup's source-only check takes either --- so a loader
  that walked only `.dlua` would leave `util.lua` in a node's directory
  answering to nothing. Two files with one name (`enc.dlua` beside
  `enc.lua`) are refused rather than one being preferred, which would
  make the other dead code nobody could see was dead.

  **A directory whose name is not a component is not entered.**
  Nothing under `.git`, `25-modules` or `my-lib` can be reached by any
  name, so nothing under it is a module; it is outside the namespace
  the way a `.json` is. The release rehearsal's smoke found the rule
  this replaces: `drt run smoke.lua` at the root of this checkout
  walked the whole of it and refused at `examples/25-modules/app.dlua`,
  which no `require` could ever have named.

### Changed

- **diluvium 5.5.1_build14 is the embedded core** (`2c2f920d`), up from
  rc9's build13. What it brings this tree is `DV_FLAG_TEXT_ONLY`
  reaching the guest's own `load`, which the modules entry above leans
  on.
- **`drt-connector-fs` publishes its path jail.** `FsScope` and
  `FsScopeType` are public so the `data` connector can grant a
  directory through the same code rather than a second copy of it. A
  path jail that exists twice is a path jail that is wrong once. No
  behaviour of the `fs` connector changes.
- **The hostcall reply's encode goes through `to_wire`**, by value,
  rather than `to_bytes` by reference. A reply carrying no column
  encodes identically; one carrying a column has its bytes moved
  rather than copied.
- **The platform filesystem gains `create_dir_all` and `remove_dir_all`**,
  and its header stops promising six operations. A root has to be
  written, not only read, and a comment saying six while the list grows
  is the kind of lie this codebase's style exists to prevent.

  `remove_dir_all` is component-wise, because `Path::starts_with` is:
  removing `/work` must not take `/workshop`, and the byte-prefix version
  is the obvious one to reach for and is wrong. Both are idempotent, so a
  root's layout is created and a deployment removed without every caller
  carrying an "unless it is already there" branch.
- **`Signature` carries raw bytes like `PublicKey` does**
  (`from_bytes`/`as_bytes`), so a consumer holding a detached signature
  that never passed through this crate's JSON does not have to base64 it
  on the way in. Asked for by dollup; the two types were asymmetric for
  no reason.

### Removed

- **`*.host.lua` configs, and the loader that read them.** Every
  config in this repository is JSON. `crates/drt/src/config.rs` was
  822 lines of `diluvium-host`'s config dialect mapped onto
  `RootConfig` -- so a deployment moved from the C host to DRT by
  swapping the binary and changing no files -- and that commitment
  goes with it: a C-host deployment now rewrites its config as JSON.

  Twelve example configs and their thirteen corpus copies converted.
  Each was checked against the `.host.lua` it replaces by loading
  both and comparing the parsed `RootConfig`; the six WireGuard ones
  were compared field by field instead, because `--features
  wireguard` needs a newer rustc than this tree pins.

  JSON has no comments, so the explanatory prose moved to
  `_`-prefixed sibling keys -- the convention `examples/deployment.json`
  already used. Serde ignores them at every depth. **Not inside a
  connector's `scope`**, which is passed through to the connector
  verbatim: an underscore key there is data, not commentary.

  Two things went with the mapper and one came back:

  - Gone and rebuilt: the checks it made on values serde cannot
    judge. `config::validate` carries over the two that matter --- a
    relay label missing either key, and a `relay.bind` with no
    usable port --- and runs on any config whatever format it
    arrived in. `verify_key` already failed closed on an empty key,
    so what this buys is being *told*: a relay refusing every leg
    looks exactly like a relay nobody is using.

  - **Gone for good: an unknown key was an error that named itself.**
    Serde ignores one, and it cannot do otherwise while `_`-prefixed
    keys are how a JSON config carries a comment. So a misspelled
    `max_element` is a bound that silently does not apply. Recorded
    as a decision rather than left as a discovery:
    `a_misspelled_key_is_ignored_which_is_the_hole_left_by_the_lua_loader`
    in `tests/numeric_bounds.rs` asserts it. The fix, when it is
    worth making, is a deserializer that refuses an unknown key
    **unless** it starts with `_`.

  `wg.sh` writes `.host.lua` on customer machines, and that script is
  in neither repository. It must be changed to write JSON; until it
  is, what it leaves on a customer machine does not load.
  `crates/drt-config/tests/corpus/wg.json` is the shape it should
  write.
- **The `relay`, `stun` and `turn` verbs, and bare `drt wg`.** Each
  was a way to run a config block that had no program to be a
  deployment's other half. `stdlib:relay` and its three siblings are
  that half, so the four blocks are `drt start` with an `entry` now.
  `drt wg` keeps `keygen`, `pubkey` and `check` --- the three things
  that need no privilege and do not serve --- and its `action` is no
  longer optional.

### Fixed

- **A `drt` pin is compared against the release tag, not the crate
  version, so prerelease pins work.** By the version scheme a candidate
  is tagged `X.Y.ZrcN` while its crates stay at `X.Y.Z`, and
  `binary_version` reported `CARGO_PKG_VERSION` --- so every candidate
  called itself `0.5.0`. A root pinned to `0.5.0rc9` could never start
  against the rc9 binary, and a root pinned to `0.5.0` could not tell
  rc8 from rc9.

  The tag was already travelling with the bytes: `build.rs` re-exports
  `DRT_RELEASE_TAG` and `drt buildinfo` prints it. Only the pin was not
  reading it. It does now, minus the leading `v`, falling back to the
  crate version when no tag was stamped --- so a development tree
  behaves exactly as before, checked.

  **One behaviour change to know about:** a root pinned to `X.Y.Z` now
  *mismatches* a candidate binary where it used to match, which is the
  second half of the same bug and the reason to want this. Pin the
  candidate you mean to run.
- **No build could report `profile: full`, so the examples gate skipped
  every example that needs one.** `PROFILE_FULL` gained `turn-client`
  when that feature was split out, and `enabled_features` did not gain
  the matching probe, so the vector it builds could never equal the
  table it is compared against. The failure is silent by construction:
  `profile_name` falls through to `custom`, which reads as "an unusual
  feature set" rather than as a bug, and `run-all.sh` skips a
  `needs_build: full` example on anything but `full`.

  Fifteen examples were therefore gated on no target at all --- the
  state the native gate step was added to end, four commits after it was
  added. It is how `13-stun-server` and `24-wireguard-userspace` kept
  calling removed verbs through three CI runs with nothing red.

  `every_profile_name_is_a_feature_the_binary_probes` is the guard that
  was missing: it scrapes the profile tables and the `feature!` probes
  out of `cli.rs` and fails when a table names something unprobed.
  Checked by deleting the fix.
- **`13-stun-server` and `24-wireguard-userspace` still called the verbs
  that were removed** --- `drt stun --config` and a bare `drt wg
  --config`. Both are `drt start` now, and their configs carry the
  `entry` that makes a served block a deployment (`stdlib:stun`,
  `stdlib:wg`); neither had one, because they were already JSON and so
  were not in the set of files the `.host.lua` conversion touched. The
  examples gate skips both on a build without `wireguard`, which is how
  they were missed. A sweep of every example config for a `relay`,
  `stun`, `turn` or `wireguard` block with no program now backs this up;
  the three remaining in `21-wireguard` are inputs to `wg check`, which
  serves nothing and needs no program.
- **Three tests in `crates/drt/tests/wireguard.rs` still wrote
  `*.host.lua`**, so they failed against the loader that no longer reads
  it. That file compiles only under `--features wireguard`, which needs
  a newer rustc than this tree pins, so nothing local could run them ---
  CI was the first to see it. Two of the three carried assertions that
  went with the mapper: an unknown key at block level was refused by
  name and is now silently ignored, which is asserted rather than
  deleted, and a `mode` that is neither word is still refused but with
  serde's wording. The third, a typo *inside* a `forward` entry, is
  still refused, because the key it displaced is required and serde
  names the one that is missing.
- **A relative `program` path is resolved against the config**, not
  against the working directory. The `.host.lua` mapper did this for
  `supervisor` and said why --- the deployment directory is the unit
  that moves --- and the JSON path did not, so every config under
  `examples/` named a bare filename and worked only from its own
  directory. `examples/deployment.json` was the one written the other
  way and is rebased.
- **`--features stun` did not compile at all**, and nor did any
  feature set carrying `stun` without `netcheck`. The `gather`
  module's reflect half -- `probe`, `reflect`, `one_edge`,
  `configure` -- reaches an HTTPS edge through `crate::reflect` and
  names `tokio_rustls` in its signatures, but was gated on `stun`
  while both of those live behind `netcheck`. `cli.rs` had the
  mirror-image slip: the `Netcheck` match arm was gated on `stun`
  while the `Command::Netcheck` variant it matched was gated on
  `netcheck`.

  Only `full` and the default profile were built anywhere, so a
  profile the crate advertises -- and the one a deployment running
  only the STUN server would pick -- had been uncompilable without
  anything noticing. The reflect half now carries the `netcheck`
  gate its dependencies do, and the verb's arm matches its variant.

### Known issues

- **A connector decode is work the instruction budget does not
  bound** -- it is host work, not the guest's instructions, and not a
  kernel either. The only bound is `max_bytes` on the `data` scope,
  which is therefore the memory bound as well as the file bound.
  Measured at roughly 4 ms per megabyte of parquet; the decode parks
  on `spawn_blocking` so the deployment keeps running, and there is
  no per-call timeout and no cancellation. `doc/Failure-Modes.md`
  FM-5 has the numbers and how to size a scope.
- **The numeric half of this entry is plumbed, not live.** The pin
  does not carry a core with `numeric`, so: `features` and
  `diluvium_build` in `buildinfo` are hard-coded from the profile
  rather than read from the core, the blob lane delivers bytes inline
  as a Lua string rather than through `dv_reply_blob`, the instance's
  numeric bounds reach the instance but the core has nowhere to put
  them, and `numeric_touched_fast` is `false` because no fast-tier
  backend exists anywhere to set it. Each is marked `TODO(A0)` or
  `TODO(A2)` at the one place it changes, and each has a test that
  fails if the pin moves and the code does not.
- **Four readers for the four server-shaped blocks**, as
  `stdlib:relay`, `stdlib:stun`, `stdlib:turn` and `stdlib:wg`. Each
  is the program half of a block `drt start` already serves: the
  block binds and measures, the program declares the block's report
  queue, prints what lands, and never returns.

  This is what the `relay`, `stun` and `turn` verbs existed for. They
  were verbs because a deployment is config plus a program and those
  blocks had no program to be the other half of -- so the verb was a
  way to run a config with nothing in it. A reader is that half, and
  it is nine lines because it reimplements nothing.

  Each is gated on the feature carrying the block it reads: a name
  that resolved to a reader with nothing to read would be worse than
  a name that is absent.

  **A reader reports and does not arbitrate.** A `relay` block naming
  `reply_queue` is asking a program to decide whether each leg is
  admitted, and silence inside `admit_timeout_ms` is itself a
  refusal -- so a config that asks for arbitration and runs a reader
  refuses every leg, visibly and failing closed. A deployment that
  arbitrates wants its own program; `examples/rendezvous` is one.
- **`wg.sh` still writes `.host.lua`**, and that script is in neither
  repository. What it leaves on a customer machine does not load
  until it writes JSON; `crates/drt-config/tests/corpus/wg.json` is
  the shape.
- **An unknown key in a JSON config is ignored**, at every depth,
  because `_`-prefixed keys are how a config carries a comment. A
  misspelled bound is a bound that does not apply. Recorded as a
  decision under `removed`, below.
- **Deploy copies one directory, not two.** `deploy::source_for`
  reads `dlua_dir` when the profile sets one and `init/` when it does
  not, so a `dollup pull` into `init/` reaches a released root and not
  a development one. Until that is settled a development root vendors
  its libraries into `dlua_dir` (`doc/Modules.md`, "Sharing across
  repos").
- **`.dluac` modules are refused**, by name, until there is a bytecode
  verifier.
- **`examples/22-wireguard-interface` never runs in CI.** It needs
  `CAP_NET_ADMIN`, which no runner grants, so it is run by hand.

### Upgrading

- **A `.host.lua` config does not load.** Rewrite it as JSON: the
  keys are the same words. `crates/drt-config/tests/corpus/` holds
  every shape this repository deploys or ships. A relative `program`
  resolves against the config's own directory now, not the working
  directory.
- **`drt relay`, `drt stun`, `drt turn` and bare `drt wg` are gone.**
  Serve with `drt start --config <file>` and an `entry` of
  `stdlib:relay`, `stdlib:stun`, `stdlib:turn` or `stdlib:wg`; the
  block the verb read stays under its key. The reader's report goes to
  stdout. `drt wg keygen`, `pubkey` and `check` are unchanged, and
  `drt wg` with no action is an error.
- **Pin the tag.** A root's `drt` pin is compared against the release
  tag, so a root that wants this candidate pins `0.6.0rc1`; `0.6.0`
  matches the release and not its candidates.
- **A `.lua` beside an entry is a module now**, and two files with one
  stem (`enc.dlua` beside `enc.lua`) refuse the node. Rename one.


## [0.5.0rc9] - 2026-09-10 (prerelease)

`v0.5.0rc9` &middot; dv ABI 1 &middot; diluvium `850e00d73220` (build13)

The candidate after rc8, cut from the same `main` plus issue #27, so
it carries everything rc8 carries: the no-root mode, and the tunnel
verb from a file.

Everything in the punch path was unprivileged all along -- STUN, the
rendezvous, the punch, the WireGuard protocol -- and `CAP_NET_ADMIN`
bought exactly one thing: an adapter in the kernel's stack. A tool
that demonstrably moves bytes *before* it asks for a privilege is a
different trust proposition from one that asks first, and on macOS
and Windows "asks first" means most users say no. So the device's
IP side, which was always a trait, is handed a TCP/IP stack inside
the process instead of an interface, and "ssh through the hole"
becomes a port on localhost: no interface, no `sudo`, no
`wintun.dll`. Two such peers cross a real tunnel on one machine,
which two kernel interfaces cannot, and the gate runs that example
without `--privileged`.

A consumer sitting on rc8 who does nothing keeps working byte for
byte; the mode is reached only by a config that asks for it, which
is the gap-release criterion as `doc/Gap-Release.md` §7 now states
it. The compatibility facts are rc8's: no connector moved, no
feature moved, the same core inside.

### Install

```sh
curl -fsSL https://software.aloecraft.org/releases/diluvium-drt/v0.5.0rc9/install.sh \
  | DRT_VERSION=v0.5.0rc9 sh
```

### Connectors

- `full`: `time`, `fs`, `crypto`, `sql`, `ssh`, `rest`, `ssmtp`, `exec`, `data`, `listen`
- `slim`: `time`, `fs`, `crypto`, `listen`
- `wasi`: `time`, `fs`, `crypto`, `sql`, `listen`
- `web`: `time`, `fs`, `crypto`

### Core features

- `full`: `regex`
- `slim`: `regex`
- `wasi`: `regex`
- `web`: `regex`

### Added

- **`mode = "userspace"` on the `wireguard` block**, with `forward`
  and `expose`. A forward is a port on localhost that reaches an
  address inside the tunnel -- `ssh -p 2222 127.0.0.1` with nothing
  configured on the client -- and an expose is an address inside
  the tunnel that reaches a local port, which is the device half
  without which the mode would be half a product: in kernel mode
  the kernel delivers `10.9.0.2:22` to the box's own sshd, but
  nothing listens inside a userspace stack unless the config says
  what does. Same pump, opposite ends; the local address is `bind`,
  as every other block spells it.

  The stack is smoltcp, pure Rust, inside the `wireguard` feature
  and not a sub-feature of it: a mode nobody enables is the mode
  nobody has, and the user who needs it is the one holding the
  release binary. It owns one interface with the block's address
  and a default route, a socket per connection, and one driver
  task. The device does not know -- `drive`, `remap`, `apply`, the
  reports and the relay fallback are generic over exactly the seam
  this uses -- so a rendezvous program cannot tell the modes apart
  from the queue. `mode` is explicit and defaults to `kernel`: a
  config that did not ask is not steered into the other mode by a
  missing privilege.

  Refused at startup, by name: userspace with neither list, or no
  `address`; a forward in kernel mode; two forwards on one port; a
  `to` that is the prefix's network address, or a name (there is no
  resolver inside a tunnel); an `expose.tunnel` off the block's own
  address; a `bind` already held. A forward to an address no peer
  is allowed is a warning naming it and the fifteen seconds it will
  take to time out. `drt wg check` says `userspace`, lists what the
  mode reaches from the config alone, binds nothing, and prints no
  `here:` lines about a node and a capability the mode never
  touches.

  Proven without privilege: two userspace devices in one process, a
  forward on one reaching an expose on the other through a real
  handshake and a real smoltcp connection at each end -- the first
  wireguard test that moves TCP in CI at all -- plus half-close in
  both directions, the re-armed one-shot listener, a refused dial
  closing the local socket at once, an unexposed port answered with
  a RST rather than black-holed, and the dead tunnel timing out at
  its stated value. `examples/24-wireguard-userspace` carries a
  request end to end in the gate. TCP only: ssh needs nothing else,
  and UDP forwards arrive as their own ask.

  What it costs, measured the way `doc/WireGuard.md` §3 measured
  gotatun: `release-small` of `full` grows by 225,312 bytes, +2.8%,
  for four pure-Rust crates (`smoltcp`, `heapless`, `hash32`,
  `managed`). No new C toolchain, so every cross-build that carries
  `wireguard` carries the mode.
- **`wireguard_forward`**, one per `forward` and `expose` at startup,
  with the address actually bound. `bind = "127.0.0.1:0"` asks for
  an ephemeral port and the report is the only way a program learns
  which; held with the other one-shots for a queue the program has
  not declared yet. A forward whose dial inside the tunnel fails is
  a `wireguard_error` naming the entry, in words that tell "no peer
  is allowed it, or its tunnel is down" from "a peer answered, and
  nothing listens there".
- **The `tunnel` block: `drt --config device.json tunnel`.** One key
  per flag the verb takes, under the block's names -- the URL is
  `claim`, because that is what the relay already calls the act;
  `--local` is `bind`, as every other block spells the address it
  listens on; `park`, `to`, `listen` and `extra_roots` as they are.
  The `.host.lua` loader maps the same keys. The `?k=` in a park or
  claim URL is a credential, and on a command line it is in `ps`,
  in shell history, and in every "run this" someone pastes; in a
  0600 file it is in none of them, and a device's tunnel becomes
  one file a setup script writes and a unit runs.

  Flags win per key, and the merged set is judged as one: a flag
  naming a different mode than the file is the conflict two flags
  naming two modes would be, refused by name and by source. A key
  from another mode is refused rather than ignored, since in a file
  a silently ignored key is exactly the failure a loader exists to
  catch. Both halves of a real SSH session run from two files and
  no flags in `crates/drt/tests/tunnel.rs`; example 19 runs both
  halves from files, and 11 and 14 show the form.

### Changed

- **`drt tunnel`'s flag constraints moved off the flags.** clap's
  `requires` and `conflicts_with` judged the command line alone, and
  a `--local` typed beside a `claim` the file supplies would have
  been refused for lacking the URL it had. `tunnel::resolve` judges
  the file and the flags together, so the refusals are one list in
  one vocabulary; the bare `drt tunnel` sentence now names the file
  as well as the three flag shapes.
- **The kernel-mode route warning is silent in userspace mode.** The
  stack carries a default route, so "add the route yourself" would
  be wrong advice there; what can go unreached in that mode is a
  `forward.to`, and that is what is named instead.


## [0.5.0rc8] - 2026-09-10 (prerelease)

`v0.5.0rc8` &middot; dv ABI 1 &middot; diluvium `850e00d73220` (build13)

**The gap release.** The gate rc7 should have had and the client
change that makes such a gate testable at all, plus the small,
no-adoption changes discofetch and vera asked for during the
architecture sprint -- `doc/Gap-Release.md` is the scoping record,
including the test that decided what rode and what waited.

First tagged at `f9e5dfc` while this entry still said `unreleased`,
and preflight refused it in two seconds -- `still status:
unreleased`, `has no date` -- publishing nothing, which is the gate
doing exactly what `doc/Release.md` says it is for. This is that
tree with the entry saying what it is; the rehearsal (run 39 on
`f9e5dfc`) was green on every platform, including the musl static
build, both darwin targets, and the examples gate on a real Windows
runner.

**Cut from `main` after the numeric round's first half merged**
(#23), so this candidate also carries what the `0.6.0` entry beneath
it describes -- the `data` connector, the numeric config block, the
blob lane in the hostcall reply, and the `features` fact -- and its
compatibility facts above say so: `data` is in `full`, and
`features` and `diluvium_build` are recorded because `buildinfo`
reports them. The gap release was scoped as rc7 plus small,
no-adoption changes; as cut, it is that plus #23, and the connector
set is the field that keeps a version number honest about it.

rc7 fixed `wss://` and admitted the reason nobody caught it: every
test and example reaches its relay on loopback over plain `ws://`.
A fix with no test is the same bug with a shorter fuse, so this is
the test -- a real SSH session, modern kex and pinned host key and
pubkey auth, through a TLS terminator standing in for the nginx a
deployment puts in front of the relay. Every byte through rustls.

Testing it needed something real rather than a mock: no public CA
will sign a loopback gate, and the client trusted only Mozilla's
roots. So `drt tunnel` grows `--extra-root`, which is the same
thing an operator behind an internal CA has needed all along and
could not have.

One unplanned result, better than the test: with `--extra-root` in
place, a build with the TLS feature removed **no longer compiles**.
`connect_async_tls_with_config` and `Connector::Rustls` are gated
behind it, so rc7's bug is now a build error rather than a runtime
surprise, caught before any test runs.

Beside that, the same lesson from the other end of the stack. Every
way of failing to create a WireGuard interface was reported as a
missing privilege, so a container with no `/dev/net/tun` and a
process that already held `CAP_NET_ADMIN` were both sent to go and
get the capability. `drt wg check` said `ok` on both. Four errnos
now get four answers and an unmeasured one gets none, and `check`
names what it can establish about the machine it is on without
creating anything.

### Install

```sh
curl -fsSL https://software.aloecraft.org/releases/diluvium-drt/v0.5.0rc8/install.sh \
  | DRT_VERSION=v0.5.0rc8 sh
```

### Connectors

- `full`: `time`, `fs`, `crypto`, `sql`, `ssh`, `rest`, `ssmtp`, `exec`, `data`, `listen`
- `slim`: `time`, `fs`, `crypto`, `listen`
- `wasi`: `time`, `fs`, `crypto`, `sql`, `listen`
- `web`: `time`, `fs`, `crypto`

### Core features

- `full`: `regex`
- `slim`: `regex`
- `wasi`: `regex`
- `web`: `regex`

### Added

- **`drt tunnel --extra-root <PEM>`**, repeatable, on both halves of
  the bridge. Certificates named there are trusted **in addition
  to** the public roots and never instead of them -- the rule
  `connectors.rest`'s `extra_roots` already states, kept word for
  word because a client that could narrow its trust to a single
  certificate is a footgun and the case that exists in the field is
  a CA that must be trusted beside the public ones. Read and parsed
  before anything is dialed, so a wrong path or a key file handed
  over by mistake is a refusal by name rather than a TLS error on
  the first connection.
- **`drt netcheck --extra-root <PEM>`**, the same flag, the same
  rule, on the verb that needs it most. `netcheck` is what a person
  is told to run when they do not know their own network, and a
  corporate network -- where an egress proxy re-signs every TLS
  connection with a CA no public root vouches for -- is exactly
  where that question is hardest to answer and where the answer was
  `address    not measured`. Honest, and useless.

  It needed none of the scope machinery `doc/Ask-Discofetch-Reply.md`
  expected it to wait for: the reflect fetch builds its own trust
  store, so a flag was enough. `crates/drt/tests/reflect.rs` stands
  a TLS terminator in front of the test edge and asserts both halves
  in one run -- unreachable without the flag, measured with it --
  because only the pair proves the flag did the work.
- **`drt netcheck --reflect <url>` is the whole invocation** against
  an edge that describes itself. The run asks the first edge, before
  anything is measured, how to measure against it -- the STUN pair
  and the vantage addresses -- and configures itself from a
  `measure` block in the answer; `--stun` and `--reflect-at` become
  overrides that win when typed. Six flags, two of them edge
  addresses copied out of a document, were the shape that goes stale
  the day a third edge exists (issue #25). Nothing is compiled in: a
  bare run says it has nothing to measure against rather than
  inventing somebody's infrastructure, and anyone's own reflect
  endpoint gets the same one-flag behaviour.

  Its own request, not a reordering. The UDP half runs before the
  reflect fetches on purpose, so an edge that disagrees with STUN's
  address is recorded as a disagreement; taking the STUN pair from a
  measurement fetch would invert that, so the configuration fetch is
  a separate unpinned one and its answer is not kept as a view. The
  rules the flags live under bind the answer too -- one server is
  still "1 given", and an answer's vantages still may not host the
  probe -- because the values are merged before either rule looks.
  The evidence block's first line says where each came from.
- **Two vantages are pinned and compared by default.**
  `--pin-source-port` used to be what turned two reflect fetches into
  a TCP mapping comparison, and a caller who did not know the flag
  got two unrelated observations from a run that could plainly have
  compared them. Pinning happens whenever more than one fetch is
  planned, which is the only time it measures anything; the flag is
  kept and changes nothing. Not "measure both": that doubles the
  requests against edges that rate-limit, and a 429 renders as "not
  measured" -- a correct cheap outcome traded for a possibly-empty
  expensive one.

  Two things pinning by default made visible. A pinned port can be
  lost between the two sequential fetches -- released by the first,
  taken by any other process as its own ephemeral port before the
  second binds it -- which is a fact about the machine and not the
  network, so the run measures again from a fresh port, once, with
  the loss recorded; CI found it, running twenty of these at once.
  And an edge that failed beside one that answered was recorded and
  never shown, rendered only when no edge answered at all; it is
  named on the `tcp map` line now, so a comparison that became one
  vantage says why.
- **`wireguard_mapping` carries `local`**, this machine's own
  addresses, one per family. The mapped address is one candidate --
  server-reflexive -- and two machines behind one router publishing
  only that have to hairpin through it, which plenty of routers
  refuse: two machines on one LAN could not punch to each other from
  the report alone (issue #25). A guest cannot learn its own
  addresses -- no sockets, no `net`, an `fs` scope of one directory
  -- so the report is the only place a roaming laptop can get them,
  and `remap` refreshes them with the rest. The address the routing
  table picks toward the internet, per family, not an interface
  enumeration: no new dependency, and a multi-homed machine gets its
  primary until there is evidence it needs more. Raw, and always a
  list; publishing a LAN address is the program's decision, since it
  discloses topology.

### Changed

- **One loader and one trust store for every verb that dials TLS.**
  `--extra-root`'s loader moved out of `tunnel` into `roots`, which
  `tunnel` and `netcheck` now share, so "added, never substituted"
  is a property of one function rather than of every caller
  remembering it. Moved rather than duplicated while it is still
  unreleased, which is the only cheap moment to move a `pub` item.

  The shared loader also took `rest`'s stricter check, which the
  tunnel's own copy did not have: a certificate that parses but
  cannot serve as a trust anchor is refused at load, by name,
  instead of being accepted there and rejected at dial. That is the
  promise the flag's first sentence already made.
- **One WebSocket client, not two.** The caller half went through
  ego-transport's `WebSocketNative` while the device half used
  tokio-tungstenite directly: two error vocabularies, two sets of
  frame handling, and -- the reason this changed --
  `WebSocketNative::connect` calls `connect_async` with no
  connector hook, so only one of the two could ever be handed a
  trust store. Both are tokio-tungstenite now, which `tunnel.rs`
  had already named as the migration it was waiting for.

  It is a smaller file for it, and two things that were broken are
  not. The splice is a real split rather than a `select!` over a
  `&mut self` transport, which the old code's own comment called
  out as the constraint it wanted removed. And the caller half
  **answers pings**: a gate pinging an idle `ProxyCommand` session
  -- an hour into an ssh session with nothing typed -- used to be
  answered with silence.

### Fixed

- **Every way of failing to create the tunnel interface was
  reported as a missing privilege.** The `CAP_NET_ADMIN` paragraph
  was attached to every error `create_as_async` can return, not to
  the one it describes, and the errno it followed could not be read
  past it. Two failures it is false for arrived dressed as
  privilege problems while integrating rc7 into discofetch (issue
  #21): a container with no `/dev/net/tun`, **already uid 0**, told
  to go and get a capability it held; and `/dev/net/tun` at mode
  `0600` with `cap_net_admin=ep` on the binary, where a file mode
  does not care what capabilities you hold. The second cost about
  an hour and produced the conclusion "the capability isn't taking
  effect", which nearly got a working design abandoned.

  It is a lookup table now, and an errno outside it gets **no**
  sentence rather than a guess -- an errno printed bare is a thing
  to look up, an errno printed under a confident wrong cause is an
  hour lost. Four entries, each measured by making it happen:
  `ENOENT` (no device node -- and it says so, including that root
  fails here identically), `EACCES` (the node will not open, which
  is a file mode and not a capability), `EPERM` (the node opened
  and the kernel refused -- the one case the old paragraph was
  right about), and `EBUSY` (the interface name is taken, which
  nothing named before).
- **`drt wg check` said `ok` where the tunnel could not come up.**
  It called `validate`, which reads the config and nothing else, so
  on both machines above it printed `ok: drt0 on port 51821` and
  `drt start` then failed on the interface. `check` is the verb
  whose job is "will this work", and the two cheapest environment
  facts were exactly the ones it did not look at.

  It now prints them, as `here:` lines beside the config's `ok:`,
  covering the two errnos that can be established without creating
  anything: whether `/dev/net/tun` opens, and whether `CapEff`
  carries `CAP_NET_ADMIN`. The `TUNSETIFF` that returns `EPERM` is
  also the call that would create an interface, which is the one
  thing `check` promises not to do, so the capability is read from
  the mask rather than tried.

  **The exit code still follows the config alone**, deliberately:
  `check` exists so a config can be written on a laptop and
  deployed where the privilege is, and a laptop with no tun node is
  not a bad config. Failing over one would break the workflow the
  verb is for; the finding is printed loudly instead, and the line
  under it says which half the exit code answers.
- **`doc/Release.md` said the thing that works cannot work.** It
  recorded, in the strongest terms on the page, that a publishing
  `workflow_dispatch` could not create a tag, and called it the one
  operational rule. Both rc6 and rc7 were published exactly that
  way: run 37 created `v0.5.0rc6` at `105d895`, run 38 created
  `v0.5.0rc7` at `780071d`, artifacts and rendered body attached.
  The restriction was lifted upstream sometime between 2026-09-01
  and 2026-09-06 and nothing here noticed.

  It cost a version number the night it was found -- `v0.5.0rc5`
  was tagged at `main` before the branch merged, preflight
  correctly refused it, and the recovery chosen was a fresh rc6
  rather than a dispatch, because the page said a dispatch could
  not work. The correction is at the top with today's evidence and
  the old diagnosis kept underneath, the way that page already
  keeps v0.3.1's: a rule nobody can reproduce is worse than a rule
  with its history attached.


## [0.5.0rc7] - 2026-09-07 (prerelease)

`v0.5.0rc7` &middot; dv ABI 1 &middot; diluvium `850e00d73220`

One fix, and it is the one that matters most: **`drt tunnel` could
not reach a `wss://` URL, in any release there has ever been.** The
WebSocket client was compiled with no TLS backend, so every secure
relay -- which is every relay outside a lab -- was answered with
`TLS support not compiled in`. Found in the field, the evening rc6
shipped, by the first person to point `ssh -o ProxyCommand` at a
real gate.

Nobody noticed for six candidates because nothing gated it: every
test and every example reaches its relay on loopback over plain
`ws://`, which is the one shape that does not need TLS. The same
lesson `doc/Release.md` already records about release-only build
paths, one layer down: a documented use case with no test is a use
case that does not work.

Otherwise rc6, unchanged: the WireGuard block, its measurements and
its caveats are all as that entry describes them. Not mirrored, not
`latest`; `install.sh` keeps resolving to v0.4.2.

### Install

```sh
curl -fsSL https://software.aloecraft.org/releases/diluvium-drt/v0.5.0rc7/install.sh \
  | DRT_VERSION=v0.5.0rc7 sh
```

### Connectors

- `full`: `time`, `fs`, `crypto`, `sql`, `ssh`, `rest`, `ssmtp`, `exec`, `listen`
- `slim`: `time`, `fs`, `crypto`, `listen`
- `wasi`: `time`, `fs`, `crypto`, `sql`, `listen`
- `web`: `time`, `fs`, `crypto`

### Fixed

- **`drt tunnel wss://…` failed with `TLS support not compiled
  in`.** `tokio-tungstenite` was a bare dependency, and tungstenite
  with no TLS feature compiles a client that can only speak `ws://`.
  It now carries `rustls-tls-webpki-roots`: rustls with Mozilla's
  bundled roots rather than native-tls, because the linux artifact
  is a static musl binary with no OpenSSL to link and no system
  trust store to find, and because it is the stack `netcheck`
  already ships. The relay and tunnel tests pass unchanged, since
  they never left loopback -- which is exactly why they never caught
  this -- and a handshake against a real gate now fails on the
  certificate rather than before it, which is the difference between
  "cannot" and "will not trust that", and is the whole fix.


## [0.5.0rc6] - 2026-09-06 (prerelease)

`v0.5.0rc6` &middot; dv ABI 1 &middot; diluvium `850e00d73220`

The sixth candidate, and it is one feature: the last rung of the
traversal ladder.
`netcheck` says what a network can do, `stun` measures the mapping
that decides it, the relay carries what cannot be reached directly,
and `turn` carries what a browser needs -- every rung answering
*can these two hosts exchange packets*, and none of them answering
*and then what*. **WireGuard is the answer to that**, in the
process, on Mullvad's gotatun: once two hosts can exchange UDP
datagrams, carrying arbitrary traffic between them is a solved
problem, and a fetchpoint becomes an IP address that `ssh/exec`,
`rest` and `listen` reach with no new plumbing.

**The punch is measured now, and not by this repository.** Every
test here runs on loopback, where there is no NAT to punch. What
settles it is a lab run outside DRT: discofetch drove its own
rendezvous program against this block with two hosts in network
namespaces behind two netfilter NATs, and got direct handshakes
through both of them with no relay in the path (247 ms and
1747 ms), then a relayed one past a symmetric NAT through
`drt turn` (739 ms), packets across in every case. Recorded in
issue #15, scoped in issue #17. A second run against this candidate
drove the whole feature unattended -- direct through two NATs,
a `remap` after one end moved, and the symmetric-NAT fallback --
and is in issue #17's comments. It does not settle NAT hardware DRT
has not seen -- netfilter on one machine is not a consumer router
and not a carrier-grade NAT -- and `doc/WireGuard.md` §2 keeps that
line where a reader will find it.

**It raises the toolchain floor to Rust 1.95**, which gotatun
requires. That is the one thing in here that can break a build
unrelated to WireGuard, so it is said in the summary rather than a
bullet.

**What it does not have**, all sized in issue #17 and none of it
started: no re-authentication of a TURN allocation whose credential
expires (§3), no Windows profile carrying the verbs a workflow uses
(§4), no signed darwin binaries (§5), no no-root userspace mode
(§7), and no rate limiting on either the relay or `drt turn` (§8).
The last two are the ones that need a design decision rather than
an afternoon.

**Still a candidate**, and the thing to test is a tunnel rather
than a surface: two boxes that could not reach each other before
this, and a deployment reaching one of them by address.

Not mirrored, and not `latest`: `install.sh` keeps resolving to the
newest stable release, which is v0.4.2.

**There is no rc5, and nothing is missing.** Its tag was pushed at
`main`, which did not yet carry any of this, so the release
workflow's preflight refused it in two seconds -- `no entry in
CHANGELOG.yaml for tag 'v0.5.0rc5'` -- and published nothing. The
gate worked exactly as `doc/Release.md` says it should. Rather than
move a tag that had already been pushed, the same tree is cut as
rc6. rc5 is a tag with no release behind it and no content that is
not here.

### Install

```sh
curl -fsSL https://software.aloecraft.org/releases/diluvium-drt/v0.5.0rc6/install.sh \
  | DRT_VERSION=v0.5.0rc6 sh
```

### Connectors

- `full`: `time`, `fs`, `crypto`, `sql`, `ssh`, `rest`, `ssmtp`, `exec`, `listen`
- `slim`: `time`, `fs`, `crypto`, `listen`
- `wasi`: `time`, `fs`, `crypto`, `sql`, `listen`
- `web`: `time`, `fs`, `crypto`

### Added

- **WireGuard in the process: a `wireguard` block and `drt wg`.**
  gotatun 0.9.2 -- Mullvad's maintained fork of Cloudflare's
  boringtun, MPL-2.0, audited, and a library first. Its `Device` is
  generic over **both** of its transports, which is what makes it
  embeddable here rather than merely linkable: `drt start` gives the
  IP side a kernel interface, and the tests give it a pair of
  channels, so the same device that carries a deployment's traffic
  is proven in CI with no privilege at all -- two devices, two
  loopback sockets, a real handshake, a real packet in one end and
  the same bytes out the other. `+382 KB` on `full`, no new C
  toolchain (`ring`, not aws-lc-rs). Needs Rust 1.95.

  The block brings the interface up itself -- name, address, MTU --
  so the common case needs no `ip` commands, and it measures its own
  NAT mapping on `listen_port` microseconds before binding it,
  because `netcheck --udp-port` cannot do that job once the device
  holds the port. The measurement is the probe's socket on that
  port and not the device's own; `doc/WireGuard.md` §2 says so
  rather than implying otherwise.
- **A peer's endpoint is settable at run time**, which is the half
  of a punch that has to come from a program. A rendezvous
  *discovers* peers, so a device that could only talk to peers
  already in its config could not serve one. `endpoint`, `add`,
  `remove`, `keepalive`, `relay` and `remap` are read off
  `reply_queue`, and everything the device knows -- peers, roams,
  the mapping, refusals -- goes out on `queue`. A command the device
  refuses comes back as `wireguard_error` to the program that wrote
  it rather than to a log nobody is reading, and clearing an
  endpoint is said out loud (`clear = true`), because reading an
  absent field as "forget this peer" made one mistyped field name
  tear down a working tunnel in silence.
- **The fallback for a NAT that cannot be punched: WireGuard over a
  TURN allocation.** `punchable: false` is a fork in the road rather
  than the end of it. A device with `turn_fallback = true` can be
  handed a credential and take an allocation, and what comes back is
  the address to publish to the rendezvous *instead of* the measured
  one; the far side never learns the difference. Both paths stay
  live, which is ICE's own shape -- a peer that later becomes
  reachable directly is still heard. Off by default, because a
  device that may relay gives up gotatun's batched `recvmmsg` read,
  and one that never will should not pay for the option.

  A relay that fails does not take the tunnel with it. gotatun's
  buffered receive loop ends its task for good on one error, so a
  transport that propagated a lapsed allocation would kill a device
  whose direct socket was fine all along. It drops the allocation,
  keeps reading the socket, and the drive loop tells the deployment
  it is sending direct again.

  The allocation also survives a `remap`, which is not obvious and is
  therefore measured: it lives on the transport factory rather than
  on the socket pair `suspend` drops, so `resume` hands the rebuilt
  pair the same one. Remeasuring while relaying is how a program
  learns the relay is no longer needed, so losing it there would have
  defeated the point.
- **`remap`, for the machine that moves.** The mapping was measured
  once, before the bind, and nothing measured it again -- so a
  laptop that went from home Wi-Fi to a phone hotspot had an
  endpoint published to its rendezvous that was wrong and no event
  saying so. `wireguard_endpoint` reports a *peer* roaming; this is
  the half that reports us. It costs a rehandshake and cannot not: a
  mapping belongs to a port, measuring one means binding the port
  the running device holds, so the sequence is suspend, measure,
  resume. Free in the case it exists for, since a device whose
  network just changed has dead sessions already (issue #17 §2).

  One measured detail, pinned by a test rather than left as
  folklore: gotatun's `suspend` returns **before** its I/O tasks
  drop their sockets -- about 6 ms -- so the first version measured
  into "address already in use" every time.
- **`drt wg keygen`, `drt wg pubkey` and `drt wg check`.** Creating
  a tunnel interface needs a privilege; none of these do. `keygen`
  and `pubkey` are the key pair, so setting a peer up never needs
  wireguard-tools installed, and `check` says whether a config can
  work without touching an interface -- including the two cases
  that otherwise mislead. A peer whose `allowed_ips` no route will
  reach is **named at startup**, with the `ip route add` that fixes
  it, because that one comes up, reports a handshake, and silently
  carries nothing. And a block naming no peers at all is read as
  the config a rendezvous writes rather than an oversight: `check`
  says what startup will do, and warns when such a block has no
  `reply_queue`, since then nothing can ever tell it about a peer
  (issue #17 §6).
- **Two examples, and a way for the gate to skip what it cannot
  run.** `21-wireguard` is the block without a privilege -- the key
  pair, the refusals a config earns before anything binds, and the
  no-peer rendezvous config -- and `22-wireguard-interface` is the
  half that creates the interface and asks the *kernel* what it
  made, through `/sys`, rather than taking DRT's word for it. The
  examples gate grew `needs_privilege` for the second, alongside
  `needs_network`: a skip is still never a pass, and it says which
  it was.

### Fixed

- **Giving up a TURN allocation on purpose was reported as the relay
  having failed.** `{command = "relay", clear = true}` was answered
  correctly -- and then, on the very next tick, with
  `wireguard_error` saying "the turn allocation failed and was
  dropped". The relay branch of the drive loop returns early without
  taking the new state as its baseline, so the pass after it found
  the allocation gone, nothing marking that pass as asked, and
  reported a loss nobody had suffered. A rendezvous acting on it
  would go looking for a fault that never happened, or re-allocate a
  relay its deployment had deliberately stopped paying for.

  Found while closing the one case issue #17's lab did not drive --
  `remap` on a device that is currently relaying, which works and is
  now held by a test. The false alarm turned up because that test
  panics on any refusal rather than skipping what it is not looking
  for, which the older assertions did.
- **The block dropped the one report a rendezvous cannot start
  without, and a device with no peers never spoke at all.** Three
  fixes from issue #15, all found by running the block against the
  program it was built for -- which is the same run that measured
  the punch, and the argument for doing that before shipping rather
  than after.

  The bridge pushed every report and ignored a refusal. Right for
  the peer snapshot, whose next one carries the running totals;
  wrong for everything said once, and worst for the mapping, which
  is queued before the device binds and so goes out before a root
  program has reached the line declaring its queue. The one report a
  rendezvous waits for was the one guaranteed to be lost. One-shot
  reports are held and retried oldest first now, bounded, because a
  queue that stays full is a sizing problem the deployment should
  see rather than one the device should absorb.

  `report_ms` did not tick for a device with no peers: the loop sent
  a snapshot only when the peer list differed, and an empty list
  never differs from an empty list. A program using the interval as
  its clock never got one until a peer existed -- and no peers is
  exactly where a rendezvous starts. The timer is unconditional now.

  `peers = {}` was refused as "must be a list of peers". Lua has one
  table type, so `{}` is both the empty list and the empty map;
  the loader read lists with `as_array` and refused the empty case,
  having resolved that ambiguity for connector scopes and nowhere
  else. Fixed once for `peers`, `stun`, `allowed_ips`, `caps` and
  `headers`.
- **Not fixed, and not ours: `drt turn` answers 400 to a wrong or
  expired credential where RFC 8489 §9.2.4 says 401 with a fresh
  NONCE.** Confirmed twice -- against the `turn` crate's own client,
  which reports `error 400`, and in its `authenticate_request`,
  which builds one `bad_request_msg` and sends it down both the
  unknown-user and the failed-integrity path. 0.17.2 is the newest
  release and carries it. It matters because 401 means
  *authenticate again* and 400 means *your request is malformed*: a
  browser's ICE agent retries the first and gives up on the second,
  so a credential that lapses mid-session takes the allocation with
  it. DRT cannot reach it from outside the crate.
  `doc/TURN-401-Upstream.md` is the brief for filing it, and
  `a_forged_credential_is_refused_with_the_wrong_code_for_now`
  asserts today's 400 on purpose -- that test failing is the signal
  it was fixed upstream.


## [0.5.0rc4] - 2026-09-06 (prerelease)

`v0.5.0rc4` &middot; dv ABI 1 &middot; diluvium `850e00d73220`

The fourth candidate, and the first whose notes about the pump are
true: `rest`, `ssh` and `ssmtp` park a slow call instead of
stalling every instance, which rc1 through rc3 claimed and did
not do. Measured, and kept as a gate. Beside it, diluvium build13
-- regular expressions, a backtick literal and a linear-time
engine, the ask vera filed as §22 -- the asks from discofetch
that a hole punch needs first: `netcheck --json` carrying its
evidence, `--udp-port` measuring the flow that matters, and
`buildinfo` naming the tag a box actually runs -- and five of
vera's: `capabilities/list`, `journal_mode`, credentials by
reference, `Date` and `Message-ID`, and `extra_roots`. Each is
answered by number in `doc/Ask-Discofetch-Reply.md` and
`doc/Ask-Vera-Reply.md`, open ones included.

Tagged at the merge of the branch rather than at the rehearsed cut,
so it also carries what landed in the hours between: the first
Windows artifact (`drt_slim_windows_x86_64.exe`, slim, run through
the examples gate on a Windows runner before upload), a `turn`
block beside `stun` (issue #12), and `drt tunnel --local`, the
program-shaped caller half (issue #13). Each is under Added below.

**Still a candidate**, and now with something to test that is
not the wasm surface: a deployment whose deadlines assumed `rest`
blocks the process is measuring a different system from here on.

Not mirrored, and not `latest`: `install.sh` keeps resolving to
the newest stable release, which is v0.4.2.

### Install

```sh
curl -fsSL https://software.aloecraft.org/releases/diluvium-drt/v0.5.0rc4/install.sh \
  | DRT_VERSION=v0.5.0rc4 sh
```

### Connectors

- `full`: `time`, `fs`, `crypto`, `sql`, `ssh`, `rest`, `ssmtp`, `exec`, `listen`
- `slim`: `time`, `fs`, `crypto`, `listen`
- `wasi`: `time`, `fs`, `crypto`, `sql`, `listen`
- `web`: `time`, `fs`, `crypto`

### Added

- **Regular expressions, from diluvium build13.** A backtick literal
  is a compiled regex -- `` `(\d+)-(\d+)` `` -- and `regex` is the
  library under it, with `find`, `match`, `gmatch`, `gsub` and
  `split` shaped like their `string.*` twins and the pattern first
  in every call. The engine is a Thompson NFA with Pike's submatch
  tracking: linear in the subject, nothing backtracks, and
  backreferences and lookaround are refused by name with the
  reason. In every profile, since it is the language and not a
  capability, and a sealed guest keeps it. Vera's `DRT_ASKS.md`
  §22, whose evidence was a leaf that could not be written.
- **`capabilities/list`.** The menu the C host answers and DRT did
  not: one entry per wired family in the C's shape -- `{name, kind,
  owner, granted, visibility}` -- plus the menu itself, gated on
  `host:capabilities/list` exactly as the C gates it, so an auditor
  granted that and nothing else can report what a swarm reaches
  without reaching any of it. `granted` is asked the way a call
  would ask it, and a family held narrowly (`host:fs/read`) is
  reported reached. Vera §14, and the one thing that turns a typo
  in a JSON root config into something a program can see.
- **`journal_mode` on the `sql` scope.** Applied on open and read
  back, because SQLite answers the pragma with the mode it is *in*:
  a read-only open cannot convert a database and a filesystem that
  cannot lock refuses WAL by answering `delete`, and either is a
  refusal by name rather than a deployment quietly running a mode
  its config does not say. A property of the place, beside
  `access`, which a guest could not set -- the pragma writes and
  answers a row, so `query` and `exec` both refuse it. WAL is what
  two processes sharing one file want and what a Litestream replica
  needs (vera §15).
- **Credentials by reference: `pass_env` on `ssmtp`, `{"env":
  NAME}` for an injected `rest` header.** The mechanism `crypto`'s
  `key_env` already is, so a root config carries the shape and
  never the value and can be read over a shoulder or checked in. Read
  once at startup; an unset variable is a refusal by name there,
  not an AUTH failure at 3am (vera §18).
- **`extra_roots` on the `rest` scope.** PEM files whose
  certificates are trusted *beside* webpki's public roots -- an
  egress proxy's interception CA, typically -- and never instead of
  them: a scope that could narrow the trust store to one certificate
  would be a footgun, and the case that exists is a CA to add.
  Parsed at startup, every certificate checked as a usable anchor,
  so a wrong path or an empty file is refused by name before the
  first call rather than as `tls` on it. Vera §23's first half and
  discofetch §6; the proxy half is open, and named as such in
  `doc/Ask-Vera-Reply.md`.
- **`netcheck --json` carries its evidence.** It emitted `verdict`,
  `why` and `advice` and nothing else -- less than the person got
  from the same run -- so discofetch's punch tool re-implemented
  STUN to recover a port the text already printed. Every line of the
  text form is now a structured pair under `evidence`: the address
  with its CGNAT flag, the v6, the UDP mapping with each server's
  port, the TCP views with `agrees` and `stable`, the inbound
  results; "not measured" is `null` beside its `why`. Under a
  `schema: 1` a script can refuse (discofetch §1, and the schema it
  tracked for later).
- **`netcheck --udp-port N`.** A mapping is a fact about one flow,
  and the probe socket bound an ephemeral port, so the mapped port
  it reported was never the one `udp/51820` would get; on a NAT
  that is not port-preserving the verdict was right about the
  network and wrong about the flow that matters. The flag binds the
  probe to a chosen port; one that cannot be bound is refused by
  name under `udp map`, never quietly replaced (discofetch §2).
- **`buildinfo` names the tag.** Every candidate under 0.5.0
  printed `version: 0.5.0`, so a box could not be asked which one
  it ran, and discofetch pinned the installed tag in a sidecar file
  because the binary would not say. `build.rs` stamps
  `DRT_RELEASE_TAG` from the release workflow's environment;
  `buildinfo` prints `tag: v0.5.0rc4` and `"tag":"v0.5.0rc4"`, or
  no line and `null` for a local build, and the native smoke step
  checks the binary says it back (discofetch §3).
- **`drt` on `wasm32-wasip2`, released as `drt_wasip2.wasm`.** The
  binary itself, built with the `wasi` profile -- `time`, `fs`,
  `crypto`, `sql`, `listen` -- and run under wasmtime with
  `script/drt-wasip2.sh`, which carries the flags the C core's
  `setjmp`/`longjmp` lowering needs. It proves itself the way the
  native legs do and then harder: the examples gate runs through
  the wrapper before the artifact is uploaded.
- **`drt` in a browser, released as `drt_web.tar.gz`.** The `web`
  profile with the C core and wasi-libc linked into one module, so
  it imports nothing but wasm-bindgen's glue -- wasi-libc's
  seventeen syscalls are defined inside it, and `fd_write` reaches
  the same sink the runtime's own output does. The tarball carries
  the module, its glue, and `drt-term.js`/`shell.js`: a host
  constructs its own xterm.js `Terminal`, calls `attach`, and has a
  `$ ` prompt running `drt run`, `drt repl` and `drt buildinfo`.
  The gate is the examples in Chromium, a REPL transcript diffed
  against the native binary's, and a real xterm.js typed into.
- **`drt start` serves from wasmtime.** wasip2 has sockets and no
  threads, so the listener gained a second acceptor: non-blocking
  `std::net`, one state machine per connection, stepped from the
  drive loop. The bridge's contract is unchanged -- one request per
  connection as a message on a queue, headers by allowlist only --
  and `examples/17-serving-http` is the deployment, curl'd both
  natively and under wasmtime.
- **Line editing in `drt repl`, behind the `cli` feature.** History,
  word motions, undo, and Tab whose candidates are the names the
  running instance answers with rather than a list the host
  hard-coded. One editor (`ego-cli`) rather than one per host --
  the same `Session` and the same completer on a tty and in a
  page, where `attach` drives the host's own xterm.js object.
  In `slim` as well as `full`, costing +150 KB and no async
  runtime, because the backend under it blocks on the terminal
  instead of driving an executor; +129 KB in the browser. `drt
  repl` reading a pipe is unedited as before, prompts on stderr,
  and so is `drt repl` under wasmtime, which has no way to ask
  for raw mode.
- **`drt repl --unsafe`, and the swarm exports.** Two things a
  browser host asked for. The flag evaluates with `os`, `io` and
  `require` in scope, which a *language* REPL needs and a sealed
  guest is not given: it lifts the stdlib seal and nothing else,
  so the capability grants and the budget still decide what a
  hostcall reaches, and the banner names what is off rather than
  looking like a sealed REPL. It costs replayability and makes the
  budget approximate. And `DrtSwarm` puts the instances table --
  root, step, the roster, the capability questions, hibernate and
  wake -- beside `DrtTerm`, over the deployment `drt start`
  drives, so a panel driving the C swarm's sixteen entry points
  has twins for them here.
- **`crates/drt-platform`.** The four places DRT touches a platform
  -- clock, entropy, the filesystem, stdio -- behind one seam, so
  nothing above them is target-aware. In a page the clock is
  `web-time`, the filesystem is a `MemFs` the page seeds, and stdio
  is a sink the page installs.
- **A `turn` block beside `stun`, and `drt turn`.** The relay for the
  peers `stun` says cannot punch: ego-transport's TURN server on the
  maintained `turn` crate, verifying coturn's `use-auth-secret`
  scheme byte for byte -- `<expiry>:<principal>` and an HMAC-SHA1
  under a shared secret -- which is what `crypto/turn_credential`
  already minted, so the same secret in both blocks is the whole
  deployment and a credential minted here verifies against coturn
  too. The secret by the same three knobs as `connectors.crypto.turn`
  (`key_file`, `key_env`, `key`); a block with none refuses to bind,
  because a relay with nothing to verify is an open one. Inside
  `drt start` the server reports its counters on a timer and every
  allocation's closing byte count with its principal as it happens,
  which is what makes relay bytes attributable to a name. Proven
  against webrtc-rs's client rather than our own, and the
  connector's credential against the deployment's relay
  (`crates/drt/tests/turn.rs`). discofetch's DRT_ASKS §4, decided
  in issue #12.
- **`drt tunnel <url> --local HOST:PORT`.** The program-shaped
  caller half: a local listener where each accepted connection
  claims one fresh leg through the relay -- N connections are N
  legs, nothing multiplexed over one -- so `ssh/exec` scoped to that
  address, `rest` dialing it, or a desktop client with no
  ProxyCommand support, reach a parked device from inside a
  program, which the stdio half could not give them. A claim the
  relay refuses (the 403 a wrong key or an unknown label gets, or a
  relay that is not there) closes the local connection at once
  rather than leaving a client on a half-open socket; both
  measured. discofetch's DRT_ASKS §11, filed as issue #13, landed
  as filed.
- **A Windows artifact: `drt_slim_windows_x86_64.exe`.** `slim`, for
  x86_64-pc-windows-gnu, cross-built from a Linux runner with
  mingw-w64 the way `doc/Platforms.md` said to rehearse it, and run
  for real on a Windows runner before it is allowed on the release
  page: `--version`, a smoke program, `buildinfo`, then the examples
  gate under Git Bash, byte for byte against the same `expected.txt`
  every other target diffs. The gate found the one difference --
  Windows's C runtime rewrote the C core's `\n` as `\r\n` while
  `println!` did not -- and `stdio::bytes_as_written` fixes it once
  at startup. `full` is not built for Windows: `exec` is unix-only
  and `full` carries aws-lc-sys through russh, the linux aarch64
  problem again.

### Changed

- **`ssmtp/send` answers `message_id`**, minted by the host under
  the sender's domain -- `<secs.nanos.seq.rand@domain>` -- and
  written on the wire, so a reply can thread onto its own message
  and a duplicate on the wire is self-diagnosing: one id twice is
  one send retried, two ids is two sends. Generated rather than
  accepted, for the reason `From` is the scope's: the domain in an
  id should be the deployment's, and an id the host assigns is one
  the guest cannot forge (vera §20, second half). `scope.from`
  must name an `@domain` now, checked at startup.
- **`netcheck`'s help stops describing a deployment** (discofetch
  §7): `--reflect-at` is necessary because one `--reflect` is one
  vantage whatever its name resolves to, not "until a DNS record
  lands"; `--port` is no longer "experimental" with a server "not
  deployed yet", and says why a deployment fact does not belong in
  it; the STUN pair is named by zone.
- **wasm-bindgen `=0.2.114` -> `=0.2.127`, and a workaround
  deleted.** 0.2.114 refused a module carrying the C core's
  `try_table` unless it exported `__instance_terminated`, so
  `drt-web` defined that global itself; 0.2.127 defines it, and the
  definition is gone. The pin could not move earlier because the
  ego crates pinned 0.2.114 and a workspace holds one version --
  they moved, each tagging `pre-wasm-bindgen-0.2.127` at the commit
  before, and DRT followed. Nothing hard-codes the version twice:
  `script/drt-web.sh` and the `browser` job read the CLI's version
  off the crate's pin, so this was one line and the rest followed.
- **`sql` is on `rusqlite 0.40`.** A version bump and no source
  change: the connector uses `Connection`, `OpenFlags`, `ToSql`
  and `types::{Value, ValueRef}`, none of which moved. It matters
  because `libsqlite3-sys` carries a `links` key, so a build can
  hold one SQLite and not two -- which is what stood between DRT
  and an aloelite volume as an `fs` backend (doc/Aloelite.md §4).
- **The drive loop inverted, and the hostcall pump defers.**
  `run`, `repl` and `start` no longer own loops that block:
  `tick()` advances an instance as far as it can and returns what
  the host should do next, and the host owns the sleeping. A
  connector that cannot answer at once is parked in an in-flight
  table and polled on the loop's cadence instead of stalling every
  instance. **From rc4**, and not before it: the pump parks a call
  that can await, and until the drive loops entered a runtime
  (under Fixed, below) no tokio-backed connector could, so the
  three candidates carried this sentence while `rest` went on
  stalling every instance exactly as in v0.4.2.
- The command surface moved from `main.rs` into `drt::cli`, so a
  page parses the same command line the binary parses, with the
  same `--help` and the same exit statuses.

### Removed

- **The browser tier's JS host bridge.** `drt-web` was an `Engine`
  over a JS-hosted interpreter, which was SPEC.md §4's fallback for
  the case where the C core could not be linked into the same
  module. It can, so the fallback is gone rather than kept as a
  second engine path.

### Fixed

- **`ssmtp/send` sent no `Date`.** RFC 5322 §3.6 requires it, and
  its absence is a spam signal to every filter that checks: vera's
  first escalation digest was quarantined for it, then released
  with a `Date` the relay had added -- a repair a strict relay
  refuses and a receiving filter scores. Written from the host
  clock now, in RFC 5322's shape and always `+0000`, without a
  calendar crate (vera §20, first half).
- **`rest`, `ssh` and `ssmtp` stalled every instance for the length
  of a call, in every 0.5.0 candidate, while the notes said they
  parked.** Each begins its call with `Handle::try_current()` and
  takes `own_runtime().block_on(..)` when there is no runtime to
  await on -- and `run`, `repl` and `start` entered none, so there
  never was one, and every call took the blocking arm on the drive
  thread. The deferred pump was right; the reactor was missing.

  Measured before it was believed: a child's three-second
  `rest/get` held its parent's next hostcall for 3004 ms in rc3,
  1 ms in a control with no call, and 1 ms with a runtime entered
  -- with the child's call still completing. The native drive
  loops now enter one before their first tick
  (`crates/drt/src/runtime.rs`): leaked rather than dropped, for
  FM-1's reason, and a no-op in a build carrying no tokio-backed
  connector, which is what the `runtime` feature the three imply
  is for. `crates/drt/tests/start.rs::parking` is the measurement
  kept as a gate, and it fails at 604 ms with the entry removed.

  What this does and does not change. A slow `rest`, `ssh` or
  `ssmtp` call now stalls only the instance that made it. `exec`
  still stalls the loop, because its body is `std::process` and
  has no future to park; that is the next change, not this one.
  And a deployment whose deadlines were sized on the assumption
  that `rest` blocks the process -- vera's are, by its own
  account -- is measuring a different system from rc4 on, which
  is the reason to say so here rather than let it be found.
- **A request arriving before the program declared its queue was
  refused rather than held.** A listener accepts from the moment
  the process binds it, which is before the program has run a line,
  so a request naming a queue the program has not declared yet was
  answered `503 the program declares no request queue` on the spot
  — a definitive answer to a question the deployment had not
  finished hearing. Stepping the root before delivering covered a
  program that declares before its first park and nothing else: one
  that reads config or migrates a schema first parks with the queue
  still absent.

  The wait is now `admit_timeout_ms` on the listener, defaulting to
  two seconds: a request waits for its queue to exist, and past the
  grace the old refusal is still what it gets, because a program
  that has declared nothing by then declares nothing. `0` restores
  the immediate refusal exactly. The connection's own
  `conn_deadline_ms` still bounds everything — a held request whose
  caller has already given up is dropped rather than answered — so
  this adds a wait, never a hang.

  The window is tens of milliseconds and it lands on precisely the
  caller that cannot survive it: one that handshakes **once** at
  startup. Reported (issue #11) against prosody's `mod_rest`, which
  probes its component once and settles on JSON or XML for the life
  of the process, so a 503 in that window left two healthy services
  that never exchanged a message, with nothing in either log to say
  why. The failure is silent by construction, which is why this is
  a fix and not a documented sharp edge.
- **`rest` read past the body it already had, and failed the call
  for how the peer hung up.** A server that closes the TCP
  connection without a TLS `close_notify` -- Amazon Bedrock, and a
  great many others -- made every `rest/get` and `rest/post` against
  it fail with `read: peer closed connection without sending TLS
  close_notify`, with every byte of the body already in hand. The
  read loop ended on EOF rather than on the framing the response
  head declares, so the read that failed was the one *after* the
  last one that mattered: a deployment could not complete one model
  call while `curl` answered 200 to the same request, the same
  token and the same body, seconds apart.

  The loop now stops where `content-length` or the terminating
  chunk says the body ends, and a close without `close_notify` is
  judged rather than raised -- it ends a body the framing says is
  complete, and fails one it says is short, naming what was expected
  and what arrived (`read 5 of 11 bytes, then the peer closed
  without close_notify`) because the error it replaces named neither
  and reads as a broken network. A response framed by the close
  alone is unchanged: the close is its only ending, and telling that
  from a truncation is exactly what `content-length` is for.

  Two things fall out of reading the framing rather than the
  connection. A `content-length` beyond the response-header bound
  still frames the body, where before a long-headed response fell
  back to waiting for EOF; and a server that ignores `connection:
  close` no longer holds the call open until `timeout_ms`.
  Reported as issue #10, which was misdiagnosed twice before it
  landed there -- a TLS-layer error reads as "the connection is
  broken", which sends you to the network and the credentials
  rather than to the client's own read loop.
- The fs connector's jail tests for a root with `has_root` rather
  than `is_absolute`, which `std` answers differently on
  `wasm32-unknown-unknown` -- an absolute path was refused
  natively and by a different rule in a page.


## [0.5.0rc3] - 2026-09-05 (prerelease)

`v0.5.0rc3` &middot; dv ABI 1 &middot; diluvium `f4d52516380c`

v0.5.0rc2 with the listener's startup window closed. **One change
from rc2**, under Fixed below: a request arriving before the
program declared its queue was refused rather than held, which is
a race a deployment can win and not one it can remove.

Cut as a candidate rather than folded into v0.5.0 because the two
candidates before it both carried a bug a consumer found in a day,
and the shape of both was the same -- a refusal that reads as an
answer. This one is worth a consumer's morning before it is worth
a release.

**Still a candidate**, and for rc1's reason, unchanged by either
fix: the wasm surface is what v0.5.0 is for, and no consumer has
built against it yet. Not mirrored, and not `latest`: `install.sh`
keeps resolving to the newest stable release, which is v0.4.2.

### Install

```sh
curl -fsSL https://software.aloecraft.org/releases/diluvium-drt/v0.5.0rc3/install.sh \
  | DRT_VERSION=v0.5.0rc3 sh
```

### Connectors

- `full`: `time`, `fs`, `crypto`, `sql`, `ssh`, `rest`, `ssmtp`, `exec`, `listen`
- `slim`: `time`, `fs`, `crypto`, `listen`
- `wasi`: `time`, `fs`, `crypto`, `sql`, `listen`
- `web`: `time`, `fs`, `crypto`

### Added

- **`drt` on `wasm32-wasip2`, released as `drt_wasip2.wasm`.** The
  binary itself, built with the `wasi` profile -- `time`, `fs`,
  `crypto`, `sql`, `listen` -- and run under wasmtime with
  `script/drt-wasip2.sh`, which carries the flags the C core's
  `setjmp`/`longjmp` lowering needs. It proves itself the way the
  native legs do and then harder: the examples gate runs through
  the wrapper before the artifact is uploaded.
- **`drt` in a browser, released as `drt_web.tar.gz`.** The `web`
  profile with the C core and wasi-libc linked into one module, so
  it imports nothing but wasm-bindgen's glue -- wasi-libc's
  seventeen syscalls are defined inside it, and `fd_write` reaches
  the same sink the runtime's own output does. The tarball carries
  the module, its glue, and `drt-term.js`/`shell.js`: a host
  constructs its own xterm.js `Terminal`, calls `attach`, and has a
  `$ ` prompt running `drt run`, `drt repl` and `drt buildinfo`.
  The gate is the examples in Chromium, a REPL transcript diffed
  against the native binary's, and a real xterm.js typed into.
- **`drt start` serves from wasmtime.** wasip2 has sockets and no
  threads, so the listener gained a second acceptor: non-blocking
  `std::net`, one state machine per connection, stepped from the
  drive loop. The bridge's contract is unchanged -- one request per
  connection as a message on a queue, headers by allowlist only --
  and `examples/17-serving-http` is the deployment, curl'd both
  natively and under wasmtime.
- **Line editing in `drt repl`, behind the `cli` feature.** History,
  word motions, undo, and Tab whose candidates are the names the
  running instance answers with rather than a list the host
  hard-coded. One editor (`ego-cli`) rather than one per host --
  the same `Session` and the same completer on a tty and in a
  page, where `attach` drives the host's own xterm.js object.
  In `slim` as well as `full`, costing +150 KB and no async
  runtime, because the backend under it blocks on the terminal
  instead of driving an executor; +129 KB in the browser. `drt
  repl` reading a pipe is unedited as before, prompts on stderr,
  and so is `drt repl` under wasmtime, which has no way to ask
  for raw mode.
- **`drt repl --unsafe`, and the swarm exports.** Two things a
  browser host asked for. The flag evaluates with `os`, `io` and
  `require` in scope, which a *language* REPL needs and a sealed
  guest is not given: it lifts the stdlib seal and nothing else,
  so the capability grants and the budget still decide what a
  hostcall reaches, and the banner names what is off rather than
  looking like a sealed REPL. It costs replayability and makes the
  budget approximate. And `DrtSwarm` puts the instances table --
  root, step, the roster, the capability questions, hibernate and
  wake -- beside `DrtTerm`, over the deployment `drt start`
  drives, so a panel driving the C swarm's sixteen entry points
  has twins for them here.
- **`crates/drt-platform`.** The four places DRT touches a platform
  -- clock, entropy, the filesystem, stdio -- behind one seam, so
  nothing above them is target-aware. In a page the clock is
  `web-time`, the filesystem is a `MemFs` the page seeds, and stdio
  is a sink the page installs.

### Changed

- **wasm-bindgen `=0.2.114` -> `=0.2.127`, and a workaround
  deleted.** 0.2.114 refused a module carrying the C core's
  `try_table` unless it exported `__instance_terminated`, so
  `drt-web` defined that global itself; 0.2.127 defines it, and the
  definition is gone. The pin could not move earlier because the
  ego crates pinned 0.2.114 and a workspace holds one version --
  they moved, each tagging `pre-wasm-bindgen-0.2.127` at the commit
  before, and DRT followed. Nothing hard-codes the version twice:
  `script/drt-web.sh` and the `browser` job read the CLI's version
  off the crate's pin, so this was one line and the rest followed.
- **`sql` is on `rusqlite 0.40`.** A version bump and no source
  change: the connector uses `Connection`, `OpenFlags`, `ToSql`
  and `types::{Value, ValueRef}`, none of which moved. It matters
  because `libsqlite3-sys` carries a `links` key, so a build can
  hold one SQLite and not two -- which is what stood between DRT
  and an aloelite volume as an `fs` backend (doc/Aloelite.md §4).
- **The drive loop inverted, and the hostcall pump defers.**
  `run`, `repl` and `start` no longer own loops that block:
  `tick()` advances an instance as far as it can and returns what
  the host should do next, and the host owns the sleeping. A
  connector that cannot answer at once is parked in an in-flight
  table and polled on the loop's cadence instead of stalling every
  instance -- which also removes the failure mode
  `doc/Failure-Modes.md` records for `rest`.
- The command surface moved from `main.rs` into `drt::cli`, so a
  page parses the same command line the binary parses, with the
  same `--help` and the same exit statuses.

### Removed

- **The browser tier's JS host bridge.** `drt-web` was an `Engine`
  over a JS-hosted interpreter, which was SPEC.md §4's fallback for
  the case where the C core could not be linked into the same
  module. It can, so the fallback is gone rather than kept as a
  second engine path.

### Fixed

- **A request arriving before the program declared its queue was
  refused rather than held.** A listener accepts from the moment
  the process binds it, which is before the program has run a line,
  so a request naming a queue the program has not declared yet was
  answered `503 the program declares no request queue` on the spot
  — a definitive answer to a question the deployment had not
  finished hearing. Stepping the root before delivering covered a
  program that declares before its first park and nothing else: one
  that reads config or migrates a schema first parks with the queue
  still absent.

  The wait is now `admit_timeout_ms` on the listener, defaulting to
  two seconds: a request waits for its queue to exist, and past the
  grace the old refusal is still what it gets, because a program
  that has declared nothing by then declares nothing. `0` restores
  the immediate refusal exactly. The connection's own
  `conn_deadline_ms` still bounds everything — a held request whose
  caller has already given up is dropped rather than answered — so
  this adds a wait, never a hang.

  The window is tens of milliseconds and it lands on precisely the
  caller that cannot survive it: one that handshakes **once** at
  startup. Reported (issue #11) against prosody's `mod_rest`, which
  probes its component once and settles on JSON or XML for the life
  of the process, so a 503 in that window left two healthy services
  that never exchanged a message, with nothing in either log to say
  why. The failure is silent by construction, which is why this is
  a fix and not a documented sharp edge.
- **`rest` read past the body it already had, and failed the call
  for how the peer hung up.** A server that closes the TCP
  connection without a TLS `close_notify` -- Amazon Bedrock, and a
  great many others -- made every `rest/get` and `rest/post` against
  it fail with `read: peer closed connection without sending TLS
  close_notify`, with every byte of the body already in hand. The
  read loop ended on EOF rather than on the framing the response
  head declares, so the read that failed was the one *after* the
  last one that mattered: a deployment could not complete one model
  call while `curl` answered 200 to the same request, the same
  token and the same body, seconds apart.

  The loop now stops where `content-length` or the terminating
  chunk says the body ends, and a close without `close_notify` is
  judged rather than raised -- it ends a body the framing says is
  complete, and fails one it says is short, naming what was expected
  and what arrived (`read 5 of 11 bytes, then the peer closed
  without close_notify`) because the error it replaces named neither
  and reads as a broken network. A response framed by the close
  alone is unchanged: the close is its only ending, and telling that
  from a truncation is exactly what `content-length` is for.

  Two things fall out of reading the framing rather than the
  connection. A `content-length` beyond the response-header bound
  still frames the body, where before a long-headed response fell
  back to waiting for EOF; and a server that ignores `connection:
  close` no longer holds the call open until `timeout_ms`.
  Reported as issue #10, which was misdiagnosed twice before it
  landed there -- a TLS-layer error reads as "the connection is
  broken", which sends you to the network and the credentials
  rather than to the client's own read loop.
- The fs connector's jail tests for a root with `has_root` rather
  than `is_absolute`, which `std` answers differently on
  `wasm32-unknown-unknown` -- an absolute path was refused
  natively and by a different rule in a page.

### Known issues

- **`rest`, `ssh` and `ssmtp` block the drive loop for the length
  of a call**, stalling every instance in the deployment, exactly
  as in v0.4.2 -- the notes' claim that a slow connector is parked
  was not yet true, because nothing entered a runtime for the call
  to await on. Fixed in v0.5.0rc4.


## [0.5.0rc2] - 2026-09-04 (prerelease)

`v0.5.0rc2` &middot; dv ABI 1 &middot; diluvium `f4d52516380c`

v0.5.0rc1 with `rest` fixed, cut the day the fix landed because
the bug it carries has no workaround: `rest` is how a guest
reaches a model, and a deployment that cannot complete one call
cannot classify, draft, summarize or repair anything. Vera is
deployed, ingesting mail, and was blocked entirely behind it.

**One change from rc1**, under Fixed below. `rest` read a response
body to EOF rather than to the framing its head declares, so every
server that closes without a TLS `close_notify` -- Amazon Bedrock
among them -- failed a call it had already answered in full. The
notes are otherwise rc1's, because the rest of the code is.

**Still a candidate.** The wasm surface is what v0.5.0 is for and
it is still what no consumer has built against; that test is the
one it has not had. Not mirrored, and not `latest`: `install.sh`
keeps resolving to the newest stable release, which is v0.4.2.

### Install

```sh
curl -fsSL https://software.aloecraft.org/releases/diluvium-drt/v0.5.0rc2/install.sh \
  | DRT_VERSION=v0.5.0rc2 sh
```

### Connectors

- `full`: `time`, `fs`, `crypto`, `sql`, `ssh`, `rest`, `ssmtp`, `exec`, `listen`
- `slim`: `time`, `fs`, `crypto`, `listen`
- `wasi`: `time`, `fs`, `crypto`, `sql`, `listen`
- `web`: `time`, `fs`, `crypto`

### Added

- **`drt` on `wasm32-wasip2`, released as `drt_wasip2.wasm`.** The
  binary itself, built with the `wasi` profile -- `time`, `fs`,
  `crypto`, `sql`, `listen` -- and run under wasmtime with
  `script/drt-wasip2.sh`, which carries the flags the C core's
  `setjmp`/`longjmp` lowering needs. It proves itself the way the
  native legs do and then harder: the examples gate runs through
  the wrapper before the artifact is uploaded.
- **`drt` in a browser, released as `drt_web.tar.gz`.** The `web`
  profile with the C core and wasi-libc linked into one module, so
  it imports nothing but wasm-bindgen's glue -- wasi-libc's
  seventeen syscalls are defined inside it, and `fd_write` reaches
  the same sink the runtime's own output does. The tarball carries
  the module, its glue, and `drt-term.js`/`shell.js`: a host
  constructs its own xterm.js `Terminal`, calls `attach`, and has a
  `$ ` prompt running `drt run`, `drt repl` and `drt buildinfo`.
  The gate is the examples in Chromium, a REPL transcript diffed
  against the native binary's, and a real xterm.js typed into.
- **`drt start` serves from wasmtime.** wasip2 has sockets and no
  threads, so the listener gained a second acceptor: non-blocking
  `std::net`, one state machine per connection, stepped from the
  drive loop. The bridge's contract is unchanged -- one request per
  connection as a message on a queue, headers by allowlist only --
  and `examples/17-serving-http` is the deployment, curl'd both
  natively and under wasmtime.
- **Line editing in `drt repl`, behind the `cli` feature.** History,
  word motions, undo, and Tab whose candidates are the names the
  running instance answers with rather than a list the host
  hard-coded. One editor (`ego-cli`) rather than one per host --
  the same `Session` and the same completer on a tty and in a
  page, where `attach` drives the host's own xterm.js object.
  In `slim` as well as `full`, costing +150 KB and no async
  runtime, because the backend under it blocks on the terminal
  instead of driving an executor; +129 KB in the browser. `drt
  repl` reading a pipe is unedited as before, prompts on stderr,
  and so is `drt repl` under wasmtime, which has no way to ask
  for raw mode.
- **`drt repl --unsafe`, and the swarm exports.** Two things a
  browser host asked for. The flag evaluates with `os`, `io` and
  `require` in scope, which a *language* REPL needs and a sealed
  guest is not given: it lifts the stdlib seal and nothing else,
  so the capability grants and the budget still decide what a
  hostcall reaches, and the banner names what is off rather than
  looking like a sealed REPL. It costs replayability and makes the
  budget approximate. And `DrtSwarm` puts the instances table --
  root, step, the roster, the capability questions, hibernate and
  wake -- beside `DrtTerm`, over the deployment `drt start`
  drives, so a panel driving the C swarm's sixteen entry points
  has twins for them here.
- **`crates/drt-platform`.** The four places DRT touches a platform
  -- clock, entropy, the filesystem, stdio -- behind one seam, so
  nothing above them is target-aware. In a page the clock is
  `web-time`, the filesystem is a `MemFs` the page seeds, and stdio
  is a sink the page installs.

### Changed

- **wasm-bindgen `=0.2.114` -> `=0.2.127`, and a workaround
  deleted.** 0.2.114 refused a module carrying the C core's
  `try_table` unless it exported `__instance_terminated`, so
  `drt-web` defined that global itself; 0.2.127 defines it, and the
  definition is gone. The pin could not move earlier because the
  ego crates pinned 0.2.114 and a workspace holds one version --
  they moved, each tagging `pre-wasm-bindgen-0.2.127` at the commit
  before, and DRT followed. Nothing hard-codes the version twice:
  `script/drt-web.sh` and the `browser` job read the CLI's version
  off the crate's pin, so this was one line and the rest followed.
- **`sql` is on `rusqlite 0.40`.** A version bump and no source
  change: the connector uses `Connection`, `OpenFlags`, `ToSql`
  and `types::{Value, ValueRef}`, none of which moved. It matters
  because `libsqlite3-sys` carries a `links` key, so a build can
  hold one SQLite and not two -- which is what stood between DRT
  and an aloelite volume as an `fs` backend (doc/Aloelite.md §4).
- **The drive loop inverted, and the hostcall pump defers.**
  `run`, `repl` and `start` no longer own loops that block:
  `tick()` advances an instance as far as it can and returns what
  the host should do next, and the host owns the sleeping. A
  connector that cannot answer at once is parked in an in-flight
  table and polled on the loop's cadence instead of stalling every
  instance -- which also removes the failure mode
  `doc/Failure-Modes.md` records for `rest`.
- The command surface moved from `main.rs` into `drt::cli`, so a
  page parses the same command line the binary parses, with the
  same `--help` and the same exit statuses.

### Removed

- **The browser tier's JS host bridge.** `drt-web` was an `Engine`
  over a JS-hosted interpreter, which was SPEC.md §4's fallback for
  the case where the C core could not be linked into the same
  module. It can, so the fallback is gone rather than kept as a
  second engine path.

### Fixed

- **`rest` read past the body it already had, and failed the call
  for how the peer hung up.** A server that closes the TCP
  connection without a TLS `close_notify` -- Amazon Bedrock, and a
  great many others -- made every `rest/get` and `rest/post` against
  it fail with `read: peer closed connection without sending TLS
  close_notify`, with every byte of the body already in hand. The
  read loop ended on EOF rather than on the framing the response
  head declares, so the read that failed was the one *after* the
  last one that mattered: a deployment could not complete one model
  call while `curl` answered 200 to the same request, the same
  token and the same body, seconds apart.

  The loop now stops where `content-length` or the terminating
  chunk says the body ends, and a close without `close_notify` is
  judged rather than raised -- it ends a body the framing says is
  complete, and fails one it says is short, naming what was expected
  and what arrived (`read 5 of 11 bytes, then the peer closed
  without close_notify`) because the error it replaces named neither
  and reads as a broken network. A response framed by the close
  alone is unchanged: the close is its only ending, and telling that
  from a truncation is exactly what `content-length` is for.

  Two things fall out of reading the framing rather than the
  connection. A `content-length` beyond the response-header bound
  still frames the body, where before a long-headed response fell
  back to waiting for EOF; and a server that ignores `connection:
  close` no longer holds the call open until `timeout_ms`.
  Reported as issue #10, which was misdiagnosed twice before it
  landed there -- a TLS-layer error reads as "the connection is
  broken", which sends you to the network and the credentials
  rather than to the client's own read loop.
- The fs connector's jail tests for a root with `has_root` rather
  than `is_absolute`, which `std` answers differently on
  `wasm32-unknown-unknown` -- an absolute path was refused
  natively and by a different rule in a page.

### Known issues

- **`rest`, `ssh` and `ssmtp` block the drive loop for the length
  of a call**, stalling every instance in the deployment, exactly
  as in v0.4.2 -- the notes' claim that a slow connector is parked
  was not yet true, because nothing entered a runtime for the call
  to await on. Fixed in v0.5.0rc4.
- **A request arriving before the program declares its queue is
  answered 503 rather than held.** The window is the gap between
  the bind and the program's `queue.declare` — tens of milliseconds
  for a program that declares first, the whole of its boot for one
  that does config or schema work first. It is silent, and it lands
  on a caller that handshakes once at startup and never asks again.
  Until the fix, declare every listener queue in the program's first
  statements. Fixed after this candidate by `admit_timeout_ms` on
  the listener (issue #11).


## [0.5.0rc1] - 2026-09-03 (prerelease)

`v0.5.0rc1` &middot; dv ABI 1 &middot; diluvium `f4d52516380c`

The wasm port, as a candidate: the same code v0.5.0 will carry,
tagged so the work waiting on it can start against a tag rather
than a branch name. The Lab's Terminal and Instances panels and
the diluvium homepage's REPL are the three consumers, and what
they need is `drt_web.tar.gz` and the exports below.

**A candidate, not the release.** Nothing here is known to be
wrong -- the examples gate passes on all three targets and the
browser suite is ten checks -- but no consumer has yet built
against the surface, and the first one to try is the test the
surface has not had. v0.5.0 follows when it has.

Not mirrored, and not `latest`: an `install.sh` still resolves
to the newest stable release, which is v0.4.2.

### Install

```sh
curl -fsSL https://software.aloecraft.org/releases/diluvium-drt/v0.5.0rc1/install.sh \
  | DRT_VERSION=v0.5.0rc1 sh
```

### Connectors

- `full`: `time`, `fs`, `crypto`, `sql`, `ssh`, `rest`, `ssmtp`, `exec`, `listen`
- `slim`: `time`, `fs`, `crypto`, `listen`
- `wasi`: `time`, `fs`, `crypto`, `sql`, `listen`
- `web`: `time`, `fs`, `crypto`

### Added

- **`drt` on `wasm32-wasip2`, released as `drt_wasip2.wasm`.** The
  binary itself, built with the `wasi` profile -- `time`, `fs`,
  `crypto`, `sql`, `listen` -- and run under wasmtime with
  `script/drt-wasip2.sh`, which carries the flags the C core's
  `setjmp`/`longjmp` lowering needs. It proves itself the way the
  native legs do and then harder: the examples gate runs through
  the wrapper before the artifact is uploaded.
- **`drt` in a browser, released as `drt_web.tar.gz`.** The `web`
  profile with the C core and wasi-libc linked into one module, so
  it imports nothing but wasm-bindgen's glue -- wasi-libc's
  seventeen syscalls are defined inside it, and `fd_write` reaches
  the same sink the runtime's own output does. The tarball carries
  the module, its glue, and `drt-term.js`/`shell.js`: a host
  constructs its own xterm.js `Terminal`, calls `attach`, and has a
  `$ ` prompt running `drt run`, `drt repl` and `drt buildinfo`.
  The gate is the examples in Chromium, a REPL transcript diffed
  against the native binary's, and a real xterm.js typed into.
- **`drt start` serves from wasmtime.** wasip2 has sockets and no
  threads, so the listener gained a second acceptor: non-blocking
  `std::net`, one state machine per connection, stepped from the
  drive loop. The bridge's contract is unchanged -- one request per
  connection as a message on a queue, headers by allowlist only --
  and `examples/17-serving-http` is the deployment, curl'd both
  natively and under wasmtime.
- **Line editing in `drt repl`, behind the `cli` feature.** History,
  word motions, undo, and Tab whose candidates are the names the
  running instance answers with rather than a list the host
  hard-coded. One editor (`ego-cli`) rather than one per host --
  the same `Session` and the same completer on a tty and in a
  page, where `attach` drives the host's own xterm.js object.
  In `slim` as well as `full`, costing +150 KB and no async
  runtime, because the backend under it blocks on the terminal
  instead of driving an executor; +129 KB in the browser. `drt
  repl` reading a pipe is unedited as before, prompts on stderr,
  and so is `drt repl` under wasmtime, which has no way to ask
  for raw mode.
- **`drt repl --unsafe`, and the swarm exports.** Two things a
  browser host asked for. The flag evaluates with `os`, `io` and
  `require` in scope, which a *language* REPL needs and a sealed
  guest is not given: it lifts the stdlib seal and nothing else,
  so the capability grants and the budget still decide what a
  hostcall reaches, and the banner names what is off rather than
  looking like a sealed REPL. It costs replayability and makes the
  budget approximate. And `DrtSwarm` puts the instances table --
  root, step, the roster, the capability questions, hibernate and
  wake -- beside `DrtTerm`, over the deployment `drt start`
  drives, so a panel driving the C swarm's sixteen entry points
  has twins for them here.
- **`crates/drt-platform`.** The four places DRT touches a platform
  -- clock, entropy, the filesystem, stdio -- behind one seam, so
  nothing above them is target-aware. In a page the clock is
  `web-time`, the filesystem is a `MemFs` the page seeds, and stdio
  is a sink the page installs.

### Changed

- **The drive loop inverted, and the hostcall pump defers.**
  `run`, `repl` and `start` no longer own loops that block:
  `tick()` advances an instance as far as it can and returns what
  the host should do next, and the host owns the sleeping. A
  connector that cannot answer at once is parked in an in-flight
  table and polled on the loop's cadence instead of stalling every
  instance -- which also removes the failure mode
  `doc/Failure-Modes.md` records for `rest`.
- The command surface moved from `main.rs` into `drt::cli`, so a
  page parses the same command line the binary parses, with the
  same `--help` and the same exit statuses.

### Removed

- **The browser tier's JS host bridge.** `drt-web` was an `Engine`
  over a JS-hosted interpreter, which was SPEC.md §4's fallback for
  the case where the C core could not be linked into the same
  module. It can, so the fallback is gone rather than kept as a
  second engine path.

### Fixed

- The fs connector's jail tests for a root with `has_root` rather
  than `is_absolute`, which `std` answers differently on
  `wasm32-unknown-unknown` -- an absolute path was refused
  natively and by a different rule in a page.

### Known issues

- **`rest`, `ssh` and `ssmtp` block the drive loop for the length
  of a call**, stalling every instance in the deployment, exactly
  as in v0.4.2 -- the notes' claim that a slow connector is parked
  was not yet true, because nothing entered a runtime for the call
  to await on. Fixed in v0.5.0rc4.
- **`rest` fails against a server that closes without a TLS
  `close_notify`.** Every `rest/get` and `rest/post` to such a
  server -- Amazon Bedrock among them -- comes back as `read: peer
  closed connection without sending TLS close_notify`, with the
  whole body already received. There is no workaround from a guest:
  `rest` is how a guest reaches a model, so a deployment on this
  candidate cannot complete one model call. Fixed in v0.5.0rc2
  (issue #10).


## [0.4.2] - 2026-09-03

`v0.4.2` &middot; dv ABI 1 &middot; diluvium `515160f64587`

Local `exec`: the one hostcall family the C host answered and DRT
did not, and the one the instruction budget cannot reach. The
contract is `dhost_exec.c`'s to the sentence, a `.host.lua` saying
`exec = true` loads unchanged, and the scope gains the thing the C
host had nowhere to put: the programs a call may start.

A patch digit for a new connector, by the owner's decision
(`doc/Release.md`): nothing that existed changed, and the check a
package makes is by name against BUILDINFO's connector list, never
against the version. That list is not v0.4.1's -- `full` gains
`exec`, `slim` is unchanged -- so a package declaring
`requires.connectors` with `exec` in it is admissible against the
`full` artifact and refused by name against `slim`.

### Install

```sh
curl -fsSL https://software.aloecraft.org/releases/diluvium-drt/v0.4.2/install.sh \
  | DRT_VERSION=v0.4.2 sh
```

### Connectors

- `full`: `time`, `fs`, `crypto`, `sql`, `ssh`, `rest`, `ssmtp`, `exec`, `listen`
- `slim`: `time`, `fs`, `crypto`, `listen`

### Added

- **`exec/run`, the honest escape hatch.** `{argv, stdin?,
  timeout_ms?, cwd?}` answers `{status, stdout, stderr}`, exactly as
  `host/dhost_exec.c` answers it, so a program written against
  `diluvium-host` runs here unchanged. `argv` is a vector handed to
  exec and never a shell string, so there is nothing a quote can
  escape from; a nonzero exit is an answer, read the way a script
  reads `$?`, and a program that does not exist is `127`. `error` is
  the call's own failure only: the deadline, a cap, a malformed
  request, each in the C host's words.

  Three bounds, all the deployment's, because the instruction
  budget cannot reach a subprocess. `max_timeout_ms` is a ceiling a
  call may ask below and never above; at the deadline the child is
  killed with SIGKILL, and the kill sweeps its whole process group
  on every exit path, so nothing `exec/run` starts outlives the
  call. `max_output_bytes` caps each stream and stdin, refusing
  rather than truncating past it. Both default to the C host's
  numbers.

  And one the C host could not take: `allow`, a list of programs by
  absolute path. A call naming anything else is refused by name and
  never started; an entry that is not there is a refusal at
  startup, by name, like every other unreachable scope. Compared
  after symlinks are resolved on both sides, so `/bin/sh` matches on
  a box where `/bin` is `/usr/bin`. Leave it out and the behaviour
  is the C host's: whatever `PATH` finds.

  `full` only, and not for a dependency -- it links nothing. Off
  until a config names `connectors.exec`, and announced on stderr
  when one does: granting it is leaving the sandbox, and
  GUARANTEES.md's "loud flag" is now a sentence the process prints
  rather than a promise. `examples/16-exec` is the app; `10-ssh-exec`
  no longer claims there is no local exec, and its third run, which
  showed the config being refused, is gone because the config is no
  longer refused.

  Honest about one thing the C host is honest about too: the
  connector answers synchronously, so a running child stalls every
  guest in the deployment until it exits or hits its deadline. Bound
  it tight. The deferred pump planned in `doc/Wasm.md` lifts that
  for every connector at once.

### Changed

- **The connector set grows.** `full` carries `exec`; `slim` is
  unchanged. `drt buildinfo` reports it, so a package's
  `requires.connectors` can name it.


## [0.4.1] - 2026-09-03

`v0.4.1` &middot; dv ABI 1 &middot; diluvium `515160f64587`

`ssmtp/send` threads. A reply can name the message it answers, so a
client files it under that conversation rather than beside it. And
the examples gate passes under its own documented command, which
it did not.

A patch, honestly: the connector set is v0.4.0's, so a package
declaring `requires.connectors` sees nothing new. The call surface
grew by two optional fields and nothing was removed.

### Install

```sh
curl -fsSL https://software.aloecraft.org/releases/diluvium-drt/v0.4.1/install.sh \
  | DRT_VERSION=v0.4.1 sh
```

### Connectors

- `full`: `time`, `fs`, `crypto`, `sql`, `ssh`, `rest`, `ssmtp`, `listen`
- `slim`: `time`, `fs`, `crypto`, `listen`

### Added

- **`ssmtp/send` takes `in_reply_to` and `references`.** A reply had
  no way to say what it answered: the call was `{to, subject, body}`,
  so the only threading a program could do was `Re:` on the subject,
  which is a guess a client may or may not make. `in_reply_to` is
  the parent's `Message-ID` as its header spelled it; `references`
  is the thread, oldest first, and defaults to `in_reply_to` --
  which is what a reply to a thread's first message carries.

  These two are the guest's to set because neither routes: a relay
  reads nothing from them and a client only threads on them. So the
  check is on shape rather than on trust. An id reads `<id@host>`;
  the brackets are supplied when a source such as JMAP strips them,
  and a token that cannot be an id is refused by name and by field.
  A line ending inside either is a **fold**, not an injection: a
  `References` line long enough to have been folded by its sender
  arrives with a CRLF in it, so whitespace separates ids there rather
  than refusing the value, and nothing of the guest's text reaches
  the wire as written -- what follows a fold is one more id inside
  the same header, never a header of its own. Long lists fold at 78
  on the way out, per RFC 5322.

  No other header is the guest's, still. What a message could also
  carry, and the argument for each, is in `doc/Next.md` under
  `ssmtp`: a `Message-ID` the connector mints and returns, `Date`,
  `Auto-Submitted`, `Cc` under the same allowlist -- and `Reply-To`,
  which is the scope's and never the program's.

  `examples/15-sending-mail` sends a third message, a reply, so the
  two lines are on the transcript where a client looks for them.

### Fixed

- **`examples/run-all.sh` broke `13` and `15` under its own documented
  command.** `DRT=../target/release/drt ./run-all.sh` is relative to
  `examples/`, and the runner resolved that to an absolute path for
  `PATH` but left the relative one in the environment -- so the two
  `demo.sh` scripts that honour `$DRT`, running from inside their own
  directories, named a file that was not there. `13` failed by name
  and `15` waited for a relay connection that never came until the
  timeout. The absolute path is exported now, and the fourteen that
  only use `PATH` are unchanged.


## [0.4.0] - 2026-09-02

`v0.4.0` &middot; dv ABI 1 &middot; diluvium `515160f64587`

The capability model made true where it was not, a NAT diagnostic
that finishes, outbound mail, and four ways of being confidently
wrong that this release stopped being.

**The guarantees first.** Budgets did not attenuate at spawn, `sql`
discarded an open transaction in silence, and the no-reactor panic
that shipped an uncallable connector in v0.3.1 had no test that
could fail. Those are promises DRT already made and did not keep,
and two of the three were found twice independently -- once by this
repository's own examples pass, once by discofetch reading the code.
That is the argument for doing them before any feature, and it is
why they are at the top of this list.

**`netcheck` grew the half it was missing and lost four wrong
answers.** It can now ask a reflect edge what it saw, pin a source
port so two vantages are a measurement rather than two numbers, and
probe a port from an edge it has not contacted -- which makes
`direct` reachable for the first time. Along the way it stopped
giving `v6-direct` to networks it had measured nothing about,
stopped calling two ephemeral ports a comparison, stopped calling
two views of one destination an endpoint comparison, and started
saying *why* a measurement is missing. Every one of those was found
by running it on a real network rather than by reading it.

**`ssmtp`**, `rest`'s sibling: a recipient allowlist, and the relay
credential and envelope sender held by the deployment so a program
sends mail without the password and cannot forge its From line.

**The diluvium pin moves to 5.5.1_build12p1**, which v0.4.0rc1
deliberately deferred. It closes FM-2 and the instruction budget
switching itself off; the pcall *loop* remains, and FM-4 says so.

### Install

```sh
curl -fsSL https://software.aloecraft.org/releases/diluvium-drt/v0.4.0/install.sh \
  | DRT_VERSION=v0.4.0 sh
```

### Connectors

- `full`: `time`, `fs`, `crypto`, `sql`, `ssh`, `rest`, `ssmtp`, `listen`
- `slim`: `time`, `fs`, `crypto`, `listen`

### Added

- **`Connector::finish`**, and `Dispatcher::finish` over it. A
  connector holding state that outlives a hostcall says at teardown
  whether that state ended well; each string it returns is one thing
  that did not. Most connectors hold nothing and take the default.

  It exists for `sql` and is written so the next one does not need a
  new seam.
- **`examples/15-sending-mail`.** The `ssmtp` connector as a
  run-through, and the one example whose point is best made by the
  wire rather than the output: the body's lone `.` arrives as `..`,
  and a subject asking to be `From: me@evil.example` lands *below*
  the deployment's real `From:` line. Ships a fake relay so it runs
  with no account and no network.
- **`examples/run-all.sh` skips what a build cannot run, instead of
  failing it.** `cargo build` with no flags is a **slim** binary, and
  eight examples need connectors or verbs slim does not carry -- so
  the obvious invocation failed eight examples at once, each with a
  diff whose real content was "this build does not carry that".

  `meta.json` gains `needs_build`, the runner reads the profile from
  `drt buildinfo`, and a mismatch is a named skip that is never
  counted as a pass -- the same rule `needs_network` already had. It
  also says the command to get the whole set, up front, rather than
  after eight diffs.
- **`drt netcheck --reflect <url>`, repeatable, and a `netcheck`
  cargo feature to carry it.** An edge is asked what it saw over TCP;
  the answer fills the `address` line and one vantage of `tcp map`,
  keyed by the `edge` the edge names itself.

  Its own feature rather than riding `stun`, because asking an edge
  means an HTTP client and a TLS stack and the STUN *server* has no
  business carrying either — the server is what a small deployment
  runs. `full` only, and it adds no new crate: the TLS stack is the
  one `rest` already links. Priced and accepted: a `--features stun`
  build keeps the server and loses the verb.

  **The JSON form, not `?format=addr-port`.** `REFLECT-NAT.md` §5 says
  to key these by the `edge` field and `addr-port` carries no edge —
  it is `ADDRESS PORT` and nothing else. One JSON fetch gives address,
  port and edge together, so it is one request rather than two, and
  two requests would be two connections reporting two source ports.
- **`drt netcheck --port <n>`, experimental, and `direct` is
  reachable at last.** The verdict that requires an inbound connect
  had no flag in v0.4.0 that could produce one. `--port` asks a probe
  edge to connect back to the address it observes and reports
  `connected` / `refused` / `timeout`, against the contract
  `deploy/probe/test-probe.sh` already tests. Repeatable, sequential,
  bounded at 8 — the prober rate-limits per observed address and a
  diagnostic that walks a range is what that limit is for.

  **The client obligation is enforced, not documented.**
  `NETCHECK-SPEC.md` §3: with a prober on both gates, the asymmetry
  that made the probe safe becomes the client's job, because a SYN
  from an address the caller just contacted can traverse the mapping
  the caller's own request created and answer `connected` when
  nothing out there can reach them. So `--probe-at` names a vantage,
  and a probe from an edge this run already used for reflect is
  **refused by name** rather than trusted. `connected` is the only
  result that reaches `direct`, whose advice is "forward the port",
  so a false one is the most expensive answer this tool can give.

  A 429 is silence: rate-limited reads `not measured`, never
  `refused`. And the token is a slot, carried and never parsed — no
  minting exists, and when it does it is one more query parameter
  with the response shape unchanged, so a parser for it would only
  couple DRT to a format discofetch may rotate.

  Experimental because the server half is not deployed: the prober is
  not on gate2 yet.
- **`rest` sent no `User-Agent`, which Cloudflare blocks.**
  `api.discofetch.net` is behind Cloudflare, whose rule 1010 refuses
  unidentified client signatures — so a guest calling that API got an
  error page rather than an API, from a connector that had said
  nothing about itself. It now sends `drt/<version>` when nobody
  named one, and a guest or an operator naming their own still wins:
  this only fills the silence.
- **`drt netcheck --reflect-at <address>`**, repeatable: ask
  `--reflect` at an address rather than at the one its name resolves
  to, keeping the name in `Host`. `curl --resolve` by another name.

  It exists because the design is one name discriminated by
  `observed.edge` and discofetch is deliberately holding the second A
  record until the measurement is trusted — so today gate1 answers
  `reflect.discofetch.link` and gate2 is reached by naming its
  address. When the record lands the flag stops being needed and
  nothing else changes.
- **`--reflect` asks every address a name resolves to**, because
  that is what a vantage is. `NETCHECK-SPEC.md` §2, corrected 31 Aug:
  *"One name, two A records. The client resolves
  `reflect.discofetch.link`, connects to each returned address from
  the same local port with the same `Host`, and reads `observed.edge`
  to know which vantage answered."* Taking only the first address --
  which this did -- asks one vantage and calls it the set.

  And the comparison keys on the **destination**, not the edge name.
  Two vantages can share a name: the same section's cheap intermediate
  is *"a second listen port on gate1 for the same reflect path"*, and
  both ports answer `edge: "gate1"`. Keying on the name would refuse
  that measurement — which means the TCP half is not blocked on a
  second machine at all.
- **`--pin-source-port`, which is what makes two vantages a
  measurement.** `REFLECT-NAT.md` §5 defines the TCP mapping test as
  *"same-local-port connections to reflect through both edges"*, and
  nothing in the tree could bind an outbound source port. Now the
  first fetch reports the ephemeral port it took and every fetch after
  it leaves from that one.

  **It needed no new dependency.** The work was sized against adding
  `socket2`; `tokio::net::TcpSocket` binds and sets `SO_REUSEADDR`
  natively and tokio is already here, so the answer was a smaller
  change than the question.

  Off by default, and it degrades to honesty rather than to a guess:
  a bind that fails is reported (`could not leave from port N`) rather
  than silently falling back to an ephemeral port, and one edge that
  does not answer drops the whole run back to "not a comparison"
  instead of leaving half of one. The verdict label carries its
  caveat — `independent (pinned source port, sequential)` — because
  `SO_REUSEADDR` permits reuse and not two concurrent connections, so
  the fetches are sequential and a NAT may rebind between them.

  Nothing measures anything until there is a **second reflect
  vantage**, which is discofetch's gate2, a box not yet bought.
  This is the DRT half, finished and tested against two local edges
  that echo the source port they saw.

  With one edge it still answers a question worth asking first: name
  that edge **twice** and the run says whether the NAT held its
  mapping across two sequential connections. If it did not, the
  two-edge comparison can never answer `independent` whatever the NAT
  really does — so a second vantage would buy nothing, which is worth
  knowing before buying a box.
- **`tcp_agrees()` called two views of ONE edge an
  endpoint-comparison.** Endpoint-independent means the same external
  port regardless of *destination*, and two connections to one
  destination reusing a mapping is what every NAT does — symmetric
  ones included. So `--reflect URL --reflect URL`, one name typed
  twice, answered `independent`: a symmetric NAT told that it punches,
  which is the most consequential wrong answer this tool can give,
  reached by an obvious command.

  The comparison now requires two *distinct* edges. The same-edge run
  is not discarded but renamed: it measures whether the mapping held,
  which is the precondition for the two-edge test ever working.
- **`tcp_agrees()` called two vantages a comparison, which they are
  not.** Each reflect fetch is its own TCP connection with its own
  ephemeral source port, so two edges report two different ports on
  *every* network — and the old method read that as `Some(false)`,
  "per-destination": a confident statement about a NAT built on
  nothing, in the module whose first premise is that it does not do
  that. Measured live: two fetches to the same edge answered ports
  3075 and 56304.

  It now answers `None` unless the views came from one pinned source
  port, which nothing yet sets, and the evidence line says
  `(separate connections, so separate source ports; not a
  comparison)` rather than naming a mapping. `REFLECT-NAT.md` §5 is
  explicit that the measurement is *"same-local-port connections to
  reflect through both edges"*; pinning one needs `socket2` and is
  `doc/Next.md`'s.
- **The `ssmtp` connector: `host:ssmtp/send`.** `rest`'s sibling, and
  built as one -- `rest`'s scope is an origin allowlist, this one is a
  recipient allowlist, `@example.com` or an exact address, refused by
  name. `full` only, on `rest`'s argument and for `rest`'s reason: it
  links the same TLS stack and adds no new dependency to the profile.

  It carries the part of `rest` worth having. The relay credential and
  the envelope sender live in the scope, so **a program sends mail
  without ever holding the password and cannot forge its From line**.
  That is the argument for this being a connector rather than
  something a guest reaches through `rest`, and it is the whole reason
  it exists.

  Modelled on discofetch's `deploy/mail/df-mail-puller`, which exists
  because "a guest has no SMTP": same relay options, same STARTTLS
  default, same 587, so a deployment can move from that daemon to this
  without re-learning its relay.

  Three-quarters of the work is the part that is not about
  capabilities at all, and each is a test:

  - **Header injection** — a CR or LF in `to` or `subject` ends the
    header and starts whatever came next: a second `Bcc:`, a forged
    `From:`. Refused by name rather than escaped, because a header
    value that wanted a newline wanted something else.
  - **Dot-stuffing** — a body line of exactly `.` ends DATA, so
    without it a guest closes the message early and has the rest of
    its body read as SMTP commands. Bare LF is normalised to CRLF in
    the same pass.
  - **AUTH before TLS** — a scope naming a user with `starttls: false`
    is refused *at startup*. AUTH PLAIN is base64, not encryption, and
    a deployment that would put a password on the wire should not
    discover that at 3am.

  `doc/Next.md` had this as one of four "scopes that decide at call
  time" and that grouping was wrong: a recipient allowlist answers
  *where*, once, at startup, exactly as every scope DRT already had.
  It needed none of the shared-predicate work the other three still
  want.
- **`drt buildinfo` reports the embedded diluvium revision.** It was
  in `BUILDINFO.txt` only -- a sidecar the release workflow writes by
  grepping `Cargo.lock` -- so a binary someone copied off a machine
  could not say which language core was inside it, and a package's
  `requires.diluvium` had nothing in the artifact to check against.
  `doc/Release.md`'s rule is that the compatibility fact travels with
  the bytes, and a fact in a file *beside* the bytes does not.

  Stamped at build time from the lockfile (`crates/drt/build.rs`),
  `unknown` for a build that does not pin diluvium by revision. The
  release workflow now reads it off the artifact like every other
  BUILDINFO field, with the lockfile grep kept as the fallback.

  A **revision**, deliberately, not a version. The core exposes no
  version string at runtime; and the distinctions that have actually
  mattered here -- FM-2 present or fixed, the budget escape open or
  closed -- separate `build12` from `build12p1`, which any semver
  comparison treats as equal because it ignores build metadata. A
  version field would be a field nothing could check.
- **`connectors/ssh` has tests.** It had none, which is how a
  connector that could not answer a single call shipped in v0.3.1 and
  went unnoticed for three days. Five now: scope validation by name,
  the unknown verb, and both halves of FM-3.

### Fixed

- **The `rest` connector handed chunked responses to the guest as
  framing.** `exchange` read to EOF and took everything after the head
  verbatim, so a `transfer-encoding: chunked` response arrived as

      5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n

  where the body was `hello world` — and it was answered `ok`. The
  same silent-corruption shape as the SQL transaction bug: every layer
  above believes the reply.

  Not an exotic path. A server may choose chunked for any response and
  it is the only way to answer without knowing the length in advance,
  which is what nginx does for anything dynamic. `connection: close`
  is why it went unnoticed — read-to-EOF terminates, so all the bytes
  arrive and only their framing is wrong.

  The decoder refuses a frame it cannot read rather than salvaging
  it: a half-decode answered `ok` would be the same bug wearing a
  different hat. Reproduced against a real socket before the fix, and
  pinned by tests covering extensions, upper-case hex sizes, trailers
  and five malformed frames.
- **`netcheck` threw away the address STUN gave it, so the CGNAT rule
  could never fire.** `detect_mapping` returns each probe's reflexive
  address and only `.port()` was kept. `observed_address` stayed
  `None`, the evidence line read "no reflect edge answered" while a
  STUN server had just answered exactly that question — and
  `is_cgnat()` reads `observed_address`.

  CGNAT is the rule that outranks every other in the table, so in the
  only configuration this build supports it could not fire at all: a
  machine behind a carrier NAT with an endpoint-independent mapping
  was told `punchable`, which is the most consequential wrong answer
  this tool can give. The whole table is ordered around that rule.

  The address is now taken from STUN when every probe agrees, and
  only then — two servers reporting different addresses means
  different egress paths, and picking one would be a guess. A reflect
  edge still wins where both exist, because it sees the TCP path too.

  The practical consequence: one two-server run now answers "is this
  network behind CGNAT", with no reflect edge and no TLS stack.
- **`netcheck`'s exit status called a run successful when nothing had
  been asked of the network.** The rule was "fail only if there is no
  UDP mapping *and* no routable v6" -- but `routable_v6()` reads the
  routing table and sends nothing, so a machine holding a v6 address
  whose STUN probes all failed exited 0 with every packet-costing
  evidence line reading `not measured`. The exit status is what a
  script reads.

  It now turns on `probed_anything()`: a UDP mapping, an observed
  address, or an inbound result. `v6-direct` still exits 0, because
  reaching that verdict requires v4 measured and ruled out, and that
  costs a packet.
- **`netcheck` said `not measured` for a failed UDP probe and never
  why.** The error from `detect_mapping` was discarded at the call
  site, so a run against two real STUN servers that answered nothing
  rendered identically to a run with no servers named. Four problems
  with four different fixes -- servers down, name unresolvable, UDP
  blocked on the path, one server given -- looked the same.

  The reason now rides in the evidence line. This is the difference
  between a diagnostic and a shrug, on the one measurement the
  verdict actually turns on.
- **`netcheck` gave `v6-direct` on a network it had measured nothing
  about, and let an inference override a measurement.** Found by
  running the examples on a machine with routable IPv6 — the tree
  being corrected by a network rather than by an argument, which the
  module header says is how it will go wrong first.

  Two faults in one rule. It sat **above** the decisive UDP read, so
  a machine whose UDP mapping measured `independent` — punchable,
  measured, over v4 — was told to use IPv6 instead. `routable_v6`
  reads the routing table and sends nothing, so v6 reachability is
  never measured here at all, and a routable address behind a v6
  firewall is ordinary on consumer gear.

  And its v4 half asked `!has_public_v4()`, which answers `false`
  when no address was observed — so "no reflect edge answered" was
  read as "IPv4 is hopeless", and the tree gave its most specific
  verdict about a network it knew nothing of. Not measured is not a
  finding; that is the one rule this module has.

  The rule now sits below `punchable` and above `relay`, and asks
  `v4_ruled_out()`: an address that came back and is unreachable, or
  a mapping that came back symmetric. With nothing measured the
  verdict falls through to `relay`, which works everywhere.
- **Budgets attenuate at spawn, in both the ways they did not.**
  `Budget::fits_within` and `InstanceConfig::check_attenuation` were
  written, correct, tested, and called from nowhere; `do_spawn` took
  the requested budget verbatim. A child could grant itself more
  instructions and more memory than its parent held. It is now
  refused by name -- `denied`, a reply rather than a fault, the same
  shape as a capability the parent does not hold.

  The second way is the one nobody had named, and it was the cheaper
  escape of the two because it took no intent at all: a child that
  stated *no* budget got `Budget::default()`, which is unlimited,
  under a bounded parent. `budget = nil` is what a spawn request
  looks like when nobody thought about it. An unstated bound now
  resolves to the parent's ceiling, which is what `fits_within`
  always claimed it meant, and a half-stated budget inherits the half
  it did not name.

  `08-spawn-and-hibernation` teaches "a child holds a subset of its
  parent's grants and nothing more". That sentence is now true of
  budgets as well as capabilities.
- **`sql` no longer discards an open transaction silently.** A
  program that opened a transaction and exited without committing got
  `ok` on every call, saw its own writes in-process, and lost them at
  exit with no error and exit 0.

  The connector now rolls back **explicitly**, names the database,
  and the process reports non-zero. SQLite would roll back anyway on
  teardown, so no outcome changes -- what changes is that the outcome
  no longer depends on a connection drop nobody here controls, and
  that the loss is *said*. A silent rollback and an accidental commit
  are both ways leaving it implicit can fail, and only one of them is
  recoverable.

  `drt start` does this as well as `drt run`, at both the places its
  swarm drains. That is the shape a fetchpoint actually runs in, and
  the one where an abandoned transaction is likeliest and least
  visible.

  Note what was **not** wrong, since the ask was written believing
  otherwise: `begin`, `commit` and `rollback` work, and a committed
  transaction survives. The module header saying "autocommit only"
  was the false part, and it is gone.
- **FM-3 is named, and both connectors that had it are covered.** A
  connector reaching `tokio::net` or `tokio::time` under
  `pollster::block_on` panics with "there is no reactor running" --
  `rest` in 0.4.0, `ssh` in v0.3.1, the same bug twice.

  Both fixes were already in; what was missing was any test that
  could fail. Every existing connector test was a `#[tokio::test]`,
  so all of them ran in the one configuration where the bug cannot
  appear -- `rest` had twenty-four. Both connectors now carry a plain
  `#[test]`, and both were confirmed to fail with the fix reverted
  rather than assumed to.

  The subtlety is recorded because the first attempt got it wrong:
  dialing a *closed* port does not reproduce this. The connection is
  refused immediately, the future never pends, and the timeout never
  arms its timer. The test needs something that actually waits.

### Known issues

- **The diluvium pin moves to 5.5.1_build12p1**, which is what
  v0.4.0rc1 deliberately deferred. It carries both upstream fixes
  this repository was waiting on: FM-2's data race (`src/dsync.h`,
  build12) and the instruction budget being switched off by its own
  first firing (`src/dv.c`, build12p1).

  Verified rather than assumed, twice: the whole gate was run against
  this revision before the bump was taken, and the two-line escape
  that ran unbounded on `f137b30` now exits 1.

  **`drt-swarm`'s creation mutex could now be removed** — that was
  always the stated condition, and `grep -A2 'name = "diluvium"'
  Cargo.lock` now shows build12p1. It is kept for this release
  anyway: removing a mitigation in the same change that moves the pin
  it mitigates leaves nothing to compare against if a crash returns.
  The comment at the lock says the condition is met.
- **A guest can hang the whole deployment (FM-4).** One line, needing
  no capability:

      while true do pcall(function() while true do end end) end

  Under `drt start` the deployment freezes -- not the child pinned
  and the rest running, but nothing running: no other instance steps,
  no listener is served. Measured, with the control case (the same
  child without the `pcall`) stopped by its budget in milliseconds.

  The pin now carries build12p1, which fixes the *accounting* half
  -- the hook stays armed, so an escaped instance can no longer
  report perfect health while running on -- and each catch still
  buys `DV_HOOK_STEP` instructions, so a loop of catches is still
  unbounded. Verified against the pinned build.

  DRT cannot close this from here: `dv.h` exposes no interrupt, the
  one hook slot is the budget's, and a CPU-bound guest never returns
  to the host for `dv_exceeded()` to be acted on. The fix is a
  core-file patch upstream. `doc/Failure-Modes.md` FM-4 has the
  operational answer, which is not `Restart=always` -- the process
  never dies -- but a liveness watchdog, and one process per tenant
  you do not trust.
- **The instruction budget is still escapable, and the pin is still
  pre-build12.** Both carried forward from v0.4.0rc1 unchanged; see
  that entry. The budget escape is upstream (`src/dv.c:219`);
  `build12p1` fixes the single-catch case and not the looping one.
- **`crypto/random` is not answered with no config**, and **wasm32 is
  not in the release matrix**, and **`drt ps` is a stub**. All
  unchanged from v0.4.0rc1.

### Upgrading

Two behaviour changes can turn a previously-zero exit non-zero, both
deliberately:

A spawn naming a budget larger than its parent's is now `denied`
rather than granted. If a supervisor relied on that, it was relying
on the bug -- but it will see a refusal it did not see before.

A program that leaves a SQL transaction open at exit now fails. It
was already losing the writes; it just was not told.


## [0.4.0rc1] - 2026-09-01 (prerelease)

`v0.4.0rc1` &middot; dv ABI 1 &middot; diluvium `f137b308c4dc`

Outbound HTTP from a guest, a NAT diagnostic, and a set of examples
that found a bug in the first of those before anyone shipped it.

**A candidate, not the release.** It is cut so downstream work can
start against something with a tag rather than a branch name, and
it is cut *on the diluvium pin the examples were verified against*
-- `f137b30`, which is pre-build12. Taking the bump and shipping in
one move would mean publishing a set of examples nobody had run the
gate against on those bytes. 0.4.0 proper takes build12 and re-runs
the gate; that is the only difference planned between this and it.

Numbered 0.4.0 rather than 0.3.2 because the connector set changed:
`rest` is new, so `profile.full.connectors` in BUILDINFO is not what
v0.3.1's was, and a package declaring `requires.connectors` is checked
against that list by name. `netcheck` is a new verb on the same
argument.

### Install

```sh
curl -fsSL https://software.aloecraft.org/releases/diluvium-drt/v0.4.0rc1/install.sh \
  | DRT_VERSION=v0.4.0rc1 sh
```

### Connectors

- `full`: `time`, `fs`, `crypto`, `sql`, `ssh`, `rest`, `listen`
- `slim`: `time`, `fs`, `crypto`, `listen`

### Added

- **The `rest` connector: `host:rest/get` and `host:rest/post`.**
  The guest surface is diluvium's, from
  `plugins/rest/rest.plugin.json`, so a program written against
  `diluvium-host` runs unchanged — same calls, same shapes, and the
  same bounds read out of `rest_plugin.c` rather than picked.
  Redirects are not followed, because the C plugin does not follow
  them.

  Unlike the C host's out-of-process plugin, this takes a **scope**:
  an origin allowlist, checked against the URL *and* against the
  resolved address before connecting, since an allowed name that
  resolves into private space is the DNS rebinding shape. An allow
  entry may also carry `headers`, which the connector injects and the
  guest can neither set nor read — so an app calls an authenticated
  API without the program ever holding the credential — and
  `allow_headers`, which when present is the exhaustive set the guest
  may set on that origin.
- **`drt netcheck`.** One of four verdicts — `direct`, `v6-direct`,
  `punchable`, `relay` — with the measurements that produced it, per
  discofetch's `doc/NETCHECK-SPEC.md`. The verdict tree is a table
  rather than nested branches, because it is the part that will be
  wrong first when real home networks surprise us.

  The decisive measurement is the UDP mapping across two STUN
  servers, never the TCP one. A NAT can be endpoint-independent for
  TCP and symmetric for UDP, and reading the verdict off the TCP
  columns would be confidently wrong on exactly the networks where
  this matters most.

  Reflect and the prober — the edges' half — are not implemented
  here; the inbound test reports "not measured" until they exist.
- **`examples/`, a run-through that is also a gate.** Seventeen
  self-contained directories, each run from inside its own folder,
  each carrying an `expected.txt` captured from a real run, and
  `run-all.sh` to diff them. One needs the open internet and is
  skipped unless `--net` says otherwise; a skip is reported as a skip
  and never as a pass. The point of the gate is that this
  repository's own traps list says to re-run the examples when config
  parsing changes — now something does.
- `CHANGELOG.yaml` and `script/changelog.py`, ported from diluvium's, with the release body and the mirror's `changelog.json` generated from one source. CI fails if they drift.
- `doc/Editors.md` (how to get `.dlua` recognised, and why GitHub cannot match the editor extension) and `.gitattributes` mapping `.dlua` to Lua.
- `doc/Next.md`: the deferred work, sized against the code rather than estimated.
- `doc/Verification.md`: what the examples gate cannot reach -- the runs that need a real network, a second machine or a reachable sshd -- written for whoever has one.
- `doc/Ask-0.5.0-Reply.md`: the reply to discofetch's 0.5.0 ask, with the two `reported` findings reproduced and the three decisions DRT needs before starting.

### Changed

- **`drt run` no longer exits 0 for a program that escaped its
  instruction budget.** A guest can catch exhaustion with `pcall` and
  keep running (see known issues); until now `drt run` reported
  success for that, which made it the only place in DRT that hid it
  — `drt start` has always classified such a stop as `exceeded`.

  It is not enforcement and does not pretend to be: the program has
  already run. It is the difference between a budget that was escaped
  and a budget that was escaped silently, and a supervisor can only
  act on the second kind if something says so. A program that stays
  inside its budget is unaffected.

### Fixed

- **The `rest` connector panicked under `drt run`, and never shipped
  that way.** `drt start` drives connectors on a tokio runtime;
  `drt run` uses `pollster::block_on`, which carries no reactor, and
  every socket call needs one. A URL the allowlist *permitted* died
  with "there is no reactor running" and exit 101 — while every
  refusal worked, because refusals are decided before a connection is
  attempted. Found by writing `examples/05` against the connector, in
  the same release that introduced it. The connector now carries its
  own runtime for callers that have none, leaked rather than dropped
  for FM-1's reason.
- **`netcheck` advertised a flag the binary does not accept.** The
  evidence block printed `inbound  not tested (no --port given)`,
  and there is no `--port` in any build -- which also makes
  `direct`, the verdict that requires an inbound connect,
  unreachable from the CLI. It now reads `not measured (no inbound
  test in this build)`, which is true. The flag itself arrives with
  the reflect edges; `09-netcheck` already said so and the program
  now agrees with the example.
- `release.yml`'s publish job copied `install.sh` from one directory above the workspace, which does not exist. Under `set -eu` that failed the step and took the whole publish with it. Never caught because `publish` is the one job a rehearsal does not execute.

### Known issues

- **The embedded diluvium has the FM-2 data race.** This release pins
  `f137b30`, and diluvium 5.5.1_build12 (2026-09-01) names that
  revision and earlier as affected. DRT mitigates it by serialising
  instance creation behind a mutex in `drt-swarm`, so DRT's own
  exposure is closed; anything else embedding this revision is not.
  The pin bump is the real fix, is deliberately not taken in a
  candidate, and is the first thing 0.4.0 does. The mutex stays
  until it lands -- `crates/drt-swarm/src/engine.rs` carries the
  removal condition at the lock, so nobody has to rediscover it.
- **Budgets do not attenuate at spawn.** `Budget::fits_within` and
  `InstanceConfig::check_attenuation` (`crates/drt-config/src/lib.rs:69,114`)
  are written, correct and tested, and are called from nowhere else
  in the workspace. A child takes the budget it names, so it can
  grant itself more instructions and more memory than its parent
  holds. Capabilities attenuate; budgets do not.
  `08-spawn-and-hibernation` teaches "a child holds a subset of its
  parent's grants and nothing more", which is true of capabilities
  and false of budgets. Found independently by discofetch and by
  this repo's own examples pass.
- **A guest can switch its instruction budget off, permanently, in
  two lines.** `pcall` around a loop catches budget exhaustion as an
  ordinary Lua error; the budget never fires again for the life of
  the instance, and `drt run` still exits 0. Measured: exhaustion at
  ~250k steps under a 1,000,000 limit, then an unbounded loop still
  running when killed at 20 s.

  The cause is upstream, at the pin and in diluvium `main` alike:
  the instruction hook (`src/dv.c:219`) clears itself before raising
  -- "once is enough; the error is on its way" -- so a caught error
  leaves nothing armed. **build12 does not fix this**, and it cannot
  be closed from the host side: a CPU-bound loop never returns to
  the host, so there is no resume for `dv_exceeded()` to refuse.
  `doc/Ask-0.5.0-Reply.md` §1.2 is the brief.

  What this release does do is stop hiding it: `drt run` reports a
  non-zero exit for a program that escaped, so a supervisor sees an
  escape rather than a success. That is all a host can do from
  outside the VM.
- **SQL discards an open transaction at exit, silently.**
  `begin`/`commit`/`rollback` do work -- they pass through to SQLite
  on a held connection, and a committed row survives. But a program
  that opens a transaction and exits without committing gets `ok` on
  every call, sees its own write in-process, and loses it on exit
  with no error and no non-zero status. Correct SQLite behaviour on
  a dropped connection; the wrong contract for a durable tier. The
  connector's "autocommit only" header comment is the part that is
  wrong, not the code.

  Decided for 0.4.0, recorded in `doc/Ask-0.5.0-Reply.md` §3.1: the
  connector rolls the transaction back **explicitly**, names it, and
  the instance stops non-zero. The explicit rollback is the point --
  SQLite would roll back anyway on teardown, but leaving it implicit
  makes the outcome depend on a connection drop nobody here controls,
  and an accidental commit is the one failure that is not
  recoverable.
- **No `exec`.** DRT has no local process execution at all — no
  `std::process::Command` anywhere. `exec/run` answers denied and a
  config wiring `connectors.exec` is refused at load. `ssh/exec` runs
  commands on a *remote* host. See diluvium's `doc/DRT.md`.
- **`crypto/random` is not answered with no config**, although
  `doc/HostBaseline.md` names it one of three families every DRT host
  must answer or deny by name. `CryptoScopeType` requires a signing
  key even for the keyless calls, so an unscoped crypto family
  answers nothing. Two deliberate decisions in conflict; unresolved.
- **wasm32 is not in the release matrix.** `drt-web` now has a
  wasm-bindgen export layer and a browser test suite on a branch, but
  the connector/pump layer does not exist, so a program can run and be
  driven in a page and cannot reach `host.fs` or `host.time`.
- **`drt ps` is a stub**, and **the REPL has no line editor**.
- **Budgets bound the VM, not the deployment**: no wall-clock bound, no cumulative spawn bound. `doc/Next.md` sizes both.

### Upgrading

Nothing here removes or renames a surface. `rest` and `netcheck` are
additive and reach nothing unless a config wires them: `rest` answers
no call at all without a scope granting origins, and an empty
allowlist is a startup refusal rather than a runtime surprise.


## [0.3.1] - 2026-08-31

`v0.3.1` &middot; dv ABI 1 &middot; diluvium `f137b308c4dc`

STUN, the C host's `access` spelling, and two named crashes.

Tagged the same day v0.3.0 shipped and published three days later,
after a repository ruleset on `v*` refused the workflow's App token
with a 403 and the release had to be created by hand.

### Install

```sh
curl -fsSL https://software.aloecraft.org/releases/diluvium-drt/v0.3.1/install.sh \
  | DRT_VERSION=v0.3.1 sh
```

### Connectors

- `full`: `time`, `fs`, `crypto`, `sql`, `ssh`, `listen`
- `slim`: `time`, `fs`, `crypto`, `listen`

### Added

- **STUN.** `drt stun` serves RFC 5389 binding requests, a `stun`
  config block configures it, and inside `drt start` the same server
  reports its counters to the root program. Two servers on separate
  addresses is what makes mapping classification available at all:
  one vantage says what one vantage saw, and it takes two to know
  whether the mapping *changed*.
- `drt buildinfo --json`, and a `wasm` job in CI that compiles `drt-web` for wasm32 on every push.
- `install.sh` ships as a release asset, so the one-liner has a URL that exists without waiting on server-side work.
- `doc/HostBaseline.md`: the families any DRT host must provide or stub, measured against both hosts rather than reasoned about.
- `doc/Failure-Modes.md`, and `doc/FM-2-Upstream.md` — the brief for fixing FM-2 in diluvium.

### Changed

- **`access` is `read`, not `readonly`** — a compatibility fix, and
  the reason this release is not optional for anyone running the C
  host's configs. `dhost.c` accepts exactly `"read"` or
  `"readwrite"`; DRT accepted `"readonly"` and *refused* `"read"`, so
  an existing discofetch config failed DRT's parse and crash-looped
  under the deploy chain check.
- `BUILDINFO.txt` now says what a binary carries: `dv_abi` (promised since v0.1.0 and never kept) and the connector set per profile, both read out of the artifact by `drt buildinfo` rather than guessed in YAML.
- The README leads with a download that works today. The documented mirror URL 404s — the mirror never grew the `drt` namespace — and a doc that promises a 404 is how that went unnoticed.
- `install.sh` verifies both sources; a mismatch refuses, a missing sums file warns. `DRT_MIRROR` takes `file://` URLs, which is the air-gapped install with no new code.
- `examples/hello.dlua` rewritten against `host.*`, printing byte-identical output to the fifteen-line queue-boilerplate version it replaces. The old one is kept as `examples/by-hand.dlua`.

### Fixed

- **FM-1: a use-after-free in tokio runtime teardown.** `drt relay`,
  `drt stun` and `drt tunnel` dropped a `Runtime` on the way out,
  which races a parked blocking worker's wakeup into a freed
  `Condvar` in tokio 1.53.1. They leak it now.
- **FM-2: a data race in diluvium's continuation registries.**
  `diluvium_shim_addcont` appends to a process-global array with no
  synchronisation, so two threads calling `dv_new` at once can leave
  a slot whose name is NULL and the next scan segfaults in `strcmp`.
  DRT now serialises instance creation behind a mutex. The real fix
  is upstream and is not in this release; DRT's shipped exposure was
  nil either way, since `run`, `start` and `repl` create instances
  only on the drive-loop thread.
- **A relay-only deployment burned a whole core.** With no HTTP listener the drive loop's idle sleep became a spin — 99.7% CPU, forever, on exactly the rendezvous config `examples/rendezvous` documents. 3.0% now.
- The shipped `examples/deployment.json` did not load: the `access` fix above missed the one config file a new user copies. Found by running it rather than reading it.
- Linux non-x86_64 refuses by name in `install.sh` instead of downloading the x86_64 static binary and failing the `--version` guard.
- `doc/Browser.md`'s export table listed fifteen functions and omitted `release`.

### Known issues

- **The embedded diluvium has the FM-2 data race, and this release is
  published.** v0.3.1 pins `f137b30`; diluvium 5.5.1_build12 names that
  revision and earlier as affected. A host that creates instances on
  more than one thread can die in `strcmp` in the first microseconds of
  a fresh process.

  DRT's own exposure is nil in this release for the reason
  `doc/Failure-Modes.md` gives — `run`, `start` and `repl` create
  instances only on the drive-loop thread — so this affected DRT's test
  harness rather than any deployment. Recorded against the version it
  affects rather than only against the one that fixes it.

### Upgrading

**If you run configs written for the C host, this is the release that
parses them.** v0.3.0 refused `access: "read"` and accepted
`"readonly"`, which is backwards. A config edited to say `"readonly"`
as a workaround must be changed back.


## [0.3.0] - 2026-08-28

`v0.3.0` &middot; dv ABI 1 &middot; diluvium `f137b308c4dc`

The rendezvous relay, end to end: a real `ssh` session over WSS
through `drt tunnel`, 37 bytes metered, rehearsed against the release
artifact.

### Install

```sh
curl -fsSL https://software.aloecraft.org/releases/diluvium-drt/v0.3.0/install.sh \
  | DRT_VERSION=v0.3.0 sh
```

### Connectors

- `full`: `time`, `fs`, `crypto`, `sql`, `ssh`, `listen`
- `slim`: `time`, `fs`, `crypto`, `listen`

### Added

- `drt relay`: the rendezvous relay -- parked WSS legs paired by label and spliced, with presence, metering and arbitration reported to the root program.
- `drt tunnel`: SSH over WSS as a dumb pipe, in three shapes -- the OpenSSH `ProxyCommand` contract over stdio, a WS→TCP listener, and the device side of the relay.

### Known issues

- `access` is spelled `readonly` here and refuses `read`, which is backwards from the C host. A config written for `dhost.c` does not parse. Fixed in 0.4.0.
- A relay-only deployment (no HTTP listener) spins a core at 99.7% forever. Fixed in 0.4.0.
- `drt relay`, `drt stun` and `drt tunnel` can SIGSEGV on clean shutdown (FM-1). Fixed in 0.4.0.


## [0.2.0] - 2026-08-27

`v0.2.0` &middot; dv ABI 1 &middot; diluvium `f137b308c4dc`

Park mode: the device corner of the triangle.

### Install

```sh
curl -fsSL https://software.aloecraft.org/releases/diluvium-drt/v0.2.0/install.sh \
  | DRT_VERSION=v0.2.0 sh
```

### Connectors

- `full`: `time`, `fs`, `crypto`, `sql`, `ssh`, `listen`
- `slim`: `time`, `fs`, `crypto`, `listen`


## [0.1.0] - 2026-08-27

`v0.1.0` &middot; dv ABI 1 &middot; diluvium `f137b308c4dc`

The first release: DRT as a static binary that runs sandboxed Lua
under a capability model and serves fetchpoints.

### Install

```sh
curl -fsSL https://software.aloecraft.org/releases/diluvium-drt/v0.1.0/install.sh \
  | DRT_VERSION=v0.1.0 sh
```

### Connectors

- `full`: `time`, `fs`, `crypto`, `sql`, `ssh`, `listen`
- `slim`: `time`, `fs`, `crypto`, `listen`

### Known issues

- `BUILDINFO.txt`'s header promised a `dv_abi` field it did not emit. Kept from v0.1.0 in 0.4.0.
