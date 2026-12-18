//! End-to-end wiring test: registers the *real* Stream and Vault contracts
//! and drives them through their public interfaces.
//!
//! The unit tests in `src/test.rs` use a mock vault, so the real call chain
//! (Stream -> `vault_client` -> Vault -> token) is never exercised there. A
//! mismatch in argument order or in the authorized caller between the two
//! crates would pass the unit tests but fail here.

#![cfg(test)]

use soroban_sdk::{
    testutils::{Address as _, Ledger as _},
    token, Address, Env,
};
use stellar_stream_hive_stream::{StreamContract, StreamContractClient};
use stellar_stream_hive_vault::{VaultContract, VaultContractClient};

const START: u32 = 1_000;
const END: u32 = 2_000;
const AMOUNT: i128 = 1_000_000;
const FUNDING: i128 = AMOUNT * 10;

struct Wiring {
    env: Env,
    stream: StreamContractClient<'static>,
    stream_id_addr: Address,
    vault: VaultContractClient<'static>,
    vault_id_addr: Address,
    token_address: Address,
    token: token::Client<'static>,
    sender: Address,
    recipient: Address,
}

/// Registers the real vault and stream, then links them in both directions:
/// the vault only accepts `release`/`refund` from the stream contract, and
/// the stream only moves funds through the vault it was initialized with.
fn setup() -> Wiring {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_sequence_number(0);

    let admin = Address::generate(&env);
    let sender = Address::generate(&env);
    let recipient = Address::generate(&env);
    let token_admin = Address::generate(&env);

    let sac = env.register_stellar_asset_contract_v2(token_admin);
    let token_address = sac.address();
    token::StellarAssetClient::new(&env, &token_address).mint(&sender, &FUNDING);
    let token = token::Client::new(&env, &token_address);

    let stream_id_addr = env.register(StreamContract, ());
    let stream = StreamContractClient::new(&env, &stream_id_addr);

    let vault_id_addr = env.register(VaultContract, ());
    let vault = VaultContractClient::new(&env, &vault_id_addr);

    vault.initialize(&admin, &stream_id_addr);
    stream.initialize(&admin, &vault_id_addr);

    Wiring {
        env,
        stream,
        stream_id_addr,
        vault,
        vault_id_addr,
        token_address,
        token,
        sender,
        recipient,
    }
}

fn set_ledger(w: &Wiring, seq: u32) {
    w.env.ledger().set_sequence_number(seq);
}

fn create_stream(w: &Wiring) -> u64 {
    w.stream.create_stream(
        &w.sender,
        &w.recipient,
        &w.token_address,
        &AMOUNT,
        &START,
        &END,
        &START,
        &true,
    )
}

#[test]
fn test_wiring_points_each_contract_at_the_other() {
    let w = setup();
    assert_eq!(w.stream.get_vault(), w.vault_id_addr);
    assert_eq!(w.vault.get_stream_contract(), w.stream_id_addr);
}

#[test]
fn test_create_withdraw_and_cancel_move_real_tokens() {
    let w = setup();

    // Create: funds leave the sender and land in the real vault.
    set_ledger(&w, 0);
    let id = create_stream(&w);
    assert_eq!(w.token.balance(&w.sender), FUNDING - AMOUNT);
    assert_eq!(w.token.balance(&w.vault_id_addr), AMOUNT);
    assert_eq!(w.vault.balance_of_stream(&id), AMOUNT);
    assert_eq!(w.vault.total_locked(&w.token_address), AMOUNT);

    // Partial withdrawal at ledger 1250 (25% streamed).
    set_ledger(&w, 1_250);
    w.stream.withdraw(&w.recipient, &id, &100_000);
    assert_eq!(w.token.balance(&w.recipient), 100_000);
    assert_eq!(w.token.balance(&w.vault_id_addr), AMOUNT - 100_000);
    assert_eq!(w.vault.balance_of_stream(&id), AMOUNT - 100_000);
    assert_eq!(w.vault.total_locked(&w.token_address), AMOUNT - 100_000);

    // Cancel at ledger 1750 (75% streamed). The sender gets the unstreamed
    // 25%; the recipient keeps the streamed 75% and can still withdraw it.
    set_ledger(&w, 1_750);
    w.stream.cancel_stream(&w.sender, &id);
    assert_eq!(w.token.balance(&w.sender), FUNDING - AMOUNT + AMOUNT / 4);
    assert_eq!(w.stream.withdrawable_amount(&id), 750_000 - 100_000);

    let paid = w.stream.withdraw_max(&w.recipient, &id);
    assert_eq!(paid, 650_000);
    assert_eq!(w.token.balance(&w.recipient), 750_000);

    // Nothing is left in the vault, and its books agree with its balance.
    assert_eq!(w.token.balance(&w.vault_id_addr), 0);
    assert_eq!(w.vault.balance_of_stream(&id), 0);
    assert_eq!(w.vault.total_locked(&w.token_address), 0);
}

