# Ali Studio — parallel agents register, 2026-12-02

Rule: one work dir per agent, no agent edits another agent's dir or
~/workspace/ali-studio/crates/ directly. Lead merges later.

Already running:
- Pilot Craft Anything + REA — ~/workspace/craft-anything-pilot/
- Inventory 33 tools — ~/workspace/ali-studio/docs/INVENTORY-33.md

New parallel agents (2026-12-02):
- A engine-v01 — ~/workspace/ali-studio/work/engine-v01/ — FFmpeg engine: ffprobe → cut → verify
- B skills-port — ~/workspace/ali-studio/work/skills-port/ — port ffmpeg-skill workflow as SKILL.md + MCP schemas
- C caption-audio — ~/workspace/ali-studio/work/caption-audio/ — Whisper/WhisperX/silero-vad/auto-editor/PySceneDetect licences + integration design, no large model downloads
- D timeline-motion — ~/workspace/ali-studio/work/timeline-motion/ — OpenTimelineIO timeline model + Remotion/HyperFrames/editly motion pipeline

Install + merge round (2026-12-02 13:22, user: install the tools and start merging):
- E install-audio-scene — ~/workspace/ali-studio/work/install-audio-scene/ — silero-vad + PySceneDetect + auto-editor
- F install-motion — ~/workspace/ali-studio/work/install-motion/ — HyperFrames + editly + claude-motion-design
- G merge-main — ONLY agent allowed to edit ~/workspace/ali-studio/crates/ — wire Agent A engine + Timeline v0.2 into main crate
- H install-ffmpeg-skill — ~/workspace/ali-studio/work/install-ffmpeg-skill/ — ffmpeg-skill subprocess install + one real probe
- Pilot Craft Anything still running separately — do NOT touch ~/workspace/craft-anything-pilot/craft-anything/

Second merge round (2026-12-02 14:01, user: convert ALL tools into one tool):
- I merge-multiclip — ONLY agent allowed to edit ~/workspace/ali-studio/crates/ — multi-clip render + concat CLI
- J drivers-scene-silence — ~/workspace/ali-studio/work/drivers-scene-silence/ — PySceneDetect + auto-editor + silero ONNX drivers, code in work dir only, NOT crates/ (lead merges later)
