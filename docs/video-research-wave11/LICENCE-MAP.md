# Licence map — Wave 11 video / agent-skill research

Date: 2026-12-22. Project licence: MIT OR Apache-2.0. Rule: patterns
and ideas may be learned and reimplemented clean-room; code/text may
only be copied when its licence is compatible and attribution kept.
"External" = detected/invoked as separate program, not linked/vendored.
Verify again at adoption time — licences and terms change.

| Project | Exact licence | Consequence for us |
|---|---|---|
| **OpenMontage** | **AGPL-3.0** (whole repo incl. skills/YAML) | Patterns only, clean-room. Copying code/skills would relicense the unified project AGPL (incl. network use). User-installed external use is fine; bundling is distribution. |
| Remotion | Source-available Remotion Licence: free individuals / ≤3-person for-profit / non-profit / evaluation; Company Licence above ($25/seat/mo creators, $0.01/render automators, $100/mo min at last check) | Never default/bundled. Eligibility-gated external only. Native scene renderer instead (B1). |
| HyperFrames | Apache-2.0 | May invoke/bundle with notices; pattern native anyway. |
| Motion Canvas / Revideo | MIT | Pattern/code reuse lawful with notice; we reimplement native (B3), no runtime dep. |
| Editly | MIT | Spec-shape pattern (B4). Dormant upstream. |
| MoviePy | MIT | Clip-algebra pattern (B5); no Python runtime. |
| Manim Community | MIT | Pattern (B6); Cairo/LaTeX/Pango deps are external engines. |
| OpenCut | MIT (rewrite in progress) | Timeline-as-data pattern (B8). |
| MoneyPrinterTurbo | MIT | Pipeline recipe pattern (D6); provider/asset terms still apply per use. |
| Lottie players (lottie-web etc.) | MIT (format is JSON facts) | Native subset player (B7). |
| FFmpeg | LGPL-2.1+ core; GPL-2+ if `--enable-gpl` (x264/x265, some filters); `--enable-nonfree` unredistributable | Subprocess only; probe build; never bundle nonfree; don't assume GPL filters. |
| MLT | LGPL-2.1 core, GPL-2/3 parts by module | MLT XML interchange + optional `melt` subprocess; no linking. |
| Shotcut / Kdenlive | GPL-3.0 | Interchange targets only; no GUI code reuse. |
| OpenTimelineIO | Apache-2.0 | Native serde model (C2). |
| Blender | GPL-2.0-or-later source; combined binaries GPLv3; Cycles Apache-2.0; outputs = user's property; published bpy scripts must be GPL-compliant | Detected external headless engine; minimal/separate/GPL-labelled bpy templates; prefer native glTF scene data. |
| Chromium | BSD-3-Clause (+ components) | Detected external for HTML render. |
| GStreamer | LGPL-2.1+ core/base/good; bad/ugly caveats | Only if live capture needed, `gst-launch` subprocess. |
| yt-dlp | Unlicense source; standalone binaries GPLv3+ combined | Orchestrate user-installed binary; don't bundle exe. Content rights are user's; no DRM circumvention. |
| whisper.cpp | MIT (code + Whisper weights) | Provisionable STT default (D1). |
| faster-whisper / CTranslate2 | MIT | Lawful but Python sidecar — avoid. |
| Silero VAD | MIT | VAD chunking option. |
| Kokoro-82M | Apache-2.0 (code + weights) | TTS default (D3). |
| Chatterbox | MIT | Cloning TTS opt-in; consent/rights for cloned voices still required. |
| Piper | piper1-gpl GPL-3.0 + espeak-ng GPL-3.0; each voice has own training-data licence (some NC) | External binary only + voice-licence registry. |
| Coqui XTTS-v2 / F5-TTS / Fish Speech | CPML / CC-BY-NC(-SA) — non-commercial weights | Labelled personal-use opt-in only; never default/bundled. |
| Edge TTS / ElevenLabs free tier | Service terms; free tier non-commercial + attribution (ElevenLabs) | Provider registry must carry terms; commercial use needs paid plan / user key. |
| stable-diffusion.cpp | MIT engine; weights vary (OpenRAIL-M/++-M use restrictions, some NC) | Orchestrate binary; per-model licence gate; never bundle weights silently. |
| Argos Translate / OPUS-MT | MIT / CC-BY-4.0 or Apache-2.0 per pair | Offline translation default, per-pair check. |
| MADLAD-400 / M2M100 | Apache-2.0 / MIT | Permissive many-to-many fallback. |
| NLLB-200 | CC-BY-NC-4.0 non-commercial | Excluded from commercial defaults. |
| PySceneDetect | BSD-3-Clause | Detector algorithms reimplemented over FFmpeg scores. |
| Agent Skills spec | Apache-2.0 (spec), CC-BY-4.0 (docs) | Adopt format natively (E1/E2). Individual skills keep their own licences. |
| MCP | Open protocol (spec/SDKs permissive, check SDK) | Tool surface; skills declare tools. |
| skills.sh / SkillsMP / ClawHub content | Per-skill, often unstated (= all rights reserved) | Curated import only: licence + security scan + pin + approval (E4). Never bulk. |
| Pexels | Pexels Licence: free, commercial OK, attribution optional; API terms/rate limits; no endorsement implication, no bulk redistribution as stock | Official API + rights ledger (D5). |
| Pixabay | Pixabay Licence: free, commercial OK, attribution optional for files; API apps must credit Pixabay; rate limits (100 req/60s/key at check), cache required | Official API + ledger. |
| Unsplash | Unsplash Licence + API terms (attribution/hotlink rules for API apps) | Official API + ledger. |
| Wikimedia Commons | Per-file CC/PD/GFDL | Check + record per file. |
| NASA / NOAA | Generally public domain; credit requested; no endorsement/logo misuse | Ledger + credit line. |
| Internet Archive | Per-item; many NC | Only PD/CC-commercial items, recorded. |
| Openverse / Freesound / Jamendo | Per-item CC (incl. NC/SA variants) | Filter to commercial-safe, record per item. |
| Music/SFX & font packs generally | Per-item/per-font | Same ledger rule; fonts: check embedding/redistribution. |

## Do-not-adopt list

- OpenMontage code/skill/YAML text (AGPL) — clean-room patterns only,
  unless Ali explicitly relicenses the whole project AGPL-3.0.
- Remotion as default/bundled renderer (source-available headcount licence).
- Bulk-imported third-party skills; any skill with auto-exec instructions,
  credential asks, or no licence.
- NC weights in commercial defaults: XTTS-v2, F5-TTS, Fish Speech, NLLB-200.
- Bundled nonfree FFmpeg, bundled yt-dlp standalone exe, linked MLT/
  GStreamer/Blender, copied Shotcut/Kdenlive GUI code.
- Stock scraping outside official APIs; reference-video footage/script reuse.
