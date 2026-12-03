#!/usr/bin/env bash
# Usage: HM_TEST_OP_ITEM=<1Password item id> scripts/live-test-env.sh <command> [args...]
#
# Reads the test account from 1Password into environment variables, then runs <command>.
# HM_TEST_BASE_URL and HM_TEST_CERT_SHA256 come from the item fields `base_url` and
# `cert_sha256`; when the item has no such field, the value already in the environment is used.
# Optional 2FA account (spec 2611.0004 "Live two-factor sign-in flow"):
# HM_TEST_2FA_ACCOUNT + HM_TEST_2FA_OP_ITEM -> HM_TEST_2FA_PASSWORD.
# Optional account with enforced 2FA that is not set up (spec 2611.0004 "Live enforced two-factor
# error code"): HM_TEST_ENFORCED_2FA_ACCOUNT + HM_TEST_ENFORCED_2FA_OP_ITEM -> HM_TEST_ENFORCED_2FA_PASSWORD.
set -euo pipefail

: "${HM_TEST_OP_ITEM:?set HM_TEST_OP_ITEM to the 1Password item id of the test account}"

op_field() {
    op item get "$1" --fields "label=$2" --reveal
}

optional_op_field() {
    op item get "$1" --fields "label=$2" --reveal 2>/dev/null || true
}

from_item_or_env() {
    local value
    value="$(optional_op_field "$HM_TEST_OP_ITEM" "$2")"
    if [[ -n "$value" ]]; then
        export "$1=$value"
    elif [[ -z "${!1:-}" ]]; then
        echo "live-test-env: $1 is not in the 1Password item and not set in the environment" >&2
        exit 1
    fi
}

HM_TEST_ACCOUNT="$(op_field "$HM_TEST_OP_ITEM" username)"
HM_TEST_PASSWORD="$(op_field "$HM_TEST_OP_ITEM" password)"
if [[ -z "$HM_TEST_ACCOUNT" || -z "$HM_TEST_PASSWORD" ]]; then
    echo "live-test-env: the 1Password item has no username or password field" >&2
    exit 1
fi
export HM_TEST_ACCOUNT HM_TEST_PASSWORD

from_item_or_env HM_TEST_BASE_URL base_url
from_item_or_env HM_TEST_CERT_SHA256 cert_sha256

if [[ -n "${HM_TEST_2FA_ACCOUNT:-}" ]]; then
    : "${HM_TEST_2FA_OP_ITEM:?set HM_TEST_2FA_OP_ITEM when HM_TEST_2FA_ACCOUNT is set}"
    HM_TEST_2FA_PASSWORD="$(op_field "$HM_TEST_2FA_OP_ITEM" password)"
    export HM_TEST_2FA_PASSWORD
fi

if [[ -n "${HM_TEST_ENFORCED_2FA_ACCOUNT:-}" ]]; then
    : "${HM_TEST_ENFORCED_2FA_OP_ITEM:?set HM_TEST_ENFORCED_2FA_OP_ITEM when HM_TEST_ENFORCED_2FA_ACCOUNT is set}"
    HM_TEST_ENFORCED_2FA_PASSWORD="$(op_field "$HM_TEST_ENFORCED_2FA_OP_ITEM" password)"
    export HM_TEST_ENFORCED_2FA_PASSWORD
fi

exec "$@"
