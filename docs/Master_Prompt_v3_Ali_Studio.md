# Master Prompt v3 — Ali Studio
# Unified Native Rust Video Platform — نسخهٔ اصلاح‌شده

تاریخ: 2026-12-02
نام محصول: **Ali Studio** — نه `unified-video`، نه VidForge.
**نام موقت و تغییرپذیر:** نام فعلی Ali Studio است، ولی این نام نهایی و ثابت نیست —
مالک هر وقت بخواهد می‌تواند آن را عوض کند. نام باید در یک جای واحد تعریف شود
(مثلاً `PRODUCT_NAME` / فیلد `name` در Cargo.toml) و در CLI، README، docs و UI
از همان‌جا خوانده شود، نه اینکه در ده‌ها فایل hardcode شده باشد.
تغییر نام = تغییر همان یک مقدار + بازسازی (rebuild)؛ هیچ منطق، تایم‌لاین یا
ابزاری به نام محصول وابسته نیست.
وضعیت: این نسخهٔ v3، نسخهٔ v2 را با ۷ اصلاح انتقادی + شواهد اندازه‌گیری‌شدهٔ 2026-12-02 جایگزین می‌کند.
هدف: **یک ابزار واحد بومی** — یک هستهٔ Rust، یک تایم‌لاین، یک CLI + یک library.
نه AI video-generation. نه ۲۰/۳۳/۱۰۰ ابزار به‌صورت خودکار و یک‌جا.

> هشدار صداقت: هیچ ابزار خودکاری وجود ندارد که ۲۰–۴۰ ابزار ویدیو را reverse کند و
> به‌صورت بومی در یک اپلیکیشن واحد بازسازی کند (تحقیق عمیق 2026-12-02، نتیجه: NO).
> این Master Prompt یک نقشهٔ ساخت دستی و مرحله‌ای است، نه یک دستور جادویی.
> هر ادعا در این سند باید با exit code، نسخهٔ دقیق و مسیر شواهد همراه باشد.

## 0. اصلاحات v3 نسبت به v2 — چه چیزی درست شد

| # | خطای v2 | اصلاح v3 |
|---|---|---|
| 1 | GStreamer Editing Services (GES) هرگز نام برده نشده بود | GES به‌عنوان backend تایم‌لاین/NLE نام برده شد؛ `ges` در gstreamer-rs |
| 2 | `gstreamer-rs` به‌عنوان pure Rust معرفی شده بود | خانهٔ canonical آن GitLab freedesktop است؛ نیازمند GStreamer سیستمی ≥ 1.14 است؛ پس pure Rust نیست |
| 3 | `zmwangx/rust-ffmpeg` بدون توضیح | crate واقعی `ffmpeg-next` نسخهٔ 9.1.0 است؛ طبق README خودش maintenance-only است |
| 4 | نسخهٔ webrtc-rs پین نشده بود | پین: v0.20.0 Sans-I/O (31 July 2026)؛ v0.17.x فقط bug-fix است |
| 5 | rav1e به‌عنوان encoder عمومی معرفی شده بود | rav1e نسخهٔ 0.8.1 (June 2025)، encode-only، کندتر از SVT-AV1، و برای decode به dav1d نیاز دارد |
| 6 | برخورد با GPL ساده‌سازی شده بود | FFI/bundling یک ویرایشگر GPL در یک محصول توزیع‌شده، copyleft را دور نمی‌زند؛ اگر GPL لینک شود، کل توزیع‌شده باید GPL بماند |
| 7 | `VideoEngine` sync بود، بدون async/cancellation/progress/streaming؛ `edit()` مبهم بود؛ هیچ STT انتخاب نشده بود | trait async با cancellation + progress + streaming؛ `edit()` به cut/concat/transform تجزیه شد؛ STT انتخاب شد: WhisperX اصلی، Whisper پیش‌نویس، Silero VAD اول |

## 1. شواهد اندازه‌گیری‌شده — 2026-12-02 (نه ادعا)

