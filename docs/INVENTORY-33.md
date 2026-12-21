# Ali Studio — Inventory of the owner's 33 tools/skills

Date: 2026-12-02. Method: read-only. GitHub API repo metadata
(`api.github.com/repos/...`, unauthenticated, 2026-12-02) + each repo's
LICENSE file fetched from `raw.githubusercontent.com` on its default
branch + README head (first ~3,500 chars). No repo was cloned in full.
No dependency was installed, no model weight was downloaded, nothing
was converted or merged. Stars are approximate and move daily.

**Honesty note:** "license" below is what the repo's own LICENSE file
says, not the GitHub sidebar alone — the sidebar was wrong or empty
for 9 of the 33 (it said NOASSERTION for Barty-Bart, FFmpeg, herk-edit-kit,
Mort1d, Remotion; None for MotionClone, GSAP, remotion-dev/skills).
Where the LICENSE file disagrees with the sidebar, the file wins and
the discrepancy is noted.

## Triage summary

### By license family (LICENSE file checked, 33 total)

| Family | Count | Repos |
|---|---|---|
| MIT | 20 | ffmpeg-skill, claude-shorts, ghost-editor, motion-skills, threejs-skills, video-use, claude-eyes, editly, davinci-resolve-mcp, uncut, take-one, motion, lottie-web, motion-design-skill, motion-graphics (Barty-Bart), claude-motion-design, motion-graphics-skills (Mort1d), herk-edit-kit, whisper, silero-vad |
| Apache-2.0 | 3 | hyperframes, yap-studio, OpenTimelineIO |
| BSD (2- / 3-Clause) | 2 | whisperX (BSD-2), PySceneDetect (BSD-3) |
| Unlicense (public domain) | 2 | yt-dlp, auto-editor |
| LGPL-2.1-or-later | 1 | FFmpeg (most files; some files MIT/BSD; GPL parts flip a build to GPL) |
| Source-available (Remotion License) | 1 | remotion (free for individuals / ≤3-person companies; paid Company Licence above) |
| No LICENSE file in repo | 3 | MotionClone (none at all), GSAP (none in repo; free proprietary licence on gsap.com), remotion-dev/skills (none; Remotion-owned, verify before reuse) |
| CC0 1.0 (the list itself) | 1 | awesome-claude-video-skills (the 589 linked repos keep their own licences) |

No GPL-licensed tool is in this list — a relief: nothing here forces
Ali Studio to be GPL. The binding constraints are instead: Remotion's
source-available licence, the 3 no-license repos (no licence = no
permission), and model-weight / ToS terms (Whisper, yt-dlp).

### By type (33 total)

| Type | Count | Repos |
|---|---|---|
| Skill / skill pack (SKILL.md + instructions for an agent) | 14 | ffmpeg-skill, claude-shorts, ghost-editor, motion-skills, threejs-skills, video-use, claude-eyes, take-one, herk-edit-kit, motion-design-skill, motion-graphics (Barty), claude-motion-design, motion-graphics-skills (Mort1d), remotion-dev/skills |
| Library / framework / engine | 7 | FFmpeg, OpenTimelineIO, remotion, motion, lottie-web, GSAP, editly |
| Editor / app | 3 | hyperframes, uncut, yap-studio |
| Model (+ code) | 4 | whisper, whisperX, silero-vad, MotionClone |
| CLI tool | 3 | yt-dlp, auto-editor, PySceneDetect |
| MCP server / bridge | 1 | davinci-resolve-mcp |
| List / index (not a tool) | 1 | awesome-claude-video-skills |

### Top 5 reuse candidates for Ali Studio v0.1 (small, MIT, FFmpeg-based, headless)

