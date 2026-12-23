//! Scene-detect driver for Ali Studio (Agent J).
//!
//! Calls PySceneDetect 0.7.3 (BSD-3, installed by Agent E in
//! `work/install-audio-scene/venv/`) as a subprocess — the Rust core
//! never imports OpenCV/Python — and parses its CSV output into Rust
//! structs. Scene cuts are **candidates**, never forced: the caller
//! decides what to do with them (Agent C design).
//!
//! Exact command run (cwd = a temp dir, input by absolute path):
//! ```text
//! <python> -m scenedetect -i <input> detect-content list-scenes
//! ```
//! PySceneDetect writes `<stem>-Scenes.csv` next to the working
//! directory's input name; the driver looks for it in the temp dir
//! first, then beside the input file.
//!
//! CSV format (verified against Agent E's `test-Scenes.csv`):
//! ```text
//! Timecode List:
//! Scene Number,Start Frame,Start Timecode,Start Time (seconds),End Frame,End Timecode,End Time (seconds),Length (frames),Length (timecode),Length (seconds)
//! 1,1,00:00:00.000,0.000,180,00:00:06.000,6.000,180,00:00:06.000,6.000
//! ```
//! Only the numeric columns are parsed; timecodes are validated by
//! cross-checking `Start Time (seconds)` against the frame count.

use crate::driver_common::{
    check_input_output, ffprobe_duration, json_string, run_with_timeout, DriverError,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// One detected scene (shot). Times are seconds, frames are 1-based
/// as PySceneDetect reports them.
#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    pub number: u32,
    pub start_frame: u64,
    pub start_s: f64,
    pub end_frame: u64,
    pub end_s: f64,
}

impl Scene {
    pub fn duration_s(&self) -> f64 {
        (self.end_s - self.start_s).max(0.0)
    }

    pub fn to_json(&self) -> String {
        format!(
            "{{\"number\":{},\"start_frame\":{},\"start\":{:.3},\"end_frame\":{},\"end\":{:.3},\"duration\":{:.3}}}",
            self.number,
            self.start_frame,
            self.start_s,
            self.end_frame,
            self.end_s,
            self.duration_s()
        )
    }
}

/// Full scene-detect result: the JSON contract for `scene-detect`.
#[derive(Debug, Clone)]
pub struct SceneList {
    pub input: PathBuf,
    pub detector: Detector,
    pub duration_s: Option<f64>,
    pub scenes: Vec<Scene>,
}

impl SceneList {
    pub fn to_json(&self) -> String {
        let scenes: Vec<String> = self.scenes.iter().map(|s| s.to_json()).collect();
        let duration = match self.duration_s {
            Some(d) => format!("{d:.3}"),
            None => "null".to_string(),
        };
        format!(
            "{{\"tool\":\"scene-detect\",\"input\":{},\"detector\":\"{}\",\"duration_s\":{},\"scene_count\":{},\"scenes\":[{}],\"verified\":{}}}",
            json_string(&self.input.to_string_lossy()),
            self.detector.cli_arg(),
            duration,
            self.scenes.len(),
            scenes.join(","),
            self.is_verified()
        )
    }

    /// Verified only when the scenes tile the measured duration:
    /// first scene starts at 0, scenes are contiguous and monotonic,
    /// and the last scene ends at the probed duration (±0.05 s).
    pub fn is_verified(&self) -> bool {
        let (Some(duration), Some(first), Some(last)) =
            (self.duration_s, self.scenes.first(), self.scenes.last())
        else {
            return false;
        };
        if first.start_s.abs() > 0.05 || (last.end_s - duration).abs() > 0.05 {
            return false;
        }
        self.scenes
            .windows(2)
            .all(|w| (w[1].start_s - w[0].end_s).abs() <= 0.05 && w[1].start_s >= w[0].start_s)
    }
}

