#!/usr/bin/env bash
#
# run-all.sh — run every numbered example and diff its output against the
# expected.txt beside it.  This is the gate that keeps the example set from
# rotting: an example whose output has drifted from its README fails here.
#
# Dependencies: bash, and coreutils + sed + diff.  Nothing else — in
# particular no jq, so meta.json is read by the small JSON reader below.
# (17-serving-http's own demo.sh uses curl to be its client; that is the
# example's dependency, not the gate's.)

set -o pipefail

SELF=${0##*/}
HERE=$(cd -- "$(dirname -- "$0")" && pwd)
# Another directory in this layout, run by this same gate: the
# determinism corpus in tests/determinism/ is one.
if [ -n "${EXAMPLES_DIR:-}" ]; then
    HERE=$(cd -- "$EXAMPLES_DIR" && pwd)
fi

usage() {
    cat <<EOF
$SELF — run every example in $HERE and diff it against its expected.txt.

usage: $SELF [options] [example ...]

Each examples/NN-*/ directory that contains a meta.json is one example.
For each, $SELF changes into that directory, runs meta.json's "cmd" with
stdout and stderr merged, applies meta.json's "normalise" sed expressions
to both that output and expected.txt, and diffs the two.  It prints one
ok/FAILED line per example, the diff for each failure, and a summary.

It exits non-zero if any example that RAN failed.  An example skipped for
needing a network is never counted as a pass — it is printed as
"skipped (needs network)" and named again in the summary.

options:
  --net        Also run examples whose meta.json sets "needs_network": true.
               Without this they are skipped, loudly.
  --privileged Also run examples whose meta.json sets "needs_privilege".
               These need something the process must be GIVEN -- creating a
               tunnel interface needs CAP_NET_ADMIN -- so they cannot run in
               an ordinary CI job and are skipped, loudly, without this.
  --list       List the examples that would run, and exit.
  --keep       Do not restore each example directory after its run.  Use
               this to inspect files an example wrote; without it, every
               directory is put back the way it was found.
  -h, --help   This text.

arguments:
  Any number of example names.  A name matches if it is a prefix of, or a
  substring of, the directory name — so "04", "04-files" and "files" all
  select examples/04-files.  With no names, every example runs.

environment:
  DRT          The drt binary to test.  Defaults to "drt" from PATH.  It is
               resolved to an absolute path and put on PATH under the name
               "drt", so a meta.json "cmd" always spells the command the
               README spells, and CI can point this at a build.

               Build it with --features full.  A bare `cargo build` is a
               SLIM binary -- no sql, ssh, rest, netcheck, p2p or relay
               -- and twenty-four of these examples need those, so they
               are skipped rather than run and diffed:

                   cargo build --release --features full
                   DRT=../target/release/drt ./$SELF

  TIMEOUT      Seconds any one example may run before it is killed and
               reported as timed out.  Default 120; 0 disables.  Needs
               coreutils' timeout(1); without it the runs are unbounded.

  LC_ALL is pinned to C for the runs, so sed, diff and any sorted output
  are collation-stable.  Nothing else about the environment is changed.

An NN-* directory with no meta.json is reported as "NO META" and fails the
run.  It is not skipped quietly: a directory the gate cannot check does not
get to sit inside a set that reports itself as passing.  Give it a meta.json.

meta.json:
  {
    "name":          "04-files",          # informational
    "teaches":       "...",               # informational
    "cmd":           "drt run app.dlua",  # run by bash, stdout+stderr captured
    "needs_network": false,               # true => skipped unless --net
    "needs_build":   "full",              # skipped unless `drt buildinfo`
                                          # reports this profile.  A list
                                          # names several, and any one of
                                          # them will do.
                                          # `cargo build` with no flags
                                          # is SLIM.
    "needs_features": ["numeric"],        # skipped unless `drt buildinfo`
                                          # lists every one of them under
                                          # `features` -- what the CORE
                                          # inside carries, which a profile
                                          # name does not say
    "needs_privilege": "CAP_NET_ADMIN",   # skipped unless --privileged;
                                          # the string names what is needed
    "needs_unix":    true,                # skipped, by name, on a host that
                                          # is not unix.  No flag turns it
                                          # on: the example is written in
                                          # unix's own vocabulary, and no
                                          # argument to this script can give
                                          # a Windows host a /bin/sh to run
                                          # it with.
    "needs_listener": true,               # binds a port: run here and under
                                          # wasmtime, skipped in the browser
    "backings":      "storage.js",        # the browser suite only: a module
                                          # beside the example whose exports
                                          # are the connector families the
                                          # page hands its terminal.  Not
                                          # read here.
    "normalise":     ["s|a|b|"]           # sed -e, applied to BOTH sides
  }

  "normalise" exists for output that cannot be byte-stable (a clock
  reading, a line number).  Each expression is applied to the actual output
  and to expected.txt, in order, so a well-written one is idempotent
  against an expected.txt that already carries its placeholder.
EOF
}

# ---------------------------------------------------------------------------
# A JSON reader, for exactly the shape a meta.json has: one flat object whose
# values are strings, booleans, numbers, or arrays of strings.  Values of any
# other shape are skipped rather than rejected, so an unknown key with a
# nested value does not break the run.
# ---------------------------------------------------------------------------

_j_s=""     # document
_j_i=0      # cursor
_j_n=0      # length
j_err=""

# Does this bash's printf understand \uXXXX?  Decided once, so a meta.json
# that uses one gets an error rather than a mangled expression.
if [ "$(printf '\u0041' 2>/dev/null)" = "A" ]; then _j_u=1; else _j_u=0; fi

j_fail() { j_err=$1; return 1; }

j_ws() {
    while [ "$_j_i" -lt "$_j_n" ]; do
        case ${_j_s:$_j_i:1} in
            ' '|$'\t'|$'\r'|$'\n') _j_i=$((_j_i + 1)) ;;
            *) return 0 ;;
        esac
    done
}

