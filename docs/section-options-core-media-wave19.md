# Wave 19 section options — media + core + orchestration

Typed option registries for the media section and the core/orchestration
section: inventory, presets and validation. English only, no push.

## Files owned by this lane

- `crates/media/src/options.rs` (new) + `pub mod options;` and one
  `options` entry in `media_doctor()` in `crates/media/src/lib.rs`
- `crates/core/src/options.rs` (new) + `pub mod options;` in
  `crates/core/src/lib.rs`
- this document

The agent-video lane's `agent_video.rs` was not touched. The small
registry engine is duplicated in the two crates on purpose: the media
crate does not depend on the core crate, and this lane did not own
either `Cargo.toml`.

## Honest counts

Registry entries defined and validated here — **not** a claim that
every option is already consumed by a UI or engine path. Wiring each
option into its consumer is separate work; the registry is the typed
contract that wiring can be checked against.

| Registry | Options | Groups | Presets |
|---|---|---|---|
| media | 144 (24 per group) | studio, render, audio, captions, templates, qc | 8 |
| core | 144 (18 per group) | config, monitor, security, update, backup, scheduling, agent, orchestration | 8 |
| total | **288** | 14 | **16** |

By kind — media: 53 bool, 30 int, 28 float, 24 choice, 9 text
(12 advanced). Core: 76 bool, 41 int, 1 float, 21 choice, 5 text
(8 advanced, 1 sensitive).

## What each option carries

`OptionDef { id, group, label, description, kind, default, min, max,
choices, unit, advanced, sensitive }` — id is `group.name`, group is
derived from the id prefix so the two can never disagree. Values are
`OptValue::{Bool, Int, Float, Text}` (untagged JSON scalars).

API (same shape in both crates):

- `all_options()`, `options_in_group()`, `find_option()`, `groups()`,
  `count_by_group()`, `search_options(query)` (id/label/description)
- `defaults()` — the full default map
- `validate_options(pairs)` / `validate_options_json(value)` — merges
  over defaults, collects **every** error: unknown id, duplicate id,
  wrong type, out-of-range number, unknown choice, over-long or
  control-character text, `#rrggbb` colour shape for `*_color`, URL
  scheme for `*_url`, then cross-field rules. An int literal is
  accepted (and coerced) for a float option.
- `presets()`, `apply_preset(id, overrides)` — overrides win over
  preset values without counting as duplicates; result is validated.
- `diff_from_defaults(map)` — changed entries only; sensitive values
  redacted as `<redacted>`.
- `schema_json()` — UI/agent-facing inventory; `options_summary()` —
  counts by group, advanced/sensitive counts, preset ids, and the
  honesty note above.

## Grounding in existing surfaces

Defaults and choices mirror what already exists where it exists, so
the registry describes the real product rather than inventing one:

- Media: render preset ids, template ids (28 kinds) and
  `RenderOptions` toggles from `studio_render`; caption style ids,
  positions and ranges (font scale 0.5–2.5, margin fraction 0–0.45,
  outline/shadow/margin caps) from `studio_subtitle`; music-bed ids
  and ducking defaults/ranges (−14 dB gain, 9 dB duck, −38 dBFS
  threshold, attack/release) from `studio_native`.
- Core: gateway port 8787 and `same_priority_rotation` from `Config`,
  TLS port 8788 from `TlsConfig`, the one unified bug monitor,
  update verify/notify/progress expectations, and the settled
  agent/orchestration rules (ask before publishing, no silent model
  switching, honest counts, file-ownership lanes, batched approvals,
  continue while away). No secret values are options: keys stay in
  the secure vault; the single sensitive entry is
  `monitor.webhook_url`, redacted in diffs.

## Cross-field rules

Media (11): even width/height for h264/h265; karaoke needs burn-in;
enabled captions must go somewhere (burn-in or soft track); a music
bed needs ducking; very loud target needs a −1 dBTP ceiling;
`min_cue_ms ≤ max_cue_ms`; QC strict/blocking need QC enabled; an
enabled logo needs opacity > 0; webm needs vp9/av1; HDR needs
h265/av1.

Core (13): non-loopback bind needs auth; LAN access needs a
non-loopback bind; HTTPS needs a certificate source; requiring a
client certificate needs mTLS; TLS port ≠ HTTP port; auto
download/install need auto-check; encrypted backup needs backups on;
secrets only in encrypted backups; webhook alerts need a URL; quiet
hours need distinct start/end; parallel tools bounded by worker
capacity; a delayed startup needs a non-zero update-check delay;
full-access still asks before publishing.

## Presets

Media: `youtube-news`, `vertical-short`, `accessible`, `draft-fast`,
`podcast-clip`, `documentary`, `low-bandwidth`, `silent-autoplay`.
Core: `local-safe-default`, `hardened-server`, `quiet-background`,
`developer`, `always-on-monitor`, `minimal-footprint`, `team-shared`,
`cautious-agent`. Every preset is applied and validated in tests,
including that each preset value lands in the resulting map.

## Tests

`cargo test -j2 -p unified-core -p unified-media options::` —
6 tests per crate, 12 total, all passing:

- exact registry shape (144 = 24×6 media, 144 = 18×8 core), unique
  ids, group = id prefix, every default passes its own validation,
  full default map passes cross-field rules;
- validation collects multiple errors, duplicates refused;
- all 8+8 presets validate and apply; unknown preset refused;
- JSON-object validation, search, schema and summary counts;
- diff reports only changes (and redacts the sensitive webhook URL);
- section-specific rules listed above, int→float coercion, preset
  override precedence.

One pre-existing warning remains in `crates/core/src/computer_use.rs`
(unused `mut`, not this lane). `rustfmt` is not installed for the
toolchain in this environment, so the new files were not reformatted.