1. **kajisho5/ffmpeg-skill** — MIT, 42 typed FFmpeg tools + MCP server + SKILL.md, Python stdlib only, no keys, no cloud. Port as Skill data and adopt its tool schemas as Ali Studio's first MCP contract.
2. **snakers4/silero-vad** — MIT, tiny VAD model, CPU-friendly. The silence-detection core Ali Studio needs for auto-cut. Reuse as a library (ONNX model).
3. **WyattBlue/auto-editor** — Unlicense, CLI that cuts silence/dead space on FFmpeg; also ships a skill. Invoke as a subprocess first, port its cut-list logic later.
4. **Breakthrough/PySceneDetect** — BSD-3-Clause, scene-cut detection (v0.7.3, Nov 2026), Python/OpenCV. Invoke as a subprocess / reuse as a library for scene segmentation.
5. **howseen-ai/claude-motion-design** — MIT, pure-code motion (HTML + Playwright + FFmpeg), deterministic `seek(t)` rendering, beat-synced, zero paid deps. Port as Skill data for Ali Studio's code-render path.

Honourable mention: **mifi/editly** (MIT, declarative JSON → video on FFmpeg) — ideal pattern for Ali Studio, but last push May 2025, so treat as a design reference, not a live dependency.

### 5 to exclude / demote first

1. **LPengYang/MotionClone — EXCLUDE.** No LICENSE file at all (no permission), and it is a video-*generation* research model (AnimateDiff + GPU + base-model weights) — the owner explicitly scoped generation models OUT.
2. **samuelgursky/davinci-resolve-mcp — EXCLUDE for v0.1.** MIT, but it only works with DaVinci Resolve Studio 18.5+ installed — a paid, proprietary host app. Optional external bridge later, never a core dependency.
3. **blazejkustra/uncut — DEMOTE to reference.** MIT, but macOS-only (13+, Apple Silicon), 36 stars, needs a signed-in Claude Code/Codex. Nothing in it is cross-platform.
4. **cathrynlavery/yap-studio — DEMOTE to reference.** Apache-2.0, but macOS-only, 82 stars, brand-new, and it sends still frames + transcript to Anthropic/OpenAI.
5. **greensock/GSAP — DEMOTE (do not vendor/relicense).** No LICENSE file in the repo; it is free under GSAP's own proprietary licence on gsap.com, not an OSI licence. Use via npm only, after reading gsap.com terms; never absorb the code into Ali Studio's own licence.

Also demote: **remotion-dev/skills** (no LICENSE file — verify before reuse) and **yt-dlp** (Unlicense, but downloading from YouTube etc. can breach site ToS — invoke-only with a legal review, never a headline feature).

## Full table — all 33

Stars ≈ 2026-12-02 (GitHub API). "Pushed" = last commit date (API).
"Reuse" = what Ali Studio would need to do with it. Nothing below is
installed, converted or merged.

