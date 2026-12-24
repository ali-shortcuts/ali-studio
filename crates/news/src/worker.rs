//! Wave-19 worker scheduler core (traceability 1.3 / 6.4 / 6.5).
//!
//! The Go deployment ran a separate worker process; the unified tool
//! is one binary, so the worker is a scheduler *core* the binary
//! drives: configuration from the environment (fail-closed), a
//! deterministic tick plan (activation wave, poll tier, due time,
//! per-domain cap, tick budget), in-memory leases so two ticks (or
//! two owners) never fetch the same feed at once, one tick executing
//! through the production tracked pipeline with a shared circuit
//! breaker / rate limiter, and a bounded run loop with injected
//! clock/sleep/stop so the loop itself is testable without owning a
//! process. Feed state persists as JSON; leases deliberately do
//! not (a crashed owner's leases must not park feeds after restart —
//! they expire by TTL in-process instead).

use crate::admin::{feed_wave, priority_value};
use crate::fetch::{CircuitBreaker, DomainRateLimiter, FetchOptions, RetryPolicy};
use crate::opml::{FeedPack, FeedSource};
use crate::pipeline::{ingest_url_tracked, FeedRunResult, FeedState, PipelineReport, PollTier};
use crate::store::{FeedMeta, NewsDb};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

// ---------------------------------------------------------------------------
// Configuration (Go env surface, summarized for the unified binary)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkerConfig {
    /// Activation wave 1..=4; feeds above it are never scheduled.
    pub wave: u8,
    /// Tick budget: most feeds fetched in one tick.
    pub max_feeds_per_tick: usize,
    /// Per-domain cap inside one tick (one publisher, bounded burst).
    pub max_per_domain: usize,
    /// Lease TTL; a lease older than this is reclaimable.
    pub lease_ttl_ms: u128,
    /// Longest the run loop sleeps between ticks.
    pub max_sleep_ms: u128,
    /// Push caps carried for the console/FCM surface (Go defaults).
    pub push_max_per_hour: usize,
    pub push_max_per_day: usize,
}

impl Default for WorkerConfig {
    fn default() -> Self {
        WorkerConfig {
            wave: 1,
            max_feeds_per_tick: 64,
            max_per_domain: 4,
            lease_ttl_ms: 10 * 60_000,
            max_sleep_ms: 60_000,
            push_max_per_hour: crate::admin::PUSH_MAX_PER_HOUR,
            push_max_per_day: crate::admin::PUSH_MAX_PER_DAY,
        }
    }
}

