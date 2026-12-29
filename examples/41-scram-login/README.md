# 41-scram-login

A password login where the password never crosses the wire and the server
never stores it. The client (a browser, with WebCrypto) runs SCRAM-SHA-256;
these are the two things the server computes.

## Run it

```
cd examples/41-scram-login
drt run --config app.json
```

## What you should see

```
stored  s=W22ZaJ0SNY7soEsUEjb6gQ== i=4096
        stored_key=WG5d8oPm3OtcPnkdi4Uo7BkeZkBFzpcXkuLmtbsT4qY=
login   true v=6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4=
wrong   false v=nil
```

The client's side is RFC 7677 §3's example, and `v=6rri…` is the server's
last message there, character for character.

## What it teaches

**`crypto/scram_credential` is the only call that sees a password.** It
answers what a server stores: `salt`, `iterations`, `stored_key` and
`server_key`. None of them signs a login alone, but together they are what
an offline guess runs against, so store them like a password hash.

**`crypto/scram_verify` checks a proof, and proves the server back.** It
takes the stored record, the client's proof, and `auth_message`, the
exchange so far as text. `server_signature` comes back only with
`valid = true`: a failed login is owed no proof.

**The program carries messages, not secrets.** It joins three strings and
copies fields. Values are base64, as SCRAM's own messages spell them, so
nothing is converted on the way.

**No key of the host's is involved.** `app.json` wires `crypto` as
`verify_only`, with no master key, and both calls answer. Each is its own
grant, so the program that checks logins need not be able to set a
password.

**A password the deployment provisions need not pass through the
program.** `scram_credential {secret = "admin-password"}` names a
`crypto.secrets` entry in place of `password`, in a wiring that has a key.

## What it does not show

The client, and where the record is kept: `32-kv` is one place. The
password is hashed as the bytes given, with no SASLprep, so both sides
must agree on its form. It runs under `drt` only: the plain `diluvium`
host's crypto connector has neither call.