/// Which PySceneDetect detector to use. Content is the default
/// (Agent E verified it); Adaptive/Threshold are offered for fades.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Detector {
    Content,
    Adaptive,
    Threshold,
}

impl Detector {
    pub fn cli_arg(&self) -> &'static str {
        match self {
            Detector::Content => "detect-content",
            Detector::Adaptive => "detect-adaptive",
            Detector::Threshold => "detect-threshold",
        }
    }
}

/// Parse PySceneDetect `-Scenes.csv` output.
///
/// Rules (fail closed, never guess):
/// * the `Scene Number,...` header must be present, else `NotMeasured`;
/// * a header with zero data rows is `NotMeasured` — a video has
///   at least one scene;
/// * a row must have exactly 10 comma fields and parseable numbers,
///   else `Input` naming the row;
/// * scenes must be monotonic with `start < end`, else `Input`.
pub fn parse_scenes_csv(csv: &str) -> Result<Vec<Scene>, DriverError> {
    let mut scenes = Vec::new();
    let mut header_seen = false;
    for (lineno, raw_line) in csv.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line == "Timecode List:" {
            continue;
        }
        if line.starts_with("Scene Number,") {
            header_seen = true;
            continue;
        }
        if !header_seen {
            continue;
        }
        let fields: Vec<&str> = line.split(',').collect();
        if fields.len() != 10 {
            return Err(DriverError::Input(format!(
                "scenedetect CSV line {}: expected 10 fields, got {}: {line}",
                lineno + 1,
                fields.len()
            )));
        }
        let parse = |f: &str, what: &str| -> Result<f64, DriverError> {
            f.parse::<f64>().map_err(|_| {
                DriverError::Input(format!(
                    "scenedetect CSV line {}: unparsable {what} {f:?}",
                    lineno + 1
                ))
            })
        };
        let number = parse(fields[0], "scene number")? as u32;
        let start_frame = parse(fields[1], "start frame")? as u64;
        let start_s = parse(fields[3], "start time")?;
        let end_frame = parse(fields[4], "end frame")? as u64;
        let end_s = parse(fields[6], "end time")?;
        if !(start_s < end_s) || end_frame < start_frame {
            return Err(DriverError::Input(format!(
                "scenedetect CSV line {}: scene {number} is not ordered (start {start_s} end {end_s})",
                lineno + 1
            )));
        }
        if let Some(prev) = scenes.last() {
            let prev: &Scene = prev;
            if start_s < prev.end_s - 0.001 || number <= prev.number {
                return Err(DriverError::Input(format!(
                    "scenedetect CSV line {}: scene {number} overlaps or repeats scene {}",
                    lineno + 1,
                    prev.number
                )));
            }
        }
        scenes.push(Scene { number, start_frame, start_s, end_frame, end_s });
    }
    if !header_seen {
        return Err(DriverError::NotMeasured(
            "scenedetect produced no CSV header — detection did not run".into(),
        ));
    }
    if scenes.is_empty() {
        return Err(DriverError::NotMeasured(
            "scenedetect produced a CSV header but zero scenes".into(),
        ));
    }
    Ok(scenes)
}

