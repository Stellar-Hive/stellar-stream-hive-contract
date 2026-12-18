#![cfg(test)]

use crate::{RegistryContract, RegistryContractClient, RegistryError, StreamStatus, MAX_PAGE_SIZE};
use soroban_sdk::{testutils::Address as _, Address, Env};

struct TestCtx {
    env: Env,
    registry: RegistryContractClient<'static>,
    admin: Address,
}

fn setup() -> TestCtx {
    let env = Env::default();
    env.mock_all_auths();
    let admin = Address::generate(&env);
    let id = env.register(RegistryContract, ());
    let registry = RegistryContractClient::new(&env, &id);
    registry.initialize(&admin);
    TestCtx {
        env,
        registry,
        admin,
    }
}

#[test]
fn test_initialize_sets_empty_stats() {
    let ctx = setup();
    let stats = ctx.registry.get_stats();
    assert_eq!(stats.total_streams, 0);
    assert_eq!(stats.active_streams, 0);
    assert_eq!(stats.total_streamed, 0);
    assert_eq!(stats.total_withdrawn, 0);
}

#[test]
fn test_initialize_twice_rejected() {
    let ctx = setup();
    let result = ctx.registry.try_initialize(&ctx.admin);
    assert_eq!(result, Err(Ok(RegistryError::AlreadyInitialized)));
}

#[test]
fn test_get_active_streams_empty_after_initialize() {
    let ctx = setup();
    let active = ctx.registry.get_active_streams();
    assert_eq!(active, soroban_sdk::Vec::<u64>::new(&ctx.env));
    assert_eq!(active.len(), 0);
    assert_eq!(ctx.registry.stream_count(), 0);
}

#[test]
fn test_register_stream_adds_to_all_streams() {
    let ctx = setup();
    let sender = Address::generate(&ctx.env);
    let recipient = Address::generate(&ctx.env);
    let token = Address::generate(&ctx.env);

    ctx.registry
        .register_stream(&1, &sender, &recipient, &token, &1000);

    let all = ctx.registry.get_all_streams();
    assert_eq!(all.len(), 1);
    assert_eq!(all.get(0).unwrap(), 1);
}

#[test]
fn test_get_all_streams_preserves_insertion_order() {
    let ctx = setup();
    let sender = Address::generate(&ctx.env);
    let recipient = Address::generate(&ctx.env);
    let token = Address::generate(&ctx.env);

    ctx.registry
        .register_stream(&5, &sender, &recipient, &token, &1000);
    ctx.registry
        .register_stream(&2, &sender, &recipient, &token, &2000);
    ctx.registry
        .register_stream(&9, &sender, &recipient, &token, &3000);

    let all = ctx.registry.get_all_streams();
    assert_eq!(all.len(), 3);
    assert_eq!(all.get(0).unwrap(), 5);
    assert_eq!(all.get(1).unwrap(), 2);
    assert_eq!(all.get(2).unwrap(), 9);
}

#[test]
fn test_register_stream_updates_stats() {
    let ctx = setup();
    let sender = Address::generate(&ctx.env);
    let recipient = Address::generate(&ctx.env);
    let token = Address::generate(&ctx.env);

    ctx.registry
        .register_stream(&1, &sender, &recipient, &token, &1000);
    ctx.registry
        .register_stream(&2, &sender, &recipient, &token, &500);

    let stats = ctx.registry.get_stats();
    assert_eq!(stats.total_streams, 2);
    assert_eq!(stats.active_streams, 2);
    assert_eq!(stats.total_streamed, 1500);
}

#[test]
fn test_register_stream_rejects_negative_amount() {
    let ctx = setup();
    let sender = Address::generate(&ctx.env);
    let recipient = Address::generate(&ctx.env);
    let token = Address::generate(&ctx.env);

    let before = ctx.registry.get_stats();

    let result = ctx
        .registry
        .try_register_stream(&1, &sender, &recipient, &token, &-1);
    assert_eq!(result, Err(Ok(RegistryError::InvalidAmount)));

    let after = ctx.registry.get_stats();
    assert_eq!(after.total_streams, before.total_streams);
    assert_eq!(after.active_streams, before.active_streams);
    assert_eq!(after.total_streamed, before.total_streamed);
    assert_eq!(after.total_withdrawn, before.total_withdrawn);
}

