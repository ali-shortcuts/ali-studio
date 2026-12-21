//! Multi-round-4 Round J: HDR.
//!
//! `info` probes colour metadata (primaries/transfer/matrix/range,
//! pixel format/bit depth, mastering-display + content-light SEI
//! from the first frame's side data). `tonemap` converts PQ
//! (HDR10) or HLG to SDR BT.709 through zscale linearisation +
//! ffmpeg's `tonemap` operator. `to-hdr` expands SDR into a
//! 10-bit BT.2020 PQ (or HLG) file with mastering/CLL metadata —
//! labelled HDR-ish everywhere: no highlight detail is invented,
//! the SDR range is mapped into the HDR container. `scopes`
//! renders histogram/waveform/vectorscope PNGs plus signalstats
//! numbers WITHOUT the 8-bit `format=yuv420p` down-conversion the
//! SDR scopes use, so 10-bit code values are reported as-is.
//!
//! Honest limits: no Dolby Vision / HDR10+ dynamic metadata
//! handling (static mastering/CLL only, and only written on
//! `to-hdr`); tonemapping quality is ffmpeg's operator, not a
//! colourist grade; `to-hdr` cannot recover clipped highlights.

use crate::driver_common::DriverError;
use crate::render_util::{
    encode_args, inp, output_path, probe_media, require_filter, run_ffmpeg, source_path,
    MediaInfo, Result,
};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HdrRequest {
    /// info | tonemap | to-hdr | scopes
    pub action: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub output: String,
    /// tonemap operator: hable | mobius | reinhard | gamma |
    /// linear | clip (default hable).
    #[serde(default)]
    pub algorithm: String,
    /// Source peak luminance nits for tonemap / target peak for
    /// to-hdr (0 = mastering metadata or 1000).
    #[serde(default)]
    pub peak_nits: f64,
    /// tonemap desaturation strength (default 0 = keep colour;
    /// -1 = ffmpeg default 2).
    #[serde(default)]
    pub desat: f64,
    /// to-hdr transfer: pq (default) | hlg.
    #[serde(default)]
    pub transfer: String,
    /// to-hdr highlight expansion 0..=1 (0 = 0.35): how far SDR
    /// white is pushed toward the target peak. Labelled mapping,
    /// not recovered detail.
    #[serde(default)]
    pub expansion: f64,
    /// scopes: frame time (ms) and output directory (output field
    /// is the directory; empty = source dir / ali-studio-hdr-scopes).
    #[serde(default)]
    pub at_ms: u64,
    /// tonemap on an SDR-labelled source anyway (caller asserts
    /// the pixels are HDR despite missing metadata).
    #[serde(default)]
    pub force: bool,
}

