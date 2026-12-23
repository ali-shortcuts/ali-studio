//! Video tools for the agent: a thin ToolRegistry bridge over the real
//! shipped studio modules (`crates/media/src/studio_*.rs`, included by
//! #[path] in main.rs exactly as the wave-10 studio proof does).
//!
//! GAP this bridge papers over (documented, not hidden): the studio
//! renderer is not exposed as an agent tool-registry entry (studio
//! read surfaces exist in the wave-11 API), so an agent in the
//! shipped binary cannot call it yet. This harness registers the
//! bridge the coordinator must integrate; every step under it is the
//! real studio code + real ffmpeg.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::Instant;

use crate::studio_project::StudioProject;
use crate::studio_render::{
    apply_template, detect_tts_provider, plan_voiceover, preset_by_id, render_project,
    RenderReport, TemplateKind, TtsProvider,
};
use crate::studio_subtitle::{cues_from_project, to_ass, to_srt, validate_cues};
use unified_orchestration::agent_loop::{ToolCall, ToolRegistry, ToolSpec};

#[derive(Default)]
struct VideoState {
    project: Option<StudioProject>,
    preset_id: Option<String>,
    template_id: Option<String>,
    provider: Option<TtsProvider>,
    render_report: Option<RenderReport>,
    output_path: Option<PathBuf>,
    probe: Option<Value>,
}

pub struct VideoTools {
    /// Evidence directory: MP4, sidecars, plan/project/report JSON,
    /// frame grab and delivery note land here.
    pub evidence_dir: PathBuf,
    /// Scratch directory for render segments.
    pub work_dir: PathBuf,
    state: Mutex<VideoState>,
    /// Every actual execution, counted per call id (exactly-once proof).
    pub executions: Mutex<Vec<Value>>,
}

impl VideoTools {
    pub fn new(evidence_dir: PathBuf, work_dir: PathBuf) -> Self {
        Self {
            evidence_dir,
            work_dir,
            state: Mutex::new(VideoState::default()),
            executions: Mutex::new(Vec::new()),
        }
    }

    fn write_evidence_json(&self, name: &str, value: &Value) -> Result<(), String> {
        std::fs::create_dir_all(&self.evidence_dir).map_err(|e| e.to_string())?;
        std::fs::write(
            self.evidence_dir.join(name),
            serde_json::to_string_pretty(value).unwrap(),
        )
        .map_err(|e| format!("write {name}: {e}"))
    }

    fn plan_video(&self, args: &Value) -> Result<String, String> {
        let template_name = args["template"].as_str().ok_or("plan_video: missing template")?;
        let kind = match template_name {
            "news" => TemplateKind::News,
            "tutorial" => TemplateKind::Tutorial,
            "promo" => TemplateKind::Promo,
            other => return Err(format!("plan_video: unknown template {other}")),
        };
        let preset_id = args["preset"].as_str().ok_or("plan_video: missing preset")?;
        let preset = preset_by_id(preset_id)
            .ok_or_else(|| format!("plan_video: unknown preset {preset_id}"))?;
        let title = args["title"].as_str().unwrap_or("Untitled Video");
        let language = args["language"].as_str().unwrap_or("en");
        let script = args["script"].as_str().ok_or("plan_video: missing script")?;
        if script.trim().is_empty() {
            return Err("plan_video: empty script".to_string());
        }
        // Real template application: intro card + script scenes + outro,
        // voiceover track, narration subtitle track.
        let project = apply_template(kind, title, language, script);
        project.validate().map_err(|e| e.join("; "))?;
        let plan = json!({
            "template": template_name,
            "preset": preset.id,
            "width": preset.width,
            "height": preset.height,
            "fps": preset.fps,
            "title": title,
            "language": language,
            "script": script,
            "derived_keywords": args["derived_keywords"],
            "scenes": project.scenes.iter().map(|s| json!({
                "id": s.id, "title": s.title, "narration": s.narration,
                "duration_secs": s.duration_secs,
            })).collect::<Vec<_>>(),
            "scene_count": project.scenes.len(),
            "planned_duration_secs": project.total_duration_secs(),
        });
        self.write_evidence_json("plan.json", &plan)?;
        self.write_evidence_json(
            "project.json",
            &serde_json::to_value(&project).map_err(|e| e.to_string())?,
        )?;
        let summary = format!(
            "PLAN_OK template={} preset={} {}x{} scenes={} planned_duration_secs={:.2}",
            template_name,
            preset.id,
            preset.width,
            preset.height,
            project.scenes.len(),
            project.total_duration_secs()
        );
        let mut st = self.state.lock().unwrap();
        st.project = Some(project);
        st.preset_id = Some(preset.id.clone());
        st.template_id = Some(template_name.to_string());
        Ok(summary)
    }