- **Engine Agent A — PASS:** حلقهٔ probe → cut → verify با FFmpeg 8.1.2 و CLI فقط-Rust-std،
  بدون dependency خارجی، آفلاین ساخته شد (build ‏1.95s). ورودی 5.000s، 1280×720 h264 + AAC.
  برش re-encode ‏1.5–3.5s: دقیقاً **2.000s، 60 فریم** — frame-accurate.
  برش stream-copy همان بازه: **2.133s**، ~13× سریع‌تر، ولی از keyframe قبلی شروع می‌شود
  و 0.133s اضافه می‌دهد — دقیق نیست. هر دو خروجی verify را پاس کردند.
  شواهد: `~/workspace/ali-studio/work/engine-v01/REPORT.md`
- **Inventory 33 ابزار — DONE:** در لیست ۳۳ تایی مالک **هیچ ابزار GPL نیست** — پس v0.1
  می‌تواند MIT/Apache باشد، به‌شرطی که هیچ کد GPL لینک نشود. ۹ تا از ۳۳ تا لایسنس‌شان
  در sidebar گیت‌هاب اشتباه/خالی بود؛ فایل LICENSE حرف آخر را می‌زند.
  شواهد: `~/workspace/ali-studio/docs/INVENTORY-33.md`
- **Skills Agent B — DONE:** ffmpeg-skill ‏v4.39.0، commit ‏e710a9a، MIT.
  قرارداد ۴۲ ابزار می‌گوید، SKILL.md ‏۴۱ ابزار — همین اختلاف در خود منبع هست.
  ۱۰ ابزار MCP draft ساخته شد؛ ۳۲ تای دیگر «هنوز port نشده» ثبت شد، نه improvise.
  شواهد: `~/workspace/ali-studio/work/skills-port/`
- **Caption Agent C — DONE:** WhisperX تنها منبع قابل‌اعتماد تایم‌استمپ کلمه‌ای است؛
  Whisper معمولی فقط پیش‌نویس (timing می‌تواند ثانیه‌ها خطا داشته باشد)؛
  Silero VAD سبک‌ترین و بهترین نسبت هزینه/فایده است؛ PySceneDetect فقط کاندیدای کات می‌دهد.
  مدل Whisper دانلود نشده (74MB–3GB) — نیازمند تایید مالک است.
  شواهد: `~/workspace/ali-studio/work/caption-audio/`
- **Timeline/Motion Agent D — DONE:** مدل فعلی تایم‌لاین Ali Studio یک ترک، بدون fps و
  transition است — ناکافی است. مدل پیشنهادی v0.2 بر اساس OpenTimelineIO است.
  موشن پیش‌فرض: HyperFrames (Apache-2.0، subprocess). Remotion فقط gated/optional است،
  چون source-available است و بالای ۳ نفر لایسنس شرکتی می‌خواهد — نه MIT.
  شواهد: `~/workspace/ali-studio/work/timeline-motion/`

## 2. معماری — یک هسته، نه ۲۰ معماری موازی

```
Ali Studio
├── Rust core (library `ali-studio`)
│   ├── Timeline v0.2 (OTIO-inspired, frame-quantised — §5)
│   ├── VideoEngine trait (async — §6)
│   ├── Project / RenderRequest / RenderResult
│   └── Capability discovery (runtime: codecs, containers, HW, backends)
├── CLI `ali-studio` — همان core را مصرف می‌کند، implementation جدا ندارد
├── MCP tools (10 عدد در v0.1 — §7) — compatibility بیرونی، نه جزء core
├── Skills as data — SKILL.md + JSON schemas روی همان engine
└── Engines as subprocess / library — هرگز merge ۲۰ UI
    ├── FFmpeg 8.1.2 — engine پیش‌فرض v0.1 (subprocess اول، ffmpeg-next/ffmpeg-sidecar بعداً)
    ├── GStreamer + GES — backend تایم‌لاین/NLE، نیازمند GStreamer سیستمی ≥ 1.14
    ├── MLT — boundary جایگزین (Shotcut/Kdenlive از آن استفاده می‌کنند)
    ├── WhisperX / Whisper / Silero VAD — subprocess، هرگز import torch در Rust core
    └── HyperFrames — HTML → MP4 (Lane A)، Remotion فقط Lane B gated
```

قانون: CLI و library از همان core استفاده کنند. هیچ قابلیت اصلی دو بار پیاده نشود.
Backend-specific typeها به public API نشت نکنند. هر backend پشت trait داخلی انتخاب شود.