impl WorkerConfig {
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=4).contains(&self.wave) {
            return Err("worker wave must be 1..=4".into());
        }
        if self.max_feeds_per_tick == 0 || self.max_feeds_per_tick > 10_000 {
            return Err("worker max feeds per tick must be 1..=10000".into());
        }
        if self.max_per_domain == 0 || self.max_per_domain > 256 {
            return Err("worker max per domain must be 1..=256".into());
        }
        if self.lease_ttl_ms < 1_000 || self.lease_ttl_ms > 24 * 3_600_000 {
            return Err("worker lease TTL must be 1s..=24h".into());
        }
        if self.max_sleep_ms == 0 || self.max_sleep_ms > 3_600_000 {
            return Err("worker max sleep must be 1ms..=1h".into());
        }
        if self.push_max_per_hour == 0
            || self.push_max_per_day == 0
            || self.push_max_per_hour > self.push_max_per_day
            || self.push_max_per_day > 10_000
        {
            return Err("push caps must satisfy 1 <= hourly <= daily <= 10000".into());
        }
        Ok(())
    }

    /// Parse from an environment map (the caller supplies
    /// `std::env::vars()` or a fixture). Unknown `NEWS_*` keys and
    /// unparsable values fail closed — a typo must never silently
    /// run with defaults. Non-`NEWS_` keys are ignored (the process
    /// environment is shared).
    pub fn from_env_map<'a, I>(vars: I) -> Result<WorkerConfig, String>
    where
        I: IntoIterator<Item = (&'a str, &'a str)>,
    {
        let mut config = WorkerConfig::default();
        for (key, value) in vars {
            let value = value.trim();
            let parse_usize = |name: &str| -> Result<usize, String> {
                value
                    .parse::<usize>()
                    .map_err(|_| format!("{name} must be a non-negative integer, got {value:?}"))
            };
            match key {
                "NEWS_WORKER_WAVE" => {
                    config.wave = value
                        .parse::<u8>()
                        .map_err(|_| format!("NEWS_WORKER_WAVE must be 1..=4, got {value:?}"))?
                }
                "NEWS_WORKER_MAX_FEEDS_PER_TICK" => {
                    config.max_feeds_per_tick = parse_usize(key)?
                }
                "NEWS_WORKER_MAX_PER_DOMAIN" => config.max_per_domain = parse_usize(key)?,
                "NEWS_WORKER_LEASE_TTL_MS" => {
                    config.lease_ttl_ms = parse_usize(key)? as u128
                }
                "NEWS_WORKER_MAX_SLEEP_MS" => {
                    config.max_sleep_ms = parse_usize(key)? as u128
                }
                "NEWS_PUSH_MAX_PER_HOUR" => config.push_max_per_hour = parse_usize(key)?,
                "NEWS_PUSH_MAX_PER_DAY" => config.push_max_per_day = parse_usize(key)?,
                other if other.starts_with("NEWS_") => {
                    return Err(format!("unknown news config key {other}"));
                }
                _ => {}
            }
        }
        config.validate()?;
        Ok(config)
    }

    pub fn to_json(&self) -> Value {
        json!({
            "wave": self.wave,
            "maxFeedsPerTick": self.max_feeds_per_tick,
            "maxPerDomain": self.max_per_domain,
            "leaseTtlMs": self.lease_ttl_ms,
            "maxSleepMs": self.max_sleep_ms,
            "pushMaxPerHour": self.push_max_per_hour,
            "pushMaxPerDay": self.push_max_per_day,
        })
    }
}

// ---------------------------------------------------------------------------
// Poll tier per feed
// ---------------------------------------------------------------------------

/// Poll tier from pack metadata: breaking categories poll fastest,
/// opportunity/tender feeds hourly, then editorial priority.
pub fn tier_for_feed(feed: &FeedSource) -> PollTier {
    let category = feed.category_key.as_deref().unwrap_or_default().to_ascii_lowercase();
    let source_type = feed.source_type.as_deref().unwrap_or_default().to_ascii_lowercase();
    if category.contains("breaking") || source_type == "official-realtime" {
        return PollTier::Breaking;
    }
    if category.contains("opportunit")
        || category.contains("job")
        || category.contains("tender")
        || matches!(source_type.as_str(), "opportunity" | "opportunity-feed" | "tender" | "tender-feed")
    {
        return PollTier::Opportunity;
    }
    match priority_value(feed.priority.as_deref(), feed.source_type.as_deref()) {
        5 => PollTier::High,
        4 => PollTier::High,
        3 => PollTier::Normal,
        _ => PollTier::Slow,
    }
}

fn tier_rank(tier: PollTier) -> u8 {
    match tier {
        PollTier::Breaking => 0,
        PollTier::High => 1,
        PollTier::Normal => 2,
        PollTier::Slow => 3,
        PollTier::Opportunity => 4,
    }
}

pub fn tier_label(tier: PollTier) -> &'static str {
    match tier {
        PollTier::Breaking => "BREAKING",
        PollTier::High => "HIGH",
        PollTier::Normal => "NORMAL",
        PollTier::Slow => "SLOW",
        PollTier::Opportunity => "OPPORTUNITY",
    }
}

fn domain_of(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or(authority);
    host.split(':').next().unwrap_or(host).to_ascii_lowercase()
}

