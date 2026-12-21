//! Consolidation round: GUI navigation catalogue.
//!
//! The inspector grew to 49 tabs (0 pipeline .. 48 fitness)
//! plus the Home dashboard (49). This module is the single
//! source of truth mapping tab id -> slug -> category, used by
//! the category navigation, tool search, favourites/recent
//! (persisted as slugs in core settings) and the Ctrl+K
//! command palette. Tab ids and env seeds (ALI_STUDIO_TAB)
//! are unchanged from previous rounds; only the presentation
//! is reorganised. Pure data + search, unit-tested headless.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Edit,
    Color,
    Audio,
    Shapes,
    Social,
    Tools,
    Settings,
}

impl Category {
    pub const ALL: [Category; 7] = [
        Category::Edit,
        Category::Color,
        Category::Audio,
        Category::Shapes,
        Category::Social,
        Category::Tools,
        Category::Settings,
    ];

    pub fn slug(self) -> &'static str {
        match self {
            Category::Edit => "edit",
            Category::Color => "color",
            Category::Audio => "audio",
            Category::Shapes => "shapes",
            Category::Social => "social",
            Category::Tools => "tools",
            Category::Settings => "settings",
        }
    }

    pub fn i18n_key(self) -> &'static str {
        match self {
            Category::Edit => "nav.cat.edit",
            Category::Color => "nav.cat.color",
            Category::Audio => "nav.cat.audio",
            Category::Shapes => "nav.cat.shapes",
            Category::Social => "nav.cat.social",
            Category::Tools => "nav.cat.tools",
            Category::Settings => "nav.cat.settings",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TabDef {
    pub id: u8,
    pub slug: &'static str,
    pub i18n_key: &'static str,
    pub category: Category,
    /// Extra search terms (en + fa, space separated).
    pub keywords: &'static str,
}

pub const HOME_TAB: u8 = 49;

const fn t(
    id: u8,
    slug: &'static str,
    i18n_key: &'static str,
    category: Category,
    keywords: &'static str,
) -> TabDef {
    TabDef { id, slug, i18n_key, category, keywords }
}

/// All inspector tabs. Ids 0..=48 are the historical tabs;
/// 49 is the consolidation Home dashboard; 50/51/52 are
/// multi-round-10 subtitles / color-match / export-farm;
/// 53/54/55 are multi-round-11 privacy / visualizer / intro-outro;
/// 56/57/58 are multi-round-12 stopmotion / timelapse / docscan;
/// 59/60/61 are multi-round-13 music-video / interview / travel-vlog;
/// 62/63/64 are multi-round-14 animation-studio / comic / audiobook;
/// 65/66/67 are multi-round-15 live-stream / repair / library;
/// 68/69/70 are multi-round-16 presentation / kids-story / ad-product;
/// 71/72/73 are multi-round-17 documentary / music-practice / language;
/// 74/75/76 are multi-round-18 shop-live / sermon / security-cam;
/// 77/78/79 are multi-round-19 karaoke-party / weather-cards / family-archive;
/// 80/81/82 are multi-round-20 code-tutorial / finance / health;
/// 83/84/85 are multi-round-21 virtual-bg / product-spin / event-promo.
pub static TABS: &[TabDef] = &[
    t(49, "home", "tab.home", Category::Edit, "dashboard recent projects templates doctor خانه داشبورد پروژه‌های اخیر"),
    t(0, "pipeline", "tab.pipeline", Category::Edit, "smart pipeline stages پایپ‌لاین هوشمند مراحل"),
    t(2, "queue", "tab.queue", Category::Edit, "batch queue decorate titles watermark صف خروجی دسته‌ای عنوان واترمارک"),
    t(4, "templates", "tab.templates", Category::Edit, "template preset قالب آماده"),
    t(8, "review", "tab.review", Category::Edit, "comments notes بازبینی یادداشت نظر"),
    t(10, "keyframes", "tab.keyframes", Category::Edit, "keyframe curve کی‌فریم منحنی"),
    t(12, "interchange", "tab.interchange", Category::Edit, "edl fcpxml xmeml otio premiere final cut davinci تبادل"),
    t(13, "record", "tab.record", Category::Edit, "capture screen webcam mic obs ضبط صفحه وب‌کم میکروفون"),
    t(14, "smart", "tab.smart", Category::Edit, "chapters highlight duplicates filler contact sheet هوشمند فصل هایلایت تکراری"),
    t(18, "photo", "tab.photo", Category::Edit, "slideshow ken burns collage before after عکس اسلایدشو کلاژ"),
    t(21, "archive", "tab.archive", Category::Edit, "alipack snapshot diff consolidate backup آرشیو نسخه پشتیبان"),
    t(22, "draw", "tab.draw", Category::Edit, "drawing animation canvas onion نقاشی انیمیشن بوم"),
    t(23, "nodes", "tab.nodes", Category::Edit, "node graph wires گره گراف"),
    t(24, "script", "tab.script", Category::Edit, "scripting automation اسکریپت خودکارسازی"),
    t(28, "tracker", "tab.tracker", Category::Edit, "point tracking stabilise ردیابی نقطه"),
    t(29, "remove", "tab.remove", Category::Edit, "object removal inpaint logo حذف شیء"),
    t(32, "retime", "tab.retime", Category::Edit, "slow motion timelapse hyperlapse interpolate اسلوموشن تایم‌لپس"),
    t(33, "scale", "tab.scale", Category::Edit, "upscale downscale super resolution بزرگ‌نمایی مقیاس"),
    t(35, "tutorial", "tab.tutorial", Category::Edit, "cursor zoom keystroke blur آموزش نشانگر"),
    t(50, "subtitles", "tab.subtitles", Category::Edit, "subtitle editor cue srt vtt ass spellcheck translate زیرنویس ویرایش غلط‌یاب ترجمه"),
    t(52, "export-farm", "tab.exportfarm", Category::Edit, "export farm platform youtube shorts tiktok package qc خروجی پلتفرم بسته انتشار"),
    t(53, "privacy", "tab.privacy", Category::Edit, "privacy blur pixelate blackout spotlight punch-in face hide حریم خصوصی محو پیکسلی پوشاندن چهره"),
    t(55, "intro-outro", "tab.introoutro", Category::Edit, "intro outro opener end card logo sting subscribe اینترو اوترو کارت آغاز پایان مشترک"),
    t(56, "stopmotion", "tab.stopmotion", Category::Edit, "stop motion stopmotion onion hold frames stills animation استاپ موشن فریم‌به‌فریم پیاز"),
    t(62, "animation-studio", "tab.animstudio", Category::Edit, "animation studio rig bones lip sync walk cycle character انیمیشن استخوان لب‌خوانی راه رفتن شخصیت"),
    t(57, "timelapse", "tab.timelapse", Category::Edit, "timelapse deflicker day night astro star trails تایم‌لپس ضد سوسو ستاره"),
    t(3, "color", "tab.color", Category::Color, "lut scopes ducking رنگ اسکوپ"),
    t(25, "grade", "tab.grade", Category::Color, "colour grading wheels curves lift gamma gain درجه‌بندی رنگ"),
    t(30, "greenscreen", "tab.greenscreen", Category::Color, "chroma key spill پرده سبز کروماکی"),
    t(31, "hdr", "tab.hdr", Category::Color, "pq hlg tonemap"),
    t(51, "color-match", "tab.colormatch", Category::Color, "color match white balance gray world kelvin skin tone تطابق رنگ تراز سفیدی پوست"),
    t(9, "mixer", "tab.mixer", Category::Audio, "volume pan tracks میکسر صدا"),
    t(17, "audio", "tab.audio", Category::Audio, "music sfx synth voice موسیقی افکت صدا"),
    t(26, "restore", "tab.restore", Category::Audio, "declip declick hum denoise ترمیم صدا نویز"),
    t(34, "podcast", "tab.podcast", Category::Audio, "audiogram chapters align پادکست"),
    t(64, "audiobook", "tab.audiobook", Category::Audio, "audiobook m4b chapters cover narrator loudness کتاب صوتی فصل جلد گوینده"),
    t(65, "live-stream", "tab.livestream", Category::Social, "live stream rtmp scenes overlays countdown record broadcast پخش زنده صحنه شمارش معکوس"),
    t(66, "repair", "tab.repair", Category::Tools, "repair corrupt remux sync drift deinterlace fps fix تعمیر خراب همگام‌سازی"),
    t(67, "library", "tab.library", Category::Tools, "library organize rename duplicates catalog archive media کتابخانه مرتب‌سازی تکراری فهرست"),
    t(68, "presentation", "tab.presentation", Category::Social, "presentation slides speaker pip pointer chapters pdf deck ارائه اسلاید سخنران نشانگر فصل"),
    t(69, "kids-story", "tab.kidsstory", Category::Social, "kids story children narration word highlight sfx storybook قصه کودک روایت کلمه افکت صدا"),
    t(70, "ad-product", "tab.adproduct", Category::Social, "ad product advert price cta logo variants crops reels تبلیغ محصول قیمت لوگو فروش"),
    t(71, "documentary", "tab.documentary", Category::Social, "documentary film archive narration map timeline credits مستند فیلم آرشیو روایت نقشه تاریخ تیتراژ"),
    t(72, "music-practice", "tab.musicpractice", Category::Audio, "music practice metronome chords tuner slow loop تمرین موسیقی مترونوم آکورد تیونر"),
    t(73, "language", "tab.language", Category::Social, "language learning shadowing dual subtitles vocab pronunciation آموزش زبان سایه زیرنویس واژگان تلفظ"),
    t(74, "shop-live", "tab.shoplive", Category::Social, "shop live shopping commerce product price countdown ticker recipe فروش زنده خرید محصول قیمت شمارش معکوس دستور پخت"),
    t(75, "sermon", "tab.sermon", Category::Social, "sermon lecture quote scripture chapters audio clean speaker خطبه سخنرانی نقل قول فصل پاک‌سازی صدا"),
    t(76, "security-cam", "tab.securitycam", Category::Tools, "security camera cctv motion events timelapse privacy blur review دوربین امنیتی حرکت تایم‌لپس حریم خصوصی"),
    t(77, "karaoke-party", "tab.karaokeparty", Category::Social, "karaoke party singalong lyrics dual score countdown duet کارائوکه مهمانی هم‌خوانی متن امتیاز شمارش"),
    t(78, "weather-cards", "tab.weathercards", Category::Social, "weather forecast cards city temperature rain snow news هواشناسی پیش‌بینی کارت شهر دما باران برف خبر"),
    t(79, "family-archive", "tab.familyarchive", Category::Social, "family archive photos memories album restore genealogy خانواده آلبوم عکس خاطره ترمیم قدیمی"),
    t(80, "code-tutorial", "tab.codetutorial", Category::Edit, "code tutorial typing syntax highlight terminal programming screencast آموزش کد برنامه‌نویسی تایپ ترمینال"),
    t(81, "finance", "tab.finance", Category::Social, "finance chart ticker portfolio stocks assets money مالی نمودار سهام پرتفوی بازار"),
    t(82, "health", "tab.health", Category::Social, "health meditation breathing steps sleep metrics wellness سلامت مدیتیشن تنفس گام خواب"),
    t(83, "virtual-bg", "tab.virtualbg", Category::Color, "virtual background green screen plate blur relight studio پس‌زمینه مجازی پرده سبز محو نورپردازی استودیو"),
    t(84, "product-spin", "tab.productspin", Category::Social, "product 360 spin turntable unboxing specs shop محصول چرخش آنباکسینگ مشخصات فروشگاه"),
    t(85, "event-promo", "tab.eventpromo", Category::Social, "event promo countdown tickets schedule conference concert رویداد شمارش معکوس بلیت برنامه همایش کنسرت"),
    t(54, "visualizer", "tab.visualizer", Category::Audio, "visualizer spectrum waveform bars particles music lyric طیف‌سنج موج صدا موسیقی ذرات"),
    t(1, "shapes", "tab.shapes", Category::Shapes, "catalog 82 tools ابزارها شکل‌ها"),
    t(15, "3d", "tab.3d", Category::Shapes, "obj gltf extrude text سه‌بعدی"),
    t(16, "vfx", "tab.vfx", Category::Shapes, "particles fire snow confetti glitch جلوه ذرات"),
    t(40, "whiteboard", "tab.whiteboard", Category::Shapes, "draw reveal hand تخته سفید"),
    t(19, "social", "tab.social", Category::Social, "safe zone caption thumbnail hashtag اجتماعی کپشن"),
    t(36, "dataviz", "tab.dataviz", Category::Social, "chart bar line pie counter نمودار"),
    t(37, "map", "tab.map", Category::Social, "route gpx geojson نقشه مسیر"),
    t(38, "lyrics", "tab.lyrics", Category::Social, "lyric video kinetic ترانه متن آهنگ"),
    t(39, "sports", "tab.sports", Category::Social, "telestration arrows scorebug ورزشی تحلیل"),
    t(41, "meme", "tab.meme", Category::Social, "reaction duet stitch میم"),
    t(42, "tour", "tab.tour", Category::Social, "real estate product floorplan تور ملک محصول"),
    t(43, "event", "tab.event", Category::Social, "wedding birthday credits مراسم عروسی"),
    t(44, "news", "tab.news", Category::Social, "ticker lower third breaking خبر"),
    t(45, "education", "tab.education", Category::Social, "quiz flashcard lesson worksheet درس آموزش آزمون"),
    t(46, "gaming", "tab.gaming", Category::Social, "montage facecam beat بازی گیمینگ"),
    t(47, "cooking", "tab.cooking", Category::Social, "recipe ingredients timer آشپزی دستور"),
    t(48, "fitness", "tab.fitness", Category::Social, "workout interval timer ورزش تمرین"),
    t(59, "music-video", "tab.musicvideo", Category::Social, "music video clip song beat cuts lyric visualizer colour pulse موزیک ویدیو کلیپ ضرب ترانه خواننده"),
    t(60, "interview", "tab.interview", Category::Social, "interview qa host guest auto switch lower third quote مصاحبه گفتگو مهمان پرسش"),
    t(61, "travel-vlog", "tab.travelvlog", Category::Social, "travel vlog trip journey destination map chapters budget سفر ولاگ گردش مقصد نقشه"),
    t(63, "comic", "tab.comic", Category::Social, "comic manga panels speech bubbles page turn کمیک مانگا پنل حباب گفتگو ورق"),
    t(5, "doctor", "tab.doctor", Category::Tools, "ffmpeg check health بررسی سلامت"),
    t(7, "plugins", "tab.plugins", Category::Tools, "plugin consent افزونه"),
    t(11, "jobs", "tab.jobs", Category::Tools, "background jobs cache کارهای پس‌زمینه کش"),
    t(20, "qc", "tab.qc", Category::Tools, "quality check loudness black freeze کنترل کیفیت"),
    t(27, "360", "tab.360", Category::Tools, "equirect reframe planet vr180"),
    t(58, "docscan", "tab.docscan", Category::Tools, "document scan docscan page perspective flip ocr اسکن سند صفحه"),
    t(6, "settings", "tab.settings", Category::Settings, "language theme accent scale تنظیمات زبان تم"),
];

pub fn tab_by_id(id: u8) -> Option<&'static TabDef> {
    TABS.iter().find(|t| t.id == id)
}