## 3. اولویت ادغام — بر اساس inventory 33، نه stars

### P0 — هستهٔ v0.1 (فقط این‌ها)

- FFmpeg subprocess core + probe/cut/verify (ثابت‌شده توسط Agent A)
- Timeline v0.2 + Project schema
- ffmpeg-skill schemas به‌عنوان MCP contract (10 ابزار — §7)
- Silero VAD + PySceneDetect + auto-editor — pipeline تحلیل (subprocess)
- WhisperX captions — فقط بعد از تایید دانلود وزن‌ها توسط مالک
- provenance، license report، SBOM، test و quality system

### P1 — بعد از هسته

- GStreamer + GES به‌عنوان backend تایم‌لاین (بعد از FFmpeg core)
- HyperFrames به‌عنوان HTML-render engine
- Hardware acceleration discovery (VideoToolbox / VAAPI / NVENC / QSV / AMF) + CPU fallback
- LosslessCut-like lossless trim/remux
- howseen-ai/claude-motion-design + LottieFiles motion-design-skill برای code-render

### P2 — بزرگ و اختیاری

- VapourSynth برای filter graph تخصصی (C API ایزوله)
- rav1e 0.8.1 — فقط AV1 software encode، پشت `VideoEncoder`، با benchmark در برابر SVT-AV1؛ decode با dav1d
- webrtc-rs **v0.20.0** Sans-I/O — فقط اگر real-time ingest/preview/delivery واقعاً لازم باشد
- Blender / Natron — فقط reference یا component اختیاری، هرگز rewrite کامل

### EXCLUDED / DEMOTE — ثبت‌شده با دلیل

- MotionClone — EXCLUDE: بدون LICENSE + مدل video-generation (خارج از scope مالک) + GPU/weights
- davinci-resolve-mcp — EXCLUDE برای v0.1: بدون DaVinci Resolve Studio 18.5+ پولی بی‌فایده است
- uncut، yap-studio — DEMOTE به reference: فقط macOS
- GSAP — DEMOTE، vendor/relicense نکن: بدون LICENSE در repo؛ لایسنس proprietary خودش در gsap.com، نه OSI
- Remotion — EXCLUDE از core، فقط Lane B gated: source-available، نه open source؛ رایگان ≤ ۳ نفر
- Olive — DEMOTE: alpha/unstable، آخرین push ‏5 Dec 2024
- کل Blender / OBS / Kdenlive / Shotcut / Natron / OpenShot — هرگز rewrite کامل؛ reference یا FFI boundary با license report

## 4. لایسنس — قانون v3 (جایگزین ساده‌سازی v2)

1. فایل LICENSE هر repo را بخوان؛ sidebar گیت‌هاب قابل‌اعتماد نیست (۹/۳۳ اشتباه بود).
2. MIT / Apache-2.0 / BSD / Unlicense: قابل جذب با attribution و notice.
3. LGPL-2.1+ (FFmpeg، GStreamer، MLT): dynamic linking با compliance مجاز است؛
   فعال‌کردن بخش‌های GPL در FFmpeg، کل آن را GPL می‌کند.
4. **GPL-2.0/3.0: کپی/لینک/ترجمه و re-release با لایسنس دیگر ممنوع است.
   FFI، bundling، subprocess یا «فقط به‌عنوان component» بودن، copyleft را دور نمی‌زند.
   اگر هر کد GPL در محصول توزیع‌شده لینک/باندل شود، کل محصول توزیع‌شده باید GPL بماند
   و تصمیم توزیع GPL نیازمند تایید صریح مالک است.**
5. Source-available (Remotion License): open source نیست؛ شرایط seat و فروش derivative را بخوان.
6. بدون LICENSE (MotionClone، GSAP، remotion-dev/skills): بدون permission — reuse نکن تا LICENSE تایید شود.
7. مدل‌ها و وزن‌ها جدا از کد بررسی شوند: لایسنس وزن، runtime، و حجم (tiny ‏39M تا large ‏~3GB).
8. هر repo جدید: `license-and-provenance-report.md` + SBOM + attribution notices.
9. توزیع نهایی: لایسنس Ali Studio هنوز تصمیم گرفته نشده است (NOT YET DECIDED).
   تا آن تصمیم، هیچ کد GPL وارد توزیع نشود.

