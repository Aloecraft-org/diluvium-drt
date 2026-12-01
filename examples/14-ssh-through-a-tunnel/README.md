# 14-ssh-through-a-tunnel

You want a normal `ssh` session to a machine you cannot reach. Not a
hostcall, not a program — the `ssh` on your laptop, with a shell, scp and
port forwarding.

That works today, and the whole trick is one flag.

## The simplest case: a UDP port you can reach

On the far end, one command in front of its sshd:

```
drt p2p --listen 5000 --host 0.0.0.0 --forward ssh://127.0.0.1:22
```

It prints its record. From anywhere, with that record in a file:

```
ssh -o ProxyCommand="drt p2p host.record.json" user@host
```

`ProxyCommand` is OpenSSH's own escape hatch: instead of opening a socket
itself, it runs that command and speaks SSH over its stdin and stdout. `drt
p2p` with a peer is exactly that shape — stdio in, a direct WebRTC session
out — so ssh never learns it is not holding a socket, and no machine other
than the two ends carries a byte (`doc/doc_old/P2P.md`).

## The far end has no address at all

Behind CGNAT nothing can dial in, so both ends dial out and meet at a relay.
The client command does not change:

```
drt start --config rendezvous.json                                              # public
drt p2p --park "wss://relay.example/park/xps?k=$PARK_KEY" --forward ssh://127.0.0.1:22   # device
ssh -o ProxyCommand="drt p2p --relay wss://relay.example/s/xps?k=$CALLER_KEY" user@xps
```

`11-tunnel-and-relay` is that arrangement in full, with the relay config.
The relay is asked for by name: `--relay` says a third machine may carry
the bytes. A signalling server carries only the two records once, so
`drt p2p --park drt://signal.example/v1/xps` and `ssh -o ProxyCommand="drt
p2p drt://signal.example/v1/xps"` meet there and go direct.

## What comes free

Everything that rides SSH, because the bridge moves bytes and never looks
inside:

```
scp  -o ProxyCommand="drt p2p drt://…" file user@host:
rsync -e 'ssh -o ProxyCommand="drt p2p drt://…"' ./dir/ user@host:dir/
sftp -o ProxyCommand="drt p2p drt://…" user@host
ssh  -o ProxyCommand="drt p2p drt://…" -L 5432:localhost:5432 user@host
```

Agent forwarding works too. Put it in `~/.ssh/config` and stop typing it:

```
Host xps
    ProxyCommand drt p2p drt://signal.example/v1/xps
    User you
```

Then `ssh xps` is all of it.

## The key out of the URL you type

The `?k=` is a credential, and a `ProxyCommand` line is in `~/.ssh/config`,
in `ps` while the session runs, and in every "run this" you paste. Every
flag is a key of the `commands.p2p` block, so the line names a file and the
file holds the key:

```json
{ "commands": { "p2p": { "relay": "wss://relay.example/s/xps?k=YOUR_KEY" } } }
```

```
Host xps
    ProxyCommand drt --config ~/.drt/xps.json p2p
    User you
```

`chmod 600` it. The device's half is the same shape with `park` and
`forward`, and `19-a-tunnel-a-program-can-use` runs both from files.

## This is not `ssh/exec`

`10-ssh-exec` is the other thing, and picking the wrong one costs an hour:

- **`host:ssh/exec`** is a *hostcall a program makes*. One connection, one
  command, output back as data — `ssh host "ls /var/log"`. No session, no
  shell, no PTY, and a fresh handshake every call.
- **`drt p2p`** is *plumbing for a human's own client*. DRT never speaks
  SSH here; it carries bytes and OpenSSH does the rest.

Want a program to read a command's output? `ssh/exec`. Want a shell? `drt p2p`.

## The two warnings from `11`, because they apply here too

**The key is in the URL**, so it is in your shell history and in the logs of
any proxy in front of the relay. That is the price of a leg a plain
`websocat` can speak, and it is why keys are per-label and rotatable.

**Terminate TLS in front of it.** The relay speaks plain WebSocket; put it
behind whatever already answers 443, so what crosses the internet is `wss://`
and what middleboxes see is ordinary HTTPS.