# Reads a quoted string at the cursor.  Result in $REPLY.
j_string() {
    REPLY=""
    [ "${_j_s:$_j_i:1}" = '"' ] || j_fail "expected a string at byte $_j_i" || return 1
    _j_i=$((_j_i + 1))
    local c u
    while [ "$_j_i" -lt "$_j_n" ]; do
        c=${_j_s:$_j_i:1}; _j_i=$((_j_i + 1))
        case $c in
            '"') return 0 ;;
            '\')
                c=${_j_s:$_j_i:1}; _j_i=$((_j_i + 1))
                case $c in
                    n)  REPLY=$REPLY$'\n' ;;
                    t)  REPLY=$REPLY$'\t' ;;
                    r)  REPLY=$REPLY$'\r' ;;
                    b)  REPLY=$REPLY$'\b' ;;
                    f)  REPLY=$REPLY$'\f' ;;
                    '/'|'\'|'"') REPLY=$REPLY$c ;;
                    u)  u=${_j_s:$_j_i:4}; _j_i=$((_j_i + 4))
                        [ "$_j_u" = 1 ] || j_fail "\\u$u needs a newer bash" || return 1
                        REPLY=$REPLY$(printf "\\u$u") ;;
                    *)  j_fail "bad escape \\$c at byte $_j_i" || return 1 ;;
                esac ;;
            *) REPLY=$REPLY$c ;;
        esac
    done
    j_fail "unterminated string"
}

# Reads a bare literal (true / false / null / a number).  Result in $REPLY.
j_literal() {
    REPLY=""
    local c
    while [ "$_j_i" -lt "$_j_n" ]; do
        c=${_j_s:$_j_i:1}
        case $c in
            ','|'}'|']'|' '|$'\t'|$'\r'|$'\n'|'') break ;;
            *) REPLY=$REPLY$c; _j_i=$((_j_i + 1)) ;;
        esac
    done
    [ -n "$REPLY" ] || j_fail "expected a value at byte $_j_i"
}