## 5. تایم‌لاین v0.2 — مدل OTIO-inspired (طراحی Agent D)

مدل فعلی (`Clip { source, start_ms, duration_ms }`، یک ترک) ناکافی است:
`start_ms` نقطهٔ ورود source را با موقعیت تایم‌لاین قاطی می‌کند؛ fps، gap، transition و audio ندارد.

مدل v0.2 (طراحی، هنوز پیاده نشده):

```rust
pub struct RationalTime { pub rate: f64, pub value: i64 }   // frame-quantised
pub struct TimeRange { pub start: RationalTime, pub duration: RationalTime }
pub enum TrackKind { Video, Audio }
pub enum TimelineItem { Clip(Clip), Gap(Gap), Transition(Transition) }
pub struct Clip {
    pub source: String,
    pub source_range: TimeRange,     // بخش trimشده از فایل
    pub available_range: TimeRange,  // کل فایل
    pub enabled: bool,
    pub metadata: serde_json::Value, // برای round-trip byte-for-byte حفظ شود
}
pub struct Timeline { pub fps: f64, pub tracks: Vec<Track>, pub markers: Vec<Marker> }
```

قوانین mapping از OTIO: موقعیت = جمع تجمعی آیتم‌های قبلی؛
stackهای تو در تو با warning flatten شوند؛ transition ناشناخته import را fail کند، نه حدس؛
metadata ناشناخته حفظ شود؛ frame rate مخلوط با frame صحیح rescale شود.
OTIO فقط interchange است — import/export از طریق JSON با subprocess، نه لینک core ‏C++ در v0.1.

## 6. قرارداد عمومی Rust — اصلاح‌شده (async + cancellation + STT)

```rust
use std::sync::Arc;

pub trait VideoEngine: Send + Sync {
    async fn inspect(&self, input: MediaInput) -> Result<MediaReport, VideoError>;
    async fn analyze(&self, input: MediaInput) -> Result<AnalysisReport, VideoError>;
    // edit() مبهم v2 حذف شد — به عملیات صریح تجزیه شد:
    async fn cut(&self, req: CutRequest) -> Result<Clip, VideoError>;
    async fn concat(&self, req: ConcatRequest) -> Result<Clip, VideoError>;
    async fn render(&self, req: RenderRequest) -> Result<RenderResult, VideoError>;
    async fn transcribe(&self, req: TranscribeRequest) -> Result<Transcript, VideoError>;
    fn capabilities(&self) -> CapabilityReport;
}

pub struct RenderRequest {
    pub project: Project,
    pub output: std::path::PathBuf,
    pub progress: Option<Arc<dyn Fn(RenderProgress) + Send + Sync>>,
    pub cancel: Option<tokio_util::sync::CancellationToken>, // یا معادل std
}
```

- همهٔ عملیات async هستند؛ cancellation و progress و streaming بخشی از قراردادند، نه افزودنی بعدی.
- `transcribe`: **WhisperX اصلی** (word timestamps + diarization)، **Whisper پیش‌نویس**
  با `timing: "rough"`، و **Silero VAD اول** (نقشهٔ speech، قبل از هر ASR).
- خطاها structured هستند: `missing_tool | input | timeout | ffmpeg_error | cancelled | not_measured | unsupported`.
- هرگز ورودی overwrite نشود؛ هرگز دیالوگ کپشن invent نشود؛ هرگز `ffmpeg`/`ffprobe` خام
  از Skill اجرا نشود — فقط از طریق engine.
- خروجی گزارش: `Done: / Steps: / Check: / Look: / Notes:`.

CLI:

```bash
ali-studio doctor
ali-studio inspect input.mp4
ali-studio probe input.mp4
ali-studio cut input.mp4 --from 1.5 --to 3.5 --out cut.mp4
ali-studio render project.json --out final.mp4
ali-studio verify final.mp4
```

## 7. MCP tools v0.1 — ۱۰ ابزار (از ffmpeg-skill v4.39.0)

