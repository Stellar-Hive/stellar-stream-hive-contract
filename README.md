# Stellar Stream Hive — Contracts

[![CI](https://github.com/Stellar-Hive/stellar-stream-hive-contract/actions/workflows/ci.yml/badge.svg)](https://github.com/Stellar-Hive/stellar-stream-hive-contract/actions/workflows/ci.yml)
[![Audit](https://github.com/Stellar-Hive/stellar-stream-hive-contract/actions/workflows/audit.yml/badge.svg)](https://github.com/Stellar-Hive/stellar-stream-hive-contract/actions/workflows/audit.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

Soroban smart contracts for real-time, per-ledger token streaming on
Stellar. Think Sablier or Superfluid, native to Stellar: an employer
streams tokens to a recipient continuously between a start and end
ledger, and the recipient can withdraw whatever has accrued at any
moment. The primary use case is payroll, but the contracts are
general-purpose payment streams.

This repository holds the on-chain contracts only. See the sister repos
for the indexing API and the web frontend:

- API/indexer: <https://github.com/Stellar-Hive/stellar-stream-hive-api>
- Frontend: <https://github.com/Stellar-Hive/stellar-stream-hive-frontend>

## Status

- Deployed to **Stellar testnet**; mainnet is not deployed yet. Contract addresses are in [DEPLOYMENTS.md](DEPLOYMENTS.md).
- **Not audited.** Do not use with funds you cannot afford to lose. See [SECURITY.md](SECURITY.md).
- Deployment records per network live in [`deployments/`](deployments/README.md).

## Architecture

Three contracts, each a workspace member under `contracts/`:

```text
                     ┌────────────────────┐
   create_stream     │                    │   deposit / release / refund
   withdraw          │  Stream Contract   │──────────────────────────────┐
   cancel_stream      │  (math + rules)    │                              │
        │            └────────────────────┘                              ▼
        │                       ▲                                ┌───────────────┐
        │                       │ register_stream / update_stream│ Vault Contract │
        ▼                       │ (optional, off-chain wired)    │ (holds funds)  │
┌──────────────┐        ┌───────┴────────┐                       └───────────────┘
│ Employer /   │        │   Registry     │
│ Recipient    │        │   Contract     │
│ (end users)  │        │  (index/stats) │
└──────────────┘        └────────────────┘
```

- **[Stream](docs/stream.md)** is the core: it owns the linear, per-ledger
  accrual math, tracks each stream's schedule and withdrawal history, and
  enforces who can withdraw or cancel what. It never holds funds itself.
- **[Vault](docs/vault.md)** is the only contract that actually custodies
  tokens. It moves funds solely on instruction from the stream contract,
  gated by a hard-checked caller identity — see its
  ["security boundary"](docs/vault.md#the-security-boundary) section.
- **[Registry](docs/registry.md)** is a read-only index and aggregate
  stats layer (total streams, active streams, volume) for dashboards and
  block explorers. It never custodies funds and isn't in the trust path
  for any transfer.

## Contracts at a glance

Public functions of each contract, grouped as write, read and admin.
Generated from `contracts/*/src/lib.rs` by
[`scripts/contract-functions.sh`](scripts/contract-functions.sh). Write
functions change state, read functions only query it, and admin functions
are gated by the stored admin or are the one-time `initialize`. The registry's
write functions carry no caller check by design; see
[docs/registry.md](docs/registry.md#security-notes-why-write-access-here-is-intentionally-open).

| Contract | Write | Read | Admin |
|---|---|---|---|
| [`vault`](contracts/vault/src/lib.rs) ([docs](docs/vault.md)) | `deposit`, `release`, `refund` | `balance_of_stream`, `total_locked`, `get_stream_contract`, `get_admin` | `initialize`, `set_stream_contract` |
| [`stream`](contracts/stream/src/lib.rs) ([docs](docs/stream.md)) | `create_stream`, `withdraw`, `withdraw_max`, `cancel_stream` | `streamed_amount`, `withdrawable_amount`, `get_stream`, `get_streams_by_sender`, `get_streams_by_recipient`, `get_status`, `count_streams_by_sender`, `count_streams_by_recipient`, `get_streams_by_sender_page`, `get_streams_by_recipient_page`, `is_paused`, `get_admin`, `get_vault` | `initialize`, `pause`, `unpause`, `transfer_admin` |
| [`registry`](contracts/registry/src/lib.rs) ([docs](docs/registry.md)) | `register_stream`, `update_stream` | `get_all_streams`, `stream_count`, `get_streams_page`, `get_stats`, `get_active_streams`, `get_stream_record`, `get_admin` | `initialize` |

## Quickstart

Full setup instructions are in [CONTRIBUTING.md](CONTRIBUTING.md).

**What each step builds and what you need first:**

| Step | What it produces | Prerequisites |
|---|---|---|
| `cargo test` | Native test binaries; no WASM involved | Rust + `cargo` only (no `wasm32v1-none` target, no Stellar CLI) |
| `cargo build --target wasm32v1-none --release` | Three deployable `.wasm` files under `target/wasm32v1-none/release/` | Rust + `cargo` **plus** the `wasm32v1-none` target (`rustup target add wasm32v1-none`) |
| `scripts/deploy.sh` | Live contracts on Stellar testnet | Everything above **plus** the [Stellar CLI](https://developer.stellar.org/docs/tools/cli) and a funded identity |

```bash
git clone https://github.com/Stellar-Hive/stellar-stream-hive-contract.git
cd stellar-stream-hive-contract

# Run the full test suite (75+ tests across all three contracts)
# Requires: Rust only
cargo test

# Build the real deployment artifacts
# Requires: Rust + wasm32v1-none target
cargo build --target wasm32v1-none --release \
  -p stellar-stream-hive-vault \
  -p stellar-stream-hive-stream \
  -p stellar-stream-hive-registry

# Deploy to testnet
# Requires: Rust + wasm32v1-none target + Stellar CLI
stellar keys generate deployer --network testnet --fund
scripts/deploy.sh testnet deployer
```

Deployed contract addresses are tracked in [DEPLOYMENTS.md](DEPLOYMENTS.md).

## How streaming works

```text
elapsed        = min(current_ledger, end_ledger) - start_ledger
total_duration = end_ledger - start_ledger
streamed       = total_amount * elapsed / total_duration
withdrawable   = streamed - withdrawn        (0 before cliff_ledger)
```

All of this runs on checked `i128` arithmetic, multiplying before
dividing to avoid precision loss, and is unit tested exhaustively in
`contracts/stream/src/math.rs`. See [docs/stream.md](docs/stream.md) for
the full write-up, a worked numeric example, and how cancellation freezes
a stream's accrued amount.

### Ledger numbers vs. wall-clock time

Schedules are expressed in **ledger numbers**, not timestamps. Stellar
closes a new ledger roughly every 5 seconds, so as a rough guide:

| Duration | Approximate ledger count |
|---|---|
| 1 minute | ~12 ledgers |
| 1 hour | ~720 ledgers |
| 1 day | ~17,280 ledgers |
| 30 days | ~518,400 ledgers |

**Example** — a 30-day payroll stream starting today:

```text
start_ledger = 55_000_000          # current ledger at stream creation
end_ledger   = 55_518_400          # start + ~30 days at 5 s/ledger
cliff_ledger = 55_000_000          # no cliff: equals start_ledger
```

The contract never converts these to timestamps itself; exact timing
depends on network conditions. For the fixed-point accrual math that
operates on these values, see
[docs/stream.md — The streaming formula](docs/stream.md#the-streaming-formula).

## Documentation

- [docs/stream.md](docs/stream.md) — the streaming contract: math,
  lifecycle, function reference, events, security notes.
- [docs/vault.md](docs/vault.md) — the vault contract: custody model, the
  security boundary, function reference, events.
- [docs/registry.md](docs/registry.md) — the registry contract: indexing
  model, stats, function reference, events.
- [docs/events.md](docs/events.md) — every event across the three contracts,
  with topics and data fields for indexers.
- [docs/cli.md](docs/cli.md) — copy-paste `stellar contract invoke` commands
  for creating, withdrawing, cancelling and administering streams.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for local dev setup, how to run
and extend the test suite, an explanation of the streaming math with a
worked example, the vault's security boundary, and how to add a new
stream type.

## Questions and feedback

Different kinds of feedback go to different places:

| What you have | Where to send it |
|---|---|
| **Setup or usage question** (can't build, CLI errors, how does X work) | [GitHub Discussions](https://github.com/Stellar-Hive/stellar-stream-hive-contract/discussions) |
| **Confirmed documentation bug** (wrong command, broken link, missing step) | [Open a GitHub issue](https://github.com/Stellar-Hive/stellar-stream-hive-contract/issues/new) |
| **Suspected security vulnerability** (fund-at-risk, auth bypass, etc.) | **Do not open a public issue.** Use GitHub's private reporting: **Security → Report a vulnerability** on this repository. See [SECURITY.md](SECURITY.md) for scope and response-time expectations. |

## License

[MIT](LICENSE)

## Handsoff notes

<!-- handsoff-issue-45 -->
- #45: Test: a one-ledger stream accrues the full amount at `start + 1`

<!-- handsoff-issue-46 -->
- #46: Test: withdrawing exactly the withdrawable amount succeeds, +1 fails

<!-- handsoff-issue-47 -->
- #47: Test: several partial withdrawals add up to exactly `total_amount`

<!-- handsoff-issue-48 -->
- #48: Test: unknown sender/recipient addresses return empty lists and zero counts

<!-- handsoff-issue-28 -->
- #28: Test: every read function returns `StreamNotFound` for an unknown id

<!-- handsoff-issue-4 -->
- #4: Assert the exact error in `test_cancel_rejected_for_non_sender`

<!-- handsoff-issue-5 -->
- #5: Assert the exact error in `test_cancel_rejected_after_completion`

<!-- handsoff-issue-189 -->
- #189: Test: `create_stream` with the same sender and recipient
