#!/usr/bin/env bash
#
# Tests for scripts/deploy.sh and scripts/verify-deployment.sh.
#
# Each case copies the two scripts into a throwaway workspace under a
# temporary directory and runs them there with stub `cargo`, `rustup` and
# `stellar` commands on PATH. Nothing reaches the network, and the committed
# deployments/ records are never written. The test also checks that they
# are unchanged.
#
# Usage:
#   scripts/tests/deployment-scripts.test.sh

set -uo pipefail

SCRIPTS_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
REPO_DIR="$(cd "$SCRIPTS_DIR/.." && pwd)"
TMP_ROOT="$(mktemp -d)"
trap 'rm -rf "$TMP_ROOT"' EXIT

ADMIN="GADMINTESTADDRESS"
PASS=0
FAIL=0
RC=0

pass() {
  PASS=$((PASS + 1))
  echo "ok - $1"
}

fail() {
  FAIL=$((FAIL + 1))
  echo "not ok - $1"
}

# check NAME COMMAND...: passes when COMMAND succeeds.
check() {
  local name="$1"
  shift
  if "$@"; then pass "$name"; else fail "$name"; fi
}

# Stub stellar CLI. It logs each call to state/log and answers with canned
# values, so the record written by deploy.sh matches what verify-deployment.sh
# expects.
write_stellar_stub() {
  cat >"$1" <<STUB
#!/usr/bin/env bash
STATE="\$(cd "\$(dirname "\$0")/.." && pwd)/state"
echo "stellar \$*" >>"\$STATE/log"
case "\${1:-} \${2:-}" in
  "keys address") echo "$ADMIN" ;;
  "contract optimize") cp "\$4" "\${4%.wasm}.optimized.wasm" ;;
  "contract deploy")
    case "\$4" in
      *vault*) echo CVAULT ;;
      *stream*) echo CSTREAM ;;
      *registry*) echo CREGISTRY ;;
    esac
    ;;
  "contract invoke")
    fn=""
    after_dashes=0
    for arg in "\$@"; do
      if [ "\$after_dashes" = 1 ]; then fn="\$arg"; break; fi
      [ "\$arg" = "--" ] && after_dashes=1
    done
    case "\$fn" in
      get_admin) echo '"$ADMIN"' ;;
      get_stream_contract) echo '"CSTREAM"' ;;
      is_paused) echo false ;;
      initialize) ;;
      *) echo "stellar stub: unexpected invoke of '\$fn'" >&2; exit 1 ;;
    esac
    ;;
  *) echo "stellar stub: unsupported call: \$*" >&2; exit 1 ;;
esac
STUB
}

# Stub cargo: creates the three wasm files, except the one named in
# state/omit (if any).
write_cargo_stub() {
  cat >"$1" <<'STUB'
#!/usr/bin/env bash
STATE="$(cd "$(dirname "$0")/.." && pwd)/state"
echo "cargo $*" >>"$STATE/log"
omit="$(cat "$STATE/omit" 2>/dev/null || true)"
out="target/wasm32v1-none/release"
mkdir -p "$out"
for name in stellar_stream_hive_vault stellar_stream_hive_stream stellar_stream_hive_registry; do
  [ "$name.wasm" = "$omit" ] && continue
  echo "wasm for $name" >"$out/$name.wasm"
done
STUB
}

# Stub rustup: reports the wasm target as installed.
write_rustup_stub() {
  cat >"$1" <<'STUB'
#!/usr/bin/env bash
if [ "${1:-} ${2:-} ${3:-}" = "target list --installed" ]; then echo wasm32v1-none; fi
STUB
}

