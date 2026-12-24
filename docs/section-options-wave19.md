# Section options, wave 19: website, news, telegram

Typed option registries for three sections. Each section owns one new
module and one `pub mod options;` export:

| Section | Module | Options | Implemented | Registry-only | Presets |
| --- | --- | ---: | ---: | ---: | ---: |
| Website | `crates/website/src/options.rs` | 75 | 54 | 21 | 5 |
| News | `crates/news/src/options.rs` | 84 | 65 | 19 | 5 |
| Telegram | `crates/telegram/src/options.rs` | 83 | 72 | 11 | 5 |
| **Total** | | **242** | **191** | **51** | **15** |

## What "implemented" means here (honest counts)

- **Implemented**: the value is wired in the options module to an
  existing type or decision function, named in the spec's `wired_to`
  field. Examples: `OptionSet::to_chat_options`,
  `to_browser_options`, `to_worker_config`, `to_fetch_options`,
  `to_article_query`, `to_reader_settings`, `to_ingest_config`,
  `rule_templates`, `schedule_templates`, gate/push/moderation
  decisions. A test proves the produced values pass the existing
  type's own validation where one exists.
- **Registry-only**: validated, stored, preset-able and shown in
  `registry_json`, but no runtime consumer reads it yet. These are
  listed per section below so nobody mistakes them for working
  switches. Several are deliberate invariants (single browser, never
  bypass verification, official reporting route, human confirmation)
  recorded as options so a settings UI can display them as locked
  facts; setting them changes nothing by design.

Implemented here does **not** claim the frontend, CLI or runtime
already consumes the options module. Wiring the settings UI and the
call sites to `OptionSet` is the next step; the data APIs they will
call now exist and are tested.

## Shared engine (same shape in all three crates)

Each module is self-contained (no new dependency, no core change):

- `registry()` / `spec(id)` / `groups()` / `by_group(group)` /
  `search(query)` / `counts()` — inventory with honest
  implemented vs registry-only counts.
- `OptionSpec`: id (`group.name`), group, label, help, kind
  (bool / int / text / choice), default, int bounds, choice list,
  text length cap, `implemented`, `wired_to`, `restart_required`.
  Fractions are scaled integers (percent, minutes) so values stay
  exact.
- `OptionSet::defaults()`, `from_preset(name)`, atomic `set`
  (unknown id, wrong type, out-of-range, bad choice and cross-field
  violations are refused and the old value stays), `set_many` for
  atomic multi-option changes that pass through an invalid
  intermediate state (polling to webhook), `reset`, `reset_group`,
  `merge_overlay`, `diff`, `validate`.
- Cross-field rules per section (examples below).
- Storage JSON: `{schema, section, values}` with only non-default
  values; parsing fails closed on unknown ids, wrong section or
  schema, and oversize documents. A bare `{id: value}` object is
  also accepted.
- `OptionProfiles`: named profiles (add, duplicate, rename, remove,
  active profile, JSON round-trip), names restricted to plain labels,
  at most 64 profiles.
- `registry_json()`: full registry with defaults, current values,
  bounds, choices and wiring, ready for a settings UI.
- Error text names the option and the rule, never the supplied text
  value.

## Website (75: sites 13, models 13, session 15, gates 10, extraction 12, monitor 12)

Presets: `balanced`, `guest_fast`, `careful_gates`, `deep_research`,
`quiet_monitor`.

Wired highlights:

- Sites: per-site enable flags, default site, fallback order.
  Enabled is not dispatchable: `dispatch_allowed` still refuses
  unmapped sites through `drivers::require_mapped`, so enabling
  Arena/G4F/etc. cannot mint dispatch.
- Models: preferred Duck.ai/Gemma labels with placeholder rejection,
  reviewed DeepSeek toggle mode, Arena `Chat`+`Text`/`Code`
  catalogue scope (any other mode refused), model-list cap, router
  label allow/warn/reject via `identity::classify_label`.
