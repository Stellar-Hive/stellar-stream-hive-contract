//! Typed contract events, defined with `#[contractevent]` rather than
//! published as untyped tuples.
//!
//! # Event shape
//!
//! | Struct     | Topics                 | Data (single value) | Emitted by        |
//! |------------|------------------------|---------------------|-------------------|
//! | `Register` | `("register", stream_id)` | `amount`         | `register_stream` |
//! | `Update`   | `("update", stream_id)`   | `withdrawn`      | `update_stream`   |
//!
//! Neither event carries the full `StreamRecord`. `Register` has no sender,
//! recipient, token or status, and `Update` has no `amount` and no status.
//! A consumer that needs the full post-update state must read the record
//! with `get_stream_record` or take the `amount` from the matching
//! `Register` event.
//!
//! # Fixture: post-update record versus its event
//!
//! Use this sequence as a local fixture when checking an indexer:
//!
//! 1. `register_stream(7, sender, recipient, token, 1_000)` emits
//!    `("register", 7)` with data `1_000`.
//! 2. `update_stream(7, 400, Active)` emits `("update", 7)` with data `400`.
//! 3. `get_stream_record(7)` returns `stream_id = 7`, `amount = 1_000`,
//!    `withdrawn = 400`, `status = Active`.
//!
//! The `Update` event only has the keys `stream_id` (topic 1) and `withdrawn`
//! (data). When comparing it with the post-update record, check that
//! `record.stream_id` matches the topic and `record.withdrawn` matches the
//! data. Do not expect `amount` in the `Update` event, because it is not
//! there. Take `amount` from the `Register` event, or from the record.
//!
//! # Matching registry events in multi-instance tests
//!
//! Topic names are not unique to one deployment. `"register"` and `"update"`
//! are emitted by every registry instance, so a test that deploys several
//! instances sees equally named events from each one. Filter by the emitting
//! contract ID first, then decode topics and data. Decoding first would
//! attribute an event to the wrong instance whenever the names match.
//!
//! ```text
//! for event in env.events().all() {
//!     if event.0 != registry_address { continue; }   // 1. emitting contract
//!     let (name, stream_id) = decode_topics(event.1); // 2. then topics
//!     match name.as_str() {
//!         "register" => /* data is amount */,
//!         "update"   => /* data is withdrawn */,
//!         _ => {}
//!     }
//! }
//! ```

use soroban_sdk::contractevent;

/// Emitted by `register_stream`. Topics: `("register", stream_id)`. Data: `amount`.
#[contractevent(data_format = "single-value")]
pub struct Register {
    #[topic]
    pub stream_id: u64,
    pub amount: i128,
}

/// Emitted by `update_stream`. Topics: `("update", stream_id)`. Data: `withdrawn`.
#[contractevent(data_format = "single-value")]
pub struct Update {
    #[topic]
    pub stream_id: u64,
    pub withdrawn: i128,
}
