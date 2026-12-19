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

/// #376 - the token address Stream and Vault each believe backs a stream
/// must stay identical at creation and after the first withdrawal.
///
/// The vault exposes no direct "token for stream N" getter: its public
/// interface (`contracts/vault/src/lib.rs`) only has `balance_of_stream`
/// and `total_locked`, and the per-stream token is tracked exclusively in
/// private storage (`storage::get_stream_token`, never re-exported). So the
/// vault side of this check is expressed through `total_locked`, which is
/// keyed by token address and can only be positive for the token the vault
/// actually attributes this deposit to -- if the vault's deposit/release
/// path ever looked up or constructed a different address internally, this
/// would show up as `total_locked(&w.token_address)` reading too low (or
/// zero) while some other address's `total_locked` picked up the
/// difference.
#[test]
fn test_stream_and_vault_agree_on_token_address_through_lifecycle() {
    let w = setup();
    let other_token = Address::generate(&w.env);

    set_ledger(&w, 0);
    let id = create_stream(&w);

    // At creation.
    assert_eq!(w.stream.get_stream(&id).unwrap().token, w.token_address);
    assert_eq!(w.vault.total_locked(&w.token_address), AMOUNT);
    assert_eq!(w.vault.total_locked(&other_token), 0);

    // After the first withdrawal, the token identity on both sides must be
    // exactly as stable as it was at creation.
    set_ledger(&w, 1_500);
    w.stream.withdraw(&w.recipient, &id, &300_000);

    assert_eq!(w.stream.get_stream(&id).unwrap().token, w.token_address);
    assert_eq!(w.vault.total_locked(&w.token_address), AMOUNT - 300_000);
    assert_eq!(w.vault.total_locked(&other_token), 0);
}

/// #377 - a direct parity check between the Stream contract's own view of
/// an isolated stream's deposit/paid/remaining amounts and the Vault's own
/// view, at fixed ledger checkpoints.
///
/// The vault has no cumulative "paid" counter of its own; its equivalent is
/// derived the same way an external observer would have to: the deposit it
/// started with minus what it currently still holds.
#[test]
fn test_vault_and_stream_escrow_accounting_agree_at_fixed_ledger_checkpoints() {
    let w = setup();
    set_ledger(&w, 0);
    let id = create_stream(&w);

    // Checkpoint 1: creation. deposit = AMOUNT, paid = 0, remaining = AMOUNT
    // on both sides.
    let s1 = w.stream.get_stream(&id).unwrap();
    assert_eq!(s1.total_amount, AMOUNT);
    assert_eq!(s1.withdrawn, 0);
    assert_eq!(w.vault.balance_of_stream(&id), AMOUNT);
    assert_eq!(s1.total_amount - s1.withdrawn, w.vault.balance_of_stream(&id));

    // Checkpoint 2: ledger 1_500 (50% elapsed -> 500_000 streamed). Withdraw
    // 300_000 of the 500_000 that has accrued.
    set_ledger(&w, 1_500);
    w.stream.withdraw(&w.recipient, &id, &300_000);
    let s2 = w.stream.get_stream(&id).unwrap();
    assert_eq!(s2.withdrawn, 300_000);
    let stream_remaining_2 = s2.total_amount - s2.withdrawn;
    let vault_remaining_2 = w.vault.balance_of_stream(&id);
    assert_eq!(stream_remaining_2, vault_remaining_2);
    assert_eq!(vault_remaining_2, AMOUNT - 300_000);
    let vault_paid_2 = AMOUNT - vault_remaining_2;
    assert_eq!(vault_paid_2, s2.withdrawn);

    // Checkpoint 3: ledger 1_900 (90% elapsed -> 900_000 streamed). Withdraw
    // the remaining 600_000 that has accrued since checkpoint 2.
    set_ledger(&w, 1_900);
    w.stream.withdraw(&w.recipient, &id, &600_000);
    let s3 = w.stream.get_stream(&id).unwrap();
    assert_eq!(s3.withdrawn, 900_000);
    let stream_remaining_3 = s3.total_amount - s3.withdrawn;
    let vault_remaining_3 = w.vault.balance_of_stream(&id);
    assert_eq!(stream_remaining_3, vault_remaining_3);
    assert_eq!(vault_remaining_3, 100_000);
    let vault_paid_3 = AMOUNT - vault_remaining_3;
    assert_eq!(vault_paid_3, s3.withdrawn);
}

