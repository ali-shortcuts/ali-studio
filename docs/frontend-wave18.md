# Frontend — wave 18 (lane DESIGN)

Premium design-system pass over every shipped web page: `webchat/`
(8 sections + dialogs), `companion/popup.html`, the embedded
`/console` page (`CONSOLE_HTML` in `crates/unified/src/main.rs`),
and the generated human-read HTML reports (media catalog, QC
report, review sheet, education worksheet in `crates/ali-studio`).
English-only product chrome, LTR, zero CDN/external requests,
system font stack only (no webfont download; works offline).
Evidence: `evidence/wave18-design/` (24 before + 32 after
screenshots, `audit_design.js` 136 checks).

## What was wrong, measured

- **Emoji/glyph icons** throughout webchat: eye, key, puzzle,
  warning, image/file, copy, spark, chevrons, close/refresh/check
  text glyphs, a `▍` streaming cursor and a `›` pipeline chevron.
  All replaced by one inline-SVG icon set (`ICONS` + `iconEl`/
  `iconBtn` in `app.js`, inline SVG in `index.html`); the eye
  toggle swaps eye/eye-off via `aria-pressed`; state cards get a
  proper icon medallion instead of a 38px emoji.
- **Contrast gaps**: dark `--border` was 2.35:1 on surfaces
  (WCAG 1.4.11 wants 3:1 for control boundaries) and `--accent`
  as a line/icon was 2.2–3.1:1; light `--accent-2`/`--ok` fell to
  4.27/4.37:1 on the darkest light surfaces. New `--accent-ui`
  token for lines/icons/text, borders raised, light semantic
  colors darkened. The audit now proves every text token >=4.5:1
  on every surface in both themes and borders >=3:1.
- **Settings switch rendered as a circle**: `.switch{flex:0 0 44px}`
  made flex-basis the height in the settings column layout.
  Fixed (`flex:none` + `align-self:flex-start`), screenshot-proven.
- **Companion popup was unstyled** (default browser chrome, no
  dark/light, no focus style, status not announced, Save/Report/
  Remove always enabled even when they could do nothing). Now the
  shared token system, `prefers-color-scheme` light, brand mark,
  `aria-live` status, honest disabled buttons with reasons,
  Enter-to-save.
- **Embedded console**: dark-only, link color was the browser
  default blue at 1.93:1, tabs had no keyboard pattern, panels
  were blank cards before sign-in, Rotate/Forget/Sign-in were
  dead-looking when unusable. Now shared tokens + OS light theme,
  `--link` token, roving-tabindex Arrow/Home/End tabs, dashed
  empty-state note per panel, `aria-busy` + loading/failure
  status (`aria-live`), honest disabled auth buttons.
- **Generated reports** (catalog/QC/review/worksheet): no viewport,
  dark-only, tables overflowed on mobile, catalog thumbnails had
  empty `alt`, worksheet checkbox was a text glyph and `lang="fa"`
  chrome. Now responsive + OS light/dark (worksheet stays
  print-light), scrollable labelled table regions with `scope`
  headers, real alt text, CSS checkbox, empty states, `lang="en"`.
- **Dead-looking controls**: activity Clear is disabled (with
  reason) while the timeline is empty and re-enables on activity;
  same honesty pattern in popup and console above.
- Typography: Inter/Segoe/Roboto-first system stack, tabular
  numerals for stats/tables/times, `text-wrap:pretty/balance`,
  AA placeholder color, accent-colored range/checkbox controls.

Already present and kept: reduced-motion, forced-colors,
prefers-contrast, 44px coarse-pointer targets, focus-visible
rings (strengthened to 2.5px), skip link, skeleton/empty/error/
token states per screen, responsive rail/sidebar/activity.

Not touched: video title-card HTML generators in
`crates/skills/src/depth13.rs` (rendered frames, not UI pages;
reduced-motion there would change render output).

## Checks

- `node evidence/wave18-design/audit_design.js <base>` — 136 pass.
- `node evidence/wave16-frontend/test_logic_wave16.js` — 146 pass.
- wave16 `audit_a11y.js` + `audit_interactions.js` — PASS.
- `scripts/english-gate.sh webchat companion/popup.*` — PASS.
- Screenshots before/after: `evidence/wave18-design/{before,after}`.