#[test]
fn test_register_stream_rejects_duplicate_id() {
    let ctx = setup();
    let sender = Address::generate(&ctx.env);
    let recipient = Address::generate(&ctx.env);
    let token = Address::generate(&ctx.env);

    ctx.registry
        .register_stream(&1, &sender, &recipient, &token, &1000);
    let result = ctx
        .registry
        .try_register_stream(&1, &sender, &recipient, &token, &500);
    assert_eq!(result, Err(Ok(RegistryError::AlreadyRegistered)));
}

#[test]
fn test_register_stream_refreshes_persistent_ttl() {
    let ctx = setup();
    let sender = Address::generate(&ctx.env);
    let recipient = Address::generate(&ctx.env);
    let token = Address::generate(&ctx.env);

    ctx.registry
        .register_stream(&1, &sender, &recipient, &token, &1000);

    let contract_id = ctx.registry.address.clone();
    let record_ttl = ctx.env.as_contract(&contract_id, || {
        ctx.env.storage().persistent().get_ttl(&crate::storage::DataKey::Stream(1))
    });
    let index_ttl = ctx.env.as_contract(&contract_id, || {
        ctx.env
            .storage()
            .persistent()
            .get_ttl(&crate::storage::DataKey::AllStreams)
    });

    assert!(record_ttl > 0, "stream record TTL should be refreshed");
    assert!(index_ttl > 0, "all-streams index TTL should be refreshed");
}

#[test]
fn test_update_stream_tracks_withdrawn_delta() {
    let ctx = setup();
    let sender = Address::generate(&ctx.env);
    let recipient = Address::generate(&ctx.env);
    let token = Address::generate(&ctx.env);
    ctx.registry
        .register_stream(&1, &sender, &recipient, &token, &1000);

    ctx.registry.update_stream(&1, &300, &StreamStatus::Active);
    assert_eq!(ctx.registry.get_stats().total_withdrawn, 300);

    ctx.registry.update_stream(&1, &700, &StreamStatus::Active);
    assert_eq!(ctx.registry.get_stats().total_withdrawn, 700);
}

#[test]
fn test_lowering_withdrawn_does_not_reduce_total_withdrawn() {
    let ctx = setup();
    let sender = Address::generate(&ctx.env);
    let recipient = Address::generate(&ctx.env);
    let token = Address::generate(&ctx.env);
    ctx.registry
        .register_stream(&1, &sender, &recipient, &token, &1000);

    ctx.registry.update_stream(&1, &100, &StreamStatus::Active);
    ctx.registry.update_stream(&1, &40, &StreamStatus::Active);

    assert_eq!(ctx.registry.get_stream_record(&1).withdrawn, 40);
    assert_eq!(ctx.registry.get_stats().total_withdrawn, 100);
}

#[test]
fn test_update_stream_rejects_negative_withdrawn() {
    let ctx = setup();
    let sender = Address::generate(&ctx.env);
    let recipient = Address::generate(&ctx.env);
    let token = Address::generate(&ctx.env);
    ctx.registry
        .register_stream(&1, &sender, &recipient, &token, &1000);

    let before = ctx.registry.get_stats();

    let result = ctx
        .registry
        .try_update_stream(&1, &-1, &StreamStatus::Active);
    assert_eq!(result, Err(Ok(RegistryError::InvalidAmount)));

    let after = ctx.registry.get_stats();
    assert_eq!(after.total_streams, before.total_streams);
    assert_eq!(after.active_streams, before.active_streams);
    assert_eq!(after.total_streamed, before.total_streamed);
    assert_eq!(after.total_withdrawn, before.total_withdrawn);
    assert_eq!(ctx.registry.get_stream_record(&1).withdrawn, 0);
}

#[test]
fn test_get_admin_before_initialize_returns_not_initialized() {
    let env = Env::default();
    let id = env.register(RegistryContract, ());
    let registry = RegistryContractClient::new(&env, &id);

    assert_eq!(
        registry.try_get_admin(),
        Err(Ok(RegistryError::NotInitialized))
    );
}

