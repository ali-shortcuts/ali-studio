//! Hardware encoder detection + selection (templates/perf round,
//! 2026-12-14).
//!
//! `ffmpeg -encoders` listing an encoder does NOT mean the GPU /
//! driver behind it works on this machine, so a hardware encoder
//! is only reported *usable* after a tiny real probe encode
//! (0.2 s lavfi colour, null muxer) exits 0. Selection is opt-in:
//! preference `software` (default), `auto`, or a named family
//! (`nvenc` | `qsv` | `amf` | `videotoolbox`), set via
//! `ALI_STUDIO_ENCODER` or the GUI toggle. When the preferred
//! hardware encoder is absent or its probe fails, selection falls
//! back to `libx264` and the label says so — a render is never
//! silently labelled hardware-accelerated.
//!
//! Quality args are per-encoder because `-crf`/`-preset medium`
//! are libx264-only spellings: nvenc `-preset p5 -cq 20`, qsv
//! `-global_quality 20`, amf `-quality quality`, videotoolbox
//! `-q:v 65`, libx264 `-crf 20 -preset medium` (export) — callers
//! that pass no quality args get the encoder default.

use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct EncoderInfo {
    pub name: String,
    /// "nvenc" | "qsv" | "amf" | "videotoolbox" | "software"
    pub family: String,
    pub listed: bool,
    /// Probe encode actually succeeded (software: listed == usable).
    pub usable: bool,
    pub probe_note: String,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct EncoderChoice {
    pub encoder: String,
    pub family: String,
    /// Human label, e.g. "h264_nvenc (hardware, probe-verified)"
    /// or "libx264 (software; nvenc probe failed: ...)".
    pub label: String,
    pub hardware: bool,
}

pub const HW_CANDIDATES: &[(&str, &str)] = &[
    ("h264_nvenc", "nvenc"),
    ("h264_qsv", "qsv"),
    ("h264_amf", "amf"),
    ("h264_videotoolbox", "videotoolbox"),
];

/// Parse `ffmpeg -encoders` output into the set of encoder names.
/// Lines look like ` V....D h264_nvenc           NVIDIA NVENC ...`.
pub fn parse_encoders(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let t = line.trim_start();
        // Flag column is 6 chars starting with V/A/S, then space.
        let mut parts = t.split_whitespace();
        let flags = match parts.next() { Some(f) => f, None => continue };
        if flags.len() != 6
            || !matches!(flags.chars().next(), Some('V' | 'A' | 'S'))
            || !flags.chars().all(|c| c.is_ascii_alphabetic() || c == '.')
        {
            continue;
        }
        if let Some(name) = parts.next() {
            out.push(name.to_string());
        }
    }
    out
}

fn ffmpeg_encoders() -> Vec<String> {
    std::process::Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .output()
        .map(|o| parse_encoders(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default()
}

/// Tiny real encode; listing alone never proves a GPU works.
fn probe_encoder(name: &str) -> (bool, String) {
    let out = std::process::Command::new("ffmpeg")
        .args([
            "-hide_banner", "-loglevel", "error", "-y",
            "-f", "lavfi", "-i", "color=c=black:s=320x240:r=30:d=0.2",
            "-frames:v", "6", "-c:v", name, "-pix_fmt", "yuv420p",
            "-f", "null", "-",
        ])
        .output();
    match out {
        Ok(o) if o.status.success() => (true, "probe encode ok".into()),
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr);
            let tail: String = err.trim().chars().rev().take(160).collect::<String>()
                .chars().rev().collect();
            (false, format!("probe encode exit {}: {tail}",
                o.status.code().unwrap_or(-1)))
        }
        Err(e) => (false, format!("cannot spawn ffmpeg: {e}")),
    }
}

fn detect_uncached() -> Vec<EncoderInfo> {
    let listed = ffmpeg_encoders();
    let mut infos = Vec::new();
    for (name, family) in HW_CANDIDATES {
        let is_listed = listed.iter().any(|n| n == name);
        let (usable, note) = if is_listed {
            probe_encoder(name)
        } else {
            (false, "not listed by ffmpeg -encoders".into())
        };
        infos.push(EncoderInfo {
            name: name.to_string(), family: family.to_string(),
            listed: is_listed, usable, probe_note: note,
        });
    }
    let sw_listed = listed.iter().any(|n| n == "libx264");
    infos.push(EncoderInfo {
        name: "libx264".into(), family: "software".into(),
        listed: sw_listed, usable: sw_listed,
        probe_note: if sw_listed { "listed".into() } else { "not listed".into() },
    });
    infos
}

/// Cached detection (probe encodes run once per process).
pub fn detect_encoders() -> Vec<EncoderInfo> {
    static CACHE: OnceLock<Vec<EncoderInfo>> = OnceLock::new();
    CACHE.get_or_init(detect_uncached).clone()
}

pub fn preference() -> String {
    std::env::var("ALI_STUDIO_ENCODER")
        .unwrap_or_else(|_| "software".into())
        .trim().to_ascii_lowercase()
}

fn software_choice(reason: Option<String>) -> EncoderChoice {
    EncoderChoice {
        encoder: "libx264".into(),
        family: "software".into(),
        label: match reason {
            Some(r) => format!("libx264 (software fallback; {r})"),
            None => "libx264 (software)".into(),
        },
        hardware: false,
    }
}

