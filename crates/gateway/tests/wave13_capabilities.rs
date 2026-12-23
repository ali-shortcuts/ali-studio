//! Wave 13 capability tests (gateway): hedged execution and
//! virtual-key reservation TTL. See
//! docs/gateway-orchestration-wave13.md.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use unified_gateway::routing::{execute_hedged, HedgeEventKind, HedgePolicy};
use unified_gateway::virtual_keys::{KeySpec, Limits, VirtualKeyStore};

#[test]
fn hedge_slow_primary_fast_secondary_wins_once() {
    let calls = Arc::new(AtomicUsize::new(0));
    let c = Arc::clone(&calls);
    let out = execute_hedged(&HedgePolicy::enabled(30, 2), true, move |index, cancel| {
        c.fetch_add(1, Ordering::SeqCst);
        if index == 0 {
            // Slow primary: polls cancellation, then answers late.
            for _ in 0..50 {
                if cancel.is_cancelled() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok::<_, String>("primary".to_string())
        } else {
            Ok("hedge".to_string())
        }
    })
    .unwrap();
    assert_eq!(out.value, "hedge");
    assert_eq!(out.winner, 1);
    assert!(out.hedged);
    assert_eq!(out.attempts_started, 2);
    assert!(out.events.iter().any(|e| e.kind == HedgeEventKind::Won));
    assert!(out.events.iter().any(|e| e.kind == HedgeEventKind::Cancelled));
    // Winner returned without waiting for the slow primary.
    assert!(out.elapsed_ms < 400, "elapsed {}", out.elapsed_ms);
}

#[test]
fn hedge_fast_primary_starts_no_extra_attempt() {
    let calls = Arc::new(AtomicUsize::new(0));
    let c = Arc::clone(&calls);
    let out = execute_hedged(&HedgePolicy::enabled(500, 3), true, move |_, _| {
        c.fetch_add(1, Ordering::SeqCst);
        Ok::<_, String>("fast".to_string())
    })
    .unwrap();
    assert_eq!(out.attempts_started, 1);
    assert!(!out.hedged);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn hedge_failure_fails_over_immediately_and_all_fail_reports() {
    let out = execute_hedged(&HedgePolicy::enabled(10_000, 2), true, |index, _| {
        if index == 0 {
            Err::<String, _>("boom".to_string())
        } else {
            Ok("second".to_string())
        }
    })
    .unwrap();
    assert_eq!(out.value, "second");
    assert!(out.elapsed_ms < 1000, "failover waited for hedge delay");

    let err = execute_hedged(&HedgePolicy::enabled(10, 2), true, |index, _| {
        Err::<String, _>(format!("fail-{index}"))
    })
    .unwrap_err();
    assert_eq!(err.attempts_started, 2);
    assert_eq!(err.failures.len(), 2);
}

#[test]
fn hedge_never_duplicates_non_idempotent_or_disabled() {
    for (policy, idempotent) in [
        (HedgePolicy::enabled(10, 4), false),
        (HedgePolicy::default(), true),
    ] {
        let calls = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&calls);
        let out = execute_hedged(&policy, idempotent, move |_, _| {
            c.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(60));
            Ok::<_, String>("once".to_string())
        })
        .unwrap();
        assert_eq!(out.attempts_started, 1);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}

#[test]
fn hedge_panicking_attempt_fails_over() {
    let out = execute_hedged(&HedgePolicy::enabled(10_000, 2), true, |index, _| {
        if index == 0 {
            panic!("attempt exploded");
        }
        Ok::<_, String>("survivor".to_string())
    })
    .unwrap();
    assert_eq!(out.value, "survivor");
    assert!(out.events.iter().any(|e| e.kind == HedgeEventKind::Panicked));
}

fn spec(limits: Limits) -> KeySpec {
    KeySpec {
        label: "agent".into(),
        team: None,
        models: vec![],
        limits,
        expires_at: None,
        can_override: false,
    }
}

#[test]
fn reservation_ttl_frees_leaked_hold_and_late_settle_still_charges() {
    let now = 1_800_000_000u64;
    let store = VirtualKeyStore::in_memory().with_reservation_ttl_secs(60);
    let key = store
        .create_key(spec(Limits::monthly_budget(1_000_000)), now)
        .unwrap();
    let a = store.authorize(&key.raw_key, "m", Some(900_000), 10, now).unwrap();
    assert_eq!(a.reservation_expires_at, Some(now + 60));
    // Leaked: never settled. Within TTL the budget is still held.
    assert!(store.authorize(&key.raw_key, "m", Some(200_000), 10, now + 30).is_err());
    // After TTL the hold frees and a new reservation fits.
    let b = store.authorize(&key.raw_key, "m", Some(200_000), 10, now + 61).unwrap();
    assert_eq!(store.active_reservation_count(), 1);
    // Late settle of the expired reservation still charges actuals
    // exactly once (expiry must not erase real spend).
    store.settle(&a.reservation_id, Some(900_000), 10, now + 62).unwrap();
    assert!(store.settle(&a.reservation_id, Some(900_000), 10, now + 63).is_err());
    let snap = store
        .usage_snapshot(unified_gateway::virtual_keys::Scope::Key, &key.id, now + 63)
        .unwrap();
    assert_eq!(snap.spent_micros, 900_000 + 200_000);
    // Release after expiry is a clean no-charge exactly-once too.
    assert!(store.release(&b.reservation_id));
    assert!(!store.release(&b.reservation_id));
}

#[test]
fn reservation_ttl_zero_disables_expiry() {
    let now = 1_800_000_000u64;
    let store = VirtualKeyStore::in_memory().with_reservation_ttl_secs(0);
    let key = store.create_key(spec(Limits::default()), now).unwrap();
    let a = store.authorize(&key.raw_key, "m", Some(1), 1, now).unwrap();
    assert_eq!(a.reservation_expires_at, None);
    assert_eq!(store.expire_reservations(now + 10_000_000), 0);
    assert_eq!(store.active_reservation_count(), 1);
}
