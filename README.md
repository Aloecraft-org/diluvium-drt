# DRT — the Diluvium RunTime

The runtime environment for [Diluvium](https://github.com/Aloecraft-org/diluvium):
swarm, transparent host with root config, hostcall connectors, orchestration,
transport, observability, and the attachable REPL. DRT embeds the diluvium
language core via FFI; installing DRT gets you everything.

The split, in one paragraph: **diluvium** is purely the language — a
100%-backward-compatible extension of Lua, with the `dv.h` instance ABI as its
embedding surface. **DRT** (this repo, Rust) is everything around a running
program. The two are concentric, not parallel: there is never a second runtime
with different behavior for the same program.

Read [`SPEC.md`](SPEC.md) first — it is the founding spec and the map of this
repository. [`GUARANTEES.md`](GUARANTEES.md) says what this runtime does and
does not promise; [`doc/doc_old/Hostcall.md`](doc/doc_old/Hostcall.md) is the normative
hostcall encoding (moved here from diluvium).

## Workspace

| crate | what |
|---|---|
| [`crates/drt-hostcall`](crates/drt-hostcall) | The hostcall encoding as serde types: request/reply, status enum, token space. Implements `doc/doc_old/Hostcall.md`. |
| [`crates/drt-caps`](crates/drt-caps) | Capability grammar: effect × capability × scope, `host:fs/*` pattern match (same semantics as `dvs_holds`), attenuation check, provenance chain. |
| [`crates/drt-config`](crates/drt-config) | Manifest/config schema. The serde types are the source of truth; one shape at every depth — host-config and spawn-request are the same object. |
| [`crates/drt-platform`](crates/drt-platform) | The leaf adapters: clock, entropy, the fs backend (a disk, or a page's memory) and stdio, `cfg`-gated per target so nothing above them is. See [`doc/doc_old/Wasm.md`](doc/doc_old/Wasm.md). |
| [`crates/drt-connector`](crates/drt-connector) | The `Connector` trait, registry, capability gating, and the dispatcher that guarantees every drained request is answered. Mocks implement the same trait; guests cannot tell. |
| [`crates/drt-swarm`](crates/drt-swarm) | The swarm: `dvs.c` semantics ported over the `Engine` seam (instance table, attenuated caps with provenance, lifecycle drain, budgets, hibernation + `wake_on_message`); the snapshot store; endpoint refs. |
| [`crates/drt`](crates/drt) | The binary: `run` \| `start` \| `repl` \| `p2p` \| `ssh` \| `ldap` \| `ps` — see SPEC.md §13a. |
| [`crates/drt-web`](crates/drt-web) | The browser tier: the same `drt`, C core linked in, behind a terminal contract a page attaches xterm.js to. See [`doc/doc_old/Browser.md`](doc/doc_old/Browser.md). |
| [`connectors/`](connectors) | Connector implementations, each feature-gated: `time`, `crypto`, `aloecrypt` (ML-DSA signatures and ML-KEM encryption from aloecrypt_core, every private key a label in the host), `fs` (a granted directory, or the places a command line grants: each `-G`, the program file, and a path typed as an argument once the program claims it with `fs/claim`), `sql` and `data` (each a granted directory), `rest` and `ssmtp` (each an allowlist), `ldap` (one directory server and a subtree of it: `host:ldap/bind` checks a password and answers the user's groups, `host:ldap/search`, and `drt ldap` from a terminal), `xmpp` (one chat account: a program holds sessions by handle to send, receive and set presence, never the password, and writes only to whom the scope allows), `ssh` (client, `host:ssh/exec` and the interactive `host:ssh/shell`), `exec` (local, `host:exec/run`, wired only by name and announced when it is), `socket` and `ws` (each an allowlist; `ws` is what `stdlib:browser-access` signals over), `net` (a connection to an address a node holds by handle; natively WebSocket both ways, in a page over a transport the page hands in), `kv` (one topic of a signalling server's kv store), and `listen`, the inbound half. |

## Building

```
cargo build
cargo test
```

A C toolchain is required: the `diluvium` crates arrive as a git dependency
and `diluvium-sys` compiles the amalgamated C core from that checkout. Try
it:

```
cargo run -p drt -- run examples/hello.dlua
```

A deployment is a config plus a program. The config names the ceiling and
wires each connector to a *place*; the program names resources inside those
places, and the config never carries an application's filenames
([`examples/deployment.json`](examples/deployment.json)):

```
cargo run -p drt -- run --config examples/deployment.json
```

An ill-scoped grant or an unreachable scope fails at startup, by name —
never as a mystifying `denied` at first call.

## Installing

One static binary, no runtime dependencies:

```sh
curl -fsSL https://software.aloecraft.org/releases/diluvium-drt/latest/start-drt.sh | sh
```

That installs the latest stable release, verified against its
`SHA256SUMS.txt`. Every release also carries the same script as
`install.sh` and `get.sh`, each pinned to that release: `install` puts it
on your PATH, `get` drops the verified binary in the current directory.

```sh
sh start-drt.sh --version v0.8.0     # install a release (-r, --release)
sh start-drt.sh get                  # download only
sh start-drt.sh list                 # list-all adds candidates and dev builds
sh start-drt.sh check                # what is installed, and which is in use
sh start-drt.sh use v0.8.0           # switch between installed releases
sh start-drt.sh remove v0.8.0        # or every release, with no version
sh start-drt.sh --help               # the rest; piped: curl … | sh -s -- --help
```

Every copy takes every command, so one alias covers all of it:

```sh
alias get-drt='curl -fsSL https://diluvium.aloecraft.org/get | sh -s --'
get-drt                    # the latest drt, here
get-drt install v0.8.0     # or list, check, use, remove
```

On Windows, the same script in PowerShell, with the same commands:

```powershell
irm https://software.aloecraft.org/releases/diluvium-drt/latest/start-drt.ps1 | iex
& ([scriptblock]::Create((irm https://software.aloecraft.org/releases/diluvium-drt/latest/get-drt.ps1))) install v0.8.0
```

Releases live side by side under `<prefix>/share/drt/versions/`, with
`<prefix>/bin/drt` linked to the one in use. The prefix is `/usr/local`
when writable, else `~/.local`; `--prefix` overrides it. `--slim` takes
the size profile. The script prefers the release mirror and falls back to
GitHub Releases; `DRT_MIRROR=file:///mnt/xfer/drt` installs from a
directory you already have. An install also sets up tab completion for
bash (with the bash-completion package), zsh, fish and PowerShell; zsh
outside `/usr/local` and PowerShell need one line in your profile, which
the install prints.

Or take the binary yourself. The names are `doc/doc_old/ALIGNMENT.md` §4's,
`drt_<os>_<arch>[_<libc>]`, the profile last:

```sh
# also drt_linux_arm64_musl, drt_darwin_arm64, drt_darwin_x86_64,
# drt_windows_x86_64.exe, and each with _slim before the extension
BASE=https://github.com/Aloecraft-org/diluvium-drt/releases/latest/download
curl -fLO $BASE/drt_linux_x86_64_musl
curl -fLO $BASE/SHA256SUMS.txt
sha256sum --ignore-missing -c SHA256SUMS.txt      # shasum -a 256 -c on macOS
chmod +x drt_linux_x86_64_musl && ./drt_linux_x86_64_musl --version
```

Every release carries `BUILDINFO.txt` and `SHA256SUMS.txt`. `BUILDINFO`
names the diluvium revision inside the binary and the dv ABI it speaks —
`drt buildinfo` asks the binary itself, so "which diluvium is in here" is
read off the artifact rather than inferred from a tag. See
[`doc/doc_old/Release.md`](doc/doc_old/Release.md).

Tab completion: add `eval "$(drt completions bash)"` to `~/.bashrc`, or
`eval "$(drt completions zsh)"` to `~/.zshrc` after `compinit`. In
PowerShell, add `drt completions powershell | Out-String | Invoke-Expression`
to `$PROFILE`. `fish` and `elvish` are there too.

## What you can do with it today

```
drt run prog.dlua                    # one program, to completion
drt prog.dlua a b                    # the same, and a b are the program's `arg`
drt -Gfsr ./data -Gfsw ./out prog.dlua in.txt   # grant places: -Gfsr read, -Gfsw write, -Gfsrw both
drt repl                             # a REPL, which is an instance
drt repl --unsafe                    # ... with os, io and require in scope
drt --config app.json start          # the deployment: swarm + listeners + relay
drt --config rv.json start           # the rendezvous relay, on its own
drt p2p --listen 5000                # serve the REPL on a UDP port; prints the record that calls it
ssh -o ProxyCommand="drt p2p drt://signal.example/v1/xps" me@xps   # call a peer, direct
drt p2p drt://signal.example/v1/xps -p 8080:80            # or map a port to it
drt p2p --park drt://signal.example/v1/xps --H auth=…     # answer calls for a name
drt p2p --listen-ws 6080 --forward 10.0.0.5:3389   # a page's WebSocket in, one TCP target out (websockify)
drt p2p --listen-ws 6080 --forward drt://signal.example/v1/pc   # ... or out over p2p to a peer
drt p2p --match 8443                 # be the signalling server
drt p2p --match 8443 --kv ./kv       # ... keeping a kv store; drt kv get|put|ls|watch its keys
drt p2p --match 8443 --status-token-file ./tok   # ... with GET /v1/status; get-drt.sh status-page fetches the page
drt --config jwks.json start         # stdlib:jwks: signing keys' public halves, at /.well-known/jwks.json
drt --config p2p.json p2p            # any role, with the token in a 0600 file
drt start --config session.json      # stdlib:session: LDAP sign-in, TOTP or webhook, forward auth (doc/doc_old/Session.md)
drt --config nc.json netcheck        # what can this network do, with the evidence
drt --config st.json start           # a STUN server: what address did that come from
drt --config br.json start           # --listen-ws as a `bridge` block: one host:port or drt:// target
drt --config tn.json start           # a TURN relay, for what cannot be punched
drt --config wg.json start           # a WireGuard peer, in the process or in userspace
drt wg keygen                        # a key pair, so wireguard-tools is not needed
drt wg check --config wg.json        # what is wrong with that block, binding nothing
```

**A server is a config block plus a program, and `start` runs both.** The
five blocks that serve — `relay`, `stun`, `bridge`, `turn`, `wireguard` —
each used to have a verb of its own, because a block with no program had no
other way to run. Each has one now: `stdlib:<name>` is a reader that prints what its
block reports, carried inside the binary, so `"entry": "stdlib:relay"` is
the whole difference between a config and a deployment. A deployment that
does more than report — a relay that is *asked* before it admits a leg —
names its own program instead, which is what `examples/rendezvous` is.

[`doc/doc_old/Relay.md`](doc/doc_old/Relay.md) is the SSH-to-anything-from-anywhere recipe,
including the control plane a supervisor uses for presence, metering and
arbitration.

The device half can also be a browser tab: a page that parks a leg runs an
SSH server, and the caller line above is unchanged — same client, same
`ProxyCommand`, a terminal inside a page.
[`doc/doc_old/Browser.md`](doc/doc_old/Browser.md) is the recipe.

**Reaching a machine that has no address** is a ladder, and every rung is
above: `netcheck` says what the network can do, `stun` measures the NAT
mapping that decides it, the relay carries what cannot be reached directly,
`turn` carries what a browser needs — and `wireguard` is what runs *over* a path
once there is one, so `ssh/exec` and `rest` reach a fetchpoint with no new
plumbing, because it is just an IP address.
[`doc/doc_old/WireGuard.md`](doc/doc_old/WireGuard.md) sizes that last rung honestly,
including what is and is not proven about hole punching.

`drt ps` reaches a deployment running in another process over its `ssh`
listener (SPEC.md §13a), and the same questions are `:ps` and friends in a
REPL the deployment serves. REPL *attach*, a REPL wired into a running
instance's state, is still ahead.

A seams-only build (`--no-default-features`) compiles the traits without the
C core. The wasm targets link the C core in — `drt` itself builds for
`wasm32-wasip2` and runs under wasmtime, and `drt-web` is the same runtime
for a page, where the examples pass through an in-page shell in Chromium;
the plan and the recipes for both are [`doc/doc_old/Wasm.md`](doc/doc_old/Wasm.md).

## Writing a program

A program reaches the host through the **`host` library**, and the smallest
useful one is a line:

```lua
print(host.time())        -- drt run hello.dlua
```

`host` is where anything that costs a grant lives — the clock, entropy, the
filesystem, sql, spawning:

```lua
host.time()                          -- wall-clock ms
host.monotonic()                     -- ms for intervals, this process's epoch
host.crypto.random(16)               -- hex
host.fs.read("note.txt")             -- raises on non-ok, with the refusal's own words
host.fs.try_read("note.txt")         -- value, status, detail — a denial is an answer
host.call("sql/exec", {sql = "..."}) -- any connector by name
host.try("sql/exec", {sql = "..."})  -- the same, without the raise
host.call("exit", {code = 2})        -- end now, with this exit status (0 to 255)
```

`exit` needs no grant. `drt run`, `drt <file>` and the REPL's `:run` answer
it; a deployment under `drt start` does not (not built), and the call is
`denied` there.

**A program can be more than one file.** Every `.dlua` or `.lua` beside the
entry is a module, and `require("text.case")` is `text/case.dlua` in the
node's own directory:

```lua
local case = require("text.case")   -- text/case.dlua, beside the entry
```

The guest still cannot open a file. The host walks the node's directory
before the program starts and compiles what it finds, so `require` is a
lookup in a table that already exists — no search path, no filesystem, no
capability, and nothing reachable outside the directory the node ships as.
[`examples/25-modules`](examples/25-modules) is the shortest version and
[`doc/doc_old/Modules.md`](doc/doc_old/Modules.md) is the mechanism.

**`time.now()` does not exist, and the error is misleading.** `time` *is* a
library — the pure calendar one, `time.iso` / `time.parse` / `time.fields` —
so `time.now()` answers `attempt to call a nil value (field 'now')`, which
reads as a broken runtime rather than a wrong name. The clock is not there
because a clock is not pure: it costs a grant, a connector answers it, and
the answer lands in the log so a replay replays the same moment. That is
`host.time()`.

[`examples/hello.dlua`](examples/hello.dlua) is one deployment seen from
inside, run it two ways and compare;
[`examples/12-under-the-hood`](examples/12-under-the-hood) makes two of these
calls twice — by hand on the raw `host/calls` queue pair, then through the
library — which is what every call above does underneath.
[`doc/doc_old/HostBaseline.md`](doc/doc_old/HostBaseline.md) says which of these every DRT host
must answer — the browser tier included — and the rules that make an absent one
safe rather than mysterious.

## License

Apache-2.0, same as diluvium.