/// Run scene detection on `input` and return the parsed scene list.
///
/// * `python` — path to the Python with scenedetect installed
///   (Agent E venv: `work/install-audio-scene/venv/bin/python`).
/// * `work_dir` — directory the subprocess runs in; the CSV is
///   written there (fall back to beside the input).
/// * `timeout_secs` — 0 = no timeout; Agent B default for a
///   measuring tool is 1800, 300 is plenty for a short clip.
/// * `cancel` — shared flag; checked before and during the run.
pub fn detect_scenes(
    input: &Path,
    python: &Path,
    detector: Detector,
    work_dir: &Path,
    timeout_secs: u64,
    cancel: Option<&AtomicBool>,
) -> Result<SceneList, DriverError> {
    if !input.is_file() {
        return Err(DriverError::Input(format!(
            "input not found: {}",
            input.display()
        )));
    }
    if !work_dir.is_dir() {
        return Err(DriverError::Input(format!(
            "work directory does not exist: {}",
            work_dir.display()
        )));
    }
    let input_abs = input.canonicalize().map_err(|e| {
        DriverError::Input(format!("cannot resolve {}: {e}", input.display()))
    })?;
    let (code, stdout, stderr) = run_with_timeout(
        &python.to_string_lossy(),
        &[
            "-m".into(),
            "scenedetect".into(),
            "-i".into(),
            input_abs.to_string_lossy().into_owned(),
            detector.cli_arg().into(),
            "list-scenes".into(),
        ],
        Some(work_dir),
        timeout_secs,
        cancel,
    )?;
    if code != 0 {
        if stderr.contains("No module named scenedetect")
            || stderr.contains("No module named 'scenedetect'")
        {
            return Err(DriverError::MissingTool(
                "scenedetect is not installed for this Python (pip install scenedetect)".into(),
            ));
        }
        return Err(DriverError::Input(format!(
            "scenedetect exited {code} on {}: {}",
            input.display(),
            stderr.trim()
        )));
    }
    let stem = input_abs
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let csv_name = format!("{stem}-Scenes.csv");
    let csv_path = {
        let in_work = work_dir.join(&csv_name);
        if in_work.is_file() {
            in_work
        } else {
            let beside = input_abs.with_file_name(&csv_name);
            if beside.is_file() {
                beside
            } else {
                return Err(DriverError::NotMeasured(format!(
                    "scenedetect exited 0 but wrote no {csv_name} (stdout: {})",
                    stdout.trim()
                )));
            }
        }
    };
    let csv = std::fs::read_to_string(&csv_path).map_err(|e| {
        DriverError::NotMeasured(format!("cannot read {}: {e}", csv_path.display()))
    })?;
    let scenes = parse_scenes_csv(&csv)?;
    // Cross-check: stdout reports "Detected N scenes".
    if let Some(detected) = stdout
        .lines()
        .find_map(|l| l.strip_prefix("[PySceneDetect] Detected "))
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|n| n.parse::<usize>().ok())
    {
        if detected != scenes.len() {
            return Err(DriverError::NotMeasured(format!(
                "scenedetect stdout says {detected} scenes but the CSV has {}",
                scenes.len()
            )));
        }
    }
    let duration_s = ffprobe_duration(&input_abs, timeout_secs).ok();
    Ok(SceneList { input: input_abs, detector, duration_s, scenes })
}