    fn plan_voiceover_tool(&self) -> Result<String, String> {
        let provider = detect_tts_provider();
        let st = self.state.lock().unwrap();
        let project = st.project.as_ref().ok_or("plan_voiceover: no project yet")?;
        let plan = plan_voiceover(project, &provider);
        let value = serde_json::to_value(&plan).map_err(|e| e.to_string())?;
        drop(st);
        self.write_evidence_json("voiceover-plan.json", &value)?;
        let summary = format!(
            "VOICEOVER_OK provider={} is_speech={} segments={}",
            plan.provider_label,
            plan.is_speech,
            plan.segments.len()
        );
        self.state.lock().unwrap().provider = Some(provider);
        Ok(summary)
    }

    fn make_subtitles(&self) -> Result<String, String> {
        let st = self.state.lock().unwrap();
        let project = st.project.as_ref().ok_or("make_subtitles: no project yet")?;
        let preset = preset_by_id(st.preset_id.as_deref().unwrap_or(""))
            .ok_or("make_subtitles: no preset yet")?;
        let cues = cues_from_project(project);
        validate_cues(&cues).map_err(|e| e.join("; "))?;
        let total = project.total_duration_secs();
        let last_end = cues.last().map(|c| c.end_secs).unwrap_or(0.0);
        let srt = to_srt(&cues);
        let ass = to_ass(&cues, preset.width, preset.height, &project.name);
        drop(st);
        // Preview sidecars in work/; render writes the final muxed
        // sidecars next to the MP4 in the evidence directory.
        std::fs::create_dir_all(&self.work_dir).map_err(|e| e.to_string())?;
        std::fs::write(self.work_dir.join("preview.srt"), &srt).map_err(|e| e.to_string())?;
        std::fs::write(self.work_dir.join("preview.ass"), &ass).map_err(|e| e.to_string())?;
        Ok(format!(
            "SUBTITLES_OK cues={} last_cue_end_secs={:.2} planned_duration_secs={:.2}",
            cues.len(),
            last_end,
            total
        ))
    }

    fn render_video(&self, args: &Value) -> Result<String, String> {
        let output_file = args["output_file"].as_str().ok_or("render_video: missing output_file")?;
        if output_file.contains('/') || output_file.contains('\\') || output_file.contains("..") {
            return Err(format!("render_video: output_file must be a bare file name: {output_file}"));
        }
        let (project, preset, provider) = {
            let st = self.state.lock().unwrap();
            let project = st.project.clone().ok_or("render_video: no project yet")?;
            let preset = preset_by_id(st.preset_id.as_deref().unwrap_or(""))
                .ok_or("render_video: no preset yet")?;
            let provider = st.provider.clone().unwrap_or_else(detect_tts_provider);
            (project, preset, provider)
        };
        std::fs::create_dir_all(&self.evidence_dir).map_err(|e| e.to_string())?;
        let output = self.evidence_dir.join(output_file);
        // Real renderer: ffmpeg segments + concat + mov_text mux +
        // SRT/ASS sidecars. Voiceover provider is whatever
        // detect_tts_provider found (flite/espeak speech, else a
        // clearly labelled tone placeholder).
        let report = render_project(
            &project,
            &preset,
            &output,
            &self.work_dir.join("render"),
            &provider,
        )?;
        self.write_evidence_json(
            "render-report.json",
            &serde_json::to_value(&report).map_err(|e| e.to_string())?,
        )?;
        let bytes = std::fs::read(&output).map_err(|e| e.to_string())?;
        let sha = unified_core::bug_monitor::sha256_hex(&bytes);
        let summary = format!(
            "RENDER_OK file={} preset={} scenes={} planned_duration_secs={:.2} \
             voiceover={} is_speech={} ffmpeg_commands={} size_bytes={} sha256={}",
            output_file,
            report.preset_id,
            report.scenes_rendered,
            report.planned_duration_secs,
            report.voiceover_label,
            report.voiceover_is_speech,
            report.ffmpeg_commands_run,
            bytes.len(),
            sha
        );
        let mut st = self.state.lock().unwrap();
        st.render_report = Some(report);
        st.output_path = Some(output);
        Ok(summary)
    }

