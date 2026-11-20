#!/usr/bin/env bash
# Fails when any file in the given app contains a string of a Debug-only action: `--dev-sign-in`
# (spec 2611.0007) and the relay-only `--serve` (spec 2611.0008).
#
# usage: check-no-debug-actions.sh <app>
set -euo pipefail

app="$1"
debug_only=("dev-credentials" "--serve" "serve-log")
[[ -d $app ]] || { echo "check-no-debug-actions: no app at $app" >&2; exit 1; }
status=0
for string in "${debug_only[@]}"; do
  if grep -rlaF -e "$string" "$app"; then
    echo "check-no-debug-actions: $app contains $string" >&2
    status=1
  fi
done
if ((status == 0)); then
  echo "check-no-debug-actions: $app has none of ${debug_only[*]}"
fi
exit "$status"