#[test]
fn test_full_withdrawal_after_end_drains_the_vault() {
    let w = setup();
    set_ledger(&w, 0);
    let id = create_stream(&w);

    set_ledger(&w, END);
    w.stream.withdraw_max(&w.recipient, &id);

    assert_eq!(w.token.balance(&w.recipient), AMOUNT);
    assert_eq!(w.token.balance(&w.vault_id_addr), 0);
    assert_eq!(w.vault.total_locked(&w.token_address), 0);
}

#[test]
fn test_vault_rejects_payouts_from_anyone_but_the_stream_contract() {
    let w = setup();
    set_ledger(&w, 0);
    let id = create_stream(&w);
    set_ledger(&w, END);

    // The sender is authenticated, but is not the configured stream contract,
    // so the real vault must refuse to release funds on its own.
    let attempt = w
        .vault
        .try_release(&w.sender, &w.sender, &w.token_address, &AMOUNT, &id);
    assert!(attempt.is_err());
    assert_eq!(w.token.balance(&w.vault_id_addr), AMOUNT);
    assert_eq!(w.vault.balance_of_stream(&id), AMOUNT);
}

// -------------------------------------------------------------------------
// Issue #380 — Compare MockVault behavior with the real Vault for normal refunds
// -------------------------------------------------------------------------

/// A minimal stand-in vault, mirroring the mock in `src/test.rs`, so we can
/// run the same cancellation scenario through it here without a dependency on
/// the test-only module.
mod mock_vault_int {
    use soroban_sdk::{contract, contractimpl, contracttype, token, Address, Env};

    #[contracttype]
    enum Key {
        Balance(u64),
    }

    #[contract]
    pub struct MockVaultInt;

    #[contractimpl]
    impl MockVaultInt {
        pub fn deposit(env: Env, from: Address, token: Address, amount: i128, stream_id: u64) {
            from.require_auth();
            token::Client::new(&env, &token).transfer(
                &from,
                &env.current_contract_address(),
                &amount,
            );
            let key = Key::Balance(stream_id);
            let bal: i128 = env.storage().persistent().get(&key).unwrap_or(0);
            env.storage().persistent().set(&key, &(bal + amount));
        }

        fn pay(
            env: &Env,
            caller: &Address,
            to: &Address,
            token: &Address,
            amount: i128,
            stream_id: u64,
        ) {
            caller.require_auth();
            let key = Key::Balance(stream_id);
            let bal: i128 = env.storage().persistent().get(&key).unwrap_or(0);
            env.storage().persistent().set(&key, &(bal - amount));
            token::Client::new(env, token).transfer(&env.current_contract_address(), to, &amount);
        }

        pub fn release(
            env: Env,
            caller: Address,
            to: Address,
            token: Address,
            amount: i128,
            stream_id: u64,
        ) {
            Self::pay(&env, &caller, &to, &token, amount, stream_id);
        }

        pub fn refund(
            env: Env,
            caller: Address,
            to: Address,
            token: Address,
            amount: i128,
            stream_id: u64,
        ) {
            Self::pay(&env, &caller, &to, &token, amount, stream_id);
        }

        pub fn balance_of_stream(env: Env, stream_id: u64) -> i128 {
            env.storage()
                .persistent()
                .get(&Key::Balance(stream_id))
                .unwrap_or(0)
        }
    }
}

use mock_vault_int::MockVaultIntClient;