#[test]
fn test_update_stream_to_pending_decrements_active_count() {
    let ctx = setup();
    let sender = Address::generate(&ctx.env);
    let recipient = Address::generate(&ctx.env);
    let token = Address::generate(&ctx.env);
    ctx.registry
        .register_stream(&1, &sender, &recipient, &token, &1000);
    assert_eq!(ctx.registry.get_stats().active_streams, 1);

    ctx.registry.update_stream(&1, &0, &StreamStatus::Pending);
    assert_eq!(ctx.registry.get_stats().active_streams, 0);

    ctx.registry.update_stream(&1, &0, &StreamStatus::Active);
    assert_eq!(ctx.registry.get_stats().active_streams, 1);
}

#[test]
fn test_cancelled_to_completed_keeps_active_count_at_zero() {
    let ctx = setup();
    let sender = Address::generate(&ctx.env);
    let recipient = Address::generate(&ctx.env);
    let token = Address::generate(&ctx.env);
    ctx.registry
        .register_stream(&1, &sender, &recipient, &token, &1000);

    ctx.registry.update_stream(&1, &0, &StreamStatus::Cancelled);
    assert_eq!(ctx.registry.get_stats().active_streams, 0);

    ctx.registry.update_stream(&1, &0, &StreamStatus::Completed);
    assert_eq!(ctx.registry.get_stats().active_streams, 0);
}

#[test]
fn test_get_streams_page_offset_beyond_count_returns_empty() {
    let ctx = setup();
    let sender = Address::generate(&ctx.env);
    let recipient = Address::generate(&ctx.env);
    let token = Address::generate(&ctx.env);

    ctx.registry
        .register_stream(&1, &sender, &recipient, &token, &1000);
    ctx.registry
        .register_stream(&2, &sender, &recipient, &token, &1000);
    ctx.registry
        .register_stream(&3, &sender, &recipient, &token, &1000);

    let page = ctx.registry.get_streams_page(&100, &10);
    assert_eq!(page.len(), 0);
}

#[test]
fn test_records_for_different_ids_evolve_independently() {
    let ctx = setup();
    let sender_a = Address::generate(&ctx.env);
    let recipient_a = Address::generate(&ctx.env);
    let sender_b = Address::generate(&ctx.env);
    let recipient_b = Address::generate(&ctx.env);
    let token = Address::generate(&ctx.env);

    ctx.registry
        .register_stream(&10, &sender_a, &recipient_a, &token, &1000);
    ctx.registry
        .register_stream(&20, &sender_b, &recipient_b, &token, &2500);

    let untouched_before = ctx.registry.get_stream_record(&20);

    ctx.registry.update_stream(&10, &400, &StreamStatus::Cancelled);

    let updated = ctx.registry.get_stream_record(&10);
    assert_eq!(updated.withdrawn, 400);
    assert_eq!(updated.status, StreamStatus::Cancelled);

    let untouched_after = ctx.registry.get_stream_record(&20);
    assert_eq!(untouched_after, untouched_before);
    assert_eq!(untouched_after.stream_id, 20);
    assert_eq!(untouched_after.sender, sender_b);
    assert_eq!(untouched_after.recipient, recipient_b);
    assert_eq!(untouched_after.token, token);
    assert_eq!(untouched_after.amount, 2500);
    assert_eq!(untouched_after.withdrawn, 0);
    assert_eq!(untouched_after.status, StreamStatus::Active);
}

#[test]
fn test_same_status_update_keeps_active_counter() {
    let ctx = setup();
    let sender = Address::generate(&ctx.env);
    let recipient = Address::generate(&ctx.env);
    let token = Address::generate(&ctx.env);
    ctx.registry
        .register_stream(&1, &sender, &recipient, &token, &1000);

    let before = ctx.registry.get_stats();
    assert_eq!(before.active_streams, 1);

    ctx.registry.update_stream(&1, &250, &StreamStatus::Active);

    let after = ctx.registry.get_stats();
    assert_eq!(after.active_streams, before.active_streams);
    assert_eq!(after.total_streams, before.total_streams);
    assert_eq!(after.total_streamed, before.total_streamed);
    assert_eq!(after.total_withdrawn, before.total_withdrawn + 250);

    let record = ctx.registry.get_stream_record(&1);
    assert_eq!(record.withdrawn, 250);
    assert_eq!(record.status, StreamStatus::Active);
}

