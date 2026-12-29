# 43-websocket-bridge

A page can open a WebSocket and cannot open a TCP connection. `drt p2p
--listen-ws` stands between the two: WebSockets in, one TCP target out,
the way websockify does it.

```text
  page.dlua ──── WebSocket ────► drt p2p --listen-ws ──── TCP ────► device.json
  (stands in for a page)         127.0.0.1:18545                    127.0.0.1:18546
```

## Run it

Three terminals, or `./demo.sh` which is all of them:

```
cd examples/43-websocket-bridge
drt start --config device.json                            # a plain TCP service
drt p2p --listen-ws 18545 --forward 127.0.0.1:18546       # the bridge
drt run --config page.json                                # a WebSocket client
```

## What you should see

```
$ drt p2p --listen-ws 18545 --forward
drt p2p: --listen-ws: a bare --forward lets the caller name the destination, and a page must never pick the target
exit 1

$ drt run --config page.json
upgrade  101
status   HTTP/1.1 200 OK
body     answered over a WebSocket: /hello

the bridge's side of it:
drt p2p: ws on 127.0.0.1:18545 forwarding to 127.0.0.1:18546
drt bridge: 127.0.0.1:54870: bridged to 127.0.0.1:18546
drt bridge: 127.0.0.1:54870: session ended
```

The port in the last two lines is the client's, and differs each run.

## What it teaches

**One WebSocket is one TCP connection.** Each binary message the client
sends is bytes to the target, and what the target writes comes back the
same way. The bridge reads none of it, so the client speaks the target's
own protocol: HTTP here, RDP or VNC from a page.

**The deployment picks the target, never the client.** `--forward` names
one `host:port`, and whatever path the client asks for, that is where it
lands. A bare `--forward`, which elsewhere lets a caller name the
destination, is refused here.

**The target can be a peer.** `--forward drt://signal.example/v1/box`
carries each WebSocket over p2p to a parked device, as
`40-reaching-a-peer-directly` does for a local port.

**The client's side is a grant like any other.** `page.json` wires the
`ws` connector to one origin, the bridge's, so `page.dlua` can open a
socket there and nowhere else. A session is a handle: `ws/send`,
`ws/recv`, and `closed` in a reply once the far end is gone.

**It is plain `ws://`.** Serve it on loopback, which is the default, or
behind whatever terminates TLS for you. `--host` says who may connect.

**Or as a block.** Under `drt start` the same bridge is

```json
{ "entry": "stdlib:bridge", "bridge": { "bind": "127.0.0.1:18545", "to": "127.0.0.1:18546" } }
```

and a deployment with a program of its own hears each session open and
close, with its byte counts.
