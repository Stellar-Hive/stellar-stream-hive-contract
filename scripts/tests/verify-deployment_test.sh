#!/usr/bin/env bash
#
# Drives scripts/verify-deployment.sh against a stubbed `stellar` CLI.
#
# The stub records every command it receives and answers the four read-only
# getters with fixed values, so the tests need no network and no identity.
# The tests check that:
#   - matching values produce a passing run with the expected getter checks,
#   - a mismatched getter reports both the observed and the expected address,
#   - a successful run only issues the intended read-only calls.
#
# Usage:
#   scripts/tests/verify-deployment_test.sh
#
# Requirements: bash, jq (the script under test also needs jq).

set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$ROOT_DIR/scripts/verify-deployment.sh"

# Fixed public values, copied from deployments/testnet.json.
ADMIN="GBLEJOG7B6ONTCL4F3T7F5G5NVYVKLLEMTV2C6XVZ7BF2ML4TUQVVZHI"
VAULT_ID="CB67RYDOOIOR2YZERK77URMXDCOLDAVOFELZERDCH562OH2NMP2UNG2N"
STREAM_ID="CCYM2PIMNHOJKWRV677QQNFUMNU2JKEHXTQKK6D3D7JF2UTEB5JNINYY"
REGISTRY_ID="CA3MEGSTTI576GDVRFXZ2YJGGO3LAKOPNPGZ34F46FEDDHDCOWYQTNMG"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

STUB_DIR="$WORK/bin"
mkdir -p "$STUB_DIR"

# The stub reads its canned answers from these variables. Each one defaults to
# the matching fixed value; a test overrides one to build a mismatch fixture.
export STUB_ADMIN="$ADMIN"
export STUB_VAULT_ID="$VAULT_ID"
export STUB_STREAM_ID="$STREAM_ID"
export STUB_REGISTRY_ID="$REGISTRY_ID"
export STUB_LOG="$WORK/calls.log"

# Stub `stellar`. It logs its arguments, then answers `contract invoke` for the
# four getters the script calls. Any other command or getter is an error.
cat >"$STUB_DIR/stellar" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"$STUB_LOG"
if [ "$1" != contract ] || [ "$2" != invoke ]; then
  echo "stub stellar: unexpected command: $*" >&2
  exit 2
fi
shift 2
id="" fn=""
while [ $# -gt 0 ]; do
  case "$1" in
    --id) id="$2"; shift 2 ;;
    --source | --network) shift 2 ;;
    --) fn="$2"; break ;;
    *) shift ;;
  esac
done
case "$id:$fn" in
  "$STUB_VAULT_ID:get_admin")           printf '"%s"\n' "${STUB_VAULT_ADMIN-$STUB_ADMIN}" ;;
  "$STUB_VAULT_ID:get_stream_contract") printf '"%s"\n' "${STUB_VAULT_STREAM-$STUB_STREAM_ID}" ;;
  "$STUB_REGISTRY_ID:get_admin")        printf '"%s"\n' "${STUB_REGISTRY_ADMIN-$STUB_ADMIN}" ;;
  "$STUB_STREAM_ID:is_paused")          printf '%s\n' "${STUB_STREAM_PAUSED-false}" ;;
  *) echo "stub stellar: no canned answer for $id $fn" >&2; exit 3 ;;
esac
EOF
chmod +x "$STUB_DIR/stellar"

FAILED=0
CASE_FAILS=0

pass() { :; }
fail() {
  echo "  FAIL: $*" >&2
  CASE_FAILS=$((CASE_FAILS + 1))
}

assert_eq() {
  local actual="$1" expected="$2" label="$3"
  if [ "$actual" = "$expected" ]; then
    pass
  else
    fail "$label"$'\n'"    expected:"$'\n'"$expected"$'\n'"    got:"$'\n'"$actual"
  fi
}

assert_contains() {
  local haystack="$1" needle="$2" label="$3"
  case "$haystack" in
    *"$needle"*) pass ;;
    *) fail "$label (missing: $needle)" ;;
  esac
}

assert_not_contains() {
  local haystack="$1" needle="$2" label="$3"
  case "$haystack" in
    *"$needle"*) fail "$label (unexpected: $needle)" ;;
    *) pass ;;
  esac
}

# Runs the script with the stub first on PATH. Sets RC, OUT (stdout) and ERR
# (stderr), and resets the call log.
run_verify() {
  : >"$STUB_LOG"
  set +e
  OUT="$(PATH="$STUB_DIR:$PATH" bash "$SCRIPT" "$@" 2>"$WORK/stderr")"
  RC=$?
  set -e
  ERR="$(cat "$WORK/stderr")"
}

