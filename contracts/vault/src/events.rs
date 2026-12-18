//! Typed contract events, defined with `#[contractevent]` so they are
//! included in the contract's interface specification (and so tooling /
//! generated clients can decode them) rather than published as untyped
//! tuples via the deprecated `Events::publish`.
use soroban_sdk::{contractevent, Address};

#[contractevent(data_format = "vec")]
pub struct Deposit {
    #[topic]
    pub stream_id: u64,
    pub from: Address,
    pub token: Address,
    pub amount: i128,
}

#[contractevent(data_format = "vec")]
pub struct Release {
    #[topic]
    pub stream_id: u64,
    pub to: Address,
    pub token: Address,
    pub amount: i128,
}

#[contractevent(data_format = "vec")]
pub struct Refund {
    #[topic]
    pub stream_id: u64,
    pub to: Address,
    pub token: Address,
    pub amount: i128,
}

#[contractevent(data_format = "single-value")]
pub struct SetStreamContract {
    pub new_contract: Address,
}

/// Shared helpers for asserting on Vault events in tests.
///
/// Everything here is compiled only for tests (or with the `testutils`
/// feature, so other crates' integration tests can reuse it). None of it
/// touches the `#[contractevent]` definitions above, so the Soroban
/// serialized interface (topics, payload shapes, spec) is unchanged.
///
/// Serialized shapes, as produced by `#[contractevent]`:
///
/// | Event               | topics                              | data                          |
/// |---------------------|-------------------------------------|-------------------------------|
/// | `Deposit`           | `[Symbol("deposit"), stream_id]`    | `[from, token, amount]` (vec) |
/// | `Release`           | `[Symbol("release"), stream_id]`    | `[to, token, amount]` (vec)   |
/// | `Refund`            | `[Symbol("refund"), stream_id]`     | `[to, token, amount]` (vec)   |
/// | `SetStreamContract` | `[Symbol("set_stream_contract")]`   | `new_contract` (single value) |
#[cfg(any(test, feature = "testutils"))]
pub mod testutils {
    extern crate std;

    use soroban_sdk::{
        testutils::{ContractEvents, Events as _},
        xdr, Address, Env, Event, Symbol, TryFromVal, Val, Vec,
    };

    /// Topic name of [`super::Deposit`].
    pub const DEPOSIT: &str = "deposit";
    /// Topic name of [`super::Release`].
    pub const RELEASE: &str = "release";
    /// Topic name of [`super::Refund`].
    pub const REFUND: &str = "refund";
    /// Topic name of [`super::SetStreamContract`].
    pub const SET_STREAM_CONTRACT: &str = "set_stream_contract";

    /// Payload of a `Deposit`, `Release` or `Refund` event, decoded from its
    /// topics and its `vec` data.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct DecodedTransfer {
        pub name: Symbol,
        pub stream_id: u64,
        /// `from` for `Deposit`, `to` for `Release` / `Refund`.
        pub counterparty: Address,
        pub token: Address,
        pub amount: i128,
    }

    /// Events published by `contract` during the last top-level invocation.
    pub fn events_of(env: &Env, contract: &Address) -> ContractEvents {
        env.events().all().filter_by_contract(contract)
    }

    /// Asserts that `vault` published exactly `expected`, in order, during the
    /// last top-level invocation, and that each one is attributed to `vault`.
    pub fn assert_vault_events<E: Event>(env: &Env, vault: &Address, expected: &[E]) {
        let actual = events_of(env, vault);
        let mut want = std::vec::Vec::with_capacity(expected.len());
        for event in expected {
            want.push(event.to_xdr(env, vault));
        }
        assert_eq!(actual, want, "vault events do not match");
    }

    /// Asserts that `vault` published exactly one event, equal to `expected`.
    pub fn assert_single_vault_event<E: Event>(env: &Env, vault: &Address, expected: &E) {
        assert_vault_events(env, vault, core::slice::from_ref(expected));
    }

    /// Splits a raw contract event into its topics and data as host values.
    pub fn raw_parts(env: &Env, event: &xdr::ContractEvent) -> (Vec<Val>, Val) {
        let xdr::ContractEventBody::V0(body) = &event.body;
        let topics = Vec::<Val>::try_from_val(env, &body.topics).expect("event topics decode");
        let data = Val::try_from_val(env, &body.data).expect("event data decode");
        (topics, data)
    }

    /// The topic name (first topic) of a raw contract event.
    pub fn event_name(env: &Env, event: &xdr::ContractEvent) -> Symbol {
        let (topics, _) = raw_parts(env, event);
        let first = topics.get(0).expect("event has no topics");
        Symbol::try_from_val(env, &first).expect("first topic is not a Symbol")
    }

    /// Events published by `contract` during the last top-level invocation
    /// whose topic name is `name`.
    pub fn events_named(
        env: &Env,
        contract: &Address,
        name: &str,
    ) -> std::vec::Vec<xdr::ContractEvent> {
        let wanted = Symbol::new(env, name);
        events_of(env, contract)
            .events()
            .iter()
            .filter(|event| event_name(env, event) == wanted)
            .cloned()
            .collect()
    }

    /// Decodes a `Deposit`, `Release` or `Refund` event.
    pub fn decode_transfer(env: &Env, event: &xdr::ContractEvent) -> DecodedTransfer {
        let (topics, data) = raw_parts(env, event);
        assert_eq!(topics.len(), 2, "transfer events carry [name, stream_id]");
        let name = Symbol::try_from_val(env, &topics.get(0).expect("name topic"))
            .expect("first topic is not a Symbol");
        let stream_id = u64::try_from_val(env, &topics.get(1).expect("stream_id topic"))
            .expect("second topic is not a u64");
        let (counterparty, token, amount) =
            <(Address, Address, i128)>::try_from_val(env, &data).expect("transfer data");
        DecodedTransfer {
            name,
            stream_id,
            counterparty,
            token,
            amount,
        }
    }

    /// Decodes a `SetStreamContract` event into its topics and the new
    /// stream contract address carried as its single-value payload.
    pub fn decode_set_stream_contract(
        env: &Env,
        event: &xdr::ContractEvent,
    ) -> (Vec<Val>, Address) {
        let (topics, data) = raw_parts(env, event);
        let new_contract = Address::try_from_val(env, &data).expect("single Address payload");
        (topics, new_contract)
    }
}
