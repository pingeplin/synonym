#!/usr/bin/env bash
# Fails when code under the given directory (default: core/) can trust any certificate:
# reqwest "danger" switches, skipped handshake-signature checks, or a rustls
# ServerCertVerifier implemented outside syno-connect/src/tls.
set -euo pipefail

root="${1:-$(cd "$(dirname "$0")/.." && pwd)/core}"
status=0

forbidden='danger_accept_invalid_certs|danger_accept_invalid_hostnames|HandshakeSignatureValid::assertion'
if grep -rnIE --exclude-dir=target "$forbidden" "$root"; then
  status=1
fi

verifier_impl='impl[^{;]*ServerCertVerifier[[:space:]]+for'
while IFS= read -r hit; do
  file="${hit%%:*}"
  case "$file" in
    */syno-connect/src/tls/*) ;;
    *) echo "$hit"; status=1 ;;
  esac
done < <(grep -rnIE --exclude-dir=target "$verifier_impl" "$root" || true)

if [ "$status" -ne 0 ]; then
  echo "check-no-trust-all: found code that can trust any certificate" >&2
fi
exit "$status"