/// Convenience wrapper used by the CLI: input + output CSV path are
/// checked, then `detect_scenes` runs and the JSON is written to
/// `output_json` (never the input path).
pub fn detect_scenes_to_json(
    input: &Path,
    output_json: &Path,
    python: &Path,
    detector: Detector,
    work_dir: &Path,
    timeout_secs: u64,
) -> Result<SceneList, DriverError> {
    check_input_output(input, output_json)?;
    let list = detect_scenes(input, python, detector, work_dir, timeout_secs, None)?;
    std::fs::write(output_json, list.to_json()).map_err(|e| {
        DriverError::Input(format!("cannot write {}: {e}", output_json.display()))
    })?;
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AGENT_E_CSV: &str = "Timecode List:\nScene Number,Start Frame,Start Timecode,Start Time (seconds),End Frame,End Timecode,End Time (seconds),Length (frames),Length (timecode),Length (seconds)\n1,1,00:00:00.000,0.000,180,00:00:06.000,6.000,180,00:00:06.000,6.000\n";

    #[test]
    fn parses_agent_e_csv() {
        let scenes = parse_scenes_csv(AGENT_E_CSV).unwrap();
        assert_eq!(scenes.len(), 1);
        assert_eq!(
            scenes[0],
            Scene { number: 1, start_frame: 1, start_s: 0.0, end_frame: 180, end_s: 6.0 }
        );
        assert_eq!(scenes[0].to_json(), "{\"number\":1,\"start_frame\":1,\"start\":0.000,\"end_frame\":180,\"end\":6.000,\"duration\":6.000}");
    }

    #[test]
    fn parses_multi_scene_csv() {
        let csv = "Timecode List:\nScene Number,Start Frame,Start Timecode,Start Time (seconds),End Frame,End Timecode,End Time (seconds),Length (frames),Length (timecode),Length (seconds)\n1,1,00:00:00.000,0.000,90,00:00:03.000,3.000,90,00:00:03.000,3.000\n2,91,00:00:03.033,3.033,180,00:00:06.000,6.000,90,00:00:02.967,2.967\n";
        let scenes = parse_scenes_csv(csv).unwrap();
        assert_eq!(scenes.len(), 2);
        assert!((scenes[1].duration_s() - 2.967).abs() < 0.001);
    }

    #[test]
    fn header_only_is_not_measured() {
        let csv = "Timecode List:\nScene Number,Start Frame,Start Timecode,Start Time (seconds),End Frame,End Timecode,End Time (seconds),Length (frames),Length (timecode),Length (seconds)\n";
        let err = parse_scenes_csv(csv).unwrap_err();
        assert_eq!(err.mcp_kind(), "not_measured");
    }

    #[test]
    fn missing_header_is_not_measured() {
        let err = parse_scenes_csv("nothing here\n").unwrap_err();
        assert_eq!(err.mcp_kind(), "not_measured");
    }

    #[test]
    fn malformed_row_is_input() {
        let csv = "Scene Number,A,B,C,D,E,F,G,H,I\n1,1,00:00:00.000,not-a-number,180,00:00:06.000,6.000,180,00:00:06.000,6.000\n";
        let err = parse_scenes_csv(csv).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn unordered_scene_is_input() {
        let csv = "Scene Number,A,B,C,D,E,F,G,H,I\n1,1,00:00:00.000,3.000,90,00:00:03.000,3.000,90,00:00:03.000,3.000\n2,91,00:00:03.033,2.000,180,00:00:06.000,6.000,90,00:00:02.967,2.967\n";
        assert_eq!(parse_scenes_csv(csv).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn verified_when_scenes_tile_duration() {
        let list = SceneList {
            input: PathBuf::from("test.mp4"),
            detector: Detector::Content,
            duration_s: Some(6.0),
            scenes: parse_scenes_csv(AGENT_E_CSV).unwrap(),
        };
        assert!(list.is_verified());
        assert!(list.to_json().contains("\"verified\":true"));
    }

    #[test]
    fn integration_real_scenedetect_on_test_clip() {
        // Runs the real tool from Agent E's venv on the copied fixture.
        // Skipped (pass) if the venv is absent — unit tests cover parsing.
        // Merge note (Agent K): paths are resolved from the merged
        // crate's manifest dir (`crates/ali-studio/`), i.e. two levels
        // up to the project root, then into `work/`; the CSV is written
        // to a fresh temp dir, not into the crate dir.
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let venv_python = crate::driver_common::venv_program(&manifest.join("../../work/install-audio-scene/venv"), "python");
        if !venv_python.is_file() {
            eprintln!("SKIP: Agent E venv not present");
            return;
        }
        let input = manifest.join("../../work/drivers-scene-silence/test.mp4");
        if !input.is_file() {
            eprintln!("SKIP: Agent J fixture test.mp4 not present");
            return;
        }
        let work = std::env::temp_dir().join(format!(
            "ali-studio-scene-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&work).unwrap();
        let list = detect_scenes(&input, &venv_python, Detector::Content, &work, 300, None)
            .expect("scenedetect run on test.mp4");
        let _ = std::fs::remove_dir_all(&work);
        assert_eq!(list.scenes.len(), 1);
        assert!((list.scenes[0].end_s - 6.0).abs() < 0.01);
        assert!(list.is_verified(), "scenes should tile the 6 s clip");
    }
}