- Session: debug port, channel, executable path (absolute only),
  browser/turn timeouts, conversation caps, captcha wait, composer
  and reply timeouts into `ChatOptions`/`BrowserOptions`; account
  slots capped by `accounts::MAX_ACCOUNTS_PER_SITE`; cookie-import
  gate (off by default).
- Gates: captcha / login / quota / Terms policies into
  `gate_decision`, including try-next-site over enabled+mapped
  fallbacks; retry allowance; quota/blocked cooldowns. No option
  bypasses verification, accepts Terms or automates sign-in.
- Extraction: stable-text window that may lengthen but never shorten
  a reviewed per-site window, reply trimming/markdown strip/length
  cap, minimum reply length, error-banner rejection, evidence dir.
- Monitor: enable, minimum severity, event cap, retention cutoffs,
  prompt/reply text privacy switches (off by default), URL
  redaction through `one_browser::sanitize_url`.

Cross-field rules: fallback ids known and unique; executable path
absolute; reply timeout at least composer timeout; Arena mode
exactly `Chat`; try-next-site needs two fallback sites.

Registry-only (21): `sites.allow_unmapped_dispatch`,
`sites.close_tab_after_turn`, `models.preferred_arena`,
`models.discovery_on_start`, `models.cache_ttl_minutes`,
`models.dedupe_labels`, `models.selection_timeout_secs`,
`session.persist_profile`, `session.single_browser_enforced`,
`session.idle_tab_close_minutes`, `gates.never_bypass_verification`,
`gates.notify_on_gate`, `extraction.poll_interval_ms`,
`extraction.include_citations`, `extraction.completion_strategy`,
`extraction.save_screenshot_on_failure`,
`extraction.save_network_evidence`,
`monitor.health_check_interval_minutes`, `monitor.doctor_on_start`,
`monitor.export_format`, `monitor.alert_on_repeated_failure_count`.

## News (84: sources 22, cluster 12, editorial 20, alerts 14, reader 16)

Presets: `balanced`, `breaking_fast`, `low_bandwidth`,
`editorial_strict`, `reader_calm`.

Wired highlights:

- Sources: activation wave, tick/domain caps, lease and sleep into
  `WorkerConfig` (its `validate` passes in tests); timeout, size,
  redirects, downgrade, environment proxy and user agent into
  `FetchOptions` with `allow_private` hard-coded false — the SSRF
  guard is deliberately not an option; conditional-GET validators;
  retry policy with optional jitter seed; pack filtering by
  priority/language/scope, import dedup and OPML cap.
- Cluster: enable switch plus candidate Hamming and confirm
  Jaccard/containment thresholds. `same_story` is the parameterized
  form of `simhash::same_story_gate`; a grid test proves the default
  thresholds reproduce the existing gate exactly. Source-diversity
  ranking and trending window/limit are wired too.
- Editorial: sort, page limit, hidden/unpublished/breaking/image/
  featured/language/category/province filters into `ArticleQuery`
  (unknown category/province ids refused); full-text extraction
  switch, minimum words and selector rules validated with
  `extract::parse_selector`; breaking per-run cap and minimum-source
  floor on top of `pipeline::decide_breaking` (official realtime
  sources exempt from the floor).
- Alerts: push master switch, hourly/daily caps (also carried into
  `WorkerConfig`), breaking-only, quiet hours across midnight,
  minimum breaking score, topic/province follows, cooldown — one
  deterministic `push_decision`.
- Reader: language, theme, text scale, data saver, cache budget,
  server URL (HTTPS, loopback HTTP only), topics and followed
  province into `ReaderSettings` (its `validate` passes in tests)
  and `ReaderState`; image policy where data saver always wins;
  offline saved-only cache ids.

Cross-field rules: hourly push cap not above daily; quiet start
differs from end; retry base not above retry cap; known
category/province ids; valid extraction selectors; valid reader
server URL; source languages within fa/ps/en.