`ali-studio/probe`, `cut`, `concat`, `caption`, `overlay`, `loudness`, `export`,
`scene-detect`, `silence-trim`, `verify` — schemaها در
`~/workspace/ali-studio/work/skills-port/mcp-tools.json` (valid JSON).
Defaultهای منبع حفظ شده: loudness ‏−14 LUFS / −1 dBTP؛ reels ‏90s / shorts ‏180s / TikTok ‏600s.
۳۲ ابزار دیگر ffmpeg-skill «هنوز port نشده» ثبت شده‌اند — improvise نکن.

Pipeline کپشن/صدا (Agent C):
FFmpeg extract ‏16 kHz mono → Silero VAD → WhisperX (اصلی) / Whisper (پیش‌نویس) →
PySceneDetect موازی (هیچ cue/trim از کات صحنه عبور نکند) → auto-editor در آخر،
با `keep.json` از VAD + کلمات (هر بازه‌ای که کلمه دارد KEEP است).
همهٔ stageها process جدا با contract فایل JSON/CSV/SRT هستند؛ Rust core هرگز torch/OpenCV/Python import نمی‌کند.

Pipeline موشن (Agent D): قانون مشترک `pixels = f(frame)`، `time = frame / fps` —
renderer seek می‌کند و screenshot می‌گیرد، هرگز real-time play نمی‌کند.
- **Lane A (پیش‌فرض):** HyperFrames HTML (`window.__hf = {duration, seek(t)}`) →
  headless Chrome → PNG sequence → FFmpeg → MP4، با ffprobe + frame hash verify شود.
- **Lane B (gated):** Remotion React — فقط بعد از تایید مالک دربارهٔ ≤ ۳ نفر یا Company Licence.
- انیمیشن‌ها (Motion، GSAP، Lottie، WAAPI) فقط **داخل HTML scene** زندگی می‌کنند، هرگز در Rust؛
  و باید seekable باشند (`tl.seek(t)`، `goToAndStop(frame)`) — انیمیشن wall-clock/CSS determinism را می‌شکند.

## 8. حالت سخت‌گیرانهٔ `strict_all_rust` — اصلاح‌شده

v2 این profile را طوری تعریف کرده بود که GStreamer/FFmpeg را هم «فقط specification» می‌دانست،
بدون اینکه بگوید در آن صورت چه چیزی باقی می‌ماند. v3 صریح است:

- در `strict_all_rust`: هیچ Python interpreter، Node/Electron، Qt/KDE app،
  C++ desktop editor یا process خارجی به‌عنوان runtime محصول پذیرفته نمی‌شود؛
- GStreamer، FFmpeg، MLT، VapourSynth — چون runtime غیر-Rust هستند —
  در این profile `UNSUPPORTED_FOR_STRICT_RUST` علامت می‌خورند، مگر اینکه بازنویسی Rust شوند؛
- پس در `strict_all_rust` دامنهٔ codec/container عمداً محدود و مستند می‌شود؛
  بازنویسی کل FFmpeg در scope یک پروژهٔ عادی نیست — این محدودیت را پنهان نکن؛
- در profile عادی `native_product`: بسته‌بندی controlled و audit‌شدهٔ native library
  از طریق FFI/subprocess مجاز است؛ v0.1 در همین profile ساخته می‌شود.

## 9. پذیرش repository جدید — manifest پویا

هر repo جدید را با این معیارها ارزیابی کن (stars فقط شاخص visibility است):

1. maintenance، آخرین commit/release، issue/PR activity، مستندات، تست، license، platform، dependency.
2. دسته: primary Rust-native backend / Rust FFI/bundled backend / clean-room Rust rewrite /
   optional external component / reference/design source / model/runtime/data / skill/knowledge / reject/blocked.
3. artifactها برای هر repo: `popularity-and-maintenance-report.md`، `capability-map.md`،
   `license-and-provenance-report.md`، `rust-integration-decision.md`، `benchmark-and-test-plan.md`.
4. پذیرش فقط با یک vertical slice قابل‌تست: test واقعی، malformed media، cancellation،
   backpressure، timestamp، memory limit، cross-platform behavior، output quality.
5. اگر repo محبوب ولی نامناسب است، با دلیل در EXCLUDED یا OPTIONAL ثبت کن؛ صرفاً به‌خاطر stars وارد نکن.

## 10. معیار پذیرش v0.1 — قابل‌اندازه‌گیری، نه ادعا

