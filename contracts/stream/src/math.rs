//! The core streaming math. Kept as free functions, independent of storage
//! and `Env`, so it can be unit tested exhaustively without spinning up a
//! contract environment.
use crate::error::StreamError;
use crate::types::{Stream, StreamStatus};

/// Computes the total value accrued by `stream` as of `now` (a ledger
/// sequence number), ignoring withdrawals and the cliff.
///
/// Formula (exactly as specified, multiply-before-divide, fully checked):
/// ```text
/// elapsed        = min(now, end_ledger) - start_ledger        (clamped to >= 0)
/// total_duration = end_ledger - start_ledger
/// streamed       = total_amount * elapsed / total_duration
/// ```
///
/// If the stream has been cancelled, `now` is ignored in favor of the
/// ledger at which it was cancelled (`stream.cancelled_at_ledger`), so a
/// cancelled stream's streamed amount is frozen forever at the value it
/// held the instant it was cancelled. A stream cancelled *before its cliff*
/// is frozen at zero: the recipient earned nothing, and the sender is
/// refunded the whole deposit.
pub fn streamed_amount(stream: &Stream, now: u32) -> Result<i128, StreamError> {
    let effective_now = if stream.status == StreamStatus::Cancelled {
        stream.cancelled_at_ledger
    } else {
        now
    };

    if stream.status == StreamStatus::Cancelled && stream.cancelled_at_ledger < stream.cliff_ledger
    {
        return Ok(0);
    }

    if effective_now <= stream.start_ledger {
        return Ok(0);
    }

    let clamped_now = core::cmp::min(effective_now, stream.end_ledger);
    let elapsed = clamped_now.saturating_sub(stream.start_ledger) as i128;
    let total_duration = stream
        .end_ledger
        .checked_sub(stream.start_ledger)
        .ok_or(StreamError::InvalidTimeRange)? as i128;

    if total_duration == 0 {
        return Err(StreamError::InvalidTimeRange);
    }

    // Multiply before divide, using checked i128 arithmetic throughout so
    // there is never silent overflow or precision loss.
    let numerator = stream
        .total_amount
        .checked_mul(elapsed)
        .ok_or(StreamError::MathOverflow)?;
    let streamed = numerator
        .checked_div(total_duration)
        .ok_or(StreamError::MathOverflow)?;

    // Defensive clamp: streamed value can never exceed total_amount
    // (guards against any future edge case in the formula above).
    Ok(core::cmp::min(streamed, stream.total_amount))
}

/// Computes how much the recipient can withdraw right now: the streamed
/// amount minus what has already been withdrawn, or zero if `now` is
/// before the cliff.
pub fn withdrawable_amount(stream: &Stream, now: u32) -> Result<i128, StreamError> {
    if now < stream.cliff_ledger && stream.status != StreamStatus::Cancelled {
        return Ok(0);
    }
    // Even a cancelled stream that never reached its cliff should not be
    // withdrawable, since the recipient never earned anything before the
    // cliff — evaluate the cliff against the ledger the stream stopped at.
    if stream.status == StreamStatus::Cancelled && stream.cancelled_at_ledger < stream.cliff_ledger
    {
        return Ok(0);
    }

    let streamed = streamed_amount(stream, now)?;
    let withdrawable = streamed
        .checked_sub(stream.withdrawn)
        .ok_or(StreamError::MathOverflow)?;
    Ok(core::cmp::max(withdrawable, 0))
}