Registry-only (19): `sources.proxy_mode` (an explicit proxy value
is credential-bearing and is never stored in options),
`cluster.min_distinct_tokens`, `cluster.window_hours`,
`cluster.max_cluster_size`, `cluster.cross_language`,
`cluster.require_same_province`, `editorial.extract_max_html_mib`,
`editorial.auto_classify`, `editorial.review_required_for_manual`,
`editorial.max_title_chars`, `editorial.max_summary_chars`,
`alerts.fcm_enabled`, `alerts.digest_enabled`, `alerts.digest_hour`,
`reader.auto_sync_minutes`, `reader.font_family`,
`reader.line_height_percent`, `reader.reduce_motion`,
`reader.notifications_enabled`.

## Telegram (83: automation 19, analytics 14, moderation 18, reporting 14, schedules 18)

Presets: `balanced`, `strict_antispam`, `review_first`,
`quiet_community`, `analytics_digest`.

Wired highlights:

- Automation: master switch, dry-run mode, keyword/link/flood/
  spam-score thresholds and default action generate real
  `automation::Rule` templates that pass `Rule::validate`; restrict
  and ban stay proposals. Rule/keyword caps, warn escalation,
  review SLA, poll timeout, dedup retention and new-member window
  into `IngestConfig`; polling vs webhook source. The bot token is
  never an option: `token_source` only names where it is read from,
  and token-like text in keywords, welcome text or announcement
  text is refused.
- Analytics: retention/member-history/poll caps clamped to the
  analytics hard caps, trend window, digest enable and UTC hour,
  digest section list, export format, timezone offset conversion.
  Top contributors stays registry-only: the Bot API exposes no
  member list to rank and none is fabricated.
- Moderation: flag threshold over `SpamScore`, new-member link
  policy, duplicate and flood decisions, send-rate limiter values,
  backoff policy, media caption/silent/spoiler into
  `SendMediaOptions`. Human confirmation for destructive actions is
  an invariant, not a switch.
- Reporting: evidence readiness on top of bundle completeness
  (minimum items, item cap, optional message-link requirement),
  evidence text cap, duplicate-case check through
  `reporting::find_duplicates`, scam-phrase flagging and flag
  threshold, case SLA and retention. Ready never means a ban;
  Telegram decides through its official route only.
- Schedules: announcement text/hour/weekday, analytics digest and
  member-count snapshot generate real `schedule::ScheduleRule`
  templates that pass `ScheduleRule::validate`; pin rule builder;
  rule/occurrence caps; minimum send interval floored at the hourly
  `MIN_SEND_INTERVAL_SECS`; approval TTL; catch-up-once, per-rule
  occurrence cap, expiry and quiet hours. Occurrences only ever
  propose; a human approves each send.

Cross-field rules: polling and webhook cannot both be on (Telegram
answers 409) and one must be on; backoff cap at least base; quiet
start differs from end; minimum evidence not above maximum; no
bot-token-like text in keyword/welcome/announcement options; keyword
count and length caps.

Registry-only (11): `automation.review_queue_max`,
`analytics.anomaly_sensitivity`, `analytics.include_top_contributors`,
`moderation.human_confirmation_required`,
`moderation.join_request_policy`, `moderation.welcome_message_enabled`,
`moderation.welcome_message_text`, `reporting.official_route_only`,
`reporting.export_bundle_format`, `reporting.redact_tokens_in_export`,
`reporting.notify_on_case_update`.

## Tests

Each module carries registry-integrity tests (unique ids, valid
defaults, implemented implies wired, counts add up), defaults and
every preset validate, atomic rejection of unknown/wrong-type/
out-of-range values, JSON diff round-trip, profile CRUD and JSON,
search/groups/registry JSON, plus wired-conversion tests against
the existing types named above.

Run with:

```sh
cargo test -j2 -p unified-website options::
cargo test -j2 -p unified-news options::
cargo test -j2 -p unified-telegram options::
```

Not proven by this wave: settings-UI consumption, runtime call sites
reading `OptionSet`, live websites, live Telegram, and real push
delivery. Those remain exactly as proven or unproven as before; this
wave adds the typed option layer and its data APIs only.
