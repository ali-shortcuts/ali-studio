//! Bug-hunt 2026-12-26 (2): presets / doctor / crash / review / render_util.
use ali_studio::presets::{PresetStore, UserPreset};
use ali_studio::project_file::AliProject;
use ali_studio::review::{add_comment, review_sheet_html, set_status, timecode, ReviewComment};
use ali_studio::{Project, Timeline};
use std::path::PathBuf;

fn tmpdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ali-bughunt2-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn project() -> AliProject {
    AliProject::new(Project {
        name: "Demo".into(),
        timeline: Timeline { fps: 30, tracks: Vec::new(), markers: Vec::new() },
        ..Default::default()
    })
}

#[test]
fn doctor_parsers_skip_legend_and_wrapped_df() {
    let f = "Filters:\n T.. = Timeline support\n S.. = Slice threading\n C.. = Command support\n ... = ...\n TSC drawtext V->V Draw text\n ... loudnorm A->A Loudness\n";
    assert_eq!(ali_studio::doctor::parse_filter_names(f), vec!["drawtext", "loudnorm"]);
    let e = "Encoders:\n V..... = Video\n A..... = Audio\n S..... = Subtitle\n .F.... = Frame-level multithreading\n ------\n V....D libx264 libx264 H.264\n A..... aac AAC\n";
    assert_eq!(ali_studio::doctor::parse_encoder_names(e), vec!["libx264", "aac"]);
    // Long filesystem names wrap onto their own line in df output.
    let wrapped = "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/mapper/a-very-long-volume-name\n 100000 40000 60000 40% /\n";
    assert_eq!(ali_studio::doctor::parse_df_available_kib(wrapped), Some(60000));
}

