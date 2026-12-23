//! Wave 12 adversarial regression tests (gateway parity + bug hunt).
//! Written against correct behaviour; see
//! docs/gateway-orchestration-wave12.md.

use serde_json::json;
use unified_gateway::cache::{
    canonical_request_key, eligibility, AuthScope, BypassReason, CacheConfig, CacheControl,
};
use unified_gateway::embeddings::{
    encode_base64_f32, parse_openai_response, EmbeddingModel, EmbeddingRequest,
};
use unified_gateway::guardrails::{Action, GuardrailConfig, Guardrails};
use unified_gateway::ratelimit::{BucketConfig, Quota, RateLimiter, UsageRecord};
use unified_gateway::virtual_keys::{KeySpec, Limits, VirtualKeyStore};

#[test]
fn guardrails_mask_env_assignments_and_symbol_passwords() {
    let g = Guardrails::default();
    for sample in [
        "AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMIK7MDENGbPxRfiCYEXAMPLEKEY",
        "DB_PASSWORD=P@ssw0rd!123456",
        "password: P@ssw0rd!123456 done",
        "OPENAI_API_KEY=notaprefixedkeyvalue123",
    ] {
        let out = g.check_pre(sample);
        let text = out.text.unwrap();
        assert!(text.contains("[SECRET:"), "sample {sample}: {text}");
        assert!(!text.contains("wJalr"), "{text}");
        assert!(!text.contains("P@ssw0rd"), "{text}");
        assert!(!text.contains("notaprefixedkeyvalue123"), "{text}");
    }
}

#[test]
fn guardrails_log_phrase_cannot_suppress_secret_masking() {
    // A log-only deny phrase that happens to contain a secret must not
    // win overlap resolution over the secret mask.
    let secret = "sk-abcdefghijklmnopqrstuvwxyz0123456789";
    let mut cfg = GuardrailConfig::default();
    cfg.deny_phrases = vec![format!("the key is {secret}")];
    cfg.denied_phrase_action = Action::Log;
    let out = Guardrails::new(cfg).check_pre(&format!("the key is {secret} ok"));
    let text = out.text.unwrap();
    assert!(!text.contains(secret), "secret leaked through overlap: {text}");
    assert!(text.contains("[SECRET:api_key:1]"), "{text}");
}

#[test]
fn guardrails_private_key_lowercase_and_dotted_phone() {
    let g = Guardrails::default();
    let pem = "-----begin private key-----\nMIIBfakefakefake\n-----end private key-----";
    let out = g.check_post(&format!("here: {pem} done"));
    assert!(!out.text.unwrap().contains("MIIBfake"));
    let out = g.check_pre("call 0700.123.456 now");
    assert!(out.text.unwrap().contains("[PII:phone:1]"));
}

