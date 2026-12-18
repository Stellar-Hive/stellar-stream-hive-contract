# Registry Contract

`contracts/registry` — crate name `stellar-stream-hive-registry`.

## Overview

The registry is an on-chain index of every stream created across the
protocol, plus running aggregate statistics. It exists so that
dashboards, block explorers, and other contracts can answer questions like
"how many streams exist," "how much value is actively streaming," or "give
me every active stream id" without enumerating the stream contract's
per-address indexes one sender/recipient at a time.

The registry **does not custody funds** and is **not in the trust path**
for any transfer. It is a read model, not a source of truth — the stream
contract's own storage remains authoritative for any given stream's real
state.

## Data model

```rust
pub struct RegistryStats {
    pub total_streams: u64,
    pub active_streams: u64,
    pub total_streamed: i128,
    pub total_withdrawn: i128,
}
```

- `total_streams` / `active_streams` — simple counters, incremented on
  `register_stream` and adjusted on every `update_stream` status
  transition into/out of `Active`.
- `total_streamed` — a **lifetime, cumulative** sum of every stream's
  `amount` at registration time. This is a "total value ever committed to
  streaming" metric, not a live balance — it only ever goes up.
- `total_withdrawn` — cumulative sum of withdrawn amounts, updated by the
  delta (`new_withdrawn - old_withdrawn`) each time `update_stream` is
  called, since `update_stream` reports an absolute withdrawn total rather
  than an incremental amount.

Internally, each stream is also kept as a `StreamRecord` (sender,
recipient, token, amount, withdrawn, status) so `get_stream_record` and
`get_active_streams` can be served directly from the registry's own
storage.

## Function reference

### `initialize(env, admin)`

One-time setup, requires `admin.require_auth()`. Initializes `RegistryStats`
to all zeros.

### `register_stream(env, stream_id, sender, recipient, token, amount)`

Records a newly created stream. New streams are recorded with status
`Active` by convention (this contract has no visibility into a stream's
`start_ledger`/`cliff_ledger`, since those aren't part of this function's
signature — `update_stream` can correct the status later, e.g. back to
`Pending` if that distinction matters to a given deployment). Fails with
`AlreadyRegistered` if `stream_id` was already registered.

### `update_stream(env, stream_id, withdrawn, status)`

Updates a stream's withdrawn amount and status, adjusting
`active_streams` and `total_withdrawn` accordingly. Fails with
`StreamNotFound` if the id was never registered.

### `get_all_streams(env) -> Vec<u64>`

Every registered stream id, in registration order. Reads one ledger entry
per stream, so on a large registry prefer the paged accessors below.

### `stream_count(env) -> u32`

Number of streams ever registered.

### `get_streams_page(env, offset, limit) -> Vec<u64>`

A registration-ordered page of ids. `limit` is capped at `MAX_PAGE_SIZE`
(50); an `offset` past the end returns an empty vec.

### `get_stats(env) -> RegistryStats`

The current aggregate snapshot.

### `get_active_streams(env) -> Vec<u64>`

Ids of every stream whose last-known status is `Active`. Like
`get_all_streams`, it reads one ledger entry per registered stream, so on a
large registry prefer the paged accessors above.

### `get_stream_record(env, stream_id) -> StreamRecord`

Read-only accessor for a single stream's registry-side summary.

## Events

| Topic | Payload | Emitted when |
|---|---|---|
| `("register", stream_id)` | `amount` | `register_stream` succeeds |
| `("update", stream_id)` | `withdrawn` | `update_stream` succeeds |

### Example: post-update record versus its event

Fixture sequence for an event consumer:

1. `register_stream(7, sender, recipient, token, 1_000)` emits
   `("register", 7)` with data `1_000`.
2. `update_stream(7, 400, Active)` emits `("update", 7)` with data `400`.
3. `get_stream_record(7)` returns `stream_id = 7`, `amount = 1_000`,
   `withdrawn = 400`, `status = Active`.

| Key in the post-update record | Present in the `Update` event? | Where it comes from |
|---|---|---|
| `stream_id` = 7 | Yes, as topic 1 | `("update", 7)` |
| `withdrawn` = 400 | Yes, as data | single-value data |
| `amount` = 1_000 | **No** | `Register` event, or the record |
| `sender`, `recipient`, `token` | No | the record only (`get_stream_record`) |
| `status` = Active | No | the record |

A consumer should check that `record.stream_id` equals the topic and
`record.withdrawn` equals the data. It should not expect `amount` in the
`Update` event.

### Paging registrations with nonconsecutive IDs

`get_streams_page(offset, limit)` takes an **offset into the registration
sequence**, not a stream ID. The two differ whenever stream IDs are not
consecutive, which is the normal case: `register_stream` takes the
`stream_id` from the caller, so the registry does not assign IDs and they
need not be contiguous.