impl Default for HdrRequest {
    fn default() -> Self {
        Self {
            action: "info".into(),
            source: None,
            output: String::new(),
            algorithm: String::new(),
            peak_nits: 0.0,
            desat: 0.0,
            transfer: String::new(),
            expansion: 0.0,
            at_ms: 0,
            force: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HdrResult {
    pub action: String,
    pub output: String,
    pub source: MediaInfo,
    pub result: Option<MediaInfo>,
    pub is_hdr: bool,
    pub hdr_kind: String,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub verified: bool,
    pub algorithm: String,
    pub peak_nits: f64,
    // scopes outputs
    pub histogram_png: String,
    pub waveform_png: String,
    pub vectorscope_png: String,
    pub y_min: Option<f64>,
    pub y_avg: Option<f64>,
    pub y_max: Option<f64>,
    pub saturation_avg: Option<f64>,
    pub bit_depth: u32,
    pub notes: Vec<String>,
}

fn algorithm(req: &HdrRequest) -> Result<&'static str> {
    match req.algorithm.trim().to_ascii_lowercase().as_str() {
        "" | "hable" => Ok("hable"),
        "mobius" => Ok("mobius"),
        "reinhard" => Ok("reinhard"),
        "gamma" => Ok("gamma"),
        "linear" => Ok("linear"),
        "clip" => Ok("clip"),
        other => Err(inp(format!(
            "unknown tonemap algorithm {other:?} (hable|mobius|reinhard|gamma|linear|clip)"
        ))),
    }
}

fn peak(req: &HdrRequest, src: &MediaInfo) -> Result<f64> {
    let p = if req.peak_nits > 0.0 {
        req.peak_nits
    } else if let Some(m) = src.mastering_max_luminance.filter(|m| *m > 0.0) {
        m
    } else if let Some(c) = src.max_cll.filter(|c| *c > 0) {
        c as f64
    } else {
        1000.0
    };
    if !p.is_finite() || !(100.0..=10000.0).contains(&p) {
        return Err(inp(format!("peak_nits {p} outside 100..=10000")));
    }
    Ok(p)
}

fn validate(req: &HdrRequest) -> Result<()> {
    if req.desat != 0.0 && req.desat != -1.0 && !(0.0..=10.0).contains(&req.desat) {
        return Err(inp(format!("desat {} outside 0..=10 (or -1 ffmpeg default)", req.desat)));
    }
    if req.expansion != 0.0 && !(0.0..=1.0).contains(&req.expansion) {
        return Err(inp(format!("expansion {} outside 0..=1", req.expansion)));
    }
    Ok(())
}

fn tonemap(req: &HdrRequest, source: &Path, src: &MediaInfo) -> Result<HdrResult> {
    if !src.is_hdr() && !req.force {
        return Err(inp(format!(
            "source is labelled {} (transfer {:?}, primaries {:?}) — tonemap needs PQ/HLG HDR; pass force=true only if the pixels really are HDR despite missing metadata",
            src.hdr_kind(), src.color_transfer, src.color_primaries
        )));
    }
    require_filter("zscale", "HDR tonemap")?;
    require_filter("tonemap", "HDR tonemap")?;
    let algo = algorithm(req)?;
    let peak = peak(req, src)?;
    let output = output_path(source, &req.output, &req.action)?;
    let desat = if req.desat < 0.0 { 2.0 } else { req.desat };
    // Prep-proven chain: linearise at the 100-nit SDR reference,
    // gamut-convert to BT.709 in float RGB, tonemap with the
    // measured peak, land in BT.709 SDR. Untagged HDR pixels
    // (force) get an explicit PQ assumption first — zscale
    // refuses untagged input.
    let assume = if src.color_transfer.is_empty() || src.color_transfer == "unknown" {
        "setparams=range=limited:color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc,"
    } else {
        ""
    };
    let filter = format!(
        "{assume}zscale=transfer=linear:npl=100,format=gbrpf32le,\
         zscale=primaries=bt709,\
         tonemap=tonemap={algo}:desat={desat:.3}:peak={peak:.0},\
         zscale=transfer=bt709:matrix=bt709:range=limited,\
         format=yuv420p,\
         setparams=range=limited:color_primaries=bt709:color_trc=bt709:colorspace=bt709"
    );
    // Two-step via rawvideo: a direct mp4 encode carries the
    // source mastering/CLL boxes into the SDR file (players
    // would tonemap twice); the raw intermediate strips them
    // (prep-proven). Audio is taken from the source in step 2.
    let raw = std::env::temp_dir().join(format!(
        "ali-studio-tonemap-{}.raw", std::process::id()));
    let step1: Vec<String> = vec![
        "-y".into(), "-v".into(), "error".into(),
        "-i".into(), source.to_string_lossy().into_owned(),
        "-vf".into(), filter,
        "-an".into(), "-f".into(), "rawvideo".into(),
        "-pix_fmt".into(), "yuv420p".into(),
        raw.to_string_lossy().into_owned(),
    ];
    let fps = if src.fps > 0.0 { src.fps } else { 30.0 };
    let step2: Vec<String> = {
        let mut a: Vec<String> = vec![
            "-y".into(), "-v".into(), "error".into(),
            "-f".into(), "rawvideo".into(),
            "-pix_fmt".into(), "yuv420p".into(),
            "-s".into(), format!("{}x{}", src.width, src.height),
            "-r".into(), format!("{fps:.3}"),
            "-i".into(), raw.to_string_lossy().into_owned(),
            "-i".into(), source.to_string_lossy().into_owned(),
            "-map".into(), "0:v".into(),
        ];
        if src.has_audio {
            a.extend(["-map".into(), "1:a".into()]);
        }
        a.extend([
            "-vf".into(),
            "setparams=range=limited:color_primaries=bt709:color_trc=bt709:colorspace=bt709".into(),
            "-c:v".into(), "libx264".into(),
            "-preset".into(), "veryfast".into(),
            "-pix_fmt".into(), "yuv420p".into(),
            "-color_primaries".into(), "bt709".into(),
            "-color_trc".into(), "bt709".into(),
            "-colorspace".into(), "bt709".into(),
            "-color_range".into(), "tv".into(),
        ]);
        if src.has_audio {
            a.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "192k".into(), "-shortest".into()]);
        } else {
            a.push("-an".into());
        }
        a.push(output.to_string_lossy().into_owned());
        a
    };
    let rendered = run_ffmpeg(&step1, "hdr tonemap (raw)")
        .and_then(|_| run_ffmpeg(&step2, "hdr tonemap (encode)"));
    let _ = std::fs::remove_file(&raw);
    rendered?;
    let out = probe_media(&output)?;
    let verified = out.width == src.width
        && out.height == src.height
        && (out.duration_ms as i64 - src.duration_ms as i64).abs() <= 350
        && out.color_transfer == "bt709"
        && out.color_primaries == "bt709"
        && !out.is_hdr();
    Ok(HdrResult {
        action: req.action.clone(),
        output: output.display().to_string(),
        is_hdr: src.is_hdr(),
        hdr_kind: src.hdr_kind().into(),
        width: out.width,
        height: out.height,
        duration_ms: out.duration_ms,
        verified,
        algorithm: algo.into(),
        peak_nits: peak,
        bit_depth: out.bit_depth,
        notes: vec![
            format!(
                "{} -> SDR BT.709 via zscale linear (100-nit reference) + tonemap={algo} peak {peak:.0} nits desat={desat:.2}; output tags re-probed",
                src.hdr_kind()
            ),
            "static metadata only: Dolby Vision / HDR10+ dynamic metadata is not carried through; raw intermediate strips mastering/CLL boxes from the SDR output".into(),
        ],
        source: src.clone(),
        result: Some(out),
        ..Default::default()
    })
}

