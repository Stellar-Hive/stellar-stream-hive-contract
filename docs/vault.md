# Vault Contract

`contracts/vault` — crate name `stellar-stream-hive-vault`.

## Overview

The vault is the single custodian of every token ever locked into a
Stellar Stream Hive payment stream. It does not know anything about
streaming math, cliffs, or schedules — that logic lives entirely in the
[stream contract](./stream.md). The vault's job is narrow and boring on
purpose:

1. Accept deposits of a token, attributed to a `stream_id`.
2. Release part of a stream's locked balance to a recipient on withdrawal.
3. Refund part of a stream's locked balance to the original sender on
   cancellation.
4. Report balances (per-stream and per-token totals) for anyone to query.

Keeping the vault this simple is deliberate: the smaller and more
mechanical the code that actually moves money, the easier it is to audit
and the smaller the attack surface.

### Call flow

The stream contract is the only caller of the vault after setup. Each step
below shows the party that authorizes it. The stream contract does not
sign for itself: it is the invoking contract, so the vault accepts it as
`caller` once its address matches the configured `stream_contract`.

```mermaid
sequenceDiagram
    actor Sender
    actor Recipient
    participant Stream as Stream contract
    participant Vault as Vault contract

    Note over Sender,Stream: create_stream requires sender.require_auth()
    Sender->>Stream: create_stream(sender, ...)
    Stream->>Vault: deposit(from = sender, token, amount, stream_id)
    Note over Vault: from.require_auth(), tokens move from sender to vault

    Note over Recipient,Stream: withdraw requires recipient.require_auth()
    Recipient->>Stream: withdraw(recipient, stream_id, amount)
    Stream->>Vault: release(caller = stream, to = recipient, token, amount, stream_id)
    Note over Vault: caller must equal stream_contract, tokens move from vault to recipient

    Note over Sender,Stream: cancel_stream requires sender.require_auth()
    Sender->>Stream: cancel_stream(sender, stream_id)
    Stream->>Vault: refund(caller = stream, to = sender, token, amount, stream_id)
    Note over Vault: caller must equal stream_contract, tokens move from vault to sender
```

## The security boundary

