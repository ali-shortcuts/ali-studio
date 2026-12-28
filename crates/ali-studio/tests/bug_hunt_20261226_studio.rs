//! Bug-hunt 2026-12-26: cache / finance / settings / project_file.
use ali_studio::cache;
use ali_studio::finance::{allocations, change_pct, run_finance, FinanceAsset, FinanceRequest};
use ali_studio::project_file::AliProject;
use ali_studio::settings::load_settings;
use ali_studio::{Clip, Project, RationalTime, TimeRange, Timeline, TimelineItem, Track, TrackKind};
use std::path::PathBuf;

fn tmpdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ali-bughunt-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn finance_math_is_finite_and_scaled() {
    assert_eq!(change_pct(&[100.0, f64::NAN]), None);
    assert_eq!(change_pct(&[100.0, f64::INFINITY]), None);
    // (1e308 - -1e308) overflows f64, but the change is exactly +200%.
    assert_eq!(change_pct(&[-1e308, 1e308]), Some(200.0));
    // Sum of two 1e308 overflows; shares are still 50/50.
    let a = allocations(&[1e308, 1e308]);
    assert!((a[0] - 50.0).abs() < 1e-9 && (a[1] - 50.0).abs() < 1e-9, "{a:?}");
    // Non-finite values get no share and do not poison the rest.
    let a = allocations(&[f64::INFINITY, 100.0, f64::NAN, 300.0]);
    assert_eq!(a[0], 0.0);
    assert!((a[1] - 25.0).abs() < 1e-9 && a[2] == 0.0 && (a[3] - 75.0).abs() < 1e-9, "{a:?}");
}