| # | Repo | ★ | License (file-checked) | Lang / pushed | Type | Engine it assumes | What it does (one line) | Reuse for Ali Studio | Blockers |
|---|---|---|---|---|---|---|---|---|---|
| 1 | heygen-com/hyperframes | 94,351 | Apache-2.0 | TypeScript / 2026-12-02 | Editor + renderer + skill | HTML/CSS + headless-browser render → MP4; Node ≥22.19 | Open-source AI video editor: write HTML, render video; built for agents | P1 reuse as the code-render path (Apache-2.0 allows it); study its HTML→MP4 pipeline, do not merge its whole app | Full editor + desktop app, not a small library; HeyGen cloud features need an account; needs Node + browser |
| 2 | kajisho5/ffmpeg-skill | 13,503 | MIT | Python / 2026-12-01 | Skill (+ MCP server) | FFmpeg CLI (local), Python stdlib only | 42 typed FFmpeg tools + MCP server + SKILL.md so coding agents edit video and verify output | **v0.1 priority 1 — port as Skill data; adopt its tool schemas as Ali Studio's MCP contract** | None for the skill itself; needs local FFmpeg binary |
| 3 | openai/whisper | 113,972 | MIT (code + weights) | Python / 2026-08-31 | Model (+ code) | PyTorch; GPU recommended, CPU possible | Speech recognition + translation, multilingual incl. Persian, word timestamps via segments | Reuse as library for transcription/captions; run locally, do NOT download weights in this VM yet | Model weights 74 MB–3 GB download (not done); PyTorch + GPU for speed; last push Aug 2026 (mature/slow) |
| 4 | yt-dlp/yt-dlp | 212,281 | Unlicense | Python / 2026-12-02 | CLI downloader | None (own HTTP fetchers) | Downloads video/audio from YouTube + thousands of sites | Invoke as subprocess only, optional ingest helper; never a core feature | Downloading can breach site ToS; legal review first; not an editor at all |
| 5 | AgriciDaniel/claude-shorts | 662 | MIT | Python / 2026-07-11 | Skill | FFmpeg + faster-whisper (CUDA) + Remotion render | Long video → viral vertical shorts: AI segment scoring, animated captions, cursor tracking | Port as Skill data (shorts workflow + scoring rubric) | Slowing (last push Jul 2026); NVIDIA GPU recommended; needs Claude Code + Node + Remotion |
| 6 | kurbaitaev/ghost-editor | 1,025 | MIT | Python / 2026-12-01 | Skill | FFmpeg + code-rendered motion graphics; renders on Mac | Raw talking-head take → finished reel in 19 styles (cut, captions, B-roll, sound) | Port as Skill data (style system + self-check list) | macOS rendering; needs Claude Code; style assets are the value, not the code |
| 7 | iart-ai/motion-skills | 2,519 | MIT | Markdown / 2026-11-18 | Skill pack (meta-repo, 56 skills in 19 packs) | HTML/Playwright/FFmpeg/Remotion (varies per pack) | 56 skills teaching agents motion graphics, charts, explainers, TikTok/Reels, 3D | Port as Skill data, pack by pack; this repo is an index — each pack is a separate repo to check | Packs live in 19 separate repos; per-pack licence/structure must be checked before porting |
| 8 | zhuyansen/awesome-claude-video-skills | 3,215 | CC0 1.0 (the list itself) | Markdown / 2026-12-02 | List / index | — (catalogue of 589 repos) | Curated, security-graded list of video skills/toolkits for Claude Code etc., with end-to-end tests of 16 | Use as a discovery source for future tools; not a component | Not a tool; each linked repo keeps its own licence |
| 9 | CloudAI-X/threejs-skills | 4,668 | MIT | Markdown / 2026-10-19 | Skill pack | three.js r186 / React Three Fiber / WebGPU | Gives Claude Code current, verified three.js knowledge so generated 3D code runs | Port as Skill data — only if Ali Studio adds a 3D/code-rendered scene path (P2) | Three.js only; no video editing in itself |
| 10 | LPengYang/MotionClone | 653 | **NO LICENSE FILE** | Python / 2025-06-17 | Research model | AnimateDiff + GPU; text-to-video / image-to-video generation | Training-free motion cloning: transfers motion from a reference video onto generated video | **EXCLUDE — no licence, and a generation model (out of scope)** | No permission to reuse; needs GPU + base-model weights; stale (last push Jun 2025) |
| 11 | browser-use/video-use | 31,829 | MIT | Python / 2026-10-08 | Skill (+ Python helpers) | FFmpeg + HyperFrames/Remotion/Manim/PIL for overlays | Agent edits raw footage from a transcript: cuts filler, colour-grades, burns subtitles, self-checks each cut | Port as Skill data (edit loop + self-evaluation at cut boundaries); reuse helper scripts with attribution | Optional ElevenLabs API key for voice; needs Claude Code/Codex; cloud version is a waitlist (not this repo) |
| 12 | moritzkremb/claude-eyes | 162 | MIT | Python / 2026-10-16 | Skill (+ CLI) | FFmpeg + local ASR/OCR indexing | Indexes a video (frames, transcript, on-screen text, cuts, audio) so an agent can skim, search, zoom and measure it | Port as Skill data; reuse its indexing approach for Ali Studio's inspect/search feature | Small/new (162★); needs local transcription + OCR stack; misses soft dissolves (per its own roadmap) |
| 13 | m-bain/whisperX | 26,387 | BSD-2-Clause | Python / 2026-11-21 | Model (+ code) | PyTorch + faster-whisper + pyannote diarization | Fast Whisper ASR with word-level timestamps and speaker diarization | Reuse as library for word-accurate captions + diarization (better timestamps than plain Whisper) | Diarization models are gated behind HuggingFace terms + access token; GPU recommended; weights download not done |
| 14 | snakers4/silero-vad | 10,815 | MIT (LICENSE file + README text; one stale badge mentions CC BY-NC — file wins, verify before shipping) | Python / 2026-11-26 | Model (+ code) | ONNX runtime; CPU-friendly | Pre-trained voice-activity detector: finds exactly where speech happens in audio | **v0.1 priority 2 — reuse as library for silence detection / auto-cut** | Tiny model download needed later (not done); verify the badge-vs-file licence note before distribution |
| 15 | WyattBlue/auto-editor | 6,263 | Unlicense | Nim / 2026-11-30 | CLI (+ skill) | FFmpeg; audio-loudness analysis | Auto-cuts silence/dead space from video/audio; exports edit lists for Premiere/Resolve | **v0.1 priority 3 — invoke as subprocess first; port its cut-list logic later** | CLI is Nim (not Rust/Python); behaviour must be re-verified per input, not trusted blindly |
| 16 | Breakthrough/PySceneDetect | 5,724 | BSD-3-Clause | Python / 2026-12-02 | CLI + library | OpenCV | Detects cuts/scene changes and splits video into clips | **v0.1 priority 4 — invoke as subprocess / reuse as library for scene segmentation** | Python + OpenCV dependency; needs FFmpeg for actual cutting |
| 17 | mifi/editly | 5,665 | MIT | TypeScript / 2025-05-12 | Library / framework + CLI | Node.js + FFmpeg (streaming concat) | Declarative NLE: a JSON file of clips/images/titles/transitions renders a video | Reuse as a library for the JSON→video path, or copy its declarative schema design (MIT) | Stale (last push May 2025) — design reference, not a live dependency |
| 18 | AcademySoftwareFoundation/OpenTimelineIO | 2,132 | Apache-2.0 | C++ / 2026-11-27 | Library + interchange format | Own C++/Python API; adapters per app | Standard timeline format + API for moving edits between Premiere/Resolve/Avid etc. | Reuse as a library for Ali Studio's timeline interchange (import/export OTIO) | C++ + Python bindings; Rust bindings would be new work; format is a standard, not an editor |
| 19 | samuelgursky/davinci-resolve-mcp | 4,538 | MIT | Python / 2026-12-02 | MCP server / bridge | DaVinci Resolve Studio 18.5+ Scripting API | Lets an AI assistant control DaVinci Resolve (edit, media pool, render, grade, Fusion, Fairlight) | **EXCLUDE for v0.1** — optional external bridge later only | Requires paid DaVinci Resolve Studio installed; proprietary host app; 37 MCP tools but zero use without Resolve |
| 20 | blazejkustra/uncut | 36 | MIT | TypeScript / 2026-12-01 | Editor (macOS app) | Installed Claude Code or Codex (signed in) + bundled FFmpeg/whisper.cpp | AI-first macOS editor: your agent plans, storyboards, edits on a real timeline; a critic reviews rendered frames | Demote to reference (planner + critic-review loop design) | **macOS-only (13+, Apple Silicon)**; needs signed-in agent + paid usage; 36★, very new |
| 21 | cathrynlavery/yap-studio | 82 | Apache-2.0 | Python / 2026-12-01 | Editor add-on (HyperFrames) | HyperFrames + Claude Code/Codex/Cursor (signed in) | Talking-head editor with no timeline: agent trims/captions/polishes; you review from your phone | Demote to reference (phone-review loop + taste-rules idea) | **macOS-only**; 82★, brand-new; sends frames + transcript to Anthropic/OpenAI |
| 22 | talsiach/take-one | 517 | MIT | Markdown / 2026-11-24 | Skill | Claude Code + Node 18 + Chrome + FFmpeg | One-line brief → finished short film with sound (code-only path is free) | Port as Skill data (one-line-brief → film workflow; its `doctor.sh` preflight check is worth copying) | macOS-only so far; optional paid Higgsfield (image/video models) + ElevenLabs (voice) for real footage/voice |
| 23 | FFmpeg/FFmpeg | 68,690 | LGPL-2.1-or-later (most files; some MIT/BSD; GPL parts flip a build to GPL) | C / 2026-12-02 | Engine / library (mirror of git.ffmpeg.org) | Own libraries (libav*) | Decode/encode/filter/mux almost everything; the engine under nearly every tool on this list | **Core engine — link dynamically (LGPL) or invoke the binary as a subprocess; audit configure flags** | GitHub repo is a mirror; enabling GPL parts (e.g. x264/x265 in some builds) flips the build to GPL; codec patents are separate from copyright |
| 24 | remotion-dev/remotion | 77,162 | **Source-available — Remotion License** (LICENSE.md; free for individuals / ≤3-person companies, paid Company Licence above; NOT OSI open source) | TypeScript / 2026-12-01 | Framework | React + Node + headless Chrome render | Make videos programmatically with React; data-driven batch rendering | Use as an optional external renderer, or clean-room the pattern; do NOT absorb into a differently-licensed product | Source-available, not open source; company use needs a paid licence; React + browser render stack, not native Rust |
| 25 | remotion-dev/skills | 8,589 | **NO LICENSE file found** (README only points at a `/remotion-license` skill) | TypeScript / 2026-11-30 | Skill pack (official Remotion) | Remotion project | Official agent skills for Remotion: create, markup, studio, render, maps, elements, captions | Port as Skill data only AFTER the licence is verified (treat as Remotion-License-covered until confirmed) | No licence file; useless without a Remotion project; install via `npx remotion skills add` |
| 26 | nateherkai/herk-edit-kit | 3,321 | MIT (LICENSE file; sidebar said NOASSERTION) | Markdown / 2026-10-14 | Skill pack | HyperFrames + GSAP | Edit videos/reels/Shorts with Codex or Claude Code: cut dead air, plan story, build motion graphics | Port as Skill data (editing playbook + motion-showreel workflow) | Depends on HyperFrames and GSAP (see #29 licence note); HTML skill files, no code of its own |
| 27 | motiondivision/motion | 35,988 | MIT | TypeScript / 2026-12-02 | Animation library | JavaScript / React / Vue (browser) | Modern animation library for React and JS (formerly Framer Motion) | Reuse as an npm library for the HTML-render path | Browser/JS only; not a video tool by itself |
| 28 | airbnb/lottie-web | 32,758 | MIT | JavaScript / 2025-09-01 | Animation player library | Web / Android / iOS / React Native | Plays After Effects animations exported as Lottie JSON, natively | Reuse as a library for Lottie playback inside the HTML-render path | Slowing (last push Sep 2025); needs Lottie JSON assets (usually made in After Effects) |
| 29 | greensock/GSAP | 31,659 | **NO LICENSE file in repo** — README says 100% FREE incl. commercial (Webflow); it is GSAP's own proprietary free licence on gsap.com, NOT an OSI licence | JavaScript / 2026-11-04 | Animation library | JavaScript (browser), zero dependencies | High-performance JS animation: sequencing, ScrollTrigger, morphing, motion paths | **Do not vendor/relicense** — use via npm only, after reading gsap.com terms | Licence terms live on gsap.com, not in the repo; "free" ≠ open source |
| 30 | LottieFiles/motion-design-skill | 4,024 | MIT | Markdown / 2026-11-23 | Skill (principles-first) | Any animation system (CSS, GSAP, Lottie, Framer Motion…) | Teaches agents motion-director thinking (timing, easing, choreography, Disney principles) before any code | Port as Skill data — the motion-principles layer Ali Studio's code-render path needs | Philosophy only; rendered export needs the optional Creator MCP (hosted) for MP4/GIF/WebM |
| 31 | Barty-Bart/motion-graphics | 1,641 | MIT (LICENSE file; sidebar said NOASSERTION) | Markdown / 2026-10-13 | Skill pack (6 skills) | FFmpeg + code-rendered graphics (varies per skill) | Free Claude Code skills: motion B-roll, subject separation, explainers, sound effects | Port as Skill data (B-roll + explainer workflows are directly reusable) | Free skills, but the author upsells a paid Skool community (not a blocker for the code) |
| 32 | howseen-ai/claude-motion-design | 918 | MIT | Python / 2026-10-04 | Skill | HTML + Playwright + FFmpeg (no After Effects, no Remotion) | Motion-design videos in pure code: every frame computed from time, motion blur, beat-synced SFX | **v0.1 priority 5 — port as Skill data for the code-render path** | Needs Playwright + Chromium + Python deps; small/new (918★) |
| 33 | Mort1d/motion-graphics-skills | 84 | MIT (LICENSE file; sidebar said NOASSERTION) | JavaScript / 2026-09-30 | Skill (+ Claude Code plugin) | Code animation + synthesized soundtrack, 60 fps | Agent directs, animates, scores (original soundtrack) and renders promo videos from a link/repo/screenshots | Port as Skill data (direct-then-build loop + self-critique scoring) | Very small/new (84★); soundtrack synthesis method needs a closer look before reuse |

## What this inventory does NOT mean

- **Not installed:** no `pip install`, `npm install`, `cargo add` or model
  download was run for any of the 33. The only network use was
  GitHub API metadata + raw LICENSE/README reads.
- **Not converted or merged:** no code from any repo was copied into
  Ali Studio. The skeleton in `~/workspace/ali-studio/` is still a
  stub (README + `VideoEngine` trait + CLI stub).
- **Stars are not quality:** uncut has 36★ and yap-studio 82★ but are
  real products; MotionClone has 653★ and is excluded anyway.
  Activity matters more: 5 repos are stale/slowing (MotionClone Jun 2025,
  editly May 2025, lottie-web Sep 2025, claude-shorts Jul 2026, whisper
  Aug 2026).

## Suggested v0.1 order (from this inventory)

1. FFmpeg engine (subprocess) + `ffmpeg-skill` tool schemas as the MCP contract.
2. silero-vad (silence) + PySceneDetect (scene cuts) + auto-editor
   (cut-list) as the first analysis pipeline.
3. howseen-ai/claude-motion-design + LottieFiles motion-design-skill
   as the code-render path's Skill layer.
4. whisper/whisperX for captions — only after the owner approves a
   model-weight download (weights are 74 MB–3 GB and were NOT fetched).
5. HyperFrames (Apache-2.0) as the P1 HTML-render engine — after v0.1
   proves the FFmpeg core.

## Sources

- GitHub API `api.github.com/repos/<owner>/<repo>` for all 33, 2026-12-02
  (stars, language, pushed_at, sidebar licence).
- Each repo's LICENSE file via `raw.githubusercontent.com/<repo>/<branch>/LICENSE*`,
  2026-12-02 (first ~600 chars read; full file not copied here).
- Each repo's README head via raw.githubusercontent.com, 2026-12-02.
- Remotion licence terms: repo LICENSE.md + https://www.remotion.dev/license
  (source-available, not OSI).
- GSAP free-licence claim: repo README ("100% FREE… even for commercial use",
  Webflow blog link) — no LICENSE file in the repo.
