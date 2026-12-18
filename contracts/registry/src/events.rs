//! Typed contract events, defined with `#[contractevent]` rather than
//! published as untyped tuples.
//!
//! # Wire layout
//!
//! Both events use `data_format = "single-value"`. For each event the
//! macro publishes:
//!
//! - **Topics**: a tuple of `(Symbol, <topic fields>...)`. The first topic is
//!   the struct name as a `Symbol`, so `Register` publishes `"Register"` and
//!   `Update` publishes `"Update"`. Each `#[topic]` field follows in
//!   declaration order.
//! - **Data**: exactly one `ScVal`, the non-topic field. It is not wrapped in
//!   a tuple, vec or map.
//!
//! Field types at the XDR boundary (`soroban_sdk::xdr::ScVal`):
//!
//! | Event      | Topic 0 (`ScVal`)  | Topic 1 (`ScVal`) | Data (`ScVal`) |
//! |------------|--------------------|-------------------|----------------|
//! | `Register` | `Symbol("Register")` | `U64(stream_id)` | `I128(amount)` |
//! | `Update`   | `Symbol("Update")`   | `U64(stream_id)` | `I128(withdrawn)` |
//!
//! Changing a field type, adding or removing a `#[topic]`, or changing the
//! `data_format` changes the ABI that indexers decode.
use soroban_sdk::contractevent;

/// Emitted by `register_stream` after a stream is recorded.
///
/// - Topics: `(Symbol("Register"), u64 stream_id)`
/// - Data: `i128 amount`, as a single `ScVal::I128`
#[contractevent(data_format = "single-value")]
pub struct Register {
    #[topic]
    pub stream_id: u64,
    pub amount: i128,
}

/// Emitted by `update_stream` after a stream's record is updated.
///
/// - Topics: `(Symbol("Update"), u64 stream_id)`
/// - Data: `i128 withdrawn`, as a single `ScVal::I128`
#[contractevent(data_format = "single-value")]
pub struct Update {
    #[topic]
    pub stream_id: u64,
    pub withdrawn: i128,
}

#[cfg(test)]
mod tests {
    use crate::{RegistryContract, RegistryContractClient, StreamStatus};
    use soroban_sdk::{
        testutils::{Address as _, Events as _},
        vec, Address, Env, IntoVal, Symbol, Val, Vec,
    };

    /// The `(contract, topics, data)` triple that `env.events().all()` reports
    /// for one event, built the same way the macro encodes it.
    fn expected_event(
        env: &Env,
        contract: &Address,
        name: &str,
        stream_id: u64,
        payload: i128,
    ) -> (Address, Vec<Val>, Val) {
        let topics: Vec<Val> = vec![
            env,
            Symbol::new(env, name).into_val(env),
            stream_id.into_val(env),
        ];
        (contract.clone(), topics, payload.into_val(env))
    }

    fn setup() -> (Env, Address, RegistryContractClient<'static>) {
        let env = Env::default();
        env.mock_all_auths();
        let admin = Address::generate(&env);
        let id = env.register(RegistryContract, ());
        let client = RegistryContractClient::new(&env, &id);
        client.initialize(&admin);
        (env, id, client)
    }

    #[test]
    fn test_event_order_follows_successful_calls_with_nonsequential_ids() {
        let (env, id, client) = setup();
        let sender = Address::generate(&env);
        let recipient = Address::generate(&env);
        let token = Address::generate(&env);

        // Non-sequential IDs. `env.events().all()` reports only the most
        // recent invocation, so each successful call is checked in turn.
        client.register_stream(&42, &sender, &recipient, &token, &1000);
        assert_eq!(
            env.events().all(),
            vec![&env, expected_event(&env, &id, "Register", 42, 1000)]
        );

        client.register_stream(&7, &sender, &recipient, &token, &500);
        assert_eq!(
            env.events().all(),
            vec![&env, expected_event(&env, &id, "Register", 7, 500)]
        );

        // A rejected call is rolled back and emits nothing.
        let rejected = client.try_register_stream(&42, &sender, &recipient, &token, &1);
        assert!(rejected.is_err());
        assert_eq!(
            env.events().all(),
            Vec::<(Address, Vec<Val>, Val)>::new(&env)
        );

        client.register_stream(&19, &sender, &recipient, &token, &250);
        assert_eq!(
            env.events().all(),
            vec![&env, expected_event(&env, &id, "Register", 19, 250)]
        );

        client.update_stream(&7, &100, &StreamStatus::Active);
        assert_eq!(
            env.events().all(),
            vec![&env, expected_event(&env, &id, "Update", 7, 100)]
        );
    }

    #[test]
    fn test_update_event_carries_the_updated_stream_id() {
        let (env, id, client) = setup();
        let sender = Address::generate(&env);
        let recipient = Address::generate(&env);
        let token = Address::generate(&env);

        client.register_stream(&3, &sender, &recipient, &token, &1000);
        client.register_stream(&8, &sender, &recipient, &token, &2000);

        client.update_stream(&8, &250, &StreamStatus::Active);

        // Only the update to stream 8 is emitted, with stream 8 as the topic.
        assert_eq!(
            env.events().all(),
            vec![&env, expected_event(&env, &id, "Update", 8, 250)]
        );
    }
}
