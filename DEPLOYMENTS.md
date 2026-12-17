# Deployments

This file records the on-chain addresses of every deployed Stellar Stream
Hive contract, per network.

## Testnet

Deployed 2026-10-12 with `scripts/deploy.sh testnet deployer`. Admin (all three
contracts): `GBLEJOG7B6ONTCL4F3T7F5G5NVYVKLLEMTV2C6XVZ7BF2ML4TUQVVZHI`.
Machine-readable copy: [`deployments/testnet.json`](deployments/testnet.json).

| Contract | Contract ID | WASM sha256 | Deployed at |
|---|---|---|---|
| Vault | [`CB67RYDOOIOR2YZERK77URMXDCOLDAVOFELZERDCH562OH2NMP2UNG2N`](https://stellar.expert/explorer/testnet/contract/CB67RYDOOIOR2YZERK77URMXDCOLDAVOFELZERDCH562OH2NMP2UNG2N) | `3f660d81c46d412686c2908b1f0111ae5d9d44a972964487e89b8de829533d47` | 2026-10-12T09:30:26Z |
| Stream | [`CCYM2PIMNHOJKWRV677QQNFUMNU2JKEHXTQKK6D3D7JF2UTEB5JNINYY`](https://stellar.expert/explorer/testnet/contract/CCYM2PIMNHOJKWRV677QQNFUMNU2JKEHXTQKK6D3D7JF2UTEB5JNINYY) | `317e697348e4144c04aafc65d4be4da7bb6a9d3dffb270967c440cd48cd8a581` | 2026-10-12T09:30:26Z |
| Registry | [`CA3MEGSTTI576GDVRFXZ2YJGGO3LAKOPNPGZ34F46FEDDHDCOWYQTNMG`](https://stellar.expert/explorer/testnet/contract/CA3MEGSTTI576GDVRFXZ2YJGGO3LAKOPNPGZ34F46FEDDHDCOWYQTNMG) | `ee857043d09cc82d8c07cb3305a61fb2c689edec1caea2b3ae646bb5d1f0ef54` | 2026-10-12T09:30:26Z |

The deploy script verified on-chain that the vault and registry admins are the
deployer, that the vault trusts the Stream contract, and that Stream starts
unpaused.

**Smoke test.** A real 10 XLM stream (id 1) was created on this deployment
([transaction](https://stellar.expert/explorer/testnet/tx/d22931b46cc4db0edfa23b8ff06c90b85eec748f3b3e5f521cc2aee223852ec8)):
the funds moved into the vault, the `create` event carried all eight fields,
and `get_stream` returned the expected record.

## Mainnet

_Not yet deployed. Mainnet deployment will only follow a successful
testnet deployment, a completed audit, and explicit sign-off — this
project is a grant-stage prototype._

## Verify a deployment yourself

You don't have to trust this file. Anyone can repeat the on-chain checks that
`scripts/deploy.sh` runs, against the live contracts, with the
[Stellar CLI](https://developer.stellar.org/docs/tools/cli). These calls are
read-only, so `--source` can be any identity, including one with no funds.

Set the testnet ids from the table above:

```bash
export NETWORK=testnet
export VAULT_ID=CB67RYDOOIOR2YZERK77URMXDCOLDAVOFELZERDCH562OH2NMP2UNG2N
export STREAM_ID=CCYM2PIMNHOJKWRV677QQNFUMNU2JKEHXTQKK6D3D7JF2UTEB5JNINYY
export REGISTRY_ID=CA3MEGSTTI576GDVRFXZ2YJGGO3LAKOPNPGZ34F46FEDDHDCOWYQTNMG
export ADMIN=GBLEJOG7B6ONTCL4F3T7F5G5NVYVKLLEMTV2C6XVZ7BF2ML4TUQVVZHI
```

Then run the four read calls. Each one matches a check in `deploy.sh`:

```bash
# 1. The vault's admin is the deployer
stellar contract invoke --id $VAULT_ID --source <any identity> --network $NETWORK -- get_admin
# expect: "GBLEJOG7B6ONTCL4F3T7F5G5NVYVKLLEMTV2C6XVZ7BF2ML4TUQVVZHI"

# 2. The vault trusts the stream contract
stellar contract invoke --id $VAULT_ID --source <any identity> --network $NETWORK -- get_stream_contract
# expect: "CCYM2PIMNHOJKWRV677QQNFUMNU2JKEHXTQKK6D3D7JF2UTEB5JNINYY"

# 3. The registry's admin is the deployer
stellar contract invoke --id $REGISTRY_ID --source <any identity> --network $NETWORK -- get_admin
# expect: "GBLEJOG7B6ONTCL4F3T7F5G5NVYVKLLEMTV2C6XVZ7BF2ML4TUQVVZHI"

# 4. The stream contract starts unpaused
stellar contract invoke --id $STREAM_ID --source <any identity> --network $NETWORK -- is_paused
# expect: false
```

Check 4 reports the current state. If the admin has paused the stream contract
since deployment, it prints `true`. A `true` result doesn't mean the
deployment is wrong, but it does mean the check no longer describes the
deployment-time state.

The addresses in the expected output are the same ones written to the table
above. If a check disagrees with this file, trust the chain and open an issue.

To run checks 1 to 4 in one command, use
[`scripts/verify-deployment.sh`](scripts/verify-deployment.sh). It reads the
ids from [`deployments/testnet.json`](deployments/testnet.json), so you don't
need to export them. It needs the `stellar` CLI and `jq` on your `PATH`, and
it exits non-zero on any mismatch:

```bash
scripts/verify-deployment.sh testnet <identity>
```

### Check the stream contract's wiring

Checks 1 and 2 cover the vault's side of the wiring. These two read-only calls
cover the stream contract's side: the vault it was initialized with, and its
admin. `scripts/deploy.sh` and `scripts/verify-deployment.sh` do not run them,
so run them by hand:

```bash
# 5. The stream contract was initialized with the vault
stellar contract invoke --id $STREAM_ID --source <any identity> --network $NETWORK -- get_vault
# expect: "CB67RYDOOIOR2YZERK77URMXDCOLDAVOFELZERDCH562OH2NMP2UNG2N"

# 6. The stream contract's admin is the deployer
stellar contract invoke --id $STREAM_ID --source <any identity> --network $NETWORK -- get_admin
# expect: "GBLEJOG7B6ONTCL4F3T7F5G5NVYVKLLEMTV2C6XVZ7BF2ML4TUQVVZHI"
```

### Compare WASM hashes

The `wasm_sha256` column is the hash of each optimized WASM binary. To confirm
that a contract runs that exact code, fetch its code from the chain and hash
it:

```bash
stellar contract fetch --id $VAULT_ID --network $NETWORK --out-file vault.wasm
sha256sum vault.wasm
# expect: 3f660d81c46d412686c2908b1f0111ae5d9d44a972964487e89b8de829533d47
```

Repeat with `$STREAM_ID` (expect `317e697348e4144c04aafc65d4be4da7bb6a9d3dffb270967c440cd48cd8a581`)
and `$REGISTRY_ID` (expect `ee857043d09cc82d8c07cb3305a61fb2c689edec1caea2b3ae646bb5d1f0ef54`).

Rebuilding the source yourself gives the same hash only if the toolchain and
dependencies match. The repo pins the Rust toolchain in `rust-toolchain.toml`
and the dependency versions in `Cargo.lock`, and `deploy.sh` hashes the output
after `stellar contract optimize`, so repeat that step too.

## Deployment time vs. verification time

A deployment record captures two distinct moments that are easy to confuse.

**Deployment time** is when the transaction that uploaded and instantiated the
contract was included in a ledger. It is fixed forever and recorded in the
`Deployed at` column of each table (e.g. `2026-10-12T09:30:26Z`).

**Verification time** is when someone ran the read-only checks (admin,
wiring, WASM hash) to confirm the contract behaves as expected. That check
can happen days or weeks after the deployment.

Example: the testnet contracts were deployed at ledger sequence ~1 234 500
(`2026-10-12T09:30:26Z`). A reviewer ran `scripts/verify-deployment.sh`
on `2026-10-19` at ledger ~1 298 000. Both timestamps are valid; they
describe different things. When filing an issue or reading a record, note
which one you are referring to.

## Addresses and source revisions

Every row in a deployment table corresponds to a specific build of the
source. To find the exact source that produced a deployment:

1. Look at the `Deployed at` timestamp for the record.
2. Find the git tag or commit that was current at that time. The release
   workflow tags each deployment build as `v<version>` (e.g. `v1.0.0`);
   check the repo's tags or the matching entry in `CHANGELOG.md`.
3. If a tag exists, `git checkout v<version>` gives you the exact source.
   The `Cargo.lock` and `rust-toolchain.toml` at that commit pin the
   dependencies and toolchain, so rebuilding from that ref will reproduce
   the same WASM hashes.

If you cannot identify the source revision for a record (for example, an
older deployment predates the tagging convention), label it
**`ref: unknown`** in any notes or issue comments rather than guessing.
Open an issue to backfill the mapping if the deployment is still active.

## Handoff checklist for API and frontend maintainers

When a new deployment lands on a network that the API or frontend consumes,
the downstream maintainer needs the following values. All of them are
readable from this file and from `deployments/<network>.json`.

| Value | Where to find it | How to verify |
|---|---|---|
| Vault contract ID | `deployments/<network>.json` → `vault.id` | `stellar contract invoke … -- get_admin` returns the expected admin |
| Stream contract ID | `deployments/<network>.json` → `stream.id` | `stellar contract invoke … -- is_paused` returns `false` on a live deployment |
| Registry contract ID | `deployments/<network>.json` → `registry.id` | `stellar contract invoke … -- get_admin` returns the expected admin |
| Network passphrase / name | `testnet` or `mainnet`; passphrases are Stellar's well-known values | Confirmed by the network any `stellar contract invoke` call targets |
| Admin public key | `deployments/<network>.json` → `admin` | Returned by `get_admin` on the vault and registry |

The API repo uses `STREAM_CONTRACT_ID`. The frontend repo uses
`NEXT_PUBLIC_VAULT_CONTRACT_ID`, `NEXT_PUBLIC_STREAM_CONTRACT_ID`, and
`NEXT_PUBLIC_REGISTRY_CONTRACT_ID`. Both sets of values are printed by
`scripts/deploy.sh` at the end of a successful run.

Verify contract IDs against the chain with `scripts/verify-deployment.sh`
before wiring them into environment variables. Do not copy them from an
unverified source.

## What is safe to share in support requests

When reporting a problem or asking for help, the following values are safe
to include in a public issue, forum post, or chat message:

- Contract IDs (the `C…` Strkey addresses in the tables above)
- The network name (`testnet` or `mainnet`)
- Ledger sequence numbers at which you observed specific behaviour
- Transaction IDs (the `tx/…` hashes in Stellar Expert links)
- WASM sha256 hashes

Do **not** share:

- Secret keys or seed phrases for any identity
- The private key of the deployer or admin identity
- Any signing credentials, even ones you believe are for a throwaway
  account — treat all secret material as sensitive

The admin public key (`GBLEJOG7B6…`) is already listed in this file and
is safe to share; only the corresponding secret key must stay private.

## How this file gets updated

`scripts/deploy.sh <network> <identity>` builds, optimizes and deploys all
three contracts in dependency order (vault -> stream -> registry), initializes
them, and then **verifies the wiring on-chain** (admins, the vault's trusted
stream contract, and that the stream contract starts unpaused) before
reporting success.

It writes `deployments/<network>.json` (contract ids, WASM sha256, admin,
timestamp) and prints a ready-to-paste table for this file plus the
environment lines for the frontend (`NEXT_PUBLIC_*_CONTRACT_ID`) and the API
(`STREAM_CONTRACT_ID`).

Deploying to mainnet additionally requires `CONFIRM_MAINNET=yes`; the
contracts have not been audited (see `SECURITY.md`).
