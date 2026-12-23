# Wave 11 studio live proof

Run: `bash run.sh`

Compiles the exact shipped studio modules standalone (serde-only)
and renders end to end: script -> template scenes -> real local TTS
(ffmpeg flite on this machine; Piper/espeak-ng preferred when
installed) -> burned-in captions + soft subtitle track -> MP4, plus
a no-burn twin for native frame-diff caption verification, gallery
previews, asset ingest/dedup/tag/search, and queue progress sampled
by a polling thread.

Evidence: `../../evidence/wave11-studio/` (see `RESULTS.md` there).
Design + API contract: `../../docs/studio-wave11.md`.
