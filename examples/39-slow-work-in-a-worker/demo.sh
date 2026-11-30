#!/usr/bin/env bash
# The deployment, one slow request and two quick ones sent while it is
# still open, orchestrated so the gate can run them unattended. README.md
# has the commands a person types.
set -u
DRT="${DRT:-drt}"
"$DRT" start --config app.json &
for _ in $(seq 1 50); do curl -s -o /dev/null http://127.0.0.1:18539/ && break; sleep 0.1; done
curl -s http://127.0.0.1:18539/slow &
sleep 0.3
curl -s http://127.0.0.1:18539/
curl -s http://127.0.0.1:18539/
wait %2
kill %1 2>/dev/null
wait 2>/dev/null