    fn probe_video(&self) -> Result<String, String> {
        let output = {
            let st = self.state.lock().unwrap();
            st.output_path.clone().ok_or("probe_video: nothing rendered yet")?
        };
        let probe = ffprobe_json(&output)?;
        // Frame grab at 40% of duration: visual evidence, must be a
        // real non-trivial JPEG.
        let duration = probe["format"]["duration"]
            .as_str()
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(0.0);
        let frame_path = self.evidence_dir.join("frame.jpg");
        run_ok(
            Command::new("ffmpeg")
                .args(["-v", "error", "-y", "-ss"])
                .arg(format!("{:.2}", duration * 0.4))
                .arg("-i")
                .arg(&output)
                .args(["-frames:v", "1", "-q:v", "3"])
                .arg(&frame_path),
            "ffmpeg frame grab",
        )?;
        let frame_bytes = std::fs::metadata(&frame_path).map(|m| m.len()).unwrap_or(0);
        // Non-black proof: max average luma over all frames.
        let max_yavg = max_signalstats_yavg(&output)?;
        // Audible-track proof: mean volume of the audio stream.
        let mean_volume_db = mean_volume_db(&output)?;
        let mut enriched = probe.clone();
        enriched["frame_grab"] = json!({
            "path": frame_path.to_string_lossy(),
            "at_secs": duration * 0.4,
            "size_bytes": frame_bytes,
        });
        enriched["max_frame_yavg"] = json!(max_yavg);
        enriched["audio_mean_volume_db"] = json!(mean_volume_db);
        self.write_evidence_json("ffprobe.json", &enriched)?;
        std::fs::write(self.evidence_dir.join("ffprobe.txt"), ffprobe_text(&output)?)
            .map_err(|e| e.to_string())?;
        let streams: Vec<String> = probe["streams"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .map(|s| {
                        format!(
                            "{}:{}",
                            s["codec_type"].as_str().unwrap_or("?"),
                            s["codec_name"].as_str().unwrap_or("?")
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let video = probe["streams"]
            .as_array()
            .and_then(|arr| arr.iter().find(|s| s["codec_type"].as_str() == Some("video")))
            .cloned()
            .unwrap_or(Value::Null);
        let summary = format!(
            "PROBE_OK streams={} {}x{} duration_secs={:.2} size_bytes={} \
             frame_bytes={} max_yavg={:.1} mean_volume_db={:.1}",
            streams.join(","),
            video["width"].as_u64().unwrap_or(0),
            video["height"].as_u64().unwrap_or(0),
            duration,
            probe["format"]["size"].as_str().unwrap_or("0"),
            frame_bytes,
            max_yavg,
            mean_volume_db
        );
        self.state.lock().unwrap().probe = Some(enriched);
        Ok(summary)
    }

    fn write_delivery_note(&self, args: &Value) -> Result<String, String> {
        let summary = args["summary"].as_str().unwrap_or("");
        let st = self.state.lock().unwrap();
        let report = st.render_report.as_ref().ok_or("write_delivery_note: no render yet")?;
        let probe = st.probe.as_ref().ok_or("write_delivery_note: no probe yet")?;
        let note = format!(
            "# Delivery note\n\n{summary}\n\n\
             - File: `{}`\n\
             - Preset: {} ({} scenes, planned {:.2}s)\n\
             - Voiceover: {} (is_speech={})\n\
             - Probe duration: {}s, size {} bytes\n\
             - Subtitles: SRT/ASS sidecars next to the MP4, mov_text track muxed in\n",
            Path::new(&report.output_path)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default(),
            report.preset_id,
            report.scenes_rendered,
            report.planned_duration_secs,
            report.voiceover_label,
            report.voiceover_is_speech,
            probe["format"]["duration"].as_str().unwrap_or("?"),
            probe["format"]["size"].as_str().unwrap_or("?"),
        );
        drop(st);
        std::fs::create_dir_all(&self.evidence_dir).map_err(|e| e.to_string())?;
        std::fs::write(self.evidence_dir.join("DELIVERY.md"), &note)
            .map_err(|e| e.to_string())?;
        Ok(format!("DELIVERY_OK note=DELIVERY.md bytes={}", note.len()))
    }
}

fn run_ok(cmd: &mut Command, what: &str) -> Result<String, String> {
    let out = cmd.output().map_err(|e| format!("{what}: cannot run: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    } else {
        Err(format!(
            "{what}: failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("")
        ))
    }
}

pub fn ffprobe_json(mp4: &Path) -> Result<Value, String> {
    let text = run_ok(
        Command::new("ffprobe").args([
            "-v", "error",
            "-show_entries",
            "stream=codec_type,codec_name,width,height,r_frame_rate,avg_frame_rate",
            "-show_entries", "format=duration,size,format_name",
            "-of", "json",
        ]).arg(mp4),
        "ffprobe",
    )?;
    serde_json::from_str(&text).map_err(|e| format!("ffprobe json: {e}"))
}

pub fn ffprobe_text(mp4: &Path) -> Result<String, String> {
    run_ok(
        Command::new("ffprobe").args([
            "-v", "error",
            "-show_entries", "stream=codec_type,codec_name,width,height,r_frame_rate",
            "-show_entries", "format=duration,size",
            "-of", "default=noprint_wrappers=1",
        ]).arg(mp4),
        "ffprobe text",
    )
}

fn max_signalstats_yavg(mp4: &Path) -> Result<f64, String> {
    let out = Command::new("ffmpeg")
        .args(["-v", "info", "-i"])
        .arg(mp4)
        .args([
            "-vf", "signalstats,metadata=print:key=lavfi.signalstats.YAVG",
            "-an", "-f", "null", "-",
        ])
        .output()
        .map_err(|e| format!("signalstats: cannot run ffmpeg: {e}"))?;
    let text = String::from_utf8_lossy(&out.stderr);
    let mut max = 0.0f64;
    for line in text.lines() {
        if let Some(v) = line.split("lavfi.signalstats.YAVG=").nth(1) {
            if let Ok(n) = v.trim().parse::<f64>() {
                if n > max {
                    max = n;
                }
            }
        }
    }
    Ok(max)
}

fn mean_volume_db(mp4: &Path) -> Result<f64, String> {
    let out = Command::new("ffmpeg")
        .args(["-v", "info", "-i"])
        .arg(mp4)
        .args(["-vn", "-af", "volumedetect", "-f", "null", "-"])
        .output()
        .map_err(|e| format!("volumedetect: cannot run ffmpeg: {e}"))?;
    let text = String::from_utf8_lossy(&out.stderr);
    for line in text.lines() {
        if line.contains("mean_volume:") {
            if let Some(v) = line.split("mean_volume:").nth(1) {
                let num = v.trim().trim_end_matches(" dB").trim();
                if let Ok(n) = num.parse::<f64>() {
                    return Ok(n);
                }
            }
        }
    }
    Err("volumedetect: mean_volume not found".to_string())
}

impl ToolRegistry for VideoTools {
    fn specs(&self) -> Vec<ToolSpec> {
        let obj = |props: Value, required: Value| {
            json!({"type": "object", "properties": props, "required": required})
        };
        vec![
            ToolSpec::new(
                "plan_video",
                "Plan a video: apply a studio template (news/tutorial/promo) to a \
                 script and fix a render preset; validates and saves the project",
                obj(
                    json!({
                        "template": {"type": "string"},
                        "preset": {"type": "string"},
                        "title": {"type": "string"},
                        "language": {"type": "string"},
                        "script": {"type": "string"},
                        "derived_keywords": {"type": "array", "items": {"type": "string"}}
                    }),
                    json!(["template", "preset", "script"]),
                ),
            ),
            ToolSpec::new(
                "plan_voiceover",
                "Detect the local TTS provider and plan per-scene voiceover segments",
                obj(json!({}), json!([])),
            ),
            ToolSpec::new(
                "make_subtitles",
                "Generate and validate subtitle cues (SRT/ASS) from scene narration",
                obj(json!({}), json!([])),
            ),
            ToolSpec::new(
                "render_video",
                "Render the planned project to a real MP4 (ffmpeg) with muxed subtitles",
                obj(
                    json!({"output_file": {"type": "string"}}),
                    json!(["output_file"]),
                ),
            ),
            ToolSpec::new(
                "probe_video",
                "Probe the rendered MP4 with ffprobe, grab a frame, check luma and audio",
                obj(json!({}), json!([])),
            )
            .read_only(),
            ToolSpec::new(
                "write_delivery_note",
                "Write the delivery note for the finished, probe-verified video",
                obj(json!({"summary": {"type": "string"}}), json!(["summary"])),
            ),
        ]
    }

    fn dispatch(&self, call: &ToolCall) -> Result<String, String> {
        let started = Instant::now();
        let result = match call.name.as_str() {
            "plan_video" => self.plan_video(&call.arguments),
            "plan_voiceover" => self.plan_voiceover_tool(),
            "make_subtitles" => self.make_subtitles(),
            "render_video" => self.render_video(&call.arguments),
            "probe_video" => self.probe_video(),
            "write_delivery_note" => self.write_delivery_note(&call.arguments),
            other => Err(format!("unknown tool: {other}")),
        };
        let summary = match &result {
            Ok(text) => text.clone(),
            Err(e) => format!("ERROR: {e}"),
        };
        self.executions.lock().unwrap().push(json!({
            "call_id": call.id,
            "tool": call.name,
            "ok": result.is_ok(),
            "summary": summary,
            "duration_ms": started.elapsed().as_millis() as u64
        }));
        result
    }
}
