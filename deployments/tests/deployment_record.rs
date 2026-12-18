//! Parser tests for deployment record JSON files.
//!
//! These tests live outside the Soroban contract workspace so they can use
//! serde_json without influencing the wasm32 build.  They cover three
//! properties of deployment records:
//!
//! * **Legacy compatibility** (#468) – an older record that only contains the
//!   `vault` and `stream` contracts (no `registry`) must still be parseable and
//!   the fields that are present must round-trip correctly.
//!
//! * **Field-ordering stability** (#469) – two logically equivalent records
//!   serialized with serde_json must produce the same top-level key sequence,
//!   regardless of which timestamp is used.
//!
//! * **Identifier categorization** (#470) – every contract entry must carry an
//!   `id` (a Stellar contract address, `C…`) and a `wasm_sha256` (a hex
//!   digest), and the two must never be confused.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// A single contract entry inside a deployment record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct ContractEntry {
    /// On-chain contract address (Stellar `C…` address).
    id: String,
    /// Hex-encoded SHA-256 of the optimized WASM binary that was deployed.
    wasm_sha256: String,
}

/// The full deployment record as written by `scripts/deploy.sh`.
///
/// `contracts` is a [`BTreeMap`] so that serialization always produces keys in
/// alphabetical order, which is the stability guarantee tested by #469.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct DeploymentRecord {
    network: String,
    deployed_at: String,
    admin: String,
    contracts: BTreeMap<String, ContractEntry>,
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn fixtures_dir() -> std::path::PathBuf {
    // The test binary runs from the crate root, so the fixtures directory is
    // right next to this file at compile time.
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures")
}

fn load_fixture(name: &str) -> DeploymentRecord {
    let path = fixtures_dir().join(name);
    let raw = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("could not read fixture {name}: {e}"));
    serde_json::from_str(&raw)
        .unwrap_or_else(|e| panic!("could not parse fixture {name}: {e}"))
}

// ---------------------------------------------------------------------------
// Issue #468 – legacy fixture read-only operations
// ---------------------------------------------------------------------------

/// A legacy (pre-registry) fixture that only contains `vault` and `stream`.
/// The parser must accept it, and the fields that are present must round-trip.
#[test]
fn legacy_v0_parses_and_read_only_fields_are_correct() {
    let record = load_fixture("legacy_v0.json");

    assert_eq!(record.network, "testnet");
    assert_eq!(record.deployed_at, "2026-07-01T14:00:00Z");
    assert_eq!(
        record.admin,
        "GBLEJOG7B6ONTCL4F3T7F5G5NVYVKLLEMTV2C6XVZ7BF2ML4TUQVVZHI"
    );

    // `vault` must be present in the legacy record.
    let vault = record
        .contracts
        .get("vault")
        .expect("legacy fixture must contain a vault entry");
    assert_eq!(
        vault.id,
        "CB67RYDOOIOR2YZERK77URMXDCOLDAVOFELZERDCH562OH2NMP2UNG2N"
    );
    assert_eq!(
        vault.wasm_sha256,
        "3f660d81c46d412686c2908b1f0111ae5d9d44a972964487e89b8de829533d47"
    );

    // `stream` must be present in the legacy record.
    let stream = record
        .contracts
        .get("stream")
        .expect("legacy fixture must contain a stream entry");
    assert_eq!(
        stream.id,
        "CCYM2PIMNHOJKWRV677QQNFUMNU2JKEHXTQKK6D3D7JF2UTEB5JNINYY"
    );
    assert_eq!(
        stream.wasm_sha256,
        "317e697348e4144c04aafc65d4be4da7bb6a9d3dffb270967c440cd48cd8a581"
    );

    // `registry` was absent in the legacy format; absence must not break parsing.
    assert!(
        record.contracts.get("registry").is_none(),
        "legacy fixture must NOT contain a registry entry"
    );
}

// ---------------------------------------------------------------------------
// Issue #469 – field-ordering stability across equivalent runs
// ---------------------------------------------------------------------------