#[test]
fn embeddings_reject_non_finite_and_oversized_vectors() {
    let req = EmbeddingRequest::parse(&json!({"model":"m","input":"x"})).unwrap();
    let entry = EmbeddingModel::openai("p", "m");
    // f64 finite but beyond f32 range becomes inf as f32.
    let body = json!({"data":[{"index":0,"embedding":[1e300, 0.0]}]});
    assert!(parse_openai_response(&body, &req, &entry).is_err());
    // Base64 vectors carrying NaN / inf.
    for v in [vec![f32::NAN, 0.0], vec![f32::INFINITY, 0.0]] {
        let body = json!({"data":[{"index":0,"embedding":encode_base64_f32(&v)}]});
        assert!(parse_openai_response(&body, &req, &entry).is_err());
    }
    // Requested dimensions above the registered native dimension, and
    // an upstream answering longer than native, both fail closed.
    let req2 = EmbeddingRequest::parse(
        &json!({"model":"m","input":"x","dimensions":2}),
    )
    .unwrap();
    let entry3 = EmbeddingModel::openai("p", "m").with_dimensions(3, true);
    let body = json!({"data":[{"index":0,"embedding":[1.0,0.0,0.0,0.0]}]});
    assert!(parse_openai_response(&body, &req2, &entry3).is_err());
    // Truncation re-normalisation must not overflow to a zero vector.
    let body = json!({"data":[{"index":0,"embedding":[1e30,1e30,0.0]}]});
    let out = parse_openai_response(&body, &req2, &entry3).unwrap();
    assert!(out.vectors[0].iter().all(|x| x.is_finite()));
    assert!((out.vectors[0][0] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
    // Non-string user is invalid, not silently dropped.
    assert!(EmbeddingRequest::parse(&json!({"model":"m","input":"x","user":42})).is_err());
}

#[test]
fn ratelimit_admit_enforces_key_quota_without_provider_and_refunds() {
    // Key quota must apply even when the provider is not known yet.
    let rl = RateLimiter::disabled().with_quota(
        Quota { max_requests: 1, max_tokens: 0, warn_at_percent: 80 },
        3_600_000,
    );
    rl.record_usage_at(Some("k"), "p", UsageRecord::new(1, 0), 0);
    assert!(rl.admit_at(Some("k"), None, 1, 0).is_err(), "key quota skipped");

    // Provider-bucket rejection must not burn the key bucket token.
    let rl = RateLimiter::new(BucketConfig::new(1, 0.01), BucketConfig::new(1, 0.01));
    assert!(rl.check_provider_at("p", 0).is_ok()); // drain provider
    assert!(rl.admit_at(Some("k"), Some("p"), 1, 0).is_err());
    assert_eq!(rl.key_remaining_at(Some("k"), 0), 1, "key token burned on provider reject");
}

#[test]
fn ratelimit_quota_reservation_double_release_is_noop() {
    let rl = RateLimiter::disabled().with_quota(
        Quota { max_requests: 1, max_tokens: 0, warn_at_percent: 80 },
        3_600_000,
    );
    let r1 = rl.try_reserve_quota(Some("k"), None, 0, 0).unwrap();
    rl.release_quota_reservation(&r1);
    let r2 = rl.try_reserve_quota(Some("k"), None, 0, 0).unwrap();
    // Releasing the stale clone again must not free r2's slot.
    rl.release_quota_reservation(&r1);
    assert!(rl.try_reserve_quota(Some("k"), None, 0, 0).is_err());
    rl.release_quota_reservation(&r2);
    assert!(rl.try_reserve_quota(Some("k"), None, 0, 0).is_ok());
}

#[test]
fn cache_eligibility_fails_closed_on_malformed_shapes() {
    let cfg = CacheConfig::enabled();
    let anon = AuthScope::Anonymous;
    let ok = |b: serde_json::Value| eligibility(&b, &anon, &cfg, CacheControl::Normal);
    let base = json!({"model":"m","temperature":0,"messages":[]});
    assert_eq!(ok(base.clone()), Ok(()));
    let mut b = base.clone();
    b["n"] = json!(2.0);
    assert_eq!(ok(b), Err(BypassReason::MultipleChoices));
    let mut b = base.clone();
    b["stream"] = json!("true");
    assert_eq!(ok(b), Err(BypassReason::Streaming));
    let mut b = base.clone();
    b["tools"] = json!({"name":"x"});
    assert_eq!(ok(b), Err(BypassReason::ToolsPresent));
    let mut b = base.clone();
    b["thinking"] = json!({"type":"enabled","budget_tokens":1024});
    assert!(ok(b).is_err(), "thinking at temperature 0 is not deterministic-cacheable");
}

#[test]
fn cache_key_distinguishes_nested_secret_fields() {
    // Only top-level credential fields are stripped; a nested field
    // that can change the answer must change the key.
    let a = json!({"model":"m","temperature":0,"messages":[
        {"role":"user","content":"check","metadata":{"password":"alpha123"}}]});
    let b = json!({"model":"m","temperature":0,"messages":[
        {"role":"user","content":"check","metadata":{"password":"bravo456"}}]});
    let ka = canonical_request_key("p", "m", "openai", &AuthScope::Anonymous, &a).unwrap();
    let kb = canonical_request_key("p", "m", "openai", &AuthScope::Anonymous, &b).unwrap();
    assert_ne!(ka, kb);
    // Top-level api_key rotation still does not bust the cache.
    let mut c = a.clone();
    c["api_key"] = json!("sk-one");
    let mut d = a.clone();
    d["api_key"] = json!("sk-two");
    assert_eq!(
        canonical_request_key("p", "m", "openai", &AuthScope::Anonymous, &c).unwrap(),
        canonical_request_key("p", "m", "openai", &AuthScope::Anonymous, &d).unwrap()
    );
}

#[test]
fn virtual_key_reservation_ids_are_unguessable_and_settle_falls_back() {
    let store = VirtualKeyStore::in_memory();
    let limits = Limits { budget_micros: Some(1_000_000), window_secs: 3600, ..Default::default() };
    let k = store
        .create_key(
            KeySpec { label: "a".into(), limits, ..Default::default() },
            1_800_000_000,
        )
        .unwrap();
    let a = store.authorize(&k.raw_key, "m", Some(400_000), 10, 1_800_000_000).unwrap();
    let b = store.authorize(&k.raw_key, "m", Some(100_000), 10, 1_800_000_000).unwrap();
    // Not a predictable rsv_<now>_<seq> sequence an attacker can guess
    // from their own reservation.
    assert!(!a.reservation_id.starts_with("rsv_1800000000_"), "{}", a.reservation_id);
    assert!(a.reservation_id.len() >= 32, "{}", a.reservation_id);
    assert_ne!(a.reservation_id, b.reservation_id);
    // Settling with unknown actual cost charges the estimate, never 0.
    store.settle(&a.reservation_id, None, 10, 1_800_000_000).unwrap();
    let snap = store
        .usage_snapshot(unified_gateway::virtual_keys::Scope::Key, &k.id, 1_800_000_000)
        .unwrap();
    assert_eq!(snap.spent_micros, 500_000, "400k settled-at-estimate + 100k reserved");
}

#[test]
fn virtual_key_rotate_disabled_or_expired_is_rejected() {
    let store = VirtualKeyStore::in_memory();
    let now = 1_800_000_000;
    let k = store
        .create_key(KeySpec { label: "a".into(), ..Default::default() }, now)
        .unwrap();
    store.set_key_disabled(&k.id, true).unwrap();
    assert!(store.rotate_key(&k.id, 0, now).is_err(), "rotation resurrects disabled key");

    let k2 = store
        .create_key(
            KeySpec { label: "b".into(), expires_at: Some(now + 10), ..Default::default() },
            now,
        )
        .unwrap();
    assert!(
        store.rotate_key(&k2.id, 0, now + 20).is_err(),
        "rotation resurrects expired key with no expiry"
    );
}

#[test]
fn ratelimit_bucket_map_is_bounded_under_key_churn() {
    use unified_gateway::ratelimit::MAX_BUCKETS;
    let rl = RateLimiter::new(BucketConfig::new(2, 0.0), BucketConfig::disabled());
    for i in 0..(MAX_BUCKETS + 5) {
        assert!(rl.check_key_at(Some(&format!("key-{i}")), 0).is_ok());
    }
    // Exactly the 5 over-cap buckets were evicted (they read as
    // fresh full buckets); the map did not grow past the cap.
    let evicted = (0..(MAX_BUCKETS + 5))
        .filter(|i| rl.key_remaining_at(Some(&format!("key-{i}")), 0) == 2)
        .count();
    assert_eq!(evicted, 5);
}

#[test]
fn ratelimit_summary_warnings_include_inflight() {
    let rl = RateLimiter::disabled().with_quota(
        Quota { max_requests: 1, max_tokens: 0, warn_at_percent: 80 },
        3_600_000,
    );
    let _r = rl.try_reserve_quota(Some("k"), None, 0, 0).unwrap();
    let summary = rl.usage_summary_at(0, 3_600_000);
    assert!(
        summary.warnings.iter().any(|w| w.exceeded),
        "summary must show in-flight quota spend: {:?}",
        summary.warnings
    );
}