fn to_hdr(req: &HdrRequest, source: &Path, src: &MediaInfo) -> Result<HdrResult> {
    if src.is_hdr() {
        return Err(inp(format!(
            "source is already {} — to-hdr expects SDR input (use tonemap for HDR -> SDR)",
            src.hdr_kind()
        )));
    }
    require_filter("zscale", "SDR to HDR-ish")?;
    let transfer = match req.transfer.trim().to_ascii_lowercase().as_str() {
        "" | "pq" | "smpte2084" | "hdr10" => "smpte2084",
        "hlg" | "arib-std-b67" => "arib-std-b67",
        other => {
            return Err(inp(format!(
                "unknown transfer {other:?} (pq|hlg)"
            )))
        }
    };
    let peak = peak(req, src)?;
    let expansion = if req.expansion == 0.0 { 0.35 } else { req.expansion };
    let output = output_path(source, &req.output, &req.action)?;
    // SDR white (100 nits nominal) is mapped to
    // 100 + expansion*(peak-100) nits in linear light before the
    // PQ/HLG encode: a labelled range expansion. The zscale npl
    // is that mapped white, so mid-tones stay put and only the
    // container/headroom grows.
    let mapped_white = 100.0 + expansion * (peak - 100.0);
    let in_primaries = if src.color_primaries.is_empty() || src.color_primaries == "unknown" {
        "bt709"
    } else {
        src.color_primaries.as_str()
    };
    let in_transfer = if src.color_transfer.is_empty() || src.color_transfer == "unknown" {
        "bt709"
    } else {
        src.color_transfer.as_str()
    };
    let in_matrix = if src.color_space.is_empty() || src.color_space == "unknown" {
        "bt709"
    } else {
        src.color_space.as_str()
    };
    // Prep-proven: npl on the encode side does not move
    // brightness; exposure in linear float space does
    // (stops = log2(mapped_white/100)).
    let stops = (mapped_white / 100.0).log2();
    let filter = format!(
        "setparams=range=limited:color_primaries={in_primaries}:color_trc={in_transfer}:colorspace={in_matrix},\
         zscale=transfer=linear:npl=100,format=gbrpf32le,\
         exposure=exposure={stops:.3},\
         zscale=primaries=bt2020:transfer={transfer}:matrix=bt2020nc:range=limited,\
         format=yuv420p10le,\
         setparams=range=limited:color_primaries=bt2020:color_trc={transfer}:colorspace=bt2020nc"
    );
    let mut extra: Vec<String> = vec![
        "-color_primaries".into(), "bt2020".into(),
        "-color_trc".into(), transfer.into(),
        "-colorspace".into(), "bt2020nc".into(),
        "-color_range".into(), "tv".into(),
    ];
    if transfer == "smpte2084" {
        // BT.2020 mastering display + CLL, matching the probe
        // pattern proven in prep (x265 SEI, read back from frame
        // side data).
        extra.extend([
            "-x265-params".into(),
            format!(
                "hdr-opt=1:repeat-headers=1:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc:\
                 master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L({:.0},50):max-cll={:.0},{:.0}",
                peak * 10000.0,
                mapped_white,
                mapped_white * 0.4
            ),
        ]);
    }
    let args = encode_args(
        source, &filter, "libx265", "yuv420p10le", &extra,
        src.has_audio, None, true, &output,
    );
    run_ffmpeg(&args, "sdr to hdr-ish")?;
    let out = probe_media(&output)?;
    let verified = out.width == src.width
        && out.height == src.height
        && (out.duration_ms as i64 - src.duration_ms as i64).abs() <= 350
        && out.color_transfer == transfer
        && out.color_primaries == "bt2020"
        && out.bit_depth >= 10
        && (transfer != "smpte2084" || out.mastering_display);
    Ok(HdrResult {
        action: req.action.clone(),
        output: output.display().to_string(),
        is_hdr: false,
        hdr_kind: src.hdr_kind().into(),
        width: out.width,
        height: out.height,
        duration_ms: out.duration_ms,
        verified,
        algorithm: format!("sdr-expand-{transfer}"),
        peak_nits: peak,
        bit_depth: out.bit_depth,
        notes: vec![
            format!(
                "HDR-ish (labelled): SDR range expanded into 10-bit BT.2020 {} container, SDR white mapped to {mapped_white:.0} of {peak:.0} nits (expansion {expansion:.2}); no highlight detail was recovered or invented",
                if transfer == "smpte2084" { "PQ/HDR10" } else { "HLG" }
            ),
            if transfer == "smpte2084" {
                "mastering-display + MaxCLL/MaxFALL SEI written and re-probed from frame side data".into()
            } else {
                "HLG carries no mastering/CLL metadata by design".into()
            },
        ],
        source: src.clone(),
        result: Some(out),
        ..Default::default()
    })
}

