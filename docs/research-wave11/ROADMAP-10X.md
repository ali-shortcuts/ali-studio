# 10x roadmap — measurable targets + prioritised backlog (wave 11)

Companion to `CAPABILITY-COUNTS.md` (today's measured counts) and
`LICENCE-MAP.md` (pattern sources). 10x is a roadmap, not a claim: today
every section is at or below ~1.5x breadth and 75–92% logic parity.

## 1. Power index (per section, original alone = 100, target 1,000)

Weights unchanged from wave 10: breadth 25%, live depth 25%, autonomy 15%,
integration 15%, quality 10%, reach 10%. Each dimension must be a counted
number from `CAPABILITY-COUNTS.md` §1 units — an index point without a
count behind it does not exist. Integration is the structural multiplier:
each live, proven link to another section is worth points no standalone
original can earn.

Milestone gates (all must hold, measured, before the label is used):

| Gate | Meaning | Numeric gate |
|---|---|---|
| M0 parity (100) | honest equality | every section ≥95% logic, ≥90% live; login-gated sites + real Telegram + real Windows proven with Ali; zero "unknown" denominators |
| M1 2x (200) | first integrations live | ≥6 cross-section links live-proven; autonomy ≥50% of sampled real tasks end-to-end |
| M2 4x (400) | breadth | ≥16 sites, ≥150 scanner checks, ≥45 templates, ≥25 media recipes, ≥50 news sources, ≥30 Telegram automations/rules |
| M3 7x (700) | depth/autonomy | durable multi-day runs, fa/ps dubbing live, measured routing savings, continuous watch, eval ≥200 cases; autonomy ≥80%, zero silent errors in 1 week real use |
| M4 10x (1,000) | target table §2 met | independent recount of this document + proof on Ali's machine/browser/network |

Rule: no breadth jump over parity (MaxRouter lesson — green tests without
live proof are not completion).

## 2. 10x target inventory per section (countable)

| Section | Today | 10x target (counted) |
|---|---|---|
| Gateway | 3 protocol surfaces, 5 strategies | 6 surfaces (OpenAI, Anthropic, Gemini, Ollama, MCP, A2A); ≥20 provider kinds with model auto-discovery; exact-match + opt-in semantic cache with reported hit rate and false-hit rate; cost routing saving ≥30% vs most-expensive route, measured; p95 gateway overhead <10 ms local; guardrail pipeline (PII/secret/injection) with eval-gated false-positive rate |
| Orchestration | 9 templates | ≥90 templates/recipes fa/en; durable multi-day execution, crash-resume with zero duplicated side effects (fault-injection proven); ≥10 parallel agents, shared budget; eval set ≥200 cases as release gate; memory recall precision reported; HITL in console + Telegram |
| Website | 8 sites, 1 live guest path | ≥20 mapped sites; every enabled site live-proven on Ali's browser/network; chat success ≥95% in monitor cycle; 40 account slots with quota rotation; selector-drift detection with human-approved remap; website models as gateway providers + orchestration agents |
| Media | 179 tools, 178 live | 179 kept + ≥50 end-to-end recipes (news→video, fa/ps dub, podcast→clips); OTIO/MLT-XML/EDL/FCPXML round-trip; native programmatic render (no Remotion gate for common cases); ≥30 automated QC checks; ≥200 templates/presets; parallel render speedup measured |
| News | 0 bundled sources | ≥100 Afghanistan/region sources with health scoring; cross-language fa/ps/en clustering with measured precision; publish→alert latency <5 min; auto summary/translation via own models; outputs to media bulletin + Telegram channel; documented public API + Android reader client |
| Scanner | 62 checks | ≥300 defensive catalogued checks (headers/TLS/DNS/email/ports/cookies/trust chain); continuous uptime/cert-expiry watch with alerts; scheduled own-network scans with trend reports; calibrated confidence with measured false-positive rate; defensive/own-network only — bypass/cellular never |
| Telegram | 15 Bot API methods, 0 real proof | real-bot proof complete; ≥30 automation rules (welcome, anti-spam tiers, scheduled posts, join approval) all human-gated where destructive; analytics over ≥90 days with export; scam-flag precision measured on labelled set; flood-safe sender (per-chat/group/global token buckets honouring `retry_after`); news→channel and HITL-approval integrations live |
| Core | 18 CLI, 201 MCP tools | every section in one monitor file, 100% user-path event coverage; console fa/ps/en; signed auto-update; clean install/uninstall proven on real Windows + Linux; terminal agent parity (repl/agent/setup) per wave-10 CLI audit queue |

## 3. Prioritised next-wave backlog (by user value)

Value = (user-visible gain × sections unlocked) ÷ risk. P0 blocks M0;
nothing breadth-shaped jumps ahead of a P0 proof item.

### P0 — close the honesty gaps (M0)
- **B-0 Count the missing denominators.** Inventory Matrix modules and
  MaxRouter command surface from Ali's originals; publish counts. Without
  this, two sections can never claim any ratio. (Docs only, cheap.)
- **B-1 Real Telegram proof.** Ali's bot + test group via secure env token:
  getMe/getChat/admin check, one full reporting cycle, one scam-review
  cycle. Flips the only 0% live section. Needs Ali, one sitting.
- **B-2 Login-gated website proof on Ali's browser.** Arena/DeepSeek/Duck.ai
  manual sign-in in the one existing browser; record per-site success in
  monitor. Unblocks website live depth (currently 1/8) and M1 integration.
- **B-3 Real Windows install/run/uninstall proof** of the NSIS setup +
  console-first first run. Unblocks reach dimension for every section.
- **B-4 Terminal agent parity** (wave-10 CLI queue P0): `repl`, `agent`,
  `setup`, per-command `--help`, exit-2 discipline. The CLI is how agents
  drive the binary; today it is the thinnest surface (18 commands, no
  agent loop command).

### P1 — first integrations (M1, highest multiplier per effort)
- **B-5 Website models as gateway providers** (already partially wired via
  gateway model ids — finish + live-prove). One link upgrades gateway,
  website, orchestration and web chat simultaneously.
- **B-6 News → media bulletin recipe** (top stories → script via gateway →
  studio render → file). First end-to-end recipe; template for the ≥50.
- **B-7 News → Telegram channel posting** with human approval + flood-safe
  sender. Gives Telegram a daily real use and news a distribution channel.
- **B-8 Orchestration HITL via Telegram** (approve/reject buttons). Makes
  long agent runs usable away from the desk; autonomy dimension.
- **B-9 Gateway exact-match cache + hit-rate reporting** (semantic cache
  only opt-in, false-hit measured — see licence map GPTCache caution).
  Direct cost saving, measurable.

### P2 — breadth with proof attached (M2)
- **B-10 Scanner 62 → 150 checks** in existing 6 categories + email-auth
  depth; each check ships with fixture + false-positive note.
- **B-11 Templates 9 → 45** (fa/en role + DAG recipes for Afghan use
  cases: shop, fuel station, gold shop, office registry/payroll).
- **B-12 News source pack ≥50** with health scoring + OPML bundle; source
  list is data Ali can edit, not code.
- **B-13 Website sites 8 → 12** only where mapping is evidenced and
  fail-closed discipline holds; never guessed selectors.
- **B-14 Eval harness ≥200 cases** as a release gate (promptfoo-pattern,
  native): gateway translation, agent loop, scam-flag precision,
  news clustering precision — one gate, four sections.
- **B-15 Media QC pack ≥30 checks** + OTIO round-trip (export exists;
  import is the gap).

### P3 — depth (M3/M4)
- Durable multi-day orchestration with fault-injection proof; vector
  memory on sqlite-vec-pattern store with recall precision; A2A surface
  on gateway; continuous scanner watch with status page; fa/ps dubbing
  live; signed auto-update; Android news reader.

## 4. Anti-goals (explicitly never, at any multiplier)

No captcha/human-verification bypass, no fake accounts, no second browser,
no spam/forced-adding/fake reporting/artificial views on Telegram, no
offensive scanning or bypass/cellular features in the scanner, no copied
code from GPL/AGPL/source-available projects (patterns only, see
`LICENCE-MAP.md`), no three-number versions, no publishing without Ali's
approval. A capability that requires any of these is not counted, ever.
