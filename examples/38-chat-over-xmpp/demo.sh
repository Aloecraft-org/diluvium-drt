#!/usr/bin/env bash
# The server and the program, orchestrated so the gate can run them
# unattended. A person runs the two commands in README.md instead -- this
# file exists because a README command block should not contain job control.
set -u
DRT="${DRT:-drt}"
rm -f wire.txt
python3 server.py >server.log 2>&1 &
until grep -q ready server.log 2>/dev/null; do sleep 0.1; done
XMPP_PASSWORD=s3cret "$DRT" run --config deploy.json
wait %1 2>/dev/null
echo ""
echo "what reached the server:"
sed 's/^/  /' wire.txt
rm -f wire.txt server.log
