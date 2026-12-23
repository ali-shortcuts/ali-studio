//! Multi-round-18: shop-live + sermon + security-cam
//! end-to-end on synthetic media.

use ali_studio::security_cam::*;
use ali_studio::sermon::*;
use ali_studio::shop_live::*;
use std::path::PathBuf;
use std::process::Command;

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-studio-mr18-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn ffmpeg(args: &[&str]) {
    let st = Command::new("ffmpeg").args(args).status().unwrap();
    assert!(st.success(), "ffmpeg {args:?}");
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
fn shop_sermon_security_end_to_end() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir();
    // Host clip with audio.
    let host = d.join("host.mp4");
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", "gradients=size=360x640:c0=0x402850:c1=0x14101c:duration=8:rate=15",
        "-f", "lavfi", "-i", "sine=frequency=220:duration=8",
        "-shortest", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac",
        host.to_str().unwrap(),
    ]);
    let shop_out = d.join("shop.mp4");
    let r = run_shop_live(&ShopLiveRequest {
        action: "full".into(),
        output: shop_out.display().to_string(),
        title: "فروش امروز".into(),
        host_name: "علی".into(),
        source_path: Some(host.display().to_string()),
        products: vec![
            ShopProduct {
                name: "زعفران اصل".into(), price: 750_000.0, old_price: 1_000_000.0,
                currency: "تومان".into(), code: "ZAF1".into(), stock: 7, stock_total: 20,
                hold_ms: 3000, note: "بسته یک گرمی".into(), ..Default::default()
            },
            ShopProduct {
                name: "عسل طبیعی".into(), price: 450_000.0, currency: "تومان".into(),
                hold_ms: 3000, ..Default::default()
            },
        ],
        countdown_ms: 600_000,
        ticker_text: "ارسال رایگان امروز".into(),
        discount_code: "ALI10".into(),
        width: 540,
        height: 960,
        fps: 15,
        fa_digits: true,
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.products, 2);
    assert!((r.max_discount_pct - 25.0).abs() < 0.01);

    // Sermon: voice + 50 Hz hum, quote + chapters + audio clean.
    let talk = d.join("talk.wav");
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", "sine=frequency=160:duration=8",
        "-f", "lavfi", "-i", "sine=frequency=50:duration=8",
        "-filter_complex", "[0:a]volume=0.5[a];[1:a]volume=0.2[b];[a][b]amix=inputs=2",
        talk.to_str().unwrap(),
    ]);
    let sermon_out = d.join("sermon.mp4");
    let r = run_sermon(&SermonRequest {
        action: "full".into(),
        output: sermon_out.display().to_string(),
        title: "سخنرانی هفته".into(),
        speaker: "استاد".into(),
        source_path: Some(talk.display().to_string()),
        quotes: vec![QuoteCard {
            text: "متن نقل‌قول شما اینجاست".into(),
            reference: "منبع شما".into(),
            hold_ms: 4000,
            ..Default::default()
        }],
        chapters: vec![
            SermonChapter { title: "آغاز".into(), start_ms: 0 },
            SermonChapter { title: "بخش اصلی".into(), start_ms: 4000 },
        ],
        width: 640,
        height: 360,
        fps: 15,
        duration_ms: 8000,
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert!(r.audio_cleaned);
    assert!(r.chapters_embedded);
    assert!(r.chapters_text.starts_with("0:00"));

    // Security cam: static room, white box moves 2s..5s.
    let cam = d.join("cam.mp4");
    // drawbox x is evaluated once at config; overlay x is per-frame.
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", "color=c=0x303840:size=640x360:duration=8:rate=15",
        "-f", "lavfi", "-i", "color=c=white:size=80x80:duration=8:rate=15",
        "-filter_complex", "[0:v][1:v]overlay=x='if(between(t,2,5),50+(t-2)*120,-200)':y=140",
        "-c:v", "libx264", "-pix_fmt", "yuv420p",
        cam.to_str().unwrap(),
    ]);
    let cam_out = d.join("review.mp4");
    let r = run_security_cam(&SecurityCamRequest {
        action: "full".into(),
        source: Some(cam.display().to_string()),
        output: cam_out.display().to_string(),
        title: "CAM 01".into(),
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.events.len(), 1, "{:?}", r.events);
    assert!(r.events[0].start_ms >= 1500 && r.events[0].start_ms <= 2600, "{:?}", r.events[0]);
    assert!(r.motion_frames > 10);

    // Timelapse + privacy with caller box.
    let tl_out = d.join("timelapse.mp4");
    let r = run_security_cam(&SecurityCamRequest {
        action: "timelapse".into(),
        source: Some(cam.display().to_string()),
        output: tl_out.display().to_string(),
        timelapse_step: 5,
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert!(r.frames < r.source_frames);

    let priv_out = d.join("privacy.mp4");
    let r = run_security_cam(&SecurityCamRequest {
        action: "privacy".into(),
        source: Some(cam.display().to_string()),
        output: priv_out.display().to_string(),
        boxes: vec![ali_studio::privacy::PrivacyBox {
            label: "door".into(), x: 0.1, y: 0.3, w: 0.3, h: 0.4,
            ..Default::default()
        }],
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.privacy_boxes, 1);
}
