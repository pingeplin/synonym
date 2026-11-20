#!/usr/bin/env bash
# Fails when any file in the given app contains a string of a Debug-only action:
# "dev-credentials" (`--dev-sign-in`, spec 2611.0007), "--serve" and "serve-log" (the relay-only
# action of spec 2611.0008).
#
# usage: check-no-debug-actions.sh <app>
set -euo pipefail

app="$1"
[[ -d $app ]] || { echo "check-no-debug-actions: no app at $app" >&2; exit 1; }
status=0
for debug_only in "dev-credentials" "--serve" "serve-log"; do
  if grep -rla -e "$debug_only" "$app"; then
    echo "check-no-debug-actions: $app contains $debug_only" >&2
    status=1
  fi
done
if ((status == 0)); then
  echo "check-no-debug-actions: $app has no dev-credentials, --serve or serve-log"
fi
exit "$status"