/// Derives the live status of a stream at ledger `now`. A stored
/// `Cancelled` status always wins (it's terminal and time-independent);
/// otherwise the status is purely a function of `now` versus the stream's
/// start/end ledgers.
pub fn compute_status(stream: &Stream, now: u32) -> StreamStatus {
    if stream.status == StreamStatus::Cancelled {
        return StreamStatus::Cancelled;
    }
    if now < stream.start_ledger {
        StreamStatus::Pending
    } else if now >= stream.end_ledger {
        StreamStatus::Completed
    } else {
        StreamStatus::Active
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use soroban_sdk::{Address, Env};

    fn make_stream(env: &Env, start: u32, end: u32, cliff: u32, total: i128) -> Stream {
        use soroban_sdk::testutils::Address as _;
        Stream {
            id: 1,
            sender: Address::generate(env),
            recipient: Address::generate(env),
            token: Address::generate(env),
            total_amount: total,
            withdrawn: 0,
            start_ledger: start,
            end_ledger: end,
            cliff_ledger: cliff,
            cancellable: true,
            status: StreamStatus::Active,
            created_at: start,
            cancelled_at_ledger: 0,
        }
    }

    #[test]
    fn streamed_is_zero_before_start() {
        let env = Env::default();
        let s = make_stream(&env, 100, 200, 100, 1000);
        assert_eq!(streamed_amount(&s, 50).unwrap(), 0);
        assert_eq!(streamed_amount(&s, 100).unwrap(), 0);
    }

    #[test]
    fn streamed_is_total_at_and_after_end() {
        let env = Env::default();
        let s = make_stream(&env, 100, 200, 100, 1000);
        assert_eq!(streamed_amount(&s, 200).unwrap(), 1000);
        assert_eq!(streamed_amount(&s, 500).unwrap(), 1000);
    }

    #[test]
    fn streamed_is_exact_half_at_midpoint() {
        let env = Env::default();
        let s = make_stream(&env, 0, 1000, 0, 1_000_000);
        assert_eq!(streamed_amount(&s, 500).unwrap(), 500_000);
    }

    #[test]
    fn streamed_handles_non_divisible_amounts_without_overshoot() {
        let env = Env::default();
        // 1000 total over 3 ledgers: at elapsed=1 -> 333, elapsed=2 -> 666.
        let s = make_stream(&env, 0, 3, 0, 1000);
        assert_eq!(streamed_amount(&s, 1).unwrap(), 333);
        assert_eq!(streamed_amount(&s, 2).unwrap(), 666);
        assert_eq!(streamed_amount(&s, 3).unwrap(), 1000);
    }

    #[test]
    fn streamed_three_ledger_stream_table() {
        let env = Env::default();
        // 10 units over a 3-ledger stream starting at ledger 100.
        // Each ledger accrues 10/3 = 3.33..., truncated per the formula.
        let s = make_stream(&env, 100, 103, 100, 10);
        let cases: [(u32, i128); 6] = [
            (99, 0),   // before start
            (100, 0),  // at start
            (101, 3),  // elapsed=1 -> 10*1/3 = 3
            (102, 6),  // elapsed=2 -> 10*2/3 = 6
            (103, 10), // at end -> full amount
            (104, 10), // after end -> clamped to full amount
        ];
        for (now, expected) in cases {
            assert_eq!(
                streamed_amount(&s, now).unwrap(),
                expected,
                "unexpected streamed_amount at ledger {now}"
            );
        }
    }

    #[test]
    fn withdrawable_is_zero_before_cliff_even_if_streaming() {
        let env = Env::default();
        let s = make_stream(&env, 0, 1000, 500, 1_000_000);
        // At ledger 400 the stream is well underway (40%) but cliff is 500.
        assert_eq!(withdrawable_amount(&s, 400).unwrap(), 0);
        assert_eq!(withdrawable_amount(&s, 500).unwrap(), 500_000);
    }

    #[test]
    fn withdrawable_jumps_to_streamed_amount_at_cliff() {
        let env = Env::default();
        // Cliff halfway through the stream duration.
        let s = make_stream(&env, 0, 1000, 500, 1_000_000);
        // One ledger before the cliff: nothing is withdrawable yet.
        assert_eq!(withdrawable_amount(&s, 499).unwrap(), 0);
        // At the cliff the whole accrued amount becomes withdrawable at once.
        let at_cliff = withdrawable_amount(&s, 500).unwrap();
        assert_eq!(at_cliff, streamed_amount(&s, 500).unwrap());
        assert_eq!(at_cliff, 500_000);
    }

    #[test]
    fn withdrawable_cliff_and_end_checkpoints() {
        let env = Env::default();
        // start=0, end=1_000, cliff=400, total=1_000.
        // Max intermediate product: 1_000 * 1_000 = 1_000_000 — well within i128.
        // just before cliff (ledger 399): nothing withdrawable yet.
        // at cliff (ledger 400):          withdrawable jumps to streamed = 1_000*400/1_000 = 400.
        // at end (ledger 1_000):          withdrawable = total_amount = 1_000 (capped at deposit).
        let s = make_stream(&env, 0, 1_000, 400, 1_000);
        assert_eq!(withdrawable_amount(&s, 399).unwrap(), 0);
        assert_eq!(withdrawable_amount(&s, 400).unwrap(), 400);
        assert_eq!(withdrawable_amount(&s, 1_000).unwrap(), 1_000);
        // past end must not exceed the deposit
        assert_eq!(withdrawable_amount(&s, 2_000).unwrap(), 1_000);
    }

    #[test]
    fn withdrawable_subtracts_already_withdrawn() {
        let env = Env::default();
        let mut s = make_stream(&env, 0, 1000, 0, 1_000_000);
        s.withdrawn = 200_000;
        assert_eq!(withdrawable_amount(&s, 500).unwrap(), 300_000);
    }

    #[test]
    fn cancelled_stream_freezes_streamed_amount() {
        let env = Env::default();
        let mut s = make_stream(&env, 0, 1000, 0, 1_000_000);
        s.status = StreamStatus::Cancelled;
        s.cancelled_at_ledger = 400;
        // Regardless of how far `now` has advanced past cancellation, the
        // streamed amount must stay pinned at the 40% mark.
        assert_eq!(streamed_amount(&s, 400).unwrap(), 400_000);
        assert_eq!(streamed_amount(&s, 900).unwrap(), 400_000);
        assert_eq!(streamed_amount(&s, 10_000).unwrap(), 400_000);
    }

    #[test]
    fn compute_status_transitions() {
        let env = Env::default();
        let s = make_stream(&env, 100, 200, 100, 1000);
        assert_eq!(compute_status(&s, 50), StreamStatus::Pending);
        assert_eq!(compute_status(&s, 150), StreamStatus::Active);
        assert_eq!(compute_status(&s, 200), StreamStatus::Completed);
        assert_eq!(compute_status(&s, 999), StreamStatus::Completed);
    }

    #[test]
    fn compute_status_at_exact_boundaries() {
        let env = Env::default();
        let s = make_stream(&env, 100, 200, 100, 1000);
        // start - 1: still pending.
        assert_eq!(compute_status(&s, 99), StreamStatus::Pending);
        // start: the stream is live.
        assert_eq!(compute_status(&s, 100), StreamStatus::Active);
        // end - 1: still live, one ledger before completion.
        assert_eq!(compute_status(&s, 199), StreamStatus::Active);
        // end: completed.
        assert_eq!(compute_status(&s, 200), StreamStatus::Completed);
    }

    #[test]
    fn streamed_amount_at_u32_limit_is_exact_and_monotonic() {
        let env = Env::default();
        let total = 1_000_000_000_000i128;
        let s = make_stream(&env, 0, u32::MAX, 0, total);

        let sample_ledgers = [
            0,
            1,
            2,
            100,
            10_000,
            1_000_000,
            u32::MAX / 4,
            u32::MAX / 2,
            3 * (u32::MAX / 4),
            u32::MAX - 100,
            u32::MAX - 1,
            u32::MAX,
        ];

        let mut prev = 0i128;
        for &now in &sample_ledgers {
            let amt = streamed_amount(&s, now).unwrap();
            assert!(
                amt >= prev,
                "streamed went backwards at ledger {now}: {amt} < {prev}"
            );
            assert!(
                amt <= s.total_amount,
                "streamed exceeded total amount at ledger {now}: {amt} > {}",
                s.total_amount
            );
            prev = amt;
        }

        // Exact assertions at boundaries and midpoint
        assert_eq!(streamed_amount(&s, 0).unwrap(), 0);
        let expected_mid = total * (u32::MAX as i128 / 2) / (u32::MAX as i128);
        assert_eq!(streamed_amount(&s, u32::MAX / 2).unwrap(), expected_mid);
        assert_eq!(streamed_amount(&s, u32::MAX).unwrap(), total);
    }

    #[test]
    fn streamed_amount_overflow_near_i128_max_half() {
        let env = Env::default();
        // total_amount near i128::MAX / 2
        let half_max = i128::MAX / 2;
        let s1 = make_stream(&env, 0, u32::MAX, 0, half_max);

        // At ledger 1, elapsed is 1, so total_amount * 1 does not overflow.
        assert!(streamed_amount(&s1, 1).is_ok());

        // For elapsed >= 3, half_max * 3 overflows i128. This must return MathOverflow without panicking.
        assert_eq!(streamed_amount(&s1, 3), Err(StreamError::MathOverflow));
        assert_eq!(
            streamed_amount(&s1, u32::MAX / 2),
            Err(StreamError::MathOverflow)
        );
        assert_eq!(
            streamed_amount(&s1, u32::MAX),
            Err(StreamError::MathOverflow)
        );

        // When total_amount is i128::MAX / 2 + 1, even elapsed = 2 overflows:
        // (i128::MAX / 2 + 1) * 2 = 2^126 * 2 = 2^127 > i128::MAX.
        let s2 = make_stream(&env, 0, u32::MAX, 0, half_max + 1);
        assert_eq!(streamed_amount(&s2, 2), Err(StreamError::MathOverflow));
        assert_eq!(
            streamed_amount(&s2, u32::MAX),
            Err(StreamError::MathOverflow)
        );
    }

    #[test]
    fn sampled_ledgers_match_exact_reference_values() {
        let env = Env::default();
        // total=10_000, duration=1_000 ledgers (start=0, end=1_000).
        // Max intermediate product: 10_000 * 1_000 = 10_000_000 — well within i128.
        // Formula: streamed = 10_000 * elapsed / 1_000 = elapsed * 10 (exact at every sample).
        let s = make_stream(&env, 0, 1_000, 0, 10_000);
        let cases: &[(u32, i128)] = &[
            (0,     0),
            (1,    10),
            (10,  100),
            (50,  500),
            (100, 1_000),
            (250, 2_500),
            (500, 5_000),
            (750, 7_500),
            (999, 9_990),
            (1_000, 10_000),
            (1_500, 10_000), // past end: clamped
        ];
        for &(now, expected) in cases {
            assert_eq!(
                streamed_amount(&s, now).unwrap(),
                expected,
                "ledger {now}"
            );
        }
    }

    #[test]
    fn checkpoints_are_independent_of_read_order() {
        let env = Env::default();
        let s = make_stream(&env, 100, 200, 100, 1000);

        let late = streamed_amount(&s, 175).unwrap();
        let early = streamed_amount(&s, 125).unwrap();
        assert_eq!(late, 750);
        assert_eq!(early, 250);
        assert_eq!(streamed_amount(&s, 175).unwrap(), late);
        assert_eq!(streamed_amount(&s, 125).unwrap(), early);
    }

    #[test]
    fn odd_amount_over_two_ledgers_rounds_down_until_end() {
        let env = Env::default();
        let s = make_stream(&env, 10, 12, 11, 5);

        assert_eq!(streamed_amount(&s, 11).unwrap(), 2);
        assert_eq!(streamed_amount(&s, 12).unwrap(), 5);
    }

    #[test]
    fn cliff_gates_streams_independently_of_withdrawn_amount() {
        let env = Env::default();
        let mut untouched = make_stream(&env, 100, 200, 150, 1000);
        let mut partially_withdrawn = untouched.clone();
        untouched.withdrawn = 0;
        partially_withdrawn.withdrawn = 200;

        assert_eq!(withdrawable_amount(&untouched, 149).unwrap(), 0);
        assert_eq!(withdrawable_amount(&partially_withdrawn, 149).unwrap(), 0);
        assert_eq!(withdrawable_amount(&untouched, 150).unwrap(), 500);
        assert_eq!(withdrawable_amount(&partially_withdrawn, 150).unwrap(), 300);
    }

    #[test]
    fn cancelled_checkpoint_freezes_streamed_and_claimable_remainder() {
        let env = Env::default();
        let mut s = make_stream(&env, 100, 200, 100, 1001);
        s.status = StreamStatus::Cancelled;
        s.cancelled_at_ledger = 151;
        s.withdrawn = 200;

        let streamed_at_cancel = streamed_amount(&s, 151).unwrap();
        let claimable_at_cancel = withdrawable_amount(&s, 151).unwrap();
        assert_eq!(streamed_at_cancel, 510);
        assert_eq!(claimable_at_cancel, 310);
        for later in [152, 175, 200, 10_000] {
            assert_eq!(streamed_amount(&s, later).unwrap(), streamed_at_cancel);
            assert_eq!(withdrawable_amount(&s, later).unwrap(), claimable_at_cancel);
        }
    }

    #[test]
    fn accrual_bounds_hold_for_non_divisible_deposits() {
        let env = Env::default();
        for (deposit, duration) in [(7_i128, 13_u32), (1_000_000_007_i128, 97_u32)] {
            let start = 100_u32;
            let end = start + duration;
            let s = make_stream(&env, start, end, start, deposit);

            let mut prev = 0_i128;
            for ledger in start..=end {
                let accrued = streamed_amount(&s, ledger).unwrap();
                assert!(accrued >= prev, "accrual decreased at ledger {ledger}");
                assert!(accrued >= 0 && accrued <= deposit);
                let elapsed = (ledger - start) as i128;
                let exact_floor = (deposit * elapsed) / (duration as i128);
                assert_eq!(accrued, exact_floor);
                prev = accrued;
            }
            assert_eq!(streamed_amount(&s, end).unwrap(), deposit);
        }
    }

    #[test]
    fn shifting_schedule_preserves_checkpoint_amounts() {
        let env = Env::default();
        let base = make_stream(&env, 100, 300, 150, 12_345);
        for shift in [1_u32, 500, 50_000] {
            let shifted = make_stream(
                &env,
                100 + shift,
                300 + shift,
                150 + shift,
                12_345,
            );
            for offset in [0_u32, 49, 50, 100, 200, 350] {
                assert_eq!(
                    streamed_amount(&base, 100 + offset).unwrap(),
                    streamed_amount(&shifted, 100 + shift + offset).unwrap(),
                );
                assert_eq!(
                    withdrawable_amount(&base, 100 + offset).unwrap(),
                    withdrawable_amount(&shifted, 100 + shift + offset).unwrap(),
                );
            }
        }
    }
}