/// A minimal stand-in for a token with zero fractional sub-units, used only
/// by #378. `register_stellar_asset_contract_v2` (used by `setup()` above)
/// always produces an asset fixed at 7 decimals by Stellar protocol
/// convention and takes no decimals parameter, so it cannot represent this
/// case. This mirrors the same "minimal test-local contract" convention
/// already used by `mock_vault` in `src/test.rs`: it implements just the
/// handful of functions the real call chain (Vault's `deposit`/`release`/
/// `refund`, via `token::Client`) actually invokes, with no access control
/// beyond what `env.mock_all_auths()` already provides for every test in
/// this crate.
mod zero_decimal_token {
    use soroban_sdk::{contract, contractimpl, contracttype, Address, Env};

    #[contracttype]
    enum Key {
        Balance(Address),
    }

    #[contract]
    pub struct ZeroDecimalToken;

    #[contractimpl]
    impl ZeroDecimalToken {
        pub fn mint(env: Env, to: Address, amount: i128) {
            let key = Key::Balance(to);
            let bal: i128 = env.storage().persistent().get(&key).unwrap_or(0);
            env.storage().persistent().set(&key, &(bal + amount));
        }

        pub fn transfer(env: Env, from: Address, to: Address, amount: i128) {
            from.require_auth();
            let from_key = Key::Balance(from);
            let from_bal: i128 = env.storage().persistent().get(&from_key).unwrap_or(0);
            env.storage().persistent().set(&from_key, &(from_bal - amount));
            let to_key = Key::Balance(to);
            let to_bal: i128 = env.storage().persistent().get(&to_key).unwrap_or(0);
            env.storage().persistent().set(&to_key, &(to_bal + amount));
        }

        pub fn balance(env: Env, id: Address) -> i128 {
            env.storage()
                .persistent()
                .get(&Key::Balance(id))
                .unwrap_or(0)
        }

        /// Standard token-interface accessor, fixed at zero: this fixture
        /// represents an asset with no fractional sub-units, which is the
        /// case #378 exercises. Nothing in the Vault or Stream contracts
        /// reads `decimals` at all (confirmed: no reference to it anywhere
        /// under `contracts/vault` or `contracts/stream`), so this only
        /// documents intent -- it doesn't change any accounting path.
        pub fn decimals(_env: Env) -> u32 {
            0
        }
    }
}

/// #378 - depositing through a token fixture with zero decimals must land
/// the exact same integer in the vault's escrow and in the stream's own
/// deposit record, with no silent scaling anywhere in the path.
#[test]
fn test_zero_decimal_token_deposit_amount_reaches_escrow_and_stream_record() {
    use zero_decimal_token::{ZeroDecimalToken, ZeroDecimalTokenClient};

    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_sequence_number(0);

    let admin = Address::generate(&env);
    let sender = Address::generate(&env);
    let recipient = Address::generate(&env);

    let token_id = env.register(ZeroDecimalToken, ());
    let token_client = ZeroDecimalTokenClient::new(&env, &token_id);
    assert_eq!(token_client.decimals(), 0);

    const ZERO_DECIMAL_FUNDING: i128 = 42;
    token_client.mint(&sender, &ZERO_DECIMAL_FUNDING);

    let stream_id_addr = env.register(StreamContract, ());
    let stream = StreamContractClient::new(&env, &stream_id_addr);
    let vault_id_addr = env.register(VaultContract, ());
    let vault = VaultContractClient::new(&env, &vault_id_addr);

    vault.initialize(&admin, &stream_id_addr);
    stream.initialize(&admin, &vault_id_addr);

    let id = stream.create_stream(
        &sender,
        &recipient,
        &token_id,
        &ZERO_DECIMAL_FUNDING,
        &START,
        &END,
        &START,
        &true,
    );

    assert_eq!(token_client.balance(&sender), 0);
    assert_eq!(token_client.balance(&vault_id_addr), ZERO_DECIMAL_FUNDING);
    assert_eq!(vault.balance_of_stream(&id), ZERO_DECIMAL_FUNDING);
    assert_eq!(vault.total_locked(&token_id), ZERO_DECIMAL_FUNDING);
    assert_eq!(
        stream.get_stream(&id).unwrap().total_amount,
        ZERO_DECIMAL_FUNDING
    );
}

