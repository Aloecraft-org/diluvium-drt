# 09-netcheck

`drt netcheck` answers one question — what will this network carry — with one
of four verdicts: `direct`, `v6-direct`, `punchable`, `relay`. Each comes with
a sentence of advice and the measurements that produced it.

## Run it

```
cd examples/09-netcheck
drt netcheck
drt netcheck --stun stun.l.google.com:19302
```

## What you should see

Abridged, because the second run prints what the first did; `expected.txt` is
the whole of it.

```
$ drt netcheck
relay — the UDP mapping could not be measured, and relay is the answer that works on every network
  use: use a tunnel

evidence
  config     nothing named to measure against: --reflect <url> supplies the rest, or --stun twice
  address    not measured (no STUN server or reflect edge answered)
  v6         <v6, this machine's>
  udp map    not measured (classifying a NAT mapping needs two servers on separate addresses; 0 given)
  tcp map    not measured
  inbound    not measured (no --port given)
exit 1

$ drt netcheck --stun stun.l.google.com:19302
   ... the same nine lines, then exit 1
```

Neither run sent a packet; the second is refused before a STUN socket is
opened, and both return in milliseconds. The `config` line is the one to act
on: a reflect edge that describes itself supplies the STUN pair and the
vantages, so `drt netcheck --reflect <url>` is the whole invocation against
one that does. The `v6` line is read from your
routing table rather than from the network, so a machine holding a routable
IPv6 address prints it here, answers `v6-direct`, and exits 0.

## What it teaches

**A mapping is a comparison, not a reading.** One socket, asked of two STUN
servers on separate addresses. The same port at both is endpoint-independent,
and the address a STUN server sees is then one a peer can reach; a fresh port
per destination is symmetric, and what a STUN server sees says nothing about
what a peer would see. One server compares against nothing, so netcheck
reports `not measured` instead of guessing.

**The UDP mapping decides; the TCP line is context.** A NAT can be
endpoint-independent for TCP and symmetric for UDP, and it is the UDP
behaviour a hole punch lands on. A verdict built on `tcp map` would be
confidently wrong on exactly the networks where being right matters.

**`not measured` says why, when it can.** The decisive probe failing is the
one failure you have to be able to act on, and "the servers are down", "the
name did not resolve", "UDP is blocked on this path" and "you gave me one
server" are four problems with four different fixes that used to render
identically. Compare:

```
udp map    not measured (classifying a NAT mapping needs two servers on separate addresses; 1 given)
udp map    not measured (could not resolve STUN server address 'stun1.example:3478')
udp map    not measured (no STUN response from stun1.example:3478 after 3 attempt(s))
```

**`not measured` is a finding, so it gets a line.** A silently missing one
reads as a measurement that passed. `address`, `tcp map` and `inbound` are an
edge's half of the work, so with no edge named they say the above on every
network. `--reflect <url>` names an edge for the first two, and `--port <n>`
with `--probe-at <address>` asks one to connect back for the third.

**`relay` is the fallback, and the exit code separates the two.** Taking relay
on a network that could have punched costs a hop; the opposite mistake costs a
connection that never forms. A measured verdict exits 0, `relay` included; the
`exit 1` above is nothing measured at all.

## With servers of your own

```
drt netcheck --stun stun.l.google.com:19302 --stun stun.cloudflare.com:3478
# example: omits --json and the case over the verdict a deploy script writes.
```

A measured run names the port each server reported, labels it `independent`,
`SYMMETRIC` or `open`, and exits 0. A network that blocks the probes waits a
few seconds and lands back on the block above: nothing measured, exit 1.

Two names that resolve to one host are one destination, and one destination
looks endpoint-independent under any NAT — which is why the flag asks for two
on separate addresses.