pub fn tab_by_slug(slug: &str) -> Option<&'static TabDef> {
    TABS.iter().find(|t| t.slug == slug)
}

pub fn tabs_in(category: Category) -> impl Iterator<Item = &'static TabDef> {
    TABS.iter().filter(move |t| t.category == category)
}

/// Normalise for search: lowercase, fold Arabic/Persian letter
/// variants (ي/ك -> ی/ک), drop ZWNJ and separators so
/// "green-screen", "greenscreen" and "پرده‌سبز" all match.
pub fn normalize(text: &str) -> String {
    text.chars()
        .filter_map(|c| match c {
            '\u{200c}' | '-' | '_' | ' ' | '/' => None,
            'ي' => Some('ی'),
            'ك' => Some('ک'),
            'ة' => Some('ه'),
            c => Some(c),
        })
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// Search tabs by slug, en/fa label (supplied by caller from
/// the i18n table) and keywords. Empty query returns all tabs
/// in catalogue order. Ranking: slug prefix, slug contains,
/// label contains, keyword contains; stable within a rank.
pub fn search<'a>(
    query: &str,
    label: impl Fn(&TabDef) -> (String, String),
) -> Vec<&'a TabDef>
where
    TabDef: 'a,
{
    let q = normalize(query.trim());
    if q.is_empty() {
        return TABS.iter().collect();
    }
    let mut scored: Vec<(u8, usize, &TabDef)> = Vec::new();
    for (i, tab) in TABS.iter().enumerate() {
        let slug = normalize(tab.slug);
        let (en, fa) = label(tab);
        let rank = if slug.starts_with(&q) {
            0
        } else if slug.contains(&q) {
            1
        } else if normalize(&en).contains(&q) || normalize(&fa).contains(&q) {
            2
        } else if tab.keywords.split_whitespace()
            .any(|w| normalize(w).starts_with(&q))
            || normalize(tab.category.slug()).starts_with(&q)
        {
            3
        } else if normalize(tab.keywords).contains(&q) {
            // Whole-string contains catches ZWNJ-joined Persian
            // queries; ranked below word-prefix so "lut" finds the
            // LUT tab before "resolution" on the scale tab.
            4
        } else {
            continue;
        };
        scored.push((rank, i, tab));
    }
    scored.sort_by_key(|(rank, i, _)| (*rank, *i));
    scored.into_iter().map(|(_, _, t)| t).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(tab: &TabDef) -> (String, String) {
        // Stand-in for the i18n table in headless tests.
        (tab.slug.to_string(), String::new())
    }

    #[test]
    fn catalogue_covers_every_tab_once() {
        assert_eq!(TABS.len(), 86, "49 historical tabs + home + 3 multi-round-10 + 3 multi-round-11 + 3 multi-round-12 + 3 multi-round-13 + 3 multi-round-14 + 3 multi-round-15 + 3 multi-round-16 + 3 multi-round-17 + 3 multi-round-18 + 3 multi-round-19 + 3 multi-round-20 + 3 multi-round-21");
        let mut ids: Vec<u8> = TABS.iter().map(|t| t.id).collect();
        ids.sort_unstable();
        assert_eq!(ids, (0..=85).collect::<Vec<u8>>());
        let mut slugs: Vec<&str> = TABS.iter().map(|t| t.slug).collect();
        slugs.sort_unstable();
        slugs.dedup();
        assert_eq!(slugs.len(), TABS.len(), "slugs unique");
        for cat in Category::ALL {
            assert!(tabs_in(cat).count() >= 1, "{} empty", cat.slug());
        }
        assert_eq!(tab_by_id(HOME_TAB).unwrap().slug, "home");
        assert_eq!(tab_by_slug("grade").unwrap().id, 25);
        assert_eq!(tab_by_slug("fitness").unwrap().category, Category::Social);
        assert_eq!(tab_by_slug("music-video").unwrap().id, 59);
        assert_eq!(tab_by_slug("interview").unwrap().id, 60);
        assert_eq!(tab_by_slug("travel-vlog").unwrap().id, 61);
        assert_eq!(tab_by_slug("animation-studio").unwrap().id, 62);
        assert_eq!(tab_by_slug("comic").unwrap().id, 63);
        assert_eq!(tab_by_slug("audiobook").unwrap().id, 64);
        assert_eq!(tab_by_slug("live-stream").unwrap().id, 65);
        assert_eq!(tab_by_slug("repair").unwrap().id, 66);
        assert_eq!(tab_by_slug("library").unwrap().id, 67);
        assert_eq!(tab_by_slug("presentation").unwrap().id, 68);
        assert_eq!(tab_by_slug("kids-story").unwrap().id, 69);
        assert_eq!(tab_by_slug("ad-product").unwrap().id, 70);
        assert_eq!(tab_by_slug("documentary").unwrap().id, 71);
        assert_eq!(tab_by_slug("music-practice").unwrap().id, 72);
        assert_eq!(tab_by_slug("language").unwrap().id, 73);
        assert_eq!(tab_by_slug("shop-live").unwrap().id, 74);
        assert_eq!(tab_by_slug("sermon").unwrap().id, 75);
        assert_eq!(tab_by_slug("security-cam").unwrap().id, 76);
        assert_eq!(tab_by_slug("karaoke-party").unwrap().id, 77);
        assert_eq!(tab_by_slug("weather-cards").unwrap().id, 78);
        assert_eq!(tab_by_slug("family-archive").unwrap().id, 79);
        assert_eq!(tab_by_slug("code-tutorial").unwrap().id, 80);
        assert_eq!(tab_by_slug("finance").unwrap().id, 81);
        assert_eq!(tab_by_slug("health").unwrap().id, 82);
        assert_eq!(tab_by_slug("virtual-bg").unwrap().id, 83);
        assert_eq!(tab_by_slug("product-spin").unwrap().id, 84);
        assert_eq!(tab_by_slug("event-promo").unwrap().id, 85);
        assert_eq!(tab_by_slug("settings").unwrap().category, Category::Settings);
    }

    #[test]
    fn search_ranks_and_folds() {
        assert_eq!(search("", labels).len(), TABS.len());
        assert_eq!(search("grade", labels)[0].slug, "grade");
        assert_eq!(search("green-screen", labels)[0].slug, "greenscreen");
        assert_eq!(search("پرده سبز", labels)[0].slug, "greenscreen");
        assert_eq!(search("پرده‌سبز", labels)[0].slug, "greenscreen");
        assert_eq!(search("lut", labels)[0].slug, "color");
        assert!(search("zzzz-nope", labels).is_empty());
        // Category search finds its members.
        let audio = search("audio", labels);
        assert!(audio.iter().any(|t| t.slug == "mixer"));
    }
}