**This is the most important part of the whole system.** [`release`](#release)
and [`refund`](#refund) are the only two functions that move funds *out* of
the vault. Both:

1. Require the `caller` argument to cryptographically authenticate via
   `caller.require_auth()`.
2. Reject the call with `VaultError::Unauthorized` unless `caller` equals
   the single `stream_contract` address recorded at [`initialize`](#initialize)
   (or later changed via [`set_stream_contract`](#set_stream_contract)).

```rust
caller.require_auth();
if caller != stream_contract {
    return Err(VaultError::Unauthorized);
}
```

Both checks matter independently:

- Without the `require_auth()` call, anyone could *claim* to be the stream
  contract's address as a plain argument, since arguments are just data.
- Without the identity comparison, any address that can produce a valid
  signature for itself (i.e. everyone) could call `release`/`refund`, since
  `require_auth()` on its own only proves "the caller is who they say they
  are" — not "the caller is allowed to do this."

Together, they mean the only entity on all of Stellar that can ever move
money out of the vault is the exact contract address configured as
`stream_contract`. Everyone else — including the vault's own admin — is
rejected before any token transfer happens.

`deposit` is intentionally *not* gated the same way: it only requires
`from.require_auth()`, since a deposit only ever moves the depositor's own
funds into the vault under a `stream_id` of their choosing. In the worst
case, someone deposits their own tokens against an arbitrary stream id;
that cannot be used to drain anyone else's funds, because withdrawals are
still bounded by the stream contract's own accrual math on the other side
of the `release` call, not by whatever balance happens to sit in the
vault.

## Function reference

<a id="initialize"></a>

### `initialize(env, admin: Address, stream_contract: Address)`

One-time setup. Requires `admin.require_auth()`. Fails with
`AlreadyInitialized` if called twice.

### `deposit(env, from: Address, token: Address, amount: i128, stream_id: u64)`

Pulls `amount` of `token` from `from` into the vault via the token's SEP-41
`transfer`, and credits `stream_id`'s locked balance. Requires
`from.require_auth()`. The first deposit for a `stream_id` fixes the token
it is denominated in; subsequent deposits with a different token are
rejected with `TokenMismatch`.

<a id="release"></a>

### `release(env, caller: Address, to: Address, token: Address, amount: i128, stream_id: u64)`

Moves `amount` of `token` out of `stream_id`'s locked balance to `to`. See
[Security boundary](#the-security-boundary) above. Fails with
`InsufficientBalance` if `amount` exceeds the stream's current locked
balance.

<a id="refund"></a>

### `refund(env, caller: Address, to: Address, token: Address, amount: i128, stream_id: u64)`

Identical mechanics and caller check to `release`; used when a cancelled
stream's unstreamed remainder is returned to the sender.

### `balance_of_stream(env, stream_id: u64) -> i128`

Read-only. Current locked balance attributed to a stream (0 if unknown).

### `total_locked(env, token: Address) -> i128`

Read-only. Sum of every stream's locked balance in that token.

<a id="set_stream_contract"></a>

### `set_stream_contract(env, admin: Address, new_contract: Address)`

Admin-only. Repoints the address authorized to call `release`/`refund`,
e.g. when upgrading the stream contract without redeploying (and thus
without migrating) the vault. Requires `admin.require_auth()` and that
`admin` matches the stored admin.

### `get_stream_contract(env) -> Address` / `get_admin(env) -> Address`

Read-only accessors.

## Reading Vault balances

The two balance getters, `balance_of_stream` and `total_locked`, report
what the vault *holds*. They say nothing about what a recipient may take
out. The sections below show how the numbers move, how to use them before
a smoke test, why they cannot quote a withdrawal, and what to include when
the numbers look wrong.

Every amount here is in the token's base units. The vault keeps these
invariants:

```text
balance_of_stream(id) = total_amount - withdrawn - refunded
total_locked(token)   = sum of balance_of_stream(id) over every stream funded in token
```

`withdrawn` is the sum of every `release` for the stream, and `refunded`
is the sum of every `refund` for it.

### Example: releases from two streams at the same time

This example uses toy amounts. Both streams pay in the same token, `TKA`.
A second token, `TKB`, is a control: no stream uses it, so its total stays
at 0 the whole time.

| Stream | Total amount | `start_ledger` | `end_ledger` | Cliff | Cancellable |
|---|---|---|---|---|---|
| 1 | 1,000 | 100 | 200 | none | no |
| 2 | 600 | 150 | 250 | none | yes |

Both streams are created before ledger 100. `create_stream` deposits the
full `total_amount` straight away, so the vault holds all of it before
either stream starts to accrue.

Streamed amounts use `streamed = total_amount * elapsed / total_duration`
(see [the streaming formula](./stream.md#the-streaming-formula)).

| Checkpoint | Ledger | What happens | Vault out | `balance_of_stream(1)` | `balance_of_stream(2)` | `total_locked(TKA)` | `total_locked(TKB)` |
|---|---|---|---|---|---|---|---|
| A | 100 | Both streams funded. Nothing has accrued yet. | 0 | 1,000 | 600 | 1,600 | 0 |
| B | 150 | Recipient 1 withdraws the maximum: `1,000 * 50 / 100 = 500`. Stream 2 starts now and has accrued 0. | release 500 (stream 1) | 500 | 600 | 1,100 | 0 |
| C | 200 | Stream 1 has fully accrued, but nobody withdraws from it. Stream 2 has accrued `600 * 50 / 100 = 300`, and recipient 2 withdraws 120 of that. | release 120 (stream 2) | 500 | 480 | 980 | 0 |
| D | 225 | Sender 2 cancels. Stream 2 has accrued `600 * 75 / 100 = 450`, so the refund is `600 - 450 = 150`. | refund 150 (stream 2) | 500 | 330 | 830 | 0 |
| E | 260 | Recipient 1 withdraws the last 500. Recipient 2 withdraws the frozen remainder, `450 - 120 = 330`. | release 500 (stream 1), release 330 (stream 2) | 0 | 0 | 0 | 0 |

At each checkpoint you can check the invariants by hand:

- Stream 1 at C: `1,000 - 500 - 0 = 500`.
- Stream 2 at D: `600 - 120 - 150 = 330`.
- `TKA` at D: `500 + 330 = 830`. That also equals the funded total less
  every amount out so far: `1,600 - 500 - 120 - 150 = 830`.

Look at stream 1 at checkpoint C. Its balance is 500 and the recipient
can withdraw 500. The numbers match only because the stream has fully
accrued. At checkpoint B the balance was also 500, but the recipient
could withdraw 0. A balance alone is not a withdrawal quote; the next
sections explain why.

### Before a testnet smoke test: check the Vault totals

A smoke test moves real testnet tokens through the vault. Read the vault
first, and you get a baseline. Compare it with the readings after the
test to see whether every deposit, release and refund changed the totals
by exactly the expected amount. Without a baseline, you cannot tell your
smoke stream's funds apart from funds that other streams already hold.

Every step below is read-only. `--source` can be any identity, even one
with no funds. Do not create, withdraw or cancel anything until the
checklist is done.

1. **Name the deployed instance.** Take the vault and stream contract ids
   for the network from [`DEPLOYMENTS.md`](../DEPLOYMENTS.md) (or
   `deployments/<network>.json`), and set `VAULT_ID`, `STREAM_ID` and
   `NETWORK` as in the [CLI cheat sheet](./cli.md).
2. **Check that the vault trusts that stream contract.** The result must
   equal `$STREAM_ID`. If it does not, you are looking at a different
   instance, or the stream contract was repointed.

   ```bash
   stellar contract invoke --id $VAULT_ID --source <any identity> --network $NETWORK -- \
     get_stream_contract
   ```

3. **Record the vault admin.** It must match the admin listed in
   `DEPLOYMENTS.md`.

   ```bash
   stellar contract invoke --id $VAULT_ID --source <any identity> --network $NETWORK -- \
     get_admin
   ```

4. **Name the test asset.** Write down the token contract id (`C...`) the
   smoke stream will use, for example the Stellar Asset Contract for
   testnet XLM, and set it as `TOKEN`. Note its decimals, so you can turn
   whole units into base units (1 XLM = 10,000,000 stroops).
5. **Record the baseline total for that asset.**

   ```bash
   stellar contract invoke --id $VAULT_ID --source <any identity> --network $NETWORK -- \
     total_locked --token $TOKEN
   ```

6. **Record the ledger sequence** at which you took these readings, so
   you know which state they describe.

After the smoke test, `total_locked` for the test asset should equal the
baseline plus the deposit, less every release and refund the test made.
Any other change means another stream touched the same token at the same
time, or the vault's books are wrong. The second case is a bug: report it
with the values in
[What to include in a discrepancy report](#what-to-include-in-a-vault-accounting-discrepancy-report).

### Why a Vault balance does not quote a recipient withdrawal

`balance_of_stream` is the escrow: everything still in the vault for the
stream, whether it has accrued or not. The amount a recipient can take
out is a different number, `withdrawable_amount` on the
[stream contract](./stream.md#withdrawable_amountenv-stream_id---i128):

```text
escrow    = balance_of_stream(id) = total_amount - withdrawn - refunded
claimable = withdrawable_amount(id) = streamed - withdrawn   (0 before cliff_ledger)
```

On an active stream (no refund yet), the gap between the two is the part
that has not accrued yet:

```text
escrow - claimable = total_amount - streamed
```

Worked example, with one active stream in a 7-decimal token:

| Field | Value |
|---|---|
| `total_amount` | 1,000,000,000 (100 whole units) |
| `start_ledger` | 1,000 |
| `cliff_ledger` | 1,500 |
| `end_ledger` | 4,000 |
| `withdrawn` | 123,456,789 |
| Current ledger | 2,234 |

```text
elapsed        = 2,234 - 1,000                       = 1,234
total_duration = 4,000 - 1,000                       = 3,000
streamed       = 1,000,000,000 * 1,234 / 3,000
               = 1,234,000,000,000 / 3,000           = 411,333,333   (411,333,333.33 rounded down)

escrow    = 1,000,000,000 - 123,456,789 - 0          = 876,543,211
claimable = 411,333,333 - 123,456,789                = 287,876,544
gap       = 876,543,211 - 287,876,544                = 588,666,667
          = 1,000,000,000 - 411,333,333              = 588,666,667   (not yet accrued)
```

The vault holds 876,543,211 for this stream, but the recipient can
withdraw only 287,876,544. A `withdraw` for the escrow amount fails with
`ExceedsWithdrawable` (`Error(Contract, #9)` from the stream contract).
Before the cliff the gap is larger still: at ledger 1,400 the escrow is
the full unwithdrawn balance, but the claimable amount is 0.

So quote a withdrawal from `withdrawable_amount`, read at the ledger where
the withdrawal will run. Use `balance_of_stream` only to check that the
vault really holds enough to cover it: on a healthy stream, escrow is
always greater than or equal to claimable.

### What to include in a Vault accounting discrepancy report

If a vault balance does not match what you expect, report the values
below. They are all public, so anyone can check them. Do not include
secret keys, seed phrases or any other private data.

**Identifiers**

- Network (`testnet` or `mainnet`).
- Vault contract id (`C...`).
- Stream contract id (`C...`), and the result of `get_stream_contract` on
  the vault, if the two differ.
- Token contract id (`C...`) for each affected asset, plus its decimals.
- Each affected `stream_id`.

**Observation point**

- The ledger sequence at which you read the values. Take every reading at
  the same ledger, or say which reading came from which ledger.
- Hashes of any transactions you think caused the discrepancy.

**Getter values**

| Getter | Contract | Why it helps |
|---|---|---|
| `balance_of_stream(stream_id)` | vault | The escrow for each affected stream. |
| `total_locked(token)` | vault | The per-asset total to check against the sum of stream balances. |
| `get_stream_contract()` / `get_admin()` | vault | Confirms which instance and stream contract you are looking at. |
| `get_stream(stream_id)` | stream | `total_amount`, `withdrawn`, `token`, `status` and `cancelled_at_ledger`, to rebuild the expected balance. |
| `streamed_amount(stream_id)` / `withdrawable_amount(stream_id)` | stream | The accrued and claimable amounts at the observation ledger. |

**Expected versus observed**

State the number you expected, show how you got it (for example
`total_amount - withdrawn - refunded`), and give the number you observed.
If you can, list the `deposit`, `release` and `refund` events for each
affected stream (see [Events](#events)), so a reviewer can add them up
from the stream's creation to the observation ledger.

## Events

Each event is a typed `#[contractevent]` struct (see `contracts/vault/src/events.rs`),
so it appears in the contract's interface spec rather than as an untyped
tuple. Topics are the struct name in snake_case followed by any `#[topic]`
fields; data is the remaining fields.

| Event struct | Topic | Data | Emitted when |
|---|---|---|---|
| `Deposit` | `("deposit", stream_id)` | `(from, token, amount)` | `deposit` succeeds |
| `Release` | `("release", stream_id)` | `(to, token, amount)` | `release` succeeds |
| `Refund` | `("refund", stream_id)` | `(to, token, amount)` | `refund` succeeds |
| `SetStreamContract` | `("set_stream_contract",)` | `new_contract` | `set_stream_contract` succeeds |

## Storage layout

All keys are namespaced under a `DataKey` enum:

- `Admin` — instance storage, the admin address.
- `StreamContract` — instance storage, the sole authorized caller of
  `release`/`refund`.
- `StreamBalance(stream_id)` — persistent storage, locked balance per
  stream.
- `StreamToken(stream_id)` — persistent storage, the token a stream is
  denominated in (set on first deposit, checked on every subsequent call).
- `TotalLocked(token)` — persistent storage, running total per token.

## Error reference

Every rejected call returns a `VaultError`. In CLI output it appears as the
contract error number, for example `Error(Contract, #3)` for `Unauthorized`.
The table mirrors the enum in `contracts/vault/src/error.rs`.

| Code | Name | When it is returned |
|---|---|---|
| 1 | `AlreadyInitialized` | `initialize` is called a second time |
| 2 | `NotInitialized` | a function that needs the contract set up runs before `initialize`, or the stored stream contract or admin is missing |
| 3 | `Unauthorized` | `release` or `refund` is called by an address other than the configured stream contract, or `set_stream_contract` is called by an address other than the stored admin |
| 4 | `InvalidAmount` | `deposit`, `release` or `refund` is called with an amount of zero or less |
| 5 | `InsufficientBalance` | `release` or `refund` asks for more than the stream's locked balance |
| 6 | `MathOverflow` | checked arithmetic on a stream balance or the per-token total overflows or underflows |
| 7 | `TokenMismatch` | the token passed for a `stream_id` differs from the token that stream was first funded with |