#[cfg(unix)]
#[test]
fn doctor_find_on_path_needs_executable_and_bare_name() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tmpdir("doctorpath");
    let prog = dir.join("ffmpeg");
    std::fs::write(&prog, b"not a binary").unwrap();
    std::fs::set_permissions(&prog, std::fs::Permissions::from_mode(0o644)).unwrap();
    let path_var = dir.display().to_string();
    assert_eq!(ali_studio::doctor::find_on_path("ffmpeg", &path_var), None,
        "a non-executable file is not a usable ffmpeg");
    std::fs::set_permissions(&prog, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(ali_studio::doctor::find_on_path("ffmpeg", &path_var), Some(prog));
    assert_eq!(ali_studio::doctor::find_on_path("../ffmpeg", &path_var), None);
    assert_eq!(ali_studio::doctor::find_on_path("", &path_var), None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn presets_refuse_typos_bom_loads_and_names_are_clean() {
    let dir = tmpdir("presets");
    // Unknown field (typo) must not silently drop the user's choice.
    let typo = dir.join("typo.json");
    std::fs::write(&typo, r#"{"format":"ali-studio-presets","version":1,"presets":[{"name":"Warm","export_presets":"reels"}]}"#).unwrap();
    assert!(PresetStore::load(&typo).is_err(), "unknown field accepted");
    // BOM (Windows editors) loads.
    let bom = dir.join("bom.json");
    std::fs::write(&bom, "\u{feff}{\"format\":\"ali-studio-presets\",\"version\":1,\"presets\":[{\"name\":\"Warm\"}]}").unwrap();
    let store = PresetStore::load(&bom).unwrap();
    assert_eq!(store.get("  warm ").unwrap().name, "Warm", "padded query should match");
    // Padded duplicate is still a duplicate.
    let dup = dir.join("dup.json");
    std::fs::write(&dup, r#"{"format":"ali-studio-presets","version":1,"presets":[{"name":" Warm "},{"name":"warm"}]}"#).unwrap();
    assert!(PresetStore::load(&dup).is_err(), "padded duplicate accepted");
    // A directory at the path is not "no presets yet".
    assert!(PresetStore::load_or_new(&dir).is_err());
    // Decorate typo refuses at validate time, as documented.
    let bad = UserPreset {
        name: "Warm".into(),
        decorate: Some(serde_json::json!({"titelz": []})),
        ..Default::default()
    };
    assert!(bad.validate().is_err(), "decorate typo accepted");
    // Control characters / unbounded names refuse.
    let ctrl = UserPreset { name: "Warm\nFAKE".into(), ..Default::default() };
    assert!(ctrl.validate().is_err());
    let long = UserPreset { name: "x".repeat(500), ..Default::default() };
    assert!(long.validate().is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn presets_save_does_not_follow_predictable_tmp_symlink() {
    let dir = tmpdir("presetsave");
    let victim = dir.join("victim.txt");
    std::fs::write(&victim, "keep me").unwrap();
    let path = dir.join("presets.json");
    let predictable_tmp = PathBuf::from(format!("{}.tmp-{}", path.display(), std::process::id()));
    std::os::unix::fs::symlink(&victim, &predictable_tmp).unwrap();
    let mut store = PresetStore::default();
    store.upsert(UserPreset { name: "Warm".into(), ..Default::default() }).unwrap();
    store.save(&path).unwrap();
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me",
        "save wrote through the planted tmp symlink");
    assert_eq!(PresetStore::load(&path).unwrap().presets.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn crash_entry_cannot_forge_entries_and_log_rotates() {
    let entry = ali_studio::crash::format_crash_entry(
        "ali-studio\n=== forged crash ===",
        1_700_000_000,
        "main\nlocation: forged",
        "boom\n=== ali-studio crash ===\nmessage: forged",
        "src/x.rs:1:2",
    );
    assert_eq!(entry.lines().filter(|l| l.starts_with("===")).count(), 1, "{entry}");
    assert!(entry.contains("boom"), "{entry}");
    // Unbounded payload is capped.
    let big = ali_studio::crash::format_crash_entry("app", 1, "t", &"x".repeat(100_000), "l");
    assert!(big.len() < 20_000, "entry {} bytes", big.len());
    // A log past the cap rotates instead of growing forever.
    let dir = tmpdir("crash");
    let log = dir.join("crash.log");
    std::fs::write(&log, vec![b'x'; 1_100_000]).unwrap();
    ali_studio::crash::append_crash_log(&log, "new entry\n").unwrap();
    assert!(std::fs::metadata(&log).unwrap().len() < 100_000, "log not rotated");
    assert!(dir.join("crash.log.1").is_file(), "rotated log missing");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn review_comments_validated_sorted_and_capped() {
    let mut p = project();
    // Same-frame order is numeric id order, not lexical (c2 before c10).
    for id in ["c10", "c2"] {
        p.comments.push(ReviewComment {
            id: id.into(), frame: 30, end_frame: None,
            author: "A".into(), text: format!("note {id}"),
            status: "open".into(), at: String::new(), replies: Vec::new(),
        });
    }
    let html = review_sheet_html(&p);
    assert!(html.find("note c2").unwrap() < html.find("note c10").unwrap(), "{html}");
    // Multi-line text keeps its line breaks in the sheet.
    let mut p2 = project();
    add_comment(&mut p2, 0, None, "Ali", "line one\nline two", "").unwrap();
    assert!(review_sheet_html(&p2).contains("pre-wrap"));
    // Caps and control characters refuse.
    assert!(add_comment(&mut p2, 0, None, &"a".repeat(500), "x", "").is_err());
    assert!(add_comment(&mut p2, 0, None, "A", &"x".repeat(50_000), "").is_err());
    assert!(add_comment(&mut p2, 0, None, "A", "x", "2026\nFAKE").is_err());
    // Status input is normalised.
    let id = p2.comments[0].id.clone();
    set_status(&mut p2, &id, " Resolved ").unwrap();
    assert_eq!(p2.comments[0].status, "resolved");
    // A crafted project file cannot smuggle invalid comments past load.
    let mut bad = project();
    bad.comments.push(ReviewComment {
        id: "c1".into(), frame: -5, end_frame: None,
        author: "A".into(), text: "x".into(),
        status: "maybe".into(), at: String::new(), replies: Vec::new(),
    });
    bad.comments.push(bad.comments[0].clone());
    assert!(bad.validate().is_err(), "duplicate/invalid comments accepted");
    // Timecode frame field widens past two digits at high fps.
    assert_eq!(timecode(119, 120), "00:00:00:119");
}

#[test]
fn render_util_edges() {
    assert_eq!(ali_studio::render_util::even(u32::MAX), u32::MAX - 1);
    assert_eq!(ali_studio::render_util::even(0), 2);
    let dir = tmpdir("renderutil");
    let src = dir.join("in.mp4");
    std::fs::write(&src, b"x").unwrap();
    // Output that is an existing directory refuses up front.
    assert!(ali_studio::render_util::output_path(&src, &dir.display().to_string(), "test").is_err());
    // Leading-dash output is not handed to ffmpeg as an option.
    let args = ali_studio::render_util::encode_args(
        &src, "", "libx264", "yuv420p", &[], false, None, false,
        std::path::Path::new("-out.mp4"),
    );
    assert_eq!(args.last().unwrap(), "./-out.mp4", "{args:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
