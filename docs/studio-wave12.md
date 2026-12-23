# Video studio depth -- wave 12, lane 5

Local only, version v0.1. Builds on `docs/studio-wave11.md` (same
ownership: `crates/media/**`; HTTP wiring stays the integration
lane's job, shapes below are the contract). FFmpeg/libass/flite are
engines, labelled as such; everything else is native Rust. Blender
is not installed on this machine and is not used or claimed.

## What was added

| Area | Module | Summary |
|---|---|---|
| Templates 10 -> 16 | `studio_render.rs`, `studio_gallery.rs` | New: documentary, sports-highlight, cooking-recipe, travel-guide, business-pitch, lyric-video (new categories film/sports/lifestyle/business/music). Every template now also carries a suggested `caption_style_id`; gallery search also matches category and caption style; preview caption safe-zone follows the suggested style's position. |
| Draft preset | `studio_render.rs` | `shorts-540` (540x960, 24 fps, low bitrate) for fast preview renders; presets 6 -> 7. |
| Caption styling/positioning | `studio_subtitle.rs` | 8 named styles (classic, bold-yellow, boxed-news, minimal, large-accessible, top-banner, center-quote, corner-tag): font, size scale, primary/outline/back colours + alpha, bold/italic, outline, shadow, boxed vs outline border, uppercase, 9 positions (ASS alignment 1-9), vertical margin fraction, horizontal margin. `to_ass_styled` validates and refuses invalid styles; `to_ass` is the classic style unchanged. |
| Render wiring | `studio_render.rs` | `RenderOptions.caption_style_id` (serde-default `classic`, old JSON loads), unknown style refused before any ffmpeg run; `RenderReport.caption_style_id`. |
| Queue robustness | `studio_queue.rs` | Per-job caption style + `max_attempts` (1..=5) with automatic retry inside the budget (only the final outcome is reported, `last_error` kept); pause/resume (running job finishes, no new starts); `set_priority` (queued only); `remove_job` (terminal only); bulk cancel-queued / retry-finished; `recover_interrupted` + `repair` on `load` (running -> queued after restart, missing/orphan state fixed, progress clamped, id sequence repaired); snapshot adds `paused`, per-job `caption_style_id`, `max_attempts`, `last_error`, `updated_unix`, `elapsed_secs`, `eta_secs`. Old queue JSON loads with defaults. |
| Asset search/tags | `studio_assets.rs` | `AssetSearch`: multi-token AND query with `tag:`/`kind:`/`ext:` tokens, kinds, tags_all/any/none, size and added-time ranges, 6 sort orders, limit/offset with total-before-pagination; `tag_counts`, `rename_tag` (merge-safe), `delete_tag`, `untagged`, `recently_added`, `stats_json` (per-kind count/bytes, untagged, duplicate groups, tag counts); `validate_tag`. `list_json` gains `tag_counts`. |
| API shapes | `studio_api.rs` | `caption_styles_response`; enqueue accepts `caption_style_id` (defaults to the template's suggested style) and `max_attempts`; job `remove` action, `job_priority_request`, `queue_action_request` (pause/resume/cancel-queued/retry-finished/clear-finished), `assets_search_response`, `asset_tag_request` (rename/delete). |

## Caption styles

| id | Position | Look |
|---|---|---|
| `classic` | bottom-center | White bold, black outline (wave-11 default, unchanged) |
| `bold-yellow` | bottom-center, raised | Large yellow uppercase, thick outline (vertical shorts) |
| `boxed-news` | bottom-center | White on translucent black box, lower third |
| `minimal` | bottom-center, low | Smaller regular weight, thin outline |
| `large-accessible` | bottom-center, raised clear | Extra-large, thick outline |
| `top-banner` | top-center | Boxed, clear of bottom platform overlays |
| `center-quote` | middle-center | Italic centred (quote/lyric) |
| `corner-tag` | bottom-left | Small boxed corner captions |

Template defaults: news/product-demo/cooking-recipe/business-pitch ->
boxed-news; promo/social-short/listicle/sports-highlight ->
bold-yellow; quote/lyric-video -> center-quote; announcement ->
top-banner; interview/documentary -> minimal; tutorial/explainer/
travel-guide -> classic.

## Endpoints for the frontend lane (additions)

| Route | Handler (`studio_api`) | Notes |
|---|---|---|
| `GET /admin/studio/caption-styles` | `caption_styles_response` | 8 styles with position/look fields |
| `POST /admin/studio/jobs` | `enqueue_job_request` | Body adds optional `caption_style_id`, `max_attempts` (1..=5) |
| `POST /admin/studio/jobs/{id}/remove` | `job_action_request(.., "remove")` | Terminal jobs only |
| `POST /admin/studio/jobs/{id}/priority` | `job_priority_request` | `{priority}` -100..=100, queued only |
| `POST /admin/studio/jobs/pause` etc. | `queue_action_request` | pause/resume/cancel-queued/retry-finished/clear-finished; response is the snapshot plus `affected` |
| `POST /admin/studio/assets/search` | `assets_search_response` | `AssetSearch` JSON; response adds `total_matches` + `stats` |
| `POST /admin/studio/assets/tags/rename` / `.../delete` | `asset_tag_request` | `{old,new}` / `{tag}` |

Job snapshot additions are additive; existing pollers keep working.
`eta_secs` is null unless running with 1% < progress < 100%.

## Native vs engine-driven (wave-12 additions)

| Operation | Native Rust | Engine |
|---|---|---|
| Template metadata, suggested caption style, gallery search/previews | yes | -- |
| Caption style definition, validation, ASS generation (position/colour/box) | yes `studio_subtitle` | libass rasterises burned captions |
| Queue pause/retry-budget/recovery/priority/bulk ops, ETA | yes `studio_queue` | -- |
| Asset advanced search, tag counts/rename/delete, stats | yes `studio_assets` | -- |
| Video/audio encode, concat, soft-subtitle mux | -- | ffmpeg libx264/AAC/mov_text |
| Speech synthesis | tone fallback only | flite here; Piper/espeak-ng seams from wave 11 |

## Evidence

`evidence/studio-wave12/` (runner:
`crates/media/src/bin/studio_wave12_evidence.rs`): one new real
short vertical video end to end at the small draft preset, queue
final state (done/failed-after-retry/cancelled) with polled
progress samples, gallery + previews for the six new templates,
caption styles, frame check, asset search/stats, ffprobe. See
`evidence/studio-wave12/RESULTS.md` for the measured numbers.

## Unproven / limits

- Caption styles are verified as generated ASS + one burned style
  (boxed-news) in the evidence video; the other seven styles are
  unit-tested at ASS level, not each burned into a video.
- Automatic retry re-runs the whole job; there is no per-scene
  resume or backoff delay yet.
- ETA is a linear extrapolation from elapsed/progress; it is an
  estimate for the UI, not a guarantee.
- Piper/espeak-ng, Windows, and Blender remain unproven as in
  wave 11 (not installed here).
