#!/usr/bin/env bash
# The service, the bridge in front of it and a WebSocket client, on one
# machine, so the gate can run them unattended. README.md has the commands
# a person types.
set -u
DRT="${DRT:-drt}"

echo '$ drt p2p --listen-ws 18545 --forward'
"$DRT" p2p --listen-ws 18545 --forward
echo "exit $?"
echo

"$DRT" start --config device.json >/dev/null 2>&1 &
for _ in $(seq 1 50); do curl -s -o /dev/null http://127.0.0.1:18546/ && break; sleep 0.1; done
"$DRT" p2p --listen-ws 18545 --forward 127.0.0.1:18546 2>bridge.log &
for _ in $(seq 1 50); do grep -q forwarding bridge.log && break; sleep 0.1; done

echo '$ drt run --config page.json'
"$DRT" run --config page.json
echo

for _ in $(seq 1 50); do grep -q ended bridge.log && break; sleep 0.1; done
echo "the bridge's side of it:"
cat bridge.log

kill %1 %2 2>/dev/null
wait 2>/dev/null
