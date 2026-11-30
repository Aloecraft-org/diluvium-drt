#!/usr/bin/env bash
# The signalling server, the device and two calls, on one machine, so the
# gate can run them unattended. README.md has the commands a person types.
set -u
DRT="${DRT:-drt}"
BOX=drt://127.0.0.1:18540/v1/box
call() {
  echo "\$ drt p2p $BOX -p 18542 -- curl -s http://127.0.0.1:18542$1"
  "$DRT" p2p $BOX -p 18542 -- curl -s "http://127.0.0.1:18542$1"
  echo "exit $?"
}

"$DRT" p2p --match 18540 >/dev/null 2>&1 &
"$DRT" start --config device.json >/dev/null 2>&1 &
for _ in $(seq 1 50); do curl -s -o /dev/null http://127.0.0.1:18541/ && break; sleep 0.1; done
for _ in $(seq 1 50); do curl -s -o /dev/null http://127.0.0.1:18540/ && break; sleep 0.1; done

call /early                      # nobody has parked the name yet
echo

"$DRT" p2p --park $BOX --token-file park.token --forward 127.0.0.1:18541 2>device.log &
for _ in $(seq 1 50); do grep -q present device.log && break; sleep 0.1; done
call /hello
echo

for _ in $(seq 1 50); do grep -q closed device.log && break; sleep 0.1; done
echo "the device's side of it:"
cat device.log

kill %1 %2 %3 2>/dev/null
wait 2>/dev/null
