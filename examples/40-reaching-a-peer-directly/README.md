# 40-reaching-a-peer-directly

A port on a machine nobody can dial, reached with no relay. The two ends
meet at a signalling server, swap one small record each, and then talk to
each other and to nobody else.

```text
  device                      signalling server                 you
  drt p2p --park … ────────►  drt p2p --match  ◄──────── drt p2p drt://… -p 18542
       │                      (two records, once)                │
  127.0.0.1:18541 ◄═══════════ the session, direct ═════════════ curl
```

## Run it

Four terminals, or `./demo.sh` which is all of them:

```
cd examples/40-reaching-a-peer-directly
drt p2p --match 18540                    # the signalling server
drt start --config device.json           # what the device serves
drt p2p --park drt://127.0.0.1:18540/v1/box --token-file park.token --forward 127.0.0.1:18541
drt p2p drt://127.0.0.1:18540/v1/box -p 18542 -- curl -s http://127.0.0.1:18542/hello
```

## What you should see

The same call twice: once before the device parked, once after.

```
$ drt p2p drt://127.0.0.1:18540/v1/box -p 18542 -- curl -s http://127.0.0.1:18542/early
drt p2p: http://127.0.0.1:18540/v1/box/calls answered 503: no answerer is present
exit 1

$ drt p2p drt://127.0.0.1:18540/v1/box -p 18542 -- curl -s http://127.0.0.1:18542/hello
drt p2p: 127.0.0.1:18542 reaches what the far side forwards to
answered by the device: /hello
exit 0

the device's side of it:
drt p2p: parked at http://127.0.0.1:18540/v1/box, serving 127.0.0.1:18541
drt p2p: present at http://127.0.0.1:18540/v1/box
drt p2p: answered c1
drt p2p: c1: connected
drt p2p: c1/1: open
drt p2p: c1/1: closed voluntary (83 up, 115 down)
```

The byte counts follow your curl's headers.

## What it teaches

**The signalling server introduces, and carries nothing.** Each side
sends it one record of about 300 bytes: where it can be reached and the
fingerprint of its key. Every byte of the request and the answer then
crossed between the two `drt p2p` processes.

**No relay unless you name one.** Nothing here said `--relay` or
`--fallback`, so no third machine may carry the session. When the two
ends cannot find a path, the call fails and says so. `--stun host:port` is
how an end behind a NAT learns the address the other needs.
`19-a-tunnel-a-program-can-use` is the relay, asked for by name.

**The device chose what is reachable.** `--forward 127.0.0.1:18541` is the
one target, and a caller cannot ask for another. `-p 18542` binds a local
port to it, as `ssh -L` does, so anything that speaks TCP can use it.

**A command after `--` is the call's lifetime.** It runs once the port is
bound, and `drt p2p` exits when it does, with its status. Leave it off and
the port stays until `^C`.

**The first token to park a name holds it.** `park.token` claims `box`
while the device is present, and a different token asking for the same
name gets 403. On this server anyone may call a name; a topics file
(`--topics`) gives callers tokens too (`doc/doc_old/P2P.md` §2.4).

**Without `-p`, stdio is the session**, which is the form
`14-ssh-through-a-tunnel` hands to `ssh`. Across real machines both ends
name the server as `drt://signal.example/v1/box`, and it sits behind
whatever terminates TLS for you.
