#!/usr/bin/env bash
#
# Deploys the Stellar Stream Hive contracts (vault, stream, registry) to a
# Soroban network, in dependency order, wires them together, verifies the
# wiring, and records the result.
#
# Requirements:
#   - the `stellar` CLI (https://developer.stellar.org/docs/tools/cli)
#   - a funded identity configured for the target network
#     (e.g. `stellar keys generate deployer --network testnet --fund`)
#
# Usage:
#   scripts/deploy.sh [--dry-run] [network] [source-identity]
#
#   scripts/deploy.sh testnet deployer
#   scripts/deploy.sh --dry-run testnet deployer
#   CONFIRM_MAINNET=yes scripts/deploy.sh mainnet deployer
#
# Named deployment identity:
#   The second argument is the name (alias) of a `stellar keys` identity, not
#   a secret key. It is passed as `--source <alias>` to every deploy and
#   invoke call, and its public address becomes the contracts' admin.
#   For example, with a public test identity called "alice":
#
#   stellar keys generate alice --network testnet --fund
#   scripts/deploy.sh testnet alice
#
# Working directory:
#   The script can be run from any directory; it changes to the repository
#   root first, so build artifacts and deployments/<network>.json are always
#   resolved relative to the repository, never to the caller's directory.
#
# Options:
#   --dry-run   Build and optimize the wasm locally, then print the planned
#               steps and the exact `stellar` commands in order, without
#               running any of them: no `stellar contract deploy`/`invoke`,
#               no network calls, and no deployments/<network>.json written.
#               Works even if the identity does not exist yet.
#
# Outputs:
#   deployments/<network>.json   contract ids, wasm hashes, admin, timestamp
#   stdout                       a DEPLOYMENTS.md table and the env lines the
#                                frontend and API need
#
# Errors:
#   Any failure exits nonzero and names the stage it happened in, e.g.
#   "error: [stage: build] cargo build failed (exit 101)". Stages, in order:
#   preflight, build, optimize, deploy, initialize, verify, record.
#
# Re-running deploys fresh contract instances (Soroban has no "redeploy in
# place" for code plus storage); each run gets a new set of contract ids and
# overwrites deployments/<network>.json.

set -euo pipefail

# Prints the usage block from the header comment above.
usage() {
  awk 'NR > 1 && /^#/ { sub(/^# ?/, ""); print; next } NR > 1 { exit }' "$0"
}

DRY_RUN=0
POSITIONAL=()
for arg in "$@"; do
  case "$arg" in
    -h | --help)
      usage
      exit 0
      ;;
    --dry-run) DRY_RUN=1 ;;
    -*)
      echo "error: unknown option '$arg'" >&2
      exit 1
      ;;
    *) POSITIONAL+=("$arg") ;;
  esac
done

NETWORK="${POSITIONAL[0]:-testnet}"
SOURCE="${POSITIONAL[1]:-deployer}"

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

# The deployment stage currently running; included in every error message
# so a failure says where it happened (build, deploy, initialize, ...).
CURRENT_STAGE="preflight"

die() {
  echo "error: [stage: $CURRENT_STAGE] $*" >&2
  exit 1
}

# Marks the start of a deployment stage.
stage() {
  CURRENT_STAGE="$1"
}

command -v stellar >/dev/null 2>&1 \
  || die "the 'stellar' CLI was not found on PATH. Install it with: cargo install stellar-cli"

# Built-in networks are always accepted; any other name must be a network
# configured in the CLI (`stellar network add`). Fail here, not mid-deploy.
case "$NETWORK" in
  testnet | futurenet | local | mainnet) ;;
  *)
    if ! stellar network ls 2>/dev/null | awk '{ print $1 }' | grep -qx -- "$NETWORK"; then
      die "unknown network '$NETWORK' (expected testnet, futurenet, local, mainnet, or a network configured with 'stellar network add')"
    fi
    ;;
esac

# Mainnet moves real funds' worth of trust; make it impossible to hit by accident.
if [ "$NETWORK" = "mainnet" ] && [ "${CONFIRM_MAINNET:-}" != "yes" ]; then
  die "refusing to deploy to mainnet without CONFIRM_MAINNET=yes. The contracts are unaudited; see SECURITY.md."
fi

command -v stellar >/dev/null 2>&1 \
  || die "the 'stellar' CLI was not found on PATH. Install it with: cargo install stellar-cli"