- [ ] یک Rust workspace؛ یک core library؛ یک CLI که همان core را مصرف کند
- [ ] `cargo build --release` موفق؛ اجرای مستقل روی سیستم هدف
- [ ] probe → cut → verify با FFmpeg، با exit code و ffprobe ثبت‌شده (Agent A این را ثابت کرد)
- [ ] ۱۰ ابزار MCP با schema معتبر و حداقل یک ابزار واقعاً اجراشده روی engine
- [ ] Timeline v0.2 پیاده‌شده، با import/export OTIO JSON
- [ ] کپشن WhisperX روی یک کلیپ واقعی ۳۰ ثانیه‌ای talking-head، با hand-check در برابر VAD
- [ ] capability discovery در runtime: codecs، containers، HW، backends
- [ ] cancellation + progress + structured errors + observability
- [ ] differential tests + cargo-fuzz برای parserها؛ cross-platform CI
- [ ] SBOM، attribution، license notices؛ reproducible build
- [ ] فهرست شفاف PORTED / PARTIAL / OPTIONAL / EXCLUDED / BLOCKED — به‌روز
- [ ] هیچ ادعای «۲۰/۳۳/۱۰۰ ابزار ادغام شد» بدون شواهد همان commit

## 11. معیار پذیرش محصول نهایی — بلندمدت

یک Rust workspace؛ یک core library؛ یک CLI؛ optional GUI؛ optional stable C ABI/JSON interface؛
backend trait برای FFmpeg، GStreamer/GES و MLT؛ capability discovery؛ cancellation و backpressure؛
structured errors و observability؛ differential tests و cargo-fuzz؛ cross-platform CI؛
SBOM، attribution و license notices؛ reproducible build و installer؛
فهرست شفاف PORTED، PARTIAL، OPTIONAL، EXCLUDED و BLOCKED.

## 12. منابع — اصلاح‌شده (v2 + v3)

- GStreamer Rust bindings — GitLab freedesktop (خانهٔ canonical؛ نیازمند GStreamer سیستمی ≥ 1.14):
  https://gitlab.freedesktop.org/gstreamer/gstreamer-rs
- GStreamer Editing Services (GES) — تایم‌لاین/NLE backend در gstreamer-rs
- FFmpeg Rust bindings — crate `ffmpeg-next` نسخهٔ 9.1.0، maintenance-only:
  https://github.com/zmwangx/rust-ffmpeg
- WebRTC.rs — پین v0.20.0 Sans-I/O (31 July 2026): https://github.com/webrtc-rs/webrtc
- rav1e — 0.8.1، encode-only؛ decode با dav1d: https://github.com/xiph/rav1e
- SVT-AV1 — جایگزین سریع‌تر برای encode AV1 (benchmark لازم است)
- FFmpeg — LGPL-2.1+: https://github.com/FFmpeg/FFmpeg
- OpenTimelineIO — Apache-2.0: https://github.com/AcademySoftwareFoundation/OpenTimelineIO
- ffmpeg-skill — MIT، v4.39.0: https://github.com/kajisho5/ffmpeg-skill
- WhisperX — BSD-2: https://github.com/m-bain/whisperX
- Whisper — MIT: https://github.com/openai/whisper
- Silero VAD — MIT: https://github.com/snakers4/silero-vad
- PySceneDetect — BSD-3: https://github.com/Breakthrough/PySceneDetect
- auto-editor — Unlicense (CLI فعلی Nim؛ LICENSE را در commit پین‌شده دوباره چک کن):
  https://github.com/WyattBlue/auto-editor
- HyperFrames — Apache-2.0: https://github.com/heygen-com/hyperframes
- Remotion — Remotion License، source-available: https://github.com/remotion-dev/remotion
- Craft Anything — MIT OR Apache-2.0، early alpha، یک target در یک زمان:
  https://github.com/storytold/craft-anything
- REA — MIT، MCP برای Ghidra/IDA، بدون decompiler خودش: https://github.com/morluto/rea

---
*Ali Studio — Master Prompt v3 — 2026-12-02. این سند جایگزین v2 می‌شود.
Pilot Craft Anything + REA هنوز در حال اجراست؛ نتیجه‌اش که رسید، این سند به‌روز می‌شود.*
