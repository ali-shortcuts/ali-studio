//! Hardening round (2026-12-16): fuzz-ish parser tests.
//! Deterministic xorshift mutations of seed documents fed to every
//! hand-written parser — the assertion is simply "never panics,
//! always returns Ok or a named Err". Plus named regressions for
//! the bugs this round fixed (plugin placeholder loop, cache
//! traversal, XML depth, pipe deadlock, filter injection).

use ali_studio::batch::{BatchJob, BatchQueue};
use ali_studio::cache;
use ali_studio::color_audio::parse_cube;
use ali_studio::driver_common::{read_text_capped, run_with_timeout};
use ali_studio::interchange::{import_timeline, parse_subtitles, write_subtitles};
use ali_studio::plugins::{PluginArg, PluginManifest};
use ali_studio::project_file::AliProject;
use ali_studio::tools::overlay::{escape_drawtext, validate_font_color};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn rng(seed: &mut u64) -> u64 {
    let mut x = *seed;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *seed = x;
    x
}

/// Mutate bytes: truncate, flip, insert metacharacters, duplicate.
fn mutate(seed_doc: &[u8], seed: &mut u64) -> Vec<u8> {
    let mut doc = seed_doc.to_vec();
    let rounds = 1 + (rng(seed) % 6) as usize;
    for _ in 0..rounds {
        if doc.is_empty() {
            break;
        }
        match rng(seed) % 5 {
            0 => {
                let cut = (rng(seed) as usize) % doc.len();
                doc.truncate(cut);
            }
            1 => {
                let i = (rng(seed) as usize) % doc.len();
                doc[i] = (rng(seed) % 256) as u8;
            }
            2 => {
                let i = (rng(seed) as usize) % (doc.len() + 1);
                let meta = b"<>{}[]\"'=:,;/\\ \n\t\x00\xff";
                doc.insert(i, meta[(rng(seed) as usize) % meta.len()]);
            }
            3 => {
                let i = (rng(seed) as usize) % doc.len();
                let j = (rng(seed) as usize) % doc.len();
                doc.swap(i, j);
            }
            _ => {
                let i = (rng(seed) as usize) % doc.len();
                let chunk: Vec<u8> = doc[i..(i + 32).min(doc.len())].to_vec();
                let at = (rng(seed) as usize) % (doc.len() + 1);
                for (k, b) in chunk.iter().enumerate() {
                    doc.insert(at + k, *b);
                }
            }
        }
    }
    doc
}

fn tmpdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ali-hardening-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const SEED_FCPXML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<fcpxml version="1.10"><resources><format id="r1" frameDuration="1/30s" width="1920" height="1080"/>
<asset id="r2" name="clip" src="file:///media/clip.mp4" duration="5s"/></resources>
<library><event name="E"><project name="P"><sequence format="r1" duration="5s">
<spine><asset-clip ref="r2" offset="0s" duration="5s" start="0s"/></spine>
</sequence></project></event></library></fcpxml>"#;

const SEED_EDL: &str = "TITLE: Demo\nFCM: NON-DROP FRAME\n\n001  AX       V     C        00:00:00:00 00:00:05:00 00:00:00:00 00:00:05:00\n* FROM CLIP NAME: clip.mp4\n";

const SEED_SRT: &str =
    "1\n00:00:01,000 --> 00:00:02,500\nHello <b>world</b>\n\n2\n00:00:03,000 --> 00:00:04,000\nسلام دنیا\n";

const SEED_CUBE: &str =
    "TITLE \"t\"\nLUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n";