# ---------------------------------------------------------------------------
# Matching fixture: the script runs the four getter checks for the fixed values.
test_matching_values_run_expected_getter_checks() {
  run_verify testnet deployer
  assert_eq "$RC" "0" "exit status is 0 when every value matches"
  assert_contains "$OUT" "ok: vault admin" "vault admin check passes"
  assert_contains "$OUT" "ok: vault trusts the stream contract" "vault trust check passes"
  assert_contains "$OUT" "ok: registry admin" "registry admin check passes"
  assert_contains "$OUT" "ok: stream contract is unpaused" "pause check passes"
  assert_contains "$OUT" "== Deployment verified ==" "final success line is printed"
  assert_eq "$ERR" "" "nothing is written to stderr on success"
}

test_matching_values_json_report() {
  run_verify --json testnet deployer
  assert_eq "$RC" "0" "exit status is 0 in --json mode"
  assert_eq "$(jq -r '.status' <<<"$OUT")" "ok" "JSON status is ok"
  assert_eq "$(jq -r '[.checks[].name] | join("|")' <<<"$OUT")" \
    "vault admin|vault trusts the stream contract|registry admin|stream contract is unpaused" \
    "JSON lists the four checks in order"
  assert_eq "$(jq -r '[.checks[].status] | unique | join(",")' <<<"$OUT")" "ok" \
    "every JSON check is ok"
}

# ---------------------------------------------------------------------------
# Mismatch fixture: the vault reports the stream contract as its admin.
test_mismatch_names_expected_and_observed() {
  export STUB_VAULT_ADMIN="$STREAM_ID"
  run_verify testnet deployer
  assert_eq "$RC" "1" "exit status is 1 on a mismatch"
  assert_contains "$ERR" \
    "MISMATCH: vault admin is '$STREAM_ID', expected '$ADMIN'" \
    "stderr shows the observed and the expected vault admin"
  assert_contains "$ERR" "1 check(s) failed" "stderr reports the failure count"
  assert_not_contains "$OUT" "ok: vault admin" "the mismatched check is not reported ok"
  assert_contains "$OUT" "ok: registry admin" "other checks still run after a mismatch"
}

test_empty_value_says_no_value_returned() {
  export STUB_REGISTRY_ADMIN=""
  run_verify testnet deployer
  assert_eq "$RC" "1" "exit status is 1 when a getter returns nothing"
  assert_contains "$ERR" \
    "MISMATCH: registry admin returned no value, expected '$ADMIN'" \
    "stderr says no value was returned, and shows the expected value"
}

test_mismatch_json_status_failed() {
  export STUB_STREAM_PAUSED=true
  run_verify --json testnet deployer
  assert_eq "$RC" "1" "exit status is 1 in --json mode on a mismatch"
  assert_eq "$(jq -r '.status' <<<"$OUT")" "failed" "JSON status is failed"
  assert_eq "$(jq -r '.checks[] | select(.status == "failed") | .name' <<<"$OUT")" \
    "stream contract is unpaused" "only the paused check is marked failed"
}

# ---------------------------------------------------------------------------
# Read-only trace: a successful run only issues these four reads, in order,
# with no --send flag and no other stellar command.
test_success_issues_only_intended_reads() {
  run_verify testnet deployer
  local expected
  expected="$(
    cat <<EOF
contract invoke --id $VAULT_ID --source deployer --network testnet -- get_admin
contract invoke --id $VAULT_ID --source deployer --network testnet -- get_stream_contract
contract invoke --id $REGISTRY_ID --source deployer --network testnet -- get_admin
contract invoke --id $STREAM_ID --source deployer --network testnet -- is_paused
EOF
  )"
  assert_eq "$(cat "$STUB_LOG")" "$expected" "the command list is exactly the four intended reads"
}

test_json_mode_issues_same_reads() {
  run_verify --json testnet deployer
  assert_eq "$(wc -l <"$STUB_LOG" | tr -d ' ')" "4" "JSON mode makes exactly four calls"
  assert_not_contains "$(cat "$STUB_LOG")" "--send" "no call asks the CLI to send a transaction"
}

# ---------------------------------------------------------------------------
run_test() {
  local name="$1"
  CASE_FAILS=0
  unset STUB_VAULT_ADMIN STUB_VAULT_STREAM STUB_REGISTRY_ADMIN STUB_STREAM_PAUSED
  "$name"
  if [ "$CASE_FAILS" -eq 0 ]; then
    echo "ok   $name"
  else
    echo "FAIL $name"
    FAILED=$((FAILED + 1))
  fi
}

run_test test_matching_values_run_expected_getter_checks
run_test test_matching_values_json_report
run_test test_mismatch_names_expected_and_observed
run_test test_empty_value_says_no_value_returned
run_test test_mismatch_json_status_failed
run_test test_success_issues_only_intended_reads
run_test test_json_mode_issues_same_reads

if [ "$FAILED" -gt 0 ]; then
  echo "$FAILED test(s) failed" >&2
  exit 1
fi
echo "all tests passed"
