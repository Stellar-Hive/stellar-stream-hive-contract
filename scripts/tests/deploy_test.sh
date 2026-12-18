#!/usr/bin/env bash
#
# Non-networked tests for scripts/deploy.sh.
#
# Every external tool the script calls (`stellar`, `cargo`, `rustup`) is
# replaced by a stub on PATH, and the script runs from a copy inside a
# throwaway fixture repository, so nothing is built, nothing touches a
# network, and the real repository's target/ and deployments/ are untouched.
#
# Covers:
#   - a failing build and a failing contract invoke each exit nonzero and
#     name their stage in the error message
#   - --help shows the named identity example, and a named identity alias is
#     passed as `--source <alias>` to every deploy and invoke call
#   - running from a sibling directory still resolves build artifacts and
#     deployments/<network>.json relative to the repository root
#
# Usage:
#   scripts/tests/deploy_test.sh

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DEPLOY_SH="$SCRIPT_DIR/../deploy.sh"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

FAILURES=0
pass() { echo "ok: $*"; }
fail() {
  echo "FAIL: $*" >&2
  FAILURES=$((FAILURES + 1))
}

# --- stubs ------------------------------------------------------------------

STUB_BIN="$WORK/bin"
mkdir -p "$STUB_BIN"

# stellar: logs every call to $STUB_LOG and answers just enough for a deploy.
# STUB_FAIL_INVOKE=<fn> makes `contract invoke ... -- <fn>` fail.
cat > "$STUB_BIN/stellar" <<'STUB'
#!/usr/bin/env bash
echo "stellar $*" >> "$STUB_LOG"
case "$1 $2" in
  "keys address")
    echo "GADMIN${3^^}"
    ;;
  "network ls")
    ;;
  "contract optimize")
    # stellar contract optimize --wasm <file>
    cp "$4" "${4%.wasm}.optimized.wasm"
    ;;
  "contract deploy")
    # stellar contract deploy --wasm <file> --source <id> --network <net>
    name="$(basename "$4" .optimized.wasm)"
    echo "C${name^^}"
    ;;
  "contract invoke")
    source_id=""
    fn=""
    shift 2
    while [ "$#" -gt 0 ]; do
      case "$1" in
        --source) source_id="$2"; shift 2 ;;
        --) fn="$2"; break ;;
        *) shift ;;
      esac
    done
    if [ -n "${STUB_FAIL_INVOKE:-}" ] && [ "$fn" = "$STUB_FAIL_INVOKE" ]; then
      echo "stub: simulated invoke failure for $fn" >&2
      exit 1
    fi
    case "$fn" in
      get_admin) echo "\"GADMIN${source_id^^}\"" ;;
      get_stream_contract) echo "\"CSTELLAR_STREAM_HIVE_STREAM\"" ;;
      is_paused) echo "false" ;;
    esac
    ;;
  *)
    ;;
esac
STUB

# cargo: STUB_FAIL_BUILD=1 simulates a compile failure; otherwise it writes
# the three wasm artifacts relative to the current directory, which is the
# repository root if deploy.sh changed directory correctly.
cat > "$STUB_BIN/cargo" <<'STUB'
#!/usr/bin/env bash
echo "cargo $* (cwd=$PWD)" >> "$STUB_LOG"
if [ "${STUB_FAIL_BUILD:-}" = 1 ]; then
  echo "stub: simulated compile error" >&2
  exit 101
fi
out="target/wasm32v1-none/release"
mkdir -p "$out"
for c in vault stream registry; do
  printf 'wasm-%s' "$c" > "$out/stellar_stream_hive_$c.wasm"
done
STUB

cat > "$STUB_BIN/rustup" <<'STUB'
#!/usr/bin/env bash
echo "wasm32v1-none"
STUB

chmod +x "$STUB_BIN/stellar" "$STUB_BIN/cargo" "$STUB_BIN/rustup"

# Stubs first, then only system directories, so no real stellar/cargo runs.
STUB_PATH="$STUB_BIN:/usr/local/bin:/usr/bin:/bin"

# Creates a fresh fixture repository holding a copy of deploy.sh and prints
# its path.
new_fixture() {
  local root
  root="$(mktemp -d "$WORK/fixture.XXXXXX")"
  mkdir -p "$root/repo/scripts" "$root/sibling"
  cp "$DEPLOY_SH" "$root/repo/scripts/deploy.sh"
  chmod +x "$root/repo/scripts/deploy.sh"
  echo "$root"
}

# run_deploy <fixture> <cwd> <log> [env...] -- [args...]
# Runs the fixture's deploy.sh from <cwd>; sets RUN_STATUS, RUN_OUT, RUN_ERR.
# RUN_SCRIPT overrides how the script is named (e.g. a relative path).
run_deploy() {
  local fixture="$1" cwd="$2" log="$3"
  shift 3
  local script="${RUN_SCRIPT:-$fixture/repo/scripts/deploy.sh}"
  local envs=()
  while [ "$#" -gt 0 ] && [ "$1" != "--" ]; do
    envs+=("$1")
    shift
  done
  [ "${1:-}" = "--" ] && shift
  : > "$log"
  RUN_STATUS=0
  (
    cd "$cwd"
    env -i HOME="$WORK" PATH="$STUB_PATH" STUB_LOG="$log" "${envs[@]}" \
      "$script" "$@"
  ) > "$WORK/out" 2> "$WORK/err" || RUN_STATUS=$?
  RUN_OUT="$(cat "$WORK/out")"
  RUN_ERR="$(cat "$WORK/err")"
}

# --- stage-labelled failures (#442) -----------------------------------------