/// Choose an encoder for a preference against a detection list.
/// Pure, so fallback labelling is unit-testable without a GPU.
pub fn choose_from(pref: &str, infos: &[EncoderInfo]) -> EncoderChoice {
    let pref = pref.trim().to_ascii_lowercase();
    if pref.is_empty() || pref == "software" || pref == "libx264" {
        return software_choice(None);
    }
    let wanted: Vec<&EncoderInfo> = if pref == "auto" {
        infos.iter().filter(|i| i.family != "software").collect()
    } else {
        infos.iter()
            .filter(|i| i.family == pref || i.name == pref)
            .collect()
    };
    if wanted.is_empty() {
        return software_choice(Some(format!(
            "unknown encoder preference {pref:?} (auto|software|nvenc|qsv|amf|videotoolbox)")));
    }
    for info in &wanted {
        if info.usable {
            return EncoderChoice {
                encoder: info.name.clone(),
                family: info.family.clone(),
                label: format!("{} (hardware {}, probe-verified)",
                    info.name, info.family),
                hardware: true,
            };
        }
    }
    let reasons: Vec<String> = wanted.iter()
        .map(|i| format!("{}: {}", i.name, i.probe_note)).collect();
    software_choice(Some(reasons.join("; ")))
}

pub fn choose_encoder() -> EncoderChoice {
    choose_from(&preference(), &detect_encoders())
}

/// `-c:v <enc> -pix_fmt yuv420p` plus per-encoder quality args
/// when `quality` is set (export-grade). Replaces a hardcoded
/// `-c:v libx264 -pix_fmt yuv420p [-crf 20 -preset medium]`.
pub fn video_encoder_args(choice: &EncoderChoice, quality: bool) -> Vec<String> {
    let mut args = vec![
        "-c:v".into(), choice.encoder.clone(),
        "-pix_fmt".into(), "yuv420p".into(),
    ];
    if quality {
        match choice.family.as_str() {
            "nvenc" => args.extend(["-preset".into(), "p5".into(),
                "-cq".into(), "20".into(), "-b:v".into(), "0".into()]),
            "qsv" => args.extend(["-global_quality".into(), "20".into()]),
            "amf" => args.extend(["-quality".into(), "quality".into(),
                "-qp_i".into(), "20".into(), "-qp_p".into(), "20".into()]),
            "videotoolbox" => args.extend(["-q:v".into(), "65".into()]),
            _ => args.extend(["-crf".into(), "20".into(),
                "-preset".into(), "medium".into()]),
        }
    }
    args
}

pub fn doctor_lines() -> Vec<String> {
    let infos = detect_encoders();
    let mut lines = vec![format!(
        "encoder preference: {} (ALI_STUDIO_ENCODER=auto|software|nvenc|qsv|amf|videotoolbox)",
        preference())];
    for i in &infos {
        lines.push(format!(
            "encoder {} [{}]: {} — {}",
            i.name, i.family,
            if i.usable { "USABLE" } else if i.listed { "listed, NOT usable" } else { "absent" },
            i.probe_note));
    }
    lines.push(format!("encoder selected: {}", choose_encoder().label));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(name: &str, family: &str, usable: bool, note: &str) -> EncoderInfo {
        EncoderInfo { name: name.into(), family: family.into(),
            listed: true, usable, probe_note: note.into() }
    }

    #[test]
    fn parse_encoders_listing() {
        let text = "Encoders:\n V..... = Video\n ------\n \
            V....D libx264              libx264 H.264\n \
            V....D h264_nvenc           NVIDIA NVENC H.264 encoder\n \
            A..... aac                  AAC\n";
        let names = parse_encoders(text);
        assert!(names.contains(&"libx264".to_string()));
        assert!(names.contains(&"h264_nvenc".to_string()));
        assert!(names.contains(&"aac".to_string()));
        assert!(!names.contains(&"Encoders:".to_string()));
    }

    #[test]
    fn fallback_is_labelled_never_silent() {
        let infos = vec![
            info("h264_nvenc", "nvenc", false, "probe encode exit 1: no device"),
            info("libx264", "software", true, "listed"),
        ];
        let c = choose_from("nvenc", &infos);
        assert_eq!(c.encoder, "libx264");
        assert!(!c.hardware);
        assert!(c.label.contains("software fallback"), "{}", c.label);
        assert!(c.label.contains("no device"), "{}", c.label);
        let c = choose_from("auto", &infos);
        assert_eq!(c.encoder, "libx264");
        let c = choose_from("sparkle", &infos);
        assert!(c.label.contains("unknown encoder preference"));
        assert_eq!(choose_from("software", &infos).label, "libx264 (software)");
    }

    #[test]
    fn usable_hardware_is_chosen_with_quality_args() {
        let infos = vec![
            info("h264_qsv", "qsv", true, "probe encode ok"),
            info("libx264", "software", true, "listed"),
        ];
        let c = choose_from("auto", &infos);
        assert_eq!(c.encoder, "h264_qsv");
        assert!(c.hardware && c.label.contains("probe-verified"));
        let args = video_encoder_args(&c, true);
        assert!(args.contains(&"-global_quality".to_string()));
        assert!(!args.contains(&"-crf".to_string()));
        let sw = video_encoder_args(&software_choice(None), true);
        assert!(sw.contains(&"-crf".to_string()));
    }
}
