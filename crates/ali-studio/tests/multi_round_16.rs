//! Multi-round-16 integration: presentation + kids story +
//! ad/product end to end on synthetic media.

use ali_studio::ad_product::{run_ad_product, AdProductRequest, AdScene};
use ali_studio::kids_story::{run_kids_story, KidsStoryRequest, StoryPage, StoryWord};
use ali_studio::presentation::{run_presentation, PointerEvent, PresentationRequest, Slide};
use std::path::{Path, PathBuf};
use std::process::Command;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-studio-mr16-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn ffmpeg(args: &[&str]) {
    let out = Command::new("ffmpeg").args(args).output().unwrap();
    assert!(out.status.success(), "ffmpeg {args:?}: {}",
        String::from_utf8_lossy(&out.stderr));
}

fn clip(path: &Path, seconds: &str, freq: &str) {
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", &format!("testsrc2=size=640x360:rate=30:duration={seconds}"),
        "-f", "lavfi", "-i", &format!("sine=frequency={freq}:sample_rate=48000:duration={seconds}"),
        "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p",
        "-c:a", "aac", "-shortest", path.to_str().unwrap(),
    ]);
}

fn image(path: &Path, colour: &str) {
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", &format!("color=c={colour}:size=800x450"),
        "-frames:v", "1", path.to_str().unwrap(),
    ]);
}

fn tone(path: &Path, seconds: &str, freq: &str) {
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", &format!("sine=frequency={freq}:sample_rate=44100:duration={seconds}"),
        "-c:a", "pcm_s16le", path.to_str().unwrap(),
    ]);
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
fn presentation_full_and_refusals() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("pres");
    let slide_img = d.join("slide1.png");
    image(&slide_img, "0x224488");
    let speaker = d.join("speaker.mp4");
    clip(&speaker, "4", "330");
    let out = d.join("pres.mp4");
    let chapters = d.join("chapters.txt");
    let r = run_presentation(&PresentationRequest {
        action: "full".into(),
        output: out.display().to_string(),
        chapters_output: Some(chapters.display().to_string()),
        title: "ارائهٔ علی".into(),
        slides: vec![
            Slide {
                image: slide_img.display().to_string(),
                title: "آغاز".into(),
                chapter: "آغاز".into(),
                hold_ms: 3000,
                pointer: vec![PointerEvent {
                    at_ms: 600, x: 0.5, y: 0.45, kind: "ring".into(), ..Default::default()
                }],
                ..Default::default()
            },
            Slide {
                title: "نکته‌های مهم".into(),
                bullets: vec!["نکتهٔ یک".into(), "نکتهٔ دو".into()],
                chapter: "بخش اصلی".into(),
                hold_ms: 3000,
                pointer: vec![PointerEvent {
                    at_ms: 800, x: 0.3, y: 0.4, kind: "highlight".into(),
                    w: 0.4, h: 0.16, ..Default::default()
                }],
                ..Default::default()
            },
        ],
        speaker_path: Some(speaker.display().to_string()),
        speaker_name: "علی".into(),
        width: 640, height: 360, fps: 24, fa_digits: true,
        ..Default::default()
    }).unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.slides, 2);
    assert_eq!(r.placeholder_slides, 1);
    assert_eq!(r.pointer_events, 2);
    assert_eq!(r.chapters.len(), 2);
    assert!(r.speaker);
    let text = std::fs::read_to_string(&chapters).unwrap();
    assert!(text.contains("0:00"), "{text}");
    assert!(text.contains("0:03"), "{text}");
    // Refusals: speaker without clip, pointer without events.
    let bad = PresentationRequest {
        action: "speaker".into(), output: d.join("x.mp4").display().to_string(),
        slides: vec![Slide { title: "t".into(), ..Default::default() }],
        ..Default::default()
    };
    assert!(run_presentation(&bad).is_err());
    let bad = PresentationRequest {
        action: "chapters".into(), output: d.join("x.mp4").display().to_string(),
        slides: vec![Slide { title: "t".into(), ..Default::default() }],
        ..Default::default()
    };
    assert!(run_presentation(&bad).is_err());
}

