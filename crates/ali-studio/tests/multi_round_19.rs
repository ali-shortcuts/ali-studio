//! Multi-round-19: karaoke-party + weather-cards +
//! family-archive end-to-end on synthetic media.

use ali_studio::family_archive::*;
use ali_studio::karaoke_party::*;
use ali_studio::weather_cards::*;
use std::path::PathBuf;
use std::process::Command;

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-studio-mr19-{}", std::process::id()));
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
fn karaoke_weather_family_end_to_end() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir();
    // Karaoke backing clip with audio.
    let clip = d.join("stage.mp4");
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", "gradients=size=640x360:c0=0x301848:c1=0x100820:duration=12:rate=15",
        "-f", "lavfi", "-i", "sine=frequency=330:duration=12",
        "-shortest", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac",
        clip.to_str().unwrap(),
    ]);
    let karaoke_out = d.join("karaoke.mp4");
    let r = run_karaoke_party(&KaraokePartyRequest {
        action: "full".into(),
        output: karaoke_out.display().to_string(),
        title: "شب کارائوکه".into(),
        source_path: Some(clip.display().to_string()),
        lines: vec![
            KaraokeLine {
                text: "دل من با توست".into(), translation: "My heart is with you".into(),
                start_ms: 0, end_ms: 3000, singer: "علی".into(),
            },
            KaraokeLine {
                text: "همیشه و هر جا".into(), translation: "Always and everywhere".into(),
                start_ms: 3000, end_ms: 6000, singer: "سارا".into(),
            },
        ],
        scores: vec![
            KaraokeScore { name: "علی".into(), score: 88.0 },
            KaraokeScore { name: "سارا".into(), score: 95.0 },
        ],
        width: 640,
        height: 360,
        fps: 15,
        fa_digits: true,
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.lines, 2);
    assert_eq!(r.singers, 2);
    assert_eq!(r.winner, "سارا");
    assert_eq!(r.countdown_ms, 3000);

    // Weather: today + 4-day forecast + news card.
    let weather_out = d.join("weather.mp4");
    let day = |label: &str, cond: &str, temp: f64, low: f64, high: f64| WeatherDay {
        label: label.into(), condition: cond.into(), temp, has_temp: true,
        low, high, has_range: true, humidity: 40.0, wind_kmh: 12.0,
        precip_pct: 10.0, ..Default::default()
    };
    let r = run_weather_cards(&WeatherCardsRequest {
        action: "full".into(),
        output: weather_out.display().to_string(),
        city: "کابل".into(),
        days: vec![
            day("امروز", "sunny", 24.0, 14.0, 26.0),
            day("فردا", "partly", 22.0, 13.0, 25.0),
            day("شنبه", "rain", 18.0, 11.0, 20.0),
            day("یکشنبه", "snow", 6.0, 0.0, 9.0),
        ],
        news: vec![NewsCard {
            title: "هوای صاف در راه است".into(),
            summary: "دمای هوا در روزهای آینده بالا می‌رود".into(),
            source: "خبرگزاری شما".into(), time_label: "09:00".into(),
            ..Default::default()
        }],
        width: 640,
        height: 360,
        fps: 15,
        fa_digits: true,
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.days, 4);
    assert_eq!(r.news, 1);

    // Family photos: faded synthetic stills in two years.
    let mut photos = Vec::new();
    for (i, (year, color)) in [(1995, "0x8a6a4a"), (1995, "0x6a7a8a"), (2010, "0x4a8a5a")]
        .iter().enumerate()
    {
        let p = d.join(format!("photo{i}.png"));
        ffmpeg(&[
            "-y", "-v", "error",
            "-f", "lavfi", "-i",
            &format!("gradients=size=640x480:c0={color}:c1=0xd8c8a8:duration=0.04:rate=25"),
            "-frames:v", "1", p.to_str().unwrap(),
        ]);
        photos.push(FamilyPhoto {
            path: p.display().to_string(), year: *year,
            caption: format!("خاطره {}", i + 1), hold_ms: 2000,
        });
    }
    // Restore one faded photo -> PNG, contrast must widen.
    let restored = d.join("restored.png");
    let r = run_family_archive(&FamilyArchiveRequest {
        action: "restore".into(),
        output: restored.display().to_string(),
        source_path: Some(photos[0].path.clone()),
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert!(r.std_after > r.std_before, "{r:?}");

    // Full album: year chapters + restored slideshow.
    let album_out = d.join("album.mp4");
    let r = run_family_archive(&FamilyArchiveRequest {
        action: "full".into(),
        output: album_out.display().to_string(),
        title: "آلبوم خانواده".into(),
        photos,
        restore: true,
        width: 640,
        height: 480,
        fps: 15,
        fa_digits: true,
        ..Default::default()
    })
    .unwrap();
    assert!(r.verified, "{r:?}");
    assert_eq!(r.photos, 3);
    assert_eq!(r.chapters, vec!["1995".to_string(), "2010".to_string()]);
}