#[test]
fn mutated_parsers_never_panic() {
    let dir = tmpdir("mut");
    let mut seed = 0x1234_5678_9abc_def0u64;
    for round in 0..3000 {
        // XML / EDL via import_timeline (file based)
        for (name, doc, fmt) in [
            ("a.fcpxml", SEED_FCPXML, Some("fcpxml")),
            ("a.edl", SEED_EDL, Some("edl")),
            ("a.xml", SEED_FCPXML, Some("xmeml")),
            ("a.otio", "{\"OTIO_SCHEMA\":\"Timeline.1\"}", Some("otio")),
        ] {
            let mutated = mutate(doc.as_bytes(), &mut seed);
            let path = dir.join(name);
            std::fs::write(&path, &mutated).unwrap();
            let _ = import_timeline(&path, fmt, 30);
        }
        // Subtitles (text based, all three formats)
        let mutated = mutate(SEED_SRT.as_bytes(), &mut seed);
        let text = String::from_utf8_lossy(&mutated);
        for fmt in ["srt", "vtt", "ass"] {
            if let Ok((cues, _)) = parse_subtitles(&text, fmt) {
                let _ = write_subtitles(&cues, fmt);
            }
        }
        // Cube
        let mutated = mutate(SEED_CUBE.as_bytes(), &mut seed);
        let _ = parse_cube(&String::from_utf8_lossy(&mutated), "mut.cube");
        // Project / batch / plugin JSON
        for doc in [
            "{\"format\":\"ali-studio-project\",\"version\":1}",
            "{\"format\":\"ali-studio-batch\",\"version\":1,\"jobs\":[]}",
            "{\"format\":\"ali-studio-plugin\",\"version\":1,\"name\":\"x\",\"command\":[\"echo\"]}",
        ] {
            let mutated = mutate(doc.as_bytes(), &mut seed);
            let text = String::from_utf8_lossy(&mutated);
            let _ = AliProject::from_json(&text);
            if let Ok(q) = serde_json::from_str::<BatchQueue>(&text) {
                let _ = q.validate();
            }
            if let Ok(m) = serde_json::from_str::<PluginManifest>(&text) {
                let _ = m.validate();
                let _ = m.resolve_argv(&BTreeMap::new());
            }
        }
        let _ = round;
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn xml_depth_bomb_refuses_not_crashes() {
    let dir = tmpdir("xmldepth");
    let mut doc = String::from("<fcpxml>");
    for _ in 0..50_000 {
        doc.push_str("<a>");
    }
    let path = dir.join("deep.fcpxml");
    std::fs::write(&path, doc).unwrap();
    let err = import_timeline(&path, Some("fcpxml"), 30).unwrap_err();
    assert!(err.to_string().contains("nesting"), "{err}");
    // Entity-expansion (billion laughs) shape: entities are never
    // expanded by the tokenizer, so this must return promptly.
    let laughs = "<?xml version=\"1.0\"?><!DOCTYPE lolz [<!ENTITY lol \"lollollol\">]><fcpxml>&lol;</fcpxml>";
    std::fs::write(&path, laughs).unwrap();
    let _ = import_timeline(&path, Some("fcpxml"), 30);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn plugin_placeholder_value_never_reexpands_or_loops() {
    let manifest = PluginManifest {
        format: "ali-studio-plugin".into(),
        version: 1,
        name: "echoer".into(),
        display_name: String::new(),
        plugin_version: String::new(),
        description: String::new(),
        command: vec!["echo".into(), "{input}".into()],
        args: vec![PluginArg {
            name: "input".into(),
            label: String::new(),
            required: true,
            kind: "text".into(),
            default: None,
        }],
        timeout_s: 5,
        consent_note: String::new(),
        dir: PathBuf::from("/tmp"),
        manifest_path: PathBuf::new(),
    };
    // Self-referential value: old loop substituted forever.
    let mut values = BTreeMap::new();
    values.insert("input".to_string(), "{input}".to_string());
    let argv = manifest.resolve_argv(&values).unwrap();
    assert_eq!(argv, vec!["echo".to_string(), "{input}".to_string()]);
    // Value naming plugin_dir stays literal too.
    values.insert("input".to_string(), "{plugin_dir}/etc".to_string());
    let argv = manifest.resolve_argv(&values).unwrap();
    assert_eq!(argv[1], "{plugin_dir}/etc");
}

#[test]
fn cache_traversal_refused() {
    assert!(cache::lookup("../etc", &"a".repeat(32), "png").is_none());
    assert!(cache::lookup("thumbnails", "../../etc/passwd", "png").is_none());
    assert!(cache::lookup("thumbnails", &"a".repeat(32), "../../x").is_none());
    assert!(cache::store_bytes("thumbnails", "../evil", "png", b"x").is_err());
    assert!(cache::store_bytes("bogus", &"a".repeat(32), "png", b"x").is_err());
    assert!(cache::clear_cache(Some("../../etc")).is_err());
}

#[test]
fn capped_read_refuses_oversize() {
    let dir = tmpdir("cap");
    let path = dir.join("big.json");
    std::fs::write(&path, vec![b'x'; 2048]).unwrap();
    let err = read_text_capped(&path, 1024, "spec").unwrap_err();
    assert!(err.message().contains("cap"), "{}", err.message());
    assert!(read_text_capped(&path, 4096, "spec").is_ok());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn batch_and_project_caps() {
    let mut q = BatchQueue::default();
    for i in 0..10_001 {
        q.jobs.push(BatchJob::new(&format!("j{i}"), "shape", serde_json::json!({})));
    }
    assert!(q.validate().is_err());
}

#[test]
fn overlay_filter_injection_neutralised() {
    assert!(validate_font_color("white").is_ok());
    assert!(validate_font_color("0xFF8800").is_ok());
    assert!(validate_font_color("white:fontsize=200").is_err());
    assert!(validate_font_color("white,drawtext=text=x").is_err());
    let esc = escape_drawtext("a,b;c[d]e:f'g%h");
    assert!(!esc.contains("a,b"), "{esc}");
    assert!(esc.contains("\\,"), "{esc}");
    assert!(esc.contains("\\;"), "{esc}");
}

#[test]
fn chatty_child_does_not_deadlock() {
    if std::process::Command::new("python3").arg("--version")
        .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
        .status().map(|s| !s.success()).unwrap_or(true) {
        eprintln!("skipping: python3 not available");
        return;
    }
    // ~2 MiB of stdout: old read-after-exit deadlocked on the pipe.
    let (code, stdout, _) = run_with_timeout(
        "python3",
        &[
            "-c".into(),
            "import sys; sys.stdout.write('x'*2000000)".into(),
        ],
        None,
        20,
        None,
    )
    .unwrap();
    assert_eq!(code, 0);
    assert_eq!(stdout.len(), 2_000_000);
}

#[test]
fn audit_regressions() {
    // Empty/short MCP HTTP token refuses to start (auth bypass).
    assert!(ali_studio::mcp_http::start_http_server(
        ali_studio::FfmpegEngine,
        0,
        String::new()
    )
    .is_err());
    assert!(ali_studio::mcp_http::start_http_server(
        ali_studio::FfmpegEngine,
        0,
        "short".into()
    )
    .is_err());

    // Batch job id traversal refused.
    let mut q = BatchQueue::default();
    q.jobs.push(BatchJob::new("../../evil", "shape", serde_json::json!({})));
    assert!(q.validate().is_err());

    // Plugin placeholder in argv[0] refused; missing file arg refused.
    let mut m: PluginManifest = serde_json::from_str(
        r#"{"format":"ali-studio-plugin","version":1,"name":"x","command":["{input}"],"args":[{"name":"input","kind":"file","required":true}]}"#,
    )
    .unwrap();
    assert!(m.validate().is_err());
    m.command = vec!["ffprobe".into(), "{input}".into()];
    assert!(m.validate().is_ok());
    let mut values = BTreeMap::new();
    values.insert("input".to_string(), "-show_format".to_string());
    assert!(m.resolve_argv(&values).is_err());

    // ASS font_name injection refused.
    let cues = vec![ali_studio::rust_form::real_render::CaptionCue {
        start_ms: 0,
        end_ms: 1000,
        text: "hi".into(),
    }];
    assert!(ali_studio::decorate::srt_to_ass(
        &cues,
        "outline",
        "Sans,28\nDialogue: injected",
        28,
        "FFFFFF",
        &[],
        1920,
        1080
    )
    .is_err());

    // Subtitle timestamp overflow / multibyte ms refuse, not panic.
    assert!(parse_subtitles(
        "1\n999999999999999999:00:00,000 --> 00:00:02,000\nx\n",
        "srt"
    )
    .is_err());
    assert!(parse_subtitles("1\n00:00:01,00\u{fffd} --> 00:00:02,000\nx\n", "srt").is_err());
}
