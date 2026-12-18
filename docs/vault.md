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

## Testing multiple assets with identical amounts

A vault can hold escrow in any number of tokens at once, each tracked under
its own `TotalLocked(token)` key. A multi-asset test is strongest when both
assets use **the same base-unit amounts**: if the totals still come out
right, the vault must be keying them by token contract ID, since the
numbers alone can no longer tell the assets apart.

The sketch below registers two Stellar Asset Contracts. Each registration
produces a distinct contract ID, which is what the vault keys on, even
though both assets use 7 decimals and receive the same amounts:

```rust
#[test]
fn test_identical_amounts_in_two_assets_stay_separate() {
    let env = Env::default();
    env.mock_all_auths();

    let admin = Address::generate(&env);
    let stream_contract = Address::generate(&env);
    let depositor = Address::generate(&env);
    let recipient = Address::generate(&env);

    // Two assets, two issuers, two distinct contract IDs.
    let asset_a = env.register_stellar_asset_contract_v2(Address::generate(&env)).address();
    let asset_b = env.register_stellar_asset_contract_v2(Address::generate(&env)).address();
    assert_ne!(asset_a, asset_b);

    let vault_id = env.register(VaultContract, ());
    let vault = VaultContractClient::new(&env, &vault_id);
    vault.initialize(&admin, &stream_contract);

    // The same base-unit amount for both: 100.0000000 at 7 decimals.
    const AMOUNT: i128 = 1_000_000_000;
    token::StellarAssetClient::new(&env, &asset_a).mint(&depositor, &AMOUNT);
    token::StellarAssetClient::new(&env, &asset_b).mint(&depositor, &AMOUNT);

    vault.deposit(&depositor, &asset_a, &AMOUNT, &1);
    vault.deposit(&depositor, &asset_b, &AMOUNT, &2);

    // Equal numbers, but each total is read from its own key.
    assert_eq!(vault.total_locked(&asset_a), AMOUNT);
    assert_eq!(vault.total_locked(&asset_b), AMOUNT);

    // Move funds out of one asset only; the other must not change.
    vault.release(&stream_contract, &recipient, &asset_a, &400_000_000, &1);

    assert_eq!(vault.total_locked(&asset_a), 600_000_000);
    assert_eq!(vault.total_locked(&asset_b), AMOUNT);
    assert_eq!(vault.balance_of_stream(&1), 600_000_000);
    assert_eq!(vault.balance_of_stream(&2), AMOUNT);

    // The vault's real token balances agree with its bookkeeping.
    assert_eq!(token::Client::new(&env, &asset_a).balance(&vault_id), 600_000_000);
    assert_eq!(token::Client::new(&env, &asset_b).balance(&vault_id), AMOUNT);
}
```

### Why each total must be checked on its own

- **Equal amounts hide mix-ups.** With identical deposits, a vault that
  summed every token into one counter, or read asset A's total from asset
  B's key, would still return `AMOUNT` for both before any release. Only
  changing one asset and checking that the other did not move proves the
  totals are separate.
- **Base units do not share a value.** `1_000_000_000` base units of one
  token and of another are unrelated quantities. Adding them, or offsetting
  a release in one against a deposit in the other, has no meaning, so
  every assertion is made per token contract ID.
- **Solvency is per asset.** The vault can only pay out a token it holds.
  Each `total_locked(token)` must match the vault's actual balance in that
  token (`token::Client::balance(&vault_id)`) on its own. A surplus in one
  asset can never cover a shortfall in another, so a check against a
  combined figure would pass even when one asset is underfunded.
- **Streams stay bound to their token.** `balance_of_stream` is reported
  in the stream's own token, fixed by its first deposit (a later deposit in
  a different token fails with `TokenMismatch`), so per-stream balances
  must also be compared against the right asset.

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
