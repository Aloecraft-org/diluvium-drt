#!/bin/sh
# Built plugins, run. Each one prints its manifest, and each whose family
# the given drt does not carry itself then answers a real call: drt starts
# it from that manifest and runs a program that asks it for something.
#
#   script/plugin-smoke.sh <drt> <plugin binary>...
#
# The drt needs the plugin channel (`full`, or any build with `plugins`).
# A family the drt carries itself is refused as a plugin by name
# (`check_plugin_names`, crates/drt/src/connectors.rs), so for that one the
# manifest is all that can be asked here. release.yml runs this on every
# target over the binaries it is about to publish; ci.yml's `plugins` job
# runs it under a drt without `xmpp`.
#
# Surface
#
# Entry point: the command line above.
#
# Fan-out: `families` below, one line per family that ships as a plugin,
# and a `fixture_<family>` for each one marked `call`. A plugin whose
# family has no line fails this script: a binary that is published is a
# binary something ran.
set -eu

# family, then how it is checked:
#   call      `fixture_<family>` sets up a call the plugin answers alone.
#   manifest  the manifest only; the rest of the line says why.
families() {
    cat <<'EOF'
aloelite call
nats call
webauthn call
xmpp manifest a call needs an XMPP server, which plugins/xmpp's own tests start
cloudflare call
sshtunnel call
EOF
}

# A fixture writes three files in the directory it runs in: `scope.json`,
# the scope the deployment hands the plugin; `app.dlua`, the program; and
# `expected.txt`, what the program must print.

fixture_aloelite() {
    echo '{ "volume_file": "smoke.aloe" }' > scope.json
    cat > app.dlua <<'EOF'
local vol = host.call("aloelite/create_volume", { name = "smoke" })
local m = host.call("aloelite/mount", { volume = vol.id })
host.call("aloelite/create_entry", { mount = m, path = "/one.txt", data = "first" })
print("read", host.call("aloelite/read_all", { mount = m, path = "/one.txt" }))
host.call("aloelite/unmount", { mount = m })
EOF
    printf 'read\tfirst\n' > expected.txt
}

# The plugin is the server too: the scope lets the program start one on a
# port the system picks, and the program talks to itself through it.
fixture_nats() {
    echo '{ "serve": "127.0.0.1:0", "publish": ["smoke.*"], "subscribe": ["smoke.*"] }' > scope.json
    cat > app.dlua <<'EOF'
local server = host.call("nats/serve", {})
local c = host.call("nats/connect", {})
host.call("nats/subscribe", { handle = c.handle, subject = "smoke.*" })
host.call("nats/publish", { handle = c.handle, subject = "smoke.one", data = "first" })
local got = host.call("nats/recv", { handle = c.handle })
print("recv", got.events[1].subject, got.events[1].data)
host.call("nats/close", { handle = c.handle })
host.call("nats/close", { handle = server.handle })
EOF
    printf 'recv\tsmoke.one\tfirst\n' > expected.txt
}

fixture_webauthn() {
    echo '{ "rp_id": "example.com", "origins": ["https://pass.example.com"] }' > scope.json
    cat > app.dlua <<'EOF'
local begun = host.call("webauthn/register_begin", { user_id = "u-1", user_name = "ada" })
-- `options` is JSON text, the document a page hands its browser.
print("challenge", #begun.challenge_id > 0, begun.options:find('"id":"example.com"', 1, true) ~= nil)
EOF
    printf 'challenge\ttrue\ttrue\n' > expected.txt
}

# `list` and a refused port are the calls that need no Cloudflare.
fixture_cloudflare() {
    echo '{ "ports": [8080] }' > scope.json
    cat > app.dlua <<'EOF'
print("open", #host.call("cloudflare/list", {}))
local _, status, detail = host.try("cloudflare/open", { port = 22 })
print("port 22", status, detail:find("not in this plugin's scope", 1, true) ~= nil)
EOF
    printf 'open\t0\nport 22\terror\ttrue\n' > expected.txt
}

# The same two calls, which need no service either.
fixture_sshtunnel() {
    echo '{ "ports": [8080], "services": ["pinggy"] }' > scope.json
    cat > app.dlua <<'EOF'
print("open", #host.call("sshtunnel/list", {}))
local function refused(service, port, why)
  local _, status, detail = host.try("sshtunnel/open", { service = service, port = port })
  print(service, port, status, detail:find(why, 1, true) ~= nil)
end
refused("pinggy", 22, "port 22 is not in this plugin's scope")
refused("localhost.run", 8080, "localhost.run is not in this plugin's scope")
EOF
    printf 'open\t0\npinggy\t22\terror\ttrue\nlocalhost.run\t8080\terror\ttrue\n' > expected.txt
}

# depth: the run

fail() {
    echo "plugin-smoke: $*" >&2
    exit 1
}

# A path that still names the file from another directory. A drive letter
# is how a Windows runner spells an absolute one.
absolute() {
    case "$1" in
        /* | [A-Za-z]:*) printf '%s\n' "$1" ;;
        *) printf '%s/%s\n' "$PWD" "$1" ;;
    esac
}

[ $# -ge 2 ] || fail "usage: $0 <drt> <plugin binary>..."
drt=$(absolute "$1")
shift
carried=$("$drt" buildinfo | tr -d '\r' | sed -n 's/^connectors: //p')
[ -n "$carried" ] || fail "$drt buildinfo names no connectors"

for plugin in "$@"; do
    name=$(basename "$plugin")
    plugin=$(absolute "$plugin")
    work=$(mktemp -d)
    "$plugin" --manifest > "$work/manifest.json" || fail "$name would not print its manifest"
    family=$(tr -d '\r' < "$work/manifest.json" | sed -n 's/^ *"family": *"\([^"]*\)".*/\1/p')
    [ -n "$family" ] || fail "$name printed a manifest that names no family"
    line=$(families | sed -n "s/^$family \(.*\)/\1/p")
    how=${line%% *}
    why=${line#"$how"}
    [ -n "$how" ] || fail "$name serves '$family', which script/plugin-smoke.sh has no line for"

    case ",$carried," in
        *",$family,"*)
            echo "$name: manifest ok ($family); this drt carries $family itself, so no call"
            rm -rf "$work"
            continue
            ;;
    esac
    case "$how" in
        call) ;;
        *)
            echo "$name: manifest ok ($family);$why, so no call"
            rm -rf "$work"
            continue
            ;;
    esac

    (
        cd "$work"
        "fixture_$family"
        printf '{"program":{"path":"app.dlua"},"caps":[{"capability":"host:%s/*"}],"plugins":{"%s":{"manifest":"manifest.json","scope":%s}}}\n' \
            "$family" "$family" "$(cat scope.json)" > deploy.json
        if ! "$drt" start --config deploy.json > raw.txt 2> stderr.txt; then
            cat stderr.txt >&2
            fail "$name: drt start failed"
        fi
        tr -d '\r' < raw.txt > printed.txt
        if ! diff -u expected.txt printed.txt; then
            cat stderr.txt >&2
            fail "$name: the program did not print what it should have"
        fi
    )
    echo "$name: manifest ok ($family); a program under drt called it and got its answer"
    rm -rf "$work"
done