# Consumes one value of any shape, discarding it.
j_skip() {
    local depth=0 c
    j_ws
    case ${_j_s:$_j_i:1} in
        '"') j_string; return $? ;;
        '['|'{') ;;
        *) j_literal; return $? ;;
    esac
    while [ "$_j_i" -lt "$_j_n" ]; do
        c=${_j_s:$_j_i:1}
        case $c in
            '"') j_string || return 1; continue ;;
            '['|'{') depth=$((depth + 1)) ;;
            ']'|'}') depth=$((depth - 1)) ;;
        esac
        _j_i=$((_j_i + 1))
        [ "$depth" -gt 0 ] || return 0
    done
    j_fail "unterminated array or object"
}

# Reads an array of strings at the cursor into J_ARR.  The key is for the
# error message only.
j_strings() {
    local key=$1
    J_ARR=()
    [ "${_j_s:$_j_i:1}" = '[' ] || { j_err="\"$key\" is not an array"; return 1; }
    _j_i=$((_j_i + 1))
    j_ws
    if [ "${_j_s:$_j_i:1}" = ']' ]; then
        _j_i=$((_j_i + 1))
        return 0
    fi
    while :; do
        j_ws
        j_string || return 1
        J_ARR[${#J_ARR[@]}]=$REPLY
        j_ws
        case ${_j_s:$_j_i:1} in
            ',') _j_i=$((_j_i + 1)) ;;
            ']') _j_i=$((_j_i + 1)); return 0 ;;
            *) j_err="expected ',' or ']' in \"$key\""; return 1 ;;
        esac
    done
}

# ---------------------------------------------------------------------------
# meta.json -> meta_cmd, meta_net, meta_name, meta_priv, meta_unix,
# meta_build[], meta_norm[], meta_feat[]
# ---------------------------------------------------------------------------

parse_meta() {
    local file=$1 key
    meta_cmd=""; meta_net="false"; meta_name=""; meta_norm=(); j_err=""
    meta_build=(); meta_priv=""; meta_feat=(); meta_unix="false"

    _j_s=$(cat -- "$file") || { j_err="cannot read it"; return 1; }
    _j_n=${#_j_s}; _j_i=0

    j_ws
    [ "${_j_s:$_j_i:1}" = '{' ] || { j_err="top level is not a JSON object"; return 1; }
    _j_i=$((_j_i + 1))
    j_ws
    if [ "${_j_s:$_j_i:1}" = '}' ]; then return 0; fi

    while :; do
        j_ws
        j_string || return 1
        key=$REPLY
        j_ws
        [ "${_j_s:$_j_i:1}" = ':' ] || { j_err="expected ':' after \"$key\""; return 1; }
        _j_i=$((_j_i + 1))
        j_ws
        case $key in
            cmd)           j_string  || return 1; meta_cmd=$REPLY ;;
            name)          j_string  || return 1; meta_name=$REPLY ;;
            needs_network) j_literal || return 1; meta_net=$REPLY ;;
            needs_build)
                # One profile name, or a list of them: the profiles whose
                # feature set this example needs.  A lone string was the
                # only shape until v0.7.0-rc.2's `windows` profile -- `full`
                # minus `exec` -- gave fourteen examples two profiles to
                # name.  That profile is gone and every example names one
                # again, but the list shape stays: reading it costs nothing,
                # and the next profile that is a near-superset of another
                # will want it.
                if [ "${_j_s:$_j_i:1}" = '[' ]; then
                    j_strings "$key" || return 1
                    meta_build=(${J_ARR[@]+"${J_ARR[@]}"})
                else
                    j_string || return 1; meta_build=("$REPLY")
                fi ;;
            needs_privilege) j_string || return 1; meta_priv=$REPLY ;;
            needs_unix)
                # Read as a literal the way `needs_network` is, and for the
                # same reason: it is a yes/no fact about the example, with
                # nothing to name.  A privilege has a name worth printing --
                # CAP_NET_ADMIN -- and a host either is unix or is not.
                j_literal || return 1; meta_unix=$REPLY ;;
            needs_features)
                j_strings "$key" || return 1
                meta_feat=(${J_ARR[@]+"${J_ARR[@]}"}) ;;
            normalise|normalize)
                j_strings "$key" || return 1
                meta_norm=(${J_ARR[@]+"${J_ARR[@]}"}) ;;
            *) j_skip || return 1 ;;
        esac
        j_ws
        case ${_j_s:$_j_i:1} in
            ',') _j_i=$((_j_i + 1)) ;;
            '}') return 0 ;;
            *) j_err="expected ',' or '}' after \"$key\""; return 1 ;;
        esac
    done
}