if [ "$DRY_RUN" = 1 ]; then
  # Local lookup only; fall back to a placeholder so a dry run works before
  # the identity has been created.
  ADMIN_ADDRESS="$(stellar keys address "$SOURCE" 2>/dev/null)" || ADMIN_ADDRESS="<admin-address-of-$SOURCE>"
  echo "== DRY RUN: no contracts will be deployed and no network calls made =="
  echo "== Stellar Stream Hive: would deploy to '$NETWORK' as '$SOURCE' ($ADMIN_ADDRESS) =="
else
  ADMIN_ADDRESS="$(stellar keys address "$SOURCE" 2>/dev/null)" \
    || die "identity '$SOURCE' does not exist. Create it with: stellar keys generate $SOURCE --network $NETWORK --fund"
  echo "== Stellar Stream Hive: deploying to '$NETWORK' as '$SOURCE' ($ADMIN_ADDRESS) =="
fi

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | cut -d' ' -f1
  else
    shasum -a 256 "$1" | cut -d' ' -f1
  fi
}

# `stellar contract invoke` prints return values as JSON; strip the quotes
# from a string result so it can be compared to a plain address.
unquote() {
  tr -d '"[:space:]'
}

invoke() {
  local id="$1"
  shift
  if [ "$DRY_RUN" = 1 ]; then
    echo "[dry-run] stellar contract invoke --id $id --source $SOURCE --network $NETWORK -- $*" >&2
    return 0
  fi
  local status=0
  stellar contract invoke --id "$id" --source "$SOURCE" --network "$NETWORK" -- "$@" || status=$?
  if [ "$status" -ne 0 ]; then
    die "stellar contract invoke of '$1' on contract $id failed (exit $status)"
  fi
}

expect_eq() {
  local what="$1" actual="$2" expected="$3"
  if [ "$DRY_RUN" = 1 ]; then
    echo "[dry-run] would verify: $what == '$expected'"
    return 0
  fi
  if [ "$actual" != "$expected" ]; then
    die "verification failed: $what is '$actual', expected '$expected'"
  fi
  echo "ok: $what"
}

if command -v rustup >/dev/null 2>&1 \
  && ! rustup target list --installed | grep -qx "wasm32v1-none"; then
  die "the wasm32v1-none target is not installed. Install it with: rustup target add wasm32v1-none"
fi

stage build
echo
echo "-- Building all contracts to wasm32v1-none (release) --"
BUILD_STATUS=0
cargo build --target wasm32v1-none --release \
  -p stellar-stream-hive-vault \
  -p stellar-stream-hive-stream \
  -p stellar-stream-hive-registry || BUILD_STATUS=$?
[ "$BUILD_STATUS" -eq 0 ] || die "cargo build failed (exit $BUILD_STATUS)"

WASM_DIR="target/wasm32v1-none/release"
VAULT_WASM="$WASM_DIR/stellar_stream_hive_vault.wasm"
STREAM_WASM="$WASM_DIR/stellar_stream_hive_stream.wasm"
REGISTRY_WASM="$WASM_DIR/stellar_stream_hive_registry.wasm"

for f in "$VAULT_WASM" "$STREAM_WASM" "$REGISTRY_WASM"; do
  [ -f "$f" ] || die "expected build artifact not found: $f"
done

stage optimize
echo
echo "-- Optimizing wasm binaries --"
for f in "$VAULT_WASM" "$STREAM_WASM" "$REGISTRY_WASM"; do
  stellar contract optimize --wasm "$f" || die "stellar contract optimize failed for $f"
done

VAULT_WASM_OPT="${VAULT_WASM%.wasm}.optimized.wasm"
STREAM_WASM_OPT="${STREAM_WASM%.wasm}.optimized.wasm"
REGISTRY_WASM_OPT="${REGISTRY_WASM%.wasm}.optimized.wasm"

VAULT_HASH="$(sha256_of "$VAULT_WASM_OPT")"
STREAM_HASH="$(sha256_of "$STREAM_WASM_OPT")"
REGISTRY_HASH="$(sha256_of "$REGISTRY_WASM_OPT")"

deploy() {
  if [ "$DRY_RUN" = 1 ]; then
    echo "[dry-run] stellar contract deploy --wasm $1 --source $SOURCE --network $NETWORK" >&2
    echo "<${2}-contract-id>"
    return 0
  fi
  local status=0
  stellar contract deploy --wasm "$1" --source "$SOURCE" --network "$NETWORK" || status=$?
  if [ "$status" -ne 0 ]; then
    die "stellar contract deploy of the $2 contract failed (exit $status)"
  fi
}

stage deploy
echo
echo "-- Deploying vault contract --"
VAULT_ID="$(deploy "$VAULT_WASM_OPT" vault)"
echo "vault contract id: $VAULT_ID"

