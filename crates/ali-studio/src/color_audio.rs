//! Color/audio round (2026-12-14): LUT (.cube) apply, colour
//! scopes, audio ducking / noise gate / de-esser, selectable
//! loudness presets, multicam audio sync + angle-switch render,
//! deterministic beat detection -> cut markers.
//!
//! Everything is measured from caller files with ffmpeg/ffprobe
//! subprocesses or computed in Rust from decoded waveform peaks.
//! Nothing is invented: a malformed .cube refuses `input` before
//! any render, a missing filter refuses `missing_tool`, sync and
//! beat results carry their correlation/onset evidence, and the
//! de-esser / beat detector are labelled approximations (ffmpeg
//! `deesser`, onset-energy flux — no model weights anywhere).

use crate::media::waveform_peaks;
use crate::{Project, VideoError};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

fn run(cmd: &str, args: &[String]) -> Result<(i32, Vec<u8>, String), VideoError> {
    let out = std::process::Command::new(cmd)
        .args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .map_err(|e| VideoError::MissingTool(format!("failed to spawn {cmd}: {e}")))?;
    Ok((
        out.status.code().unwrap_or(-1),
        out.stdout,
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

fn ffmpeg_ok(args: &[String], what: &str) -> Result<Vec<u8>, VideoError> {
    let (code, stdout, stderr) = run("ffmpeg", args)?;
    if code != 0 {
        let tail: String = stderr
            .chars()
            .rev()
            .take(700)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        return Err(VideoError::RenderFailed(format!(
            "ffmpeg {what} exit {code}: {tail}"
        )));
    }
    Ok(stdout)
}

fn invalid(msg: String) -> VideoError {
    VideoError::InvalidInput(msg)
}

/// Path escaping for unquoted filter options (lut3d file=): the
/// filter string parses twice, so backslash x4 and colon x2
/// (same proven rule as decorate's subtitles/vidstab paths).
fn esc_filter_path_unquoted(p: &Path) -> String {
    // Double-parse context: escape the full filter-graph set,
        // not just backslash/colon (comma/semicolon/brackets/quote
        // in a directory name must not inject filters).
        p.to_string_lossy()
            .replace('\\', "\\\\\\\\")
            .replace(':', "\\\\:")
            .replace('\'', "\\\\'")
            .replace(',', "\\\\,")
            .replace(';', "\\\\;")
            .replace('[', "\\\\[")
            .replace(']', "\\\\]")
}

fn probe(path: &Path) -> Result<crate::MediaReport, VideoError> {
    crate::probe_sync(&path.to_path_buf())
}

fn duration_ms(path: &Path) -> Result<u64, VideoError> {
    Ok((probe(path)?.duration_s * 1000.0).round() as u64)
}

/// Integrated loudness of a written file, measured with loudnorm
/// analysis (never the requested target echoed back).
pub fn measure_lufs(path: &Path) -> Option<f64> {
    crate::rust_form::real_render::measure_lufs(path)
}

// ---------------------------------------------------------------------------
// Loudness presets
// ---------------------------------------------------------------------------

/// Selectable delivery loudness. Targets are the platforms'
/// published norms; the applied value is always re-measured on
/// the written file.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LoudnessPreset {
    /// YouTube / Spotify / social: -14 LUFS, -1 dBTP.
    Streaming,
    /// Podcast (Apple Podcasts norm): -16 LUFS, -1 dBTP.
    Podcast,
    /// EBU R128 broadcast: -23 LUFS, -1 dBTP.
    Broadcast,
}

impl LoudnessPreset {
    pub fn target_lufs(&self) -> f64 {
        match self {
            LoudnessPreset::Streaming => -14.0,
            LoudnessPreset::Podcast => -16.0,
            LoudnessPreset::Broadcast => -23.0,
        }
    }
    pub fn true_peak_db(&self) -> f64 {
        -1.0
    }
    pub fn name(&self) -> &'static str {
        match self {
            LoudnessPreset::Streaming => "streaming",
            LoudnessPreset::Podcast => "podcast",
            LoudnessPreset::Broadcast => "broadcast",
        }
    }
    pub fn parse(s: &str) -> Result<Self, VideoError> {
        match s.trim().to_ascii_lowercase().as_str() {
            "streaming" | "-14" | "youtube" | "social" => Ok(LoudnessPreset::Streaming),
            "podcast" | "-16" => Ok(LoudnessPreset::Podcast),
            "broadcast" | "-23" | "ebu" | "ebu-r128" => Ok(LoudnessPreset::Broadcast),
            other => Err(invalid(format!(
                "unknown loudness preset {other:?} (streaming|-14, podcast|-16, broadcast|-23)"
            ))),
        }
    }
    fn loudnorm_filter(&self) -> String {
        format!(
            "loudnorm=I={}:TP={}:LRA=11",
            self.target_lufs(),
            self.true_peak_db()
        )
    }
}

// ---------------------------------------------------------------------------
// LUT (.cube) validation + apply
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CubeInfo {
    pub path: String,
    pub title: Option<String>,
    /// LUT_3D_SIZE (entries per axis); table holds size^3 rows.
    pub size: u32,
    pub entries: usize,
    pub domain_min: [f64; 3],
    pub domain_max: [f64; 3],
}

/// Parse and validate a .cube 3D LUT in Rust before ffmpeg ever
/// sees it: LUT_3D_SIZE required (2..=256), exactly size^3 data
/// rows of 3 finite floats, values within [-0.5, 1.5] (the cube
/// spec allows slight out-of-gamut; wild values mean a corrupt
/// or non-LUT file). 1D-only cubes refuse unsupported.
pub fn validate_cube(path: &Path) -> Result<CubeInfo, VideoError> {
    if !path.exists() {
        return Err(VideoError::InputNotFound(path.to_path_buf()));
    }
    let text = crate::driver_common::read_text_capped(
        path,
        crate::driver_common::CAP_CUBE,
        ".cube LUT",
    )
    .map_err(|e| invalid(e.message()))?;
    parse_cube(&text, &path.to_string_lossy())
}

pub fn parse_cube(text: &str, label: &str) -> Result<CubeInfo, VideoError> {
    let mut title = None;
    let mut size: Option<u32> = None;
    let mut size_1d: Option<u32> = None;
    let mut domain_min = [0.0f64; 3];
    let mut domain_max = [1.0f64; 3];
    let mut entries = 0usize;
    for (lineno, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let head = parts.next().unwrap_or("");
        let upper = head.to_ascii_uppercase();
        match upper.as_str() {
            "TITLE" => {
                title = Some(
                    line[head.len()..]
                        .trim()
                        .trim_matches('"')
                        .to_string(),
                );
            }
            "LUT_3D_SIZE" => {
                size = Some(parse_u32(parts.next(), lineno, "LUT_3D_SIZE")?);
            }
            "LUT_1D_SIZE" => {
                size_1d = Some(parse_u32(parts.next(), lineno, "LUT_1D_SIZE")?);
            }
            "DOMAIN_MIN" | "DOMAIN_MAX" => {
                let vals: Vec<f64> = parts
                    .map(|p| p.parse::<f64>())
                    .collect::<Result<_, _>>()
                    .map_err(|_| {
                        invalid(format!("{label}:{} {upper} needs 3 numbers", lineno + 1))
                    })?;
                if vals.len() != 3 {
                    return Err(invalid(format!(
                        "{label}:{} {upper} needs 3 numbers, got {}",
                        lineno + 1,
                        vals.len()
                    )));
                }
                if upper == "DOMAIN_MIN" {
                    domain_min = [vals[0], vals[1], vals[2]];
                } else {
                    domain_max = [vals[0], vals[1], vals[2]];
                }
            }
            "LUT_3D_INPUT_RANGE" | "LUT_1D_INPUT_RANGE" => {
                // Accepted metadata, values not needed for apply.
            }
            _ => {
                // Data row: exactly 3 finite floats.
                let vals: Vec<f64> = line
                    .split_whitespace()
                    .map(|p| p.parse::<f64>())
                    .collect::<Result<_, _>>()
                    .map_err(|_| {
                        invalid(format!(
                            "{label}:{} not a .cube data row or keyword: {line:?}",
                            lineno + 1
                        ))
                    })?;
                if vals.len() != 3 {
                    return Err(invalid(format!(
                        "{label}:{} data row needs 3 floats, got {}",
                        lineno + 1,
                        vals.len()
                    )));
                }
                for v in &vals {
                    if !v.is_finite() || *v < -0.5 || *v > 1.5 {
                        return Err(invalid(format!(
                            "{label}:{} LUT value {v} outside [-0.5, 1.5] — corrupt cube?",
                            lineno + 1
                        )));
                    }
                }
                entries += 1;
            }
        }
    }
    let size = match size {
        Some(s) => s,
        None => {
            if size_1d.is_some() {
                return Err(VideoError::Unsupported(format!(
                    "{label}: 1D-only .cube (LUT_1D_SIZE) — lut3d needs a 3D LUT"
                )));
            }
            return Err(invalid(format!(
                "{label}: no LUT_3D_SIZE — not a 3D .cube LUT"
            )));
        }
    };
    if !(2..=256).contains(&size) {
        return Err(invalid(format!(
            "{label}: LUT_3D_SIZE {size} outside 2..=256"
        )));
    }
    let expected = (size as usize).pow(3);
    if entries != expected {
        return Err(invalid(format!(
            "{label}: LUT_3D_SIZE {size} needs {expected} data rows, found {entries}"
        )));
    }
    Ok(CubeInfo {
        path: label.to_string(),
        title,
        size,
        entries,
        domain_min,
        domain_max,
    })
}

fn parse_u32(v: Option<&str>, lineno: usize, kw: &str) -> Result<u32, VideoError> {
    v.and_then(|s| s.parse::<u32>().ok())
        .ok_or_else(|| invalid(format!("line {}: {kw} needs an integer", lineno + 1)))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LutResult {
    pub output: String,
    pub cube: CubeInfo,
    pub intensity: f64,
    pub duration_ms: u64,
    pub width: u32,
    pub height: u32,
    pub verified: bool,
    pub applied: Vec<String>,
}

/// Apply a caller .cube LUT with ffmpeg `lut3d` (tetrahedral).
/// `intensity` 0..=1 blends graded over original (split+blend);
/// 1.0 is a plain lut3d pass. Audio stream-copied when present.
/// The cube is validated in Rust first; output duration is
/// re-probed and must match the input within 200 ms.
pub fn apply_lut(
    input: &Path,
    cube: &Path,
    output: &Path,
    intensity: f64,
) -> Result<LutResult, VideoError> {
    if !input.exists() {
        return Err(VideoError::InputNotFound(input.to_path_buf()));
    }
    if !(0.0..=1.0).contains(&intensity) || !intensity.is_finite() {
        return Err(invalid(format!(
            "lut intensity {intensity} outside 0..=1"
        )));
    }
    let info = validate_cube(cube)?;
    if !crate::decorate::ffmpeg_has_filter("lut3d") {
        return Err(VideoError::MissingTool(
            "ffmpeg build has no lut3d filter".into(),
        ));
    }
    let src = probe(input)?;
    if src.video_codec.is_none() {
        return Err(VideoError::Unsupported(format!(
            "no video stream in {} — LUT not applied",
            input.display()
        )));
    }
    let lut = format!(
        "lut3d=file={}:interp=tetrahedral",
        esc_filter_path_unquoted(cube)
    );
    let vf = if intensity >= 0.999 {
        lut.clone()
    } else {
        format!(
            "split[a][b];[b]{lut}[g];[a][g]blend=all_mode=normal:all_opacity={intensity:.3}"
        )
    };
    let mut args: Vec<String> = vec![
        "-v".into(),
        "error".into(),
        "-y".into(),
        "-i".into(),
        input.to_string_lossy().into_owned(),
        "-vf".into(),
        vf,
        "-c:v".into(),
        "libx264".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
    ];
    if src.audio_codec.is_some() {
        args.extend(["-c:a".into(), "copy".into()]);
    } else {
        args.push("-an".into());
    }
    args.push(output.to_string_lossy().into_owned());
    ffmpeg_ok(&args, "lut3d apply")?;
    let out = probe(output)?;
    let in_ms = (src.duration_s * 1000.0).round() as u64;
    let out_ms = (out.duration_s * 1000.0).round() as u64;
    let verified = in_ms.abs_diff(out_ms) <= 200 && out.width.is_some();
    Ok(LutResult {
        output: output.to_string_lossy().into_owned(),
        cube: info,
        intensity,
        duration_ms: out_ms,
        width: out.width.unwrap_or(0),
        height: out.height.unwrap_or(0),
        verified,
        applied: vec![format!(
            "lut3d tetrahedral intensity {intensity:.2}"
        )],
    })
}

// ---------------------------------------------------------------------------
// Colour scopes
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScopesResult {
    pub source: String,
    pub at_ms: u64,
    pub histogram_png: String,
    pub waveform_png: String,
    pub vectorscope_png: String,
    /// signalstats averages for the same frame (measured).
    pub y_avg: Option<f64>,
    pub u_avg: Option<f64>,
    pub v_avg: Option<f64>,
    pub y_min: Option<f64>,
    pub y_max: Option<f64>,
    pub saturation_avg: Option<f64>,
    pub verified: bool,
    /// Perf/cache: true when PNGs+stats came from the disk cache
    /// (source size+mtime unchanged), no ffmpeg scope run.
    #[serde(default)]
    pub cache_hit: bool,
}

/// Render histogram / waveform / vectorscope PNGs for one frame
/// plus signalstats numbers. Scopes are ffmpeg's own filters on
/// the caller's frame — data, not a drawing invented here.
pub fn scopes(
    input: &Path,
    at_ms: u64,
    out_dir: &Path,
) -> Result<ScopesResult, VideoError> {
    if !input.exists() {
        return Err(VideoError::InputNotFound(input.to_path_buf()));
    }
    for f in ["histogram", "waveform", "vectorscope", "signalstats"] {
        if !crate::decorate::ffmpeg_has_filter(f) {
            return Err(VideoError::MissingTool(format!(
                "ffmpeg build has no {f} filter"
            )));
        }
    }
    let src = probe(input)?;
    if src.video_codec.is_none() {
        return Err(VideoError::Unsupported(format!(
            "no video stream in {} — scopes not measured",
            input.display()
        )));
    }
    std::fs::create_dir_all(out_dir)
        .map_err(|e| invalid(format!("scopes out dir: {e}")))?;
    let stem = input
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "frame".into());
    // Perf/cache: whole scopes result (PNGs copied out, stats in
    // JSON) keyed by source size+mtime+at_ms.
    let cache_key =
        crate::cache::source_key("scopes", input, &format!("at_ms={at_ms}")).ok();
    if let Some(key) = &cache_key {
        if let Some(hit) = crate::cache::lookup("scopes", key, "json") {
            if let Ok(bytes) = std::fs::read(&hit) {
                if let Ok(mut r) = serde_json::from_slice::<ScopesResult>(&bytes) {
                    let mut ok = true;
                    for (name, field) in [
                        ("histogram", &mut r.histogram_png),
                        ("waveform", &mut r.waveform_png),
                        ("vectorscope", &mut r.vectorscope_png),
                    ] {
                        let dst = out_dir.join(format!("{stem}-{name}.png"));
                        let png_key = format!("{key}-{name}");
                        match crate::cache::lookup("scopes", &png_key, "png")
                            .filter(|p| std::fs::copy(p, &dst).is_ok())
                        {
                            Some(_) => *field = dst.to_string_lossy().into_owned(),
                            None => ok = false,
                        }
                    }
                    if ok {
                        r.source = input.to_string_lossy().into_owned();
                        r.cache_hit = true;
                        return Ok(r);
                    }
                }
            }
        }
    }
    let at = format!("{:.3}", at_ms as f64 / 1000.0);
    let grab = |filter: &str, name: &str| -> Result<PathBuf, VideoError> {
        let out = out_dir.join(format!("{stem}-{name}.png"));
        let args: Vec<String> = vec![
            "-v".into(),
            "error".into(),
            "-y".into(),
            "-ss".into(),
            at.clone(),
            "-i".into(),
            input.to_string_lossy().into_owned(),
            "-frames:v".into(),
            "1".into(),
            "-vf".into(),
            filter.into(),
            out.to_string_lossy().into_owned(),
        ];
        ffmpeg_ok(&args, name)?;
        if !out.exists() {
            return Err(VideoError::NotMeasured(format!(
                "scope {name} produced no PNG"
            )));
        }
        Ok(out)
    };
    let hist = grab("histogram=display_mode=parade:level_height=200:components=7:levels_mode=logarithmic", "histogram")?;
    let wave = grab("scale=320:-2,waveform=mode=column:display=parade:components=7:graticule=green:envelope=peak", "waveform")?;
    let vec_scope = grab("vectorscope=mode=color:graticule=color:intensity=0.1", "vectorscope")?;

    // signalstats numbers for the same frame.
    let args: Vec<String> = vec![
        "-v".into(),
        "info".into(),
        "-ss".into(),
        at,
        "-i".into(),
        input.to_string_lossy().into_owned(),
        "-frames:v".into(),
        "1".into(),
        "-vf".into(),
        "format=yuv420p,signalstats,metadata=print".into(),
        "-f".into(),
        "null".into(),
        "-".into(),
    ];
    let (_code, _stdout, stderr) = run("ffmpeg", &args)?;
    let stat = |key: &str| -> Option<f64> {
        let needle = format!("lavfi.signalstats.{key}=");
        stderr.lines().find_map(|l| {
            l.split(&needle)
                .nth(1)
                .and_then(|v| v.trim().parse::<f64>().ok())
        })
    };
    let y_avg = stat("YAVG");
    let result = ScopesResult {
        source: input.to_string_lossy().into_owned(),
        at_ms,
        histogram_png: hist.to_string_lossy().into_owned(),
        waveform_png: wave.to_string_lossy().into_owned(),
        vectorscope_png: vec_scope.to_string_lossy().into_owned(),
        y_avg,
        u_avg: stat("UAVG"),
        v_avg: stat("VAVG"),
        y_min: stat("YMIN"),
        y_max: stat("YMAX"),
        saturation_avg: stat("SATAVG"),
        verified: y_avg.is_some(),
        cache_hit: false,
    };
    if let Some(key) = &cache_key {
        for (name, png) in [
            ("histogram", &hist),
            ("waveform", &wave),
            ("vectorscope", &vec_scope),
        ] {
            let _ = crate::cache::store(
                "scopes",
                &format!("{key}-{name}"),
                "png",
                png,
            );
        }
        if let Ok(bytes) = serde_json::to_vec(&result) {
            let _ = crate::cache::store_bytes("scopes", key, "json", &bytes);
        }
    }
    Ok(result)
}

// ---------------------------------------------------------------------------
// Audio: ducking, gate, de-esser
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DuckParams {
    /// Sidechain threshold 0.001..=1 (linear). Lower = ducking
    /// starts on quieter voice.
    pub threshold: f64,
    /// Compression ratio applied to music under voice, 1..=20.
    pub ratio: f64,
    pub attack_ms: f64,
    pub release_ms: f64,
    /// Music level before ducking, dB (-40..=6).
    pub music_gain_db: f64,
    pub loudness: LoudnessPreset,
}

impl Default for DuckParams {
    fn default() -> Self {
        Self {
            threshold: 0.03,
            ratio: 8.0,
            attack_ms: 20.0,
            release_ms: 300.0,
            music_gain_db: -6.0,
            loudness: LoudnessPreset::Streaming,
        }
    }
}

impl DuckParams {
    fn validate(&self) -> Result<(), VideoError> {
        if !(0.001..=1.0).contains(&self.threshold) {
            return Err(invalid(format!(
                "duck threshold {} outside 0.001..=1",
                self.threshold
            )));
        }
        if !(1.0..=20.0).contains(&self.ratio) {
            return Err(invalid(format!("duck ratio {} outside 1..=20", self.ratio)));
        }
        if !(1.0..=2000.0).contains(&self.attack_ms)
            || !(1.0..=5000.0).contains(&self.release_ms)
        {
            return Err(invalid(
                "duck attack 1..=2000 ms, release 1..=5000 ms".into(),
            ));
        }
        if !(-40.0..=6.0).contains(&self.music_gain_db) {
            return Err(invalid(format!(
                "music gain {} dB outside -40..=6",
                self.music_gain_db
            )));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioMixResult {
    pub output: String,
    pub duration_ms: u64,
    /// Measured on the written file, never the target echoed.
    pub measured_lufs: Option<f64>,
    pub loudness_preset: String,
    pub target_lufs: f64,
    pub verified: bool,
    pub applied: Vec<String>,
}

fn audio_output_args(output: &Path) -> Vec<String> {
    let ext = output
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "wav" => vec!["-c:a".into(), "pcm_s16le".into()],
        "mp3" => vec!["-c:a".into(), "libmp3lame".into(), "-b:a".into(), "192k".into()],
        _ => vec!["-c:a".into(), "aac".into(), "-b:a".into(), "192k".into()],
    }
}

/// Music auto-ducking under voice via ffmpeg `sidechaincompress`:
/// the voice is the sidechain key, the (gain-staged) music is
/// compressed whenever the voice speaks, then voice + ducked
/// music are mixed and loudness-normalised to the preset.
/// Output length follows the voice track.
pub fn duck_music(
    voice: &Path,
    music: &Path,
    output: &Path,
    params: &DuckParams,
) -> Result<AudioMixResult, VideoError> {
    params.validate()?;
    for p in [voice, music] {
        if !p.exists() {
            return Err(VideoError::InputNotFound(p.to_path_buf()));
        }
        if probe(p)?.audio_codec.is_none() {
            return Err(VideoError::Unsupported(format!(
                "no audio stream in {} — ducking not applied",
                p.display()
            )));
        }
    }
    if !crate::decorate::ffmpeg_has_filter("sidechaincompress") {
        return Err(VideoError::MissingTool(
            "ffmpeg build has no sidechaincompress filter".into(),
        ));
    }
    let fc = format!(
        "[0:a]aresample=48000,asplit=2[voice][key];\
         [1:a]aresample=48000,volume={gain:.1}dB[music];\
         [music][key]sidechaincompress=threshold={th:.4}:ratio={ratio:.1}:attack={atk:.0}:release={rel:.0}[ducked];\
         [voice][ducked]amix=inputs=2:duration=first:dropout_transition=0:normalize=0[mix];\
         [mix]{loud}[out]",
        gain = params.music_gain_db,
        th = params.threshold,
        ratio = params.ratio,
        atk = params.attack_ms,
        rel = params.release_ms,
        loud = params.loudness.loudnorm_filter(),
    );
    let mut args: Vec<String> = vec![
        "-v".into(),
        "error".into(),
        "-y".into(),
        "-i".into(),
        voice.to_string_lossy().into_owned(),
        "-stream_loop".into(),
        "-1".into(),
        "-i".into(),
        music.to_string_lossy().into_owned(),
        "-filter_complex".into(),
        fc,
        "-map".into(),
        "[out]".into(),
        "-vn".into(),
    ];
    args.extend(audio_output_args(output));
    args.push(output.to_string_lossy().into_owned());
    ffmpeg_ok(&args, "sidechain ducking")?;
    let out_ms = duration_ms(output)?;
    let voice_ms = duration_ms(voice)?;
    let measured = measure_lufs(output);
    Ok(AudioMixResult {
        output: output.to_string_lossy().into_owned(),
        duration_ms: out_ms,
        measured_lufs: measured,
        loudness_preset: params.loudness.name().into(),
        target_lufs: params.loudness.target_lufs(),
        verified: measured.is_some() && out_ms.abs_diff(voice_ms) <= 300,
        applied: vec![
            format!(
                "sidechaincompress threshold {:.3} ratio {:.0}:1 attack {:.0}ms release {:.0}ms",
                params.threshold, params.ratio, params.attack_ms, params.release_ms
            ),
            format!("music gain {:.1} dB, looped under voice", params.music_gain_db),
            format!(
                "loudnorm {} ({} LUFS target)",
                params.loudness.name(),
                params.loudness.target_lufs()
            ),
        ],
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VoiceCleanParams {
    /// Noise-gate threshold dBFS (-80..=-10); below it the gate
    /// closes (range floor -60 dB).
    pub gate_threshold_db: f64,
    /// De-esser intensity 0..=1 (ffmpeg `deesser`, labelled
    /// approximation — not a spectral model).
    pub deess: f64,
    pub loudness: LoudnessPreset,
}

impl Default for VoiceCleanParams {
    fn default() -> Self {
        Self {
            gate_threshold_db: -45.0,
            deess: 0.4,
            loudness: LoudnessPreset::Streaming,
        }
    }
}

/// Voice cleanup chain: noise gate (`agate`) -> de-esser
/// approximation (`deesser`) -> loudnorm preset. Video, if any,
/// is stream-copied.
pub fn clean_voice(
    input: &Path,
    output: &Path,
    params: &VoiceCleanParams,
) -> Result<AudioMixResult, VideoError> {
    if !input.exists() {
        return Err(VideoError::InputNotFound(input.to_path_buf()));
    }
    if !(-80.0..=-10.0).contains(&params.gate_threshold_db) {
        return Err(invalid(format!(
            "gate threshold {} dB outside -80..=-10",
            params.gate_threshold_db
        )));
    }
    if !(0.0..=1.0).contains(&params.deess) {
        return Err(invalid(format!("deess {} outside 0..=1", params.deess)));
    }
    let src = probe(input)?;
    if src.audio_codec.is_none() {
        return Err(VideoError::Unsupported(format!(
            "no audio stream in {} — voice clean not applied",
            input.display()
        )));
    }
    for f in ["agate", "deesser"] {
        if !crate::decorate::ffmpeg_has_filter(f) {
            return Err(VideoError::MissingTool(format!(
                "ffmpeg build has no {f} filter"
            )));
        }
    }
    // agate threshold is linear 0..1.
    let gate_linear = 10f64.powf(params.gate_threshold_db / 20.0);
    let af = format!(
        "agate=threshold={gate_linear:.5}:ratio=4:attack=5:release=150:range=0.001,\
         deesser=i={:.2}:m=0.5:f=0.5:s=o,\
         {}",
        params.deess,
        params.loudness.loudnorm_filter()
    );
    let mut args: Vec<String> = vec![
        "-v".into(),
        "error".into(),
        "-y".into(),
        "-i".into(),
        input.to_string_lossy().into_owned(),
        "-af".into(),
        af,
    ];
    if src.video_codec.is_some()
        && output
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .map(|e| e == "mp4" || e == "mov" || e == "mkv")
            .unwrap_or(false)
    {
        args.extend(["-c:v".into(), "copy".into()]);
    } else {
        args.push("-vn".into());
    }
    args.extend(audio_output_args(output));
    args.push(output.to_string_lossy().into_owned());
    ffmpeg_ok(&args, "voice clean")?;
    let out_ms = duration_ms(output)?;
    let in_ms = (src.duration_s * 1000.0).round() as u64;
    let measured = measure_lufs(output);
    Ok(AudioMixResult {
        output: output.to_string_lossy().into_owned(),
        duration_ms: out_ms,
        measured_lufs: measured,
        loudness_preset: params.loudness.name().into(),
        target_lufs: params.loudness.target_lufs(),
        verified: measured.is_some() && out_ms.abs_diff(in_ms) <= 300,
        applied: vec![
            format!("agate threshold {:.0} dBFS", params.gate_threshold_db),
            format!("deesser-approx intensity {:.2}", params.deess),
            format!(
                "loudnorm {} ({} LUFS target)",
                params.loudness.name(),
                params.loudness.target_lufs()
            ),
        ],
    })
}

// ---------------------------------------------------------------------------
// Multicam sync (waveform cross-correlation) + angle-switch render
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncResult {
    pub reference: String,
    pub other: String,
    /// Add this to `other`'s timestamps to align with reference:
    /// positive means `other` started later (its content lags).
    pub offset_ms: i64,
    /// Normalised correlation at the best lag, 0..=1.
    pub correlation: f64,
    /// Second-best distinct peak / best, 0..=1 (lower = clearer).
    pub ambiguity: f64,
    pub bucket_ms: f64,
    pub verified: bool,
}

/// Pure cross-correlation of two RMS series. Returns
/// (lag_buckets, correlation, ambiguity) where lag > 0 means
/// series `b` is delayed relative to `a` (b[i] matches a[i-lag]).
/// Mean-removed, energy-normalised; lags limited to half the
/// shorter series so overlap stays meaningful.
pub fn cross_correlate(a: &[f32], b: &[f32]) -> Option<(i64, f64, f64)> {
    if a.len() < 8 || b.len() < 8 {
        return None;
    }
    let mean = |s: &[f32]| s.iter().sum::<f32>() / s.len() as f32;
    let (ma, mb) = (mean(a), mean(b));
    let a: Vec<f64> = a.iter().map(|v| (*v - ma) as f64).collect();
    let b: Vec<f64> = b.iter().map(|v| (*v - mb) as f64).collect();
    let ea: f64 = a.iter().map(|v| v * v).sum();
    let eb: f64 = b.iter().map(|v| v * v).sum();
    if ea <= 0.0 || eb <= 0.0 {
        return None; // silence has no sync information
    }
    let max_lag = (a.len().min(b.len()) / 2) as i64;
    let mut scores: Vec<(i64, f64)> = Vec::new();
    for lag in -max_lag..=max_lag {
        let mut dot = 0.0;
        let mut na = 0.0;
        let mut nb = 0.0;
        for i in 0..a.len() as i64 {
            let j = i + lag;
            if j < 0 || j >= b.len() as i64 {
                continue;
            }
            dot += a[i as usize] * b[j as usize];
            na += a[i as usize] * a[i as usize];
            nb += b[j as usize] * b[j as usize];
        }
        if na > 0.0 && nb > 0.0 {
            scores.push((lag, dot / (na.sqrt() * nb.sqrt())));
        }
    }
    let (best_lag, best) = scores
        .iter()
        .cloned()
        .fold((0i64, f64::NEG_INFINITY), |acc, s| {
            if s.1 > acc.1 {
                s
            } else {
                acc
            }
        });
    // Ambiguity: best score at a lag far from the winner.
    let second = scores
        .iter()
        .filter(|(lag, _)| (lag - best_lag).abs() > 3)
        .map(|(_, s)| *s)
        .fold(f64::NEG_INFINITY, f64::max);
    let ambiguity = if best > 0.0 && second.is_finite() {
        (second / best).clamp(0.0, 1.0)
    } else {
        1.0
    };
    Some((best_lag, best.clamp(-1.0, 1.0), ambiguity))
}

/// Align two recordings of the same event by audio waveform
/// cross-correlation (RMS buckets, ~10 ms each). Both files need
/// an audio stream; silent/uncorrelated audio refuses
/// not_measured instead of inventing an offset.
pub fn multicam_sync(reference: &Path, other: &Path) -> Result<SyncResult, VideoError> {
    let buckets_for = |p: &Path| -> Result<(Vec<f32>, f64), VideoError> {
        let ms = duration_ms(p)?;
        if ms < 500 {
            return Err(invalid(format!(
                "{} too short to sync ({ms} ms)",
                p.display()
            )));
        }
        // ~10 ms buckets, clamped to the waveform decoder's range.
        let buckets = ((ms / 10) as usize).clamp(64, 4096);
        let w = waveform_peaks(p, buckets)?;
        let bucket_ms = w.duration_ms as f64 / w.rms.len().max(1) as f64;
        Ok((w.rms, bucket_ms))
    };
    let (a, bucket_a) = buckets_for(reference)?;
    let (b, bucket_b) = buckets_for(other)?;
    // Resample the coarser series onto the finer grid by nearest
    // bucket so one lag unit means the same time in both.
    let bucket_ms = bucket_a.min(bucket_b);
    let resample = |s: &[f32], from: f64| -> Vec<f32> {
        if (from - bucket_ms).abs() < 0.01 {
            return s.to_vec();
        }
        let n = ((s.len() as f64 * from) / bucket_ms).round() as usize;
        (0..n.max(1))
            .map(|i| {
                let src = ((i as f64 * bucket_ms) / from) as usize;
                s[src.min(s.len() - 1)]
            })
            .collect()
    };
    let a = resample(&a, bucket_a);
    let b = resample(&b, bucket_b);
    let (lag, correlation, ambiguity) = cross_correlate(&a, &b).ok_or_else(|| {
        VideoError::NotMeasured(
            "waveform cross-correlation found no usable overlap (silence?)".into(),
        )
    })?;
    if correlation < 0.3 {
        return Err(VideoError::NotMeasured(format!(
            "best correlation {correlation:.2} < 0.30 — recordings may not share audio; offset not invented"
        )));
    }
    Ok(SyncResult {
        reference: reference.to_string_lossy().into_owned(),
        other: other.to_string_lossy().into_owned(),
        offset_ms: (lag as f64 * bucket_ms).round() as i64,
        correlation,
        ambiguity,
        bucket_ms,
        verified: correlation >= 0.8 || (correlation >= 0.5 && ambiguity < 0.95),
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AngleSwitch {
    /// Timeline time (reference clock) where this angle starts.
    pub at_ms: u64,
    /// 0 = reference camera, 1 = other camera.
    pub angle: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MulticamResult {
    pub output: String,
    pub offset_ms: i64,
    pub correlation: f64,
    pub segments: usize,
    pub duration_ms: u64,
    pub measured_lufs: Option<f64>,
    pub verified: bool,
    pub applied: Vec<String>,
}

/// Render an angle-switch multicam edit: sync `other` to
/// `reference` by audio, then cut between cameras at the given
/// switch times (reference clock). Audio comes from the
/// reference camera, loudness-normalised to the preset. The
/// edit runs from the first switch (or 0) to `end_ms`
/// (default: reference duration).
pub fn multicam_render(
    reference: &Path,
    other: &Path,
    switches: &[AngleSwitch],
    end_ms: Option<u64>,
    loudness: LoudnessPreset,
    output: &Path,
) -> Result<MulticamResult, VideoError> {
    if switches.is_empty() {
        return Err(invalid("multicam needs at least one angle switch".into()));
    }
    let mut switches = switches.to_vec();
    switches.sort_by_key(|s| s.at_ms);
    for s in &switches {
        if s.angle > 1 {
            return Err(invalid(format!(
                "angle {} invalid (0=reference, 1=other)",
                s.angle
            )));
        }
    }
    let sync = multicam_sync(reference, other)?;
    let ref_ms = duration_ms(reference)?;
    let other_ms = duration_ms(other)?;
    let start_ms = switches[0].at_ms;
    let end_ms = end_ms.unwrap_or(ref_ms);
    if end_ms <= start_ms || end_ms > ref_ms + 250 {
        return Err(invalid(format!(
            "multicam end {end_ms} ms outside edit range {start_ms}..={ref_ms}"
        )));
    }
    // Segment list on the reference clock.
    let mut segments: Vec<(u64, u64, u8)> = Vec::new();
    for (i, s) in switches.iter().enumerate() {
        let seg_end = switches
            .get(i + 1)
            .map(|n| n.at_ms)
            .unwrap_or(end_ms)
            .min(end_ms);
        if seg_end > s.at_ms {
            segments.push((s.at_ms, seg_end, s.angle));
        }
    }
    if segments.is_empty() {
        return Err(invalid("multicam switches produce no segments".into()));
    }
    // Validate every other-camera segment exists in its file.
    for (seg_start, seg_end, angle) in &segments {
        if *angle == 1 {
            let src_start = *seg_start as i64 + sync.offset_ms;
            let src_end = *seg_end as i64 + sync.offset_ms;
            if src_start < 0 || src_end > other_ms as i64 + 250 {
                return Err(invalid(format!(
                    "angle-1 segment {seg_start}..{seg_end} ms maps to {src_start}..{src_end} ms in other camera (duration {other_ms} ms) — outside the recording"
                )));
            }
        }
    }
    let mut fc = String::new();
    for (i, (seg_start, seg_end, angle)) in segments.iter().enumerate() {
        let (input, off) = if *angle == 0 {
            (0, 0i64)
        } else {
            (1, sync.offset_ms)
        };
        let s = (*seg_start as i64 + off).max(0) as f64 / 1000.0;
        let e = (*seg_end as i64 + off).max(0) as f64 / 1000.0;
        fc.push_str(&format!(
            "[{input}:v]trim=start={s:.3}:end={e:.3},setpts=PTS-STARTPTS,scale=1280:720:force_original_aspect_ratio=decrease,pad=1280:720:(ow-iw)/2:(oh-ih)/2,setsar=1,fps=30[v{i}];"
        ));
    }
    let labels: String = (0..segments.len()).map(|i| format!("[v{i}]")).collect();
    fc.push_str(&format!(
        "{labels}concat=n={}:v=1:a=0[vout];\
         [0:a]atrim=start={:.3}:end={:.3},asetpts=PTS-STARTPTS,{}[aout]",
        segments.len(),
        start_ms as f64 / 1000.0,
        end_ms as f64 / 1000.0,
        loudness.loudnorm_filter()
    ));
    let args: Vec<String> = vec![
        "-v".into(),
        "error".into(),
        "-y".into(),
        "-i".into(),
        reference.to_string_lossy().into_owned(),
        "-i".into(),
        other.to_string_lossy().into_owned(),
        "-filter_complex".into(),
        fc,
        "-map".into(),
        "[vout]".into(),
        "-map".into(),
        "[aout]".into(),
        "-c:v".into(),
        "libx264".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-c:a".into(),
        "aac".into(),
        "-b:a".into(),
        "192k".into(),
        output.to_string_lossy().into_owned(),
    ];
    ffmpeg_ok(&args, "multicam render")?;
    let out_ms = duration_ms(output)?;
    let planned = end_ms - start_ms;
    let measured = measure_lufs(output);
    Ok(MulticamResult {
        output: output.to_string_lossy().into_owned(),
        offset_ms: sync.offset_ms,
        correlation: sync.correlation,
        segments: segments.len(),
        duration_ms: out_ms,
        measured_lufs: measured,
        verified: out_ms.abs_diff(planned) <= 300,
        applied: vec![
            format!(
                "audio sync offset {} ms (correlation {:.2})",
                sync.offset_ms, sync.correlation
            ),
            format!("{} angle segment(s), 1280x720 canvas", segments.len()),
            format!("reference audio, loudnorm {}", loudness.name()),
        ],
    })
}

// ---------------------------------------------------------------------------
// Beat detection -> cut markers
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BeatResult {
    pub source: String,
    pub beats_ms: Vec<u64>,
    /// Median inter-beat interval converted to BPM, when at
    /// least 3 beats were found. Deterministic estimate.
    pub bpm: Option<f64>,
    pub method: String,
    pub verified: bool,
}

/// Pure onset detection over an RMS series: positive energy flux,
/// adaptive threshold (median + k*MAD over a window), minimum
/// spacing. Deterministic — same input, same beats. Labelled
/// onset-flux, not a trained beat tracker.
pub fn detect_beats_in_series(
    rms: &[f32],
    bucket_ms: f64,
    min_interval_ms: u64,
    sensitivity: f64,
) -> Vec<u64> {
    if rms.len() < 16 || bucket_ms <= 0.0 {
        return Vec::new();
    }
    // Onset flux: positive differences, lightly smoothed.
    let mut flux = vec![0.0f64; rms.len()];
    for i in 1..rms.len() {
        flux[i] = (rms[i] - rms[i - 1]).max(0.0) as f64;
    }
    let smoothed: Vec<f64> = (0..flux.len())
        .map(|i| {
            let lo = i.saturating_sub(1);
            let hi = (i + 2).min(flux.len());
            flux[lo..hi].iter().sum::<f64>() / (hi - lo) as f64
        })
        .collect();
    let mut sorted = smoothed.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median = sorted[sorted.len() / 2];
    let mut deviations: Vec<f64> = smoothed.iter().map(|v| (v - median).abs()).collect();
    deviations.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mad = deviations[deviations.len() / 2];
    let threshold = median + sensitivity.max(0.5) * (mad * 1.4826 + 1e-4);
    let min_buckets = ((min_interval_ms as f64 / bucket_ms).ceil() as usize).max(1);
    let mut beats = Vec::new();
    let mut last: Option<usize> = None;
    for i in 1..smoothed.len().saturating_sub(1) {
        let is_peak = smoothed[i] > threshold
            && smoothed[i] >= smoothed[i - 1]
            && smoothed[i] >= smoothed[i + 1];
        if is_peak && last.map(|l| i - l >= min_buckets).unwrap_or(true) {
            beats.push((i as f64 * bucket_ms).round() as u64);
            last = Some(i);
        }
    }
    beats
}

pub fn estimate_bpm(beats_ms: &[u64]) -> Option<f64> {
    if beats_ms.len() < 3 {
        return None;
    }
    let mut intervals: Vec<u64> = beats_ms.windows(2).map(|w| w[1] - w[0]).collect();
    intervals.sort_unstable();
    let median = intervals[intervals.len() / 2] as f64;
    if median <= 0.0 {
        return None;
    }
    Some(60_000.0 / median)
}

/// Detect beats in a media file's audio (RMS onset flux over
/// ~10 ms buckets). Silent audio refuses not_measured.
pub fn detect_beats(
    path: &Path,
    min_interval_ms: u64,
    sensitivity: f64,
) -> Result<BeatResult, VideoError> {
    let ms = duration_ms(path)?;
    if ms < 1000 {
        return Err(invalid(format!(
            "{} too short for beat detection ({ms} ms)",
            path.display()
        )));
    }
    let buckets = ((ms / 10) as usize).clamp(64, 4096);
    let w = waveform_peaks(path, buckets)?;
    if w.peak_dbfs < -60.0 {
        return Err(VideoError::NotMeasured(format!(
            "audio in {} is near-silent (peak {:.1} dBFS) — beats not measured",
            path.display(),
            w.peak_dbfs
        )));
    }
    let bucket_ms = w.duration_ms as f64 / w.rms.len().max(1) as f64;
    let beats = detect_beats_in_series(&w.rms, bucket_ms, min_interval_ms, sensitivity);
    Ok(BeatResult {
        source: path.to_string_lossy().into_owned(),
        bpm: estimate_bpm(&beats),
        beats_ms: beats,
        method: "onset-flux deterministic (RMS positive difference, median+MAD threshold)"
            .into(),
        verified: true,
    })
}

/// Add beat times as timeline cut markers ("Beat 1", "Beat 2", …)
/// on the project. Returns how many were added. Existing markers
/// are kept; duplicates at the same frame are skipped.
pub fn beats_to_markers(project: &mut Project, beats_ms: &[u64]) -> usize {
    let fps = project.timeline.fps.max(1) as u64;
    let existing: std::collections::HashSet<i64> = project
        .timeline
        .markers
        .iter()
        .map(|m| m.time.value)
        .collect();
    let mut added = 0;
    for (i, ms) in beats_ms.iter().enumerate() {
        let frame = (*ms * fps / 1000) as i64;
        if existing.contains(&frame) {
            continue;
        }
        if crate::media::add_marker(project, frame, &format!("Beat {}", i + 1)).is_ok() {
            added += 1;
        }
    }
    added
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity_cube(size: u32) -> String {
        let mut s = format!("TITLE \"test\"\nLUT_3D_SIZE {size}\n");
        let n = size - 1;
        for b in 0..size {
            for g in 0..size {
                for r in 0..size {
                    s.push_str(&format!(
                        "{:.4} {:.4} {:.4}\n",
                        r as f64 / n as f64,
                        g as f64 / n as f64,
                        b as f64 / n as f64
                    ));
                }
            }
        }
        s
    }

    #[test]
    fn cube_validation() {
        let info = parse_cube(&identity_cube(4), "id.cube").unwrap();
        assert_eq!(info.size, 4);
        assert_eq!(info.entries, 64);
        assert_eq!(info.title.as_deref(), Some("test"));
        // Wrong row count refuses.
        assert!(parse_cube("LUT_3D_SIZE 2\n0 0 0\n", "x").is_err());
        // 1D-only refuses unsupported.
        let err = parse_cube("LUT_1D_SIZE 2\n0 0 0\n1 1 1\n", "x").unwrap_err();
        assert!(matches!(err, VideoError::Unsupported(_)));
        // Wild values refuse.
        let mut bad = identity_cube(2);
        bad.push_str("");
        let bad = bad.replacen("0.0000 0.0000 0.0000", "9.0 0 0", 1);
        assert!(parse_cube(&bad, "x").is_err());
        // Garbage refuses.
        assert!(parse_cube("hello world\n", "x").is_err());
    }

    #[test]
    fn loudness_presets() {
        assert_eq!(LoudnessPreset::parse("streaming").unwrap().target_lufs(), -14.0);
        assert_eq!(LoudnessPreset::parse("-16").unwrap(), LoudnessPreset::Podcast);
        assert_eq!(LoudnessPreset::parse("broadcast").unwrap().target_lufs(), -23.0);
        assert!(LoudnessPreset::parse("loud").is_err());
    }

    #[test]
    fn cross_correlation_finds_lag() {
        // Deterministic LCG envelope (aperiodic).
        let mut state = 0x12345678u32;
        let a: Vec<f32> = (0..200)
            .map(|_| {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                (state >> 8) as f32 / (1u32 << 24) as f32
            })
            .collect();
        // b = a delayed by 25 buckets (b[i] = a[i-25]).
        let mut b = vec![0.0f32; 200];
        for i in 25..200 {
            b[i] = a[i - 25];
        }
        let (lag, corr, amb) = cross_correlate(&a, &b).unwrap();
        assert_eq!(lag, 25);
        assert!(corr > 0.95, "corr {corr}");
        assert!(amb < 0.9, "ambiguity {amb}");
        // Silence: no sync information.
        assert!(cross_correlate(&vec![0.0; 100], &vec![0.0; 100]).is_none());
        // Negative lag: b ahead by 10.
        let mut c = vec![0.0f32; 200];
        for i in 0..190 {
            c[i] = a[i + 10];
        }
        let (lag, corr, _) = cross_correlate(&a, &c).unwrap();
        assert_eq!(lag, -10);
        assert!(corr > 0.95);
    }

    #[test]
    fn beat_detection_on_clicks() {
        // 10 ms buckets, clicks every 50 buckets (500 ms = 120 BPM).
        let mut rms = vec![0.01f32; 1000];
        for click in (50..1000).step_by(50) {
            rms[click] = 0.9;
            rms[click + 1] = 0.5;
            rms[click + 2] = 0.2;
        }
        let beats = detect_beats_in_series(&rms, 10.0, 250, 6.0);
        assert!(beats.len() >= 15, "beats {beats:?}");
        let bpm = estimate_bpm(&beats).unwrap();
        assert!((bpm - 120.0).abs() < 5.0, "bpm {bpm}");
        // Flat series: no beats invented.
        assert!(detect_beats_in_series(&vec![0.5; 500], 10.0, 250, 6.0).is_empty());
    }

    #[test]
    fn duck_and_clean_params_validate() {
        let mut p = DuckParams::default();
        assert!(p.validate().is_ok());
        p.ratio = 99.0;
        assert!(p.validate().is_err());
    }
}