#[test]
fn finance_refuses_mixed_currencies_and_overflowing_total() {
    let dir = tmpdir("finance");
    let asset = |symbol: &str, value: f64, currency: &str| FinanceAsset {
        symbol: symbol.into(),
        value,
        currency: currency.into(),
        ..Default::default()
    };
    let base = FinanceRequest {
        action: "portfolio".into(),
        output: dir.join("o.mp4").to_string_lossy().into_owned(),
        width: 160,
        height: 160,
        duration_ms: 500,
        fps: 1,
        ..Default::default()
    };
    let mixed = FinanceRequest {
        assets: vec![asset("A", 100.0, "USD"), asset("B", 100.0, "EUR")],
        ..base.clone()
    };
    assert!(run_finance(&mixed).is_err(), "USD+EUR must not sum as one currency");
    let overflow = FinanceRequest {
        assets: vec![asset("A", 1e308, "USD"), asset("B", 1e308, "USD")],
        ..base
    };
    assert!(run_finance(&overflow).is_err(), "total_value must stay finite");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn settings_unknown_field_bom_version0_and_directory() {
    let dir = tmpdir("settings");
    let path = dir.join("settings.json");
    // Typo'd field must refuse, not silently fall back to defaults.
    std::fs::write(&path, r#"{"langauge":"en"}"#).unwrap();
    assert!(load_settings(&path).is_err(), "unknown field accepted");
    // Version 0 never existed.
    std::fs::write(&path, r#"{"version":0,"language":"en"}"#).unwrap();
    assert!(load_settings(&path).is_err(), "version 0 accepted");
    // BOM (Windows editors) must load.
    std::fs::write(&path, "\u{feff}{\"language\":\"en\"}").unwrap();
    let (s, existed) = load_settings(&path).unwrap();
    assert!(existed && s.language == "en");
    // A directory at the settings path is not "no settings file".
    assert!(load_settings(&dir).is_err(), "directory treated as missing");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cache_key_parts_cannot_be_forged() {
    assert_ne!(
        cache::content_key("a\u{1f}b", "c"),
        cache::content_key("a", "b\u{1f}c"),
        "separator inside a part forged another key"
    );
}

#[test]
fn cache_prune_and_clear_leave_unknown_dirs_alone() {
    let root = tmpdir("cache-unknown");
    let other = root.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let keep = other.join("user-file.bin");
    std::fs::write(&keep, vec![1u8; 5000]).unwrap();
    let (n, _) = cache::prune_to_cap(&root, 0, None).unwrap();
    assert_eq!(n, 0, "prune evicted a file outside the known kinds");
    assert!(keep.is_file());
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn cache_env_symlinks_cap_and_tmp_clear() {
    // Env mutation is process-global; this is the only env test here.
    let root = tmpdir("cache-env");
    let outside = tmpdir("cache-outside");
    let victim = outside.join("victim.bin");
    std::fs::write(&victim, b"keep me").unwrap();
    // Kind dir is a symlink to a directory outside the cache root.
    std::os::unix::fs::symlink(&outside, root.join("thumbnails")).unwrap();
    std::env::set_var("ALI_STUDIO_CACHE", &root);
    // Clearing that kind must not delete files outside the root.
    let report = cache::clear_cache(Some("thumbnails")).unwrap();
    assert!(victim.is_file(), "clear followed symlinked kind dir");
    assert_eq!(report.removed_entries, 0);
    // Storing through a symlinked kind dir must refuse, not write outside.
    let key = cache::content_key("thumbnails", "x");
    assert!(cache::store_bytes("thumbnails", &key, "png", b"data").is_err());
    assert!(!outside.join(format!("{key}.png")).exists());
    // A symlinked entry must not be served as a hit.
    std::fs::remove_file(root.join("thumbnails")).unwrap();
    std::fs::create_dir_all(root.join("thumbnails")).unwrap();
    std::os::unix::fs::symlink(&victim, root.join("thumbnails").join(format!("{key}.png"))).unwrap();
    assert!(cache::lookup("thumbnails", &key, "png").is_none(), "symlink entry served");
    // Leftover tmp files are cache garbage: clear removes them.
    let tmp = root.join("thumbnails").join(".tmp-123-456");
    std::fs::write(&tmp, b"partial").unwrap();
    cache::clear_cache(Some("thumbnails")).unwrap();
    assert!(!tmp.exists(), "clear left tmp garbage behind");
    // Absurd cap must saturate, not overflow/wrap to a tiny cap.
    std::env::set_var("ALI_STUDIO_CACHE_CAP_MB", "18446744073709551615");
    assert_eq!(cache::cache_cap_bytes(), u64::MAX);
    std::env::remove_var("ALI_STUDIO_CACHE_CAP_MB");
    std::env::remove_var("ALI_STUDIO_CACHE");
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&outside);
}

fn project_with_sequence_clip(speed: f64) -> AliProject {
    let clip = Clip {
        name: "nested".into(),
        source: PathBuf::from("media/a.mp4"),
        source_range: TimeRange {
            start: RationalTime { value: 0, rate: 30 },
            duration: RationalTime { value: 30, rate: 30 },
        },
        speed,
        ..Default::default()
    };
    let mut project = Project {
        name: "Demo".into(),
        timeline: Timeline::default(),
        ..Default::default()
    };
    project.sequences.insert(
        "seq".into(),
        Timeline {
            fps: 30,
            tracks: vec![Track {
                kind: TrackKind::Video,
                name: "V1".into(),
                items: vec![TimelineItem::Clip(clip)],
                ..Default::default()
            }],
            markers: Vec::new(),
        },
    );
    AliProject::new(project)
}

#[test]
fn project_validates_sequences_ui_and_bom() {
    // Invalid clip inside a nested sequence must refuse like the main timeline.
    assert!(project_with_sequence_clip(-1.0).validate().is_err());
    assert!(project_with_sequence_clip(f64::NAN).validate().is_err());
    assert!(project_with_sequence_clip(1.0).validate().is_ok());
    // UI snapshot values are validated against the settings catalogues.
    let mut p = project_with_sequence_clip(1.0);
    p.ui.language = Some("xx".into());
    assert!(p.validate().is_err(), "invalid ui language accepted");
    let mut p = project_with_sequence_clip(1.0);
    p.ui.playhead_frame = -5;
    assert!(p.validate().is_err(), "negative playhead accepted");
    // BOM project file loads.
    let text = project_with_sequence_clip(1.0).to_json().unwrap();
    assert!(AliProject::from_json(&format!("\u{feff}{text}")).is_ok());
}