Fixed registration sequence (in call order): `42, 7, 19, 3, 88`. Pages of
`limit = 2`:

| Call | Returns | Notes |
|---|---|---|
| `get_streams_page(0, 2)` | `[42, 7]` | indices 0 and 1 |
| `get_streams_page(2, 2)` | `[19, 3]` | offset 2 is index 2, which holds ID 19; ID 2 is never returned |
| `get_streams_page(4, 2)` | `[88]` | last page, shorter than `limit` |
| `get_streams_page(5, 2)` | `[]` | offset equal to `stream_count()`, so empty |

To walk the whole registry, start at `offset = 0`, add the number of
returned ids to `offset`, and stop at an empty page or when `offset >=
stream_count()`. Do not use the last returned stream ID as the next offset.
`limit` is capped at `MAX_PAGE_SIZE` (50), so asking for more returns at
most 50.

### Stored status versus the stream's effective status

The registry stores a status per stream. That status is whatever the last
`register_stream` or `update_stream` call reported. It is not recomputed
from ledgers. The stream contract's `get_status` is different: it is
recomputed at read time, so it can change without any write.

Example, for a stream with `start_ledger = 100` and `end_ledger = 200`:

1. At ledger 150, `register_stream` records the stream as `Active`. Reading
   `get_stream_record` at this point shows `status = Active`, and
   `get_stats().active_streams` counts it.
2. At ledger 250, the stream contract's `get_status` returns `Completed`,
   because `end_ledger` has passed. No transaction was needed for that.
3. Read again at ledger 250, the registry still returns `status = Active`
   and still counts the stream in `active_streams`. `get_active_streams`
   still lists it.
4. Only after someone calls `update_stream(id, withdrawn, Completed)` do
   `active_streams` and the stored status change.

So a stored `Active` record is an observation from the last write. It is
not a claim about the stream's status at the current ledger. When a
dashboard needs the live status, read it from the stream contract. Use the
registry's aggregates as a read model that can lag.

## Security notes: why write access here is intentionally open

Unlike the vault's `release`/`refund`, `register_stream` and
`update_stream` take **no caller parameter** — this matches the interface
this contract is built against. Without a caller argument, there is no
address for this contract to run `require_auth()` against to verify "only
the stream contract may call this," the way the vault verifies its caller
against a stored `stream_contract` address (see
[vault.md](./vault.md#the-security-boundary)).

This is a deliberate, documented trade-off rather than an oversight:

- The registry never moves funds. A malicious or buggy call to
  `register_stream`/`update_stream` can, at worst, corrupt the analytics
  this contract reports (an inflated `total_streams`, a fabricated stream
  id, an incorrect `active_streams` count). It cannot drain the vault,
  cannot alter a real stream's actual accrual, and cannot let anyone
  withdraw funds they aren't owed — the stream and vault contracts never
  read from the registry.
- The intended deployment calls these functions from the stream contract
  (or a trusted off-chain indexer) as part of its own `create_stream`/
  `withdraw`/`cancel_stream` flows.

**Hardening path for a future version**: add an explicit `caller: Address`
parameter to both functions (mirroring the vault's `release`/`refund`
pattern), store an `authorized_writer` address at `initialize`, and reject
any call where `caller != authorized_writer`. This was left out of v1 to
keep the function signatures matching the contract's specified interface
exactly; it is a straightforward, backwards-incompatible follow-up.

## Errors

| Code | Name | Meaning | Returned by |
|---|---|---|---|
| 1 | `AlreadyInitialized` | `initialize` called twice | `initialize` |
| 2 | `NotInitialized` | called before `initialize` | `get_admin` |
| 3 | `InvalidAmount` | amount argument was negative | `register_stream`, `update_stream` |
| 4 | `AlreadyRegistered` | `stream_id` was already registered | `register_stream` |
| 5 | `StreamNotFound` | no stream with that id is registered | `update_stream`, `get_stream_record` |
| 6 | `MathOverflow` | checked arithmetic overflowed or underflowed | `register_stream`, `update_stream` |

The codes come from `contracts/registry/src/error.rs`. Errors are returned as
Soroban contract errors, so a client sees the numeric code.

## Storage layout

- `Admin` — instance storage.
- `StreamCount` — instance storage, number of registered streams.
- `StreamIdAt(index)` — persistent storage, the id registered at that index.
  One entry per stream (rather than one growing `Vec`) keeps registration
  O(1) and well clear of the ledger-entry size limit.
- `Record(stream_id)` — persistent storage, that stream's `StreamRecord`.
- `Stats` — instance storage, the current `RegistryStats`.