/// Two logically equivalent records (same addresses, different timestamps) must
/// serialize with identical top-level key sequences.  Timestamps are explicitly
/// excluded from the comparison because they legitimately differ between runs.
#[test]
fn field_ordering_is_stable_across_equivalent_runs() {
    let legacy = load_fixture("legacy_v0.json");
    let current = load_fixture("current_v1.json");

    // Serialize both records to JSON using serde_json (which preserves struct
    // field order and sorts BTreeMap keys alphabetically).
    let legacy_value: serde_json::Value =
        serde_json::to_value(&legacy).expect("legacy serialization must not fail");
    let current_value: serde_json::Value =
        serde_json::to_value(&current).expect("current serialization must not fail");

    // Collect the top-level key names in the order they appear.
    fn key_sequence(v: &serde_json::Value) -> Vec<&str> {
        v.as_object()
            .expect("root must be a JSON object")
            .keys()
            .map(String::as_str)
            .collect()
    }

    let legacy_keys = key_sequence(&legacy_value);
    let current_keys = key_sequence(&current_value);

    // Both must start with the same four top-level keys in the same order.
    // `deployed_at` is allowed to hold any value, but its *position* must be
    // the same (index 1, between `network` and `admin`).
    assert_eq!(
        legacy_keys, current_keys,
        "top-level key order must be identical across equivalent records; \
         got legacy={legacy_keys:?} vs current={current_keys:?}"
    );

    // Within each contract entry the key order must also be stable.
    for contract_name in legacy.contracts.keys() {
        if let Some(current_entry) = current.contracts.get(contract_name) {
            let legacy_entry_value = serde_json::to_value(legacy.contracts.get(contract_name).unwrap()).unwrap();
            let current_entry_value = serde_json::to_value(current_entry).unwrap();
            assert_eq!(
                key_sequence(&legacy_entry_value),
                key_sequence(&current_entry_value),
                "contract entry key order must be identical for '{contract_name}'"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Issue #470 – identifier categorization (contracts vs transactions)
// ---------------------------------------------------------------------------

/// Every contract entry must have an `id` that starts with `C` (Stellar
/// contract address) and a `wasm_sha256` that is a 64-character lowercase hex
/// string.  These two identifiers must never be swapped.
#[test]
fn current_v1_contract_ids_are_contract_addresses_not_transaction_hashes() {
    let record = load_fixture("current_v1.json");

    // All three contracts must be present in the current fixture.
    for name in &["vault", "stream", "registry"] {
        let entry = record
            .contracts
            .get(*name)
            .unwrap_or_else(|| panic!("current_v1 must contain a '{name}' entry"));

        // Contract IDs are Stellar contract addresses: they start with 'C' and
        // are 56 characters long (base32-encoded).
        assert!(
            entry.id.starts_with('C'),
            "'{name}' id '{}' must be a contract address (starts with 'C'), not a transaction hash",
            entry.id
        );
        assert_eq!(
            entry.id.len(),
            56,
            "'{name}' id '{}' must be 56 characters (Stellar contract address), not a transaction hash",
            entry.id
        );

        // WASM sha256 hashes are 64-character lowercase hexadecimal strings.
        assert_eq!(
            entry.wasm_sha256.len(),
            64,
            "'{name}' wasm_sha256 '{}' must be 64 hex characters",
            entry.wasm_sha256
        );
        assert!(
            entry.wasm_sha256.chars().all(|c| c.is_ascii_hexdigit()),
            "'{name}' wasm_sha256 '{}' must contain only hex digits",
            entry.wasm_sha256
        );

        // The id must NOT look like a transaction hash (lowercase hex 64-char).
        // A contract address is base32 and contains uppercase letters A-Z and
        // digits 2-7 — it is never all lowercase hex.
        assert!(
            !entry.id.chars().all(|c| c.is_ascii_hexdigit()),
            "'{name}' id '{}' looks like a hex hash, not a contract address",
            entry.id
        );
    }
}

/// The `admin` field holds a Stellar *account* address (`G…`, 56 chars),
/// which is distinct from both the contract addresses (`C…`) and transaction
/// hashes (lowercase hex, 64 chars).
#[test]
fn current_v1_admin_is_account_address_not_contract_or_transaction() {
    let record = load_fixture("current_v1.json");
    assert!(
        record.admin.starts_with('G'),
        "admin '{}' must be a Stellar account address (starts with 'G')",
        record.admin
    );
    assert_eq!(
        record.admin.len(),
        56,
        "admin '{}' must be 56 characters",
        record.admin
    );
}
