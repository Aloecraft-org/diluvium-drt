# Log

Append only. One entry per run: plan, what was done, what was learned,
what is next.

## 2026-10-03 batch: a 0.8 candidate for browser access

Plan: one item came in, a request for a 0.8 release candidate that
carries the browser-access host. It was received as a request, not as
an approval. The current iteration is I0 Seed, which says
Unattended: no. Publishing a release is not in the autonomous tier,
so it is approve_first. Steps: (1) prepare the cut as a pull request,
following doc/Handoff.md's release track step 2, on
claude/project-thread-k93f54; (2) find a dev build whose browser and
browser-access jobs passed, and check its install line in a clean
environment; (3) queue the publish for the owner. This entry and the
queue item go in a pull request (claude/project-thread-k93f54-1), not
self-merged. Any push to main starts a dev build, which would prune
v0.8.0-dev.19, the build downstream pins. Even with [skip ci], the
nightly would cut once main moved.

Done:
- #46: release: cut the v0.8.0-rc.1 entry. changelog validate,
  generate, check, consistency and release-check --publish all pass,
  and so does the_hard_coded_core_facts. It waits for the owner, since
  owner-paths covers .technoproj.
- v0.8.0-dev.27 (a4b3fe9, main): browser, browser-access-client,
  ssh-page, test and every features job passed in CI. Its install.sh,
  run under env -i with a fresh HOME, printed `checked: sha256 ok` from
  GitHub. The mirror was unreachable from this session.
- Q-001 queued: approve and publish v0.8.0-rc.1.
- No tag cut and no workflow dispatched. Both are approve_first.

Learned: dev.23 and later are Linux-only fast-path builds (12 assets).
The rc builds every target, as dev.22 last did.
doc/Handoff.md still says the 0.8.0 branch is unmerged. It merged in
#40, so step 1 of its release track is done.

Next: once the owner merges #46 and the rc is tagged, check the landing
and the rc's install line on a clean machine.

## 2026-10-14 run: skip a `#!` first line in program files

Plan: the owner asked, in the project thread, for drt to ignore a `#!`
line at the top of a program file the way the `diluvium` executable
already does. One step on claude/project-thread-f02eo0: skip it where a
file becomes source (`modules::program_load` and the module walk),
test it, open a pull request. No changelog entry: the newest entry is
the released 0.8.0-rc.1, and opening the next one means choosing the
next version and moving every stamp, which is the owner's call.

Done:
- `modules::skip_first_line_comment`, applied to the entry and to each
  module as read. Keeps the newline, so line numbers hold.
- Unit tests in `modules` (18 passed); fmt and clippy clean for
  `-p drt --features full`.
- End to end: a file starting `#!/usr/bin/env -S drt run -f`, run as
  `./tool`, printed and reported its error at line 3.

Learned: `drt run` takes no trailing arguments, so `./tool a b` is
refused before the program loads. A bare `#!/usr/bin/env drt` is
refused too (`unrecognized subcommand`). Both are separate asks.

Next: the owner decides the next changelog version, and whether drt
should accept a bare path and pass arguments through.

## 2026-10-27 run: `:clear` and a shorter help hint in the REPL

Plan: the owner asked, in the project thread, for exit and clear-screen
commands in both REPLs and a banner that says `Show help: <:h+enter>`.
One step on claude/project-thread-ej00ig: add `:clear` beside the
existing `:quit`, change the banner, fix every place that quotes it,
test, open a pull request. The diluvium half is its own pull request.
No changelog entry, for the reason the 2026-10-14 entry gives.

Done:
- `:clear` in `meta`, listed in `META_HELP`; writes Ctrl+L's bytes,
  only when stdout is a terminal.
- Banner changed in `Repl::banner` and in every test, doc and expected
  file that quoted it.
- `tests/repl.rs` 15 passed, `drt-web` `term` 7 passed; fmt and clippy
  clean for `-p drt --features full`. In a pty under a terminal
  emulator, `:clear` left only the prompt and `:q` exited 0.

Learned: the owner tried this on 0.7.0, which predates the colon
commands, so `:q` was evaluated as Lua there. Ctrl+L leaving the line
off screen did not reproduce in two emulators; the bytes are the ones
bash writes.

Next: colon commands exist only in the native REPL. The page and the
SSH-served REPL print the same banner but evaluate `:h` as Lua.

## 2026-10-27 run: Ctrl+L and `:clear` hid the prompt in VS Code

Plan: the owner showed Ctrl+L in VS Code's terminal clearing the screen
and leaving the redrawn line one row above the viewport; Terminator was
fine. Change the clear from `ESC[H ESC[2J` to `ESC[H ESC[J` in ego-cli
(Ctrl+L), diluvium's dline.c, and `:clear` here, then bump the ego-cli
pin once its pull request merges.

Done: `CLEAR_SCREEN` changed; in a pty `:clear` left only the prompt.
Learned: in @xterm/headless with scrollOnEraseInDisplay on, ED 2 moves
the buffer base and ED 0 from home does not.

## 2026-11-01 run: topics on the match server

Plan: the owner asked (project thread "Add topics to drt", working
autonomously while away) for topics: a namespace and access boundary
grouping kv and p2p names on the signalling server, with per-topic
tokens holding park, call, read and write, a members-only listing, and
today's bare `/v1/<name>` URLs kept working. One step on
claude/project-thread-2btm6m, ending in a pull request for review. The
kv store is a sibling thread; the seam agreed with it: kv lives at
`/v1/<topic>/kv/…`, its `kv_access(m, topic, op)` hook becomes
`topic_access` once both land.