// ---------------------------------------------------------------------------
// Scheduler
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Lease {
    pub owner: String,
    pub acquired_ms: u128,
    pub expires_ms: u128,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PlannedFeed {
    pub feed_url: String,
    pub title: String,
    pub tier: String,
    pub wave: u8,
    pub domain: String,
    pub next_poll_ms: u128,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct WorkerPlan {
    pub due: Vec<PlannedFeed>,
    pub skipped_not_due: usize,
    pub skipped_wave: usize,
    pub skipped_leased: usize,
    pub skipped_domain_cap: usize,
    pub skipped_budget: usize,
    /// Earliest time anything becomes due (or a lease expires);
    /// `None` when the pack has no schedulable feeds at all.
    pub next_wake_ms: Option<u128>,
}

impl WorkerPlan {
    pub fn to_json(&self) -> Value {
        json!({
            "due": self.due.iter().map(|f| json!({
                "feedUrl": f.feed_url, "title": f.title, "tier": f.tier,
                "wave": f.wave, "domain": f.domain, "nextPollMs": f.next_poll_ms,
            })).collect::<Vec<_>>(),
            "skippedNotDue": self.skipped_not_due,
            "skippedWave": self.skipped_wave,
            "skippedLeased": self.skipped_leased,
            "skippedDomainCap": self.skipped_domain_cap,
            "skippedBudget": self.skipped_budget,
            "nextWakeMs": self.next_wake_ms,
        })
    }
}

#[derive(Debug, Default)]
pub struct WorkerTickReport {
    pub plan: WorkerPlan,
    pub pipeline: PipelineReport,
}

impl WorkerTickReport {
    pub fn to_json(&self) -> Value {
        json!({
            "plan": self.plan.to_json(),
            "feedsTotal": self.pipeline.feeds_total,
            "feedsOk": self.pipeline.feeds_ok,
            "feedsFailed": self.pipeline.feeds_failed,
            "feedsNotModified": self.pipeline.feeds_not_modified,
            "inserted": self.pipeline.totals.inserted,
            "seen": self.pipeline.totals.seen,
            "results": self.pipeline.results.iter().map(|r| json!({
                "feedUrl": r.feed_url, "ok": r.ok, "status": r.status,
                "inserted": r.report.inserted, "error": r.error,
                "nextPollMs": r.next_poll_ms,
            })).collect::<Vec<_>>(),
        })
    }
}

pub struct WorkerScheduler {
    pub config: WorkerConfig,
    pub states: HashMap<String, FeedState>,
    leases: HashMap<String, Lease>,
    breaker: CircuitBreaker,
    limiter: DomainRateLimiter,
}

impl WorkerScheduler {
    pub fn new(config: WorkerConfig) -> Result<WorkerScheduler, String> {
        config.validate()?;
        Ok(WorkerScheduler {
            config,
            states: HashMap::new(),
            leases: HashMap::new(),
            breaker: CircuitBreaker::default(),
            limiter: DomainRateLimiter::default(),
        })
    }

    /// Deterministic tick plan at `now_ms` for `owner`: wave filter,
    /// due filter, live-lease filter, then tier/next-poll/url order,
    /// per-domain cap and tick budget. Planning writes nothing.
    pub fn plan(&self, pack: &FeedPack, owner: &str, now_ms: u128) -> WorkerPlan {
        let mut plan = WorkerPlan::default();
        let mut candidates: Vec<(u8, u128, String, PlannedFeed)> = Vec::new();
        for feed in &pack.feeds {
            let wave = feed_wave(feed);
            if wave > self.config.wave {
                plan.skipped_wave += 1;
                continue;
            }
            let next_poll_ms = self
                .states
                .get(&feed.xml_url)
                .map(|s| s.next_poll_ms)
                .unwrap_or(0);
            if next_poll_ms > now_ms {
                plan.skipped_not_due += 1;
                plan.next_wake_ms = Some(match plan.next_wake_ms {
                    Some(wake) => wake.min(next_poll_ms),
                    None => next_poll_ms,
                });
                continue;
            }
            if let Some(lease) = self.leases.get(&feed.xml_url) {
                if lease.expires_ms > now_ms && lease.owner != owner {
                    plan.skipped_leased += 1;
                    plan.next_wake_ms = Some(match plan.next_wake_ms {
                        Some(wake) => wake.min(lease.expires_ms),
                        None => lease.expires_ms,
                    });
                    continue;
                }
            }
            let tier = tier_for_feed(feed);
            candidates.push((
                tier_rank(tier),
                next_poll_ms,
                feed.xml_url.clone(),
                PlannedFeed {
                    feed_url: feed.xml_url.clone(),
                    title: feed.title.clone(),
                    tier: tier_label(tier).to_string(),
                    wave,
                    domain: domain_of(&feed.xml_url),
                    next_poll_ms,
                },
            ));
        }
        candidates.sort_by(|a, b| (a.0, a.1, &a.2).cmp(&(b.0, b.1, &b.2)));
        let mut per_domain: HashMap<String, usize> = HashMap::new();
        for (_, _, _, planned) in candidates {
            if plan.due.len() >= self.config.max_feeds_per_tick {
                plan.skipped_budget += 1;
                continue;
            }
            let count = per_domain.entry(planned.domain.clone()).or_default();
            if *count >= self.config.max_per_domain {
                plan.skipped_domain_cap += 1;
                continue;
            }
            *count += 1;
            plan.due.push(planned);
        }
        if !plan.due.is_empty() {
            plan.next_wake_ms = Some(now_ms);
        }
        plan
    }

    /// Acquire (or renew, same owner) a feed lease. False when a
    /// live lease belongs to another owner.
    pub fn acquire_lease(&mut self, feed_url: &str, owner: &str, now_ms: u128) -> bool {
        if let Some(lease) = self.leases.get(feed_url) {
            if lease.expires_ms > now_ms && lease.owner != owner {
                return false;
            }
        }
        self.leases.insert(
            feed_url.to_string(),
            Lease {
                owner: owner.to_string(),
                acquired_ms: now_ms,
                expires_ms: now_ms + self.config.lease_ttl_ms,
            },
        );
        true
    }

    pub fn release_lease(&mut self, feed_url: &str, owner: &str) -> bool {
        match self.leases.get(feed_url) {
            Some(lease) if lease.owner == owner => {
                self.leases.remove(feed_url);
                true
            }
            _ => false,
        }
    }

    pub fn active_leases(&self, now_ms: u128) -> usize {
        self.leases.values().filter(|l| l.expires_ms > now_ms).count()
    }

    /// One worker tick: plan, lease each due feed, fetch through the
    /// production tracked pipeline (shared breaker/limiter, per-feed
    /// tier), release every lease even on failure. A feed that
    /// cannot be leased at execution time is skipped, never fetched
    /// twice.
    pub fn tick(
        &mut self,
        db: &mut NewsDb,
        pack: &FeedPack,
        opts: &FetchOptions,
        retry: &RetryPolicy,
        owner: &str,
        now_ms: u128,
    ) -> WorkerTickReport {
        let plan = self.plan(pack, owner, now_ms);
        let mut pipeline = PipelineReport::default();
        for planned in &plan.due {
            let Some(feed) = pack.feeds.iter().find(|f| f.xml_url == planned.feed_url) else {
                continue;
            };
            if !self.acquire_lease(&planned.feed_url, owner, now_ms) {
                pipeline.feeds_skipped_not_due += 1;
                continue;
            }
            let meta = FeedMeta {
                source_name: feed.title.clone(),
                category_key: feed.category_key.clone(),
                language: feed.language.clone(),
                scope: feed.scope.clone(),
                feed_url: feed.xml_url.clone(),
                priority: priority_value(feed.priority.as_deref(), feed.source_type.as_deref()),
                official_realtime: feed
                    .source_type
                    .as_deref()
                    .is_some_and(|t| t.eq_ignore_ascii_case("official-realtime")),
            };
            let tier = tier_for_feed(feed);
            let state = self
                .states
                .entry(feed.xml_url.clone())
                .or_insert_with(|| FeedState::new(&feed.xml_url));
            let result: FeedRunResult = ingest_url_tracked(
                db,
                &feed.xml_url,
                &meta,
                opts,
                state,
                tier,
                retry,
                &mut self.breaker,
                &mut self.limiter,
                now_ms,
            );
            self.release_lease(&planned.feed_url, owner);
            pipeline.feeds_total += 1;
            if result.ok {
                pipeline.feeds_ok += 1;
                if result.not_modified {
                    pipeline.feeds_not_modified += 1;
                }
            } else {
                pipeline.feeds_failed += 1;
            }
            pipeline.totals.seen += result.report.seen;
            pipeline.totals.inserted += result.report.inserted;
            pipeline.totals.duplicates_url += result.report.duplicates_url;
            pipeline.totals.duplicates_title += result.report.duplicates_title;
            pipeline.totals.duplicates_guid += result.report.duplicates_guid;
            pipeline.totals.rejected += result.report.rejected;
            pipeline.totals.clustered += result.report.clustered;
            pipeline.totals.clustered_body += result.report.clustered_body;
            pipeline.totals.breaking_flagged += result.report.breaking_flagged;
            pipeline.results.push(result);
        }
        WorkerTickReport { plan, pipeline }
    }

    /// Bounded run loop: tick, sleep until the next wake (capped by
    /// `max_sleep_ms`), repeat until `stop` is set or `max_ticks`
    /// ticks ran. Clock and sleep are injected, so tests drive the
    /// exact loop with no real waiting; the binary passes the real
    /// clock and `std::thread::sleep`. Returns ticks executed.
    #[allow(clippy::too_many_arguments)]
    pub fn run_loop<F, S>(
        &mut self,
        db: &mut NewsDb,
        pack: &FeedPack,
        opts: &FetchOptions,
        retry: &RetryPolicy,
        owner: &str,
        stop: &AtomicBool,
        max_ticks: usize,
        mut clock: F,
        mut sleep: S,
    ) -> Vec<WorkerTickReport>
    where
        F: FnMut() -> u128,
        S: FnMut(Duration),
    {
        let mut reports = Vec::new();
        while reports.len() < max_ticks && !stop.load(Ordering::Relaxed) {
            let now_ms = clock();
            let report = self.tick(db, pack, opts, retry, owner, now_ms);
            let wake = report.plan.next_wake_ms;
            reports.push(report);
            if reports.len() >= max_ticks || stop.load(Ordering::Relaxed) {
                break;
            }
            // Sleep until the next due feed, but never longer than
            // the cap (config/pack changes are picked up promptly)
            // and never zero (a due-but-budgeted backlog still
            // yields instead of busy-spinning).
            let until_wake = wake.map(|w| w.saturating_sub(now_ms)).unwrap_or(self.config.max_sleep_ms);
            let sleep_ms = until_wake.clamp(1, self.config.max_sleep_ms);
            sleep(Duration::from_millis(sleep_ms as u64));
        }
        reports
    }

    /// Persist feed states (validators/health/next-poll) as JSON.
    /// Leases are excluded by design (see module docs).
    pub fn states_to_json(&self) -> Result<String, String> {
        let mut states: Vec<&FeedState> = self.states.values().collect();
        states.sort_by(|a, b| a.feed_url.cmp(&b.feed_url));
        serde_json::to_string(&states).map_err(|e| format!("worker states encode: {e}"))
    }

    pub fn states_from_json(&mut self, text: &str) -> Result<usize, String> {
        if text.len() > 64 * 1024 * 1024 {
            return Err("worker states JSON is too large".into());
        }
        let states: Vec<FeedState> =
            serde_json::from_str(text).map_err(|e| format!("worker states decode: {e}"))?;
        if states.len() > 100_000 {
            return Err("worker states has too many feeds".into());
        }
        let mut restored: HashMap<String, FeedState> = HashMap::new();
        for state in states {
            if state.feed_url.trim().is_empty()
                || restored.insert(state.feed_url.clone(), state).is_some()
            {
                return Err("worker states has an empty or duplicate feed URL".into());
            }
        }
        let count = restored.len();
        self.states = restored;
        Ok(count)
    }

    /// Scheduler status for the console/dashboard data API.
    pub fn status_json(&self, pack: &FeedPack, now_ms: u128) -> Value {
        let plan = self.plan(pack, "status", now_ms);
        json!({
            "config": self.config.to_json(),
            "trackedFeeds": self.states.len(),
            "activeLeases": self.active_leases(now_ms),
            "dueNow": plan.due.len(),
            "nextWakeMs": plan.next_wake_ms,
            "plan": plan.to_json(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opml::parse_opml;

    fn pack() -> FeedPack {
        parse_opml(
            r#"<opml><body>
            <outline text="Breaking" categoryKey="world-breaking">
              <outline text="Wire" xmlUrl="https://wire.example/feed.xml" language="en" scope="global" sourceType="official-realtime"/>
            </outline>
            <outline text="Direct" categoryKey="afghanistan-direct-news">
              <outline text="Direct A" xmlUrl="https://a.example/feed.xml" language="fa" scope="afghanistan" sourceType="validated-direct"/>
              <outline text="Direct B" xmlUrl="https://a.example/other.xml" language="fa" scope="afghanistan" sourceType="validated-direct"/>
              <outline text="Direct C" xmlUrl="https://a.example/third.xml" language="fa" scope="afghanistan" sourceType="validated-direct"/>
            </outline>
            <outline text="Search" categoryKey="afghanistan-search">
              <outline text="Long tail" xmlUrl="https://search.example/feed.xml" sourceType="aggregator-search" priority="low"/>
            </outline>
            </body></opml>"#,
        )
    }

    #[test]
    fn config_env_fail_closed() {
        let config = WorkerConfig::from_env_map([
            ("NEWS_WORKER_WAVE", "2"),
            ("NEWS_WORKER_MAX_FEEDS_PER_TICK", "10"),
            ("PATH", "/usr/bin"),
        ])
        .unwrap();
        assert_eq!(config.wave, 2);
        assert_eq!(config.max_feeds_per_tick, 10);
        assert!(WorkerConfig::from_env_map([("NEWS_WORKER_WAVE", "9")]).is_err());
        assert!(WorkerConfig::from_env_map([("NEWS_WORKER_WAVE", "soon")]).is_err());
        assert!(WorkerConfig::from_env_map([("NEWS_TYPO_KEY", "1")]).is_err());
        assert!(WorkerConfig::from_env_map([
            ("NEWS_PUSH_MAX_PER_HOUR", "50"),
            ("NEWS_PUSH_MAX_PER_DAY", "40"),
        ])
        .is_err());
    }

    #[test]
    fn plan_wave_tier_domain_cap_and_leases() {
        let pack = pack();
        let mut scheduler = WorkerScheduler::new(WorkerConfig {
            wave: 1,
            max_per_domain: 2,
            ..Default::default()
        })
        .unwrap();
        let plan = scheduler.plan(&pack, "worker-1", 1_000);
        // Wave 1: wire + 3 direct; long-tail search feed is wave 4.
        assert_eq!(plan.skipped_wave, 1);
        // Domain cap 2 drops the third a.example feed.
        assert_eq!(plan.skipped_domain_cap, 1);
        assert_eq!(plan.due.len(), 3);
        // Breaking tier first.
        assert_eq!(plan.due[0].tier, "BREAKING");
        assert_eq!(plan.next_wake_ms, Some(1_000));

        // A live lease held by another owner hides the feed; the
        // owner itself still sees it; expiry reclaims it.
        assert!(scheduler.acquire_lease("https://wire.example/feed.xml", "other", 1_000));
        let plan = scheduler.plan(&pack, "worker-1", 2_000);
        assert_eq!(plan.skipped_leased, 1);
        assert!(!plan.due.iter().any(|f| f.domain == "wire.example"));
        assert_eq!(scheduler.plan(&pack, "other", 2_000).skipped_leased, 0);
        let later = 1_000 + scheduler.config.lease_ttl_ms + 1;
        assert_eq!(scheduler.plan(&pack, "worker-1", later).skipped_leased, 0);
        assert!(!scheduler.release_lease("https://wire.example/feed.xml", "worker-1"));
        assert!(scheduler.release_lease("https://wire.example/feed.xml", "other"));

        // Not-due state defers with an exact wake time.
        let mut state = FeedState::new("https://a.example/feed.xml");
        state.next_poll_ms = 999_000;
        scheduler.states.insert(state.feed_url.clone(), state);
        let plan = scheduler.plan(&pack, "worker-1", 2_000);
        assert_eq!(plan.skipped_not_due, 1);
        // Budget cap.
        let mut small = WorkerScheduler::new(WorkerConfig {
            max_feeds_per_tick: 1,
            ..Default::default()
        })
        .unwrap();
        small.states = scheduler.states.clone();
        let plan = small.plan(&pack, "worker-1", 2_000);
        assert_eq!(plan.due.len(), 1);
        assert!(plan.skipped_budget >= 1);
    }

    #[test]
    fn tick_and_loop_over_loopback_feed() {
        // Real tick through the tracked pipeline against a loopback
        // fixture feed (allow_private is the test-only escape hatch).
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let Ok((mut stream, _)) = listener.accept() else { break };
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                let body = r#"<?xml version="1.0"?><rss version="2.0"><channel>
                  <title>Fixture</title>
                  <item><title>Kabul road reopened after repairs</title>
                    <link>https://a.example/story/1</link>
                    <description>Road summary</description><guid>s-1</guid></item>
                </channel></rss>"#;
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/rss+xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                );
            }
        });
        let feed_url = format!("http://127.0.0.1:{port}/feed.xml");
        let pack = parse_opml(&format!(
            r#"<opml><body><outline text="F" categoryKey="afghanistan-direct-news">
              <outline text="Fixture" xmlUrl="{feed_url}" language="en" scope="afghanistan" sourceType="validated-direct"/>
            </outline></body></opml>"#
        ));
        let opts = FetchOptions { allow_private: true, env_proxy: false, ..Default::default() };
        let retry = RetryPolicy { max_attempts: 1, ..Default::default() };
        let mut scheduler = WorkerScheduler::new(WorkerConfig::default()).unwrap();
        let mut db = NewsDb::new();
        let now = 1_700_000_000_000u128;
        let report = scheduler.tick(&mut db, &pack, &opts, &retry, "worker-1", now);
        assert_eq!(report.pipeline.feeds_ok, 1, "{:?}", report.to_json());
        assert_eq!(report.pipeline.totals.inserted, 1);
        assert_eq!(db.len(), 1);
        assert_eq!(scheduler.active_leases(now), 0, "lease released after tick");
        // Second tick at the same instant: not due, nothing fetched.
        let report = scheduler.tick(&mut db, &pack, &opts, &retry, "worker-1", now);
        assert_eq!(report.plan.skipped_not_due, 1);
        assert_eq!(report.pipeline.feeds_total, 0);
        assert!(report.plan.next_wake_ms.unwrap() > now);

        // Bounded loop with injected clock/sleep: 2 ticks, 1 sleep.
        let stop = AtomicBool::new(false);
        let mut clock_now = now;
        let mut sleeps: Vec<Duration> = Vec::new();
        let reports = scheduler.run_loop(
            &mut db,
            &pack,
            &opts,
            &retry,
            "worker-1",
            &stop,
            2,
            || {
                clock_now += 1;
                clock_now
            },
            |d| sleeps.push(d),
        );
        assert_eq!(reports.len(), 2);
        assert_eq!(sleeps.len(), 1);
        assert!(sleeps[0] <= Duration::from_millis(scheduler.config.max_sleep_ms as u64));
        // Stop flag ends the loop immediately.
        stop.store(true, Ordering::Relaxed);
        let reports = scheduler.run_loop(
            &mut db, &pack, &opts, &retry, "worker-1", &stop, 5, || now, |_| {},
        );
        assert!(reports.is_empty());
        drop(server);

        // State persistence round-trip; corrupt/duplicate refused.
        let json_text = scheduler.states_to_json().unwrap();
        let mut restored = WorkerScheduler::new(WorkerConfig::default()).unwrap();
        assert_eq!(restored.states_from_json(&json_text).unwrap(), 1);
        assert!(restored.states_from_json("[{\"feed_url\":\"\"}]").is_err());
        assert!(restored.states_from_json("not json").is_err());
    }
}