test_build_failure_reports_stage() {
  local fx log
  fx="$(new_fixture)"
  log="$fx/stub.log"
  run_deploy "$fx" "$fx/repo" "$log" STUB_FAIL_BUILD=1 -- testnet deployer
  if [ "$RUN_STATUS" -eq 0 ]; then
    fail "build failure: expected a nonzero exit, got 0"
  elif ! grep -q '\[stage: build\]' <<<"$RUN_ERR"; then
    fail "build failure: stderr does not name the build stage: $RUN_ERR"
  elif grep -q 'contract deploy' "$log"; then
    fail "build failure: deploy ran after a failed build"
  else
    pass "build failure exits $RUN_STATUS and reports [stage: build]"
  fi
}

test_invoke_failure_reports_stage() {
  local fx log
  fx="$(new_fixture)"
  log="$fx/stub.log"
  run_deploy "$fx" "$fx/repo" "$log" STUB_FAIL_INVOKE=initialize -- testnet deployer
  if [ "$RUN_STATUS" -eq 0 ]; then
    fail "invoke failure: expected a nonzero exit, got 0"
  elif ! grep -q '\[stage: initialize\]' <<<"$RUN_ERR"; then
    fail "invoke failure: stderr does not name the initialize stage: $RUN_ERR"
  elif ! grep -q "invoke of 'initialize'" <<<"$RUN_ERR"; then
    fail "invoke failure: stderr does not name the failed function: $RUN_ERR"
  elif [ -e "$fx/repo/deployments/testnet.json" ]; then
    fail "invoke failure: a deployment record was written after a failure"
  else
    pass "invoke failure exits $RUN_STATUS and reports [stage: initialize]"
  fi

  fx="$(new_fixture)"
  log="$fx/stub.log"
  run_deploy "$fx" "$fx/repo" "$log" STUB_FAIL_INVOKE=get_admin -- testnet deployer
  if [ "$RUN_STATUS" -eq 0 ]; then
    fail "verify invoke failure: expected a nonzero exit, got 0"
  elif ! grep -q '\[stage: verify\]' <<<"$RUN_ERR"; then
    fail "verify invoke failure: stderr does not name the verify stage: $RUN_ERR"
  else
    pass "verify invoke failure exits $RUN_STATUS and reports [stage: verify]"
  fi
}

# --- named deployment identity (#443) ---------------------------------------

test_help_shows_named_identity_example() {
  local out
  out="$(PATH="$STUB_PATH" "$DEPLOY_SH" --help)"
  if grep -q 'scripts/deploy.sh testnet alice' <<<"$out" \
    && grep -q 'stellar keys generate alice --network testnet --fund' <<<"$out"; then
    pass "--help shows the named identity example (alice)"
  else
    fail "--help is missing the named identity example"
  fi
}

test_named_identity_used_throughout() {
  local fx log calls bad
  fx="$(new_fixture)"
  log="$fx/stub.log"
  run_deploy "$fx" "$fx/repo" "$log" -- testnet alice
  if [ "$RUN_STATUS" -ne 0 ]; then
    fail "named identity: deploy failed (exit $RUN_STATUS): $RUN_ERR"
    return
  fi

  grep -q '^stellar keys address alice$' "$log" \
    || fail "named identity: admin address was not looked up for 'alice'"

  calls="$(grep -E '^stellar contract (deploy|invoke) ' "$log" || true)"
  # 3 deploys + 3 initializes + 4 verification reads.
  if [ "$(wc -l <<<"$calls")" -ne 10 ]; then
    fail "named identity: expected 10 deploy/invoke calls, got: $calls"
  fi
  bad="$(grep -v -- '--source alice --network testnet' <<<"$calls" || true)"
  if [ -n "$bad" ]; then
    fail "named identity: calls without '--source alice': $bad"
  elif ! grep -q '"admin": "GADMINALICE"' "$fx/repo/deployments/testnet.json"; then
    fail "named identity: deployment record admin is not alice's address"
  else
    pass "named identity 'alice' is passed as --source to every deploy and invoke"
  fi
}

# --- working directory independence (#441) ----------------------------------

test_runs_from_sibling_directory() {
  local fx log
  fx="$(new_fixture)"
  log="$fx/stub.log"
  # Invoked by a relative path from a sibling of the repository.
  RUN_SCRIPT="../repo/scripts/deploy.sh" \
    run_deploy "$fx" "$fx/sibling" "$log" -- testnet deployer
  if [ "$RUN_STATUS" -ne 0 ]; then
    fail "sibling cwd: deploy failed (exit $RUN_STATUS): $RUN_ERR"
    return
  fi
  if ! grep -q "^cargo .*(cwd=$fx/repo)$" "$log"; then
    fail "sibling cwd: cargo did not run from the repository root: $(grep '^cargo' "$log")"
  elif ! grep -q "contract optimize --wasm target/wasm32v1-none/release/" "$log"; then
    fail "sibling cwd: wasm paths are not repository-relative"
  elif [ ! -f "$fx/repo/deployments/testnet.json" ]; then
    fail "sibling cwd: deployments/testnet.json was not written under the repository root"
  elif [ -e "$fx/sibling/deployments" ] || [ -e "$fx/sibling/target" ]; then
    fail "sibling cwd: files were written into the caller's directory"
  else
    pass "running from a sibling directory resolves paths from the repository root"
  fi
}

test_build_failure_reports_stage
test_invoke_failure_reports_stage
test_help_shows_named_identity_example
test_named_identity_used_throughout
test_runs_from_sibling_directory

if [ "$FAILURES" -ne 0 ]; then
  echo "$FAILURES deploy.sh test(s) failed" >&2
  exit 1
fi
echo "all deploy.sh tests passed"
