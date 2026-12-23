//! Multi-round-21: virtual-bg + product-spin + event-promo
//! end-to-end on caller data (synthetic, no weights).

use ali_studio::event_promo::*;
use ali_studio::product_spin::*;
use ali_studio::virtual_bg::*;
use std::path::PathBuf;
use std::process::Command;

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-studio-mr21-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn ffmpeg(args: &[String]) {
    let out = Command::new("ffmpeg").args(args).output().unwrap();
    assert!(out.status.success(), "ffmpeg {args:?}: {}",
            String::from_utf8_lossy(&out.stderr));
}

// Bare CI runners have no ffmpeg/ffprobe: these are real-render
// integration tests, so skip gracefully there instead of failing
// on a missing external engine. Set UNIFIED_REQUIRE_FFMPEG=1 to
// force-run (and fail honestly) where the engines must exist.
fn ffmpeg_tools_available() -> bool {
    if std::env::var("UNIFIED_REQUIRE_FFMPEG").is_ok_and(|v| v == "1") {
        return true;
    }
    ["ffmpeg", "ffprobe"].iter().all(|tool| {
        std::process::Command::new(tool)
            .arg("-version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    })
}

#[test]
fn virtual_bg_product_event_end_to_end() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir();
    // Green-screen clip: green bg + moving red subject + tone.
    let green = d.join("green.mp4");
    ffmpeg(&[
        "-y".into(), "-v".into(), "error".into(),
        "-f".into(), "lavfi".into(),
        "-i".into(), "color=c=0x00FF00:s=640x360:r=15:d=3".into(),
        "-f".into(), "lavfi".into(),
        "-i".into(), "color=c=0xC03030:s=130x170:r=15:d=3".into(),
        "-f".into(), "lavfi".into(),
        "-i".into(), "sine=frequency=440:sample_rate=44100:d=3".into(),
        "-filter_complex".into(),
        "[0:v][1:v]overlay=x='120+40*t':y=110[v]".into(),
        "-map".into(), "[v]".into(), "-map".into(), "2:a".into(),
        "-c:v".into(), "libx264".into(), "-pix_fmt".into(), "yuv420p".into(),
        "-c:a".into(), "aac".into(), "-shortest".into(),
        green.display().to_string(),
    ]);
    let plate = d.join("plate.png");
    ffmpeg(&[
        "-y".into(), "-v".into(), "error".into(),
        "-f".into(), "lavfi".into(),
        "-i".into(), "gradients=s=640x360:c0=0x203060:c1=0xE08040:x0=0:y0=0:x1=640:y1=360".into(),
        "-frames:v".into(), "1".into(), plate.display().to_string(),
    ]);
    let r = run_virtual_bg(&VirtualBgRequest {
        action: "full".into(),
        source: Some(green.display().to_string()),
        output: d.join("vbg.mp4").display().to_string(),
        plate_path: Some(plate.display().to_string()),
        relight: "warm".into(), blur_sigma: 10.0, light_wrap: 0.4,
        ..Default::default()
    }).unwrap();
    assert!(r.verified, "{r:?}");
    assert!(r.subject_percent > 1.0 && r.subject_percent < 60.0, "{r:?}");

    // Turntable: 12 synthetic product photos.
    let mut frames = Vec::new();
    for i in 0..12 {
        let p = d.join(format!("spin-{i:02}.png"));
        let x = 60 + i * 8;
        ffmpeg(&[
            "-y".into(), "-v".into(), "error".into(),
            "-f".into(), "lavfi".into(),
            "-i".into(), "color=c=0x2A3040:s=480x360".into(),
            "-vf".into(), format!("drawbox=x={x}:y=90:w=110:h=180:color=0xE8A020:t=fill"),
            "-frames:v".into(), "1".into(), p.display().to_string(),
        ]);
        frames.push(p.display().to_string());
    }
    let r = run_product_spin(&ProductSpinRequest {
        action: "full".into(),
        output: d.join("product.mp4").display().to_string(),
        frames, product_name: "هدفون نمونه".into(), price: "$129".into(),
        chapters: vec![
            SpinChapter { title: "باز کردن جعبه".into(), ..Default::default() },
            SpinChapter { title: "داخل جعبه".into(),
                description: "کابل و دفترچه".into(), ..Default::default() },
        ],
        specs: vec![
            SpecItem { name: "باتری".into(), value: "40h".into() },
            SpecItem { name: "وزن".into(), value: "250g".into() },
        ],
        width: 640, height: 360, fps: 15, duration_ms: 9000,
        fa_digits: true,
        ..Default::default()
    }).unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.photos, 12);
    assert!(!r.pseudo_spin);

    let r = run_event_promo(&EventPromoRequest {
        action: "full".into(),
        output: d.join("event.mp4").display().to_string(),
        event_name: "همایش نمونه".into(), date_text: "1405/01/15".into(),
        venue: "کابل".into(), countdown_s: 90_061,
        tickets: vec![
            TicketTier { name: "عمومی".into(), price: "$20".into(),
                perks: vec!["ورود".into()], remaining: 40, ..Default::default() },
            TicketTier { name: "ویژه".into(), price: "$50".into(),
                perks: vec!["ردیف جلو".into()], featured: true, ..Default::default() },
        ],
        schedule: vec![
            ScheduleItem { time: "09:00".into(), title: "آغاز".into(), ..Default::default() },
            ScheduleItem { time: "10:30".into(), title: "سخنرانی".into(),
                speaker: "علی".into(), room: "تالار ۱".into() },
        ],
        cta: "ثبت‌نام کنید".into(),
        width: 640, height: 360, fps: 15, duration_ms: 9000,
        fa_digits: true,
        ..Default::default()
    }).unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.tickets, 2);
    assert_eq!(r.sessions, 2);
}