fn scopes(req: &HdrRequest, source: &Path, src: &MediaInfo) -> Result<HdrResult> {
    for f in ["histogram", "waveform", "vectorscope", "signalstats"] {
        require_filter(f, "HDR scopes")?;
    }
    let out_dir = if req.output.trim().is_empty() {
        source
            .parent()
            .map(|p| p.join("ali-studio-hdr-scopes"))
            .unwrap_or_else(|| std::path::PathBuf::from("ali-studio-hdr-scopes"))
    } else {
        std::path::PathBuf::from(&req.output)
    };
    std::fs::create_dir_all(&out_dir)
        .map_err(|e| inp(format!("scopes out dir {}: {e}", out_dir.display())))?;
    let stem = source
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "frame".into());
    let at = format!("{:.3}", req.at_ms as f64 / 1000.0);
    let grab = |filter: &str, name: &str| -> Result<String> {
        let out = out_dir.join(format!("{stem}-hdr-{name}.png"));
        let args: Vec<String> = vec![
            "-y".into(), "-v".into(), "error".into(),
            "-ss".into(), at.clone(),
            "-i".into(), source.to_string_lossy().into_owned(),
            "-frames:v".into(), "1".into(),
            "-vf".into(), filter.into(),
            out.to_string_lossy().into_owned(),
        ];
        run_ffmpeg(&args, &format!("hdr scope {name}"))?;
        if !out.is_file() {
            return Err(DriverError::NotMeasured(format!(
                "scope {name} produced no PNG"
            )));
        }
        Ok(out.display().to_string())
    };
    // No format=yuv420p anywhere: scopes read the native
    // (possibly 10-bit) planes.
    let histogram = grab(
        "histogram=display_mode=parade:level_height=200:components=7:levels_mode=logarithmic",
        "histogram",
    )?;
    let waveform = grab(
        "scale=320:-2,waveform=mode=column:display=parade:components=7:graticule=green:envelope=peak",
        "waveform",
    )?;
    let vectorscope = grab(
        "vectorscope=mode=color:graticule=color:intensity=0.1",
        "vectorscope",
    )?;
    let args: Vec<String> = vec![
        "-v".into(), "info".into(),
        "-ss".into(), at,
        "-i".into(), source.to_string_lossy().into_owned(),
        "-frames:v".into(), "1".into(),
        "-vf".into(), "signalstats,metadata=print".into(),
        "-f".into(), "null".into(), "-".into(),
    ];
    let (code, _out, err) =
        crate::driver_common::run_with_timeout("ffmpeg", &args, None, 120, None)?;
    if code != 0 {
        return Err(DriverError::FfmpegError(format!(
            "ffmpeg signalstats exit {code}: {}",
            crate::render_util::tail(&err, 500)
        )));
    }
    let stat = |key: &str| -> Option<f64> {
        let needle = format!("lavfi.signalstats.{key}=");
        err.lines().find_map(|l| {
            l.split(&needle)
                .nth(1)
                .and_then(|v| v.trim().parse::<f64>().ok())
        })
    };
    let y_avg = stat("YAVG");
    let bit_depth = stat("YBITDEPTH").map(|v| v as u32).unwrap_or(src.bit_depth);
    Ok(HdrResult {
        action: req.action.clone(),
        output: out_dir.display().to_string(),
        is_hdr: src.is_hdr(),
        hdr_kind: src.hdr_kind().into(),
        width: src.width,
        height: src.height,
        duration_ms: src.duration_ms,
        verified: y_avg.is_some(),
        histogram_png: histogram,
        waveform_png: waveform,
        vectorscope_png: vectorscope,
        y_min: stat("YMIN"),
        y_avg,
        y_max: stat("YMAX"),
        saturation_avg: stat("SATAVG"),
        bit_depth,
        notes: vec![format!(
            "scopes measured on native {}-bit planes (no 8-bit down-conversion); Y values are raw code values for {} transfer",
            bit_depth, src.color_transfer
        )],
        source: src.clone(),
        ..Default::default()
    })
}