# make_workspace NAME: prints the path of a fresh, isolated workspace.
make_workspace() {
  local ws="$TMP_ROOT/$1"
  mkdir -p "$ws/scripts" "$ws/bin" "$ws/state" "$ws/deployments"
  cp "$SCRIPTS_DIR/deploy.sh" "$SCRIPTS_DIR/verify-deployment.sh" "$ws/scripts/"
  chmod +x "$ws/scripts/deploy.sh" "$ws/scripts/verify-deployment.sh"
  write_stellar_stub "$ws/bin/stellar"
  write_cargo_stub "$ws/bin/cargo"
  write_rustup_stub "$ws/bin/rustup"
  chmod +x "$ws/bin"/*
  : >"$ws/state/log"
  echo "$ws"
}

# run_script WS SCRIPT ARGS...: runs a script inside the workspace with the
# stubs first on PATH. Sets RC, and leaves stdout and stderr in state/out and
# state/err.
run_script() {
  local ws="$1" script="$2"
  shift 2
  : >"$ws/state/log"
  (
    cd "$ws" && PATH="$ws/bin:$PATH" "$ws/scripts/$script" "$@" \
      >"$ws/state/out" 2>"$ws/state/err"
  )
  RC=$?
}

# A valid deployment record that matches the stub answers.
write_valid_record() {
  cat >"$1" <<JSON
{
  "network": "testnet",
  "deployed_at": "2026-01-01T00:00:00Z",
  "admin": "$ADMIN",
  "contracts": {
    "vault":    { "id": "CVAULT",    "wasm_sha256": "x" },
    "stream":   { "id": "CSTREAM",   "wasm_sha256": "x" },
    "registry": { "id": "CREGISTRY", "wasm_sha256": "x" }
  }
}
JSON
}

# Record the committed deployment state so the run can prove it is unchanged.
COMMITTED_RECORD="$REPO_DIR/deployments/testnet.json"
committed_hash_before="$(git -C "$REPO_DIR" hash-object -- "$COMMITTED_RECORD" 2>/dev/null || echo missing)"
committed_status_before="$(git -C "$REPO_DIR" status --porcelain -- deployments)"

# --- #444: a missing build artifact is named before anything is deployed ---

ws="$(make_workspace missing-wasm)"
echo "stellar_stream_hive_stream.wasm" >"$ws/state/omit"
run_script "$ws" deploy.sh testnet deployer
check "#444 build with one missing wasm exits nonzero" test "$RC" -ne 0
check "#444 error names the exact missing file" \
  grep -q "target/wasm32v1-none/release/stellar_stream_hive_stream.wasm" "$ws/state/err"
check "#444 error names the package that should produce it" \
  grep -q "stellar-stream-hive-stream" "$ws/state/err"
check "#444 does not name the files that were present" \
  bash -c "! grep -q 'vault.wasm\|registry.wasm' '$ws/state/err'"
check "#444 no contract was deployed" bash -c "! grep -q 'contract deploy' '$ws/state/log'"

# --- #445: a full run in an isolated workspace leaves committed records alone ---

ws="$(make_workspace full-deploy)"
run_script "$ws" deploy.sh testnet deployer
check "#445 deploy succeeds in the isolated workspace" test "$RC" -eq 0
check "#445 record is written inside the isolated workspace" \
  test -f "$ws/deployments/testnet.json"
check "#445 isolated record holds the deployed vault id" \
  grep -q '"id": "CVAULT"' "$ws/deployments/testnet.json"

committed_hash_after="$(git -C "$REPO_DIR" hash-object -- "$COMMITTED_RECORD" 2>/dev/null || echo missing)"
committed_status_after="$(git -C "$REPO_DIR" status --porcelain -- deployments)"
check "#445 committed deployments/testnet.json is unchanged" \
  test "$committed_hash_before" = "$committed_hash_after"
check "#445 git status for deployments/ is unchanged" \
  test "$committed_status_before" = "$committed_status_after"

# --- #446: malformed deployment JSON gives a parse diagnostic and no network call ---

ws="$(make_workspace malformed-json)"
printf '{ "network": "testnet", "admin": ' >"$ws/deployments/testnet.json"
run_script "$ws" verify-deployment.sh testnet deployer
check "#446 malformed record exits nonzero" test "$RC" -ne 0
check "#446 reports a parse diagnostic" grep -q "is not valid JSON" "$ws/state/err"
check "#446 diagnostic names the record file" \
  grep -q "deployments/testnet.json" "$ws/state/err"
check "#446 makes no stellar invocation" test ! -s "$ws/state/log"

# --- #447: a missing required id fails before verification and names the field ---

ws="$(make_workspace missing-id)"
cat >"$ws/deployments/testnet.json" <<JSON
{
  "network": "testnet",
  "admin": "$ADMIN",
  "contracts": {
    "vault": {},
    "stream": { "id": "CSTREAM" },
    "registry": { "id": "CREGISTRY" }
  }
}
JSON
run_script "$ws" verify-deployment.sh testnet deployer
check "#447 record missing a contract id exits nonzero" test "$RC" -ne 0
check "#447 error names the missing field" \
  grep -q "contracts.vault.id" "$ws/state/err"
check "#447 makes no stellar invocation" test ! -s "$ws/state/log"

# --- Control: a valid record verifies, so the stubs are wired correctly ---

ws="$(make_workspace valid-record)"
write_valid_record "$ws/deployments/testnet.json"
run_script "$ws" verify-deployment.sh testnet deployer
check "control: a valid record verifies" test "$RC" -eq 0
check "control: verification reached the stellar stub" test -s "$ws/state/log"

echo
echo "passed: $PASS, failed: $FAIL"
[ "$FAIL" -eq 0 ]
