# 38 — Chat over XMPP

`host:xmpp/*`: a program holds an XMPP session by handle, as an account
the deployment chose.

```
python3 server.py &           # a fake server, so this runs anywhere
XMPP_PASSWORD=s3cret drt run --config deploy.json
```

`./demo.sh` does both and prints what reached the server.

## What the program cannot do

Read `app.dlua`: it names a resource, recipients and bodies. It never names
the server, the account or the password. Those are in `deploy.json`, and
the password is read from `XMPP_PASSWORD` when the connector is wired. So a
program speaks as one account and cannot log in as another.

Whom it may write to is the scope's `allow`: bare JIDs, `@domain` for a
whole domain, or `*`. The send to `someone@elsewhere.example` is refused
before anything is sent. What arrives is not filtered; that is the
server's roster's business.

## The five calls

```
xmpp/connect  {resource?}                 -> {handle, jid}
xmpp/send     {handle, to, body, type?}   -> {id}
xmpp/recv     {handle, wait?}             -> {events, closed}
xmpp/presence {handle, to?, type?, show?, status?}
xmpp/close    {handle}
```

An event is a `message` (from, body, type, id) or a `presence` (from,
type, show, status). `recv` waits for one unless `wait = false`.

On a real server, drop `"tls": "none"`: STARTTLS is the default and is
required, and `"tls": "direct"` dials TLS from the first byte. A server
that is not the JID's domain is named in `host`; there is no SRV lookup.
