#!/usr/bin/env python3
"""A one-client XMPP server that accepts bot@localhost, echoes each message
back from echo@localhost, and records what it was sent.

Not part of the lesson: a real deployment points `deploy.json` at its own
server (Prosody, ejabberd). This exists so the example runs anywhere, with
no account and no network, and so the wire can be shown.
"""
import base64
import re
import socket

HEADER = (b"<?xml version='1.0'?><stream:stream xmlns='jabber:client' "
          b"xmlns:stream='http://etherx.jabber.org/streams' id='s' "
          b"from='localhost' version='1.0'>")

srv = socket.socket()
srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
srv.bind(("127.0.0.1", 5222))
srv.listen(1)
print("ready", flush=True)
conn, _ = srv.accept()
seen = b""


def until(needle):
    global seen
    start = len(seen)
    while needle not in seen[start:]:
        data = conn.recv(4096)
        if not data:
            raise SystemExit("client hung up")
        seen += data
    return seen[start:]


until(b"<stream:stream")
conn.sendall(HEADER + b"<stream:features><mechanisms xmlns='urn:ietf:params:xml:ns:xmpp-sasl'>"
             b"<mechanism>PLAIN</mechanism></mechanisms></stream:features>")
auth = until(b"</auth>")
plain = base64.b64decode(re.search(rb">([^<]+)</auth>", auth).group(1))
ok = plain == b"\0bot\0" + b"s3cret"
conn.sendall(b"<success xmlns='urn:ietf:params:xml:ns:xmpp-sasl'/>" if ok else
             b"<failure xmlns='urn:ietf:params:xml:ns:xmpp-sasl'><not-authorized/></failure>")
until(b"<stream:stream")
conn.sendall(HEADER + b"<stream:features><bind xmlns='urn:ietf:params:xml:ns:xmpp-bind'/></stream:features>")
until(b"</iq>")
conn.sendall(b"<iq type='result' id='bind'><bind xmlns='urn:ietf:params:xml:ns:xmpp-bind'>"
             b"<jid>bot@localhost/demo</jid></bind></iq>")
until(b"<presence/>")
conn.sendall(b"<presence from='echo@localhost/srv'><show>chat</show></presence>")
msg = until(b"</message>")
body = re.search(rb"<body>(.*?)</body>", msg, re.S).group(1)
conn.sendall(b"<message from='echo@localhost/srv' type='chat'><body>" + body + b"</body></message>")
until(b"</stream:stream>")
conn.sendall(b"</stream:stream>")
conn.close()

# What the client sent, one stanza per line, the password redacted.
text = seen.decode()
text = re.sub(r"(<auth [^>]*>)[^<]*", r"\1<base64, redacted>", text)
with open("wire.txt", "w") as f:
    f.write(re.sub(r"(<stream:stream[^>]*>|</(?:auth|iq|message|presence)>|<presence[^>]*/>)(?=<)",
                   r"\1\n", text) + "\n")