/// #379 - advancing and claiming one token's stream must not change any
/// total recorded for a different token's concurrent stream, in either
/// direction.
#[test]
fn test_claiming_one_token_stream_does_not_affect_the_other_tokens_totals() {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().set_sequence_number(0);

    let admin = Address::generate(&env);
    let sender = Address::generate(&env);
    let recipient = Address::generate(&env);
    let token_admin_a = Address::generate(&env);
    let token_admin_b = Address::generate(&env);

    let sac_a = env.register_stellar_asset_contract_v2(token_admin_a);
    let token_a = sac_a.address();
    token::StellarAssetClient::new(&env, &token_a).mint(&sender, &FUNDING);
    let client_a = token::Client::new(&env, &token_a);

    let sac_b = env.register_stellar_asset_contract_v2(token_admin_b);
    let token_b = sac_b.address();
    token::StellarAssetClient::new(&env, &token_b).mint(&sender, &FUNDING);
    let client_b = token::Client::new(&env, &token_b);

    let stream_id_addr = env.register(StreamContract, ());
    let stream = StreamContractClient::new(&env, &stream_id_addr);
    let vault_id_addr = env.register(VaultContract, ());
    let vault = VaultContractClient::new(&env, &vault_id_addr);
    vault.initialize(&admin, &stream_id_addr);
    stream.initialize(&admin, &vault_id_addr);

    let id_a = stream.create_stream(
        &sender, &recipient, &token_a, &AMOUNT, &START, &END, &START, &true,
    );
    let id_b = stream.create_stream(
        &sender, &recipient, &token_b, &AMOUNT, &START, &END, &START, &true,
    );

    // Advance to 50% and claim only stream A.
    env.ledger().set_sequence_number(1_500);
    stream.withdraw(&recipient, &id_a, &500_000);

    // Token B's stream must be completely untouched by A's claim.
    assert_eq!(vault.balance_of_stream(&id_b), AMOUNT);
    assert_eq!(vault.total_locked(&token_b), AMOUNT);
    assert_eq!(client_b.balance(&recipient), 0);
    assert_eq!(stream.get_stream(&id_b).unwrap().withdrawn, 0);

    // Token A's own totals reflect exactly its own claim, nothing more.
    assert_eq!(vault.balance_of_stream(&id_a), AMOUNT - 500_000);
    assert_eq!(vault.total_locked(&token_a), AMOUNT - 500_000);
    assert_eq!(client_a.balance(&recipient), 500_000);

    // Now claim B and confirm A stays untouched by B's claim too.
    stream.withdraw(&recipient, &id_b, &500_000);
    assert_eq!(vault.balance_of_stream(&id_a), AMOUNT - 500_000);
    assert_eq!(vault.total_locked(&token_a), AMOUNT - 500_000);
    assert_eq!(client_a.balance(&recipient), 500_000);
    assert_eq!(vault.balance_of_stream(&id_b), AMOUNT - 500_000);
    assert_eq!(vault.total_locked(&token_b), AMOUNT - 500_000);
    assert_eq!(client_b.balance(&recipient), 500_000);
}