# ---------------------------------------------------------------------------
# Snapshot / restore, so a run leaves the tree the way it found it.
# ---------------------------------------------------------------------------

snapshot() {   # snapshot <dir> <into>
    rm -rf -- "$2" && mkdir -p -- "$2" && cp -a -- "$1/." "$2/"
}

restore() {    # restore <dir> <from-snapshot>
    local p
    # Anything the run created that was not there before.
    while IFS= read -r p; do
        [ -e "$2/$p" ] || [ -L "$2/$p" ] || rm -rf -- "$1/$p"
    done < <(cd -- "$1" && find . -mindepth 1 2>/dev/null)
    # Anything the run changed or deleted.
    while IFS= read -r p; do
        cmp -s -- "$2/$p" "$1/$p" 2>/dev/null && continue
        rm -rf -- "$1/$p"
        mkdir -p -- "$(dirname -- "$1/$p")"
        cp -a -- "$2/$p" "$1/$p"
    done < <(cd -- "$2" && find . -mindepth 1 -type f 2>/dev/null)
}

# ---------------------------------------------------------------------------
# Arguments
# ---------------------------------------------------------------------------

want_net=0
want_priv=0
do_list=0
keep=0
selectors=()

while [ $# -gt 0 ]; do
    case $1 in
        --net)      want_net=1 ;;
        --privileged) want_priv=1 ;;
        --list)     do_list=1 ;;
        --keep)     keep=1 ;;
        -h|--help)  usage; exit 0 ;;
        --)         shift; while [ $# -gt 0 ]; do selectors[${#selectors[@]}]=$1; shift; done; break ;;
        -*)         printf '%s: unknown option %s (try --help)\n' "$SELF" "$1" >&2; exit 2 ;;
        *)          selectors[${#selectors[@]}]=$1 ;;
    esac
    shift
done

selected() {   # selected <dirname>
    [ ${#selectors[@]} -eq 0 ] && return 0
    local s
    for s in "${selectors[@]}"; do
        case $1 in *"$s"*) return 0 ;; esac
    done
    return 1
}

# ---------------------------------------------------------------------------
# Collect the examples
# ---------------------------------------------------------------------------

examples=()
uncovered=()
for d in "$HERE"/[0-9][0-9]-*/; do
    [ -d "$d" ] || continue
    n=${d%/}; n=${n##*/}
    selected "$n" || continue
    if [ -f "$d/meta.json" ]; then
        examples[${#examples[@]}]=$n
    else
        uncovered[${#uncovered[@]}]=$n
    fi
done

if [ ${#examples[@]} -eq 0 ] && [ ${#uncovered[@]} -eq 0 ]; then
    if [ ${#selectors[@]} -gt 0 ]; then
        printf '%s: no example in %s matches: %s\n' "$SELF" "$HERE" "${selectors[*]}" >&2
    else
        printf '%s: found no NN-*/meta.json under %s\n' "$SELF" "$HERE" >&2
    fi
    exit 2
fi

if [ "$do_list" = 1 ]; then
    for n in ${examples[@]+"${examples[@]}"}; do printf '%s\n' "$n"; done
    for n in ${uncovered[@]+"${uncovered[@]}"}; do printf '%s   (no meta.json)\n' "$n"; done
    exit 0
fi

# ---------------------------------------------------------------------------
# Resolve the binary under test, and put it on PATH as "drt".
#
# meta.json spells the command the README spells — "drt run app.dlua" — and
# rewriting that text would also rewrite the "$ drt run app.dlua" banners the
# examples echo into their own expected output.  So instead of editing the
# command, we edit PATH.
# ---------------------------------------------------------------------------

DRT=${DRT:-drt}
case $DRT in
    */*) drt_abs=$(cd -- "$(dirname -- "$DRT")" 2>/dev/null && pwd)/$(basename -- "$DRT") ;;
    *)   drt_abs=$(command -v -- "$DRT" 2>/dev/null) ;;
esac

if [ -z "$drt_abs" ] || [ ! -x "$drt_abs" ]; then
    printf '%s: DRT=%s is not an executable I can find.\n' "$SELF" "$DRT" >&2
    printf '    Put drt on PATH, or point DRT at a build:\n' >&2
    printf '        DRT=../target/debug/drt %s\n' "$SELF" >&2
    exit 2
fi

# The demo.sh scripts that honour $DRT get the absolute path too. The
# README's `DRT=../target/release/drt` is relative to examples/, and an
# example runs from inside its own directory, where that path names
# nothing -- so 13 and 15 failed under the documented command while the
# fourteen that only use PATH passed.
DRT=$drt_abs
export DRT

work=$(mktemp -d) || exit 2
trap 'rm -rf -- "$work"' EXIT INT TERM

mkdir -p "$work/bin"
printf '#!/bin/sh\nexec %s "$@"\n' "$(printf '%q' "$drt_abs")" > "$work/bin/drt"
chmod +x "$work/bin/drt"
PATH=$work/bin:$PATH
export PATH
export LC_ALL=C

# A hung example is rot too: it takes CI down with no line naming the culprit.
# timeout(1) is coreutils, but it is not on every box, so this degrades to an
# unbounded run rather than refusing to work.
TIMEOUT=${TIMEOUT:-120}
case $TIMEOUT in
    ''|*[!0-9]*) printf '%s: TIMEOUT=%s is not a whole number of seconds\n' \
                     "$SELF" "$TIMEOUT" >&2; exit 2 ;;
esac
limit=()
if [ "$TIMEOUT" != 0 ] && command -v timeout >/dev/null 2>&1; then
    limit=(timeout -k 5 "$TIMEOUT")
fi

printf 'drt: %s\n' "$drt_abs"
"$drt_abs" buildinfo 2>/dev/null | sed -n 's/^\(version\|profile\): /     \1: /p'

# Which profile this binary is, for the needs_build gate below. `unknown`
# when buildinfo cannot be read at all, and an unknown profile runs
# everything rather than skipping everything -- a gate that silently stops
# checking is worse than one that reports a diff.
drt_profile=$("$drt_abs" buildinfo 2>/dev/null | sed -n 's/^profile: //p')
drt_profile=${drt_profile:-unknown}
# What the CORE inside carries, which the profile name does not say: a full
# build with `numeric` and one without are the same profile and the same
# connectors, and an example that reduces an array can only run on the
# first.  Comma-separated, as `buildinfo` prints it.  Empty when this drt
# predates the field, which -- like an unknown profile -- runs everything
# rather than skipping everything: a gate that silently stops checking is
# worse than one that reports a diff.
drt_features=$("$drt_abs" buildinfo 2>/dev/null | sed -n 's/^features: //p')
if [ "$drt_profile" != full ] && [ "$drt_profile" != unknown ]; then
    printf '\n%s: this is a %s build, so examples needing the full connector\n' "$SELF" "$drt_profile"
    printf '%s  set are skipped.  For the whole set:\n\n' "${SELF//?/ }"
    printf '    cargo build --release --features full -p drt\n'
    printf '    DRT=../target/release/drt ./%s\n' "$SELF"
fi

# Whether this host is unix, for the `needs_unix` gate below.  What that
# gate is really asking is whether the commands an example spells --
# /bin/sh, cat, sleep, an absolute path under /bin -- exist here to be run.
#
# Asked as "is this a Windows shell", not "is this unix", and anything
# unrecognised is taken for unix.  The two mistakes are not the same size:
# a host wrongly called unix runs the example and prints a diff, which is
# loud and someone fixes it, while a host wrongly called Windows quietly
# stops checking and says only "skipped" forever.  That is the same posture
# as the unknown profile above, for the same reason.
#
# Both tells, because each has a hole.  $OSTYPE is fixed when bash itself is
# compiled: Git Bash and MSYS2 say `msys`, Cygwin's bash says `cygwin`, and
# older builds say `win32`.  uname(1) is coreutils, a separate program that
# a stripped-down box might not have, and on those same boxes it answers
# `MINGW64_NT-10.0-20348`, `MSYS_NT-10.0-20348` or `CYGWIN_NT-10.0`.
# Neither tell can be produced by Linux (`linux-gnu`, `Linux`) or macOS
# (`darwin24`, `Darwin`), which is the direction that has to be right.
#
# WSL is caught by neither, and must not be: it is Linux, it has a /bin/sh,
# and an example that needs unix runs there properly.
#
# uname first, because its answer is the more specific one and is what the
# skip line prints.  `host_kind` is only overwritten when $OSTYPE is the
# tell that fired, so that line can never read "skipped ... this is Linux".
host_unix=1
host_kind=$(uname -s 2>/dev/null)
host_kind=${host_kind:-unknown}
case $host_kind in
    MINGW*|MSYS*|CYGWIN*) host_unix=0 ;;
esac
if [ "$host_unix" = 1 ]; then
    case ${OSTYPE:-} in
        msys*|cygwin*|win32*) host_unix=0; host_kind=$OSTYPE ;;
    esac
fi

printf '\n'

# ---------------------------------------------------------------------------
# Run
# ---------------------------------------------------------------------------

MAXDIFF=200
n_ok=0
n_fail=0
failed=()
skipped=()
wrong_build=()
wrong_features=()
unprivileged=()
non_unix=()

for name in ${examples[@]+"${examples[@]}"}; do
    dir=$HERE/$name

    if ! parse_meta "$dir/meta.json"; then
        printf 'FAILED   %-24s meta.json: %s\n' "$name" "$j_err"
        n_fail=$((n_fail + 1)); failed[${#failed[@]}]=$name
        continue
    fi

    if [ -z "$meta_cmd" ]; then
        printf 'FAILED   %-24s meta.json has no "cmd"\n' "$name"
        n_fail=$((n_fail + 1)); failed[${#failed[@]}]=$name
        continue
    fi

    if [ "$meta_net" = "true" ] && [ "$want_net" != 1 ]; then
        printf 'skipped  %-24s (needs network) — pass --net to run it\n' "$name"
        skipped[${#skipped[@]}]=$name
        continue
    fi

    # An example that needs a privilege the process was not given cannot run
    # either, and the failure it would produce -- "cannot create the
    # interface 'drt0'" -- reads like a bug in the example rather than the
    # absence of CAP_NET_ADMIN.  Named and never a pass, like the two above.
    if [ -n "$meta_priv" ] && [ "$want_priv" != 1 ]; then
        printf 'skipped  %-24s (needs %s) — pass --privileged to run it\n' \
            "$name" "$meta_priv"
        unprivileged[${#unprivileged[@]}]=$name
        continue
    fi

    # An example that needs a unix host and is not on one cannot run either,
    # and unlike every other skip here there is no flag that turns it on:
    # no argument to this script can give a Windows host a /bin/sh.
    #
    # This is not the same claim as "the feature is unix-only", and the
    # example that needs it says so.  `exec` is portable from v0.7.0-rc.3:
    # the connector builds and runs on Windows, on a Job Object where unix
    # uses a process group.  What is not portable is 16-exec, which
    # demonstrates it by spelling `sh -c 'exit 3'`, `yes` and
    # `/usr/bin/yes`, and an example written in unix's own vocabulary wants
    # a unix host whatever the connector underneath it can do.
    #
    # Named and never a pass, like the two above.
    if [ "$meta_unix" = "true" ] && [ "$host_unix" != 1 ]; then
        printf 'skipped  %-24s (needs a unix host; this is %s)\n' \
            "$name" "$host_kind"
        non_unix[${#non_unix[@]}]=$name
        continue
    fi

    # An example that needs connectors or verbs this binary does not carry
    # cannot be run, and running it anyway produces a diff that reads like a
    # regression.  `cargo build` with no flags is a SLIM build, and slim is
    # missing sql, ssh, rest, netcheck, tunnel and relay -- so the obvious
    # invocation used to fail eight examples at once, each with a diff whose
    # real content was "this build does not carry that".
    #
    # Skipped, named, and never a pass.  Same rule as the network skip.
    #
    # `needs_build` names the profile whose feature set the example needs,
    # or lists the profiles that carry it.  Windows builds `full` now, the
    # same as every other native target, so an example that names `full`
    # runs there too -- which is why 16-exec is held off a Windows host by
    # `needs_unix` above and not by a profile name.  A profile is what the
    # binary carries; it was never a statement about the platform, and for
    # one release it was being read as one.
    fits=1
    if [ ${#meta_build[@]} -gt 0 ] && [ "$drt_profile" != unknown ]; then
        fits=0
        for p in "${meta_build[@]}"; do
            [ "$p" = "$drt_profile" ] && fits=1
        done
    fi
    if [ "$fits" = 0 ]; then
        printf -v wanted '%s or ' "${meta_build[@]}"
        printf 'skipped  %-24s (needs a %s build; this drt is %s)\n' \
            "$name" "${wanted% or }" "$drt_profile"
        wrong_build[${#wrong_build[@]}]=$name
        continue
    fi

    # And the same for a feature of the core rather than a connector of the
    # binary.  `needs_build` gates on which connectors were compiled in;
    # this gates on what the embedded diluvium carries, which no profile
    # name distinguishes.  Skipped, named, and never a pass, like the four
    # above.  An empty `features` line means the binary does not answer the
    # question, and an unanswered question does not skip anything.
    if [ ${#meta_feat[@]} -gt 0 ] && [ -n "$drt_features" ]; then
        missing=""
        for want in "${meta_feat[@]}"; do
            case ",$drt_features," in
                *",$want,"*) ;;
                *) missing="${missing:+$missing,}$want" ;;
            esac
        done
        if [ -n "$missing" ]; then
            printf 'skipped  %-24s (needs the %s feature; this drt has %s)\n' \
                "$name" "$missing" "${drt_features:-none}"
            # Its own bucket, not `wrong_build`'s.  A cargo feature is added
            # by rebuilding drt with it; a CORE feature is inside the pinned
            # diluvium, and no cargo flag reaches it -- so the advice that
            # fits a missing connector is wrong here, and being told to
            # rebuild with --features full when that cannot possibly help is
            # worse than being told nothing.
            wrong_features[${#wrong_features[@]}]=$name
            continue
        fi
    fi

    if [ ! -f "$dir/expected.txt" ]; then
        printf 'FAILED   %-24s no expected.txt beside meta.json\n' "$name"
        n_fail=$((n_fail + 1)); failed[${#failed[@]}]=$name
        continue
    fi

    snap=$work/snap.$name
    have_snap=0
    if [ "$keep" != 1 ] && snapshot "$dir" "$snap"; then have_snap=1; fi

    ( cd -- "$dir" && exec ${limit[@]+"${limit[@]}"} bash -c "$meta_cmd" ) \
        > "$work/actual.raw" 2>&1
    status=$?

    [ "$have_snap" = 1 ] && restore "$dir" "$snap"

    if [ ${#limit[@]} -gt 0 ] && { [ "$status" = 124 ] || [ "$status" = 137 ]; }; then
        printf 'FAILED   %-24s timed out after %ss (set TIMEOUT= to change)\n' \
            "$name" "$TIMEOUT"
        n_fail=$((n_fail + 1)); failed[${#failed[@]}]=$name
        continue
    fi

    if [ ${#meta_norm[@]} -gt 0 ]; then
        seds=()
        for e in "${meta_norm[@]}"; do seds[${#seds[@]}]="-e"; seds[${#seds[@]}]=$e; done
        if ! sed "${seds[@]}" "$work/actual.raw" > "$work/actual.txt" 2>"$work/sed.err" ||
           ! sed "${seds[@]}" "$dir/expected.txt" > "$work/expect.txt" 2>>"$work/sed.err"; then
            printf 'FAILED   %-24s meta.json "normalise" is not valid sed:\n' "$name"
            sed 's/^/           /' "$work/sed.err"
            n_fail=$((n_fail + 1)); failed[${#failed[@]}]=$name
            continue
        fi
    else
        cp -- "$work/actual.raw" "$work/actual.txt"
        cp -- "$dir/expected.txt" "$work/expect.txt"
    fi

    if diff -u "$work/expect.txt" "$work/actual.txt" > "$work/diff.txt" 2>&1; then
        if [ "$status" = 0 ]; then
            printf 'ok       %-24s %s\n' "$name" "$meta_cmd"
        else
            printf 'ok       %-24s %s   [exit %d]\n' "$name" "$meta_cmd" "$status"
        fi
        n_ok=$((n_ok + 1))
    else
        printf 'FAILED   %-24s %s   [exit %d]\n' "$name" "$meta_cmd" "$status"
        printf '           --- expected.txt      +++ actual\n'
        sed -e '1,2d' -e 's/^/           /' "$work/diff.txt" | sed -n "1,${MAXDIFF}p"
        lines=$(sed -e '1,2d' "$work/diff.txt" | wc -l)
        if [ "$lines" -gt "$MAXDIFF" ]; then
            printf '           ... %d more diff lines not shown\n' "$((lines - MAXDIFF))"
        fi
        n_fail=$((n_fail + 1)); failed[${#failed[@]}]=$name
    fi
done

# ---------------------------------------------------------------------------
# Summary
# ---------------------------------------------------------------------------

n_skip=$((${#skipped[@]} + ${#wrong_build[@]} + ${#wrong_features[@]} \
    + ${#unprivileged[@]} + ${#non_unix[@]}))
n_bare=${#uncovered[@]}

for n in ${uncovered[@]+"${uncovered[@]}"}; do
    printf 'NO META  %-24s not checked by anything — add a meta.json\n' "$n"
done

total=$((n_ok + n_fail + n_skip + n_bare))

printf '\n'
printf '%d example(s): %d ok, %d failed, %d skipped, %d without a meta.json\n' \
    "$total" "$n_ok" "$n_fail" "$n_skip" "$n_bare"

# Each skip reason names itself. A skip is never a pass, and a summary that
# says only "1 skipped" makes the reader go and find out which and why.
if [ ${#skipped[@]} -gt 0 ]; then
    printf 'skipped for needing a network (NOT a pass): %s\n' "${skipped[*]}"
    printf 'run with --net to include them.\n'
fi
if [ ${#wrong_build[@]} -gt 0 ]; then
    printf 'skipped for needing a fuller build (NOT a pass): %s\n' "${wrong_build[*]}"
    printf 'rebuild with --features full to include them.\n'
fi
if [ ${#wrong_features[@]} -gt 0 ]; then
    printf 'skipped for needing a core feature (NOT a pass): %s\n' "${wrong_features[*]}"
    printf 'the feature is in the embedded diluvium, not in drt: move the pin\n'
    printf 'to a core built with it.  `drt buildinfo` says what this one has.\n'
fi
if [ ${#unprivileged[@]} -gt 0 ]; then
    printf 'skipped for needing a privilege (NOT a pass): %s\n' "${unprivileged[*]}"
    printf 'run as a user that has it, with --privileged, to include them.\n'
fi
if [ ${#non_unix[@]} -gt 0 ]; then
    printf 'skipped for needing a unix host (NOT a pass): %s\n' "${non_unix[*]}"
    printf 'this host is %s, and no flag overrides that.  What such\n' "$host_kind"
    printf 'an example teaches may work here perfectly well; the commands it\n'
    printf 'spells to teach it do not.  Run it on Linux or macOS to include it.\n'
fi
if [ "$n_bare" -gt 0 ]; then
    printf 'no meta.json, so unchecked: %s\n' "${uncovered[*]}"
fi
if [ "$n_fail" -gt 0 ]; then
    printf 'failed: %s\n' "${failed[*]}"
fi
if [ "$n_fail" -gt 0 ] || [ "$n_bare" -gt 0 ]; then
    exit 1
fi
exit 0
