//! Photo round integration: slideshow (Ken Burns + xfade),
//! collage, before/after slider, beat-sync on a click track,
//! depth parallax, and EXIF orientation correction — all
//! rendered for real on synthetic stills, ffprobe-verified by
//! the module itself.

use ali_studio::photo::{render_photo, PhotoRequest};
use std::path::{Path, PathBuf};
use std::process::Command;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-studio-photo-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn ffmpeg(args: &[&str]) {
    let out = Command::new("ffmpeg").args(args).output().unwrap();
    assert!(
        out.status.success(),
        "ffmpeg {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn still(path: &Path, lavfi: &str) {
    ffmpeg(&[
        "-y", "-v", "error", "-f", "lavfi", "-i", lavfi,
        "-frames:v", "1", &path.to_string_lossy(),
    ]);
}

fn req(action: &str, output: &Path) -> PhotoRequest {
    serde_json::from_value(serde_json::json!({
        "action": action,
        "output": output.to_string_lossy(),
        "width": 640, "height": 360, "fps": 30,
    }))
    .unwrap()
}

/// Insert an EXIF APP1 segment with the given orientation into
/// a JPEG written by ffmpeg.
fn with_exif_orientation(jpeg: &Path, orientation: u16) {
    let data = std::fs::read(jpeg).unwrap();
    assert_eq!(&data[..2], &[0xFF, 0xD8]);
    let mut tiff: Vec<u8> = Vec::new();
    tiff.extend(b"II");
    tiff.extend(42u16.to_le_bytes());
    tiff.extend(8u32.to_le_bytes());
    tiff.extend(1u16.to_le_bytes());
    tiff.extend(0x0112u16.to_le_bytes());
    tiff.extend(3u16.to_le_bytes());
    tiff.extend(1u32.to_le_bytes());
    tiff.extend(orientation.to_le_bytes());
    tiff.extend([0, 0]);
    tiff.extend(0u32.to_le_bytes());
    let mut app1 = b"Exif\0\0".to_vec();
    app1.extend(&tiff);
    let mut out = vec![0xFF, 0xD8, 0xFF, 0xE1];
    out.extend(((app1.len() + 2) as u16).to_be_bytes());
    out.extend(app1);
    out.extend(&data[2..]);
    std::fs::write(jpeg, out).unwrap();
}

fn pixel(path: &Path, x: u32, y: u32) -> [u8; 3] {
    // Decode one frame to rgb24 and read the pixel.
    let report = ali_studio::probe_sync(&path.to_path_buf()).unwrap();
    let (w, h) = (report.width.unwrap(), report.height.unwrap());
    let out = Command::new("ffmpeg")
        .args([
            "-v", "error", "-noautorotate", "-i", &path.to_string_lossy(),
            "-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1",
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    let o = ((y * w + x) * 3) as usize;
    assert!(out.stdout.len() >= (w * h * 3) as usize);
    [out.stdout[o], out.stdout[o + 1], out.stdout[o + 2]]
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
fn photo_actions_end_to_end() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("e2e");
    // Four distinct stills + a depth gradient + click track.
    let colors = ["red", "green", "blue", "orange"];
    let mut photos: Vec<String> = Vec::new();
    for (i, c) in colors.iter().enumerate() {
        let p = d.join(format!("p{i}.png"));
        still(&p, &format!("color={c}:size=800x600"));
        photos.push(p.to_string_lossy().into_owned());
    }
    let depth = d.join("depth.png");
    still(&depth, "gradients=size=800x600:c0=black:c1=white:x0=0:y0=0:x1=800:y1=0");
    // 120 BPM click track, 8 s (beat every 500 ms).
    let music = d.join("clicks.wav");
    ffmpeg(&[
        "-y", "-v", "error", "-f", "lavfi",
        "-i", "aevalsrc='if(lt(mod(t\\,0.5)\\,0.03)\\,sin(2*PI*1000*t)\\,0)':s=44100:d=8",
        &music.to_string_lossy(),
    ]);

    // Slideshow: 3 photos x 2 s screen time each (xfade starts
    // on the 2 s boundaries) -> 6 s total.
    let out = d.join("slideshow.mp4");
    let mut r = req("slideshow", &out);
    r.photos = photos[..3].to_vec();
    r.duration_ms = 2000;
    r.transition_ms = 500;
    let res = render_photo(&r).unwrap();
    assert!(res.verified, "{res:?}");
    assert_eq!(res.planned_ms, 6000);
    assert_eq!(res.cuts_ms, vec![0, 2000, 4000]);
    assert!((res.measured_ms.unwrap() as i64 - 6000).abs() <= 200);

    // Collage video + still.
    let out = d.join("collage.mp4");
    let mut r = req("collage", &out);
    r.photos = photos.clone();
    r.duration_ms = 2000;
    let res = render_photo(&r).unwrap();
    assert!(res.verified && res.measured_ms == Some(2000), "{res:?}");
    let out_png = d.join("collage.png");
    let mut r = req("collage", &out_png);
    r.photos = photos.clone();
    let res = render_photo(&r).unwrap();
    assert!(res.verified && res.width == 640 && res.height == 360, "{res:?}");

    // Before/after slider with labels.
    let out = d.join("ba.mp4");
    let mut r = req("before-after", &out);
    r.before = Some(photos[0].clone());
    r.after = Some(photos[2].clone());
    r.duration_ms = 3000;
    r.before_label = "Before".into();
    r.after_label = "After".into();
    let res = render_photo(&r).unwrap();
    assert!(res.verified && res.measured_ms == Some(3000), "{res:?}");

    // Beat-sync: cuts on measured beats, music kept.
    let out = d.join("beats.mp4");
    let mut r = req("beat-sync", &out);
    r.photos = photos.clone();
    r.music = Some(music.to_string_lossy().into_owned());
    r.beats_per_photo = 2;
    r.duration_ms = 6000;
    r.transition_ms = 200;
    let res = render_photo(&r).unwrap();
    assert!(res.verified, "{res:?}");
    assert!(res.beats_ms.len() >= 8, "beats: {:?}", res.beats_ms);
    assert!(res.cuts_ms.len() >= 4, "cuts: {:?}", res.cuts_ms);
    assert!(res.lufs_measured.is_some(), "{res:?}");

    // Parallax from caller depth map.
    let out = d.join("parallax.mp4");
    let mut r = req("parallax", &out);
    r.source = Some(photos[3].clone());
    r.depth_map = Some(depth.to_string_lossy().into_owned());
    r.duration_ms = 2000;
    let res = render_photo(&r).unwrap();
    assert!(res.verified && res.measured_ms == Some(2000), "{res:?}");

    // Refusals are named, never faked.
    let mut r = req("parallax", &d.join("x.mp4"));
    r.source = Some(photos[0].clone());
    let err = render_photo(&r).unwrap_err();
    assert_eq!(err.mcp_kind(), "input");
    assert!(err.message().contains("depth_map"), "{err}");
    let mut r = req("beat-sync", &d.join("x.mp4"));
    r.photos = photos.clone();
    assert_eq!(render_photo(&r).unwrap_err().mcp_kind(), "input");
    let r = req("hologram", &d.join("x.mp4"));
    assert_eq!(render_photo(&r).unwrap_err().mcp_kind(), "input");
}

#[test]
fn exif_orientation_corrected_in_pixels() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("exif");
    // Stored 80x40: left half red, right half blue.
    let src = d.join("stored.jpg");
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", "color=red:size=40x40",
        "-f", "lavfi", "-i", "color=blue:size=40x40",
        "-filter_complex", "[0][1]hstack",
        "-frames:v", "1", &src.to_string_lossy(),
    ]);
    // Orientation 6 = rotate 90 CW for display: 40x80, red on top.
    with_exif_orientation(&src, 6);
    let out = d.join("oriented.png");
    let mut r = req("orient", &out);
    r.source = Some(src.to_string_lossy().into_owned());
    let res = render_photo(&r).unwrap();
    assert!(res.verified, "{res:?}");
    assert_eq!(res.photos[0].exif_orientation, Some(6));
    assert_eq!((res.width, res.height), (40, 80));
    let top = pixel(&out, 20, 10);
    let bottom = pixel(&out, 20, 70);
    assert!(top[0] > 150 && top[2] < 100, "top should be red: {top:?}");
    assert!(bottom[2] > 150 && bottom[0] < 100, "bottom should be blue: {bottom:?}");

    // Slideshow also applies it (display dims reported).
    let out = d.join("show.mp4");
    let mut r = req("slideshow", &out);
    r.photos = vec![src.to_string_lossy().into_owned()];
    r.duration_ms = 1000;
    r.transition_ms = 0;
    let res = render_photo(&r).unwrap();
    assert!(res.verified, "{res:?}");
    assert_eq!(
        (res.photos[0].display_width, res.photos[0].display_height),
        (40, 80)
    );
    assert!(res.notes.iter().any(|n| n.contains("EXIF orientation 6 applied")));
}