#[test]
fn kids_story_full_and_refusals() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("kids");
    let page_img = d.join("page1.png");
    image(&page_img, "0x88cc66");
    let narration = d.join("narration.wav");
    tone(&narration, "3", "262");
    let out = d.join("story.mp4");
    let r = run_kids_story(&KidsStoryRequest {
        action: "full".into(),
        output: out.display().to_string(),
        title: "قصهٔ خرگوش".into(),
        pages: vec![
            StoryPage {
                image: page_img.display().to_string(),
                title: "روزی روزگاری".into(),
                text: "خرگوش کوچولو در جنگل زندگی می‌کرد".into(),
                words: vec![
                    StoryWord { word: "خرگوش".into(), start_ms: 300, end_ms: 900 },
                    StoryWord { word: "کوچولو".into(), start_ms: 900, end_ms: 1500 },
                    StoryWord { word: "در".into(), start_ms: 1500, end_ms: 1800 },
                    StoryWord { word: "جنگل".into(), start_ms: 1800, end_ms: 2400 },
                ],
                sfx: "pop".into(),
                hold_ms: 3000,
                ..Default::default()
            },
            StoryPage {
                title: "دوست تازه".into(),
                text: "او یک دوست تازه پیدا کرد".into(),
                sfx: "notification".into(),
                hold_ms: 3000,
                ..Default::default()
            },
        ],
        narration_path: Some(narration.display().to_string()),
        style: "storybook".into(),
        width: 640, height: 360, fps: 24, fa_digits: true,
        ..Default::default()
    }).unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.pages, 2);
    assert_eq!(r.placeholder_pages, 1);
    assert_eq!(r.sfx_events, 2);
    assert!(r.narration);
    assert_eq!(r.word_timings, "estimated");
    let bad = KidsStoryRequest {
        action: "narration".into(), output: d.join("x.mp4").display().to_string(),
        pages: vec![StoryPage { text: "hi".into(), ..Default::default() }],
        ..Default::default()
    };
    assert!(run_kids_story(&bad).is_err());
    let bad = KidsStoryRequest {
        action: "full".into(), output: d.join("x.mp4").display().to_string(),
        pages: vec![StoryPage { text: "hi".into(), sfx: "boom".into(), ..Default::default() }],
        ..Default::default()
    };
    assert!(run_kids_story(&bad).is_err());
}

#[test]
fn ad_product_variants_and_refusals() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("ad");
    let product_img = d.join("product.png");
    image(&product_img, "0xcc5533");
    let logo = d.join("logo.png");
    image(&logo, "0xffffff");
    let music = d.join("music.wav");
    tone(&music, "6", "392");
    let out = d.join("ad.mp4");
    let r = run_ad_product(&AdProductRequest {
        action: "full".into(),
        output: out.display().to_string(),
        product: "کفش علی".into(),
        tagline: "سبک و راحت".into(),
        price: "۹۹۹ هزار تومان".into(),
        old_price: "۱٬۲۹۹ هزار تومان".into(),
        cta: "همین حالا سفارش بده".into(),
        logo_path: Some(logo.display().to_string()),
        scenes: vec![
            AdScene {
                source: product_img.display().to_string(),
                headline: "جدید رسید".into(),
                subtext: "رنگ‌های متنوع".into(),
                ..Default::default()
            },
            AdScene {
                headline: "ارسال رایگان".into(),
                ..Default::default()
            },
        ],
        durations_s: vec![6],
        platforms: vec!["reels".into(), "youtube".into()],
        music_path: Some(music.display().to_string()),
        fps: 24, fa_digits: true,
        ..Default::default()
    }).unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.variants.len(), 2);
    assert_eq!(r.placeholder_scenes, 1);
    for v in &r.variants {
        assert!(Path::new(&v.output).exists(), "{}", v.output);
        assert!(v.verified, "{v:?}");
    }
    let reels = r.variants.iter().find(|v| v.platform == "reels").unwrap();
    assert_eq!((reels.width, reels.height), (720, 1280));
    let bad = AdProductRequest {
        action: "price-cta".into(), output: d.join("x.mp4").display().to_string(),
        product: "X".into(), ..Default::default()
    };
    assert!(run_ad_product(&bad).is_err());
    let bad = AdProductRequest {
        action: "crops".into(), output: d.join("x.mp4").display().to_string(),
        product: "X".into(), platforms: vec!["tv".into()], ..Default::default()
    };
    assert!(run_ad_product(&bad).is_err());
}
