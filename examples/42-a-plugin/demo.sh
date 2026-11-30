#!/usr/bin/env bash
# The plugin's manifest, then the program, so the gate can run both
# unattended. README.md has the commands a person types.
set -u
DRT="${DRT:-drt}"

# A copy of the plugin built beside the drt under test is used as it is;
# otherwise cargo builds one.
GREET="$(dirname -- "$DRT")/drt-plugin-greet"
if [ -x "$GREET" ]; then
  "$GREET" --manifest > greet.plugin.json
else
  cargo run -q -p drt-plugin-greet -- --manifest > greet.plugin.json
fi

"$DRT" run --config app.json