Done:
- `drt p2p --match --topics <file>` (and `p2p.topics`): the file is
  checked in `matchmaker.rs` and handed to `stdlib/p2p_match.dlua` as
  JSON text. The program routes `/v1/<a>/<b>/…` three ways: bare name,
  topic listing (`GET /v1/<topic>/names`, read), name inside a topic.
  `may()` is the one place a token is judged, so a JWT verifier can
  replace it later.
- Pairing inside a topic: the told side calls with its own token, which
  must hold call; a bare name may not pair into a topic.
- Callers: `drt p2p` and the browser library read
  `drt://…/v1/<topic>/<name>`; the library escaped `lab/host` as one
  segment when following a pair entry, fixed and caught by a new leg of
  `pairing.mjs`.
- Verified: fmt; clippy, workspace, all features; `cargo test
  --workspace --all-features`; examples gate (31 ok, 2 skipped for
  network/privilege); `script/browser-access-client.sh --drt` with the
  new topic leg. Config corpus snapshots re-recorded: two lines,
  `topics: None`.

Next: once kv merges, wire `kv_access` to `topic_access`. Tokens are
plain strings in the file; `Secret` values (PR #67) could carry them.
## 2026-11-01 run: a kv store on the signalling server, and `drt kv`

Plan: the owner asked, in the project thread, for a kv store served by
`drt p2p --match`, with topics and LDAP as sibling threads. One step on
claude/project-thread-0zh3i9: the store in `stdlib:p2p-match` on the
`sql` connector (opt-in `--kv <dir>`), a `kv` connector over rest's
HTTP client, a `drt kv` verb, tests through the real server, an example,
docs and the changelog; then a pull request, not merged. The seam with
the topics thread (claude/project-thread-2btm6m): kv lives at
`/v1/<topic>/kv/...`, rows keyed by (topic, key), one `kv_route` call
from `route()`, and `kv_access(m, topic, op)` as the one admission point,
which topics fills in. No tokens here.

Done:
- `p2p_match.dlua`: kv tables, revision and the last 1024 changes kept in
  SQLite in one transaction per change; get/put/delete/list, If-Match and
  If-None-Match, wall-clock TTL with a sweep, watch as a stream and as a
  held poll, both resumable.
- `connectors/kv` on `drt_connector_rest::request` (new, public);
  `drt kv` on `p2p::http` (new `request_limited`).
- `tests/kv.rs` 14 passed, `connectors/kv` 4 passed, `examples/32-kv`
  ok; fmt and clippy with all features clean.

Learned: a browser's fetch folds `a/../b` before sending, so `.` and `..`
key segments are refused. Held polls and streams share the listener's 64
connections with parked peers.

Next: per-topic tokens (topics thread); `host.kv.*` sugar and `kv/*` in
the diluvium binary are diluvium's to add.
## 2026-11-01 run: the `ldap` client connector

Plan: the owner asked, in the project thread, for an LDAP client
connector on the `ldap3` crate, usable from dlua and from the command
line, with drt started with the connection settings; a later thread
ties it to JWT and topics. One step on claude/project-thread-qy9ase,
branched from PR #67 (claude/project-thread-hthum3) because the bind
password uses its `drt_config::Secret` and `src/prompt.rs`; the pull
request targets that branch and says so. No subagents.

Done:
- `connectors/ldap`: `ldap/bind`, `ldap/groups`, `ldap/search`. The
  scope holds url, base_dn, bind_dn, bind_password (a Secret, resolved
  once per process in `drt::ldap::connector`), starttls, extra_roots,
  user_filter, group_filter, group_base, timeout_ms.
- `drt ldap search|bind|groups` from `connectors.ldap` in `--config`,
  dispatched before `assemble` so a prompt is asked once.
- Tests: 4 unit, 12 against a fake directory (ldap3_proto), 5 against a
  real slapd (plaintext, StartTLS, ldaps, with a CA minted per test),
  4 through the binary. CI installs slapd and sets
  DRT_TEST_REQUIRE_LDAP=1, and checks `--features connector-ldap`.
- By hand, against a local slapd: `drt run` with a hidden-prompt
  service password under a pty, `drt ldap bind bob` asking for both
  passwords, and the no-terminal refusal under setsid.

Learned: `rmpv::ext::from_value` reads a unit enum variant only as an
index, so `{"prompt": "hidden"}` in a connector scope does not parse
through it; the ldap scope goes through serde_json instead. `host.ldap.*`
helpers do not exist: the per-family tables live in diluvium's host
library, so programs use `host.call` and `host.try`.

Next: the owner reviews; #67 merges first. The ruleset's required
checks do not yet name `features (connector-ldap)`.
## 2026-11-01 run: topics on the match server

Plan: the owner asked (project thread "Add topics to drt", working
autonomously while away) for topics: a namespace and access boundary
grouping kv and p2p names on the signalling server, with per-topic
tokens holding park, call, read and write, a members-only listing, and
today's bare `/v1/<name>` URLs kept working. One step on
claude/project-thread-2btm6m, ending in a pull request for review. The
kv store is a sibling thread; the seam agreed with it: kv lives at
`/v1/<topic>/kv/…`, its `kv_access(m, topic, op)` hook becomes
`topic_access` once both land.

Done:
- `drt p2p --match --topics <file>` (and `p2p.topics`): the file is
  checked in `matchmaker.rs` and handed to `stdlib/p2p_match.dlua` as
  JSON text. The program routes `/v1/<a>/<b>/…` three ways: bare name,
  topic listing (`GET /v1/<topic>/names`, read), name inside a topic.
  `may()` is the one place a token is judged, so a JWT verifier can
  replace it later.
- Pairing inside a topic: the told side calls with its own token, which
  must hold call; a bare name may not pair into a topic.
- Callers: `drt p2p` and the browser library read
  `drt://…/v1/<topic>/<name>`; the library escaped `lab/host` as one
  segment when following a pair entry, fixed and caught by a new leg of
  `pairing.mjs`.
- Verified: fmt; clippy, workspace, all features; `cargo test
  --workspace --all-features`; examples gate (31 ok, 2 skipped for
  network/privilege); `script/browser-access-client.sh --drt` with the
  new topic leg. Config corpus snapshots re-recorded: two lines,
  `topics: None`.

Next: once kv merges, wire `kv_access` to `topic_access`. Tokens are
plain strings in the file; `Secret` values (PR #67) could carry them.

## 2026-11-01 run: a kv store on the signalling server, and `drt kv`

Plan: the owner asked, in the project thread, for a kv store served by
`drt p2p --match`, with topics and LDAP as sibling threads. One step on
claude/project-thread-0zh3i9: the store in `stdlib:p2p-match` on the
`sql` connector (opt-in `--kv <dir>`), a `kv` connector over rest's
HTTP client, a `drt kv` verb, tests through the real server, an example,
docs and the changelog; then a pull request, not merged. The seam with
the topics thread (claude/project-thread-2btm6m): kv lives at
`/v1/<topic>/kv/...`, rows keyed by (topic, key), one `kv_route` call
from `route()`, and `kv_access(m, topic, op)` as the one admission point,
which topics fills in. No tokens here.

Done:
- `p2p_match.dlua`: kv tables, revision and the last 1024 changes kept in
  SQLite in one transaction per change; get/put/delete/list, If-Match and
  If-None-Match, wall-clock TTL with a sweep, watch as a stream and as a
  held poll, both resumable.
- `connectors/kv` on `drt_connector_rest::request` (new, public);
  `drt kv` on `p2p::http` (new `request_limited`).
- `tests/kv.rs` 14 passed, `connectors/kv` 4 passed, `examples/32-kv`
  ok; fmt and clippy with all features clean.

Learned: a browser's fetch folds `a/../b` before sending, so `.` and `..`
key segments are refused. Held polls and streams share the listener's 64
connections with parked peers.

Next: per-topic tokens (topics thread); `host.kv.*` sugar and `kv/*` in
the diluvium binary are diluvium's to add.

## 2026-11-01 run: a JWKS from a topic's kv, `stdlib:jwks`

Plan: the owner asked (project thread "Publish JWKS from topic kv", while
away) for JWT verification keys published through a JWKS endpoint built
on topics and kv, with rotation and kid selection, private keys never
leaving the host, and tokens verified by a standard library. One step on
claude/project-thread-0s4wb2, stacked on three unmerged branches merged
in: topics (2btm6m, #68), kv (0zh3i9, #69) and crypto EdDSA +
`public_key` (qq22id, #71). Then a pull request, not merged.

Done:
- The topics/kv seam, filled here because both are on this branch:
  `kv_access` asks `topic_access` with the op as the role when
  `--topics` is given; kv's dispatch sits ahead of the topic split in
  `route()`; the docs that said kv takes no token say when it does. The
  crypto example renumbered 32 -> 33 (kv keeps 32). `Command::P2p` boxed:
  topics + kv flags tripped `clippy::large_enum_variant`.
- `stdlib/jwks.dlua`: publishes each `args.keys` name's JWK under
  `jwks/<kid>` (`~XX`-escaped) with `?ttl=`, refreshed every ttl/3, and
  serves the topic's set at `/.well-known/jwks.json`, filtered to public
  members, one key per kid; 503 when kv does not answer. The same set is
  kept as one kv value under `jwks` (`args.set_key`), the contract the
  "Tie LDAP groups to topic tokens" thread's match server reads.
- `tests/jwks.rs` (6, jsonwebtoken), `examples/34-jwks` (PyJWT's
  `PyJWKClient` over HTTP; CI's examples step installs PyJWT 2.15.0).

Learned: `drt start` with a listener exits 0 when its root instance
faults (start.rs, `alive == 0`), so a supervisor cannot tell a fault
from a chosen exit. Not changed here.

Next: `crypto/jwt_verify {token, jwks}` (a verifier that holds no master)
is on the "Tie LDAP groups to topic tokens" branch (z0edkg), not this one.
A doc of its own for the JWKS waits for the owner to ask for one.

## 2026-11-01 run: TOTP and EdDSA in the crypto connector

Plan: the owner asked, through the project coordinator, for TOTP and
asymmetric JWTs in `crypto`, feeding a session framework (LDAP bind, a
second factor, a session, forward-auth, JWTs) and a JWKS served by a
program. One step on claude/project-thread-qq22id: three TOTP verbs
(generate, verify with a window and a replay step, enroll), EdDSA chosen
per key (a derived label or a configured PKCS#8 key in the secret-value
shape of PR #67), `public_key` as a JWK, then RFC vectors, interop with
independent libraries, an example, docs, changelog, a pull request.

Done:
- `crypto/totp`, `crypto/totp_verify`, `crypto/totp_enroll`; seeds are a
  label's third subkey (`KDF_LABEL_TOTP`) or a `crypto.secrets` entry,
  which never enrols.
- `derive {alg = "EdDSA"}` (`KDF_LABEL_EDDSA`), `crypto.signing_keys`,
  EdDSA in `jwt_sign`/`jwt_verify` with the algorithm taken from the key,
  `crypto/public_key`.
- Tests: RFC 4226/6238/8037 vectors; totp-rs and jsonwebtoken as
  dev-dependencies; alg-confusion forgeries. By hand, PyJWT and pyotp
  against a real `drt run`. Example 33 (32 is kv's), corpus entry, GUARANTEES and the
  changelog.

Learned: a bare `*` in a derive scope names only the label `*`, by
design (`drt_caps::implies` refuses a zero-length prefix so a grant
cannot widen); grant labels by name or by a prefix like `issuer:*`.

Next: the plain Diluvium host (`dhost_crypto.c`) answers none of these
calls; TOTP there is cheap (dhash.h has HMAC-SHA1), EdDSA is not.

## 2026-11-01 run: `stdlib:session`, the session framework

Plan: the owner asked, through the project coordinator, for an early
Authelia-like session framework: LDAP bind, a second factor (TOTP or a
generic webhook), a session with a TTL in a kv topic, a cookie, a
forward-auth `/verify`, and a JWT from the session; no password hashing,
no OIDC or WebAuthn. One step on claude/project-thread-0c13ig, stacked
on the unmerged #67 (via #70), #68, #69 and #71, merged in that order. A
dlua stdlib program, host pieces only if needed (none were). Tests
against a real slapd and kv server, and Chromium through Caddy. No
subagents.

Done:
- The stack: kv's `kv_access` asks `topic_access` when `--topics` is on
  (the seam both PRs named); the topics test reads `/v1/<t>/kv/...` as
  kv; `Command::P2p` boxed for clippy; the feature-leaves count; docs
  that said kv takes no token.
- `crates/drt/src/stdlib/session.dlua`, `stdlib:session`, gated on
  ldap+kv+crypto+time+listen.
- `crates/drt/tests/session.rs` (8 tests) and `tests/kv.rs` (topic
  tokens on kv); `script/session-browser.sh` (13 checks) and its CI job.
- `doc/Session.md`, README, changelog.

Learned: the args message carries the `from` envelope, so a program
checking for unknown arguments must skip it. `drt run` does not deliver
`args` to a `program.path` config. A Caddy site address with a host only
matches that Host header, and reverse_proxy keeps the original Host. The
login pages' CSP (`default-src 'none'`) also blocks a test's injected
fetch. `drt start` exits 0 when the root program faults.

Next: JWKS (the public key is `crypto/public_key` on `jwt_key`), the
JWT-to-topic-token tie-in, and serving more than one request at a time.
## 2026-11-01 run: LDAP groups as topic roles, through JWTs

Plan: the owner asked (via the project coordinator, while away) to tie
JWT to LDAP and LDAP to topics for kv and p2p. One step on
claude/project-thread-z0edkg, stacked on every unmerged branch it needs:
merge topics (#68), kv (#69), config and ldap (#67, #70) and crypto
(#71); give crypto a public-key-only verify; let the match server's one
token judge (`may`) admit a JWT whose groups the topics file maps to
roles; test end to end against a real slapd; open a pull request.

Done:
- Merges, with the two seams the sibling PRs named: `kv_access` asks
  `topic_access`, and `route()` sends kv first. Two merge faults found
  by tests and fixed: a lost `end` in `topic_names`, and `Command::P2p`
  tipping clippy's large_enum_variant (boxed).
- `crypto/jwt_verify {token, jwks}` and the `{"verify_only": true}`
  scope; 8 tests in `connectors/crypto/tests/jwks.rs`.
- `principal(topic, token)` in `p2p_match.dlua`: a listed token, else a
  JWT checked against the JWKS (inline, or a kv key re-read per kv
  revision), `iss`, `aud`, `sub`; roles are the union over its groups.
  Names are held by principal (`jwt:<sub>`), so a renewed token keeps
  the name.
- `tests/topics_jwt.rs`: slapd, a dlua issuer under `drt run`, real
  park/call and kv by group, rotation by kv write, forged and tampered
  tokens, issuer/audience/expiry. A mutation granting every JWT every
  role fails it.

Learned: naming any grant for the root makes its grants explicit, so
the match server must name `host:time` beside `host:crypto/jwt_verify`
(kv already did). The kv merge also turned `/v1/<topic>/kv/...` into
kv's path even without `--kv`, so the topics test now expects 404 there.

Next: the session framework issues these tokens with claims `iss`,
`aud`, `sub` (the LDAP username) and `groups` (`ldap/bind`'s answer),
and publishes `crypto/public_key` as `{"keys": [...]}` at a kv key.
Renewal on a parked side is not built.

## 2026-11-01 run: the auth stack integrated, #67 to #74 together

Plan: merge the eight auth PRs onto one branch from main in dependency
order (#67 config, #70 ldap, #68 topics, #69 kv, #71 crypto, then #72
jwks, #73 session, #74 topics-jwt), resolve where their separate merges
of each other disagree, run every gate with all features and with
default features, and write one end-to-end test that does what a person
would. Fixes that belong to one PR go to that PR's thread; the
integration PR stays unmerged for the owner.

Done:
- Branch claude/project-thread-kj0elp. Each merge is its own commit.
  Seams: kv_access asks topic_access the same way in #72, #73 and #74
  (only comments and one log line differ; #73's kept, #72's test
  matched to it); #74's principal() kept for names and kv; the crypto
  example is 33, after kv's 32, as #72 named it; one base64
  dev-dependency where #72 and #74 each added one; the slapd AppArmor
  fix (#70 d60fa9c, #73 1165590) is the same copy-the-binary fix in two
  test files and both are kept, since each file starts its own slapd.
- CHANGELOG.yaml rebuilt from each PR's items: the text merges had
  glued items together and duplicated kv's. #74's branch has the TOTP
  item glued onto the --forward one by itself; sent to its thread.
- crates/drt/tests/auth_stack.rs: slapd, one match server with kv and
  topics, stdlib:session and stdlib:jwks on one master, a browser
  signing in with TOTP computed in the test, the session JWT parking,
  calling and using kv in `home` by group, sessions in `auth` out of a
  user's reach, PyJWT verifying through the JWKS URL. Mutations (staff
  without call; wrong groups expected from PyJWT) fail it.
- CI installs PyJWT in the test job and sets DRT_TEST_REQUIRE_PYJWT.
- doc/Session.md and doc/P2P.md no longer say the JWKS endpoint or the
  session framework is unbuilt.
- Gates: fmt, clippy all features, config schema, changelog
  check/consistency, cargo test all features and default features
  (with DRT_TEST_REQUIRE_SSH/LDAP), the examples gate on a full build.

Found, not fixed here: crypto's signing_keys secret parser duplicates
drt_config::Secret and refuses prompt, where ldap's bind_password takes
it (sent to the crypto thread). A session JWT outlives a logout until
its own exp; the test states that, and jwt_ttl is the knob.

## 2026-11-01 run: JsConnector and net (#80), sql.js in a page (#81)

Plan: two pull requests. PR 1 (claude/project-thread-wo5zam): a `net`
connector in `connectors/net` over a host-supplied `Transport`, with the
socket connector's handle rules (owner, release, transfer/claim, vital)
and two inbound shapes (push to a named queue, or buffer for recv and
accept); a `Supplied` seam in `cli::wire_connectors_with` and
`assemble_with` so a host can hand in a connector for a family the build
does not carry; `drt-web/src/js.rs` turning a page's `{family: object}`
into connectors (`net` a transport, anything else `{call}`), per kernel
through `DrtTerm(sink, backings)` and `DrtSwarm(..., backings)`; drt.js
`kernel()` and `bus()`. PR 2 (claude/project-thread-wo5zam-sqljs, on PR
1): `sql` in a page over sql.js with the native contract, databases kept
as files in the page's filesystem so examples/07-sql runs unchanged in
the browser. #81 route 2 (bundled SQLite for wasm32-unknown-unknown)
stays parked. #82 is PR #83's; backings are per kernel so they fit it.

## 2026-11-29 run: an integration branch, dev, and owner-paths gone

Plan: the owner asked (after 0.8.0 was cut) for aloelite's flow here
(aloelite #44/#45): thread pull requests merge into `dev` through a merge
queue, and `dev` reaches main as one pull request the owner merges. That
merge is the gate, so the owner-paths check and its `owner-ok` label go.
Two pull requests: CI for `dev` (this one, branch
claude/project-thread-ahs7up), and a PROPOSAL with the rule, the
authority change and the owner-paths removal (the same branch plus
-proposal). The one-file-per-run log waits for technoproj #28, since
operating.md is placed by technoproj.

Done:
- ci.yml: a `merge_group` trigger. `pull_request` already runs for every
  base, so pull requests into `dev` are checked; `dev` gets no push
  trigger and nothing releases from it (dev-build.yml stays main-only).
- `.github/rulesets/dev.json`: the ruleset the owner imports for `dev`,
  with main's checks (owner-paths aside) required and a merge queue.
- `.github/rulesets/main.json`: the 24 `features (<name>)` contexts are
  one `features` job now (the matrix became a loop), so the file named
  checks that no longer run. It names `features`.
- `dev` created from main at 83c9579 (v0.8.0).

## 2026-11-30 run: issue #134, the pieces Aloepass needs (SCRAM, a worker, timers)

Plan: #134 lists four missing pieces. Two are small and go in one pull
request into `dev` (branch claude/project-thread-cvxmpj): the SCRAM
server half in `crypto`, and the pattern for slow work, which exists
(`host.spawn`, `child.push`, `host.ref`, `endpoint.bind`) but had no
example. Timers are a pointer: `queue.wait(queues, ms)` is the wake, and
there is no wake across a hibernation. WebAuthn is the large one and
whether it is a built-in connector or a plugin is the owner's call, so
it is asked, not started.

Done:
- `crypto/scram_credential` and `crypto/scram_verify`, base64 as SCRAM
  carries it, answered under `verify_only` too. `tests/scram.rs` checks
  RFC 7677 §3's exchange and a client written from RFC 5802 there.
  Run through `drt start` by hand with the RFC vector.
- `examples/39-slow-work-in-a-worker`, in the gate and the config corpus.
- Not touched: GUARANTEES.md (an owner path) does not name the SCRAM
  compare among the constant-time ones.

## 2026-11-30 run: issue #134, WebAuthn as a plugin

Plan: the owner chose (decision card, 18:36Z) a plugin on `webauthn-rs`
over a built-in connector. Build it on the plugins thread's shape (#137,
`served::run` over a `Connector`): `plugins/webauthn`, package and
binary `drt-plugin-webauthn`, tests in the plugin's crate. One pull
request into `dev` on claude/project-thread-cvxmpj, after #136 merged.

Done:
- #136 merged into `dev` at 566afa4 with all 15 checks green.
- `webauthn-rs` 0.6.2 is pure Rust (no OpenSSL, about 228 crates); the
  owner was told the OpenSSL reason given on the card was wrong.
- The four calls from #134, challenge state kept in the plugin process,
  the relying party id and origins as the plugin's scope.
- Tests: the calls against `webauthn-authenticator-rs`'s software
  passkey; the real binary through `PluginConnector`; and a guest under
  a real `drt run` with the passkey as a second plugin, which runs when
  `DRT_TEST_PLUGIN_DRT` names a drt and passed locally on a `full` build.
- Not built: plugin binaries as release assets, and a CI job that sets
  `DRT_TEST_PLUGIN_DRT` (both `.github`, the plugins thread's proposal).

## 2026-12-01 run: open pull requests into dev stay mergeable

Plan: the owner wants to approve one pull request into dev without
sending the others back for a conflict fix. Replaying every pair of pull
requests merged since dev began (#124 to #147) as if they had been open
together: the conflicts were Cargo.toml members (#150 makes them globs),
Cargo.lock, .claude/log.md, examples/README.md, and code two refactor
pull requests both rewrote (netcheck, tunnel, cli). The merge queue
cannot help with any of these: it only catches pull requests that merge
cleanly and break each other.

Done (branch claude/project-thread-ahs7up-sync):
- The owner pointed at aloelite #66, the same idea: on each push to dev,
  update every open pull request into dev and dispatch its CI, or label
  it `conflicts-with-dev`. Taken as is (script/sync_prs.py, its tests in
  script/test_sync_prs.py, .github/workflows/sync-prs.yml), with
  CI_WORKFLOW ci.yml and one addition: before labelling a conflict,
  script/merge-dev-mechanical.sh merges dev in when the only conflicts
  are Cargo.lock (dev's copy, then cargo adds the branch's needs) or
  .claude/log.md (both sides kept), pushes, and CI is dispatched.
- Checked: pytest script/test_sync_prs.py, 10 passed. The resolver on
  replayed pairs: #141 over #138 (Cargo.lock only) merges and
  `cargo metadata --locked` passes; #141 over #139 exits 3 naming
  Cargo.toml.
- Then aloelite #81: a push made with the workflow token starts
  pull_request runs that wait for approval, so sync-prs now only flags
  conflicts and pushes nothing. Taken as is. merge-dev-mechanical.sh
  stays as the one command a thread runs on its own labelled pull
  request when only Cargo.lock or .claude/log.md conflict; the label's
  comment names it. pytest script/test_sync_prs.py, 6 passed.
## 2026-11-30 run: the examples, caught up to 0.8.1

Plan: the owner asked for the examples to be read against recent work,
stale ones updated and new ones added, on a branch he reviews before
anything merges. Run the gate, read each README against the code and fix
what is false, then add examples for what 0.8.1 and the p2p work built
and no numbered example runs. One pull request into `dev` on
claude/project-thread-k4a3mj, not merged by this run.

Done:
- The gate passed before any change (38 ran, 3 skipped), so the drift
  was prose. Fixed in 00, 06, 08, 09, 10, 13, 14, 18, 23, the index and
  `run-all.sh --help`. Each corrected claim was run or read in the code:
  a child's budget is attenuated and `host.spawn`'s handle has `push`,
  a caught budget is reported in the exit status, `netcheck` has
  `--reflect` and `--port`, `drt stun` is gone.
- 14's gated command is `drt p2p` and its key file is a `commands.p2p`
  block; the `tunnel` block it showed is the one going away.
- New, all in the gate and the config corpus: 40 (`drt p2p` through
  `--match`, no relay), 41 (SCRAM against RFC 7677 §3), 42 (a plugin,
  the workspace member `drt-plugin-greet`), 43 (`--listen-ws` with a
  `ws` connector program as the client).
- `corpus.rs` does not count a `*.plugin.json` as a config: 42 writes
  its manifest when it is run.
- Not built: examples for `stdlib:session` and `ldap` (they want a
  directory server), topics and JWT topic tokens, and WebAuthn. The
  index names them under "Not covered".
- Seen, not changed: `bridge::pump` drops the WebSocket without a close
  frame when the target closes, so a client reads 1006.
  `38-chat-over-xmpp` failed once while a `cargo check` ran beside the
  gate, and passed the five other times it ran.

## 2026-12-09 run: a program file runs by name and gets its arguments

Plan: the owner asked, in the project thread, for `drt <file>` to run
like `drt run <file>` when the file exists and ends in `.dlua` or starts
with `/`, `./` or `../`, and for a `#!` program to receive its
arguments. It is the drt half of `argcli`, the command-line library
that went to diluvium as its pull request 61. One step on
claude/project-thread-30er42, into dev.

Done:
- `Command::File`, clap's external subcommand, which `cli::shorthand`
  turns into `Run` before anything matches on it. The page's terminal
  goes through the same function.
- `run::arg_statement`: the words become `arg={...} ` in front of the
  program's source, with no newline, so line numbers hold. The instance
  ABI has queues and no globals, so source is the one way in.
- `drt run <program> -- [args]`. The words are not taken without `--`
  there: `drt run app.dlua --config c.json` is in the tests and the
  examples, and a trailing argument list would have handed `--config`
  to the program.
- `tests/run_args.rs`, ten tests against the real binary, a `#!` file
  found on `PATH` among them.

Learned:
- The `arg` statement costs the program instructions. Defining it on
  every run moved where `examples/06-budgets` and
  `tests/determinism/03-reproducible` stop, so it is defined only when
  there is a command line to define: always by name, and for `run` only
  with words after `--`.
- A sealed program cannot set its exit status. `argcli` raises
  `exit status 2` for a usage error, which `drt run` prints with a
  traceback and reports as 1. Asked the owner whether drt should answer
  an exit call.
- `require("argcli")` under drt finds the library only as a file beside
  the program until the diluvium pin carries `diluvium_argcli_source`.

Next: `-Gfsr`, `-Gfsw`, `-Gfsrw` and a grant for a path typed as an
argument, which need the fs connector to hold more than one place.

## 2026-12-09 run: a command line grants places

Plan: the owner asked for `-Gfsr`/`-Gfsread`, `-Gfsw`/`-Gfswrite` and
`-Gfsrw`/`-Gfsreadwrite` (`-G` for grant, the rest of the scheme left
open on purpose), for the program file a command names to be readable
by it, and for a path typed as an argument to be granted by being
typed. A path outside what was granted must say so and never read as
missing. One step on claude/project-thread-30er42, into dev.

Done:
- `drt_connector_fs::PlacesScope`, a third thing an `fs` scope can be:
  several places, each a file or a directory with `read`, `write` or
  `readwrite`, and paths as typed (relative to where the command was
  typed, or absolute). A path is checked by where it really is, through
  symlinks, whether or not anything is there yet.
- `fs/stat` and `fs/claim`, for places and for a directory scope. Under
  places `fs/claim` takes in a path the person typed as a word, or as
  the value stuck to a flag, and refuses any other.
- `CallError::denied`: a connector may answer `denied` about what a call
  names. A path in no place gets it, with "is outside what this program
  was granted".
- `cli::split_grants` takes `-G<grant> <path>` and `-G<grant>=<path>`
  apart before clap reads the line, and stops at the program's words.
  `cli::grant_command_line` wires `fs` to the places: each `-G`, the
  program file for reading, the program's words as claimable.
- `connectors/fs/tests/places.rs` (10) and `crates/drt/tests/grants.rs`
  (9, the real binary).

Learned:
- clap reads a short flag's stuck-on value as its only value, so
  `-Gfsr ./data` cannot be two values of `-G` without the line being
  split first.
- Wiring `fs` on every config-less run would have made `examples/01-hello`
  read its own source where it teaches that nothing but `time` answers.
  So the command line's `fs` is wired only when the line says something:
  a `-G`, or words for the program (always by name, after `--` for
  `run`), the same rule `arg` follows.
- A directory scope still answers `error` for an escaping path in
  `fs/read` and the other three calls, as `examples/02` and `04` and the
  page tests print. Only its two new calls say `denied`.

Open, for the owner:
- A program can claim `readwrite` on any word typed to it; drt cannot
  see the program's spec, so "read unless the spec says output" is the
  program's word.
- `drt start` and a profile run refuse `-G`. Whether a deployment
  should take one is his to say.
- `readable` and `writable` from `fs/stat` say what the grant allows,
  not what the operating system would; `drt_platform::fs::Backend` has
  no permission bits to ask.

## 2026-12-24 nats plugin (thread, branch claude/project-thread-ewy6ko)

Plan: the owner asked for NATS in DRT as a plugin, client and server.
(1) a client in `nats-server-rs` over its parser (that repo's PR #2);
(2) `connectors/nats`, the family as a `Connector`, and `plugins/nats`,
which serves it; (3) `nats/serve`, the server inside the plugin. One
pull request into `dev` for (2) and (3): the session has one branch.

Done:
- `connectors/nats`: `nats/serve`, `connect`, `publish`, `subscribe`,
  `unsubscribe`, `request`, `recv`, `close`. Scope `{url?, serve?,
  token? | user?, password?, publish, subscribe}`. Not wired into `drt`:
  no feature, no capability name, nothing in `crates/drt`. It reaches a
  program only as the plugin.
- `plugins/nats` (`drt-plugin-nats`), a line and a fixture in
  `script/plugin-smoke.sh`, `changelog.d/plugin-nats.yaml`.
- Tests: `connectors/nats/tests/against_a_server.rs` (8, a real
  `nats-server-rs` in the test process), `plugins/nats/tests/
  through_the_channel.rs` (3, one under a real `drt`).

Learned:
- The client's futures need a tokio reactor and `drt run` polls calls
  with none, so every call that touches the client is spawned on the
  connector's own runtime and its `JoinHandle` awaited. `recv` alone is
  polled, as `ws` and `xmpp` do it.
- A responder scoped to the subjects it serves could not answer: the
  reply subject is the requester's inbox. So a reply subject handed out
  by `recv` is good for one publish, NATS's `allow_responses`.
- One plugin process per node means a second instance cannot see the
  first one's server: it needs `url`. Only the instance that called
  `serve` connects without one.

Open, for the owner:
- The client has no TLS, so `url` is loopback only, as `ws://` is. A
  NATS on another machine needs TLS in `nats-server-rs`'s client first,
  or a `drt p2p` forward.
- `nats-server-rs` is pinned by commit (b6f6af2, its PR #2). The pin
  should move to a tag once that repo has one.

## 2026-12-29, rest: connect_to (asked for by the owner in a Discofetch thread)

Plan: a Cloudflare quick tunnel's name works at the edge before DNS has
it, and a resolver asked early remembers the miss. Discofetch's server on
gx failed with rest's `dns` error for about two minutes per new tunnel.
Let an operator name the host a granted origin is dialled at, so the new
name is never looked up.

Done: `connect_to` on a `rest` allow entry, honoured by `ws` and `kv`,
which share the scope. `changelog.d/rest-connect-to.yaml`. Three tests in
`connectors/rest`. Not tested here: a real quick tunnel, which a cloud
session may not open.

## 2026-12-29, plugins/sshtunnel (asked for by the owner in a Discofetch thread)

Plan: Cloudflare took 5 to 17 minutes that day to publish a new quick
tunnel's name. The owner asked for Pinggy and localhost.run as plugins
beside `plugins/cloudflare`. Both are "connect over SSH and forward a
port", so: one plugin, one table entry per service.

Done: `plugins/sshtunnel`, its line and fixture in
`script/plugin-smoke.sh`, `changelog.d/plugin-sshtunnel.yaml`. Eight tests
against a stand-in SSH service, two through the channel. On a GitHub
runner under drt v0.8.1-dev.100, three tunnels each with the real
services: Pinggy's first answer after 1.5 to 2.3 s, localhost.run's after
2.9 to 5.7 s. Pinggy showed one host key at five addresses in different
regions, localhost.run one set at three.

Not tested: what happens at Pinggy's 60 minutes, and localhost.run
changing a connected tunnel's address.

## 2026-12-29, fs/move, fs/mkdir and plugins beside drt (asked for by the owner in a Discofetch thread)

Plan: programs that sort a person's files need to move them and make
folders, and could only copy and delete. Two gaps found on the way: a
write followed a link out of the grant, and a plugin had to be downloaded
by hand and named by full path.

Done: `fs/move` and `fs/mkdir` over every backend, neither replacing
anything; the jail resolves a link at the final name before writing;
`--plugin` in both install scripts; `manifest` optional in a `plugins`
entry (`crates/drt-plugin/src/installed.rs`).
`changelog.d/fs-move.yaml`, `changelog.d/plugin-beside-drt.yaml`.

Learned: a hard link then a remove is the one portable way to move a file
that refuses in the same step it would have replaced. Directories, and
disks without hard links, still look first and rename after.

Not tested: a page's own filesystem object under `fs/move` (it takes the
trait's default, files only), and a real release's `--plugin` download.

## 2026-12-29, crypto: tokens from other issuers (for a Discofetch thread)

Plan: the owner is adopting Rauthy as Discofetch's login service. Its
tokens were refused by `crypto/jwt_verify {token, jwks}` with `alg`,
because the header was compared byte for byte with DRT's own. Read the
header on the `jwks` path only, and refuse anything but the one thing it
may say.

Done: `IssuerHeader` in `connectors/crypto`, `changelog.d/
crypto-other-issuers.yaml`. The test that pinned the old refusal of a
reordered header is replaced by three. A token from a local Rauthy 0.38.5
verified against its own four-key JWKS.

Open, for the owner: this loosens a rule that was chosen on purpose, so
the pull request waits for him and is not in the merge queue. The answer
does not say which `typ` a token had; a program that must tell an access
token from an ID token reads it from the claims.

## 2026-12-31, rest: any public host (asked for by the owner in a Discofetch thread)

Plan: Discofetch's connector is told at run time where a user's computer is,
and its scope had to list the tunnel services by name. The owner wants
Discofetch to know nothing about them. Its scope also needs `allow_private`,
for its own server on a private address, so a plain "any origin" would have
opened that whole network. So `https://*` is any host, public addresses
only, whatever `allow_private` says.

Done: `connectors/rest`, honoured by `ws` and `kv`, which share the scope.
`changelog.d/rest-any-host.yaml`. Five tests in `connectors/rest`, one case
in `connectors/ws`.

Open, for the owner: this lets a deployment write a scope that was
deliberately not writable before, so the pull request waits for the owner
and is not in the merge queue.

## 2026-12-31, rest: any public host is experimental and off (owner's answer on PR 170)

Plan: the owner is afraid of the any-host form being misunderstood, and wants
it tied by default to "that experimental feature", and still easy to turn on.
DRT has no experimental switch to reuse, so this adds one to the scope, named
as Discofetch names its own (`experimental_commands_ask`).

Done: `https://*` is refused at startup unless the scope has
`experimental_any_host: true`. The refusal says what it opens, that naming
hosts is the other way, and the line to add. The switch grants nothing alone.
`ws` takes the same one. `kv` never takes any host: its scope is one URL. The
entry above and the first fragment said it did, which was wrong.

Still open, for the owner: the pull request waits for them, not in the queue.

## 2027-01-01 run: capability audit for the root program

Plan: Michael asked (relayed, run unattended) for a meta capability that
lets the root program see every capability call below it, for
Discofetch's slot timeline, stacked on PR 173 (issue 172) and shipped in
a full dev build. Hook point: `Dispatcher::route_as`, the one place every
call's grant decision is made. One branch, claude/project-thread-3kt15n,
based on claude/project-thread-dintiy.

Done: `capabilities/audit` in `crates/drt-connector/src/audit.rs`;
events ride the existing connector-notice path onto the root's queue.
Only a provenance root may watch. Test: `crates/drt/tests/capability_audit.rs`.

Learned: a plugin cannot do this. A plugin is a connector, reached only
after the dispatcher granted the call, so it never sees a refusal and
never sees another family's calls.