echo
echo "-- Deploying stream contract --"
STREAM_ID="$(deploy "$STREAM_WASM_OPT" stream)"
echo "stream contract id: $STREAM_ID"

echo
echo "-- Deploying registry contract --"
REGISTRY_ID="$(deploy "$REGISTRY_WASM_OPT" registry)"
echo "registry contract id: $REGISTRY_ID"

stage initialize
echo
echo "-- Initializing vault (admin=$ADMIN_ADDRESS, stream_contract=$STREAM_ID) --"
invoke "$VAULT_ID" initialize --admin "$ADMIN_ADDRESS" --stream_contract "$STREAM_ID"

echo
echo "-- Initializing stream contract (admin=$ADMIN_ADDRESS, vault=$VAULT_ID) --"
invoke "$STREAM_ID" initialize --admin "$ADMIN_ADDRESS" --vault "$VAULT_ID"

echo
echo "-- Initializing registry contract (admin=$ADMIN_ADDRESS) --"
invoke "$REGISTRY_ID" initialize --admin "$ADMIN_ADDRESS"

if [ "" = "true" ]; then
  echo
  echo "== Dry run complete: deployment sequence planned successfully =="
  exit 0
fi

stage verify
echo
echo "-- Verifying the deployment --"
# Each result is captured in an assignment first so that a failed invoke
# stops the script (set -e) with its own stage error, instead of being
# swallowed inside a command substitution argument.
ACTUAL="$(invoke "$VAULT_ID" get_admin | unquote)"
expect_eq "vault admin" "$ACTUAL" "$ADMIN_ADDRESS"
ACTUAL="$(invoke "$VAULT_ID" get_stream_contract | unquote)"
expect_eq "vault trusts the stream contract" "$ACTUAL" "$STREAM_ID"
ACTUAL="$(invoke "$REGISTRY_ID" get_admin | unquote)"
expect_eq "registry admin" "$ACTUAL" "$ADMIN_ADDRESS"
ACTUAL="$(invoke "$STREAM_ID" is_paused | unquote)"
expect_eq "stream contract starts unpaused" "$ACTUAL" "false"

if [ "$DRY_RUN" = 1 ]; then
  echo
  echo "== Dry run complete: nothing was deployed and deployments/$NETWORK.json was not written =="
  echo "Planned order: deploy vault, stream, registry; initialize vault, stream, registry; verify wiring."
  exit 0
fi

stage record
DEPLOYED_AT="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
mkdir -p deployments

# Keep the previous ids: funds may still sit in the old contracts.
if [ -f "deployments/$NETWORK.json" ]; then
  BACKUP="deployments/$NETWORK.$(date -u +%Y%m%dT%H%M%SZ).json.bak"
  cp "deployments/$NETWORK.json" "$BACKUP"
  echo "kept the previous deployment record as $BACKUP"
fi

cat > "deployments/$NETWORK.json" <<EOF
{
  "network": "$NETWORK",
  "deployed_at": "$DEPLOYED_AT",
  "admin": "$ADMIN_ADDRESS",
  "contracts": {
    "vault":    { "id": "$VAULT_ID",    "wasm_sha256": "$VAULT_HASH" },
    "stream":   { "id": "$STREAM_ID",   "wasm_sha256": "$STREAM_HASH" },
    "registry": { "id": "$REGISTRY_ID", "wasm_sha256": "$REGISTRY_HASH" }
  }
}
EOF

echo
echo "== Deployment complete: wrote deployments/$NETWORK.json =="
echo
echo "DEPLOYMENTS.md ($NETWORK):"
echo
echo "| Contract | Contract ID | WASM sha256 | Deployed at |"
echo "|---|---|---|---|"
echo "| Vault | $VAULT_ID | $VAULT_HASH | $DEPLOYED_AT |"
echo "| Stream | $STREAM_ID | $STREAM_HASH | $DEPLOYED_AT |"
echo "| Registry | $REGISTRY_ID | $REGISTRY_HASH | $DEPLOYED_AT |"
echo
echo "Frontend (.env.local):"
echo "  NEXT_PUBLIC_STREAM_CONTRACT_ID=$STREAM_ID"
echo "  NEXT_PUBLIC_VAULT_CONTRACT_ID=$VAULT_ID"
echo "  NEXT_PUBLIC_REGISTRY_CONTRACT_ID=$REGISTRY_ID"
echo
echo "API (.env):"
echo "  STREAM_CONTRACT_ID=$STREAM_ID"