#[test]
fn test_pages_concatenate_to_unpaged_insertion_order() {
    let ctx = setup();
    let sender = Address::generate(&ctx.env);
    let recipient = Address::generate(&ctx.env);
    let token = Address::generate(&ctx.env);

    let ids: [u64; 9] = [42, 7, 1000, 3, 999, 18, 256, 5, 77];
    for id in ids.iter() {
        ctx.registry
            .register_stream(id, &sender, &recipient, &token, &100);
    }

    let count = ctx.registry.stream_count();
    assert_eq!(count, ids.len() as u32);

    let unpaged = ctx.registry.get_all_streams();
    assert_eq!(unpaged.len(), count);
    for (i, id) in ids.iter().enumerate() {
        assert_eq!(unpaged.get(i as u32).unwrap(), *id);
    }

    let sizes: [u32; 4] = [1, 3, 2, MAX_PAGE_SIZE];
    let mut concatenated = soroban_sdk::Vec::<u64>::new(&ctx.env);
    let mut offset: u32 = 0;
    let mut step = 0usize;
    while offset < count {
        let size = sizes[step % sizes.len()];
        let page = ctx.registry.get_streams_page(&offset, &size);
        assert!(page.len() > 0, "page before known count must not be empty");
        assert!(page.len() <= size);
        for id in page.iter() {
            concatenated.push_back(id);
        }
        offset += page.len();
        step += 1;
    }

    assert_eq!(offset, count);
    assert_eq!(concatenated, unpaged);
}

#[test]
fn test_independent_instances_with_same_stream_id_stay_local() {
    let env = Env::default();
    env.mock_all_auths();

    let admin_a = Address::generate(&env);
    let admin_b = Address::generate(&env);
    let id_a = env.register(RegistryContract, ());
    let id_b = env.register(RegistryContract, ());
    let registry_a = RegistryContractClient::new(&env, &id_a);
    let registry_b = RegistryContractClient::new(&env, &id_b);
    registry_a.initialize(&admin_a);
    registry_b.initialize(&admin_b);

    let sender_a = Address::generate(&env);
    let recipient_a = Address::generate(&env);
    let sender_b = Address::generate(&env);
    let recipient_b = Address::generate(&env);
    let token_a = Address::generate(&env);
    let token_b = Address::generate(&env);

    registry_a.register_stream(&7, &sender_a, &recipient_a, &token_a, &1000);
    registry_b.register_stream(&7, &sender_b, &recipient_b, &token_b, &3000);

    registry_a.update_stream(&7, &600, &StreamStatus::Completed);

    let record_a = registry_a.get_stream_record(&7);
    assert_eq!(record_a.sender, sender_a);
    assert_eq!(record_a.recipient, recipient_a);
    assert_eq!(record_a.token, token_a);
    assert_eq!(record_a.amount, 1000);
    assert_eq!(record_a.withdrawn, 600);
    assert_eq!(record_a.status, StreamStatus::Completed);

    let record_b = registry_b.get_stream_record(&7);
    assert_eq!(record_b.sender, sender_b);
    assert_eq!(record_b.recipient, recipient_b);
    assert_eq!(record_b.token, token_b);
    assert_eq!(record_b.amount, 3000);
    assert_eq!(record_b.withdrawn, 0);
    assert_eq!(record_b.status, StreamStatus::Active);

    let stats_a = registry_a.get_stats();
    assert_eq!(stats_a.total_streams, 1);
    assert_eq!(stats_a.active_streams, 0);
    assert_eq!(stats_a.total_streamed, 1000);
    assert_eq!(stats_a.total_withdrawn, 600);

    let stats_b = registry_b.get_stats();
    assert_eq!(stats_b.total_streams, 1);
    assert_eq!(stats_b.active_streams, 1);
    assert_eq!(stats_b.total_streamed, 3000);
    assert_eq!(stats_b.total_withdrawn, 0);

    assert_eq!(registry_a.stream_count(), 1);
    assert_eq!(registry_b.stream_count(), 1);
    assert_eq!(registry_a.get_active_streams().len(), 0);
    assert_eq!(registry_b.get_active_streams().len(), 1);
    assert_eq!(registry_a.get_admin(), admin_a);
    assert_eq!(registry_b.get_admin(), admin_b);
}