pub fn run_hdr(req: &HdrRequest) -> Result<HdrResult> {
    validate(req)?;
    let source = source_path(&req.source, &req.action)?;
    let src = probe_media(&source)?;
    if src.width == 0 || src.height == 0 {
        return Err(DriverError::Unsupported(format!(
            "no video stream in {}",
            source.display()
        )));
    }
    match req.action.as_str() {
        "info" => Ok(HdrResult {
            action: req.action.clone(),
            is_hdr: src.is_hdr(),
            hdr_kind: src.hdr_kind().into(),
            width: src.width,
            height: src.height,
            duration_ms: src.duration_ms,
            verified: true,
            peak_nits: peak(req, &src).unwrap_or(1000.0),
            bit_depth: src.bit_depth,
            notes: vec![format!(
                "{}: primaries {:?} transfer {:?} matrix {:?} range {:?} pix_fmt {} ({}-bit), mastering_display={} max_cll={:?}",
                src.hdr_kind(),
                src.color_primaries,
                src.color_transfer,
                src.color_space,
                src.color_range,
                src.pix_fmt,
                src.bit_depth,
                src.mastering_display,
                src.max_cll
            )],
            source: src,
            ..Default::default()
        }),
        "tonemap" => tonemap(req, &source, &src),
        "to-hdr" | "to_hdr" | "expand" => to_hdr(req, &source, &src),
        "scopes" => scopes(req, &source, &src),
        other => Err(inp(format!(
            "unknown hdr action {other:?} (info|tonemap|to-hdr|scopes)"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn algorithm_and_validation() {
        let mut r = HdrRequest::default();
        assert_eq!(algorithm(&r).unwrap(), "hable");
        r.algorithm = "mobius".into();
        assert_eq!(algorithm(&r).unwrap(), "mobius");
        r.algorithm = "filmic".into();
        assert_eq!(algorithm(&r).unwrap_err().mcp_kind(), "input");
        r.expansion = 2.0;
        assert!(validate(&r).is_err());
    }

    #[test]
    fn peak_prefers_mastering_then_cll() {
        let req = HdrRequest::default();
        let mut src = MediaInfo::default();
        assert_eq!(peak(&req, &src).unwrap(), 1000.0);
        src.max_cll = Some(4000);
        assert_eq!(peak(&req, &src).unwrap(), 4000.0);
        src.mastering_max_luminance = Some(1000.0);
        assert_eq!(peak(&req, &src).unwrap(), 1000.0);
    }

    #[test]
    fn unknown_action_refused() {
        let mut r = HdrRequest::default();
        r.action = "dolby".into();
        r.source = Some("/nonexistent.mp4".into());
        assert!(run_hdr(&r).is_err());
    }
}