/// Verifies that the MockVault and the real Vault produce identical observable
/// outcomes for a standard mid-stream cancellation (normal refund path):
///
/// - The sender's token balance increases by exactly the unstreamed remainder.
/// - The vault's per-stream locked balance drops to zero (or the streamed
///   amount, if the recipient has not yet withdrawn).
/// - The vault contract's total token balance matches the per-stream balance.
/// - Both outcomes agree with each other.
#[test]
fn test_mock_vault_and_real_vault_refund_results_agree() {
    // ── Real-vault scenario ──────────────────────────────────────────────────
    let real = setup();
    let initial_sender_balance = real.token.balance(&real.sender);

    real.env.ledger().set_sequence_number(0);
    let real_id = real.stream.create_stream(
        &real.sender,
        &real.recipient,
        &real.token_address,
        &AMOUNT,
        &START,
        &END,
        &START,
        &true,
    );

    set_ledger(&real, START + (END - START) / 2);
    real.stream.cancel_stream(&real.sender, &real_id);

    // At the midpoint exactly half has streamed; the sender gets the other half.
    let expected_refund = AMOUNT - AMOUNT / 2; // == AMOUNT / 2 for even division
    let real_sender_balance = real.token.balance(&real.sender);
    let real_vault_stream_balance = real.vault.balance_of_stream(&real_id);
    let real_vault_token_balance = real.token.balance(&real.vault_id_addr);

    assert_eq!(
        real_sender_balance,
        initial_sender_balance - AMOUNT + expected_refund,
        "real vault: sender must receive the unstreamed remainder"
    );
    // The streamed-but-not-withdrawn amount (AMOUNT/2) remains locked for the recipient.
    assert_eq!(
        real_vault_stream_balance,
        AMOUNT / 2,
        "real vault: per-stream balance must equal the frozen streamed amount"
    );
    assert_eq!(
        real_vault_token_balance,
        AMOUNT / 2,
        "real vault: total token balance must match the per-stream balance"
    );

    // ── Mock-vault scenario ──────────────────────────────────────────────────
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_sequence_number(0);

    let admin = soroban_sdk::Address::generate(&env);
    let sender = soroban_sdk::Address::generate(&env);
    let recipient = soroban_sdk::Address::generate(&env);
    let token_admin = soroban_sdk::Address::generate(&env);

    let sac = env.register_stellar_asset_contract_v2(token_admin);
    let mock_token_address = sac.address();
    token::StellarAssetClient::new(&env, &mock_token_address).mint(&sender, &FUNDING);
    let mock_token = token::Client::new(&env, &mock_token_address);

    let mock_stream_addr = env.register(stellar_stream_hive_stream::StreamContract, ());
    let mock_stream = stellar_stream_hive_stream::StreamContractClient::new(&env, &mock_stream_addr);
    let mock_vault_addr = env.register(mock_vault_int::MockVaultInt, ());
    let mock_vault_client = MockVaultIntClient::new(&env, &mock_vault_addr);

    mock_stream.initialize(&admin, &mock_vault_addr);

    let mock_initial_sender_balance = mock_token.balance(&sender);

    env.ledger().set_sequence_number(0);
    let mock_id = mock_stream.create_stream(
        &sender,
        &recipient,
        &mock_token_address,
        &AMOUNT,
        &START,
        &END,
        &START,
        &true,
    );

    env.ledger().set_sequence_number(START + (END - START) / 2);
    mock_stream.cancel_stream(&sender, &mock_id);

    let mock_sender_balance = mock_token.balance(&sender);
    let mock_vault_stream_balance = mock_vault_client.balance_of_stream(&mock_id);
    let mock_vault_token_balance = mock_token.balance(&mock_vault_addr);

    assert_eq!(
        mock_sender_balance,
        mock_initial_sender_balance - AMOUNT + expected_refund,
        "mock vault: sender must receive the unstreamed remainder"
    );
    assert_eq!(
        mock_vault_stream_balance,
        AMOUNT / 2,
        "mock vault: per-stream balance must equal the frozen streamed amount"
    );
    assert_eq!(
        mock_vault_token_balance,
        AMOUNT / 2,
        "mock vault: total token balance must match the per-stream balance"
    );

    // ── Parity assertion ─────────────────────────────────────────────────────
    // The delta from the initial sender balance must be identical.
    let real_delta = real_sender_balance - (initial_sender_balance - AMOUNT);
    let mock_delta = mock_sender_balance - (mock_initial_sender_balance - AMOUNT);
    assert_eq!(
        real_delta, mock_delta,
        "real and mock vaults must produce the same sender refund delta"
    );

    // Per-stream vault balances must agree (both hold the frozen streamed amount).
    assert_eq!(
        real_vault_stream_balance, mock_vault_stream_balance,
        "real and mock vaults must hold the same per-stream balance after cancel"
    );

    // Total vault token balances must agree.
    assert_eq!(
        real_vault_token_balance, mock_vault_token_balance,
        "real and mock vaults must have the same total token balance after cancel"
    );
}
