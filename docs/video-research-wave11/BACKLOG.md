# Adoption backlog — prioritized by user value

Date: 2026-12-22. IDs refer to [NATIVE-MAP.md](NATIVE-MAP.md).
Value 1–5 (Ali/user value), effort S days / M 1–2 wks / L multi-week.
Sections: media / skills / agent / frontend.

## P0 — foundation (next wave)

| # | Item | Section | Value | Effort | Why first |
|---|---|---|---|---|---|
| 1 | A3 Tool registry + support envelope + licence cards | agent/media | 5 | M | Everything else (scoring, skills, board, doctor) reads from it; turns scattered catalogs into one truth |
| 2 | A1+A2+A5 Pipeline runner: stage spine, manifests, gates, checkpoints/decision log | agent | 5 | M | The OpenMontage brain, native; makes every existing ali-studio section composable into productions |
| 3 | C4 Typed filtergraph compiler + capability matrix | media | 5 | M | Single-pass renders, ducking, xfade; foundation for edit-spec/QC/dub |
| 4 | C5 Analysis-then-act QC + A7 reviewer/self-review suite | media/agent | 5 | S–M | Unblocks Python-gated tools; "check before delivery" is the trust feature |
| 5 | B4+B1 Edit-spec + native scene renderer (frame-as-function) | media | 5 | M | Removes Remotion gate for titles/captions/promos/dataviz; licence-clean |
| 6 | D1 whisper.cpp provisioning + word timestamps; D2 caption engine extension | media | 5 | M | Captions are the #1 short-video feature; fa/ps RTL included |
| 7 | A13/D5 Stock corpus + rights ledger (Pexels/Pixabay/Wikimedia/NASA first) | media | 5 | M | Real-footage path with zero keys; ledger makes it legally safe |
| 8 | E1+E2 Skills format parser/validator + progressive-disclosure loader | skills | 5 | S | Cheap, unlocks the whole skill layer safely |
| 9 | A4 Scored provider selection + A16 zero-key defaults | agent | 4 | M | Honest cost/licence/locality choices; free path works out of the box |
| 10 | A8 First director-skill pack for 3 pipelines (explainer, clip-factory/shorts, documentary) | skills | 5 | M | Proves A1 end-to-end with real productions, not demos |

## P1 — high value

| # | Item | Section | Value | Effort |
|---|---|---|---|---|
| 11 | A11 Backlot-style living storyboard board + approval gate + replay | frontend | 5 | M–L |
| 12 | A12 Reference-video → grounded plan (structure only) | media/agent | 4 | M |
| 13 | D3 TTS ladder completion (Kokoro default, Chatterbox, Piper registry) | media | 4 | M |
| 14 | D4 Translation + dub pipeline (fa/ps-first) | media | 5 | M–L |
| 15 | D6 Topic→short recipe + publish checklist | media/agent | 4 | M |
| 16 | A15 Remaining 9 pipeline manifests + director skills (one by one) | skills/media | 4 | L incr. |
| 17 | A9+A10 Creative + core/tech skill packs | skills | 4 | L incr. |
| 18 | E4+E5 Curated skill import (scan/licence/pin/approve) + allowed-tools enforcement | skills/agent | 4 | M |
| 19 | B8 Timeline-as-data model + agent tool mutations; B5 clip algebra | media/frontend | 4 | L / S |
| 20 | C1+C2 MLT XML + OTIO import (Shotcut/Kdenlive/editor round-trip) | media | 4 | M |
| 21 | A6+A14 Budget controls, style system, platform profiles | agent/media/frontend | 4 | S |
| 22 | B2 HyperFrames block library (ours) + B3 narration-synced sequencer | media | 3 | M |
| 23 | Blender headless contract (glTF scene → turntable/product/storyboard) | media | 3 | M |

## P2/P3 — later / optional

| # | Item | Section | Value | Effort |
|---|---|---|---|---|
| 24 | B6 Manim-class maths animation subset | media | 3 | M |
| 25 | B7 Lottie subset player | media | 3 | M |
| 26 | E6 Skill evaluation harness (golden tasks) | skills/agent | 3 | M |
| 27 | C3 EDL/FCPXML writers; HLS/DASH packaging | media | 3 | S |
| 28 | Avatar/talking-head provider integrations (paid, gated) | media/agent | 3 | M |
| 29 | GStreamer live capture/streaming | media | 2 | M–L |

## Sequencing note

P0 items 1–2–8 are the spine; 3–7 make the first three pipelines
(item 10) actually render licence-clean, captioned, real-footage video
with zero API keys. Board (11) comes after checkpoints exist to read.
Skill packs grow incrementally forever — that is how "hundreds of
skills" is reached honestly: ours, versioned, tested, plus curated
imports through E4, never a bulk scrape.
