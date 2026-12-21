use crate::model::*;
use crate::i18n::{tr, tr_fmt};
use crate::theme::{pal, RADIUS, RADIUS_SM};
use crate::persian::fa_display;
use crate::worker::{self, Command, WorkerEvent};
use ali_studio::{Project, TimelineItem, TrackKind};
use egui::{Align, Color32, CornerRadius, Layout, RichText, Sense, Stroke, Vec2};
use std::sync::mpsc::{channel, Receiver, Sender};

/// In-progress timeline drag (timeline-ux): preview only until
/// release commits through core timeline_edit ops.
#[derive(Clone)]
struct DragState {
    track: usize,
    item: usize,
    /// 0 = move body, -1 = trim head edge, 1 = trim tail edge.
    zone: i8,
    start_frame: i64,
    clip_start: i64,
    clip_dur: i64,
    current_frame: i64,
    snapped: Option<i64>,
    /// Cross-track drag destination lane (zone 0, normal mode).
    target_track: usize,
    /// Trim mode snapshot at drag start: 0 normal, 1 roll, 2 slip.
    mode: u8,
}

/// Perf/cache round: one background job row in the Jobs tab.
struct JobRow {
    id: u64,
    label: String,
    state: worker::JobState,
    percent: Option<f32>,
    note: String,
}

pub struct AliStudioApp {
    project: Project,
    media: Vec<MediaItem>,
    stages: Vec<PipelineStage>,
    playhead_frame: i64,
    playing: bool,
    selected_media: Option<usize>,
    selected_stage: Option<usize>,
    export_preset: String,
    log: Vec<String>,
    arabic_font: bool,
    /// Caller media the buttons act on (real paths, never demo names).
    source_path: String,
    srt_path: String,
    output_path: String,
    work_dir: String,
    busy: bool,
    cancel: ali_studio::CancelFlag,
    preview: Option<egui::TextureHandle>,
    preview_seq: u64,
    preview_frame_requested: i64,
    selected_clip: Option<(usize, usize)>,
    // Timeline-UX state.
    multi_selected: std::collections::BTreeSet<(usize, usize)>,
    /// px/sec; None = fit whole timeline to lane width.
    tl_zoom: Option<f32>,
    tl_scroll_frame: f64,
    tl_ripple: bool,
    tl_drag: Option<DragState>,
    /// Trim mode: 0 normal, 1 roll, 2 slip (mixer/keyframe round).
    tl_trim_mode: u8,
    /// Lane rects from last frame, for cross-track hover.
    tl_lane_rects: Vec<egui::Rect>,
    /// Pre-gesture project snapshot for slider edits (mixer /
    /// keyframe values): pushed to undo once on gesture end.
    pending_undo: Option<Project>,
    /// Keyframe editor parameter kind.
    kf_param: &'static str,
    kf_selected: Option<usize>,
    seq_stack: Vec<ali_studio::timeline_edit::SequenceSession>,
    seq_saved: Vec<(i64, Option<(usize, usize)>)>,
    /// Right inspector tab: 0 pipeline, 1 shapes, 2 queue
    /// (titles-batch decorate + batch queue).
    right_tab: u8,
    title_text: String,
    watermark_path: String,
    subtitle_style: String,
    stabilize: bool,
    batch_queue_path: String,
    batch_jobs: Vec<(String, String, String)>,
    shape_query: String,
    shape_filter: u8, // 0 all, 1 real, 2 plan
    selected_shape: Option<&'static str>,
    shape_spec: String,
    shape_execute_real: bool,
    shape_error: Option<String>,
    undo: UndoStack,
    project_path: String,
    // Media round state.
    use_proxy: bool,
    waveforms: std::collections::HashMap<String, ali_studio::media::Waveform>,
    thumbs: std::collections::HashMap<String, egui::TextureHandle>,
    marker_text: String,
    recovery_prompt: Option<String>,
    // Color/audio round state.
    lut_path: String,
    lut_intensity: f32,
    music_path: String,
    other_cam_path: String,
    loudness_preset: String,
    scope_textures: Vec<(String, egui::TextureHandle)>,
    scope_stats: String,
    sync_note: String,
    beats_note: String,
    // Templates/perf round state.
    template_dir: String,
    selected_template: String,
    template_name: String,
    presets_path: String,
    preset_name: String,
    batch_workers: usize,
    encoder_pref: String,
    encoder_note: String,
    seeded: bool,
    // Release-readiness: doctor tab + error toasts.
    doctor_lines: Vec<String>,
    // Plugin/MCP round state: user plugins + review comments.
    plugins: Vec<ali_studio::plugins::PluginManifest>,
    plugin_errors: Vec<(String, String)>,
    plugins_loaded: bool,
    selected_plugin: Option<String>,
    plugin_values: std::collections::HashMap<String, String>,
    /// (plugin name, resolved argv) the owner has seen and is
    /// about to confirm; any arg edit disarms via argv mismatch.
    plugin_armed: Option<(String, Vec<String>)>,
    comments: Vec<ali_studio::review::ReviewComment>,
    comment_author: String,
    comment_text: String,
    reply_text: String,
    selected_comment: Option<String>,
    // i18n/theme round state.
    settings: ali_studio::settings::Settings,
    settings_existed: bool,
    applied_settings: Option<ali_studio::settings::Settings>,
    /// "fa" | "en" (Copy, for tr() without borrow conflicts).
    lang: &'static str,
    toasts: Vec<(String, bool, std::time::Instant)>,
    // Consolidation round: category nav + search + palette.
    nav_query: String,
    palette_open: bool,
    palette_query: String,
    palette_index: usize,
    // Perf/cache round: background jobs + cache stats line.
    // Interchange round state.
    ix_format: String,
    ix_path: String,
    ix_sub_in: String,
    ix_sub_out: String,
    jobs: Vec<JobRow>,
    next_job_id: u64,
    cache_note: String,
    // Capture round state.
    cap_kind: String,
    cap_device: String,
    cap_audio_device: String,
    cap_duration_s: String,
    cap_countdown_s: u32,
    cap_fps: u32,
    cap_output: String,
    cap_armed: Option<Vec<String>>,
    cap_devices: Vec<String>,
    cap_live_preview: bool,
    cap_last_preview: Option<std::time::Instant>,
    cap_countdown_until: Option<std::time::Instant>,
    cap_pending: Option<ali_studio::capture::CaptureRequest>,
    // Smart-local round state.
    smart_action: String,
    smart_output: String,
    smart_mode: String,
    smart_count: u32,
    smart_cols: u32,
    smart_target_s: String,
    smart_segment_s: String,
    smart_min_chapter_s: String,
    smart_words_path: String,
    smart_max_gap_ms: String,
    smart_lines: Vec<String>,
    // 3D round state.
    d3_action: String,
    d3_model_path: String,
    d3_text: String,
    d3_output: String,
    d3_width: u32,
    d3_height: u32,
    d3_fps: u32,
    d3_duration_s: String,
    d3_depth: f32,
    d3_shading: String,
    d3_orbit: bool,
    d3_azimuth: f32,
    d3_elevation: f32,
    d3_spin: f32,
    d3_color: String,
    d3_background: String,
    d3_wireframe: bool,
    d3_shadow: bool,
    d3_lines: Vec<String>,
    // Particles/VFX round state.
    vfx_action: String,
    vfx_preset: String,
    vfx_source: String,
    vfx_use_source: bool,
    vfx_transparent: bool,
    vfx_output: String,
    vfx_width: u32,
    vfx_height: u32,
    vfx_fps: u32,
    vfx_duration_s: String,
    vfx_intensity: f32,
    vfx_count: u32,
    vfx_seed: String,
    vfx_gravity: String,
    vfx_wind_x: f32,
    vfx_wind_y: f32,
    vfx_color: String,
    vfx_background: String,
    vfx_lines: Vec<String>,
    // Audio-synth round state.
    audio_action: String,
    audio_mood: String,
    audio_preset: String,
    audio_source: String,
    audio_output: String,
    audio_bpm: String,
    audio_key: String,
    audio_duration_s: String,
    audio_seed: String,
    audio_intensity: f32,
    audio_semitones: f32,
    audio_bars: u32,
    audio_beats: u32,
    audio_count_in: u32,
    audio_count_in_only: bool,
    audio_lines: Vec<String>,
    // Photo round state.
    photo_action: String,
    photo_paths: String,
    photo_before: String,
    photo_after: String,
    photo_source: String,
    photo_depth: String,
    photo_music: String,
    photo_output: String,
    photo_duration_s: String,
    photo_transition_ms: String,
    photo_motion: String,
    photo_ken_burns: bool,
    photo_zoom: f32,
    photo_cols: u32,
    photo_rows: u32,
    photo_gap: u32,
    photo_sweep: String,
    photo_beats: u32,
    photo_strength: f32,
    photo_apply_exif: bool,
    photo_lines: Vec<String>,
    // Social round state.
    social_action: String,
    social_platform: String,
    social_style: String,
    social_srt: String,
    social_text: String,
    social_template: String,
    social_output: String,
    social_duration_s: String,
    social_color: String,
    social_bar_height: u32,
    social_variants: u32,
    social_transcript: String,
    social_language: String,
    social_overlay: bool,
    social_lines: Vec<String>,
    qc_action: String,
    qc_preset: String,
    qc_srt: String,
    qc_platform: String,
    qc_language: String,
    qc_output: String,
    qc_fix_trim: bool,
    qc_fix_loudness: bool,
    qc_lines: Vec<String>,
    archive_action: String,
    archive_project: String,
    archive_pack: String,
    archive_output: String,
    archive_other: String,
    archive_name: String,
    archive_handles_ms: u64,
    archive_allow_missing: bool,
    archive_overwrite: bool,
    archive_lines: Vec<String>,
    // Multi-round A: drawing / frame animation.
    draw_project: ali_studio::draw_anim::DrawProject,
    draw_current: usize,
    draw_tool: String,
    draw_color: egui::Color32,
    draw_width: f32,
    draw_filled: bool,
    draw_onion: bool,
    draw_stroke: Option<ali_studio::draw_anim::DrawElement>,
    draw_playing: bool,
    draw_play_started: Option<std::time::Instant>,
    draw_undo: Vec<ali_studio::draw_anim::DrawProject>,
    draw_redo: Vec<ali_studio::draw_anim::DrawProject>,
    draw_output: String,
    draw_audio: String,
    draw_shape: String,
    draw_lines: Vec<String>,
    // Multi-round B: node graph editor (tab 23 + centre canvas).
    node_graph: ali_studio::node_graph::NodeGraph,
    node_selected: Option<String>,
    node_params: String,
    node_params_error: Option<String>,
    node_effect_kind: String,
    node_wire_from: Option<String>,
    node_drag: Option<(String, Vec2)>,
    node_pan: Vec2,
    node_zoom: f32,
    node_next_id: u64,
    node_lines: Vec<String>,
    node_status: std::collections::BTreeMap<String, String>,
    // Multi-round C: script editor (tab 24).
    script_source: String,
    script_lines: Vec<String>,
    // Multi-round-2 D: colour grading (tab 25).
    grade_action: String,
    grade_output: String,
    grade_reference: String,
    grade_lift: [f32; 3],
    grade_gamma: [f32; 3],
    grade_gain: [f32; 3],
    grade_saturation: f32,
    grade_curve_mid: f32,
    grade_hsl_center: f32,
    grade_hsl_width: f32,
    grade_hsl_shift: f32,
    grade_hsl_sat: f32,
    grade_lines: Vec<String>,
    // Multi-round-2 E: audio restoration (tab 26).
    restore_action: String,
    restore_output: String,
    restore_preset: String,
    restore_hum_hz: String,
    restore_nr: f32,
    restore_steps: String,
    restore_lines: Vec<String>,
    // Multi-round-2 F: 360 video (tab 27).
    v360_action: String,
    v360_output: String,
    v360_input: String,
    v360_yaw: f32,
    v360_pitch: f32,
    v360_roll: f32,
    v360_h_fov: f32,
    v360_tunnel: bool,
    v360_keyframes: String,
    v360_roll_track: String,
    v360_lines: Vec<String>,
    // Multi-round-3 G: point tracker (tab 28).
    trk_action: String,
    trk_output: String,
    trk_x: f32,
    trk_y: f32,
    trk_patch: f32,
    trk_radius: f32,
    trk_min_conf: f32,
    trk_overlay: String,
    trk_text: String,
    trk_marker: bool,
    trk_smooth: f32,
    trk_zoom: f32,
    trk_lines: Vec<String>,
    // Multi-round-3 H: object removal (tab 29).
    rm_action: String,
    rm_output: String,
    rm_mask_kind: String,
    rm_x: f32,
    rm_y: f32,
    rm_w: f32,
    rm_h: f32,
    rm_mask_path: String,
    rm_method: String,
    rm_feather: f32,
    rm_follow: bool,
    rm_lines: Vec<String>,
    // Multi-round-3 I: green-screen studio (tab 30).
    gs_action: String,
    gs_output: String,
    gs_plate: String,
    gs_key_color: String,
    gs_similarity: f32,
    gs_blend: f32,
    gs_despill: f32,
    gs_choke: f32,
    gs_feather: f32,
    gs_light_wrap: f32,
    gs_blur_sigma: f32,
    gs_lines: Vec<String>,
    // Multi-round-4 J: HDR (tab 31).
    hdr_action: String,
    hdr_output: String,
    hdr_algorithm: String,
    hdr_peak: f32,
    hdr_desat: f32,
    hdr_transfer: String,
    hdr_expansion: f32,
    hdr_force: bool,
    hdr_lines: Vec<String>,
    // Multi-round-4 K: retime (tab 32).
    rt_action: String,
    rt_output: String,
    rt_speed: f32,
    rt_target_fps: f32,
    rt_mode: String,
    rt_blend_frames: f32,
    rt_interval: f32,
    rt_stabilise: String,
    rt_zoom: f32,
    rt_audio: String,
    rt_lines: Vec<String>,
    // Multi-round-4 L: scale (tab 33). Env seeds use
    // ALI_STUDIO_UPSCALE_* (ALI_STUDIO_SCALE is UI scale).
    sc_action: String,
    sc_output: String,
    sc_width: f32,
    sc_height: f32,
    sc_factor: f32,
    sc_algorithm: String,
    sc_sharpen: f32,
    sc_denoise: String,
    sc_pad_color: String,
    sc_blur_sigma: f32,
    sc_darken: f32,
    sc_lines: Vec<String>,
    // Multi-round-5 M: podcast (tab 34).
    pod_action: String,
    pod_output: String,
    pod_track2: String,
    pod_cover: String,
    pod_title: String,
    pod_subtitle: String,
    pod_style: String,
    pod_align: bool,
    pod_auto_chapters: bool,
    pod_lines: Vec<String>,
    // Multi-round-5 N: tutorial (tab 35).
    tut_action: String,
    tut_output: String,
    tut_spec: String,
    tut_color: String,
    tut_lines: Vec<String>,
    // Multi-round-5 O: dataviz (tab 36).
    dv_action: String,
    dv_output: String,
    dv_csv: String,
    dv_title: String,
    dv_transparent: bool,
    dv_fa_digits: bool,
    dv_lines: Vec<String>,
    // Multi-round-6 P: map route (tab 37).
    mp_action: String,
    mp_output: String,
    mp_file: String,
    mp_title: String,
    mp_style: String,
    mp_follow: bool,
    mp_lines: Vec<String>,
    // Multi-round-6 Q: lyric video (tab 38).
    lyr_action: String,
    lyr_output: String,
    lyr_file: String,
    lyr_title: String,
    lyr_style: String,
    lyr_lines: Vec<String>,
    // Multi-round-6 R: sports (tab 39).
    sp_action: String,
    sp_output: String,
    sp_spec: String,
    sp_home: String,
    sp_away: String,
    sp_lines: Vec<String>,
    // Multi-round-7 S: whiteboard (tab 40).
    wb_action: String, wb_output: String, wb_spec: String,
    wb_title: String, wb_board: String, wb_hand: bool, wb_keep: bool,
    wb_lines: Vec<String>,
    // Multi-round-7 T: meme (tab 41).
    meme_action: String, meme_output: String, meme_second: String,
    meme_top: String, meme_bottom: String, meme_style: String,
    meme_lines: Vec<String>,
    // Multi-round-7 U: tour (tab 42).
    tour_action: String, tour_output: String, tour_spec: String,
    tour_title: String, tour_price: String, tour_style: String,
    tour_lines: Vec<String>,
    // Multi-round-8 V: event (tab 43).
    ev_action: String, ev_output: String, ev_spec: String,
    ev_title: String, ev_date: String, ev_venue: String, ev_style: String,
    ev_lines: Vec<String>,
    // Multi-round-8 W: news (tab 44).
    news_action: String, news_output: String, news_spec: String,
    news_headline: String, news_location: String, news_style: String,
    news_lines: Vec<String>,
    // Multi-round-8 X: education (tab 45).
    edu_action: String, edu_output: String, edu_spec: String,
    edu_title: String, edu_subject: String, edu_style: String,
    edu_lines: Vec<String>,
    // Multi-round-9 Y: gaming (tab 46).
    game_action: String, game_output: String, game_spec: String,
    game_player: String, game_game: String, game_facecam: String,
    game_music: String, game_beat: bool, game_style: String,
    game_lines: Vec<String>,
    // Multi-round-9 Z: cooking (tab 47).
    cook_action: String, cook_output: String, cook_spec: String,
    cook_title: String, cook_style: String, cook_lines: Vec<String>,
    // Multi-round-9 AA: fitness (tab 48).
    fit_action: String, fit_output: String, fit_spec: String,
    fit_title: String, fit_music: String, fit_style: String,
    fit_lines: Vec<String>,
    // Multi-round-10 AB: subtitle editor (tab 50).
    sub_input: String, sub_output: String, sub_media: String,
    sub_cues: Vec<ali_studio::interchange::SubCue>,
    sub_selected: usize, sub_shift: String, sub_dict: String,
    sub_lang: String, sub_lines: Vec<String>,
    // Multi-round-10 AC: colour match (tab 51).
    cm_action: String, cm_source: String, cm_reference: String,
    cm_output: String, cm_strength: f64, cm_skin: f64,
    cm_kelvin: f64, cm_lines: Vec<String>,
    // Multi-round-10 AD: export farm (tab 52).
    farm_source: String, farm_outdir: String, farm_title: String,
    farm_srt: String, farm_burn: bool, farm_fit: String,
    farm_platforms: Vec<(String, bool)>, farm_lines: Vec<String>,
    // Multi-round-11 AE/AF/AG: privacy / visualizer / intro-outro.
    priv_action: String, priv_source: String, priv_output: String,
    priv_spec: String, priv_labels: bool, priv_lines: Vec<String>,
    viz_action: String, viz_style: String, viz_source: String,
    viz_title: String, viz_artist: String, viz_output: String,
    viz_spec: String, viz_lines: Vec<String>,
    intro_action: String, intro_style: String, intro_theme: String,
    intro_channel: String, intro_tagline: String, intro_logo: String,
    intro_music: String, intro_output: String, intro_spec: String,
    intro_lines: Vec<String>,
    // Multi-round-12 AH/AI/AJ: stopmotion / timelapse / docscan.
    sm_action: String, sm_source: String, sm_output: String,
    sm_spec: String, sm_lines: Vec<String>,
    tl_action: String, tl_source: String, tl_output: String,
    tl_spec: String, tl_lines: Vec<String>,
    doc_action: String, doc_source: String, doc_output: String,
    doc_spec: String, doc_lines: Vec<String>,
    // Multi-round-13 AK/AL/AM: music-video / interview / travel-vlog.
    mv_action: String, mv_source: String, mv_audio: String,
    mv_title: String, mv_artist: String, mv_style: String,
    mv_output: String, mv_spec: String, mv_lines: Vec<String>,
    iv_action: String, iv_source: String, iv_second: String,
    iv_host: String, iv_guest: String, iv_topic: String,
    iv_style: String, iv_output: String, iv_spec: String,
    iv_lines: Vec<String>,
    tv_action: String, tv_source: String, tv_audio: String,
    tv_title: String, tv_destination: String, tv_style: String,
    tv_output: String, tv_spec: String, tv_lines: Vec<String>,
    // Multi-round-14 AN/AO/AP: animation studio / comic / audiobook.
    anim_action: String, anim_audio: String, anim_title: String,
    anim_style: String, anim_output: String, anim_spec: String,
    anim_lines: Vec<String>,
    comic_action: String, comic_audio: String, comic_title: String,
    comic_reading: String, comic_style: String, comic_output: String,
    comic_spec: String, comic_lines: Vec<String>,
    book_action: String, book_source: String, book_cover: String,
    book_title: String, book_author: String, book_narrator: String,
    book_style: String, book_output: String, book_spec: String,
    book_lines: Vec<String>,
    // Multi-round-15 AQ/AR/AS: live stream / repair / library.
    live_action: String, live_title: String, live_host: String,
    live_output: String, live_spec: String, live_lines: Vec<String>,
    repair_action: String, repair_source: String,
    repair_output: String, repair_spec: String, repair_lines: Vec<String>,
    lib_action: String, lib_dir: String, lib_output: String,
    lib_spec: String, lib_lines: Vec<String>,
    // Multi-round-16 AT/AU/AV: presentation / kids story / ad.
    pres_action: String, pres_speaker: String, pres_output: String,
    pres_spec: String, pres_lines: Vec<String>,
    kids_action: String, kids_narration: String, kids_output: String,
    kids_spec: String, kids_lines: Vec<String>,
    ad_action: String, ad_product_name: String, ad_price: String,
    ad_cta: String, ad_output: String, ad_spec: String, ad_lines: Vec<String>,
    // Multi-round-17 AW/AX/AY: documentary / music practice / language.
    docu_action: String, docu_narration: String, docu_output: String,
    docu_spec: String, docu_lines: Vec<String>,
    mprac_action: String, mprac_audio: String, mprac_output: String,
    mprac_spec: String, mprac_lines: Vec<String>,
    lang_action: String, lang_source: String, lang_output: String,
    lang_spec: String, lang_lines: Vec<String>,
    // Multi-round-18 AZ/BA/BB: shop-live / sermon / security-cam.
    shop_action: String, shop_source: String, shop_output: String,
    shop_spec: String, shop_lines: Vec<String>,
    sermon_action: String, sermon_source: String, sermon_output: String,
    sermon_spec: String, sermon_lines: Vec<String>,
    seccam_action: String, seccam_source: String, seccam_output: String,
    seccam_spec: String, seccam_lines: Vec<String>,
    // Multi-round-19 BC/BD/BE: karaoke-party / weather-cards / family-archive.
    kparty_action: String, kparty_source: String, kparty_output: String,
    kparty_spec: String, kparty_lines: Vec<String>,
    wcards_action: String, wcards_output: String,
    wcards_spec: String, wcards_lines: Vec<String>,
    famarch_action: String, famarch_source: String, famarch_output: String,
    famarch_spec: String, famarch_lines: Vec<String>,
    // Multi-round-20 BF/BG/BH: code-tutorial / finance / health.
    codetut_action: String, codetut_output: String,
    codetut_spec: String, codetut_lines: Vec<String>,
    fin_action: String, fin_output: String,
    fin_spec: String, fin_lines: Vec<String>,
    health_action: String, health_output: String,
    health_spec: String, health_lines: Vec<String>,
    // Multi-round-21 BI/BJ/BK: virtual-bg / product-spin / event-promo.
    vbg_action: String, vbg_output: String,
    vbg_spec: String, vbg_lines: Vec<String>,
    pspin_action: String, pspin_output: String,
    pspin_spec: String, pspin_lines: Vec<String>,
    epromo_action: String, epromo_output: String,
    epromo_spec: String, epromo_lines: Vec<String>,
    tx: Sender<WorkerEvent>,
    rx: Receiver<WorkerEvent>,
}

impl AliStudioApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        // i18n/theme: settings file is the global default;
        // env overrides exist for screenshots/CI and are logged.
        let settings_path = ali_studio::settings::settings_path();
        let (mut settings, settings_existed, mut boot_log) =
            match ali_studio::settings::load_settings(&settings_path) {
                Ok((s, existed)) => (s, existed, Vec::new()),
                Err(e) => (
                    ali_studio::settings::Settings::default(),
                    false,
                    vec![format!(
                        "[input] settings refused ({e}); defaults used, file untouched: {}",
                        settings_path.display()
                    )],
                ),
            };
        for (env, key) in [
            ("ALI_STUDIO_LANG", "language"),
            ("ALI_STUDIO_THEME", "theme"),
            ("ALI_STUDIO_ACCENT", "accent"),
            ("ALI_STUDIO_SCALE", "ui_scale"),
            ("ALI_STUDIO_HIGH_CONTRAST", "high_contrast"),
            ("ALI_STUDIO_RTL", "rtl_panels"),
        ] {
            if let Ok(v) = std::env::var(env) {
                match settings.set_field(key, &v) {
                    Ok(()) => boot_log.push(format!("settings env override {env}={v}")),
                    Err(e) => boot_log.push(format!("[input] {env}={v} refused: {e}")),
                }
            }
        }
        let lang: &'static str = if settings.language == "en" { "en" } else { "fa" };
        crate::theme::apply(
            &cc.egui_ctx,
            crate::theme::palette(&settings.theme, &settings.accent, settings.high_contrast),
            settings.ui_scale,
        );
        std::env::set_var("ALI_STUDIO_ENCODER", &settings.encoder);
        let arabic_font = crate::theme::install_fonts(&cc.egui_ctx);
        let (mut project, mut media, stages) = demo_project();
        if lang == "en" {
            // Demo names are data; localize the demo only.
            project.name = crate::i18n::raw("en", "dyn.demo_project_name")
                .unwrap_or("Demo Reel").to_string();
            for (track, key) in project.timeline.tracks.iter_mut().zip(
                ["dyn.demo_track_v1", "dyn.demo_track_a1", "dyn.demo_track_a2", "dyn.demo_track_adj"]) {
                if let Some(name) = crate::i18n::raw("en", key) {
                    track.name = name.to_string();
                }
            }
            for m in &mut media {
                if m.kind == "caption" {
                    if let Some(d) = crate::i18n::raw("en", "dyn.demo_media_detail_caption") {
                        m.detail = d.to_string();
                    }
                }
            }
        }
        let (tx, rx) = channel();
        // Autosave restore prompt: a recovery file from a previous
        // session is offered, never silently loaded or deleted.
        let recovery_prompt = std::env::var("ALI_STUDIO_RECOVERY").ok()
            .filter(|p| std::path::Path::new(p).exists())
            .or_else(|| {
                let p = "ali-studio-pipeline-work/ali-studio-recovery.aliproject";
                std::path::Path::new(p).exists().then(|| p.to_string())
            });
        let mut app = Self {
            project,
            media,
            stages,
            playhead_frame: 90,
            playing: false,
            selected_media: Some(1),
            selected_stage: Some(3),
            export_preset: "reels".into(),
            log: {
                let mut log = vec![
                    "Ali Studio UI — native Rust (egui/eframe) on core ali-studio crate".into(),
                    "demo timeline loaded; buttons run real engine/pipeline on the source path below".into(),
                ];
                log.append(&mut boot_log);
                log
            },
            arabic_font,
            source_path: std::env::var("ALI_STUDIO_SOURCE").unwrap_or_default(),
            srt_path: String::new(),
            output_path: "ali-studio-out.mp4".into(),
            work_dir: "ali-studio-pipeline-work".into(),
            busy: false,
            cancel: ali_studio::new_cancel_flag(),
            preview: None,
            preview_seq: 0,
            preview_frame_requested: -1,
            selected_clip: Some((0, 0)),
            multi_selected: std::env::var("ALI_STUDIO_SELECT").ok()
                .map(|v| v.split(',').filter_map(|pair| {
                    let (t, i) = pair.split_once(':')?;
                    Some((t.trim().parse().ok()?, i.trim().parse().ok()?))
                }).collect())
                .unwrap_or_else(|| [(0, 0)].into_iter().collect()),
            tl_zoom: std::env::var("ALI_STUDIO_ZOOM").ok()
                .and_then(|v| v.parse::<f32>().ok()).map(|z| z.clamp(1.0, 600.0)),
            tl_scroll_frame: std::env::var("ALI_STUDIO_SCROLL").ok()
                .and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0),
            tl_ripple: std::env::var("ALI_STUDIO_RIPPLE").map(|v| v != "0").unwrap_or(true),
            tl_drag: None,
            tl_trim_mode: match std::env::var("ALI_STUDIO_TRIM_MODE").as_deref() {
                Ok("roll") => 1,
                Ok("slip") => 2,
                _ => 0,
            },
            tl_lane_rects: Vec::new(),
            pending_undo: None,
            kf_param: "brightness_keyframes",
            kf_selected: None,
            seq_stack: Vec::new(),
            seq_saved: Vec::new(),
            right_tab: match std::env::var("ALI_STUDIO_TAB").as_deref() {
                Ok("shapes") => 1,
                Ok("queue") => 2,
                Ok("color") => 3,
                Ok("templates") => 4,
                Ok("doctor") => 5,
                Ok("settings") => 6,
                Ok("plugins") => 7,
                Ok("review") => 8,
                Ok("mixer") => 9,
                Ok("keyframes") => 10,
                Ok("jobs") => 11,
                Ok("interchange") => 12,
                Ok("record") => 13,
                Ok("smart") => 14,
                Ok("3d") => 15,
                Ok("vfx") => 16,
                Ok("audio") => 17,
                Ok("photo") => 18,
                Ok("social") => 19,
                Ok("qc") => 20,
                Ok("archive") => 21,
                Ok("draw") => 22,
                Ok("nodes") => 23,
                Ok("script") => 24,
                Ok("grade") => 25,
                Ok("restore") => 26,
                Ok("360") | Ok("video360") => 27,
                Ok("tracker") => 28,
                Ok("remove") | Ok("object-remove") => 29,
                Ok("greenscreen") | Ok("green-screen") => 30,
                Ok("hdr") => 31,
                Ok("retime") => 32,
                Ok("scale") | Ok("upscale") => 33,
                Ok("podcast") => 34,
                Ok("tutorial") => 35,
                Ok("dataviz") | Ok("chart") => 36,
                Ok("map") | Ok("map-route") => 37,
                Ok("lyrics") | Ok("lyric-video") => 38,
                Ok("sports") | Ok("sport") => 39,
                Ok("whiteboard") | Ok("wb") => 40,
                Ok("meme") => 41,
                Ok("tour") | Ok("virtual-tour") => 42,
                Ok("event") | Ok("wedding") => 43,
                Ok("news") => 44,
                Ok("education") | Ok("edu") => 45,
                Ok("gaming") | Ok("game") => 46,
                Ok("cooking") | Ok("cook") => 47,
                Ok("fitness") | Ok("fit") => 48,
                Ok("subtitles") | Ok("subtitle") | Ok("subs") => 50,
                Ok("color-match") | Ok("colormatch") => 51,
                Ok("export-farm") | Ok("farm") => 52,
                Ok("privacy") => 53,
                Ok("visualizer") | Ok("viz") | Ok("spectrum") => 54,
                Ok("intro-outro") | Ok("intro") | Ok("outro") => 55,
                Ok("stopmotion") | Ok("stop-motion") => 56,
                Ok("timelapse") | Ok("time-lapse") => 57,
                Ok("docscan") | Ok("doc-scan") | Ok("scan") => 58,
                Ok("music-video") | Ok("musicvideo") | Ok("mv") => 59,
                Ok("interview") | Ok("qa") => 60,
                Ok("travel-vlog") | Ok("travel") | Ok("vlog") => 61,
                Ok("animation-studio") | Ok("anim-studio") | Ok("anim") => 62,
                Ok("comic") | Ok("manga") => 63,
                Ok("audiobook") | Ok("book") | Ok("m4b") => 64,
                Ok("live-stream") | Ok("livestream") | Ok("live") | Ok("stream") => 65,
                Ok("repair") | Ok("fix") => 66,
                Ok("library") | Ok("organize") => 67,
                Ok("presentation") | Ok("slides") | Ok("deck") => 68,
                Ok("kids-story") | Ok("kids") | Ok("story") => 69,
                Ok("ad-product") | Ok("ad") | Ok("advert") => 70,
                Ok("documentary") | Ok("docu") | Ok("film") => 71,
                Ok("music-practice") | Ok("practice") | Ok("mprac") => 72,
                Ok("language") | Ok("lang") | Ok("learn") => 73,
                Ok("shop-live") | Ok("shop") | Ok("commerce") => 74,
                Ok("sermon") | Ok("lecture") => 75,
                Ok("security-cam") | Ok("security") | Ok("cctv") => 76,
                Ok("karaoke-party") | Ok("karaoke") | Ok("party") => 77,
                Ok("weather-cards") | Ok("weather") | Ok("forecast") => 78,
                Ok("family-archive") | Ok("family") => 79,
                Ok("code-tutorial") | Ok("code") | Ok("coding") => 80,
                Ok("finance") | Ok("stocks") | Ok("portfolio") => 81,
                Ok("health") | Ok("meditation") | Ok("breathing") => 82,
                Ok("virtual-bg") | Ok("vbg") | Ok("virtual-background") => 83,
                Ok("product-spin") | Ok("spin") | Ok("unboxing") => 84,
                Ok("event-promo") | Ok("promo") | Ok("countdown") => 85,
                Ok("home") | Ok("dashboard") => crate::nav::HOME_TAB,
                _ => 0,
            },
            title_text: String::new(),
            watermark_path: String::new(),
            subtitle_style: "outline".into(),
            stabilize: false,
            batch_queue_path: "ali-studio-batch-queue.json".into(),
            batch_jobs: Vec::new(),
            shape_query: String::new(),
            shape_filter: 0,
            selected_shape: std::env::var("ALI_STUDIO_SHAPE")
                .ok()
                .and_then(|name| {
                    ali_studio::rust_form::catalog::shape_info(&name)
                        .map(|s| s.name)
                }),
            shape_spec: "{}".into(),
            shape_execute_real: false,
            shape_error: None,
            undo: UndoStack::default(),
            project_path: String::new(),
            use_proxy: false,
            waveforms: std::collections::HashMap::new(),
            thumbs: std::collections::HashMap::new(),
            marker_text: String::new(),
            recovery_prompt,
            lut_path: std::env::var("ALI_STUDIO_LUT").unwrap_or_default(),
            lut_intensity: 1.0,
            music_path: String::new(),
            other_cam_path: String::new(),
            loudness_preset: settings.loudness_preset.clone(),
            scope_textures: Vec::new(),
            scope_stats: String::new(),
            sync_note: String::new(),
            beats_note: String::new(),
            template_dir: std::env::var("ALI_STUDIO_TEMPLATE_DIR")
                .unwrap_or_else(|_| "ali-studio-templates".into()),
            selected_template: std::env::var("ALI_STUDIO_TEMPLATE")
                .unwrap_or_else(|_| "reels-hook".into()),
            template_name: String::new(),
            presets_path: "ali-studio-presets.json".into(),
            preset_name: String::new(),
            batch_workers: 2,
            encoder_pref: settings.encoder.clone(),
            encoder_note: String::new(),
            seeded: false,
            doctor_lines: Vec::new(),
            plugins: Vec::new(),
            plugin_errors: Vec::new(),
            plugins_loaded: false,
            selected_plugin: None,
            plugin_values: std::collections::HashMap::new(),
            plugin_armed: None,
            comments: if std::env::var("ALI_STUDIO_COMMENTS").is_ok() {
                // Screenshot seed: labelled demo comments.
                vec![
                    ali_studio::review::ReviewComment {
                        id: "c1".into(), frame: 90, end_frame: Some(150),
                        author: "Demo reviewer".into(),
                        text: "Logo pops in late — move 10 frames earlier".into(),
                        status: "open".into(), at: String::new(),
                        replies: vec![ali_studio::review::ReviewReply {
                            author: "Demo editor".into(),
                            text: "Fixed in v2".into(), at: String::new(),
                        }],
                    },
                    ali_studio::review::ReviewComment {
                        id: "c2".into(), frame: 240, end_frame: None,
                        author: "Demo reviewer".into(),
                        text: "Caption contrast is good here".into(),
                        status: "resolved".into(), at: String::new(),
                        replies: Vec::new(),
                    },
                ]
            } else {
                Vec::new()
            },
            comment_author: String::new(),
            comment_text: String::new(),
            reply_text: String::new(),
            selected_comment: None,
            settings,
            settings_existed,
            applied_settings: None,
            lang,
            toasts: Vec::new(),
            nav_query: std::env::var("ALI_STUDIO_NAV_QUERY").unwrap_or_default(),
            palette_open: std::env::var("ALI_STUDIO_PALETTE").is_ok(),
            palette_query: std::env::var("ALI_STUDIO_PALETTE_QUERY").unwrap_or_default(),
            palette_index: 0,
            ix_format: std::env::var("ALI_STUDIO_IX_FORMAT").unwrap_or_else(|_| "fcpxml".into()),
            ix_path: std::env::var("ALI_STUDIO_IX_PATH").unwrap_or_else(|_| "ali-studio-timeline.fcpxml".into()),
            ix_sub_in: std::env::var("ALI_STUDIO_IX_SUB_IN").unwrap_or_default(),
            ix_sub_out: std::env::var("ALI_STUDIO_IX_SUB_OUT").unwrap_or_default(),
            jobs: Vec::new(),
            next_job_id: 1,
            cache_note: String::new(),
            cap_kind: std::env::var("ALI_STUDIO_CAP_KIND").unwrap_or_else(|_| "screen".into()),
            cap_device: std::env::var("ALI_STUDIO_CAP_DEVICE").unwrap_or_default(),
            cap_audio_device: String::new(),
            cap_duration_s: "10".into(),
            cap_countdown_s: 3,
            cap_fps: 30,
            cap_output: "ali-studio-recording.mkv".into(),
            cap_armed: if std::env::var("ALI_STUDIO_CAP_ARMED").is_ok() {
                // Screenshot seed: show the consent state.
                let req = ali_studio::capture::CaptureRequest {
                    kind: "screen".into(),
                    device: std::env::var("ALI_STUDIO_CAP_DEVICE").ok(),
                    audio_device: None, width: Some(1280), height: Some(720),
                    fps: 30, duration_ms: 10_000,
                    output: "ali-studio-recording.mkv".into(), consent: false,
                };
                ali_studio::capture::capture_plan(&req).ok()
            } else { None },
            cap_devices: Vec::new(),
            cap_live_preview: false,
            cap_last_preview: None,
            cap_countdown_until: None,
            cap_pending: None,
            smart_action: std::env::var("ALI_STUDIO_SMART_ACTION")
                .unwrap_or_else(|_| "contact-sheet".into()),
            smart_output: std::env::var("ALI_STUDIO_SMART_OUTPUT")
                .unwrap_or_else(|_| match std::env::var("ALI_STUDIO_SMART_ACTION").as_deref() {
                    Ok("highlight") => "ali-studio-highlight.mp4".into(),
                    Ok("filler-remove") => "ali-studio-clean.mp4".into(),
                    _ => "ali-studio-contact-sheet.png".into(),
                }),
            smart_mode: "interval".into(),
            smart_count: 12,
            smart_cols: 4,
            smart_target_s: "30".into(),
            smart_segment_s: "5".into(),
            smart_min_chapter_s: "30".into(),
            smart_words_path: String::new(),
            smart_max_gap_ms: "1000".into(),
            smart_lines: Vec::new(),
            d3_action: std::env::var("ALI_STUDIO_3D_ACTION")
                .unwrap_or_else(|_| "cube".into()),
            d3_model_path: std::env::var("ALI_STUDIO_3D_MODEL").unwrap_or_default(),
            d3_text: std::env::var("ALI_STUDIO_3D_TEXT")
                .unwrap_or_else(|_| "Ali Studio".into()),
            d3_output: std::env::var("ALI_STUDIO_3D_OUTPUT")
                .unwrap_or_else(|_| "ali-studio-3d.mp4".into()),
            d3_width: 1280,
            d3_height: 720,
            d3_fps: 30,
            d3_duration_s: "3".into(),
            d3_depth: 0.35,
            d3_shading: "flat".into(),
            d3_orbit: true,
            d3_azimuth: -35.0,
            d3_elevation: 18.0,
            d3_spin: 0.0,
            d3_color: "#e07a2f".into(),
            d3_background: "#12141f".into(),
            d3_wireframe: false,
            d3_shadow: true,
            d3_lines: Vec::new(),
            vfx_action: std::env::var("ALI_STUDIO_VFX_ACTION")
                .unwrap_or_else(|_| "particles".into()),
            vfx_preset: std::env::var("ALI_STUDIO_VFX_PRESET")
                .unwrap_or_else(|_| "fire".into()),
            vfx_source: std::env::var("ALI_STUDIO_VFX_SOURCE").unwrap_or_default(),
            vfx_use_source: std::env::var("ALI_STUDIO_VFX_SOURCE").is_ok(),
            vfx_transparent: false,
            vfx_output: std::env::var("ALI_STUDIO_VFX_OUTPUT")
                .unwrap_or_else(|_| "ali-studio-vfx.mp4".into()),
            vfx_width: 1280,
            vfx_height: 720,
            vfx_fps: 30,
            vfx_duration_s: "3".into(),
            vfx_intensity: 1.0,
            vfx_count: 0,
            vfx_seed: "42".into(),
            vfx_gravity: String::new(),
            vfx_wind_x: 0.0,
            vfx_wind_y: 0.0,
            vfx_color: String::new(),
            vfx_background: "#0a0a12".into(),
            vfx_lines: Vec::new(),
            audio_action: std::env::var("ALI_STUDIO_AUDIO_ACTION")
                .unwrap_or_else(|_| "music".into()),
            audio_mood: std::env::var("ALI_STUDIO_AUDIO_MOOD")
                .unwrap_or_else(|_| "epic".into()),
            audio_preset: std::env::var("ALI_STUDIO_AUDIO_PRESET")
                .unwrap_or_else(|_| "whoosh".into()),
            audio_source: std::env::var("ALI_STUDIO_AUDIO_SOURCE").unwrap_or_default(),
            audio_output: std::env::var("ALI_STUDIO_AUDIO_OUTPUT")
                .unwrap_or_else(|_| "ali-studio-music.wav".into()),
            audio_bpm: String::new(),
            audio_key: String::new(),
            audio_duration_s: "15".into(),
            audio_seed: "42".into(),
            audio_intensity: 1.0,
            audio_semitones: 5.0,
            audio_bars: 0,
            audio_beats: 4,
            audio_count_in: 1,
            audio_count_in_only: false,
            audio_lines: Vec::new(),
            photo_action: std::env::var("ALI_STUDIO_PHOTO_ACTION")
                .unwrap_or_else(|_| "slideshow".into()),
            photo_paths: std::env::var("ALI_STUDIO_PHOTO_PATHS").unwrap_or_default(),
            photo_before: std::env::var("ALI_STUDIO_PHOTO_BEFORE").unwrap_or_default(),
            photo_after: std::env::var("ALI_STUDIO_PHOTO_AFTER").unwrap_or_default(),
            photo_source: std::env::var("ALI_STUDIO_PHOTO_SOURCE").unwrap_or_default(),
            photo_depth: std::env::var("ALI_STUDIO_PHOTO_DEPTH").unwrap_or_default(),
            photo_music: std::env::var("ALI_STUDIO_PHOTO_MUSIC").unwrap_or_default(),
            photo_output: std::env::var("ALI_STUDIO_PHOTO_OUTPUT")
                .unwrap_or_else(|_| "ali-studio-slideshow.mp4".into()),
            photo_duration_s: "3".into(),
            photo_transition_ms: "500".into(),
            photo_motion: "auto".into(),
            photo_ken_burns: true,
            photo_zoom: 1.15,
            photo_cols: 0,
            photo_rows: 0,
            photo_gap: 8,
            photo_sweep: "ping-pong".into(),
            photo_beats: 2,
            photo_strength: 24.0,
            photo_apply_exif: true,
            photo_lines: Vec::new(),
            social_action: std::env::var("ALI_STUDIO_SOCIAL_ACTION")
                .unwrap_or_else(|_| "captions".into()),
            social_platform: std::env::var("ALI_STUDIO_SOCIAL_PLATFORM")
                .unwrap_or_else(|_| "tiktok".into()),
            social_style: std::env::var("ALI_STUDIO_SOCIAL_STYLE")
                .unwrap_or_else(|_| "hormozi".into()),
            social_srt: std::env::var("ALI_STUDIO_SOCIAL_SRT").unwrap_or_default(),
            social_text: std::env::var("ALI_STUDIO_SOCIAL_TEXT")
                .unwrap_or_else(|_| "این ترفند تدوین را از دست نده".into()),
            social_template: "question".into(),
            social_output: std::env::var("ALI_STUDIO_SOCIAL_OUTPUT")
                .unwrap_or_else(|_| "ali-studio-social.mp4".into()),
            social_duration_s: "3".into(),
            social_color: "FFE600".into(),
            social_bar_height: 8,
            social_variants: 4,
            social_transcript: std::env::var("ALI_STUDIO_SOCIAL_TRANSCRIPT")
                .unwrap_or_default(),
            social_language: "auto".into(),
            social_overlay: std::env::var("ALI_STUDIO_SOCIAL_OVERLAY").is_ok(),
            social_lines: Vec::new(),
            qc_action: std::env::var("ALI_STUDIO_QC_ACTION")
                .unwrap_or_else(|_| "check".into()),
            qc_preset: std::env::var("ALI_STUDIO_QC_PRESET")
                .unwrap_or_else(|_| "youtube".into()),
            qc_srt: std::env::var("ALI_STUDIO_QC_SRT").unwrap_or_default(),
            qc_platform: std::env::var("ALI_STUDIO_QC_PLATFORM").unwrap_or_default(),
            qc_language: "auto".into(),
            qc_output: std::env::var("ALI_STUDIO_QC_OUTPUT")
                .unwrap_or_else(|_| "ali-studio-qc-report.html".into()),
            qc_fix_trim: true,
            qc_fix_loudness: true,
            qc_lines: Vec::new(),
            archive_action: std::env::var("ALI_STUDIO_ARCHIVE_ACTION")
                .unwrap_or_else(|_| "pack".into()),
            archive_project: std::env::var("ALI_STUDIO_ARCHIVE_PROJECT")
                .unwrap_or_default(),
            archive_pack: std::env::var("ALI_STUDIO_ARCHIVE_PACK")
                .unwrap_or_else(|_| "ali-studio-project.alipack".into()),
            archive_output: std::env::var("ALI_STUDIO_ARCHIVE_OUTPUT")
                .unwrap_or_else(|_| "ali-studio-project.alipack".into()),
            archive_other: std::env::var("ALI_STUDIO_ARCHIVE_OTHER")
                .unwrap_or_default(),
            archive_name: std::env::var("ALI_STUDIO_ARCHIVE_NAME")
                .unwrap_or_default(),
            archive_handles_ms: 1000,
            archive_allow_missing: false,
            archive_overwrite: false,
            archive_lines: Vec::new(),
            draw_project: if std::env::var("ALI_STUDIO_DRAW_DEMO").is_ok() {
                ali_studio::draw_anim::demo_project()
            } else {
                ali_studio::draw_anim::DrawProject::default()
            },
            draw_current: std::env::var("ALI_STUDIO_DRAW_FRAME")
                .ok().and_then(|v| v.parse().ok()).unwrap_or(0),
            draw_tool: std::env::var("ALI_STUDIO_DRAW_TOOL")
                .unwrap_or_else(|_| "brush".into()),
            draw_color: egui::Color32::from_rgb(0xE0, 0x31, 0x31),
            draw_width: 0.01,
            draw_filled: false,
            draw_onion: std::env::var("ALI_STUDIO_DRAW_ONION").map(|v| v != "0").unwrap_or(true),
            draw_stroke: None,
            draw_playing: false,
            draw_play_started: None,
            draw_undo: Vec::new(),
            draw_redo: Vec::new(),
            draw_output: std::env::var("ALI_STUDIO_DRAW_OUTPUT")
                .unwrap_or_else(|_| "ali-studio-draw.mp4".into()),
            draw_audio: String::new(),
            draw_shape: "pencil2d".into(),
            draw_lines: Vec::new(),
            node_graph: ali_studio::node_graph::NodeGraph::default(),
            node_selected: None,
            node_params: "{}".into(),
            node_params_error: None,
            node_effect_kind: "eq".into(),
            node_wire_from: None,
            node_drag: None,
            node_pan: Vec2::ZERO,
            node_zoom: 1.0,
            node_next_id: 0,
            node_lines: Vec::new(),
            node_status: std::collections::BTreeMap::new(),
            script_source: ali_studio::script::EXAMPLE_RENAME.to_string(),
            script_lines: Vec::new(),
            grade_action: std::env::var("ALI_STUDIO_GRADE_ACTION")
                .unwrap_or_else(|_| "grade".into()),
            grade_output: std::env::var("ALI_STUDIO_GRADE_OUTPUT")
                .unwrap_or_else(|_| "ali-studio-graded.mp4".into()),
            grade_reference: String::new(),
            grade_lift: [0.0; 3],
            grade_gamma: [0.0; 3],
            grade_gain: [1.0; 3],
            grade_saturation: 1.0,
            grade_curve_mid: 0.5,
            grade_hsl_center: 0.0,
            grade_hsl_width: 0.0,
            grade_hsl_shift: 0.0,
            grade_hsl_sat: 1.0,
            grade_lines: Vec::new(),
            restore_action: std::env::var("ALI_STUDIO_RESTORE_ACTION")
                .unwrap_or_else(|_| "chain".into()),
            restore_output: std::env::var("ALI_STUDIO_RESTORE_OUTPUT")
                .unwrap_or_else(|_| "ali-studio-restored.mp4".into()),
            restore_preset: "clarity".into(),
            restore_hum_hz: "50".into(),
            restore_nr: 12.0,
            restore_steps: "declip,declick,hum,dialogue:clarity".into(),
            restore_lines: Vec::new(),
            v360_action: std::env::var("ALI_STUDIO_360_ACTION")
                .unwrap_or_else(|_| "reframe".into()),
            v360_output: std::env::var("ALI_STUDIO_360_OUTPUT")
                .unwrap_or_else(|_| "ali-studio-360.mp4".into()),
            v360_input: "equirect".into(),
            v360_yaw: 0.0,
            v360_pitch: 0.0,
            v360_roll: 0.0,
            v360_h_fov: 90.0,
            v360_tunnel: false,
            v360_keyframes: String::new(),
            v360_roll_track: String::new(),
            v360_lines: Vec::new(),
            trk_action: std::env::var("ALI_STUDIO_TRACKER_ACTION")
                .unwrap_or_else(|_| "attach".into()),
            trk_output: std::env::var("ALI_STUDIO_TRACKER_OUTPUT")
                .unwrap_or_else(|_| "ali-studio-tracked.mp4".into()),
            trk_x: 0.5,
            trk_y: 0.5,
            trk_patch: 31.0,
            trk_radius: 48.0,
            trk_min_conf: 0.55,
            trk_overlay: String::new(),
            trk_text: std::env::var("ALI_STUDIO_TRACKER_TEXT").unwrap_or_default(),
            trk_marker: true,
            trk_smooth: 0.8,
            trk_zoom: 1.15,
            trk_lines: Vec::new(),
            rm_action: std::env::var("ALI_STUDIO_REMOVE_ACTION")
                .unwrap_or_else(|_| "remove".into()),
            rm_output: std::env::var("ALI_STUDIO_REMOVE_OUTPUT")
                .unwrap_or_else(|_| "ali-studio-removed.mp4".into()),
            rm_mask_kind: "rect".into(),
            rm_x: 0.4,
            rm_y: 0.4,
            rm_w: 0.2,
            rm_h: 0.2,
            rm_mask_path: String::new(),
            rm_method: "auto".into(),
            rm_feather: 4.0,
            rm_follow: false,
            rm_lines: Vec::new(),
            gs_action: std::env::var("ALI_STUDIO_GS_ACTION")
                .unwrap_or_else(|_| "key".into()),
            gs_output: std::env::var("ALI_STUDIO_GS_OUTPUT")
                .unwrap_or_else(|_| "ali-studio-keyed.mp4".into()),
            gs_plate: std::env::var("ALI_STUDIO_GS_PLATE").unwrap_or_default(),
            gs_key_color: "00ff00".into(),
            gs_similarity: 0.10,
            gs_blend: 0.10,
            gs_despill: 1.0,
            gs_choke: 1.0,
            gs_feather: 1.2,
            gs_light_wrap: 0.5,
            gs_blur_sigma: 12.0,
            gs_lines: Vec::new(),
            hdr_action: std::env::var("ALI_STUDIO_HDR_ACTION")
                .unwrap_or_else(|_| "info".into()),
            hdr_output: std::env::var("ALI_STUDIO_HDR_OUTPUT")
                .unwrap_or_else(|_| "ali-studio-sdr.mp4".into()),
            hdr_algorithm: "hable".into(),
            hdr_peak: 1000.0,
            hdr_desat: 0.0,
            hdr_transfer: "pq".into(),
            hdr_expansion: 0.35,
            hdr_force: false,
            hdr_lines: Vec::new(),
            rt_action: std::env::var("ALI_STUDIO_RETIME_ACTION")
                .unwrap_or_else(|_| "slowmo".into()),
            rt_output: std::env::var("ALI_STUDIO_RETIME_OUTPUT")
                .unwrap_or_else(|_| "ali-studio-retimed.mp4".into()),
            rt_speed: 0.25,
            rt_target_fps: 0.0,
            rt_mode: "mci".into(),
            rt_blend_frames: 4.0,
            rt_interval: 0.0,
            rt_stabilise: "auto".into(),
            rt_zoom: 1.1,
            rt_audio: "keep".into(),
            rt_lines: Vec::new(),
            sc_action: std::env::var("ALI_STUDIO_UPSCALE_ACTION")
                .unwrap_or_else(|_| "upscale".into()),
            sc_output: std::env::var("ALI_STUDIO_UPSCALE_OUTPUT")
                .unwrap_or_else(|_| "ali-studio-scaled.mp4".into()),
            sc_width: 0.0,
            sc_height: 0.0,
            sc_factor: 2.0,
            sc_algorithm: "lanczos".into(),
            sc_sharpen: 0.0,
            sc_denoise: "none".into(),
            sc_pad_color: "000000".into(),
            sc_blur_sigma: 24.0,
            sc_darken: 0.25,
            sc_lines: Vec::new(),
            pod_action: std::env::var("ALI_STUDIO_PODCAST_ACTION")
                .unwrap_or_else(|_| "audiogram".into()),
            pod_output: std::env::var("ALI_STUDIO_PODCAST_OUTPUT").unwrap_or_else(|_| {
                if std::env::var("ALI_STUDIO_PODCAST_ACTION").as_deref() == Ok("audiogram") {
                    "ali-studio-audiogram.mp4".into()
                } else {
                    "ali-studio-podcast.mp3".into()
                }
            }),
            pod_track2: std::env::var("ALI_STUDIO_PODCAST_TRACK2").unwrap_or_default(),
            pod_cover: std::env::var("ALI_STUDIO_PODCAST_COVER").unwrap_or_default(),
            pod_title: std::env::var("ALI_STUDIO_PODCAST_TITLE")
                .unwrap_or_else(|_| "پادکست علی".into()),
            pod_subtitle: String::new(),
            pod_style: "wave".into(),
            pod_align: true,
            pod_auto_chapters: false,
            pod_lines: Vec::new(),
            tut_action: std::env::var("ALI_STUDIO_TUTORIAL_ACTION")
                .unwrap_or_else(|_| "full".into()),
            tut_output: std::env::var("ALI_STUDIO_TUTORIAL_OUTPUT")
                .unwrap_or_else(|_| "ali-studio-tutorial.mp4".into()),
            tut_spec: std::env::var("ALI_STUDIO_TUTORIAL_SPEC").unwrap_or_else(|_| {
                "{\"events\":[{\"at_ms\":0,\"kind\":\"move\",\"x\":0.2,\"y\":0.5},{\"at_ms\":1500,\"kind\":\"click\",\"x\":0.5,\"y\":0.5},{\"at_ms\":1600,\"kind\":\"key\",\"text\":\"Ctrl+S\"}],\"zooms\":[{\"start_ms\":1000,\"end_ms\":3000,\"x\":0.5,\"y\":0.5,\"zoom\":2.0}],\"blurs\":[]}".into()
            }),
            tut_color: "F5A623".into(),
            tut_lines: Vec::new(),
            dv_action: std::env::var("ALI_STUDIO_DATAVIZ_ACTION")
                .unwrap_or_else(|_| "bar".into()),
            dv_output: std::env::var("ALI_STUDIO_DATAVIZ_OUTPUT")
                .unwrap_or_else(|_| "ali-studio-chart.mp4".into()),
            dv_csv: std::env::var("ALI_STUDIO_DATAVIZ_CSV").unwrap_or_default(),
            dv_title: std::env::var("ALI_STUDIO_DATAVIZ_TITLE")
                .unwrap_or_else(|_| "فروش ماهانه".into()),
            dv_transparent: false,
            dv_fa_digits: true,
            dv_lines: Vec::new(),
            mp_action: std::env::var("ALI_STUDIO_MAP_ACTION")
                .unwrap_or_else(|_| "route".into()),
            mp_output: std::env::var("ALI_STUDIO_MAP_OUTPUT")
                .unwrap_or_else(|_| "ali-studio-map-route.mp4".into()),
            mp_file: std::env::var("ALI_STUDIO_MAP_FILE").unwrap_or_default(),
            mp_title: std::env::var("ALI_STUDIO_MAP_TITLE")
                .unwrap_or_else(|_| "مسیر سفر".into()),
            mp_style: std::env::var("ALI_STUDIO_MAP_STYLE")
                .unwrap_or_else(|_| "dark".into()),
            mp_follow: false,
            mp_lines: Vec::new(),
            lyr_action: std::env::var("ALI_STUDIO_LYRICS_ACTION")
                .unwrap_or_else(|_| "full".into()),
            lyr_output: std::env::var("ALI_STUDIO_LYRICS_OUTPUT")
                .unwrap_or_else(|_| "ali-studio-lyric-video.mp4".into()),
            lyr_file: std::env::var("ALI_STUDIO_LYRICS_FILE").unwrap_or_default(),
            lyr_title: std::env::var("ALI_STUDIO_LYRICS_TITLE")
                .unwrap_or_else(|_| "ترانه".into()),
            lyr_style: std::env::var("ALI_STUDIO_LYRICS_STYLE")
                .unwrap_or_else(|_| "kinetic".into()),
            lyr_lines: Vec::new(),
            sp_action: std::env::var("ALI_STUDIO_SPORTS_ACTION")
                .unwrap_or_else(|_| "full".into()),
            sp_output: std::env::var("ALI_STUDIO_SPORTS_OUTPUT")
                .unwrap_or_else(|_| "ali-studio-sports.mp4".into()),
            sp_spec: std::env::var("ALI_STUDIO_SPORTS_SPEC").unwrap_or_else(|_| {
                "{\"annotations\":[{\"kind\":\"arrow\",\"start_ms\":500,\"end_ms\":3500,\"x\":0.25,\"y\":0.65,\"x2\":0.62,\"y2\":0.42,\"label\":\"حرکت\"}],\"freezes\":[{\"at_ms\":2000,\"hold_ms\":1500,\"annotations\":[{\"kind\":\"ellipse\",\"start_ms\":0,\"end_ms\":1500,\"x\":0.55,\"y\":0.62,\"rx\":0.10,\"ry\":0.06}]}]}".into()
            }),
            sp_home: std::env::var("ALI_STUDIO_SPORTS_HOME")
                .unwrap_or_else(|_| "کابل".into()),
            sp_away: std::env::var("ALI_STUDIO_SPORTS_AWAY")
                .unwrap_or_else(|_| "هرات".into()),
            sp_lines: Vec::new(),
            wb_action: std::env::var("ALI_STUDIO_WHITEBOARD_ACTION").unwrap_or_else(|_| "scenes".into()),
            wb_output: std::env::var("ALI_STUDIO_WHITEBOARD_OUTPUT").unwrap_or_else(|_| "ali-studio-whiteboard.mp4".into()),
            wb_spec: std::env::var("ALI_STUDIO_WHITEBOARD_SPEC").unwrap_or_else(|_| "{\"scenes\":[{\"text\":\"سلام! امروز یاد می‌گیریم\",\"caption\":\"شروع\",\"draw_ms\":2200,\"hold_ms\":600},{\"text\":\"علی استودیو\",\"caption\":\"پایان\",\"draw_ms\":1800,\"hold_ms\":800}]}".into()),
            wb_title: std::env::var("ALI_STUDIO_WHITEBOARD_TITLE").unwrap_or_else(|_| "درس امروز".into()),
            wb_board: std::env::var("ALI_STUDIO_WHITEBOARD_BOARD").unwrap_or_else(|_| "white".into()),
            wb_hand: true,
            wb_keep: false,
            wb_lines: Vec::new(),
            meme_action: std::env::var("ALI_STUDIO_MEME_ACTION").unwrap_or_else(|_| "caption".into()),
            meme_output: std::env::var("ALI_STUDIO_MEME_OUTPUT").unwrap_or_else(|_| "ali-studio-meme.mp4".into()),
            meme_second: std::env::var("ALI_STUDIO_MEME_SECOND").unwrap_or_default(),
            meme_top: std::env::var("ALI_STUDIO_MEME_TOP").unwrap_or_else(|_| "وقتی رندر تمام می‌شود".into()),
            meme_bottom: std::env::var("ALI_STUDIO_MEME_BOTTOM").unwrap_or_else(|_| "علی استودیو".into()),
            meme_style: std::env::var("ALI_STUDIO_MEME_STYLE").unwrap_or_else(|_| "classic".into()),
            meme_lines: Vec::new(),
            tour_action: std::env::var("ALI_STUDIO_TOUR_ACTION").unwrap_or_else(|_| "full".into()),
            tour_output: std::env::var("ALI_STUDIO_TOUR_OUTPUT").unwrap_or_else(|_| "ali-studio-tour.mp4".into()),
            tour_spec: std::env::var("ALI_STUDIO_TOUR_SPEC").unwrap_or_else(|_| "{\"photos\":[],\"features\":[\"۳ اتاق\",\"نورگیر\",\"پارکینگ\"],\"markers\":[]}".into()),
            tour_title: std::env::var("ALI_STUDIO_TOUR_TITLE").unwrap_or_else(|_| "خانه‌ای در کابل".into()),
            tour_price: std::env::var("ALI_STUDIO_TOUR_PRICE").unwrap_or_else(|_| "85000".into()),
            tour_style: std::env::var("ALI_STUDIO_TOUR_STYLE").unwrap_or_else(|_| "modern".into()),
            tour_lines: Vec::new(),
            ev_action: std::env::var("ALI_STUDIO_EVENT_ACTION").unwrap_or_else(|_| "full".into()),
            ev_output: std::env::var("ALI_STUDIO_EVENT_OUTPUT").unwrap_or_else(|_| "ali-studio-event.mp4".into()),
            ev_spec: std::env::var("ALI_STUDIO_EVENT_SPEC").unwrap_or_else(|_| "{\"photos\":[],\"credits\":[{\"role\":\"فیلم‌بردار\",\"name\":\"علی\"}],\"thanks\":\"سپاس از حضور شما\"}".into()),
            ev_title: std::env::var("ALI_STUDIO_EVENT_TITLE").unwrap_or_else(|_| "علی و مریم".into()),
            ev_date: std::env::var("ALI_STUDIO_EVENT_DATE").unwrap_or_else(|_| "1405/01/01".into()),
            ev_venue: std::env::var("ALI_STUDIO_EVENT_VENUE").unwrap_or_else(|_| "کابل".into()),
            ev_style: std::env::var("ALI_STUDIO_EVENT_STYLE").unwrap_or_else(|_| "wedding".into()),
            ev_lines: Vec::new(),
            news_action: std::env::var("ALI_STUDIO_NEWS_ACTION").unwrap_or_else(|_| "full".into()),
            news_output: std::env::var("ALI_STUDIO_NEWS_OUTPUT").unwrap_or_else(|_| "ali-studio-news.mp4".into()),
            news_spec: std::env::var("ALI_STUDIO_NEWS_SPEC").unwrap_or_else(|_| "{\"channel\":\"خبر\",\"name\":\"علی حکمی\",\"title\":\"گزارشگر\",\"ticker_items\":[\"هوای فردا آفتابی\",\"بازار امروز\"],\"cities\":[]}".into()),
            news_headline: std::env::var("ALI_STUDIO_NEWS_HEADLINE").unwrap_or_else(|_| "خبر فوری از کابل".into()),
            news_location: std::env::var("ALI_STUDIO_NEWS_LOCATION").unwrap_or_else(|_| "کابل".into()),
            news_style: std::env::var("ALI_STUDIO_NEWS_STYLE").unwrap_or_else(|_| "studio".into()),
            news_lines: Vec::new(),
            edu_action: std::env::var("ALI_STUDIO_EDUCATION_ACTION").unwrap_or_else(|_| "full".into()),
            edu_output: std::env::var("ALI_STUDIO_EDUCATION_OUTPUT").unwrap_or_else(|_| "ali-studio-education.mp4".into()),
            edu_spec: std::env::var("ALI_STUDIO_EDUCATION_SPEC").unwrap_or_else(|_| "{\"chapters\":[{\"title\":\"جمع\",\"description\":\"با مثال\"}],\"questions\":[{\"question\":\"۲ + ۳ چند می‌شود؟\",\"options\":[\"۴\",\"۵\",\"۶\"],\"correct_index\":1}],\"cards\":[{\"front\":\"کتاب\",\"back\":\"book\"}]}".into()),
            edu_title: std::env::var("ALI_STUDIO_EDUCATION_TITLE").unwrap_or_else(|_| "ریاضی پایه".into()),
            edu_subject: std::env::var("ALI_STUDIO_EDUCATION_SUBJECT").unwrap_or_else(|_| "جمع و تفریق".into()),
            edu_style: std::env::var("ALI_STUDIO_EDUCATION_STYLE").unwrap_or_else(|_| "classroom".into()),
            edu_lines: Vec::new(),
            game_action: std::env::var("ALI_STUDIO_GAMING_ACTION").unwrap_or_else(|_| "full".into()),
            game_output: std::env::var("ALI_STUDIO_GAMING_OUTPUT").unwrap_or_else(|_| "ali-studio-gaming.mp4".into()),
            game_spec: std::env::var("ALI_STUDIO_GAMING_SPEC").unwrap_or_else(|_| "{\"markers\":[{\"at_ms\":3000,\"kind\":\"kill\",\"label\":\"کیل اول\"},{\"at_ms\":8000,\"kind\":\"clutch\"}]}".into()),
            game_player: std::env::var("ALI_STUDIO_GAMING_PLAYER").unwrap_or_else(|_| "ALI".into()),
            game_game: std::env::var("ALI_STUDIO_GAMING_GAME").unwrap_or_else(|_| "بازی".into()),
            game_facecam: std::env::var("ALI_STUDIO_GAMING_FACECAM").unwrap_or_default(),
            game_music: std::env::var("ALI_STUDIO_GAMING_MUSIC").unwrap_or_default(),
            game_beat: std::env::var("ALI_STUDIO_GAMING_BEAT").map(|v| v == "1").unwrap_or(false),
            game_style: std::env::var("ALI_STUDIO_GAMING_STYLE").unwrap_or_else(|_| "neon".into()),
            game_lines: Vec::new(),
            cook_action: std::env::var("ALI_STUDIO_COOKING_ACTION").unwrap_or_else(|_| "full".into()),
            cook_output: std::env::var("ALI_STUDIO_COOKING_OUTPUT").unwrap_or_else(|_| "ali-studio-cooking.mp4".into()),
            cook_spec: std::env::var("ALI_STUDIO_COOKING_SPEC").unwrap_or_else(|_| "{\"ingredients\":[{\"name\":\"برنج\",\"amount\":\"۲ پیمانه\"},{\"name\":\"زعفران\",\"amount\":\"کمی\"}],\"steps\":[{\"title\":\"برنج را بشویید\",\"duration_ms\":3000},{\"title\":\"دم کنید\",\"timer_s\":1800,\"duration_ms\":3000}]}".into()),
            cook_title: std::env::var("ALI_STUDIO_COOKING_TITLE").unwrap_or_else(|_| "پلو زعفرانی".into()),
            cook_style: std::env::var("ALI_STUDIO_COOKING_STYLE").unwrap_or_else(|_| "warm".into()),
            cook_lines: Vec::new(),
            fit_action: std::env::var("ALI_STUDIO_FITNESS_ACTION").unwrap_or_else(|_| "full".into()),
            fit_output: std::env::var("ALI_STUDIO_FITNESS_OUTPUT").unwrap_or_else(|_| "ali-studio-fitness.mp4".into()),
            fit_spec: std::env::var("ALI_STUDIO_FITNESS_SPEC").unwrap_or_else(|_| "{\"exercises\":[{\"name\":\"اسکوات\",\"work_s\":20,\"rest_s\":10,\"reps\":\"۱۵ تکرار\"},{\"name\":\"شنا\",\"work_s\":20,\"reps\":\"۱۰ تکرار\"}],\"rounds\":1,\"prepare_s\":3}".into()),
            fit_title: std::env::var("ALI_STUDIO_FITNESS_TITLE").unwrap_or_else(|_| "تمرین صبحگاهی".into()),
            fit_music: std::env::var("ALI_STUDIO_FITNESS_MUSIC").unwrap_or_default(),
            fit_style: std::env::var("ALI_STUDIO_FITNESS_STYLE").unwrap_or_else(|_| "energy".into()),
            fit_lines: Vec::new(),
            sub_input: std::env::var("ALI_STUDIO_SUBTITLE_INPUT").unwrap_or_default(),
            sub_output: std::env::var("ALI_STUDIO_SUBTITLE_OUTPUT")
                .unwrap_or_else(|_| "ali-studio-subtitles.srt".into()),
            sub_media: std::env::var("ALI_STUDIO_SUBTITLE_MEDIA").unwrap_or_default(),
            sub_cues: vec![
                ali_studio::interchange::SubCue { start_ms: 500, end_ms: 2400,
                    text: "سلام دنیا، به علی استودیو خوش آمدید".into(), style: None },
                ali_studio::interchange::SubCue { start_ms: 2600, end_ms: 4800,
                    text: "این زیرنویس با ویرایشگر ساخته شد".into(), style: None },
                ali_studio::interchange::SubCue { start_ms: 5000, end_ms: 7200,
                    text: "Hello world, welcome".into(), style: None },
            ],
            sub_selected: 0,
            sub_shift: "0".into(),
            sub_dict: std::env::var("ALI_STUDIO_SUBTITLE_DICT")
                .unwrap_or_else(|_| "{\"سلام\":\"hello\",\"دنیا\":\"world\"}".into()),
            sub_lang: "auto".into(),
            sub_lines: Vec::new(),
            cm_action: std::env::var("ALI_STUDIO_COLORMATCH_ACTION")
                .unwrap_or_else(|_| "white-balance".into()),
            cm_source: std::env::var("ALI_STUDIO_COLORMATCH_SOURCE").unwrap_or_default(),
            cm_reference: std::env::var("ALI_STUDIO_COLORMATCH_REFERENCE").unwrap_or_default(),
            cm_output: std::env::var("ALI_STUDIO_COLORMATCH_OUTPUT")
                .unwrap_or_else(|_| "ali-studio-colormatch.mp4".into()),
            cm_strength: 1.0,
            cm_skin: 0.0,
            cm_kelvin: 6500.0,
            cm_lines: Vec::new(),
            farm_source: std::env::var("ALI_STUDIO_FARM_SOURCE").unwrap_or_default(),
            farm_outdir: std::env::var("ALI_STUDIO_FARM_OUTDIR")
                .unwrap_or_else(|_| "ali-studio-farm".into()),
            farm_title: std::env::var("ALI_STUDIO_FARM_TITLE")
                .unwrap_or_else(|_| "ویدیوی من".into()),
            farm_srt: std::env::var("ALI_STUDIO_FARM_SRT").unwrap_or_default(),
            farm_burn: false,
            farm_fit: "pad".into(),
            farm_platforms: ["youtube", "shorts", "reels", "tiktok", "x", "square", "podcast"]
                .iter().map(|n| (n.to_string(),
                    matches!(*n, "youtube" | "shorts" | "tiktok"))).collect(),
            farm_lines: Vec::new(),
            priv_action: std::env::var("ALI_STUDIO_PRIVACY_ACTION").unwrap_or_else(|_| "full".into()),
            priv_source: std::env::var("ALI_STUDIO_PRIVACY_SOURCE").unwrap_or_default(),
            priv_output: std::env::var("ALI_STUDIO_PRIVACY_OUTPUT").unwrap_or_else(|_| "ali-studio-privacy.mp4".into()),
            priv_spec: std::env::var("ALI_STUDIO_PRIVACY_SPEC").unwrap_or_else(|_| "{\"boxes\": [{\"label\": \"چهره\", \"start_ms\": 0, \"end_ms\": 0, \"keyframes\": [{\"at_ms\": 0, \"x\": 0.35, \"y\": 0.18, \"w\": 0.3, \"h\": 0.38}, {\"at_ms\": 3000, \"x\": 0.5, \"y\": 0.22, \"w\": 0.3, \"h\": 0.38}]}], \"markers\": [{\"at_ms\": 800, \"x\": 0.5, \"y\": 0.4, \"zoom\": 1.8, \"hold_ms\": 900}]}".into()),
            priv_labels: true,
            priv_lines: Vec::new(),
            viz_action: std::env::var("ALI_STUDIO_VISUALIZER_ACTION").unwrap_or_else(|_| "full".into()),
            viz_style: std::env::var("ALI_STUDIO_VISUALIZER_STYLE").unwrap_or_else(|_| "neon".into()),
            viz_source: std::env::var("ALI_STUDIO_VISUALIZER_SOURCE").unwrap_or_default(),
            viz_title: std::env::var("ALI_STUDIO_VISUALIZER_TITLE").unwrap_or_else(|_| "ترانهٔ من".into()),
            viz_artist: std::env::var("ALI_STUDIO_VISUALIZER_ARTIST").unwrap_or_else(|_| "علی".into()),
            viz_output: std::env::var("ALI_STUDIO_VISUALIZER_OUTPUT").unwrap_or_else(|_| "ali-studio-visualizer.mp4".into()),
            viz_spec: std::env::var("ALI_STUDIO_VISUALIZER_SPEC").unwrap_or_else(|_| "{\"lines\": [{\"start_ms\": 0, \"end_ms\": 2000, \"text\": \"سلام دنیا، این ترانهٔ من است\", \"words\": [{\"start_ms\": 0, \"end_ms\": 700, \"text\": \"سلام\"}, {\"start_ms\": 700, \"end_ms\": 1400, \"text\": \"دنیا\"}]}, {\"start_ms\": 2000, \"end_ms\": 4000, \"text\": \"با Ali Studio ساخته شد\"}]}".into()),
            viz_lines: Vec::new(),
            intro_action: std::env::var("ALI_STUDIO_INTRO_OUTRO_ACTION").unwrap_or_else(|_| "full".into()),
            intro_style: std::env::var("ALI_STUDIO_INTRO_OUTRO_STYLE").unwrap_or_else(|_| "rings".into()),
            intro_theme: std::env::var("ALI_STUDIO_INTRO_OUTRO_THEME").unwrap_or_else(|_| "dark".into()),
            intro_channel: std::env::var("ALI_STUDIO_INTRO_OUTRO_CHANNEL").unwrap_or_else(|_| "کانال علی".into()),
            intro_tagline: std::env::var("ALI_STUDIO_INTRO_OUTRO_TAGLINE").unwrap_or_else(|_| "هر هفته ویدیوی تازه".into()),
            intro_logo: std::env::var("ALI_STUDIO_INTRO_OUTRO_LOGO").unwrap_or_default(),
            intro_music: std::env::var("ALI_STUDIO_INTRO_OUTRO_MUSIC").unwrap_or_default(),
            intro_output: std::env::var("ALI_STUDIO_INTRO_OUTRO_OUTPUT").unwrap_or_else(|_| "ali-studio-intro-outro.mp4".into()),
            intro_spec: std::env::var("ALI_STUDIO_INTRO_OUTRO_SPEC").unwrap_or_else(|_| "{\"cards\": [{\"title\": \"ویدیوی بعدی\", \"subtitle\": \"قسمت دوم\", \"duration\": \"12:34\"}, {\"title\": \"آموزش کامل\", \"subtitle\": \"از صفر تا صد\", \"duration\": \"08:10\"}]}".into()),
            intro_lines: Vec::new(),
            sm_action: std::env::var("ALI_STUDIO_STOPMOTION_ACTION").unwrap_or_else(|_| "full".into()),
            sm_source: std::env::var("ALI_STUDIO_STOPMOTION_SOURCE").unwrap_or_default(),
            sm_output: std::env::var("ALI_STUDIO_STOPMOTION_OUTPUT").unwrap_or_else(|_| "ali-studio-stopmotion.mp4".into()),
            sm_spec: std::env::var("ALI_STUDIO_STOPMOTION_SPEC").unwrap_or_else(|_| "{\"hold\": 2, \"onion\": 1, \"onion_tint\": true, \"camera\": [{\"at_ms\": 0, \"zoom\": 1.0, \"x\": 0.5, \"y\": 0.5}, {\"at_ms\": 4000, \"zoom\": 1.6, \"x\": 0.5, \"y\": 0.45}]}".into()),
            sm_lines: Vec::new(),
            tl_action: std::env::var("ALI_STUDIO_TIMELAPSE_ACTION").unwrap_or_else(|_| "full".into()),
            tl_source: std::env::var("ALI_STUDIO_TIMELAPSE_SOURCE").unwrap_or_default(),
            tl_output: std::env::var("ALI_STUDIO_TIMELAPSE_OUTPUT").unwrap_or_else(|_| "ali-studio-timelapse.mp4".into()),
            tl_spec: std::env::var("ALI_STUDIO_TIMELAPSE_SPEC").unwrap_or_else(|_| "{\"window\": 15, \"strength\": 0.85, \"start_gain\": 1.0, \"end_gain\": 0.45}".into()),
            tl_lines: Vec::new(),
            doc_action: std::env::var("ALI_STUDIO_DOCSCAN_ACTION").unwrap_or_else(|_| "full".into()),
            doc_source: std::env::var("ALI_STUDIO_DOCSCAN_SOURCE").unwrap_or_default(),
            doc_output: std::env::var("ALI_STUDIO_DOCSCAN_OUTPUT").unwrap_or_else(|_| "ali-studio-docscan.mp4".into()),
            doc_spec: std::env::var("ALI_STUDIO_DOCSCAN_SPEC").unwrap_or_else(|_| "{\"lines\": [{\"text\": \"سلام دنیا\", \"x\": 0.1, \"y\": 0.2, \"w\": 0.7, \"h\": 0.05, \"page\": 0}]}".into()),
            doc_lines: Vec::new(),
            mv_action: std::env::var("ALI_STUDIO_MUSIC_VIDEO_ACTION").unwrap_or_else(|_| "full".into()),
            mv_source: std::env::var("ALI_STUDIO_MUSIC_VIDEO_SOURCE").unwrap_or_default(),
            mv_audio: std::env::var("ALI_STUDIO_MUSIC_VIDEO_AUDIO").unwrap_or_default(),
            mv_title: std::env::var("ALI_STUDIO_MUSIC_VIDEO_TITLE").unwrap_or_else(|_| "ترانهٔ من".into()),
            mv_artist: std::env::var("ALI_STUDIO_MUSIC_VIDEO_ARTIST").unwrap_or_else(|_| "علی".into()),
            mv_style: std::env::var("ALI_STUDIO_MUSIC_VIDEO_STYLE").unwrap_or_else(|_| "neon".into()),
            mv_output: std::env::var("ALI_STUDIO_MUSIC_VIDEO_OUTPUT").unwrap_or_else(|_| "ali-studio-music-video.mp4".into()),
            mv_spec: std::env::var("ALI_STUDIO_MUSIC_VIDEO_SPEC").unwrap_or_else(|_| "{\"lines\": [{\"start_ms\": 0, \"end_ms\": 2000, \"text\": \"سلام دنیا، این ترانهٔ من است\"}]}".into()),
            mv_lines: Vec::new(),
            iv_action: std::env::var("ALI_STUDIO_INTERVIEW_ACTION").unwrap_or_else(|_| "full".into()),
            iv_source: std::env::var("ALI_STUDIO_INTERVIEW_SOURCE").unwrap_or_default(),
            iv_second: std::env::var("ALI_STUDIO_INTERVIEW_SECOND").unwrap_or_default(),
            iv_host: std::env::var("ALI_STUDIO_INTERVIEW_HOST").unwrap_or_else(|_| "علی".into()),
            iv_guest: std::env::var("ALI_STUDIO_INTERVIEW_GUEST").unwrap_or_else(|_| "مهمان".into()),
            iv_topic: std::env::var("ALI_STUDIO_INTERVIEW_TOPIC").unwrap_or_else(|_| "گفتگو دربارهٔ سینما".into()),
            iv_style: std::env::var("ALI_STUDIO_INTERVIEW_STYLE").unwrap_or_else(|_| "studio".into()),
            iv_output: std::env::var("ALI_STUDIO_INTERVIEW_OUTPUT").unwrap_or_else(|_| "ali-studio-interview.mp4".into()),
            iv_spec: std::env::var("ALI_STUDIO_INTERVIEW_SPEC").unwrap_or_else(|_| "{\"lines\": [{\"speaker\": \"b\", \"start_ms\": 0, \"end_ms\": 3000, \"text\": \"از کجا شروع کردید؟\", \"quote\": true}]}".into()),
            iv_lines: Vec::new(),
            tv_action: std::env::var("ALI_STUDIO_TRAVEL_VLOG_ACTION").unwrap_or_else(|_| "full".into()),
            tv_source: std::env::var("ALI_STUDIO_TRAVEL_VLOG_SOURCE").unwrap_or_default(),
            tv_audio: std::env::var("ALI_STUDIO_TRAVEL_VLOG_AUDIO").unwrap_or_default(),
            tv_title: std::env::var("ALI_STUDIO_TRAVEL_VLOG_TITLE").unwrap_or_else(|_| "سفر به بامیان".into()),
            tv_destination: std::env::var("ALI_STUDIO_TRAVEL_VLOG_DESTINATION").unwrap_or_else(|_| "بامیان".into()),
            tv_style: std::env::var("ALI_STUDIO_TRAVEL_VLOG_STYLE").unwrap_or_else(|_| "sunset".into()),
            tv_output: std::env::var("ALI_STUDIO_TRAVEL_VLOG_OUTPUT").unwrap_or_else(|_| "ali-studio-travel-vlog.mp4".into()),
            tv_spec: std::env::var("ALI_STUDIO_TRAVEL_VLOG_SPEC").unwrap_or_else(|_| "{\"days\": [{\"day\": 1, \"title\": \"رسیدن\", \"location\": \"بامیان\", \"start_ms\": 0, \"end_ms\": 6000}], \"budget\": [{\"label\": \"هتل\", \"amount\": 120, \"currency\": \"USD\", \"day\": 1}]}".into()),
            tv_lines: Vec::new(),
            anim_action: std::env::var("ALI_STUDIO_ANIM_STUDIO_ACTION").unwrap_or_else(|_| "full".into()),
            anim_audio: std::env::var("ALI_STUDIO_ANIM_STUDIO_AUDIO").unwrap_or_default(),
            anim_title: std::env::var("ALI_STUDIO_ANIM_STUDIO_TITLE").unwrap_or_else(|_| "علی راه می‌رود".into()),
            anim_style: std::env::var("ALI_STUDIO_ANIM_STUDIO_STYLE").unwrap_or_else(|_| "studio".into()),
            anim_output: std::env::var("ALI_STUDIO_ANIM_STUDIO_OUTPUT").unwrap_or_else(|_| "ali-studio-anim-studio.mp4".into()),
            anim_spec: std::env::var("ALI_STUDIO_ANIM_STUDIO_SPEC").unwrap_or_else(|_| "{\"cues\": [{\"start_ms\": 400, \"end_ms\": 2000, \"shape\": \"A\", \"text\": \"سلام دنیا!\"}, {\"start_ms\": 2400, \"end_ms\": 4200, \"text\": \"مادر\"}]}".into()),
            anim_lines: Vec::new(),
            comic_action: std::env::var("ALI_STUDIO_COMIC_ACTION").unwrap_or_else(|_| "full".into()),
            comic_audio: std::env::var("ALI_STUDIO_COMIC_AUDIO").unwrap_or_default(),
            comic_title: std::env::var("ALI_STUDIO_COMIC_TITLE").unwrap_or_else(|_| "بادبادک".into()),
            comic_reading: std::env::var("ALI_STUDIO_COMIC_READING").unwrap_or_else(|_| "manga".into()),
            comic_style: std::env::var("ALI_STUDIO_COMIC_STYLE").unwrap_or_else(|_| "ink".into()),
            comic_output: std::env::var("ALI_STUDIO_COMIC_OUTPUT").unwrap_or_else(|_| "ali-studio-comic.mp4".into()),
            comic_spec: std::env::var("ALI_STUDIO_COMIC_SPEC").unwrap_or_else(|_| "{\"pages\": [{\"title\": \"صفحهٔ یک\", \"panels\": [{\"x\": 0.04, \"y\": 0.05, \"w\": 0.44, \"h\": 0.42, \"label\": \"صبح\"}, {\"x\": 0.52, \"y\": 0.05, \"w\": 0.44, \"h\": 0.42, \"label\": \"تپه\"}, {\"x\": 0.04, \"y\": 0.53, \"w\": 0.92, \"h\": 0.42}], \"bubbles\": [{\"x\": 0.28, \"y\": 0.18, \"text\": \"نگاه کن!\", \"kind\": \"speech\", \"tail_x\": 0.3, \"tail_y\": 0.4, \"panel\": 0}]}]}".into()),
            comic_lines: Vec::new(),
            book_action: std::env::var("ALI_STUDIO_AUDIOBOOK_ACTION").unwrap_or_else(|_| "build".into()),
            book_source: std::env::var("ALI_STUDIO_AUDIOBOOK_SOURCE").unwrap_or_default(),
            book_cover: std::env::var("ALI_STUDIO_AUDIOBOOK_COVER").unwrap_or_default(),
            book_title: std::env::var("ALI_STUDIO_AUDIOBOOK_TITLE").unwrap_or_else(|_| "کتاب من".into()),
            book_author: std::env::var("ALI_STUDIO_AUDIOBOOK_AUTHOR").unwrap_or_else(|_| "علی".into()),
            book_narrator: std::env::var("ALI_STUDIO_AUDIOBOOK_NARRATOR").unwrap_or_else(|_| "علی".into()),
            book_style: std::env::var("ALI_STUDIO_AUDIOBOOK_STYLE").unwrap_or_else(|_| "ink".into()),
            book_output: std::env::var("ALI_STUDIO_AUDIOBOOK_OUTPUT").unwrap_or_else(|_| "ali-studio-audiobook.m4b".into()),
            book_spec: std::env::var("ALI_STUDIO_AUDIOBOOK_SPEC").unwrap_or_else(|_| "{\"chapters\": [{\"title\": \"فصل یک\", \"start_ms\": 0}], \"speed\": 1.0, \"loudness_lufs\": -18}".into()),
            book_lines: Vec::new(),
            live_action: std::env::var("ALI_STUDIO_LIVE_STREAM_ACTION").unwrap_or_else(|_| "full".into()),
            live_title: std::env::var("ALI_STUDIO_LIVE_STREAM_TITLE").unwrap_or_else(|_| "پخش زندهٔ علی".into()),
            live_host: std::env::var("ALI_STUDIO_LIVE_STREAM_HOST").unwrap_or_else(|_| "علی".into()),
            live_output: std::env::var("ALI_STUDIO_LIVE_STREAM_OUTPUT").unwrap_or_else(|_| "ali-studio-live-record.mp4".into()),
            live_spec: std::env::var("ALI_STUDIO_LIVE_STREAM_SPEC").unwrap_or_else(|_| "{\"scenes\": [{\"name\": \"آغاز\", \"kind\": \"countdown\", \"title\": \"به‌زودی شروع می‌کنیم\", \"duration_ms\": 3000}, {\"name\": \"دوربین\", \"kind\": \"camera\", \"duration_ms\": 4000}, {\"name\": \"استراحت\", \"kind\": \"brb\", \"duration_ms\": 2000}], \"overlays\": [{\"text\": \"علی — پخش زنده\", \"position\": \"lower-third\"}, {\"text\": \"خوش آمدید به پخش زنده\", \"position\": \"ticker\"}], \"countdown_s\": 3, \"rtmp_url\": \"rtmp://live.example.com/live\" }".into()),
            live_lines: Vec::new(),
            repair_action: std::env::var("ALI_STUDIO_REPAIR_ACTION").unwrap_or_else(|_| "probe".into()),
            repair_source: std::env::var("ALI_STUDIO_REPAIR_SOURCE").unwrap_or_default(),
            repair_output: std::env::var("ALI_STUDIO_REPAIR_OUTPUT").unwrap_or_else(|_| "ali-studio-repaired.mp4".into()),
            repair_spec: std::env::var("ALI_STUDIO_REPAIR_SPEC").unwrap_or_else(|_| "{\"offset_ms\": 0, \"drift_factor\": 1.0, \"deinterlace\": \"yadif\", \"target_fps\": 30, \"fps_method\": \"fps\"}".into()),
            repair_lines: Vec::new(),
            lib_action: std::env::var("ALI_STUDIO_LIBRARY_ACTION").unwrap_or_else(|_| "scan".into()),
            lib_dir: std::env::var("ALI_STUDIO_LIBRARY_DIR").unwrap_or_default(),
            lib_output: std::env::var("ALI_STUDIO_LIBRARY_OUTPUT").unwrap_or_else(|_| "ali-studio-catalog.html".into()),
            lib_spec: std::env::var("ALI_STUDIO_LIBRARY_SPEC").unwrap_or_else(|_| "{\"pattern\": \"{date}_{time}_{camera}_{seq}\", \"mode\": \"copy\", \"confirm\": false, \"recursive\": true}".into()),
            lib_lines: Vec::new(),
            pres_action: std::env::var("ALI_STUDIO_PRESENTATION_ACTION").unwrap_or_else(|_| "full".into()),
            pres_speaker: std::env::var("ALI_STUDIO_PRESENTATION_SPEAKER").unwrap_or_default(),
            pres_output: std::env::var("ALI_STUDIO_PRESENTATION_OUTPUT").unwrap_or_else(|_| "ali-studio-presentation.mp4".into()),
            pres_spec: std::env::var("ALI_STUDIO_PRESENTATION_SPEC").unwrap_or_else(|_| "{\"title\": \"ارائهٔ علی\", \"speaker_name\": \"علی\", \"slides\": [{\"title\": \"آغاز\", \"chapter\": \"آغاز\", \"hold_ms\": 3000, \"pointer\": [{\"at_ms\": 600, \"x\": 0.5, \"y\": 0.45, \"kind\": \"ring\"}]}, {\"title\": \"نکته‌های مهم\", \"bullets\": [\"نکتهٔ یک\", \"نکتهٔ دو\"], \"chapter\": \"بخش اصلی\", \"hold_ms\": 3000}]}".into()),
            pres_lines: Vec::new(),
            kids_action: std::env::var("ALI_STUDIO_KIDS_STORY_ACTION").unwrap_or_else(|_| "full".into()),
            kids_narration: std::env::var("ALI_STUDIO_KIDS_STORY_NARRATION").unwrap_or_default(),
            kids_output: std::env::var("ALI_STUDIO_KIDS_STORY_OUTPUT").unwrap_or_else(|_| "ali-studio-kids-story.mp4".into()),
            kids_spec: std::env::var("ALI_STUDIO_KIDS_STORY_SPEC").unwrap_or_else(|_| "{\"title\": \"قصهٔ خرگوش\", \"pages\": [{\"title\": \"روزی روزگاری\", \"text\": \"خرگوش کوچولو در جنگل زندگی می‌کرد\", \"sfx\": \"pop\", \"hold_ms\": 3000}, {\"title\": \"دوست تازه\", \"text\": \"او یک دوست تازه پیدا کرد\", \"sfx\": \"notification\", \"hold_ms\": 3000}]}".into()),
            kids_lines: Vec::new(),
            ad_action: std::env::var("ALI_STUDIO_AD_PRODUCT_ACTION").unwrap_or_else(|_| "full".into()),
            ad_product_name: std::env::var("ALI_STUDIO_AD_PRODUCT_NAME").unwrap_or_else(|_| "کفش علی".into()),
            ad_price: std::env::var("ALI_STUDIO_AD_PRODUCT_PRICE").unwrap_or_else(|_| "۹۹۹ هزار تومان".into()),
            ad_cta: std::env::var("ALI_STUDIO_AD_PRODUCT_CTA").unwrap_or_else(|_| "همین حالا سفارش بده".into()),
            ad_output: std::env::var("ALI_STUDIO_AD_PRODUCT_OUTPUT").unwrap_or_else(|_| "ali-studio-ad.mp4".into()),
            ad_spec: std::env::var("ALI_STUDIO_AD_PRODUCT_SPEC").unwrap_or_else(|_| "{\"tagline\": \"سبک و راحت\", \"old_price\": \"۱٬۲۹۹ هزار تومان\", \"scenes\": [{\"headline\": \"جدید رسید\", \"subtext\": \"رنگ‌های متنوع\"}, {\"headline\": \"ارسال رایگان\"}], \"durations_s\": [15, 30], \"platforms\": [\"reels\", \"youtube\"]}".into()),
            ad_lines: Vec::new(),
            docu_action: std::env::var("ALI_STUDIO_DOCUMENTARY_ACTION").unwrap_or_else(|_| "full".into()),
            docu_narration: std::env::var("ALI_STUDIO_DOCUMENTARY_NARRATION").unwrap_or_default(),
            docu_output: std::env::var("ALI_STUDIO_DOCUMENTARY_OUTPUT").unwrap_or_else(|_| "ali-studio-documentary.mp4".into()),
            docu_spec: std::env::var("ALI_STUDIO_DOCUMENTARY_SPEC").unwrap_or_else(|_| "{\"title\": \"سرزمین ما\", \"subtitle\": \"تاریخ کوتاه\", \"scenes\": [{\"title\": \"شهر قدیمی\", \"text\": \"بازار در سپیده‌دم\", \"year\": \"۱۹۵۳\", \"place\": \"کابل\", \"hold_ms\": 3000}], \"places\": [{\"name\": \"کابل\", \"lat\": 34.53, \"lon\": 69.17}, {\"name\": \"هرات\", \"lat\": 34.35, \"lon\": 62.2}], \"events\": [{\"year\": \"۱۹۱۹\", \"label\": \"استقلال\"}, {\"year\": \"۲۰۲۶\", \"label\": \"امروز\"}], \"credits\": [\"# تیتراژ\", \"کارگردان — علی\"]}".into()),
            docu_lines: Vec::new(),
            mprac_action: std::env::var("ALI_STUDIO_MUSIC_PRACTICE_ACTION").unwrap_or_else(|_| "full".into()),
            mprac_audio: std::env::var("ALI_STUDIO_MUSIC_PRACTICE_AUDIO").unwrap_or_default(),
            mprac_output: std::env::var("ALI_STUDIO_MUSIC_PRACTICE_OUTPUT").unwrap_or_else(|_| "ali-studio-music-practice.mp4".into()),
            mprac_spec: std::env::var("ALI_STUDIO_MUSIC_PRACTICE_SPEC").unwrap_or_else(|_| "{\"title\": \"تمرین امروز\", \"bpm\": 90, \"with_metronome\": true, \"sections\": [{\"name\": \"بخش یک\", \"start_ms\": 0, \"end_ms\": 2000, \"speed\": 0.5, \"repeats\": 2, \"chord\": \"Am\", \"notes\": [\"A\", \"C\", \"E\"]}], \"chords\": [{\"name\": \"C\", \"notes\": [\"C\", \"E\", \"G\"], \"fingering\": \"x32010\"}]}".into()),
            mprac_lines: Vec::new(),
            lang_action: std::env::var("ALI_STUDIO_LANGUAGE_ACTION").unwrap_or_else(|_| "full".into()),
            lang_source: std::env::var("ALI_STUDIO_LANGUAGE_SOURCE").unwrap_or_default(),
            lang_output: std::env::var("ALI_STUDIO_LANGUAGE_OUTPUT").unwrap_or_else(|_| "ali-studio-language.mp4".into()),
            lang_spec: std::env::var("ALI_STUDIO_LANGUAGE_SPEC").unwrap_or_else(|_| "{\"title\": \"انگلیسی روزانه\", \"sentences\": [{\"text\": \"Hello, how are you?\", \"translation\": \"سلام، چطوری؟\", \"start_ms\": 0, \"end_ms\": 2000, \"repeats\": 2, \"gap_ms\": 1500}], \"vocab\": [{\"word\": \"journey\", \"meaning\": \"سفر\", \"example\": \"A long journey.\"}]}".into()),
            lang_lines: Vec::new(),
            shop_action: std::env::var("ALI_STUDIO_SHOP_LIVE_ACTION").unwrap_or_else(|_| "full".into()),
            shop_source: std::env::var("ALI_STUDIO_SHOP_LIVE_SOURCE").unwrap_or_default(),
            shop_output: std::env::var("ALI_STUDIO_SHOP_LIVE_OUTPUT").unwrap_or_else(|_| "ali-studio-shop-live.mp4".into()),
            shop_spec: std::env::var("ALI_STUDIO_SHOP_LIVE_SPEC").unwrap_or_else(|_| "{\"action\": \"full\", \"title\": \"فروش امروز\", \"host_name\": \"علی\", \"countdown_ms\": 600000, \"ticker_text\": \"ارسال رایگان برای سفارش‌های امروز\", \"discount_code\": \"ALI10\", \"products\": [{\"name\": \"زعفران اصل\", \"price\": 750000, \"old_price\": 1000000, \"currency\": \"تومان\", \"code\": \"ZAF1\", \"stock\": 7, \"stock_total\": 20, \"hold_ms\": 4000, \"note\": \"بسته یک گرمی\"}]}".into()),
            shop_lines: Vec::new(),
            sermon_action: std::env::var("ALI_STUDIO_SERMON_ACTION").unwrap_or_else(|_| "full".into()),
            sermon_source: std::env::var("ALI_STUDIO_SERMON_SOURCE").unwrap_or_default(),
            sermon_output: std::env::var("ALI_STUDIO_SERMON_OUTPUT").unwrap_or_else(|_| "ali-studio-sermon.mp4".into()),
            sermon_spec: std::env::var("ALI_STUDIO_SERMON_SPEC").unwrap_or_else(|_| "{\"action\": \"full\", \"title\": \"سخنرانی هفته\", \"speaker\": \"استاد\", \"quotes\": [{\"text\": \"متن نقل‌قول شما اینجاست\", \"reference\": \"منبع شما\", \"hold_ms\": 6000}], \"chapters\": [{\"title\": \"آغاز\", \"start_ms\": 0}, {\"title\": \"بخش اصلی\", \"start_ms\": 60000}]}".into()),
            sermon_lines: Vec::new(),
            seccam_action: std::env::var("ALI_STUDIO_SECURITY_CAM_ACTION").unwrap_or_else(|_| "full".into()),
            seccam_source: std::env::var("ALI_STUDIO_SECURITY_CAM_SOURCE").unwrap_or_default(),
            seccam_output: std::env::var("ALI_STUDIO_SECURITY_CAM_OUTPUT").unwrap_or_else(|_| "ali-studio-security-cam.mp4".into()),
            seccam_spec: std::env::var("ALI_STUDIO_SECURITY_CAM_SPEC").unwrap_or_else(|_| "{\"action\": \"full\", \"title\": \"CAM 01\", \"pixel_threshold\": 25, \"motion_threshold\": 0.002, \"boxes\": []}".into()),
            seccam_lines: Vec::new(),
            kparty_action: std::env::var("ALI_STUDIO_KARAOKE_PARTY_ACTION").unwrap_or_else(|_| "full".into()),
            kparty_source: std::env::var("ALI_STUDIO_KARAOKE_PARTY_SOURCE").unwrap_or_default(),
            kparty_output: std::env::var("ALI_STUDIO_KARAOKE_PARTY_OUTPUT").unwrap_or_else(|_| "ali-studio-karaoke-party.mp4".into()),
            kparty_spec: std::env::var("ALI_STUDIO_KARAOKE_PARTY_SPEC").unwrap_or_else(|_| "{\"action\": \"full\", \"title\": \"شب کارائوکه\", \"lines\": [{\"text\": \"دل من با توست\", \"translation\": \"My heart is with you\", \"start_ms\": 0, \"end_ms\": 3000, \"singer\": \"علی\"}], \"scores\": [{\"name\": \"علی\", \"score\": 88}, {\"name\": \"سارا\", \"score\": 95}]}".into()),
            kparty_lines: Vec::new(),
            wcards_action: std::env::var("ALI_STUDIO_WEATHER_CARDS_ACTION").unwrap_or_else(|_| "full".into()),
            wcards_output: std::env::var("ALI_STUDIO_WEATHER_CARDS_OUTPUT").unwrap_or_else(|_| "ali-studio-weather-cards.mp4".into()),
            wcards_spec: std::env::var("ALI_STUDIO_WEATHER_CARDS_SPEC").unwrap_or_else(|_| "{\"action\": \"full\", \"city\": \"کابل\", \"days\": [{\"label\": \"امروز\", \"condition\": \"sunny\", \"temp\": 24, \"has_temp\": true, \"low\": 14, \"high\": 26, \"has_range\": true, \"humidity\": 40, \"wind_kmh\": 12, \"precip_pct\": 10}, {\"label\": \"فردا\", \"condition\": \"rain\", \"temp\": 18, \"has_temp\": true, \"low\": 11, \"high\": 20, \"has_range\": true, \"precip_pct\": 70}], \"news\": [{\"title\": \"هوای صاف در راه است\", \"source\": \"خبرگزاری شما\"}]}".into()),
            wcards_lines: Vec::new(),
            famarch_action: std::env::var("ALI_STUDIO_FAMILY_ARCHIVE_ACTION").unwrap_or_else(|_| "full".into()),
            famarch_source: std::env::var("ALI_STUDIO_FAMILY_ARCHIVE_SOURCE").unwrap_or_default(),
            famarch_output: std::env::var("ALI_STUDIO_FAMILY_ARCHIVE_OUTPUT").unwrap_or_else(|_| "ali-studio-family-archive.mp4".into()),
            famarch_spec: std::env::var("ALI_STUDIO_FAMILY_ARCHIVE_SPEC").unwrap_or_else(|_| "{\"action\": \"full\", \"title\": \"آلبوم خانواده\", \"restore\": true, \"photos\": []}".into()),
            famarch_lines: Vec::new(),
            codetut_action: std::env::var("ALI_STUDIO_CODE_TUTORIAL_ACTION").unwrap_or_else(|_| "full".into()),
            codetut_output: std::env::var("ALI_STUDIO_CODE_TUTORIAL_OUTPUT").unwrap_or_else(|_| "ali-studio-code-tutorial.mp4".into()),
            codetut_spec: std::env::var("ALI_STUDIO_CODE_TUTORIAL_SPEC").unwrap_or_else(|_| "{\"action\": \"full\", \"title\": \"main.rs\", \"language\": \"rust\", \"code\": \"fn main() {\\n    let name = \\\"Ali Studio\\\";\\n    println!(\\\"سلام {name}\\\");\\n}\", \"highlight_lines\": [3], \"terminal\": [{\"text\": \"cargo run\", \"kind\": \"command\"}, {\"text\": \"سلام Ali Studio\", \"kind\": \"success\"}]}".into()),
            codetut_lines: Vec::new(),
            fin_action: std::env::var("ALI_STUDIO_FINANCE_ACTION").unwrap_or_else(|_| "full".into()),
            fin_output: std::env::var("ALI_STUDIO_FINANCE_OUTPUT").unwrap_or_else(|_| "ali-studio-finance.mp4".into()),
            fin_spec: std::env::var("ALI_STUDIO_FINANCE_SPEC").unwrap_or_else(|_| "{\"action\": \"full\", \"title\": \"پرتفوی من\", \"assets\": [{\"symbol\": \"ALI\", \"name\": \"نمونه\", \"points\": [100, 104, 102, 110, 118], \"value\": 5900, \"currency\": \"USD\"}, {\"symbol\": \"STD\", \"points\": [50, 48, 52, 55], \"value\": 2200, \"currency\": \"USD\"}]}".into()),
            fin_lines: Vec::new(),
            health_action: std::env::var("ALI_STUDIO_HEALTH_ACTION").unwrap_or_else(|_| "full".into()),
            health_output: std::env::var("ALI_STUDIO_HEALTH_OUTPUT").unwrap_or_else(|_| "ali-studio-health.mp4".into()),
            health_spec: std::env::var("ALI_STUDIO_HEALTH_SPEC").unwrap_or_else(|_| "{\"action\": \"full\", \"title\": \"هفته من\", \"metrics\": [{\"name\": \"گام\", \"unit\": \"steps\", \"points\": [5200, 6100, 4800, 7200, 8000, 6600, 9100], \"goal\": 8000}, {\"name\": \"خواب\", \"unit\": \"h\", \"points\": [6, 7, 6, 8, 7, 8, 7], \"goal\": 8}], \"meditation_s\": 300, \"bell_every_s\": 60, \"cycles\": 3}".into()),
            health_lines: Vec::new(),
            vbg_action: std::env::var("ALI_STUDIO_VIRTUAL_BG_ACTION").unwrap_or_else(|_| "full".into()),
            vbg_output: std::env::var("ALI_STUDIO_VIRTUAL_BG_OUTPUT").unwrap_or_else(|_| "ali-studio-virtual-bg.mp4".into()),
            vbg_spec: std::env::var("ALI_STUDIO_VIRTUAL_BG_SPEC").unwrap_or_else(|_| "{\"action\": \"full\", \"source\": \"green.mp4\", \"plate_path\": \"plate.jpg\", \"relight\": \"warm\", \"blur_sigma\": 14}".into()),
            vbg_lines: Vec::new(),
            pspin_action: std::env::var("ALI_STUDIO_PRODUCT_SPIN_ACTION").unwrap_or_else(|_| "full".into()),
            pspin_output: std::env::var("ALI_STUDIO_PRODUCT_SPIN_OUTPUT").unwrap_or_else(|_| "ali-studio-product-spin.mp4".into()),
            pspin_spec: std::env::var("ALI_STUDIO_PRODUCT_SPIN_SPEC").unwrap_or_else(|_| "{\"action\": \"full\", \"product_name\": \"هدفون نمونه\", \"price\": \"$129\", \"frames\": [], \"chapters\": [{\"title\": \"باز کردن جعبه\"}], \"specs\": [{\"name\": \"باتری\", \"value\": \"40h\"}]}".into()),
            pspin_lines: Vec::new(),
            epromo_action: std::env::var("ALI_STUDIO_EVENT_PROMO_ACTION").unwrap_or_else(|_| "full".into()),
            epromo_output: std::env::var("ALI_STUDIO_EVENT_PROMO_OUTPUT").unwrap_or_else(|_| "ali-studio-event-promo.mp4".into()),
            epromo_spec: std::env::var("ALI_STUDIO_EVENT_PROMO_SPEC").unwrap_or_else(|_| "{\"action\": \"full\", \"event_name\": \"همایش نمونه\", \"date_text\": \"1405/01/15\", \"venue\": \"کابل\", \"countdown_s\": 90061, \"tickets\": [{\"name\": \"عمومی\", \"price\": \"$20\"}, {\"name\": \"ویژه\", \"price\": \"$50\", \"featured\": true}], \"schedule\": [{\"time\": \"09:00\", \"title\": \"آغاز\"}]}".into()),
            epromo_lines: Vec::new(),
            tx,
            rx,
        };
        if std::env::var("ALI_STUDIO_NODES_DEMO").map(|v| v == "1").unwrap_or(false) {
            app.node_graph = app.node_demo_graph();
            app.node_selected = Some("eq".into());
            app.node_sync_params();
            app.node_status.insert("src".into(), "source".into());
            app.node_zoom = 0.72;
        }
        if std::env::var("ALI_STUDIO_SEQ").is_ok() {
            app.do_open_sequence();
        }
        if std::env::var("ALI_STUDIO_DRAG").is_ok() {
            // Screenshot seed: drag ghost + snap line on clip (0,0).
            // ALI_STUDIO_DRAG=cross seeds a cross-track ghost.
            let cross = std::env::var("ALI_STUDIO_DRAG").as_deref() == Ok("cross");
            app.tl_drag = Some(DragState {
                track: 0, item: 0, zone: 0, start_frame: 75,
                clip_start: 0, clip_dur: 150, current_frame: 165,
                snapped: Some(90),
                target_track: if cross { 1 } else { 0 },
                mode: 0,
            });
        }
        app
    }
    fn emit(&mut self, cmd: Command) {
        self.log.push(cmd.log_line());
        if self.source_path.trim().is_empty()
            && !matches!(cmd, Command::Cancel | Command::RunShape { .. }
                | Command::RunBatch { .. } | Command::RunPlugin { .. }
                | Command::Capture { .. } | Command::CaptureDevices
                | Command::CapturePreview { .. }
                | Command::SmartLocal { .. } | Command::Render3d { .. }
                | Command::RenderVfx { .. } | Command::AudioSynth { .. }
                | Command::Photo { .. } | Command::Social { .. } | Command::Qc { .. }
                | Command::Archive { .. } | Command::DrawAnim { .. }
                | Command::Grade { .. } | Command::Restore { .. } | Command::Video360 { .. }
                | Command::Tracker { .. } | Command::ObjectRemove { .. } | Command::GreenScreen { .. }
                | Command::Hdr { .. } | Command::Retime { .. } | Command::Scale { .. }
                | Command::Podcast { .. } | Command::Tutorial { .. } | Command::Dataviz { .. }
                | Command::MapRoute { .. } | Command::LyricVideo { .. } | Command::Sports { .. }
                | Command::Whiteboard { .. } | Command::Meme { .. } | Command::Tour { .. }
                | Command::Event { .. } | Command::News { .. } | Command::Education { .. }
                | Command::Gaming { .. } | Command::Cooking { .. } | Command::Fitness { .. }
                | Command::SubtitleEdit { .. } | Command::ColorMatch { .. }
                | Command::ExportFarm { .. } | Command::Privacy { .. }
                | Command::Visualizer { .. } | Command::IntroOutro { .. }
                | Command::StopMotion { .. } | Command::Timelapse { .. }
                | Command::DocScan { .. } | Command::MusicVideo { .. }
                | Command::Interview { .. } | Command::TravelVlog { .. }
                | Command::AnimStudio { .. } | Command::Comic { .. }
                | Command::Audiobook { .. } | Command::LiveStream { .. }
                | Command::Repair { .. } | Command::Library { .. }
                | Command::Presentation { .. } | Command::KidsStory { .. }
                | Command::AdProduct { .. } | Command::Documentary { .. }
                | Command::MusicPractice { .. } | Command::Language { .. } | Command::ShopLive { .. } | Command::Sermon { .. } | Command::SecurityCam { .. } | Command::KaraokeParty { .. } | Command::WeatherCards { .. } | Command::FamilyArchive { .. } | Command::CodeTutorial { .. } | Command::Finance { .. } | Command::Health { .. } | Command::VirtualBg { .. } | Command::ProductSpin { .. } | Command::EventPromo { .. })
        {
            self.log.push("[input] source path is empty — enter a real media file first".into());
            return;
        }
        if matches!(cmd, Command::RunPipeline { .. } | Command::RunBatch { .. }
            | Command::Capture { .. } | Command::ExportFarm { .. }) {
            self.cancel = ali_studio::new_cancel_flag();
        }
        self.busy = true;
        worker::spawn(cmd, self.tx.clone(), self.cancel.clone());
    }
    /// Perf/cache: background job with Jobs-tab tracking. The UI
    /// thread never blocks; at most worker::MAX_BG_JOBS run at
    /// once, the rest show Queued.
    fn spawn_bg(&mut self, cmd: Command) {
        let id = self.next_job_id;
        self.next_job_id += 1;
        self.jobs.push(JobRow {
            id,
            label: cmd.log_line(),
            state: worker::JobState::Queued,
            percent: None,
            note: String::new(),
        });
        if self.jobs.len() > 50 {
            self.jobs.drain(..self.jobs.len() - 50);
        }
        worker::spawn_job(id, cmd, self.tx.clone(), self.cancel.clone());
    }
    fn drain_worker(&mut self, ctx: &egui::Context) {
        let mut any = false;
        while let Ok(ev) = self.rx.try_recv() {
            any = true;
            match ev {
                WorkerEvent::Frame { seq, w, h, rgba } => {
                    if seq == self.preview_seq {
                        let img = egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba);
                        self.preview = Some(ctx.load_texture("preview", img, egui::TextureOptions::LINEAR));
                    }
                }
                WorkerEvent::Log(line) => self.log.push(line),
                WorkerEvent::JobProgress { id, label, state, percent, note } => {
                    match self.jobs.iter_mut().find(|j| j.id == id) {
                        Some(j) => {
                            j.label = label;
                            j.state = state;
                            if percent.is_some() {
                                j.percent = percent;
                            }
                            if !note.is_empty() {
                                j.note = note;
                            }
                        }
                        None => self.jobs.push(JobRow {
                            id, label, state, percent, note,
                        }),
                    }
                }
                WorkerEvent::MediaImported { item, thumb } => {
                    if let Some((w, h, rgba)) = thumb {
                        let img = egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba);
                        self.thumbs.insert(
                            item.path.clone(),
                            ctx.load_texture(
                                format!("thumb-{}", item.path), img,
                                egui::TextureOptions::LINEAR),
                        );
                    }
                    let path = item.path.clone();
                    let has_audio = item.has_audio;
                    // First real import replaces demo placeholders.
                    self.media.retain(|m| !m.path.starts_with("media/"));
                    let ui_item = MediaItem::from_core(&item);
                    if let Some(slot) = self.media.iter_mut().find(|m| m.path == path) {
                        *slot = ui_item;
                    } else {
                        self.media.push(ui_item);
                    }
                    self.selected_media = self.media.iter().position(|m| m.path == path);
                    if self.source_path.trim().is_empty() {
                        self.source_path = path.clone();
                        self.preview_frame_requested = -1;
                    }
                    if std::env::var("ALI_STUDIO_IMPORT_ADD").is_ok() {
                        self.add_selected_to_timeline();
                    }
                    if has_audio && !self.waveforms.contains_key(&path) {
                        self.spawn_bg(
                            Command::Waveform { path, buckets: 512 });
                    }
                }
                WorkerEvent::ProxyDone { path, proxy_path } => {
                    if let Some(m) = self.media.iter_mut().find(|m| m.path == path) {
                        m.proxy_path = Some(proxy_path);
                    }
                }
                WorkerEvent::WaveformDone { path, waveform } => {
                    self.waveforms.insert(path, waveform);
                }
                WorkerEvent::ScopesDone { stats, images } => {
                    self.scope_stats = stats;
                    self.scope_textures = images
                        .into_iter()
                        .map(|(label, w, h, rgba)| {
                            let img = egui::ColorImage::from_rgba_unmultiplied(
                                [w, h], &rgba);
                            let tex = ctx.load_texture(
                                format!("scope-{label}"), img,
                                egui::TextureOptions::LINEAR);
                            (label, tex)
                        })
                        .collect();
                }
                WorkerEvent::MulticamSyncDone { offset_ms, correlation } => {
                    self.sync_note = format!(
                        "offset {offset_ms} ms · correlation {correlation:.2}");
                }
                WorkerEvent::BeatsDone { beats_ms, bpm } => {
                    let before = self.project.clone();
                    let added = ali_studio::color_audio::beats_to_markers(
                        &mut self.project, &beats_ms);
                    if added > 0 {
                        self.undo.push_before(before);
                        self.autosave();
                    }
                    self.beats_note = format!(
                        "{} beat(s){} · {added} cut marker(s) on timeline",
                        beats_ms.len(),
                        bpm.map(|b| format!(" · ~{b:.0} BPM")).unwrap_or_default());
                    self.log.push(format!("beats → markers: {}", self.beats_note));
                }
                WorkerEvent::CaptureDone { path } => {
                    self.log.push(format!("capture done → {path}; importing to media bin"));
                    self.import_paths(vec![path]);
                }
                WorkerEvent::CaptureDevicesDone { lines } => {
                    self.cap_devices = lines;
                }
                WorkerEvent::SmartDone { lines, chapters } => {
                    for line in &lines {
                        self.log.push(format!("smart: {line}"));
                    }
                    self.smart_lines = lines;
                    if !chapters.is_empty() {
                        let before = self.project.clone();
                        let fps = self.project.timeline.fps.max(1) as u64;
                        let mut added = 0;
                        for (start_ms, title) in &chapters {
                            let frame = (start_ms * fps) / 1000;
                            if ali_studio::media::add_marker(
                                &mut self.project, frame as i64, title,
                            ).is_ok() {
                                added += 1;
                            }
                        }
                        if added > 0 {
                            self.undo.push_before(before);
                            self.autosave();
                            self.log.push(format!(
                                "smart: {added} chapter marker(s) on timeline"));
                        }
                    }
                }
                WorkerEvent::ThreeDDone { lines, output } => {
                    for line in &lines {
                        self.log.push(format!("3d: {line}"));
                    }
                    self.d3_lines = lines;
                    self.import_paths(vec![output]);
                }
                WorkerEvent::VfxDone { lines, output } => {
                    for line in &lines {
                        self.log.push(format!("vfx: {line}"));
                    }
                    self.vfx_lines = lines;
                    self.import_paths(vec![output]);
                }
                WorkerEvent::AudioSynthDone { lines, output } => {
                    for line in &lines {
                        self.log.push(format!("audio: {line}"));
                    }
                    self.audio_lines = lines;
                    self.import_paths(vec![output]);
                }
                WorkerEvent::PhotoDone { lines, output } => {
                    for line in &lines {
                        self.log.push(format!("photo: {line}"));
                    }
                    self.photo_lines = lines;
                    self.import_paths(vec![output]);
                }
                WorkerEvent::SocialDone { lines, output } => {
                    for line in &lines {
                        self.log.push(format!("social: {line}"));
                    }
                    self.social_lines = lines;
                    if !output.is_empty()
                        && [".mp4", ".mov", ".mkv", ".png", ".jpg"]
                            .iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::GradeDone { lines, output } => {
                    for line in &lines {
                        self.log.push(format!("grade: {line}"));
                    }
                    self.grade_lines = lines;
                    if !output.is_empty()
                        && [".mp4", ".mov", ".mkv", ".png", ".jpg"]
                            .iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::RestoreDone { lines, output } => {
                    for line in &lines {
                        self.log.push(format!("restore: {line}"));
                    }
                    self.restore_lines = lines;
                    if !output.is_empty()
                        && [".mp4", ".mov", ".mkv", ".wav", ".mp3"]
                            .iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::Video360Done { lines, output } => {
                    for line in &lines {
                        self.log.push(format!("360: {line}"));
                    }
                    self.v360_lines = lines;
                    if !output.is_empty()
                        && [".mp4", ".mov", ".mkv", ".png", ".jpg"]
                            .iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::TrackerDone { lines, output } => {
                    for line in &lines {
                        self.log.push(format!("tracker: {line}"));
                    }
                    self.trk_lines = lines;
                    if !output.is_empty()
                        && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::ObjectRemoveDone { lines, output } => {
                    for line in &lines {
                        self.log.push(format!("remove: {line}"));
                    }
                    self.rm_lines = lines;
                    if !output.is_empty()
                        && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::GreenScreenDone { lines, output } => {
                    for line in &lines {
                        self.log.push(format!("green-screen: {line}"));
                    }
                    self.gs_lines = lines;
                    if !output.is_empty()
                        && [".mp4", ".mov", ".mkv", ".png"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::HdrDone { lines, output } => {
                    for line in &lines {
                        self.log.push(format!("hdr: {line}"));
                    }
                    self.hdr_lines = lines;
                    if !output.is_empty()
                        && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::RetimeDone { lines, output } => {
                    for line in &lines {
                        self.log.push(format!("retime: {line}"));
                    }
                    self.rt_lines = lines;
                    if !output.is_empty()
                        && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::ScaleDone { lines, output } => {
                    for line in &lines {
                        self.log.push(format!("scale: {line}"));
                    }
                    self.sc_lines = lines;
                    if !output.is_empty()
                        && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::PodcastDone { lines, output } => {
                    for line in &lines {
                        self.log.push(format!("podcast: {line}"));
                    }
                    self.pod_lines = lines;
                    if !output.is_empty()
                        && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::TutorialDone { lines, output } => {
                    for line in &lines {
                        self.log.push(format!("tutorial: {line}"));
                    }
                    self.tut_lines = lines;
                    if !output.is_empty()
                        && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::DatavizDone { lines, output } => {
                    for line in &lines {
                        self.log.push(format!("dataviz: {line}"));
                    }
                    self.dv_lines = lines;
                    if !output.is_empty()
                        && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::MapRouteDone { lines, output } => {
                    for line in &lines {
                        self.log.push(format!("map-route: {line}"));
                    }
                    self.mp_lines = lines;
                    if !output.is_empty()
                        && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::LyricVideoDone { lines, output } => {
                    for line in &lines {
                        self.log.push(format!("lyric-video: {line}"));
                    }
                    self.lyr_lines = lines;
                    if !output.is_empty()
                        && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::SportsDone { lines, output } => {
                    for line in &lines {
                        self.log.push(format!("sports: {line}"));
                    }
                    self.sp_lines = lines;
                    if !output.is_empty()
                        && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::WhiteboardDone { lines, output } => {
                    for line in &lines {
                        self.log.push(format!("whiteboard: {line}"));
                    }
                    self.wb_lines = lines;
                    if !output.is_empty()
                        && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::MemeDone { lines, output } => {
                    for line in &lines {
                        self.log.push(format!("meme: {line}"));
                    }
                    self.meme_lines = lines;
                    if !output.is_empty()
                        && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::TourDone { lines, output } => {
                    for line in &lines {
                        self.log.push(format!("tour: {line}"));
                    }
                    self.tour_lines = lines;
                    if !output.is_empty()
                        && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::EventDone { lines, output } => {
                    for line in &lines { self.log.push(format!("event: {line}")); }
                    self.ev_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::NewsDone { lines, output } => {
                    for line in &lines { self.log.push(format!("news: {line}")); }
                    self.news_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::EducationDone { lines, output } => {
                    for line in &lines { self.log.push(format!("education: {line}")); }
                    self.edu_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::GamingDone { lines, output } => {
                    for line in &lines { self.log.push(format!("gaming: {line}")); }
                    self.game_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::CookingDone { lines, output } => {
                    for line in &lines { self.log.push(format!("cooking: {line}")); }
                    self.cook_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::FitnessDone { lines, output } => {
                    for line in &lines { self.log.push(format!("fitness: {line}")); }
                    self.fit_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::SubtitleDone { lines, cues, output } => {
                    for line in &lines { self.log.push(format!("subtitle-edit: {line}")); }
                    self.sub_lines = lines;
                    if !cues.is_empty() {
                        self.sub_cues = cues;
                        self.sub_selected = self.sub_selected.min(self.sub_cues.len() - 1);
                    }
                    if !output.is_empty() { self.sub_output = output; }
                }
                WorkerEvent::ColorMatchDone { lines, output } => {
                    for line in &lines { self.log.push(format!("color-match: {line}")); }
                    self.cm_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::ExportFarmDone { lines, outputs } => {
                    for line in &lines { self.log.push(format!("export-farm: {line}")); }
                    self.farm_lines = lines;
                    if !outputs.is_empty() { self.import_paths(outputs); }
                }
                WorkerEvent::PrivacyDone { lines, output } => {
                    for line in &lines { self.log.push(format!("privacy: {line}")); }
                    self.priv_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::VisualizerDone { lines, output } => {
                    for line in &lines { self.log.push(format!("visualizer: {line}")); }
                    self.viz_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::IntroOutroDone { lines, output } => {
                    for line in &lines { self.log.push(format!("intro-outro: {line}")); }
                    self.intro_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::StopMotionDone { lines, output } => {
                    for line in &lines { self.log.push(format!("stopmotion: {line}")); }
                    self.sm_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::TimelapseDone { lines, output } => {
                    for line in &lines { self.log.push(format!("timelapse: {line}")); }
                    self.tl_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv", ".png"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::DocScanDone { lines, output } => {
                    for line in &lines { self.log.push(format!("docscan: {line}")); }
                    self.doc_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }

                WorkerEvent::MusicVideoDone { lines, output } => {
                    for line in &lines { self.log.push(format!("music-video: {line}")); }
                    self.mv_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::InterviewDone { lines, output } => {
                    for line in &lines { self.log.push(format!("interview: {line}")); }
                    self.iv_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::TravelVlogDone { lines, output } => {
                    for line in &lines { self.log.push(format!("travel-vlog: {line}")); }
                    self.tv_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::AnimStudioDone { lines, output } => {
                    for line in &lines { self.log.push(format!("anim-studio: {line}")); }
                    self.anim_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::ComicDone { lines, output } => {
                    for line in &lines { self.log.push(format!("comic: {line}")); }
                    self.comic_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::AudiobookDone { lines, output } => {
                    for line in &lines { self.log.push(format!("audiobook: {line}")); }
                    self.book_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::LiveStreamDone { lines, output } => {
                    for line in &lines { self.log.push(format!("live-stream: {line}")); }
                    self.live_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::RepairDone { lines, output } => {
                    for line in &lines { self.log.push(format!("repair: {line}")); }
                    self.repair_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::LibraryDone { lines, output } => {
                    for line in &lines { self.log.push(format!("library: {line}")); }
                    self.lib_lines = lines;
                    let _ = output;
                }
                WorkerEvent::PresentationDone { lines, output } => {
                    for line in &lines { self.log.push(format!("presentation: {line}")); }
                    self.pres_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::KidsStoryDone { lines, output } => {
                    for line in &lines { self.log.push(format!("kids-story: {line}")); }
                    self.kids_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::AdProductDone { lines, output } => {
                    for line in &lines { self.log.push(format!("ad-product: {line}")); }
                    self.ad_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::DocumentaryDone { lines, output } => {
                    for line in &lines { self.log.push(format!("documentary: {line}")); }
                    self.docu_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::MusicPracticeDone { lines, output } => {
                    for line in &lines { self.log.push(format!("music-practice: {line}")); }
                    self.mprac_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::LanguageDone { lines, output } => {
                    for line in &lines { self.log.push(format!("language: {line}")); }
                    self.lang_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::ShopLiveDone { lines, output } => {
                    for line in &lines { self.log.push(format!("shop-live: {line}")); }
                    self.shop_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::SermonDone { lines, output } => {
                    for line in &lines { self.log.push(format!("sermon: {line}")); }
                    self.sermon_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::SecurityCamDone { lines, output } => {
                    for line in &lines { self.log.push(format!("security-cam: {line}")); }
                    self.seccam_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::KaraokePartyDone { lines, output } => {
                    for line in &lines { self.log.push(format!("karaoke-party: {line}")); }
                    self.kparty_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::WeatherCardsDone { lines, output } => {
                    for line in &lines { self.log.push(format!("weather-cards: {line}")); }
                    self.wcards_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::FamilyArchiveDone { lines, output } => {
                    for line in &lines { self.log.push(format!("family-archive: {line}")); }
                    self.famarch_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::CodeTutorialDone { lines, output } => {
                    for line in &lines { self.log.push(format!("code-tutorial: {line}")); }
                    self.codetut_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::FinanceDone { lines, output } => {
                    for line in &lines { self.log.push(format!("finance: {line}")); }
                    self.fin_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::HealthDone { lines, output } => {
                    for line in &lines { self.log.push(format!("health: {line}")); }
                    self.health_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::VirtualBgDone { lines, output } => {
                    for line in &lines { self.log.push(format!("virtual-bg: {line}")); }
                    self.vbg_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::ProductSpinDone { lines, output } => {
                    for line in &lines { self.log.push(format!("product-spin: {line}")); }
                    self.pspin_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::EventPromoDone { lines, output } => {
                    for line in &lines { self.log.push(format!("event-promo: {line}")); }
                    self.epromo_lines = lines;
                    if !output.is_empty() && [".mp4", ".mov", ".mkv"].iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::QcDone { lines } => {
                    for line in &lines {
                        self.log.push(format!("qc: {line}"));
                    }
                    self.qc_lines = lines;
                }
                WorkerEvent::ArchiveDone { lines } => {
                    for line in &lines {
                        self.log.push(format!("archive: {line}"));
                    }
                    self.archive_lines = lines;
                }
                WorkerEvent::ScriptDone { lines, project } => {
                    for line in &lines {
                        self.log.push(format!("script: {line}"));
                    }
                    self.script_lines = lines;
                    if let Some(ap) = project {
                        let before = self.project.clone();
                        self.undo.push_before(before);
                        self.project = ap.project.clone();
                        self.node_graph = ap.node_graph.clone();
                        self.comments = ap.comments.clone();
                        self.autosave();
                        self.log.push("script: applied (undo snapshot pushed)".into());
                    }
                }
                WorkerEvent::NodeGraphDone { lines, statuses, outputs } => {
                    for line in &lines {
                        self.log.push(format!("nodes: {line}"));
                    }
                    self.node_lines = lines;
                    self.node_status = statuses.into_iter().collect();
                    if !outputs.is_empty() {
                        self.import_paths(outputs);
                    }
                }
                WorkerEvent::DrawDone { lines, output } => {
                    for line in &lines {
                        self.log.push(format!("draw: {line}"));
                    }
                    self.draw_lines = lines;
                    if !output.is_empty()
                        && [".mp4", ".mov", ".mkv", ".png", ".jpg"]
                            .iter().any(|e| output.ends_with(e)) {
                        self.import_paths(vec![output]);
                    }
                }
                WorkerEvent::Stage { id, running, ok, note } => {
                    if let Some(s) = self.stages.iter_mut().find(|s| s.id == id) {
                        s.state = if running {
                            StageState::Running
                        } else if ok {
                            StageState::Done
                        } else {
                            StageState::Refused
                        };
                        s.progress = if running { 0.5 } else { 1.0 };
                        s.decision = note;
                    }
                }
                WorkerEvent::Done(note) => {
                    self.busy = false;
                    self.toasts.push((note.clone(), false, std::time::Instant::now()));
                    self.log.push(format!("[ok] {note}"));
                }
                WorkerEvent::Failed(note) => {
                    self.busy = false;
                    self.toasts.push((note.clone(), true, std::time::Instant::now()));
                    self.log.push(format!("[x] {note}"));
                }
            }
        }
        if any || self.busy {
            ctx.request_repaint();
        }
        if self.log.len() > 400 {
            self.log.drain(..self.log.len() - 400);
        }
    }
    fn timecode(&self) -> String {
        let fps = (self.project.timeline.fps as i64).max(1);
        let f = self.playhead_frame;
        format!(
            "{:02}:{:02}:{:02}:{:02}",
            f / fps / 3600,
            (f / fps / 60) % 60,
            (f / fps) % 60,
            f % fps
        )
    }


    fn do_split(&mut self) {
        let Some((t, i)) = self.selected_clip else {
            self.log.push("[input] split: no clip selected".into());
            return;
        };
        let mut pos = 0i64;
        let mut off = 0i64;
        let mut speed = 1.0f64;
        if let Some(track) = self.project.timeline.tracks.get(t) {
            for (idx, item) in track.items.iter().enumerate() {
                if idx == i {
                    off = self.playhead_frame - pos;
                    if let TimelineItem::Clip(c) = item {
                        speed = c.speed;
                    }
                }
                pos += item.duration_frames();
            }
        }
        // Playhead offset is in effective frames; split_clip takes
        // source frames (speed 2.0 halves effective duration).
        let src_off = (off as f64 * speed).round() as i64;
        let before = self.project.clone();
        match ali_studio::timeline_edit::split_clip(&mut self.project, t, i, src_off) {
            Ok(r) => {
                self.undo.push_before(before);
                self.autosave();
                self.log.push(format!("split clip ({t},{i}) at +{src_off} source frames -> right item {r}"));
            }
            Err(e) => self.log.push(format!("[input] split refused: {e}")),
        }
    }
    fn do_trim(&mut self, head: i64, tail: i64) {
        let Some((t, i)) = self.selected_clip else {
            self.log.push("[input] trim: no clip selected".into());
            return;
        };
        let before = self.project.clone();
        match ali_studio::timeline_edit::trim_clip(&mut self.project, t, i, head, tail) {
            Ok(()) => {
                self.undo.push_before(before);
                self.autosave();
                self.log.push(format!("trim clip ({t},{i}) head={head}f tail={tail}f"));
            }
            Err(e) => self.log.push(format!("[input] trim refused: {e}")),
        }
    }
    fn do_roll(&mut self, delta: i64) {
        let Some((t, i)) = self.selected_clip else {
            self.log.push("[input] roll: no clip selected".into());
            return;
        };
        let before = self.project.clone();
        match ali_studio::timeline_edit::roll_trim(&mut self.project, t, i, delta) {
            Ok(()) => {
                self.undo.push_before(before);
                self.autosave();
                self.log.push(format!("roll edit point after clip ({t},{i}) by {delta}f"));
            }
            Err(e) => self.log.push(format!("[input] roll refused: {e}")),
        }
    }
    fn do_slip(&mut self, delta: i64) {
        let Some((t, i)) = self.selected_clip else {
            self.log.push("[input] slip: no clip selected".into());
            return;
        };
        let before = self.project.clone();
        match ali_studio::timeline_edit::slip_clip(&mut self.project, t, i, delta) {
            Ok(()) => {
                self.undo.push_before(before);
                self.autosave();
                self.log.push(format!("slip clip ({t},{i}) by {delta} source frames"));
            }
            Err(e) => self.log.push(format!("[input] slip refused: {e}")),
        }
    }
    /// Slider gesture undo: capture once at gesture start, push
    /// once at gesture end (never per frame).
    fn gesture_begin(&mut self) {
        if self.pending_undo.is_none() {
            self.pending_undo = Some(self.project.clone());
        }
    }
    fn gesture_end(&mut self, what: &str) {
        if let Some(before) = self.pending_undo.take() {
            self.undo.push_before(before);
            self.autosave();
            self.log.push(what.to_string());
        }
    }
    fn do_delete(&mut self, mode: ali_studio::timeline_edit::DeleteMode) {
        if self.multi_selected.len() > 1 {
            let sel: Vec<(usize, usize)> = self.multi_selected.iter().cloned().collect();
            let before = self.project.clone();
            match ali_studio::timeline_edit::delete_clips(&mut self.project, &sel, mode) {
                Ok(d) => {
                    self.undo.push_before(before);
                    self.autosave();
                    self.log.push(format!("deleted {} clip(s), {d}f {mode:?}", sel.len()));
                    self.selected_clip = None;
                    self.multi_selected.clear();
                }
                Err(e) => self.log.push(format!("[input] delete refused: {e}")),
            }
            return;
        }
        let Some((t, i)) = self.selected_clip else {
            self.log.push("[input] delete: no clip selected".into());
            return;
        };
        let before = self.project.clone();
        match ali_studio::timeline_edit::delete_clip_mode(&mut self.project, t, i, mode) {
            Ok(d) => {
                self.undo.push_before(before);
                self.autosave();
                self.log.push(format!("deleted clip ({t},{i}), {d}f {mode:?}"));
                self.selected_clip = None;
            }
            Err(e) => self.log.push(format!("[input] delete refused: {e}")),
        }
    }
    /// True main project even while editing a nested sequence
    /// (swap model): save/autosave/render must use this.
    fn project_snapshot(&self) -> Project {
        ali_studio::timeline_edit::project_snapshot(&self.project, &self.seq_stack)
    }
    fn do_group(&mut self, group: bool) {
        let sel: Vec<(usize, usize)> = self.multi_selected.iter().cloned().collect();
        let before = self.project.clone();
        let name = format!("group-{}", self.project.timeline.tracks.iter()
            .flat_map(|t| t.items.iter())
            .filter_map(|i| match i { TimelineItem::Clip(c) => c.group.clone(), _ => None })
            .collect::<std::collections::BTreeSet<_>>().len() + 1);
        let r = if group {
            ali_studio::timeline_edit::group_clips(&mut self.project, &sel, &name)
        } else {
            ali_studio::timeline_edit::ungroup_clips(&mut self.project, &sel)
        };
        match r {
            Ok(()) => {
                self.undo.push_before(before);
                self.autosave();
                self.log.push(format!("{} {} clip(s){}",
                    if group { "grouped" } else { "ungrouped" }, sel.len(),
                    if group { format!(" as {name}") } else { String::new() }));
            }
            Err(e) => self.log.push(format!("[input] group refused: {e}")),
        }
    }
    fn do_open_sequence(&mut self) {
        // Selected clip's sequence_ref, else first sequence clip.
        let mut name: Option<String> = None;
        if let Some((t, i)) = self.selected_clip {
            if let Some(TimelineItem::Clip(c)) = self.project.timeline.tracks
                .get(t).and_then(|tr| tr.items.get(i)) {
                name = c.sequence_ref.clone();
            }
        }
        if name.is_none() {
            for tr in &self.project.timeline.tracks {
                for it in &tr.items {
                    if let TimelineItem::Clip(c) = it {
                        if c.sequence_ref.is_some() { name = c.sequence_ref.clone(); }
                    }
                }
            }
        }
        let Some(name) = name else {
            self.log.push("[input] open sequence: no sequence clip (select a [SEQ] clip)".into());
            return;
        };
        match ali_studio::timeline_edit::enter_sequence(&mut self.project, &name) {
            Ok(session) => {
                self.seq_saved.push((self.playhead_frame, self.selected_clip));
                self.seq_stack.push(session);
                self.playhead_frame = 0;
                self.selected_clip = Some((0, 0));
                self.multi_selected = [(0, 0)].into_iter().collect();
                self.tl_scroll_frame = 0.0;
                self.undo = UndoStack::default();
                self.log.push(format!("sequence editor: opened {name:?} (edits apply to the sequence; save/render use the main project)"));
            }
            Err(e) => self.log.push(format!("[input] open sequence refused: {e}")),
        }
    }
    fn do_close_sequence(&mut self) {
        let Some(session) = self.seq_stack.pop() else { return };
        let name = session.name.clone();
        ali_studio::timeline_edit::exit_sequence(&mut self.project, session);
        if let Some((ph, sel)) = self.seq_saved.pop() {
            self.playhead_frame = ph;
            self.selected_clip = sel;
            self.multi_selected = sel.into_iter().collect();
        }
        self.tl_scroll_frame = 0.0;
        self.undo = UndoStack::default();
        self.autosave();
        self.log.push(format!("sequence editor: back from {name:?}"));
    }
    /// Commit a finished drag through core ops (one undo snapshot).
    fn commit_drag(&mut self, d: DragState) {
        let mode = if self.tl_ripple {
            ali_studio::timeline_edit::MoveMode::Insert
        } else {
            ali_studio::timeline_edit::MoveMode::Overwrite
        };
        let before = self.project.clone();
        let result: Result<String, ali_studio::VideoError> = (|| {
            // Slip: body drag shifts the source window only.
            if d.mode == 2 && d.zone == 0 {
                let delta = d.current_frame - d.start_frame;
                if delta == 0 { return Ok("drag: no move".into()); }
                let speed = match self.project.timeline.tracks[d.track].items.get(d.item) {
                    Some(TimelineItem::Clip(c)) => c.speed,
                    _ => 1.0,
                };
                let src_delta = (delta as f64 * speed).round() as i64;
                ali_studio::timeline_edit::slip_clip(
                    &mut self.project, d.track, d.item, src_delta)?;
                return Ok(format!("slip clip by {src_delta} source frames"));
            }
            // Roll: edge drag moves the edit point with the neighbour.
            if d.mode == 1 && d.zone != 0 {
                let (roll_item, delta) = if d.zone > 0 {
                    (d.item, d.current_frame - (d.clip_start + d.clip_dur))
                } else {
                    // Head edge: roll against the previous clip
                    // (skipping a transition); boundary moves by
                    // current - clip_start.
                    let items = &self.project.timeline.tracks[d.track].items;
                    let mut prev = d.item.checked_sub(1).ok_or_else(|| {
                        ali_studio::VideoError::InvalidInput(
                            "roll: no previous clip at the head edge".into())
                    })?;
                    if matches!(items.get(prev), Some(TimelineItem::Transition(_))) {
                        prev = prev.checked_sub(1).ok_or_else(|| {
                            ali_studio::VideoError::InvalidInput(
                                "roll: no previous clip at the head edge".into())
                        })?;
                    }
                    (prev, d.current_frame - d.clip_start)
                };
                if delta == 0 { return Ok("drag: no move".into()); }
                ali_studio::timeline_edit::roll_trim(
                    &mut self.project, d.track, roll_item, delta)?;
                return Ok(format!("roll edit point by {delta}f"));
            }
            if d.zone == 0 {
                let delta = d.current_frame - d.start_frame;
                if delta == 0 && d.target_track == d.track {
                    return Ok("drag: no move".into());
                }
                let sel: Vec<(usize, usize)> =
                    self.multi_selected.iter().cloned().collect();
                if sel.len() > 1 && sel.contains(&(d.track, d.item)) {
                    if d.target_track != d.track {
                        return Err(ali_studio::VideoError::InvalidInput(
                            "cross-track drag is single-clip only (multi-select stays on its tracks)".into()));
                    }
                    let pos = ali_studio::timeline_edit::move_clips(
                        &mut self.project, &sel, delta, mode)?;
                    self.multi_selected = pos.iter().cloned().collect();
                    self.selected_clip = pos.first().cloned();
                    Ok(format!("moved {} clip(s) by {delta}f ({mode:?})", sel.len()))
                } else {
                    let target = (d.clip_start + delta).max(0);
                    let pos = ali_studio::timeline_edit::move_clip(
                        &mut self.project, d.track, d.item, d.target_track, target, mode)?;
                    self.selected_clip = Some(pos);
                    self.multi_selected = [pos].into_iter().collect();
                    Ok(format!(
                        "moved clip to track {} frame {target} ({mode:?})",
                        d.target_track
                    ))
                }
            } else if d.zone < 0 {
                // Drag frames are effective; trim takes source frames.
                let speed = match self.project.timeline.tracks[d.track].items.get(d.item) {
                    Some(TimelineItem::Clip(c)) => c.speed,
                    _ => 1.0,
                };
                let head = ((d.current_frame - d.clip_start) as f64 * speed).round() as i64;
                ali_studio::timeline_edit::trim_clip_mode(
                    &mut self.project, d.track, d.item, head, 0, self.tl_ripple)?;
                Ok(format!("trim head {head}f (ripple={})", self.tl_ripple))
            } else {
                let speed = match self.project.timeline.tracks[d.track].items.get(d.item) {
                    Some(TimelineItem::Clip(c)) => c.speed,
                    _ => 1.0,
                };
                let tail = (((d.clip_start + d.clip_dur) - d.current_frame) as f64 * speed).round() as i64;
                ali_studio::timeline_edit::trim_clip_mode(
                    &mut self.project, d.track, d.item, 0, tail, self.tl_ripple)?;
                Ok(format!("trim tail {tail}f (ripple={})", self.tl_ripple))
            }
        })();
        match result {
            Ok(msg) => {
                if msg != "drag: no move" {
                    self.undo.push_before(before);
                    self.autosave();
                }
                self.log.push(msg);
            }
            Err(e) => self.log.push(format!("[input] drag refused: {e}")),
        }
    }
    fn do_toggle_clip_enabled(&mut self) {
        let Some((t, i)) = self.selected_clip else {
            self.log.push("[input] enable/disable: no clip selected".into());
            return;
        };
        if self.project.timeline.tracks.get(t).map(|tr| tr.locked).unwrap_or(false) {
            self.log.push("[input] enable/disable refused: track is locked".into());
            return;
        }
        let before = self.project.clone();
        if let Some(ali_studio::TimelineItem::Clip(c)) =
            self.project.timeline.tracks.get_mut(t).and_then(|tr| tr.items.get_mut(i))
        {
            c.enabled = !c.enabled;
            let state = if c.enabled { "enabled" } else { "disabled" };
            self.undo.push_before(before);
            self.autosave();
            self.log.push(format!("clip ({t},{i}) {state}"));
        }
    }
    fn do_toggle_mask(&mut self) {
        let Some((t, i)) = self.selected_clip else {
            self.log.push("[input] mask: no clip selected".into());
            return;
        };
        if self.project.timeline.tracks.get(t).map(|tr| tr.locked).unwrap_or(false) {
            self.log.push("[input] mask refused: track is locked".into());
            return;
        }
        let before = self.project.clone();
        if let Some(ali_studio::TimelineItem::Clip(c)) =
            self.project.timeline.tracks.get_mut(t).and_then(|tr| tr.items.get_mut(i))
        {
            c.mask = if c.mask.is_some() {
                None
            } else {
                Some(ali_studio::ClipMask {
                    shape: ali_studio::MaskShape::Ellipse,
                    x: 0.2, y: 0.15, w: 0.6, h: 0.7, feather: 0.05, invert: false,
                })
            };
            let state = if c.mask.is_some() { "mask added (ellipse, feather 0.05)" } else { "mask removed" };
            self.undo.push_before(before);
            self.autosave();
            self.log.push(format!("clip ({t},{i}) {state}"));
        }
    }
    fn do_add_adjustment(&mut self) {
        let before = self.project.clone();
        let fps = self.project.timeline.fps;
        let dur = self.project.timeline.duration_frames().max(fps as i64);
        let mut clip = ali_studio::Clip {
            name: "adjustment".into(),
            source_range: ali_studio::TimeRange {
                start: ali_studio::RationalTime { value: 0, rate: fps },
                duration: ali_studio::RationalTime { value: dur, rate: fps },
            },
            ..Default::default()
        };
        clip.metadata.insert(
            "real_effects".into(),
            serde_json::json!([{"kind": "eq", "brightness": 0.05, "saturation": 1.15}]),
        );
        self.project.timeline.tracks.push(ali_studio::Track {
            kind: TrackKind::Adjustment,
            name: "ADJ".into(),
            items: vec![TimelineItem::Clip(clip)],
            ..Default::default()
        });
        self.undo.push_before(before);
        self.autosave();
        self.log.push("adjustment layer added (eq brightness/saturation over composite)".into());
    }
    fn do_track_toggle(&mut self, track: usize, field: &str) {
        let before = self.project.clone();
        if let Some(tr) = self.project.timeline.tracks.get_mut(track) {
            let v = match field {
                "locked" => { tr.locked = !tr.locked; tr.locked }
                "muted" => { tr.muted = !tr.muted; tr.muted }
                "solo" => { tr.solo = !tr.solo; tr.solo }
                _ => { tr.hidden = !tr.hidden; tr.hidden }
            };
            self.undo.push_before(before);
            self.autosave();
            self.log.push(format!("track {track} {field}={v}"));
        }
    }
    fn do_undo(&mut self) {
        if !self.undo.can_undo() {
            self.log.push("[input] nothing to undo".into());
            return;
        }
        let current = std::mem::replace(
            &mut self.project,
            Project { name: String::new(), timeline: Default::default(), ..Default::default() },
        );
        match self.undo.undo(current) {
            Some(prev) => {
                self.project = prev;
                self.selected_clip = None;
                self.multi_selected.clear();
                self.autosave();
                self.log.push("undo".into());
            }
            None => {
                self.log.push("[input] nothing to undo".into());
            }
        }
    }
    fn do_redo(&mut self) {
        if !self.undo.can_redo() {
            self.log.push("[input] nothing to redo".into());
            return;
        }
        let current = std::mem::replace(
            &mut self.project,
            Project { name: String::new(), timeline: Default::default(), ..Default::default() },
        );
        if let Some(next) = self.undo.redo(current) {
            self.project = next;
            self.selected_clip = None;
            self.autosave();
            self.log.push("redo".into());
        }
    }
    fn current_ali_project(&self) -> ali_studio::project_file::AliProject {
        use ali_studio::project_file::{AliProject, MediaEntry};
        let mut ap = AliProject::new(self.project_snapshot());
        ap.media = self.media.iter().map(|m| MediaEntry {
            path: m.path.clone(),
            kind: m.kind.to_string(),
            duration_ms: Some((m.duration_s * 1000.0) as u64),
            detail: m.detail.clone(),
            proxy_path: m.proxy_path.clone(),
            thumbnail_path: m.thumbnail_path.clone(),
        }).collect();
        if !self.source_path.trim().is_empty()
            && !ap.media.iter().any(|m| m.path == self.source_path)
        {
            ap.media.push(MediaEntry {
                path: self.source_path.clone(), kind: "video".into(),
                duration_ms: None, detail: String::new(),
                ..Default::default()
            });
        }
        ap.pipeline.goal = "talking-head".into();
        ap.pipeline.preset = self.export_preset.clone();
        ap.pipeline.source_path = self.source_path.clone();
        ap.pipeline.srt_path = self.srt_path.clone();
        ap.pipeline.output_path = self.output_path.clone();
        ap.pipeline.work_dir = self.work_dir.clone();
        for st in &self.stages {
            ap.pipeline.stage_notes.insert(st.id.to_string(), st.decision.clone());
        }
        if let Some(name) = self.selected_shape {
            if let Ok(spec) = serde_json::from_str::<serde_json::Value>(&self.shape_spec) {
                if spec.is_object() {
                    ap.shape_specs.insert(name.to_string(), spec);
                }
            }
        }
        ap.comments = self.comments.clone();
        ap.node_graph = self.node_graph.clone();
        ap.ui.playhead_frame = self.playhead_frame;
        ap.ui.export_preset = self.export_preset.clone();
        ap.ui.selected_shape = self.selected_shape.map(|n| n.to_string());
        ap.ui.selected_clip = self.selected_clip;
        ap.ui.selected_clips = self.multi_selected.iter().cloned().collect();
        ap.ui.language = Some(self.settings.language.clone());
        ap.ui.theme = Some(self.settings.theme.clone());
        ap.ui.accent = Some(self.settings.accent.clone());
        ap
    }
    /// Titles-batch autosave: every successful timeline edit
    /// writes a recovery .aliproject (next to the project file,
    /// else in the work dir). Never overwrites the project itself.
    fn autosave(&mut self) {
        let path = if self.project_path.trim().is_empty() {
            format!("{}/ali-studio-recovery.aliproject", self.work_dir)
        } else {
            format!("{}.recovery.aliproject", self.project_path)
        };
        let ap = self.current_ali_project();
        match ap.save(std::path::Path::new(&path)) {
            Ok(()) => self.log.push(format!("autosave recovery: {path}")),
            Err(e) => self.log.push(format!("[input] autosave refused: {e}")),
        }
    }
    /// Media round: import files into the bin (probe + thumbnail
    /// on the worker; waveform follows automatically).
    fn import_paths(&mut self, paths: Vec<String>) {
        if paths.is_empty() {
            return;
        }
        self.log.push(format!("media → import {} file(s)", paths.len()));
        self.spawn_bg(
            Command::ImportMedia {
                paths,
                thumb_dir: format!("{}/thumbs", self.work_dir),
            },
        );
    }
    fn add_selected_to_timeline(&mut self) {
        let Some(i) = self.selected_media else {
            self.log.push("[input] add to timeline: no media selected".into());
            return;
        };
        let Some(m) = self.media.get(i).cloned() else { return };
        if m.missing() {
            self.log.push(format!(
                "[input] {} is missing on disk — relink first", m.path));
            return;
        }
        let before = self.project.clone();
        match ali_studio::media::add_to_timeline(&mut self.project, &m.to_core()) {
            Ok((t, idx)) => {
                self.undo.push_before(before);
                self.autosave();
                self.selected_clip = Some((t, idx));
                self.log.push(format!(
                    "added {} to track {t} item {idx} ({:.1}s)",
                    m.name, m.duration_s));
            }
            Err(e) => self.log.push(format!("[input] add refused: {e}")),
        }
    }
    fn relink_dialog(&mut self) {
        let Some(dir) = rfd::FileDialog::new().pick_folder() else { return };
        let mut entries: Vec<ali_studio::project_file::MediaEntry> = self
            .media
            .iter()
            .map(|m| m.to_core().to_entry())
            .collect();
        match ali_studio::media::relink_missing(&mut self.project, &mut entries, &dir) {
            Ok(rep) => {
                for (m, e) in self.media.iter_mut().zip(entries.iter()) {
                    m.path = e.path.clone();
                }
                self.log.push(format!(
                    "relink in {}: {} relinked, {} still missing{}",
                    dir.display(),
                    rep.relinked.len(),
                    rep.still_missing.len(),
                    if rep.still_missing.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", rep.still_missing.join(", "))
                    }
                ));
                self.autosave();
            }
            Err(e) => self.log.push(format!("[input] relink refused: {e}")),
        }
    }
    /// Source path honouring the proxy toggle, with its label.
    /// Preview and render both go through here so a proxy render
    /// is always labelled proxy-540p in the log.
    fn effective_source(&self) -> (String, &'static str) {
        if self.use_proxy {
            if let Some(m) = self
                .media
                .iter()
                .find(|m| m.path == self.source_path)
            {
                return m.to_core().resolve_source(true);
            }
        }
        (self.source_path.clone(), "original")
    }
    fn add_marker_here(&mut self) {
        let text = if self.marker_text.trim().is_empty() {
            format!("Chapter {}", self.project.timeline.markers.len() + 1)
        } else {
            self.marker_text.clone()
        };
        let before = self.project.clone();
        match ali_studio::media::add_marker(&mut self.project, self.playhead_frame, &text) {
            Ok(n) => {
                self.undo.push_before(before);
                self.autosave();
                self.log.push(format!(
                    "marker {n} at frame {} ({text})", self.playhead_frame));
                self.marker_text.clear();
            }
            Err(e) => self.log.push(format!("[input] marker refused: {e}")),
        }
    }
    fn refresh_batch_jobs(&mut self) {
        match ali_studio::batch::BatchQueue::load(std::path::Path::new(&self.batch_queue_path)) {
            Ok(q) => {
                self.batch_jobs = q.jobs.iter()
                    .map(|j| (j.id.clone(), j.kind.clone(), j.status.clone()))
                    .collect();
            }
            Err(_) => self.batch_jobs.clear(),
        }
    }

    /// Color/audio round tab: LUT, scopes, ducking, voice clean,
    /// loudness presets, multicam sync, beat markers.
    fn color_audio_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "color.title"));
        egui::ScrollArea::vertical()
            .id_salt("color_audio")
            .max_height(660.0)
            .show(ui, |ui| {
        self.color_audio_controls(ui);
            });
    }
    fn color_audio_controls(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new(tr(self.lang, "color.lut_path")).small().color(pal().muted));
        ui.text_edit_singleline(&mut self.lut_path);
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr(self.lang, "color.intensity")).small().color(pal().muted));
            ui.add(egui::Slider::new(&mut self.lut_intensity, 0.0..=1.0));
        });
        ui.horizontal(|ui| {
            if ui.button(tr(self.lang, "color.apply_lut")).clicked() {
                self.emit(Command::ApplyLut {
                    source: self.effective_source().0,
                    cube: self.lut_path.clone(),
                    output: "ali-studio-graded.mp4".into(),
                    intensity: self.lut_intensity as f64,
                });
            }
            if ui.button(tr(self.lang, "color.scopes")).clicked() {
                let fps = (self.project.timeline.fps as i64).max(1);
                let at_ms = (self.playhead_frame.max(0) * 1000 / fps) as u64;
                self.spawn_bg(
                    Command::Scopes {
                        source: self.effective_source().0,
                        at_ms,
                        out_dir: format!("{}/scopes", self.work_dir),
                    });
                self.log.push(format!("color → scopes @ {at_ms} ms"));
            }
        });
        if !self.scope_stats.is_empty() {
            ui.label(RichText::new(&self.scope_stats).small().color(pal().muted));
        }
        for (label, tex) in &self.scope_textures {
            ui.label(RichText::new(label).small().color(pal().muted));
            let size = tex.size_vec2();
            let scale = (280.0 / size.x.max(1.0)).min(1.0);
            ui.image((tex.id(), size * scale));
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr(self.lang, "color.loudness")).small().color(pal().muted));
            for (name, label) in [
                ("streaming", "-14 streaming"),
                ("podcast", "-16 podcast"),
                ("broadcast", "-23 broadcast"),
            ] {
                if ui.selectable_label(self.loudness_preset == name, label).clicked() {
                    self.settings.loudness_preset = name.to_string();
                    self.save_settings_now();
                }
            }
        });
        ui.label(RichText::new(tr(self.lang, "color.music_path")).small().color(pal().muted));
        ui.text_edit_singleline(&mut self.music_path);
        ui.horizontal(|ui| {
            if ui.button(tr(self.lang, "color.duck")).clicked() {
                self.emit(Command::Duck {
                    voice: self.effective_source().0,
                    music: self.music_path.clone(),
                    output: "ali-studio-ducked.m4a".into(),
                    loudness: self.loudness_preset.clone(),
                });
            }
            if ui.button(tr(self.lang, "color.voice_clean")).clicked() {
                self.emit(Command::VoiceClean {
                    source: self.effective_source().0,
                    output: "ali-studio-voice-clean.m4a".into(),
                    loudness: self.loudness_preset.clone(),
                });
            }
        });
        ui.separator();
        ui.label(RichText::new(tr(self.lang, "color.other_cam")).small().color(pal().muted));
        ui.text_edit_singleline(&mut self.other_cam_path);
        if ui.button(tr(self.lang, "color.sync")).clicked() {
            self.spawn_bg(
                Command::MulticamSync {
                    reference: self.effective_source().0,
                    other: self.other_cam_path.clone(),
                });
            self.log.push("multicam → sync by audio waveform".into());
        }
        if !self.sync_note.is_empty() {
            ui.label(RichText::new(&self.sync_note).small().color(pal().accent));
        }
        ui.separator();
        if ui.button(tr(self.lang, "color.beats_to_markers")).clicked() {
            self.spawn_bg(
                Command::Beats { source: self.effective_source().0 });
            self.log.push("audio → beats (onset-flux, deterministic)".into());
        }
        if !self.beats_note.is_empty() {
            ui.label(RichText::new(&self.beats_note).small().color(pal().accent));
        }
    }

    /// Mixer tab (mixer/keyframe round): per-track volume/pan
    /// sliders bound to core Track fields (persisted in project,
    /// applied in render), M/S/H toggles, master meter from
    /// measured waveform peaks at the playhead.
    fn mixer_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "mixer.title"));
        egui::ScrollArea::vertical()
            .id_salt("mixer")
            .max_height(660.0)
            .show(ui, |ui| {
                // Master meter first: measured peaks only.
                ui.label(RichText::new(tr(self.lang, "mixer.master"))
                    .small().color(pal().muted));
                match self.master_levels() {
                    Some((l_db, r_db)) => {
                        for (label, db) in [("L", l_db), ("R", r_db)] {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(label).monospace().small());
                                let frac = ((db + 60.0) / 60.0).clamp(0.0, 1.0) as f32;
                                ui.add(egui::ProgressBar::new(frac)
                                    .fill(if db > -3.0 { pal().red } else { pal().green })
                                    .desired_width(180.0)
                                    .desired_height(10.0));
                                ui.label(RichText::new(format!("{db:.1} dBFS"))
                                    .monospace().small().color(pal().muted));
                            });
                        }
                    }
                    None => {
                        ui.label(RichText::new(tr(self.lang, "mixer.no_peaks"))
                            .small().color(pal().muted));
                    }
                }
                ui.separator();
                // Collect slider intents; apply after the loop.
                enum Act {
                    Set(usize, f64, f64),
                    Toggle(usize, &'static str),
                    Reset(usize),
                    GestureEnd(String),
                }
                let mut acts: Vec<Act> = Vec::new();
                let mut any_track = false;
                for (idx, track) in self.project.timeline.tracks.iter().enumerate() {
                    if track.kind == TrackKind::Adjustment {
                        continue;
                    }
                    any_track = true;
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(disp(self.lang, &track.name))
                            .small().strong());
                        for (letter, field, on, show) in [
                            ("M", "muted", track.muted, track.kind == TrackKind::Audio),
                            ("S", "solo", track.solo, true),
                            ("H", "hidden", track.hidden, track.kind != TrackKind::Audio),
                        ] {
                            if show {
                                let btn = egui::Button::new(
                                    RichText::new(letter).small().color(
                                        if on { pal().accent } else { pal().muted }))
                                    .small();
                                if ui.add(btn).clicked() {
                                    acts.push(Act::Toggle(idx, field));
                                }
                            }
                        }
                        if ui.small_button(tr(self.lang, "mixer.reset")).clicked() {
                            acts.push(Act::Reset(idx));
                        }
                    });
                    let mut vol = track.volume_db as f32;
                    let mut pan = track.pan as f32;
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr(self.lang, "mixer.volume"))
                            .small().color(pal().muted));
                        let r = ui.add(egui::Slider::new(&mut vol, -60.0..=12.0)
                            .suffix(" dB").fixed_decimals(1));
                        if r.changed() {
                            acts.push(Act::Set(idx, vol as f64, pan as f64));
                        }
                        if r.drag_stopped() || r.lost_focus() {
                            acts.push(Act::GestureEnd(format!(
                                "mixer track {idx} volume {vol:.1} dB pan {pan:.2}")));
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr(self.lang, "mixer.pan"))
                            .small().color(pal().muted));
                        ui.label(RichText::new(tr(self.lang, "mixer.left"))
                            .small().color(pal().muted));
                        let r = ui.add(egui::Slider::new(&mut pan, -1.0..=1.0)
                            .fixed_decimals(2).show_value(true));
                        ui.label(RichText::new(tr(self.lang, "mixer.right"))
                            .small().color(pal().muted));
                        if r.changed() {
                            acts.push(Act::Set(idx, vol as f64, pan as f64));
                        }
                        if r.drag_stopped() || r.lost_focus() {
                            acts.push(Act::GestureEnd(format!(
                                "mixer track {idx} volume {vol:.1} dB pan {pan:.2}")));
                        }
                    });
                    ui.add_space(6.0);
                }
                if !any_track {
                    ui.label(RichText::new(tr(self.lang, "mixer.no_tracks"))
                        .small().color(pal().muted));
                }
                ui.label(RichText::new(tr(self.lang, "mixer.note"))
                    .small().color(pal().muted));
                for act in acts {
                    match act {
                        Act::Set(idx, vol, pan) => {
                            self.gesture_begin();
                            if let Some(tr_) = self.project.timeline.tracks.get_mut(idx) {
                                tr_.volume_db = vol.clamp(-60.0, 12.0);
                                tr_.pan = pan.clamp(-1.0, 1.0);
                            }
                        }
                        Act::Toggle(idx, field) => self.do_track_toggle(idx, field),
                        Act::Reset(idx) => {
                            let before = self.project.clone();
                            if let Some(tr_) = self.project.timeline.tracks.get_mut(idx) {
                                tr_.volume_db = 0.0;
                                tr_.pan = 0.0;
                            }
                            self.undo.push_before(before);
                            self.autosave();
                            self.log.push(format!("mixer track {idx} reset to 0 dB / centre"));
                        }
                        Act::GestureEnd(msg) => self.gesture_end(&msg),
                    }
                }
            });
    }

    /// Master L/R peak dBFS at the playhead from measured waveform
    /// buckets, through track gain/pan (power-summed). None when
    /// no clip under the playhead has measured peaks — never faked.
    fn master_levels(&self) -> Option<(f64, f64)> {
        let fps = self.project.timeline.fps.max(1) as f64;
        let any_solo_audio = self.project.timeline.tracks.iter()
            .any(|t| t.kind == TrackKind::Audio && t.solo && !t.items.is_empty());
        let any_solo_video = self.project.timeline.tracks.iter()
            .any(|t| t.kind == TrackKind::Video && t.solo && !t.items.is_empty());
        let (mut l_pow, mut r_pow, mut found) = (0.0f64, 0.0f64, false);
        for track in &self.project.timeline.tracks {
            let audible = match track.kind {
                TrackKind::Audio => !track.muted && (!any_solo_audio || track.solo),
                TrackKind::Video => !track.hidden && (!any_solo_video || track.solo),
                TrackKind::Adjustment => false,
            };
            if !audible {
                continue;
            }
            let mut pos = 0i64;
            for item in &track.items {
                let d = item.duration_frames();
                if let TimelineItem::Clip(c) = item {
                    if c.enabled
                        && self.playhead_frame >= pos
                        && self.playhead_frame < pos + d
                    {
                        if let Some(w) = self.waveforms
                            .get(&c.source.to_string_lossy().into_owned())
                        {
                            let local_s = (self.playhead_frame - pos) as f64 / fps;
                            let src_s = c.source_range.seconds_start()
                                + local_s * c.speed.max(0.01);
                            let total_s = w.duration_ms as f64 / 1000.0;
                            if total_s > 0.0 && !w.peaks.is_empty() {
                                let idx = ((src_s / total_s) * w.peaks.len() as f64)
                                    as usize;
                                let peak = w.peaks
                                    .get(idx.min(w.peaks.len() - 1))
                                    .cloned()
                                    .unwrap_or(0.0) as f64;
                                let clip_vol = if track.kind == TrackKind::Audio {
                                    c.metadata.get("volume")
                                        .and_then(|v| v.as_f64())
                                        .unwrap_or(0.5)
                                } else {
                                    1.0
                                };
                                let gain = clip_vol
                                    * 10f64.powf(track.volume_db / 20.0)
                                    / std::f64::consts::FRAC_1_SQRT_2;
                                let angle = (track.pan + 1.0)
                                    * std::f64::consts::FRAC_PI_4;
                                l_pow += (peak * gain * angle.cos()).powi(2);
                                r_pow += (peak * gain * angle.sin()).powi(2);
                                found = true;
                            }
                        }
                    }
                }
                pos += d;
            }
        }
        if !found {
            return None;
        }
        let db = |p: f64| {
            if p <= 0.0 { -60.0 } else { (10.0 * p.log10()).max(-60.0) }
        };
        Some((db(l_pow), db(r_pow)))
    }

    /// Keyframe editor tab: add/move/delete keys for the selected
    /// clip's brightness/zoom/opacity/volume keyframe effects,
    /// stored in metadata real_effects (rendered by core).
    fn keyframe_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "kf.title"));
        egui::ScrollArea::vertical()
            .id_salt("keyframes")
            .max_height(660.0)
            .show(ui, |ui| {
                // Resolve selected clip (bounds-checked every frame).
                let sel = self.selected_clip.and_then(|(t, i)| {
                    let track = self.project.timeline.tracks.get(t)?;
                    let clip = match track.items.get(i)? {
                        TimelineItem::Clip(c) => c.clone(),
                        _ => return None,
                    };
                    let start = track.item_position_frames(i);
                    Some((t, i, track.kind, clip, start))
                });
                let Some((t, i, kind, clip, clip_start)) = sel else {
                    ui.label(RichText::new(tr(self.lang, "kf.none"))
                        .small().color(pal().muted));
                    return;
                };
                ui.label(RichText::new(format!(
                    "{} ({t},{i})", disp(self.lang, &clip.name)))
                    .small().strong());
                // Parameter selector.
                ui.horizontal_wrapped(|ui| {
                    for (param, key) in [
                        ("brightness_keyframes", "kf.brightness"),
                        ("zoom_keyframes", "kf.zoom"),
                        ("opacity_keyframes", "kf.opacity"),
                        ("volume_keyframes", "kf.volume"),
                    ] {
                        if ui.selectable_label(self.kf_param == param,
                            tr(self.lang, key)).clicked() {
                            self.kf_param = param;
                            self.kf_selected = None;
                        }
                    }
                });
                let param = self.kf_param;
                let (lo, hi, default_v): (f64, f64, f64) = match param {
                    "zoom_keyframes" => (1.0, 5.0, 1.0),
                    "opacity_keyframes" => (0.0, 1.0, 1.0),
                    "volume_keyframes" => (-60.0, 12.0, 0.0),
                    _ => (-1.0, 1.0, 0.0),
                };
                let allowed = match kind {
                    TrackKind::Audio => param == "volume_keyframes",
                    TrackKind::Adjustment => param != "volume_keyframes",
                    TrackKind::Video => true,
                };
                if !allowed {
                    ui.label(RichText::new(tr(self.lang,
                        if kind == TrackKind::Audio {
                            "kf.audio_only_volume"
                        } else {
                            "kf.adjustment_no_volume"
                        })).small().color(pal().red));
                    return;
                }
                let fps = self.project.timeline.fps.max(1) as f64;
                let dur_ms = (clip.effective_seconds() * 1000.0).round() as u64;
                let effects = match ali_studio::timeline_pro::clip_real_effects(&clip) {
                    Ok(e) => e,
                    Err(e) => {
                        ui.label(RichText::new(format!("[input] {e}"))
                            .small().color(pal().red));
                        return;
                    }
                };
                let existing: Vec<ali_studio::rust_form::real_render::EffectKeyframe> =
                    effects.iter()
                        .find(|e| e.kind == param)
                        .map(|e| e.keyframes.clone())
                        .unwrap_or_default();
                // Curve preview.
                if existing.len() >= 2 && dur_ms > 0 {
                    let (rect, _) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width().max(120.0), 90.0),
                        Sense::hover());
                    let p = ui.painter_at(rect);
                    p.rect_filled(rect, CornerRadius::same(RADIUS_SM), pal().panel_2);
                    let xy = |at_ms: u64, v: f64| {
                        egui::pos2(
                            rect.left() + rect.width()
                                * (at_ms as f32 / dur_ms as f32).clamp(0.0, 1.0),
                            rect.bottom() - rect.height()
                                * (((v - lo) / (hi - lo)) as f32).clamp(0.0, 1.0),
                        )
                    };
                    // Hold outside first/last key.
                    let mut pts = vec![xy(0, existing[0].value)];
                    pts.extend(existing.iter().map(|k| xy(k.at_ms, k.value)));
                    pts.push(xy(dur_ms, existing[existing.len() - 1].value));
                    for w in pts.windows(2) {
                        p.line_segment([w[0], w[1]],
                            Stroke::new(2.0_f32, pal().accent));
                    }
                    for (ki, k) in existing.iter().enumerate() {
                        let c = if self.kf_selected == Some(ki) {
                            pal().green
                        } else {
                            pal().accent
                        };
                        p.circle_filled(xy(k.at_ms, k.value), 4.0, c);
                    }
                    let local_ms = ((self.playhead_frame - clip_start) as f64
                        / fps * 1000.0).round() as i64;
                    if local_ms >= 0 && local_ms <= dur_ms as i64 {
                        let x = rect.left() + rect.width()
                            * (local_ms as f32 / dur_ms as f32);
                        p.line_segment(
                            [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
                            Stroke::new(1.0_f32, pal().muted));
                    }
                }
                // Intents collected, applied after painting.
                enum KfAct {
                    Create,
                    AddAtPlayhead,
                    SetValue(usize, f64),
                    SetAt(usize, u64),
                    Delete(usize),
                    GestureEnd,
                    Select(usize),
                }
                let mut acts: Vec<KfAct> = Vec::new();
                if existing.is_empty() {
                    ui.label(RichText::new(tr(self.lang, "kf.no_effect"))
                        .small().color(pal().muted));
                    if ui.button(tr(self.lang, "kf.create")).clicked() {
                        acts.push(KfAct::Create);
                    }
                } else {
                    for (ki, k) in existing.iter().enumerate() {
                        ui.horizontal(|ui| {
                            if ui.selectable_label(
                                self.kf_selected == Some(ki),
                                format!("#{ki}")).clicked() {
                                acts.push(KfAct::Select(ki));
                            }
                            ui.label(RichText::new(tr(self.lang, "kf.at_ms"))
                                .small().color(pal().muted));
                            let mut at = k.at_ms as i64;
                            let r = ui.add(egui::DragValue::new(&mut at)
                                .range(0..=dur_ms as i64).speed(10.0));
                            if r.changed() {
                                acts.push(KfAct::SetAt(ki, at.max(0) as u64));
                            }
                            if r.drag_stopped() || r.lost_focus() {
                                acts.push(KfAct::GestureEnd);
                            }
                            ui.label(RichText::new(tr(self.lang, "kf.value"))
                                .small().color(pal().muted));
                            let mut v = k.value as f32;
                            let r = ui.add(egui::Slider::new(
                                &mut v, lo as f32..=hi as f32).fixed_decimals(2));
                            if r.changed() {
                                acts.push(KfAct::SetValue(ki, v as f64));
                            }
                            if r.drag_stopped() || r.lost_focus() {
                                acts.push(KfAct::GestureEnd);
                            }
                            if ui.small_button(tr(self.lang, "kf.delete_key")).clicked() {
                                acts.push(KfAct::Delete(ki));
                            }
                        });
                    }
                    if ui.button(tr(self.lang, "kf.add_at_playhead")).clicked() {
                        acts.push(KfAct::AddAtPlayhead);
                    }
                }
                for act in acts {
                    match act {
                        KfAct::Select(ki) => self.kf_selected = Some(ki),
                        KfAct::GestureEnd => {
                            self.gesture_end(&format!(
                                "keyframes {param} on clip ({t},{i})"))
                        }
                        KfAct::Create => {
                            let mut fx = effects.clone();
                            fx.retain(|e| e.kind != param);
                            fx.push(ali_studio::rust_form::real_render::RealEffect {
                                kind: param.to_string(),
                                keyframes: vec![
                                    ali_studio::rust_form::real_render::EffectKeyframe {
                                        at_ms: 0, value: default_v },
                                    ali_studio::rust_form::real_render::EffectKeyframe {
                                        at_ms: dur_ms, value: default_v },
                                ],
                                ..Default::default()
                            });
                            self.kf_write(t, i, fx, dur_ms,
                                &format!("created {param} on clip ({t},{i})"));
                        }
                        KfAct::AddAtPlayhead => {
                            let local_ms = (((self.playhead_frame - clip_start)
                                as f64 / fps * 1000.0).round() as i64)
                                .clamp(0, dur_ms as i64) as u64;
                            // Value = interpolated current value there.
                            let v = kf_value_at(&existing, local_ms, default_v);
                            let mut keys = existing.clone();
                            if keys.iter().any(|k| k.at_ms == local_ms) {
                                self.log.push(format!(
                                    "[input] keyframe already exists at {local_ms}ms"));
                                continue;
                            }
                            keys.push(ali_studio::rust_form::real_render::EffectKeyframe {
                                at_ms: local_ms, value: v });
                            keys.sort_by_key(|k| k.at_ms);
                            let mut fx = effects.clone();
                            for e in fx.iter_mut().filter(|e| e.kind == param) {
                                e.keyframes = keys.clone();
                            }
                            self.kf_write(t, i, fx, dur_ms,
                                &format!("added {param} key at {local_ms}ms"));
                        }
                        KfAct::SetValue(ki, v) => {
                            self.gesture_begin();
                            let mut keys = existing.clone();
                            if let Some(k) = keys.get_mut(ki) {
                                k.value = v.clamp(lo, hi);
                            }
                            let mut fx = effects.clone();
                            for e in fx.iter_mut().filter(|e| e.kind == param) {
                                e.keyframes = keys.clone();
                            }
                            self.kf_write_live(t, i, fx);
                        }
                        KfAct::SetAt(ki, at) => {
                            self.gesture_begin();
                            let mut keys = existing.clone();
                            // Clamp between neighbours: strictly increasing.
                            let lo_at = if ki == 0 { 0 } else { keys[ki - 1].at_ms + 1 };
                            let hi_at = if ki + 1 < keys.len() {
                                keys[ki + 1].at_ms.saturating_sub(1)
                            } else {
                                dur_ms
                            };
                            if let Some(k) = keys.get_mut(ki) {
                                k.at_ms = at.clamp(lo_at, hi_at.max(lo_at));
                            }
                            let mut fx = effects.clone();
                            for e in fx.iter_mut().filter(|e| e.kind == param) {
                                e.keyframes = keys.clone();
                            }
                            self.kf_write_live(t, i, fx);
                        }
                        KfAct::Delete(ki) => {
                            let mut fx = effects.clone();
                            if existing.len() <= 2 {
                                // Deleting below 2 keys removes the
                                // whole effect (render needs >= 2).
                                fx.retain(|e| e.kind != param);
                                self.kf_selected = None;
                                self.kf_write(t, i, fx, dur_ms,
                                    &format!("removed {param} effect from clip ({t},{i})"));
                            } else {
                                let mut keys = existing.clone();
                                keys.remove(ki);
                                for e in fx.iter_mut().filter(|e| e.kind == param) {
                                    e.keyframes = keys.clone();
                                }
                                self.kf_write(t, i, fx, dur_ms,
                                    &format!("deleted {param} key #{ki}"));
                            }
                        }
                    }
                }
            });
    }

    /// Write clip real_effects with undo+autosave (discrete edit).
    fn kf_write(
        &mut self,
        t: usize,
        i: usize,
        effects: Vec<ali_studio::rust_form::real_render::RealEffect>,
        dur_ms: u64,
        msg: &str,
    ) {
        if let Err(e) = kf_validate(&effects, dur_ms) {
            self.log.push(format!("[input] keyframe refused: {e}"));
            return;
        }
        let before = self.project.clone();
        if self.kf_store(t, i, &effects) {
            self.undo.push_before(before);
            self.autosave();
            self.log.push(msg.to_string());
        }
    }
    /// Write during a slider gesture (undo captured separately).
    fn kf_write_live(
        &mut self,
        t: usize,
        i: usize,
        effects: Vec<ali_studio::rust_form::real_render::RealEffect>,
    ) {
        self.kf_store(t, i, &effects);
    }
    fn kf_store(
        &mut self,
        t: usize,
        i: usize,
        effects: &[ali_studio::rust_form::real_render::RealEffect],
    ) -> bool {
        let Some(track) = self.project.timeline.tracks.get_mut(t) else {
            return false;
        };
        if track.locked {
            self.log.push("[input] keyframe refused: track is locked".into());
            return false;
        }
        if let Some(TimelineItem::Clip(c)) = track.items.get_mut(i) {
            if effects.is_empty() {
                c.metadata.remove("real_effects");
            } else {
                match serde_json::to_value(effects) {
                    Ok(v) => {
                        c.metadata.insert("real_effects".into(), v);
                    }
                    Err(e) => {
                        self.log.push(format!("[input] keyframe store failed: {e}"));
                        return false;
                    }
                }
            }
            true
        } else {
            false
        }
    }

    /// Persist settings (validated, atomic) + sync encoder /
    /// loudness mirrors. Theme/language/scale apply in update()
    /// when applied_settings differs — same frame next repaint.
    fn save_settings_now(&mut self) {
        self.save_settings_logged(true);
    }

    fn save_settings_logged(&mut self, log_it: bool) {
        self.lang = if self.settings.language == "en" { "en" } else { "fa" };
        self.encoder_pref = self.settings.encoder.clone();
        std::env::set_var("ALI_STUDIO_ENCODER", &self.settings.encoder);
        self.loudness_preset = self.settings.loudness_preset.clone();
        let path = ali_studio::settings::settings_path();
        match ali_studio::settings::save_settings(&path, &self.settings) {
            Ok(()) => {
                self.settings_existed = true;
                if log_it {
                    self.log.push(format!("settings saved -> {}", path.display()));
                }
            }
            Err(e) => self.log.push(format!("[input] settings save refused: {e}")),
        }
    }
    fn settings_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "settings.title"));
        egui::ScrollArea::vertical()
            .id_salt("settings")
            .max_height(660.0)
            .show(ui, |ui| {
                let before = self.settings.clone();
                ui.label(RichText::new(tr(self.lang, "settings.language")).small().color(pal().muted));
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.settings.language, "fa".into(),
                        tr(self.lang, "settings.language_fa"));
                    ui.selectable_value(&mut self.settings.language, "en".into(),
                        tr(self.lang, "settings.language_en"));
                });
                ui.label(RichText::new(tr(self.lang, "settings.theme")).small().color(pal().muted));
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.settings.theme, "dark".into(),
                        tr(self.lang, "settings.theme_dark"));
                    ui.selectable_value(&mut self.settings.theme, "light".into(),
                        tr(self.lang, "settings.theme_light"));
                });
                ui.label(RichText::new(tr(self.lang, "settings.accent")).small().color(pal().muted));
                ui.horizontal(|ui| {
                    for accent in ali_studio::settings::ACCENTS {
                        let col = crate::theme::palette(
                            &self.settings.theme, accent, self.settings.high_contrast).accent;
                        let selected = self.settings.accent == accent;
                        let label = RichText::new(tr(self.lang,
                            &format!("settings.accent_{accent}"))).color(col);
                        if ui.selectable_label(selected, label).clicked() {
                            self.settings.accent = accent.to_string();
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr(self.lang, "settings.ui_scale")).small().color(pal().muted));
                    ui.add(egui::Slider::new(&mut self.settings.ui_scale,
                        ali_studio::settings::UI_SCALE_MIN..=ali_studio::settings::UI_SCALE_MAX)
                        .fixed_decimals(2));
                    ui.label(RichText::new(format!("{:.0}%", self.settings.ui_scale * 100.0))
                        .small().color(pal().muted));
                });
                ui.checkbox(&mut self.settings.high_contrast,
                    tr(self.lang, "settings.high_contrast"));
                ui.checkbox(&mut self.settings.rtl_panels,
                    tr(self.lang, "settings.rtl_panels"));
                ui.label(RichText::new(tr(self.lang, "settings.rtl_note")).small().color(pal().muted));
                ui.label(RichText::new(tr(self.lang, "settings.encoder")).small().color(pal().muted));
                ui.horizontal_wrapped(|ui| {
                    for enc in ali_studio::settings::ENCODERS {
                        ui.selectable_value(&mut self.settings.encoder, enc.into(), enc);
                    }
                });
                ui.label(RichText::new(tr(self.lang, "settings.loudness")).small().color(pal().muted));
                ui.horizontal(|ui| {
                    for (name, label) in [
                        ("streaming", "-14 streaming"),
                        ("podcast", "-16 podcast"),
                        ("broadcast", "-23 broadcast"),
                    ] {
                        ui.selectable_value(
                            &mut self.settings.loudness_preset, name.into(), label);
                    }
                });
                ui.separator();
                ui.label(RichText::new(tr(self.lang, "settings.file")).small().color(pal().muted));
                ui.label(RichText::new(
                    ali_studio::settings::settings_path().display().to_string())
                    .monospace().small().color(pal().muted));
                if !self.settings_existed {
                    ui.label(RichText::new(tr(self.lang, "settings.defaults_note"))
                        .small().color(pal().accent));
                }
                ui.separator();
                ui.label(RichText::new(tr(self.lang, "settings.keyboard")).small().color(pal().muted));
                ui.label(RichText::new(tr(self.lang, "settings.keyboard_body")).small().color(pal().muted));
                if self.settings != before {
                    self.save_settings_now();
                    ui.ctx().request_repaint();
                }
            });
    }
    fn refresh_doctor(&mut self) {
        self.doctor_lines = ali_studio::doctor::doctor_lines();
    }


    /// Plugin/MCP round: discover user plugins, show the exact
    /// argv consent prompt, run only on explicit confirmation.
    fn refresh_plugins(&mut self) {
        let dir = ali_studio::plugins::plugins_dir();
        let found = ali_studio::plugins::discover_plugins(&dir);
        self.log.push(format!(
            "plugins: {} discovered in {} ({} invalid)",
            found.plugins.len(), found.dir, found.errors.len()
        ));
        self.plugins = found.plugins;
        self.plugin_errors = found.errors;
        self.plugins_loaded = true;
        if self.selected_plugin.is_none() {
            self.selected_plugin = self.plugins.first().map(|p| p.name.clone());
        }
    }

    fn plugins_panel(&mut self, ui: &mut egui::Ui) {
        if !self.plugins_loaded {
            self.refresh_plugins();
        }
        section_title(ui, tr(self.lang, "plugins.title"));
        ui.label(RichText::new(format!(
            "{}: {}", tr(self.lang, "plugins.dir"),
            ali_studio::plugins::plugins_dir().display()
        )).small().color(pal().muted));
        ui.horizontal(|ui| {
            if ui.button(tr(self.lang, "plugins.refresh")).clicked() {
                self.refresh_plugins();
            }
            if ui.button(tr(self.lang, "plugins.example")).clicked() {
                match ali_studio::plugins::write_example(
                    &ali_studio::plugins::plugins_dir())
                {
                    Ok(path) => {
                        self.log.push(format!("example plugin written: {}", path.display()));
                        self.refresh_plugins();
                    }
                    Err(e) => self.log.push(format!("[input] plugin example refused: {e}")),
                }
            }
        });
        ui.separator();
        if self.plugins.is_empty() {
            ui.label(RichText::new(tr(self.lang, "plugins.none")).small().color(pal().muted));
        }
        for (path, err) in self.plugin_errors.clone() {
            ui.label(RichText::new(format!(
                "[x] {} {path}: {err}", tr(self.lang, "plugins.invalid")))
                .small().color(pal().red));
        }
        egui::ScrollArea::vertical().id_salt("plugins-scroll").show(ui, |ui| {
            for plugin in self.plugins.clone() {
                let selected = self.selected_plugin.as_deref() == Some(&plugin.name);
                let title = if plugin.display_name.is_empty() {
                    plugin.name.clone()
                } else {
                    format!("{} ({})", plugin.display_name, plugin.name)
                };
                if ui.selectable_label(selected,
                    RichText::new(disp(self.lang, &title)).strong()).clicked()
                {
                    self.selected_plugin = Some(plugin.name.clone());
                    self.plugin_armed = None;
                }
                if !selected {
                    continue;
                }
                ui.label(RichText::new(disp(self.lang, &plugin.description))
                    .small().color(pal().muted));
                ui.label(RichText::new(format!(
                    "argv: {} · {}",
                    plugin.command.join(" "),
                    tr_fmt(self.lang, "plugins.timeout",
                        &[("s", &plugin.timeout_s.to_string())])
                )).small().color(pal().muted));
                if !plugin.args.is_empty() {
                    ui.label(RichText::new(tr(self.lang, "plugins.args"))
                        .small().color(pal().muted));
                }
                let mut values = std::collections::BTreeMap::new();
                for arg in &plugin.args {
                    let key = format!("{}:{}", plugin.name, arg.name);
                    // File args default to the current source path.
                    let entry = self.plugin_values.entry(key).or_insert_with(|| {
                        if arg.kind == "file" && arg.name == "input" {
                            self.source_path.clone()
                        } else {
                            arg.default.clone().unwrap_or_default()
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(disp(self.lang,
                            if arg.label.is_empty() { &arg.name } else { &arg.label }))
                            .small());
                        ui.text_edit_singleline(entry);
                    });
                    if !entry.trim().is_empty() {
                        values.insert(arg.name.clone(), entry.clone());
                    }
                }
                match plugin.resolve_argv(&values) {
                    Ok(argv) => {
                        let armed = self.plugin_armed.as_ref()
                            .map(|(n, a)| n == &plugin.name && a == &argv)
                            .unwrap_or(false);
                        if armed {
                            ui.label(RichText::new(format!("argv: {}", argv.join(" ")))
                                .small().color(pal().accent));
                            if !plugin.consent_note.is_empty() {
                                ui.label(RichText::new(disp(self.lang, &plugin.consent_note))
                                    .small().color(pal().muted));
                            }
                            ui.label(RichText::new(tr(self.lang, "plugins.warning"))
                                .small().color(pal().red));
                            ui.horizontal(|ui| {
                                if ui.button(RichText::new(
                                    tr(self.lang, "plugins.confirm_run"))
                                    .strong().color(pal().accent)).clicked()
                                {
                                    self.plugin_armed = None;
                                    self.emit(Command::RunPlugin {
                                        manifest: plugin.clone(),
                                        values: values.clone(),
                                    });
                                }
                                if ui.button(tr(self.lang, "plugins.cancel")).clicked() {
                                    self.plugin_armed = None;
                                }
                            });
                        } else if ui.button(tr(self.lang, "plugins.show_consent")).clicked() {
                            self.plugin_armed = Some((plugin.name.clone(), argv));
                        }
                    }
                    Err(e) => {
                        ui.label(RichText::new(format!("[input] {e}"))
                            .small().color(pal().red));
                    }
                }
                ui.separator();
            }
        });
    }

    /// Plugin/MCP round: timecoded review comments. Stored in the
    /// .aliproject via current_ali_project/apply_ali_project.
    fn review_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "review.title"));
        let open = self.comments.iter().filter(|c| c.status == "open").count();
        ui.label(RichText::new(tr_fmt(self.lang, "review.count", &[
            ("total", &self.comments.len().to_string()),
            ("open", &open.to_string()),
        ])).small().color(pal().muted));
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr(self.lang, "review.author")).small());
            ui.text_edit_singleline(&mut self.comment_author);
        });
        ui.add(egui::TextEdit::singleline(&mut self.comment_text)
            .hint_text(tr(self.lang, "review.text_hint")));
        if ui.button(tr(self.lang, "review.add")).clicked() {
            let mut ap = self.current_ali_project();
            match ali_studio::review::add_comment(
                &mut ap, self.playhead_frame, None,
                &self.comment_author.clone(), &self.comment_text.clone(), "")
            {
                Ok(id) => {
                    self.comments = ap.comments;
                    self.selected_comment = Some(id.clone());
                    self.comment_text.clear();
                    self.log.push(format!(
                        "review comment {id} at frame {}", self.playhead_frame));
                    self.autosave();
                }
                Err(e) => self.log.push(format!("[input] review add refused: {e}")),
            }
        }
        if ui.button(tr(self.lang, "review.export_html")).clicked() {
            let ap = self.current_ali_project();
            let out = format!("{}/review-sheet.html", self.work_dir);
            match std::fs::create_dir_all(&self.work_dir)
                .and_then(|()| std::fs::write(
                    &out, ali_studio::review::review_sheet_html(&ap)))
            {
                Ok(()) => self.log.push(format!("review sheet exported: {out}")),
                Err(e) => self.log.push(format!("[input] review export refused: {e}")),
            }
        }
        ui.separator();
        if self.comments.is_empty() {
            ui.label(RichText::new(tr(self.lang, "review.none"))
                .small().color(pal().muted));
        }
        let fps = self.project.timeline.fps;
        egui::ScrollArea::vertical().id_salt("review-scroll").show(ui, |ui| {
            for comment in self.comments.clone() {
                let tc = match comment.end_frame {
                    Some(end) => format!("{}-{}",
                        ali_studio::review::timecode(comment.frame, fps),
                        ali_studio::review::timecode(end, fps)),
                    None => ali_studio::review::timecode(comment.frame, fps),
                };
                let badge = if comment.status == "open" {
                    tr(self.lang, "review.open_badge")
                } else {
                    tr(self.lang, "review.resolved_badge")
                };
                let col = if comment.status == "open" { pal().accent } else { pal().green };
                ui.horizontal(|ui| {
                    chip(ui, badge, col);
                    if ui.selectable_label(
                        self.selected_comment.as_deref() == Some(&comment.id),
                        RichText::new(format!("{tc} {}", disp(self.lang, &comment.author)))
                            .strong()).clicked()
                    {
                        self.selected_comment = Some(comment.id.clone());
                        self.playhead_frame = comment.frame;
                        self.preview_frame_requested = -1;
                    }
                });
                ui.label(RichText::new(disp(self.lang, &comment.text)).small());
                for reply in &comment.replies {
                    ui.label(RichText::new(format!(
                        "  {}: {}", disp(self.lang, &reply.author),
                        disp(self.lang, &reply.text)))
                        .small().color(pal().muted));
                }
                if self.selected_comment.as_deref() == Some(&comment.id) {
                    ui.horizontal(|ui| {
                        let toggle = if comment.status == "open" {
                            ("resolved", tr(self.lang, "review.resolve"))
                        } else {
                            ("open", tr(self.lang, "review.reopen"))
                        };
                        if ui.button(toggle.1).clicked() {
                            let mut ap = self.current_ali_project();
                            match ali_studio::review::set_status(
                                &mut ap, &comment.id, toggle.0)
                            {
                                Ok(()) => {
                                    self.comments = ap.comments;
                                    self.autosave();
                                }
                                Err(e) => self.log.push(
                                    format!("[input] review status refused: {e}")),
                            }
                        }
                        if ui.button(tr(self.lang, "review.delete")).clicked() {
                            let mut ap = self.current_ali_project();
                            match ali_studio::review::delete_comment(&mut ap, &comment.id) {
                                Ok(()) => {
                                    self.comments = ap.comments;
                                    self.selected_comment = None;
                                    self.autosave();
                                }
                                Err(e) => self.log.push(
                                    format!("[input] review delete refused: {e}")),
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.reply_text)
                            .hint_text(tr(self.lang, "review.reply_hint")));
                        if ui.button(tr(self.lang, "review.reply")).clicked() {
                            let mut ap = self.current_ali_project();
                            match ali_studio::review::add_reply(
                                &mut ap, &comment.id,
                                &self.comment_author.clone(),
                                &self.reply_text.clone(), "")
                            {
                                Ok(()) => {
                                    self.comments = ap.comments;
                                    self.reply_text.clear();
                                    self.autosave();
                                }
                                Err(e) => self.log.push(
                                    format!("[input] review reply refused: {e}")),
                            }
                        }
                    });
                }
                ui.separator();
            }
        });
    }

    /// Release-readiness doctor tab: same checks as CLI `doctor`,
    /// each with status + fix hint. Runs on demand (probes ffmpeg).
    fn doctor_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "doctor.title"));
        ui.label(RichText::new(tr_fmt(self.lang, "doctor.subtitle", &[
            ("product", ali_studio::PRODUCT_NAME),
            ("version", ali_studio::VERSION),
        ])).small().color(pal().muted));
        if ui.button(tr(self.lang, "doctor.rerun")).clicked() {
            self.refresh_doctor();
        }
        ui.separator();
        egui::ScrollArea::vertical().id_salt("doctor-scroll").show(ui, |ui| {
            for line in &self.doctor_lines {
                let col = if line.starts_with("[FAIL]") { pal().red }
                    else if line.starts_with("[WARN]") { pal().accent } else { pal().green };
                ui.label(RichText::new(line).small().color(col));
            }
        });
    }

    /// Error/success toasts (bottom-right, auto-expire 8s, click
    /// to dismiss) so worker failures are never silent log lines.
    fn render_toasts(&mut self, ctx: &egui::Context) {
        let now = std::time::Instant::now();
        self.toasts.retain(|(_, _, t)| now.duration_since(*t).as_secs() < 8);
        if self.toasts.is_empty() { return; }
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
        let mut dismiss: Option<usize> = None;
        egui::Window::new("toasts")
            .title_bar(false)
            .resizable(false)
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::Vec2::new(-12.0, -12.0))
            .show(ctx, |ui| {
                for (i, (msg, is_err, _)) in self.toasts.iter().enumerate() {
                    let col = if *is_err { pal().red } else { pal().green };
                    let label = if *is_err { format!("[x] {msg}") } else { format!("[ok] {msg}") };
                    if ui.button(RichText::new(label).small().color(col)).clicked() {
                        dismiss = Some(i);
                    }
                }
            });
        if let Some(i) = dismiss { self.toasts.remove(i); }
    }

    /// Templates/perf round tab: template picker + save-as-template,
    /// user preset manager, hardware encoder toggle.
    fn templates_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "templates.title"));
        egui::ScrollArea::vertical()
            .id_salt("templates")
            .max_height(660.0)
            .show(ui, |ui| {
        ui.label(RichText::new(tr(self.lang, "templates.builtin")).small().color(pal().muted));
        let dir = if self.template_dir.trim().is_empty() {
            None
        } else {
            Some(std::path::Path::new(&self.template_dir))
        };
        for info in ali_studio::templates::list_templates(dir) {
            let selected = self.selected_template == info.id
                || self.selected_template == info.origin;
            let label = format!("{} — {} [{}]", info.name, info.frame, info.preset);
            if ui.selectable_label(selected, disp(self.lang, &label)).clicked() {
                self.selected_template = if info.origin == "builtin" {
                    info.id.clone()
                } else {
                    info.origin.clone()
                };
            }
            if selected {
                ui.label(RichText::new(disp(self.lang, &info.description))
                    .small().color(pal().muted));
                ui.label(RichText::new(tr_fmt(self.lang, "templates.meta", &[
                    ("goal", &info.goal), ("preset", &info.preset),
                    ("seconds", &info.duration_hint_s.to_string()),
                    ("slots", &info.slots.join(", ")),
                ])).small().color(pal().muted));
            }
        }
        ui.label(RichText::new(tr(self.lang, "templates.user_dir")).small().color(pal().muted));
        ui.text_edit_singleline(&mut self.template_dir);
        ui.label(RichText::new(tr(self.lang, "templates.name")).small().color(pal().muted));
        ui.text_edit_singleline(&mut self.template_name);
        ui.horizontal(|ui| {
            if ui.button(tr(self.lang, "templates.use")).clicked() {
                let name = if self.template_name.trim().is_empty() {
                    None
                } else {
                    Some(self.template_name.as_str())
                };
                let source = if self.source_path.trim().is_empty() {
                    None
                } else {
                    Some(self.source_path.as_str())
                };
                match ali_studio::templates::instantiate(
                    &self.selected_template, name, source)
                {
                    Ok(ap) => {
                        let label = format!("template {}", self.selected_template);
                        self.apply_ali_project(ap, &label);
                        self.log.push(
                            "template slots are placeholders — replace/relink real media before render"
                                .into());
                    }
                    Err(e) => self.log.push(format!(
                        "[{}] template refused: {e}", e.mcp_kind())),
                }
            }
            if ui.button(tr(self.lang, "templates.save_as")).clicked() {
                let ap = self.current_ali_project();
                let name = if self.template_name.trim().is_empty() {
                    ap.name.clone()
                } else {
                    self.template_name.clone()
                };
                let dir = if self.template_dir.trim().is_empty() {
                    "ali-studio-templates".to_string()
                } else {
                    self.template_dir.clone()
                };
                match ali_studio::templates::save_user_template(
                    &ap, std::path::Path::new(&dir), &name, "")
                {
                    Ok(path) => self.log.push(format!(
                        "template saved: {}", path.display())),
                    Err(e) => self.log.push(format!(
                        "[{}] save template refused: {e}", e.mcp_kind())),
                }
            }
        });
        ui.separator();
        ui.label(RichText::new(tr(self.lang, "templates.user_presets")).small().color(pal().muted));
        ui.label(RichText::new(tr(self.lang, "templates.presets_file")).small().color(pal().muted));
        ui.text_edit_singleline(&mut self.presets_path);
        ui.label(RichText::new(tr(self.lang, "templates.preset_name")).small().color(pal().muted));
        ui.text_edit_singleline(&mut self.preset_name);
        ui.horizontal(|ui| {
            if ui.button(tr(self.lang, "templates.save_preset")).clicked() {
                let preset = ali_studio::presets::UserPreset {
                    name: self.preset_name.clone(),
                    export_preset: Some(self.export_preset.clone()),
                    loudness_preset: Some(self.loudness_preset.clone()),
                    effects: Vec::new(),
                    decorate: None,
                    note: String::new(),
                };
                let path = std::path::Path::new(&self.presets_path);
                let result = ali_studio::presets::PresetStore::load_or_new(path)
                    .and_then(|mut store| {
                        let replaced = store.upsert(preset)?;
                        store.save(path)?;
                        Ok(replaced)
                    });
                match result {
                    Ok(replaced) => self.log.push(format!(
                        "preset {:?} {} (export={}, loudness={})",
                        self.preset_name,
                        if replaced { "replaced" } else { "saved" },
                        self.export_preset, self.loudness_preset)),
                    Err(e) => self.log.push(format!(
                        "[{}] preset save refused: {e}", e.mcp_kind())),
                }
            }
            if ui.button(tr(self.lang, "templates.apply_preset")).clicked() {
                let path = std::path::Path::new(&self.presets_path);
                match ali_studio::presets::PresetStore::load(path)
                    .and_then(|s| s.get(&self.preset_name).cloned())
                {
                    Ok(p) => {
                        if let Some(e) = &p.export_preset {
                            self.export_preset = e.clone();
                        }
                        if let Some(l) = &p.loudness_preset {
                            self.loudness_preset = l.clone();
                        }
                        self.log.push(format!(
                            "preset {:?} applied: export={:?} loudness={:?} effects={} (effects apply via spec/CLI preset-apply)",
                            p.name, p.export_preset, p.loudness_preset,
                            p.effects.len()));
                    }
                    Err(e) => self.log.push(format!(
                        "[{}] preset apply refused: {e}", e.mcp_kind())),
                }
            }
            if ui.button(tr(self.lang, "common.delete")).clicked() {
                let path = std::path::Path::new(&self.presets_path);
                let result = ali_studio::presets::PresetStore::load(path)
                    .and_then(|mut store| {
                        store.delete(&self.preset_name)?;
                        store.save(path)
                    });
                match result {
                    Ok(()) => self.log.push(format!(
                        "preset {:?} deleted", self.preset_name)),
                    Err(e) => self.log.push(format!(
                        "[{}] preset delete refused: {e}", e.mcp_kind())),
                }
            }
        });
        let path = std::path::Path::new(&self.presets_path);
        if let Ok(store) = ali_studio::presets::PresetStore::load(path) {
            for p in &store.presets {
                if ui.selectable_label(
                    self.preset_name == p.name,
                    format!("{} [{} / {}]", p.name,
                        p.export_preset.as_deref().unwrap_or("-"),
                        p.loudness_preset.as_deref().unwrap_or("-")),
                ).clicked() {
                    self.preset_name = p.name.clone();
                }
            }
        }
        ui.separator();
        ui.label(RichText::new(tr(self.lang, "templates.encoder")).small().color(pal().muted));
        ui.horizontal(|ui| {
            for pref in ["software", "auto", "nvenc", "qsv", "amf", "videotoolbox"] {
                if ui.selectable_label(self.encoder_pref == pref, pref).clicked() {
                    self.settings.encoder = pref.to_string();
                    self.save_settings_now();
                    // Process-wide preference read by core renders.
                    std::env::set_var("ALI_STUDIO_ENCODER", pref);
                    self.encoder_note = format!(
                        "selected: {}", ali_studio::hwaccel::choose_encoder().label);
                    self.log.push(format!("encoder preference = {pref}"));
                }
            }
        });
        if ui.button(tr(self.lang, "templates.detect_encoders")).clicked() {
            for line in ali_studio::hwaccel::doctor_lines() {
                self.log.push(line);
            }
            self.encoder_note = format!(
                "selected: {}", ali_studio::hwaccel::choose_encoder().label);
        }
        if !self.encoder_note.is_empty() {
            ui.label(RichText::new(&self.encoder_note).small().color(pal().accent));
        }
            });
    }
    /// Titles-batch queue tab: decorate controls + batch queue.
    fn queue_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "queue.title"));
        ui.label(RichText::new(tr(self.lang, "queue.lower_third")).small().color(pal().muted));
        ui.text_edit_singleline(&mut self.title_text);
        ui.label(RichText::new(tr(self.lang, "queue.watermark")).small().color(pal().muted));
        ui.text_edit_singleline(&mut self.watermark_path);
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr(self.lang, "queue.subtitle_style")).small().color(pal().muted));
            for style in ["outline", "boxed", "karaoke"] {
                if ui.selectable_label(self.subtitle_style == style, style).clicked() {
                    self.subtitle_style = style.to_string();
                }
            }
        });
        ui.checkbox(&mut self.stabilize, tr(self.lang, "queue.stabilize"));
        if ui.button(tr(self.lang, "queue.decorate")).clicked() {
            use ali_studio::decorate::*;
            let mut spec = DecorateSpec {
                source_path: self.source_path.clone(),
                output_path: "ali-studio-decorated.mp4".into(),
                work_dir: Some(self.work_dir.clone()),
                ..Default::default()
            };
            if !self.title_text.trim().is_empty() {
                spec.titles.push(TitleSpec {
                    kind: "lower_third".into(),
                    text: self.title_text.clone(),
                    start_ms: 500,
                    duration_ms: 3000,
                    animation: Some("slide".into()),
                    ..Default::default()
                });
            }
            if !self.watermark_path.trim().is_empty() {
                spec.watermark = Some(WatermarkSpec {
                    path: self.watermark_path.clone(),
                    position: "bottom-right".into(),
                    opacity: 0.85,
                    width_frac: 0.18,
                    margin: 24,
                });
            }
            if !self.srt_path.trim().is_empty() {
                spec.subtitles = Some(SubtitleSpec {
                    srt_path: Some(self.srt_path.clone()),
                    style: self.subtitle_style.clone(),
                    ..Default::default()
                });
            }
            if self.stabilize {
                spec.stabilize = Some(StabilizeSpec::default());
            }
            self.emit(Command::Decorate { spec });
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr(self.lang, "queue.workers")).small().color(pal().muted));
            ui.add(egui::Slider::new(&mut self.batch_workers, 1..=8));
        });
        ui.label(RichText::new(tr(self.lang, "queue.file")).small().color(pal().muted));
        ui.text_edit_singleline(&mut self.batch_queue_path);
        ui.horizontal(|ui| {
            if ui.button(tr(self.lang, "queue.add_job")).clicked() {
                // Save current session as .aliproject, queue it as a
                // project job (resume-from-project in core batch).
                let proj = format!("{}/batch-project.aliproject", self.work_dir);
                let ap = self.current_ali_project();
                match ap.save(std::path::Path::new(&proj)) {
                    Ok(()) => {
                        let id = format!("job-{}", self.batch_jobs.len() + 1);
                        let path = std::path::Path::new(&self.batch_queue_path);
                        let added = ali_studio::batch::BatchQueue::load_or_new(path)
                            .and_then(|mut q| {
                                q.add(ali_studio::batch::BatchJob::project(&id, &proj))?;
                                q.save(path)
                            });
                        match added {
                            Ok(()) => {
                                self.log.push(format!("batch queued {id} (project {proj})"));
                                self.refresh_batch_jobs();
                            }
                            Err(e) => self.log.push(format!("[{}] batch add refused: {e}", e.mcp_kind())),
                        }
                    }
                    Err(e) => self.log.push(format!("[input] batch project save refused: {e}")),
                }
            }
            if ui.button(tr(self.lang, "queue.run")).clicked() {
                self.emit(Command::RunBatch {
                    queue_path: self.batch_queue_path.clone(),
                    retry_failed: false,
                    workers: self.batch_workers,
                });
            }
            if ui.button(tr(self.lang, "common.refresh")).clicked() {
                self.refresh_batch_jobs();
            }
            if ui.button(RichText::new(tr(self.lang, "common.stop")).color(pal().red)).clicked() {
                self.emit(Command::Cancel);
            }
        });
        if self.batch_jobs.is_empty() {
            ui.label(RichText::new(tr(self.lang, "queue.empty")).small().color(pal().muted));
        }
        for (id, kind, status) in &self.batch_jobs {
            let col = match status.as_str() {
                "done" => pal().green,
                "running" => pal().accent,
                "failed" | "cancelled" => pal().red,
                _ => pal().muted,
            };
            ui.horizontal(|ui| {
                chip(ui, &format!("[{}]", status.to_uppercase()), col);
                ui.label(RichText::new(id).strong().small());
                ui.label(RichText::new(kind).small().color(pal().muted));
            });
        }
        ui.label(RichText::new(tr(self.lang, "queue.autosave_note")).small().color(pal().muted));
    }
    fn save_project_to(&mut self, path: &str) {
        let ap = self.current_ali_project();
        match ap.save(std::path::Path::new(path)) {
            Ok(()) => {
                self.project_path = path.to_string();
                let _ = self.settings.touch_recent_project(path);
                self.save_settings_logged(false);
                self.log.push(format!("saved project {path}: {}", ap.summary()));
            }
            Err(e) => self.log.push(format!("[input] save project refused: {e}")),
        }
    }
    fn open_project_from(&mut self, path: &str) {
        match ali_studio::project_file::AliProject::load(std::path::Path::new(path)) {
            Ok(ap) => {
                self.project_path = path.to_string();
                let _ = self.settings.touch_recent_project(path);
                self.save_settings_logged(false);
                self.apply_ali_project(ap, &format!("opened project {path}"));
            }
            Err(e) => self.log.push(format!("[input] open project refused: {e}")),
        }
    }
    fn apply_ali_project(&mut self, ap: ali_studio::project_file::AliProject, label: &str) {
        {
            let path = label;
                self.project = ap.project.clone();
                self.media = ap.media.iter().map(|m| MediaItem {
                    name: std::path::Path::new(&m.path)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| m.path.clone()),
                    path: m.path.clone(),
                    proxy_path: m.proxy_path.clone(),
                    thumbnail_path: m.thumbnail_path.clone(),
                    kind: match m.kind.as_str() {
                        "audio" => "audio",
                        "caption" => "caption",
                        "image" => "image",
                        _ => "video",
                    },
                    duration_s: m.duration_ms.unwrap_or(0) as f64 / 1000.0,
                    detail: m.detail.clone(),
                }).collect();
                if !ap.pipeline.preset.is_empty() {
                    self.export_preset = ap.pipeline.preset.clone();
                }
                self.source_path = ap.pipeline.source_path.clone();
                self.srt_path = ap.pipeline.srt_path.clone();
                if !ap.pipeline.output_path.is_empty() {
                    self.output_path = ap.pipeline.output_path.clone();
                }
                if !ap.pipeline.work_dir.is_empty() {
                    self.work_dir = ap.pipeline.work_dir.clone();
                }
                for st in &mut self.stages {
                    if let Some(note) = ap.pipeline.stage_notes.get(st.id) {
                        st.decision = note.clone();
                    }
                }
                // Project-carried look (i18n/theme): apply when
                // present and valid; invalid values refuse via
                // set_field and keep current settings, logged.
                for (key, value) in [
                    ("language", &ap.ui.language),
                    ("theme", &ap.ui.theme),
                    ("accent", &ap.ui.accent),
                ] {
                    if let Some(v) = value {
                        if let Err(e) = self.settings.set_field(key, v) {
                            self.log.push(format!(
                                "[input] project {key}={v} refused: {e}"));
                        }
                    }
                }
                self.comments = ap.comments.clone();
                self.node_graph = ap.node_graph.clone();
                self.node_selected = None;
                self.node_status.clear();
                self.node_sync_params();
                self.selected_comment = None;
                self.playhead_frame = ap.ui.playhead_frame;
                self.selected_clip = ap.ui.selected_clip;
                    self.multi_selected = if ap.ui.selected_clips.is_empty() {
                        ap.ui.selected_clip.into_iter().collect()
                    } else {
                        ap.ui.selected_clips.iter().cloned().collect()
                    };
                    self.seq_stack.clear();
                    self.seq_saved.clear();
                if let Some(name) = &ap.ui.selected_shape {
                    self.selected_shape =
                        ali_studio::rust_form::catalog::shape_info(name).map(|s| s.name);
                    if let Some(spec) = ap.shape_specs.get(name) {
                        self.shape_spec = serde_json::to_string_pretty(spec)
                            .unwrap_or_else(|_| "{}".into());
                    }
                }
                self.undo = UndoStack::default();
                self.preview = None;
                self.preview_frame_requested = -1;
                let _ = path;
                self.log.push(format!("{label}: {}", ap.summary()));
        }
    }
    fn save_project_dialog(&mut self) {
        if let Some(f) = rfd::FileDialog::new()
            .add_filter("Ali Studio project", &["aliproject"])
            .set_file_name("project.aliproject")
            .save_file()
        {
            let path = f.to_string_lossy().into_owned();
            self.save_project_to(&path);
        }
    }
    fn open_project_dialog(&mut self) {
        if let Some(f) = rfd::FileDialog::new()
            .add_filter("Ali Studio project", &["aliproject"])
            .pick_file()
        {
            let path = f.to_string_lossy().into_owned();
            self.open_project_from(&path);
        }
    }
    /// Keyboard shortcuts; ignored while a text field has focus.
    fn handle_keys(&mut self, ctx: &egui::Context) {
        if ctx.memory(|m| m.focused().is_some()) {
            return;
        }
        let (space, s_key, delete, left, right, ctrl_z, ctrl_y, ctrl_s, ctrl_o, m_key) =
            ctx.input(|i| {
                (
                    i.key_pressed(egui::Key::Space),
                    i.key_pressed(egui::Key::S) && !i.modifiers.ctrl && !i.modifiers.command,
                    i.key_pressed(egui::Key::Delete),
                    i.key_pressed(egui::Key::ArrowLeft),
                    i.key_pressed(egui::Key::ArrowRight),
                    i.key_pressed(egui::Key::Z) && (i.modifiers.ctrl || i.modifiers.command),
                    i.key_pressed(egui::Key::Y) && (i.modifiers.ctrl || i.modifiers.command),
                    i.key_pressed(egui::Key::S) && (i.modifiers.ctrl || i.modifiers.command),
                    i.key_pressed(egui::Key::O) && (i.modifiers.ctrl || i.modifiers.command),
                    i.key_pressed(egui::Key::M) && !i.modifiers.ctrl && !i.modifiers.command,
                )
            });
        if space {
            self.playing = !self.playing;
        }
        if s_key {
            self.do_split();
        }
        if delete {
            self.do_delete(ali_studio::timeline_edit::DeleteMode::Ripple);
        }
        if left {
            self.playhead_frame = (self.playhead_frame - 1).max(0);
        }
        if right {
            self.playhead_frame += 1;
        }
        if ctrl_z {
            if self.undo.can_undo() { self.do_undo(); }
            else { self.log.push("[input] nothing to undo".into()); }
        }
        if ctrl_y {
            self.do_redo();
        }
        if ctrl_s {
            if self.project_path.trim().is_empty() {
                self.save_project_dialog();
            } else {
                let path = self.project_path.clone();
                self.save_project_to(&path);
            }
        }
        if ctrl_o {
            self.open_project_dialog();
        }
        if m_key {
            self.add_marker_here();
        }
    }

    /// Round 4: shape browser — all 82 catalog shapes with
    /// real/plan badge from core, spec JSON editor, run selected.
    fn media_bin_panel(&mut self, ui: &mut egui::Ui) {
                panel_frame().show(ui, |ui| {
                    section_title(ui, tr(self.lang, "media.title"));
                    ui.label(RichText::new(tr(self.lang, "media.source_file")).small().color(pal().muted));
                    ui.text_edit_singleline(&mut self.source_path);
                    ui.horizontal(|ui| {
                        if ui.button(tr(self.lang, "media.browse")).clicked() {
                            if let Some(f) = rfd::FileDialog::new()
                                .add_filter("media", &["mp4","mov","mkv","webm","wav","mp3","png","jpg"])
                                .pick_file() {
                                self.source_path = f.to_string_lossy().into_owned();
                                self.preview_frame_requested = -1;
                            }
                        }
                        if ui.button(tr(self.lang, "media.srt_button")).clicked() {
                            if let Some(f) = rfd::FileDialog::new().add_filter("srt", &["srt"]).pick_file() {
                                self.srt_path = f.to_string_lossy().into_owned();
                            }
                        }
                        if ui.button(tr(self.lang, "media.output_browse")).clicked() {
                            if let Some(f) = rfd::FileDialog::new().add_filter("mp4", &["mp4"]).save_file() {
                                self.output_path = f.to_string_lossy().into_owned();
                            }
                        }
                    });
                    ui.label(RichText::new(tr(self.lang, "media.srt_optional")).small().color(pal().muted));
                    ui.text_edit_singleline(&mut self.srt_path);
                    ui.label(RichText::new(tr(self.lang, "media.output")).small().color(pal().muted));
                    ui.text_edit_singleline(&mut self.output_path);
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.button(tr(self.lang, "media.import")).clicked() {
                            if let Some(files) = rfd::FileDialog::new()
                                .add_filter("media", &["mp4","mov","mkv","webm","wav","mp3","m4a","png","jpg","jpeg"])
                                .pick_files()
                            {
                                let paths: Vec<String> = files
                                    .iter()
                                    .map(|f| f.to_string_lossy().into_owned())
                                    .collect();
                                if let Some(first) = paths.first() {
                                    self.source_path = first.clone();
                                    self.preview_frame_requested = -1;
                                }
                                self.import_paths(paths);
                            }
                        }
                        if ui.button(tr(self.lang, "media.relink")).clicked() {
                            self.relink_dialog();
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut self.use_proxy,
                            tr(self.lang, "media.use_proxy"));
                        if ui.button(tr(self.lang, "media.make_proxy")).clicked() {
                            let targets: Vec<String> = self.media.iter()
                                .filter(|m| m.kind == "video" && !m.missing()
                                    && m.proxy_path.is_none())
                                .map(|m| m.path.clone())
                                .collect();
                            if targets.is_empty() {
                                self.log.push("[input] no video media without a proxy".into());
                            }
                            for path in targets {
                                self.spawn_bg(Command::MakeProxy {
                                    path,
                                    out_dir: format!("{}/proxies", self.work_dir),
                                });
                            }
                        }
                    });
                    if self.use_proxy {
                        let (_src, label) = self.effective_source();
                        ui.label(RichText::new(tr_fmt(
                            self.lang, "dyn.preview_source", &[("label", label)]))
                            .small().color(pal().accent));
                    }
                    let mut add_clicked = false;
                    egui::ScrollArea::vertical()
                        .id_salt("media_list")
                        .max_height(300.0)
                        .show(ui, |ui| {
                    for (i, m) in self.media.iter().enumerate() {
                        let icon = match m.kind {
                            "video" => "🎬",
                            "audio" => "🎵",
                            "image" => "🖼",
                            _ => "💬",
                        };
                        let selected = self.selected_media == Some(i);
                        let missing = m.missing();
                        let resp = egui::Frame::new()
                            .fill(if selected { pal().panel_3 } else { pal().panel_2 })
                            .stroke(Stroke::new(
                                1.0_f32,
                                if missing { pal().red } else if selected { pal().accent } else { pal().border },
                            ))
                            .corner_radius(CornerRadius::same(RADIUS_SM))
                            .inner_margin(egui::Margin::same(8))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    if let Some(tex) = self.thumbs.get(&m.path) {
                                        let size = tex.size_vec2();
                                        let scale = 56.0 / size.x.max(1.0);
                                        ui.image((tex.id(), size * scale));
                                    } else {
                                        ui.label(icon);
                                    }
                                    ui.vertical(|ui| {
                                        ui.label(RichText::new(disp(self.lang, &m.name)).strong());
                                        ui.label(
                                            RichText::new(disp(self.lang, &format!(
                                                "{} · {:.1}s",
                                                m.detail, m.duration_s
                                            )))
                                            .small()
                                            .color(pal().muted),
                                        );
                                        ui.horizontal(|ui| {
                                            if missing {
                                                chip(ui, tr(self.lang, "media.chip_missing"), pal().red);
                                            }
                                            if m.proxy_path.is_some() {
                                                chip(ui, tr(self.lang, "media.chip_proxy"), pal().green);
                                            }
                                            if self.waveforms.contains_key(&m.path) {
                                                chip(ui, tr(self.lang, "media.chip_wave"), pal().accent);
                                            }
                                        });
                                    });
                                });
                            })
                            .response
                            .interact(Sense::click());
                        if resp.clicked() {
                            self.selected_media = Some(i);
                            if !missing && m.kind != "caption" {
                                self.source_path = m.path.clone();
                                self.preview_frame_requested = -1;
                            }
                        }
                        ui.add_space(4.0);
                    }
                        });
                    if ui.button(tr(self.lang, "media.add_to_timeline")).clicked() {
                        add_clicked = true;
                    }
                    if add_clicked {
                        self.add_selected_to_timeline();
                    }
                    ui.separator();
                    if ui.button(tr(self.lang, "stage.probe")).clicked() {
                        self.emit(Command::Probe { source: self.source_path.clone() });
                    }
                    if ui.button(tr(self.lang, "stage.scene_detect")).clicked() {
                        self.emit(Command::SceneDetect { source: self.source_path.clone() });
                    }
                    if ui.button(tr(self.lang, "stage.silence_trim")).clicked() {
                        self.emit(Command::SilenceTrim {
                            source: self.source_path.clone(),
                            output: "ali-studio-trimmed.mp4".into(),
                        });
                    }
                });
                }
    /// Perf/cache round: background jobs (import/proxy/waveform/
    /// scopes/sync/beats) with measured progress + disk cache
    /// stats/clear. Percent shown only when measured.
    fn interchange_panel(&mut self, ui: &mut egui::Ui) {
        // Interchange round: EDL/FCPXML/XMEML/expanded OTIO/CSV
        // timeline export+import and SRT/WebVTT/ASS conversion.
        // Synchronous file ops; lossy fields land in the log.
        section_title(ui, tr(self.lang, "ix.title"));
        ui.label(RichText::new(tr(self.lang, "ix.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            ui.label(tr(self.lang, "ix.format"));
            for fmt in ali_studio::interchange::TIMELINE_FORMATS {
                if ui.selectable_label(self.ix_format == fmt, fmt.to_uppercase()).clicked() {
                    self.ix_format = fmt.to_string();
                    let ext = match fmt { "xmeml" => "xml", other => other };
                    self.ix_path = format!("ali-studio-timeline.{ext}");
                }
            }
        });
        ui.label(tr(self.lang, "ix.file"));
        ui.text_edit_singleline(&mut self.ix_path);
        ui.horizontal(|ui| {
            if ui.button(tr(self.lang, "ix.export")).clicked() {
                let project = self.project_snapshot();
                match ali_studio::interchange::export_timeline(
                    &project,
                    &self.ix_format.clone(),
                    std::path::Path::new(&self.ix_path.clone()),
                ) {
                    Ok(r) => {
                        self.log.push(format!("[ok] {}", r.line()));
                        for w in &r.warnings {
                            self.log.push(format!("  warning: {w}"));
                        }
                    }
                    Err(e) => self.log.push(format!("[{}] interchange export: {e}", ali_studio::mcp::error_kind(&e))),
                }
            }
            if ui.button(tr(self.lang, "ix.import")).clicked() {
                match ali_studio::interchange::import_timeline(
                    std::path::Path::new(&self.ix_path.clone()),
                    Some(&self.ix_format.clone()),
                    self.project.timeline.fps,
                ) {
                    Ok((project, r)) => {
                        self.log.push(format!("[ok] {}", r.line()));
                        for w in &r.warnings {
                            self.log.push(format!("  warning: {w}"));
                        }
                        self.project = project;
                        self.seq_stack.clear();
                        self.selected_clip = Some((0, 0));
                        self.playhead_frame = 0;
                    }
                    Err(e) => self.log.push(format!("[{}] interchange import: {e}", ali_studio::mcp::error_kind(&e))),
                }
            }
        });
        ui.separator();
        ui.label(tr(self.lang, "ix.sub_in"));
        ui.text_edit_singleline(&mut self.ix_sub_in);
        ui.label(tr(self.lang, "ix.sub_out"));
        ui.text_edit_singleline(&mut self.ix_sub_out);
        if ui.button(tr(self.lang, "ix.sub_convert")).clicked() {
            match ali_studio::interchange::convert_subtitles(
                std::path::Path::new(&self.ix_sub_in.clone()),
                std::path::Path::new(&self.ix_sub_out.clone()),
                None,
                None,
            ) {
                Ok(r) => {
                    self.log.push(format!("[ok] {}", r.line()));
                    for w in &r.warnings {
                        self.log.push(format!("  warning: {w}"));
                    }
                }
                Err(e) => self.log.push(format!("[{}] subtitle convert: {e}", ali_studio::mcp::error_kind(&e))),
            }
        }
    }

    fn jobs_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "jobs.title"));
        if self.jobs.is_empty() {
            ui.label(RichText::new(tr(self.lang, "jobs.empty"))
                .small().color(pal().muted));
        }
        for job in self.jobs.iter().rev() {
            let (state_key, col) = match job.state {
                worker::JobState::Queued => ("jobs.state.queued", pal().muted),
                worker::JobState::Running => ("jobs.state.running", pal().accent),
                worker::JobState::Done => ("jobs.state.done", pal().green),
                worker::JobState::Failed => ("jobs.state.failed", pal().red),
            };
            ui.horizontal(|ui| {
                chip(ui, tr(self.lang, state_key), col);
                ui.label(RichText::new(&job.label).small());
            });
            if let Some(pct) = job.percent {
                ui.add(egui::ProgressBar::new(pct.clamp(0.0, 1.0))
                    .show_percentage());
            } else if job.state == worker::JobState::Running {
                ui.spinner();
            }
            if !job.note.is_empty() {
                ui.label(RichText::new(&job.note).small().color(pal().muted));
            }
            ui.separator();
        }
        ui.separator();
        section_title(ui, tr(self.lang, "cache.title"));
        ui.horizontal(|ui| {
            if ui.button(tr(self.lang, "cache.refresh")).clicked() {
                let s = ali_studio::cache::cache_stats();
                self.cache_note = format!(
                    "{} entries · {:.1} MiB / {:.0} MiB cap · {}",
                    s.entries,
                    s.total_bytes as f64 / 1048576.0,
                    s.cap_bytes as f64 / 1048576.0,
                    s.root);
                for (kind, n, bytes) in &s.by_kind {
                    self.cache_note.push_str(&format!(
                        "\n  {kind}: {n} ({:.1} MiB)",
                        *bytes as f64 / 1048576.0));
                }
            }
            if ui.button(tr(self.lang, "cache.clear")).clicked() {
                match ali_studio::cache::clear_cache(None) {
                    Ok(r) => {
                        self.cache_note = format!(
                            "cleared {} entries, {:.1} MiB",
                            r.removed_entries,
                            r.removed_bytes as f64 / 1048576.0);
                        self.log.push(format!(
                            "cache cleared: {} entries", r.removed_entries));
                    }
                    Err(e) => self.log.push(format!("[input] cache clear: {e}")),
                }
            }
        });
        if !self.cache_note.is_empty() {
            ui.label(RichText::new(&self.cache_note).small().color(pal().muted));
        }
    }
    fn cap_request(&self, consent: bool) -> ali_studio::capture::CaptureRequest {
        ali_studio::capture::CaptureRequest {
            kind: self.cap_kind.clone(),
            device: if self.cap_device.trim().is_empty() {
                None
            } else {
                Some(self.cap_device.trim().to_string())
            },
            audio_device: if self.cap_audio_device.trim().is_empty() {
                None
            } else {
                Some(self.cap_audio_device.trim().to_string())
            },
            width: None,
            height: None,
            fps: self.cap_fps,
            duration_ms: (self.cap_duration_s.trim().parse::<f64>().unwrap_or(0.0)
                * 1000.0)
                .round() as u64,
            output: self.cap_output.trim().to_string(),
            consent,
        }
    }
    fn record_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "record.title"));
        ui.label(RichText::new(tr(self.lang, "record.warning"))
            .small().color(pal().muted));
        ui.label(RichText::new(tr(self.lang, "record.playback_note"))
            .small().color(pal().muted));
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "record.kind"));
            for (kind, key) in [
                ("screen", "record.screen"),
                ("webcam", "record.webcam"),
                ("mic", "record.mic"),
                ("screen_mic", "record.screen_mic"),
                ("webcam_mic", "record.webcam_mic"),
            ] {
                if ui.selectable_label(self.cap_kind == kind, tr(self.lang, key)).clicked() {
                    self.cap_kind = kind.to_string();
                    self.cap_armed = None;
                    self.cap_live_preview = false;
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "record.device"));
            if ui.text_edit_singleline(&mut self.cap_device).changed() {
                self.cap_armed = None;
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "record.audio_device"));
            if ui.text_edit_singleline(&mut self.cap_audio_device).changed() {
                self.cap_armed = None;
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "record.duration"));
            if ui.text_edit_singleline(&mut self.cap_duration_s).changed() {
                self.cap_armed = None;
            }
            ui.label("fps");
            if ui.add(egui::DragValue::new(&mut self.cap_fps).range(1..=120)).changed() {
                self.cap_armed = None;
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "record.countdown"));
            ui.add(egui::Slider::new(&mut self.cap_countdown_s, 0..=10));
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "record.output"));
            if ui.text_edit_singleline(&mut self.cap_output).changed() {
                self.cap_armed = None;
            }
        });
        ui.horizontal(|ui| {
            if ui.button(tr(self.lang, "record.devices")).clicked() {
                self.emit(Command::CaptureDevices);
            }
            if ui.button(tr(self.lang, "record.show_consent")).clicked() {
                match ali_studio::capture::capture_plan(&self.cap_request(false)) {
                    Ok(argv) => {
                        self.log.push(format!("capture consent prompt: {}", argv.join(" ")));
                        self.cap_armed = Some(argv);
                    }
                    Err(e) => {
                        self.cap_armed = None;
                        self.log.push(format!("[{}] capture plan refused: {e}",
                            e.mcp_kind()));
                    }
                }
            }
        });
        for line in &self.cap_devices {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
        if let Some(argv) = self.cap_armed.clone() {
            ui.separator();
            ui.label(RichText::new(argv.join(" ")).small().monospace());
            ui.checkbox(&mut self.cap_live_preview, tr(self.lang, "record.live_preview"));
            if let Some(until) = self.cap_countdown_until {
                let left = until.saturating_duration_since(std::time::Instant::now());
                chip(ui, format!("{} {:.1}s", tr(self.lang, "record.countdown"),
                    left.as_secs_f32()), pal().accent);
            } else if self.busy {
                chip(ui, tr(self.lang, "record.recording"), pal().red);
                if ui.button(tr(self.lang, "record.stop")).clicked() {
                    self.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
                    self.log.push("capture stop requested (ffmpeg killed; mkv stays playable)".into());
                }
            } else if ui.button(RichText::new(tr(self.lang, "record.confirm"))
                .strong().color(pal().accent)).clicked()
            {
                // Re-derive argv; any field edit since arming disarms.
                match ali_studio::capture::capture_plan(&self.cap_request(true)) {
                    Ok(now) if now == argv => {
                        let req = self.cap_request(true);
                        if self.cap_countdown_s == 0 {
                            self.emit(Command::Capture { req });
                        } else {
                            self.cap_pending = Some(req);
                            self.cap_countdown_until = Some(
                                std::time::Instant::now()
                                    + std::time::Duration::from_secs(
                                        self.cap_countdown_s as u64));
                            self.log.push(format!(
                                "capture countdown {}s…", self.cap_countdown_s));
                        }
                    }
                    Ok(_) => {
                        self.cap_armed = None;
                        self.log.push("[input] capture settings changed since consent prompt — show the command again".into());
                    }
                    Err(e) => {
                        self.cap_armed = None;
                        self.log.push(format!("[{}] capture refused: {e}",
                            e.mcp_kind()));
                    }
                }
            }
        }
    }

    fn smart_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "smart.title"));
        ui.label(RichText::new(tr(self.lang, "smart.note"))
            .small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for (action, key) in [
                ("contact-sheet", "smart.contact"),
                ("duplicates", "smart.duplicates"),
                ("auto-chapters", "smart.chapters"),
                ("highlight", "smart.highlight"),
                ("filler-remove", "smart.filler"),
            ] {
                if ui.selectable_label(self.smart_action == action, tr(self.lang, key)).clicked() {
                    self.smart_action = action.to_string();
                    self.smart_output = match action {
                        "contact-sheet" => "ali-studio-contact-sheet.png".into(),
                        "highlight" => "ali-studio-highlight.mp4".into(),
                        "filler-remove" => "ali-studio-clean.mp4".into(),
                        _ => String::new(),
                    };
                }
            }
        });
        match self.smart_action.as_str() {
            "contact-sheet" => {
                ui.horizontal(|ui| {
                    for (mode, key) in [
                        ("interval", "smart.mode_interval"),
                        ("scenes", "smart.mode_scenes"),
                    ] {
                        if ui.selectable_label(self.smart_mode == mode, tr(self.lang, key)).clicked() {
                            self.smart_mode = mode.to_string();
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(tr(self.lang, "smart.count"));
                    ui.add(egui::DragValue::new(&mut self.smart_count).range(1..=100));
                    ui.label(tr(self.lang, "smart.cols"));
                    ui.add(egui::DragValue::new(&mut self.smart_cols).range(0..=20));
                });
            }
            "duplicates" => {
                ui.label(RichText::new(tr(self.lang, "smart.dup_note"))
                    .small().color(pal().muted));
            }
            "auto-chapters" => {
                ui.horizontal(|ui| {
                    ui.label(tr(self.lang, "smart.min_chapter"));
                    ui.text_edit_singleline(&mut self.smart_min_chapter_s);
                });
                ui.label(RichText::new(tr(self.lang, "smart.chapters_note"))
                    .small().color(pal().muted));
            }
            "highlight" => {
                ui.horizontal(|ui| {
                    ui.label(tr(self.lang, "smart.target"));
                    ui.text_edit_singleline(&mut self.smart_target_s);
                });
                ui.horizontal(|ui| {
                    ui.label(tr(self.lang, "smart.segment"));
                    ui.text_edit_singleline(&mut self.smart_segment_s);
                });
            }
            _ => {
                ui.horizontal(|ui| {
                    ui.label(tr(self.lang, "smart.words"));
                    ui.text_edit_singleline(&mut self.smart_words_path);
                });
                ui.horizontal(|ui| {
                    ui.label(tr(self.lang, "smart.max_gap"));
                    ui.text_edit_singleline(&mut self.smart_max_gap_ms);
                });
            }
        }
        if matches!(self.smart_action.as_str(),
            "contact-sheet" | "highlight" | "filler-remove") {
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "smart.output"));
                ui.text_edit_singleline(&mut self.smart_output);
            });
        }
        if ui.button(RichText::new(tr(self.lang, "smart.run"))
            .strong().color(pal().accent)).clicked()
        {
            let secs = |v: &str, d: f64| {
                (v.parse::<f64>().unwrap_or(d) * 1000.0).round() as u64
            };
            let job = crate::worker::SmartJob {
                action: self.smart_action.clone(),
                source: self.effective_source().0,
                output: self.smart_output.clone(),
                mode: self.smart_mode.clone(),
                count: self.smart_count,
                cols: self.smart_cols,
                target_ms: secs(&self.smart_target_s, 30.0),
                segment_ms: secs(&self.smart_segment_s, 5.0),
                min_chapter_ms: secs(&self.smart_min_chapter_s, 30.0),
                words_path: self.smart_words_path.clone(),
                max_gap_ms: self.smart_max_gap_ms.trim().parse().ok(),
                files: self.media.iter()
                    .map(|m| m.path.clone())
                    .filter(|p| !p.starts_with("media/"))
                    .collect(),
            };
            self.emit(Command::SmartLocal { job });
        }
        for line in &self.smart_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }

    fn three_d_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "d3.title"));
        ui.label(RichText::new(tr(self.lang, "d3.note"))
            .small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for (action, key) in [
                ("model", "d3.model"),
                ("text", "d3.text"),
                ("cube", "d3.cube"),
            ] {
                if ui.selectable_label(self.d3_action == action, tr(self.lang, key)).clicked() {
                    self.d3_action = action.to_string();
                }
            }
        });
        match self.d3_action.as_str() {
            "model" => {
                ui.horizontal(|ui| {
                    ui.label(tr(self.lang, "d3.model_path"));
                    ui.text_edit_singleline(&mut self.d3_model_path);
                    if ui.button(tr(self.lang, "d3.browse")).clicked() {
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter("3d model", &["obj", "gltf", "glb"])
                            .pick_file()
                        {
                            self.d3_model_path = path.display().to_string();
                        }
                    }
                });
            }
            "text" => {
                ui.horizontal(|ui| {
                    ui.label(tr(self.lang, "d3.text_label"));
                    ui.text_edit_singleline(&mut self.d3_text);
                });
                ui.horizontal(|ui| {
                    ui.label(tr(self.lang, "d3.depth"));
                    ui.add(egui::DragValue::new(&mut self.d3_depth)
                        .range(0.01..=2.0).speed(0.01));
                });
            }
            _ => {}
        }
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.width"));
            ui.add(egui::DragValue::new(&mut self.d3_width).range(16..=3840));
            ui.label(tr(self.lang, "d3.height"));
            ui.add(egui::DragValue::new(&mut self.d3_height).range(16..=3840));
            ui.label(tr(self.lang, "d3.fps"));
            ui.add(egui::DragValue::new(&mut self.d3_fps).range(1..=120));
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.duration"));
            ui.text_edit_singleline(&mut self.d3_duration_s);
            ui.label(tr(self.lang, "d3.shading"));
            for (shading, key) in [("flat", "d3.flat"), ("lambert", "d3.lambert")] {
                if ui.selectable_label(self.d3_shading == shading, tr(self.lang, key)).clicked() {
                    self.d3_shading = shading.to_string();
                }
            }
        });
        ui.checkbox(&mut self.d3_orbit, tr(self.lang, "d3.orbit"));
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.azimuth"));
            ui.add(egui::DragValue::new(&mut self.d3_azimuth).range(-360.0..=360.0));
            ui.label(tr(self.lang, "d3.elevation"));
            ui.add(egui::DragValue::new(&mut self.d3_elevation).range(-89.0..=89.0));
            ui.label(tr(self.lang, "d3.spin"));
            ui.add(egui::DragValue::new(&mut self.d3_spin).range(-720.0..=720.0));
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.color"));
            ui.text_edit_singleline(&mut self.d3_color);
            ui.label(tr(self.lang, "d3.background"));
            ui.text_edit_singleline(&mut self.d3_background);
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.d3_wireframe, tr(self.lang, "d3.wireframe"));
            ui.checkbox(&mut self.d3_shadow, tr(self.lang, "d3.shadow"));
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.d3_output);
        });
        if ui.button(RichText::new(tr(self.lang, "d3.run"))
            .strong().color(pal().accent)).clicked()
        {
            let lower = self.d3_model_path.to_ascii_lowercase();
            let (action, source, text) = match self.d3_action.as_str() {
                "text" => ("text".to_string(), None, Some(self.d3_text.clone())),
                "model" => (
                    if lower.ends_with(".obj") { "obj" } else { "gltf" }.to_string(),
                    Some(self.d3_model_path.clone()),
                    None,
                ),
                _ => ("cube".to_string(), None, None),
            };
            let duration_ms = (self.d3_duration_s.parse::<f64>().unwrap_or(3.0)
                * 1000.0).round() as u64;
            let req = ali_studio::scene3d::Scene3dRequest {
                action,
                source,
                text,
                output: self.d3_output.clone(),
                width: self.d3_width,
                height: self.d3_height,
                fps: self.d3_fps,
                duration_ms,
                at_ms: 0,
                background: Some(self.d3_background.clone()),
                background_bottom: None,
                color: Some(self.d3_color.clone()),
                depth: self.d3_depth,
                font_path: None,
                shading: self.d3_shading.clone(),
                orbit: self.d3_orbit,
                azimuth_deg: self.d3_azimuth,
                elevation_deg: self.d3_elevation,
                distance: None,
                fov_deg: 40.0,
                spin_deg_per_sec: self.d3_spin,
                camera_keys: Vec::new(),
                light_dir: [-0.5, 0.8, 0.6],
                ambient: 0.25,
                specular: 0.2,
                wireframe: self.d3_wireframe,
                shadow: self.d3_shadow,
                cull_backfaces: true,
                frames_dir: None,
            };
            self.emit(Command::Render3d { req });
        }
        for line in &self.d3_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }

    fn vfx_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "vfx.title"));
        ui.label(RichText::new(tr(self.lang, "vfx.note"))
            .small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in [
                "particles", "light-leak", "flare", "glitch",
                "rgb-split", "scanlines", "vhs", "film-grain",
                "speed-lines",
            ] {
                let key = format!("vfx.action.{action}");
                if ui.selectable_label(self.vfx_action == action, tr(self.lang, &key)).clicked() {
                    self.vfx_action = action.to_string();
                }
            }
        });
        if self.vfx_action == "particles" {
            ui.horizontal_wrapped(|ui| {
                for preset in ["fire", "sparkles", "snow", "confetti"] {
                    let key = format!("vfx.preset.{preset}");
                    if ui.selectable_label(self.vfx_preset == preset, tr(self.lang, &key)).clicked() {
                        self.vfx_preset = preset.to_string();
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "vfx.count"));
                ui.add(egui::DragValue::new(&mut self.vfx_count).range(0..=20000));
                ui.label(tr(self.lang, "vfx.gravity"));
                ui.text_edit_singleline(&mut self.vfx_gravity);
            });
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "vfx.wind_x"));
                ui.add(egui::DragValue::new(&mut self.vfx_wind_x).range(-2000.0..=2000.0));
                ui.label(tr(self.lang, "vfx.wind_y"));
                ui.add(egui::DragValue::new(&mut self.vfx_wind_y).range(-2000.0..=2000.0));
            });
        }
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.vfx_use_source, tr(self.lang, "vfx.use_source"));
            ui.checkbox(&mut self.vfx_transparent, tr(self.lang, "vfx.transparent"));
        });
        if self.vfx_use_source {
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "vfx.source"));
                ui.text_edit_singleline(&mut self.vfx_source);
                if ui.button(tr(self.lang, "d3.browse")).clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("video", &["mp4", "mov", "mkv", "webm", "avi"])
                        .pick_file()
                    {
                        self.vfx_source = path.display().to_string();
                    }
                }
            });
        }
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.width"));
            ui.add(egui::DragValue::new(&mut self.vfx_width).range(16..=3840));
            ui.label(tr(self.lang, "d3.height"));
            ui.add(egui::DragValue::new(&mut self.vfx_height).range(16..=3840));
            ui.label(tr(self.lang, "d3.fps"));
            ui.add(egui::DragValue::new(&mut self.vfx_fps).range(1..=120));
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.duration"));
            ui.text_edit_singleline(&mut self.vfx_duration_s);
            ui.label(tr(self.lang, "vfx.intensity"));
            ui.add(egui::Slider::new(&mut self.vfx_intensity, 0.0..=2.0));
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "vfx.seed"));
            ui.text_edit_singleline(&mut self.vfx_seed);
            ui.label(tr(self.lang, "vfx.color"));
            ui.text_edit_singleline(&mut self.vfx_color);
            ui.label(tr(self.lang, "d3.background"));
            ui.text_edit_singleline(&mut self.vfx_background);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.vfx_output);
        });
        if ui.button(RichText::new(tr(self.lang, "vfx.run"))
            .strong().color(pal().accent)).clicked()
        {
            let req = ali_studio::vfx::VfxRequest {
                action: self.vfx_action.clone(),
                preset: self.vfx_preset.clone(),
                source: if self.vfx_use_source && !self.vfx_source.trim().is_empty() {
                    Some(self.vfx_source.clone())
                } else {
                    None
                },
                output: self.vfx_output.clone(),
                width: self.vfx_width,
                height: self.vfx_height,
                fps: self.vfx_fps,
                duration_ms: (self.vfx_duration_s.parse::<f64>().unwrap_or(3.0)
                    * 1000.0).round() as u64,
                at_ms: 0,
                background: Some(self.vfx_background.clone()),
                transparent: self.vfx_transparent,
                seed: self.vfx_seed.parse().unwrap_or(42),
                intensity: self.vfx_intensity,
                count: self.vfx_count,
                gravity: self.vfx_gravity.parse().ok(),
                wind: [self.vfx_wind_x, self.vfx_wind_y],
                emitter_keys: Vec::new(),
                color: if self.vfx_color.trim().is_empty() {
                    None
                } else {
                    Some(self.vfx_color.clone())
                },
                frames_dir: None,
            };
            self.emit(Command::RenderVfx { req });
        }
        for line in &self.vfx_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn audio_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "audio.title"));
        ui.label(RichText::new(tr(self.lang, "audio.note"))
            .small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["music", "sfx", "voice", "metronome"] {
                let key = format!("audio.action.{action}");
                if ui.selectable_label(self.audio_action == action, tr(self.lang, &key)).clicked() {
                    self.audio_action = action.to_string();
                    // Keep preset valid per action.
                    self.audio_preset = match action {
                        "voice" => "pitch".into(),
                        _ => "whoosh".into(),
                    };
                }
            }
        });
        if self.audio_action == "music" {
            ui.horizontal_wrapped(|ui| {
                for mood in ["calm", "epic", "happy", "dark"] {
                    let key = format!("audio.mood.{mood}");
                    if ui.selectable_label(self.audio_mood == mood, tr(self.lang, &key)).clicked() {
                        self.audio_mood = mood.to_string();
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "audio.key"));
                ui.text_edit_singleline(&mut self.audio_key);
            });
        }
        if self.audio_action == "sfx" || self.audio_action == "voice" {
            let presets: &[&str] = if self.audio_action == "sfx" {
                &["whoosh", "pop", "click", "riser", "impact", "notification"]
            } else {
                &["pitch", "robot", "echo", "telephone"]
            };
            ui.horizontal_wrapped(|ui| {
                for preset in presets {
                    let key = format!("audio.preset.{preset}");
                    if ui.selectable_label(self.audio_preset == *preset, tr(self.lang, &key)).clicked() {
                        self.audio_preset = preset.to_string();
                    }
                }
            });
        }
        if self.audio_action == "voice" {
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "audio.source"));
                ui.text_edit_singleline(&mut self.audio_source);
                if ui.button(tr(self.lang, "d3.browse")).clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("audio/video", &["wav", "mp3", "m4a", "ogg", "flac", "mp4", "mov", "mkv"])
                        .pick_file()
                    {
                        self.audio_source = path.display().to_string();
                    }
                }
            });
            if self.audio_preset == "pitch" {
                ui.horizontal(|ui| {
                    ui.label(tr(self.lang, "audio.semitones"));
                    ui.add(egui::Slider::new(&mut self.audio_semitones, -12.0..=12.0));
                });
            }
        }
        if self.audio_action == "music" || self.audio_action == "metronome" {
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "audio.bpm"));
                ui.text_edit_singleline(&mut self.audio_bpm);
            });
        }
        if self.audio_action == "metronome" {
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "audio.bars"));
                ui.add(egui::DragValue::new(&mut self.audio_bars).range(0..=512));
                ui.label(tr(self.lang, "audio.beats"));
                ui.add(egui::DragValue::new(&mut self.audio_beats).range(1..=12));
            });
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "audio.count_in"));
                ui.add(egui::DragValue::new(&mut self.audio_count_in).range(0..=8));
                ui.checkbox(&mut self.audio_count_in_only, tr(self.lang, "audio.count_in_only"));
            });
        }
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.duration"));
            ui.text_edit_singleline(&mut self.audio_duration_s);
            ui.label(tr(self.lang, "vfx.intensity"));
            ui.add(egui::Slider::new(&mut self.audio_intensity, 0.0..=2.0));
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "vfx.seed"));
            ui.text_edit_singleline(&mut self.audio_seed);
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.audio_output);
        });
        if ui.button(RichText::new(tr(self.lang, "audio.run"))
            .strong().color(pal().accent)).clicked()
        {
            let req = ali_studio::audio_synth::AudioSynthRequest {
                action: self.audio_action.clone(),
                output: self.audio_output.clone(),
                source: if self.audio_source.trim().is_empty() {
                    None
                } else {
                    Some(self.audio_source.clone())
                },
                mood: self.audio_mood.clone(),
                preset: self.audio_preset.clone(),
                bpm: self.audio_bpm.parse().unwrap_or(0.0),
                key: self.audio_key.clone(),
                duration_ms: (self.audio_duration_s.parse::<f64>().unwrap_or(0.0)
                    * 1000.0).round() as u64,
                seed: self.audio_seed.parse().unwrap_or(42),
                intensity: self.audio_intensity,
                semitones: self.audio_semitones,
                echo_delay_ms: 180,
                echo_decay: 0.35,
                bars: self.audio_bars,
                beats_per_bar: self.audio_beats,
                count_in_bars: self.audio_count_in,
                count_in_only: self.audio_count_in_only,
            };
            self.emit(Command::AudioSynth { req });
        }
        for line in &self.audio_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn photo_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "photo.title"));
        ui.label(RichText::new(tr(self.lang, "photo.note"))
            .small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["slideshow", "collage", "before-after",
                           "beat-sync", "parallax", "orient"] {
                let key = format!("photo.action.{action}");
                if ui.selectable_label(self.photo_action == action, tr(self.lang, &key)).clicked() {
                    self.photo_action = action.to_string();
                    self.photo_output = match action {
                        "collage" => "ali-studio-collage.mp4".into(),
                        "before-after" => "ali-studio-before-after.mp4".into(),
                        "beat-sync" => "ali-studio-beat-sync.mp4".into(),
                        "parallax" => "ali-studio-parallax.mp4".into(),
                        "orient" => "ali-studio-oriented.png".into(),
                        _ => "ali-studio-slideshow.mp4".into(),
                    };
                }
            }
        });
        let img_filter: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff"];
        if ["slideshow", "collage", "beat-sync"].contains(&self.photo_action.as_str()) {
            ui.label(tr(self.lang, "photo.photos"));
            ui.add(egui::TextEdit::multiline(&mut self.photo_paths)
                .desired_rows(4).desired_width(f32::INFINITY));
            if ui.button(tr(self.lang, "photo.add_photos")).clicked() {
                if let Some(files) = rfd::FileDialog::new()
                    .add_filter("photo", img_filter).pick_files()
                {
                    for f in files {
                        if !self.photo_paths.is_empty()
                            && !self.photo_paths.ends_with('\n') {
                            self.photo_paths.push('\n');
                        }
                        self.photo_paths.push_str(&f.display().to_string());
                    }
                }
            }
        }
        if self.photo_action == "before-after" {
            for (label_key, field) in [
                ("photo.before", &mut self.photo_before),
                ("photo.after", &mut self.photo_after),
            ] {
                ui.horizontal(|ui| {
                    ui.label(tr(self.lang, label_key));
                    ui.text_edit_singleline(field);
                    if ui.button(tr(self.lang, "d3.browse")).clicked() {
                        if let Some(f) = rfd::FileDialog::new()
                            .add_filter("photo", img_filter).pick_file()
                        {
                            *field = f.display().to_string();
                        }
                    }
                });
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(tr(self.lang, "photo.sweep"));
                for sweep in ["ping-pong", "forward", "reverse"] {
                    let key = format!("photo.sweep.{sweep}");
                    if ui.selectable_label(self.photo_sweep == sweep, tr(self.lang, &key)).clicked() {
                        self.photo_sweep = sweep.to_string();
                    }
                }
            });
        }
        if self.photo_action == "parallax" || self.photo_action == "orient" {
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "photo.source"));
                ui.text_edit_singleline(&mut self.photo_source);
                if ui.button(tr(self.lang, "d3.browse")).clicked() {
                    if let Some(f) = rfd::FileDialog::new()
                        .add_filter("photo", img_filter).pick_file()
                    {
                        self.photo_source = f.display().to_string();
                    }
                }
            });
        }
        if self.photo_action == "parallax" {
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "photo.depth"));
                ui.text_edit_singleline(&mut self.photo_depth);
                if ui.button(tr(self.lang, "d3.browse")).clicked() {
                    if let Some(f) = rfd::FileDialog::new()
                        .add_filter("photo", img_filter).pick_file()
                    {
                        self.photo_depth = f.display().to_string();
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "photo.strength"));
                ui.add(egui::Slider::new(&mut self.photo_strength, 1.0..=80.0));
            });
        }
        if self.photo_action != "orient" {
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "photo.music"));
                ui.text_edit_singleline(&mut self.photo_music);
                if ui.button(tr(self.lang, "d3.browse")).clicked() {
                    if let Some(f) = rfd::FileDialog::new()
                        .add_filter("audio", &["wav", "mp3", "m4a", "ogg", "flac"])
                        .pick_file()
                    {
                        self.photo_music = f.display().to_string();
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "photo.per_photo"));
                ui.text_edit_singleline(&mut self.photo_duration_s);
                ui.label(tr(self.lang, "photo.transition_ms"));
                ui.text_edit_singleline(&mut self.photo_transition_ms);
            });
        }
        if ["slideshow", "collage", "beat-sync"].contains(&self.photo_action.as_str()) {
            ui.checkbox(&mut self.photo_ken_burns, tr(self.lang, "photo.ken_burns"));
            ui.horizontal_wrapped(|ui| {
                ui.label(tr(self.lang, "photo.motion"));
                for motion in ["auto", "zoom-in", "zoom-out", "pan-left",
                               "pan-right", "pan-up", "pan-down", "none"] {
                    let key = format!("photo.motion.{motion}");
                    if ui.selectable_label(self.photo_motion == motion, tr(self.lang, &key)).clicked() {
                        self.photo_motion = motion.to_string();
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "photo.zoom"));
                ui.add(egui::Slider::new(&mut self.photo_zoom, 1.0..=2.0));
            });
        }
        if self.photo_action == "collage" {
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "photo.cols"));
                ui.add(egui::DragValue::new(&mut self.photo_cols).range(0..=12));
                ui.label(tr(self.lang, "photo.rows"));
                ui.add(egui::DragValue::new(&mut self.photo_rows).range(0..=12));
                ui.label(tr(self.lang, "photo.gap"));
                ui.add(egui::DragValue::new(&mut self.photo_gap).range(0..=128));
            });
        }
        if self.photo_action == "beat-sync" {
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "photo.beats_per_photo"));
                ui.add(egui::DragValue::new(&mut self.photo_beats).range(1..=16));
            });
        }
        ui.checkbox(&mut self.photo_apply_exif, tr(self.lang, "photo.apply_exif"));
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.photo_output);
        });
        if ui.button(RichText::new(tr(self.lang, "photo.run"))
            .strong().color(pal().accent)).clicked()
        {
            let photos: Vec<String> = self.photo_paths.lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect();
            let opt = |v: &String| {
                if v.trim().is_empty() { None } else { Some(v.clone()) }
            };
            let req = ali_studio::photo::PhotoRequest {
                action: self.photo_action.clone(),
                output: self.photo_output.clone(),
                photos,
                before: opt(&self.photo_before),
                after: opt(&self.photo_after),
                source: opt(&self.photo_source),
                depth_map: opt(&self.photo_depth),
                music: opt(&self.photo_music),
                width: 1280,
                height: 720,
                fps: 30,
                duration_ms: (self.photo_duration_s.parse::<f64>().unwrap_or(0.0)
                    * 1000.0).round() as u64,
                transition_ms: self.photo_transition_ms.parse().unwrap_or(0),
                transition: "fade".into(),
                ken_burns: self.photo_ken_burns,
                motion: self.photo_motion.clone(),
                zoom: self.photo_zoom,
                fit: "cover".into(),
                background: "101018".into(),
                cols: self.photo_cols,
                rows: self.photo_rows,
                gap_px: self.photo_gap,
                slider_direction: "horizontal".into(),
                sweep: self.photo_sweep.clone(),
                before_label: String::new(),
                after_label: String::new(),
                font_path: None,
                beats_per_photo: self.photo_beats,
                cycle: true,
                strength_px: self.photo_strength,
                parallax_direction: "horizontal".into(),
                apply_exif: self.photo_apply_exif,
            };
            self.emit(Command::Photo { req });
        }
        for line in &self.photo_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn social_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "social.title"));
        ui.label(RichText::new(tr(self.lang, "social.note"))
            .small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["safe-zone", "captions", "hook", "progress-bar",
                           "loop-detect", "thumbnails", "draft"] {
                let key = format!("social.action.{action}");
                if ui.selectable_label(self.social_action == action, tr(self.lang, &key)).clicked() {
                    self.social_action = action.to_string();
                    self.social_output = match action {
                        "safe-zone" => "ali-studio-safe-zone.png".into(),
                        "captions" => "ali-studio-captions.mp4".into(),
                        "hook" => "ali-studio-hook.mp4".into(),
                        "progress-bar" => "ali-studio-progress.mp4".into(),
                        "loop-detect" => "ali-studio-loop.mp4".into(),
                        "thumbnails" => "ali-studio-thumb".into(),
                        _ => "ali-studio-draft.txt".into(),
                    };
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tr(self.lang, "social.platform"));
            for platform in ["tiktok", "reels", "shorts"] {
                if ui.selectable_label(self.social_platform == platform, platform).clicked() {
                    self.social_platform = platform.to_string();
                }
            }
        });
        ui.checkbox(&mut self.social_overlay, tr(self.lang, "social.overlay"));
        if self.social_action == "captions" {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr(self.lang, "social.style"));
                for style in ["hormozi", "karaoke", "minimal", "bold"] {
                    if ui.selectable_label(self.social_style == style, style).clicked() {
                        self.social_style = style.to_string();
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "social.srt"));
                ui.text_edit_singleline(&mut self.social_srt);
                if ui.button(tr(self.lang, "d3.browse")).clicked() {
                    if let Some(f) = rfd::FileDialog::new()
                        .add_filter("srt", &["srt"]).pick_file()
                    {
                        self.social_srt = f.display().to_string();
                    }
                }
            });
        }
        if ["hook", "thumbnails"].contains(&self.social_action.as_str()) {
            ui.label(tr(self.lang, "social.text"));
            ui.text_edit_singleline(&mut self.social_text);
        }
        if self.social_action == "hook" {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr(self.lang, "social.template"));
                for tpl in ["question", "number", "warning", "curiosity",
                            "pov", "mistake", "before-after", "plain"] {
                    if ui.selectable_label(self.social_template == tpl, tpl).clicked() {
                        self.social_template = tpl.to_string();
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "social.duration_s"));
                ui.text_edit_singleline(&mut self.social_duration_s);
            });
        }
        if self.social_action == "progress-bar" {
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "social.bar_height"));
                ui.add(egui::DragValue::new(&mut self.social_bar_height).range(2..=64));
            });
        }
        if self.social_action == "thumbnails" {
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "social.variants"));
                ui.add(egui::DragValue::new(&mut self.social_variants).range(2..=6));
            });
        }
        if self.social_action == "draft" {
            ui.label(tr(self.lang, "social.transcript"));
            ui.add(egui::TextEdit::multiline(&mut self.social_transcript)
                .desired_rows(5).desired_width(f32::INFINITY));
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(tr(self.lang, "social.language"));
            for lang in ["auto", "fa", "en"] {
                if ui.selectable_label(self.social_language == lang, lang).clicked() {
                    self.social_language = lang.to_string();
                }
            }
            ui.label(tr(self.lang, "social.color"));
            ui.text_edit_singleline(&mut self.social_color);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.social_output);
        });
        if ui.button(RichText::new(tr(self.lang, "social.run"))
            .strong().color(pal().accent)).clicked()
        {
            let opt = |v: &String| {
                if v.trim().is_empty() { None } else { Some(v.clone()) }
            };
            let req = ali_studio::social::SocialRequest {
                action: self.social_action.clone(),
                source: opt(&self.source_path),
                output: self.social_output.clone(),
                platform: self.social_platform.clone(),
                style: self.social_style.clone(),
                srt_path: opt(&self.social_srt),
                cues: Vec::new(),
                words: Vec::new(),
                text: self.social_text.clone(),
                template: self.social_template.clone(),
                duration_ms: (self.social_duration_s.parse::<f64>().unwrap_or(0.0)
                    * 1000.0).round() as u64,
                color: self.social_color.clone(),
                bar_height: self.social_bar_height,
                variants: self.social_variants,
                transcript: self.social_transcript.clone(),
                transcript_path: None,
                language: self.social_language.clone(),
                font_path: None,
                width: 0,
                height: 0,
                at_ms: 0,
            };
            self.emit(Command::Social { req });
        }
        for line in &self.social_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }

    fn qc_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "qc.title"));
        ui.label(RichText::new(tr(self.lang, "qc.note"))
            .small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["check", "fix"] {
                let key = format!("qc.action.{action}");
                if ui.selectable_label(self.qc_action == action, tr(self.lang, &key)).clicked() {
                    self.qc_action = action.to_string();
                    self.qc_output = if action == "fix" {
                        "ali-studio-qc-fixed.mp4".into()
                    } else {
                        "ali-studio-qc-report.html".into()
                    };
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tr(self.lang, "qc.preset"));
            for preset in ["youtube", "tv", "podcast", "social"] {
                if ui.selectable_label(self.qc_preset == preset, preset).clicked() {
                    self.qc_preset = preset.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "qc.srt"));
            ui.text_edit_singleline(&mut self.qc_srt);
            if ui.button(tr(self.lang, "d3.browse")).clicked() {
                if let Some(f) = rfd::FileDialog::new()
                    .add_filter("srt", &["srt"]).pick_file()
                {
                    self.qc_srt = f.display().to_string();
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tr(self.lang, "qc.platform"));
            for platform in ["", "tiktok", "reels", "shorts"] {
                let label = if platform.is_empty() { "-" } else { platform };
                if ui.selectable_label(self.qc_platform == platform, label).clicked() {
                    self.qc_platform = platform.to_string();
                }
            }
            ui.label(tr(self.lang, "qc.language"));
            for lang in ["auto", "fa", "en"] {
                if ui.selectable_label(self.qc_language == lang, lang).clicked() {
                    self.qc_language = lang.to_string();
                }
            }
        });
        if self.qc_action == "fix" {
            ui.checkbox(&mut self.qc_fix_trim, tr(self.lang, "qc.fix_trim"));
            ui.checkbox(&mut self.qc_fix_loudness, tr(self.lang, "qc.fix_loudness"));
        }
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.qc_output);
        });
        if ui.button(RichText::new(tr(self.lang, "qc.run"))
            .strong().color(pal().accent)).clicked()
        {
            let opt = |v: &String| {
                if v.trim().is_empty() { None } else { Some(v.clone()) }
            };
            let req = ali_studio::qc::QcRequest {
                action: self.qc_action.clone(),
                source: opt(&self.source_path),
                output: self.qc_output.clone(),
                preset: self.qc_preset.clone(),
                srt_path: opt(&self.qc_srt),
                language: self.qc_language.clone(),
                platform: self.qc_platform.clone(),
                fix_trim: self.qc_fix_trim,
                fix_loudness: self.qc_fix_loudness,
                ..Default::default()
            };
            self.emit(Command::Qc { req });
        }
        for line in &self.qc_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }

    fn grade_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "grade.title"));
        ui.label(RichText::new(tr(self.lang, "grade.note"))
            .small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["grade", "curves", "match", "lut-export", "stats"] {
                let key = format!("grade.action.{action}");
                if ui.selectable_label(self.grade_action == action, tr(self.lang, &key)).clicked() {
                    self.grade_action = action.to_string();
                    self.grade_output = match action {
                        "lut-export" => "ali-studio-look.cube".into(),
                        "stats" => "ali-studio-stats.json".into(),
                        _ => "ali-studio-graded.mp4".into(),
                    };
                }
            }
        });
        // Wheels: lift / gamma / gain per channel.
        for (label_key, vals, range) in [
            ("grade.lift", &mut self.grade_lift, -0.5f32..=0.5f32),
            ("grade.gamma", &mut self.grade_gamma, -0.9f32..=2.0f32),
            ("grade.gain", &mut self.grade_gain, 0.0f32..=3.0f32),
        ] {
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, label_key));
                for (i, ch) in ["R", "G", "B"].iter().enumerate() {
                    ui.label(*ch);
                    ui.add(egui::DragValue::new(&mut vals[i])
                        .range(range.clone()).speed(0.01).fixed_decimals(2));
                }
            });
        }
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "grade.saturation"));
            ui.add(egui::Slider::new(&mut self.grade_saturation, 0.0..=3.0));
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "grade.curve_mid"));
            ui.add(egui::Slider::new(&mut self.grade_curve_mid, 0.05..=0.95));
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tr(self.lang, "grade.hsl"));
            ui.label("hue");
            ui.add(egui::DragValue::new(&mut self.grade_hsl_center)
                .range(0.0..=359.0).speed(1.0).fixed_decimals(0));
            ui.label(tr(self.lang, "grade.hsl_width"));
            ui.add(egui::DragValue::new(&mut self.grade_hsl_width)
                .range(0.0..=360.0).speed(1.0).fixed_decimals(0));
            ui.label(tr(self.lang, "grade.hsl_shift"));
            ui.add(egui::DragValue::new(&mut self.grade_hsl_shift)
                .range(-180.0..=180.0).speed(1.0).fixed_decimals(0));
            ui.label(tr(self.lang, "grade.hsl_sat"));
            ui.add(egui::DragValue::new(&mut self.grade_hsl_sat)
                .range(0.0..=3.0).speed(0.01).fixed_decimals(2));
        });
        if self.grade_action == "match" {
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "grade.reference"));
                ui.text_edit_singleline(&mut self.grade_reference);
                if ui.button(tr(self.lang, "d3.browse")).clicked() {
                    if let Some(f) = rfd::FileDialog::new().pick_file() {
                        self.grade_reference = f.display().to_string();
                    }
                }
            });
        }
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.grade_output);
        });
        if ui.button(RichText::new(tr(self.lang, "grade.run"))
            .strong().color(pal().accent)).clicked()
        {
            let opt = |v: &String| {
                if v.trim().is_empty() { None } else { Some(v.clone()) }
            };
            let mid = self.grade_curve_mid as f64;
            let curves = if (mid - 0.5).abs() > 0.001 {
                ali_studio::grade::CurveSet {
                    master: vec![[0.0, 0.0], [0.5, mid], [1.0, 1.0]],
                    ..Default::default()
                }
            } else {
                ali_studio::grade::CurveSet::default()
            };
            let req = ali_studio::grade::GradeRequest {
                action: self.grade_action.clone(),
                source: opt(&self.source_path),
                output: self.grade_output.clone(),
                reference: opt(&self.grade_reference),
                lift: self.grade_lift.map(|v| v as f64),
                gamma: self.grade_gamma.map(|v| v as f64),
                gain: self.grade_gain.map(|v| v as f64),
                saturation: self.grade_saturation as f64,
                curves,
                hsl: ali_studio::grade::HslQualifier {
                    hue_center_deg: self.grade_hsl_center as f64,
                    hue_width_deg: self.grade_hsl_width as f64,
                    hue_shift_deg: self.grade_hsl_shift as f64,
                    sat_scale: self.grade_hsl_sat as f64,
                    lum_scale: 1.0,
                },
                ..Default::default()
            };
            self.emit(Command::Grade { req });
        }
        for line in &self.grade_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn restore_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "restore.title"));
        ui.label(RichText::new(tr(self.lang, "restore.note"))
            .small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["declip", "declick", "hum", "wind", "denoise", "dialogue", "chain", "analyze"] {
                let key = format!("restore.action.{action}");
                if ui.selectable_label(self.restore_action == action, tr(self.lang, &key)).clicked() {
                    self.restore_action = action.to_string();
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tr(self.lang, "restore.preset"));
            for preset in ["clarity", "warm", "podcast", "broadcast"] {
                if ui.selectable_label(self.restore_preset == preset, preset).clicked() {
                    self.restore_preset = preset.to_string();
                }
            }
            ui.label(tr(self.lang, "restore.hum_hz"));
            for hz in ["50", "60"] {
                if ui.selectable_label(self.restore_hum_hz == hz, hz).clicked() {
                    self.restore_hum_hz = hz.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "restore.nr"));
            ui.add(egui::Slider::new(&mut self.restore_nr, 0.0..=40.0));
        });
        if self.restore_action == "chain" {
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "restore.steps"));
                ui.text_edit_singleline(&mut self.restore_steps);
            });
        }
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.restore_output);
        });
        if ui.button(RichText::new(tr(self.lang, "restore.run"))
            .strong().color(pal().accent)).clicked()
        {
            let opt = |v: &String| {
                if v.trim().is_empty() { None } else { Some(v.clone()) }
            };
            let req = ali_studio::restore::RestoreRequest {
                action: self.restore_action.clone(),
                source: opt(&self.source_path),
                output: self.restore_output.clone(),
                hum_hz: self.restore_hum_hz.parse().unwrap_or(50.0),
                nr_db: self.restore_nr as f64,
                preset: self.restore_preset.clone(),
                steps: self.restore_steps.split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()).collect(),
                ..Default::default()
            };
            self.emit(Command::Restore { req });
        }
        for line in &self.restore_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn video360_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "v360.title"));
        ui.label(RichText::new(tr(self.lang, "v360.note"))
            .small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["reframe", "planet", "vr180", "stabilise", "info"] {
                let key = format!("v360.action.{action}");
                if ui.selectable_label(self.v360_action == action, tr(self.lang, &key)).clicked() {
                    self.v360_action = action.to_string();
                    self.v360_output = match action {
                        "planet" => "ali-studio-planet.mp4".into(),
                        "vr180" => "ali-studio-vr180.mp4".into(),
                        "stabilise" => "ali-studio-stabilised.mp4".into(),
                        _ => "ali-studio-360.mp4".into(),
                    };
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tr(self.lang, "v360.input"));
            for proj in ["equirect", "hequirect"] {
                if ui.selectable_label(self.v360_input == proj, proj).clicked() {
                    self.v360_input = proj.to_string();
                }
            }
            ui.checkbox(&mut self.v360_tunnel, tr(self.lang, "v360.tunnel"));
        });
        for (label, val, range) in [
            ("yaw", &mut self.v360_yaw, -180.0f32..=180.0f32),
            ("pitch", &mut self.v360_pitch, -180.0f32..=180.0f32),
            ("roll", &mut self.v360_roll, -180.0f32..=180.0f32),
            ("h_fov", &mut self.v360_h_fov, 10.0f32..=360.0f32),
        ] {
            ui.horizontal(|ui| {
                ui.label(label);
                ui.add(egui::Slider::new(val, range));
            });
        }
        ui.label(tr(self.lang, "v360.keyframes"));
        ui.text_edit_singleline(&mut self.v360_keyframes);
        if self.v360_action == "stabilise" {
            ui.label(tr(self.lang, "v360.roll_track"));
            ui.text_edit_singleline(&mut self.v360_roll_track);
        }
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.v360_output);
        });
        if ui.button(RichText::new(tr(self.lang, "v360.run"))
            .strong().color(pal().accent)).clicked()
        {
            let opt = |v: &String| {
                if v.trim().is_empty() { None } else { Some(v.clone()) }
            };
            let keyframes: Vec<ali_studio::video360::ViewKeyframe> =
                serde_json::from_str(&self.v360_keyframes).unwrap_or_default();
            let roll_track: Vec<ali_studio::video360::RollPoint> =
                serde_json::from_str(&self.v360_roll_track).unwrap_or_default();
            if !self.v360_keyframes.trim().is_empty() && keyframes.is_empty() {
                self.log.push("[input] 360 keyframes JSON invalid — expected [{at_ms,yaw,pitch,roll,h_fov}]".into());
            }
            if self.v360_action == "stabilise"
                && !self.v360_roll_track.trim().is_empty() && roll_track.is_empty() {
                self.log.push("[input] roll track JSON invalid — expected [{at_ms,roll_deg}]".into());
            }
            let req = ali_studio::video360::Video360Request {
                action: self.v360_action.clone(),
                source: opt(&self.source_path),
                output: self.v360_output.clone(),
                input_projection: self.v360_input.clone(),
                yaw: self.v360_yaw as f64,
                pitch: self.v360_pitch as f64,
                roll: self.v360_roll as f64,
                h_fov: self.v360_h_fov as f64,
                keyframes,
                roll_track,
                tunnel: self.v360_tunnel,
                ..Default::default()
            };
            self.emit(Command::Video360 { req });
        }
        for line in &self.v360_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn tracker_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "trk.title"));
        ui.label(RichText::new(tr(self.lang, "trk.note"))
            .small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["track", "attach", "stabilise"] {
                let key = format!("trk.action.{action}");
                if ui.selectable_label(self.trk_action == action, tr(self.lang, &key)).clicked() {
                    self.trk_action = action.to_string();
                    self.trk_output = match action {
                        "stabilise" => "ali-studio-stabilised-track.mp4".into(),
                        _ => "ali-studio-tracked.mp4".into(),
                    };
                }
            }
        });
        for (key, val, range) in [
            ("trk.point_x", &mut self.trk_x, 0.0f32..=1.0f32),
            ("trk.point_y", &mut self.trk_y, 0.0f32..=1.0f32),
            ("trk.patch", &mut self.trk_patch, 7.0f32..=129.0f32),
            ("trk.radius", &mut self.trk_radius, 4.0f32..=256.0f32),
            ("trk.min_conf", &mut self.trk_min_conf, 0.05f32..=0.99f32),
        ] {
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, key));
                ui.add(egui::Slider::new(val, range));
            });
        }
        if self.trk_action == "attach" {
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "trk.overlay"));
                ui.text_edit_singleline(&mut self.trk_overlay);
            });
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "trk.text"));
                ui.text_edit_singleline(&mut self.trk_text);
            });
            ui.checkbox(&mut self.trk_marker, tr(self.lang, "trk.marker"));
        }
        if self.trk_action == "stabilise" {
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "trk.smooth"));
                ui.add(egui::Slider::new(&mut self.trk_smooth, 0.0f32..=1.0f32));
            });
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "trk.zoom"));
                ui.add(egui::Slider::new(&mut self.trk_zoom, 1.0f32..=2.0f32));
            });
        }
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.trk_output);
        });
        if ui.button(RichText::new(tr(self.lang, "trk.run"))
            .strong().color(pal().accent)).clicked()
        {
            let opt = |v: &String| {
                if v.trim().is_empty() { None } else { Some(v.clone()) }
            };
            let req = ali_studio::tracker::TrackerRequest {
                action: self.trk_action.clone(),
                source: opt(&self.source_path),
                output: self.trk_output.clone(),
                points: vec![ali_studio::tracker::TrackPoint {
                    x: self.trk_x as f64,
                    y: self.trk_y as f64,
                }],
                patch: self.trk_patch.round() as u32,
                search_radius: self.trk_radius.round() as u32,
                min_confidence: self.trk_min_conf as f64,
                overlay_path: opt(&self.trk_overlay),
                text: self.trk_text.clone(),
                marker: self.trk_marker,
                smooth: self.trk_smooth as f64,
                zoom: self.trk_zoom as f64,
                ..Default::default()
            };
            self.emit(Command::Tracker { req });
        }
        for line in &self.trk_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn remove_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "rm.title"));
        ui.label(RichText::new(tr(self.lang, "rm.note"))
            .small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["remove", "delogo", "wire"] {
                let key = format!("rm.action.{action}");
                if ui.selectable_label(self.rm_action == action, tr(self.lang, &key)).clicked() {
                    self.rm_action = action.to_string();
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tr(self.lang, "rm.mask_kind"));
            for kind in ["rect", "ellipse", "image"] {
                if ui.selectable_label(self.rm_mask_kind == kind, kind).clicked() {
                    self.rm_mask_kind = kind.to_string();
                }
            }
            ui.label(tr(self.lang, "rm.method"));
            for method in ["auto", "temporal", "patch"] {
                if ui.selectable_label(self.rm_method == method, method).clicked() {
                    self.rm_method = method.to_string();
                }
            }
        });
        for (key, val) in [
            ("rm.mask_x", &mut self.rm_x),
            ("rm.mask_y", &mut self.rm_y),
            ("rm.mask_w", &mut self.rm_w),
            ("rm.mask_h", &mut self.rm_h),
        ] {
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, key));
                ui.add(egui::Slider::new(val, 0.0f32..=1.0f32));
            });
        }
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "rm.mask_path"));
            ui.text_edit_singleline(&mut self.rm_mask_path);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "rm.feather"));
            ui.add(egui::Slider::new(&mut self.rm_feather, 0.0f32..=32.0f32));
        });
        ui.checkbox(&mut self.rm_follow, tr(self.lang, "rm.follow"));
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.rm_output);
        });
        if ui.button(RichText::new(tr(self.lang, "rm.run"))
            .strong().color(pal().accent)).clicked()
        {
            let opt = |v: &String| {
                if v.trim().is_empty() { None } else { Some(v.clone()) }
            };
            let req = ali_studio::inpaint::InpaintRequest {
                action: self.rm_action.clone(),
                source: opt(&self.source_path),
                output: self.rm_output.clone(),
                mask_kind: self.rm_mask_kind.clone(),
                mask_x: self.rm_x as f64,
                mask_y: self.rm_y as f64,
                mask_w: self.rm_w as f64,
                mask_h: self.rm_h as f64,
                mask_path: opt(&self.rm_mask_path),
                method: self.rm_method.clone(),
                feather: self.rm_feather.round() as u32,
                point: if self.rm_follow {
                    Some(ali_studio::tracker::TrackPoint {
                        x: (self.rm_x + self.rm_w / 2.0) as f64,
                        y: (self.rm_y + self.rm_h / 2.0) as f64,
                    })
                } else {
                    None
                },
                ..Default::default()
            };
            self.emit(Command::ObjectRemove { req });
        }
        for line in &self.rm_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn greenscreen_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "gs.title"));
        ui.label(RichText::new(tr(self.lang, "gs.note"))
            .small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["key", "blur-bg", "matte", "sample"] {
                let key = format!("gs.action.{action}");
                if ui.selectable_label(self.gs_action == action, tr(self.lang, &key)).clicked() {
                    self.gs_action = action.to_string();
                    self.gs_output = match action {
                        "matte" => "ali-studio-matte.png".into(),
                        "blur-bg" => "ali-studio-virtual-bg.mp4".into(),
                        _ => "ali-studio-keyed.mp4".into(),
                    };
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "gs.plate"));
            ui.text_edit_singleline(&mut self.gs_plate);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "gs.key_color"));
            ui.text_edit_singleline(&mut self.gs_key_color);
        });
        for (key, val, range) in [
            ("gs.similarity", &mut self.gs_similarity, 0.01f32..=0.6f32),
            ("gs.blend", &mut self.gs_blend, 0.0f32..=1.0f32),
            ("gs.despill", &mut self.gs_despill, 0.0f32..=1.0f32),
            ("gs.choke", &mut self.gs_choke, 0.0f32..=4.0f32),
            ("gs.feather", &mut self.gs_feather, 0.0f32..=5.0f32),
            ("gs.light_wrap", &mut self.gs_light_wrap, 0.0f32..=1.0f32),
            ("gs.blur_sigma", &mut self.gs_blur_sigma, 1.0f32..=40.0f32),
        ] {
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, key));
                ui.add(egui::Slider::new(val, range));
            });
        }
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.gs_output);
        });
        if ui.button(RichText::new(tr(self.lang, "gs.run"))
            .strong().color(pal().accent)).clicked()
        {
            let opt = |v: &String| {
                if v.trim().is_empty() { None } else { Some(v.clone()) }
            };
            let req = ali_studio::greenscreen::GreenscreenRequest {
                action: self.gs_action.clone(),
                source: opt(&self.source_path),
                output: self.gs_output.clone(),
                plate_path: opt(&self.gs_plate),
                key_color: self.gs_key_color.clone(),
                similarity: self.gs_similarity as f64,
                blend: self.gs_blend as f64,
                despill: if self.gs_despill <= 0.0 { -1.0 } else { self.gs_despill as f64 },
                choke: if self.gs_choke < 0.5 { -1 } else { self.gs_choke.round() as i32 },
                feather: if self.gs_feather <= 0.0 { -1.0 } else { self.gs_feather as f64 },
                light_wrap: self.gs_light_wrap as f64,
                blur_sigma: self.gs_blur_sigma as f64,
                ..Default::default()
            };
            self.emit(Command::GreenScreen { req });
        }
        for line in &self.gs_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn hdr_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "hdr.title"));
        ui.label(RichText::new(tr(self.lang, "hdr.note"))
            .small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["info", "tonemap", "to-hdr", "scopes"] {
                let key = format!("hdr.action.{action}");
                if ui.selectable_label(self.hdr_action == action, tr(self.lang, &key)).clicked() {
                    self.hdr_action = action.to_string();
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tr(self.lang, "hdr.algorithm"));
            for algo in ["hable", "mobius", "reinhard", "gamma", "linear", "clip"] {
                if ui.selectable_label(self.hdr_algorithm == algo, algo).clicked() {
                    self.hdr_algorithm = algo.to_string();
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tr(self.lang, "hdr.transfer"));
            for t in ["pq", "hlg"] {
                if ui.selectable_label(self.hdr_transfer == t, t).clicked() {
                    self.hdr_transfer = t.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "hdr.peak"));
            ui.add(egui::Slider::new(&mut self.hdr_peak, 100.0f32..=4000.0f32));
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "hdr.desat"));
            ui.add(egui::Slider::new(&mut self.hdr_desat, 0.0f32..=2.0f32));
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "hdr.expansion"));
            ui.add(egui::Slider::new(&mut self.hdr_expansion, 0.0f32..=1.0f32));
        });
        ui.checkbox(&mut self.hdr_force, tr(self.lang, "hdr.force"));
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.hdr_output);
        });
        if ui.button(RichText::new(tr(self.lang, "hdr.run"))
            .strong().color(pal().accent)).clicked()
        {
            let req = ali_studio::hdr::HdrRequest {
                action: self.hdr_action.clone(),
                source: if self.source_path.trim().is_empty() {
                    None
                } else {
                    Some(self.source_path.clone())
                },
                output: self.hdr_output.clone(),
                algorithm: self.hdr_algorithm.clone(),
                peak_nits: self.hdr_peak as f64,
                desat: self.hdr_desat as f64,
                transfer: self.hdr_transfer.clone(),
                expansion: self.hdr_expansion as f64,
                force: self.hdr_force,
                ..Default::default()
            };
            self.emit(Command::Hdr { req });
        }
        for line in &self.hdr_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn retime_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "rt.title"));
        ui.label(RichText::new(tr(self.lang, "rt.note"))
            .small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["slowmo", "interpolate", "blend", "timelapse", "hyperlapse"] {
                let key = format!("rt.action.{action}");
                if ui.selectable_label(self.rt_action == action, tr(self.lang, &key)).clicked() {
                    self.rt_action = action.to_string();
                    self.rt_speed = match action {
                        "slowmo" | "blend" => 0.25,
                        "interpolate" => 1.0,
                        _ => 8.0,
                    };
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tr(self.lang, "rt.mode"));
            for mode in ["mci", "blend", "dup", "framerate"] {
                if ui.selectable_label(self.rt_mode == mode, mode).clicked() {
                    self.rt_mode = mode.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "rt.speed"));
            ui.add(egui::Slider::new(&mut self.rt_speed, 0.05f32..=32.0f32).logarithmic(true));
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "rt.target_fps"));
            ui.add(egui::Slider::new(&mut self.rt_target_fps, 0.0f32..=120.0f32));
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "rt.blend_frames"));
            ui.add(egui::Slider::new(&mut self.rt_blend_frames, 2.0f32..=16.0f32));
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "rt.interval"));
            ui.add(egui::Slider::new(&mut self.rt_interval, 0.0f32..=60.0f32));
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tr(self.lang, "rt.stabilise"));
            for st in ["auto", "vidstab", "deshake", "none"] {
                if ui.selectable_label(self.rt_stabilise == st, st).clicked() {
                    self.rt_stabilise = st.to_string();
                }
            }
            ui.label(tr(self.lang, "rt.audio"));
            for a in ["keep", "drop"] {
                if ui.selectable_label(self.rt_audio == a, a).clicked() {
                    self.rt_audio = a.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "rt.zoom"));
            ui.add(egui::Slider::new(&mut self.rt_zoom, 1.0f32..=2.0f32));
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.rt_output);
        });
        if ui.button(RichText::new(tr(self.lang, "rt.run"))
            .strong().color(pal().accent)).clicked()
        {
            let req = ali_studio::retime::RetimeRequest {
                action: self.rt_action.clone(),
                source: if self.source_path.trim().is_empty() {
                    None
                } else {
                    Some(self.source_path.clone())
                },
                output: self.rt_output.clone(),
                speed: self.rt_speed as f64,
                target_fps: self.rt_target_fps as f64,
                mode: self.rt_mode.clone(),
                blend_frames: self.rt_blend_frames.round() as u32,
                interval: self.rt_interval.round() as u32,
                stabilise: self.rt_stabilise.clone(),
                zoom: self.rt_zoom as f64,
                audio: self.rt_audio.clone(),
                ..Default::default()
            };
            self.emit(Command::Retime { req });
        }
        for line in &self.rt_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn scale_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "sc.title"));
        ui.label(RichText::new(tr(self.lang, "sc.note"))
            .small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["resize", "upscale", "downscale", "superres", "fit", "fill-crop", "blur-bars"] {
                let key = format!("sc.action.{action}");
                if ui.selectable_label(self.sc_action == action, tr(self.lang, &key)).clicked() {
                    self.sc_action = action.to_string();
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tr(self.lang, "sc.algorithm"));
            for algo in ["lanczos", "spline", "bicubic", "bilinear", "area", "gauss", "sinc", "neighbor"] {
                if ui.selectable_label(self.sc_algorithm == algo, algo).clicked() {
                    self.sc_algorithm = algo.to_string();
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tr(self.lang, "sc.denoise"));
            for d in ["none", "hqdn3d", "nlmeans"] {
                if ui.selectable_label(self.sc_denoise == d, d).clicked() {
                    self.sc_denoise = d.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "sc.width"));
            ui.add(egui::Slider::new(&mut self.sc_width, 0.0f32..=3840.0f32));
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "sc.height"));
            ui.add(egui::Slider::new(&mut self.sc_height, 0.0f32..=2160.0f32));
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "sc.factor"));
            ui.add(egui::Slider::new(&mut self.sc_factor, 0.1f32..=8.0f32).logarithmic(true));
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "sc.sharpen"));
            ui.add(egui::Slider::new(&mut self.sc_sharpen, 0.0f32..=3.0f32));
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "sc.pad_color"));
            ui.text_edit_singleline(&mut self.sc_pad_color);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "sc.blur_sigma"));
            ui.add(egui::Slider::new(&mut self.sc_blur_sigma, 1.0f32..=60.0f32));
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "sc.darken"));
            ui.add(egui::Slider::new(&mut self.sc_darken, 0.0f32..=1.0f32));
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.sc_output);
        });
        if ui.button(RichText::new(tr(self.lang, "sc.run"))
            .strong().color(pal().accent)).clicked()
        {
            let req = ali_studio::scale::ScaleRequest {
                action: self.sc_action.clone(),
                source: if self.source_path.trim().is_empty() {
                    None
                } else {
                    Some(self.source_path.clone())
                },
                output: self.sc_output.clone(),
                width: self.sc_width.round() as u32,
                height: self.sc_height.round() as u32,
                scale: self.sc_factor as f64,
                algorithm: self.sc_algorithm.clone(),
                sharpen: self.sc_sharpen as f64,
                denoise: self.sc_denoise.clone(),
                pad_color: self.sc_pad_color.clone(),
                blur_sigma: self.sc_blur_sigma as f64,
                darken: self.sc_darken as f64,
                ..Default::default()
            };
            self.emit(Command::Scale { req });
        }
        for line in &self.sc_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }

    fn podcast_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "pod.title"));
        ui.label(RichText::new(tr(self.lang, "pod.note"))
            .small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["align", "mix", "clean", "chapters", "audiogram", "transcript-edit"] {
                let key = format!("pod.action.{action}");
                if ui.selectable_label(self.pod_action == action, tr(self.lang, &key)).clicked() {
                    self.pod_action = action.to_string();
                    self.pod_output = if action == "audiogram" {
                        "ali-studio-audiogram.mp4".into()
                    } else {
                        "ali-studio-podcast.mp3".into()
                    };
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "pod.track2"));
            ui.text_edit_singleline(&mut self.pod_track2);
            if ui.button(tr(self.lang, "d3.browse")).clicked() {
                if let Some(f) = rfd::FileDialog::new().pick_file() {
                    self.pod_track2 = f.display().to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "pod.cover"));
            ui.text_edit_singleline(&mut self.pod_cover);
            if ui.button(tr(self.lang, "d3.browse")).clicked() {
                if let Some(f) = rfd::FileDialog::new()
                    .add_filter("image", &["png", "jpg", "jpeg", "webp"]).pick_file()
                {
                    self.pod_cover = f.display().to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "pod.title_text"));
            ui.text_edit_singleline(&mut self.pod_title);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "pod.subtitle"));
            ui.text_edit_singleline(&mut self.pod_subtitle);
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tr(self.lang, "pod.style"));
            for st in ["wave", "cline", "freq"] {
                if ui.selectable_label(self.pod_style == st, st).clicked() {
                    self.pod_style = st.to_string();
                }
            }
        });
        ui.checkbox(&mut self.pod_align, tr(self.lang, "pod.align_first"));
        ui.checkbox(&mut self.pod_auto_chapters, tr(self.lang, "pod.auto_chapters"));
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.pod_output);
        });
        if ui.button(RichText::new(tr(self.lang, "pod.run"))
            .strong().color(pal().accent)).clicked()
        {
            let mut tracks = Vec::new();
            if !self.source_path.trim().is_empty() {
                tracks.push(ali_studio::podcast::PodcastTrack {
                    path: self.source_path.clone(),
                    name: "host".into(),
                    ..Default::default()
                });
            }
            if !self.pod_track2.trim().is_empty() {
                tracks.push(ali_studio::podcast::PodcastTrack {
                    path: self.pod_track2.clone(),
                    name: "guest".into(),
                    ..Default::default()
                });
            }
            let req = ali_studio::podcast::PodcastRequest {
                action: self.pod_action.clone(),
                source: if self.source_path.trim().is_empty() {
                    None
                } else {
                    Some(self.source_path.clone())
                },
                output: self.pod_output.clone(),
                tracks,
                align: self.pod_align,
                cover: if self.pod_cover.trim().is_empty() {
                    None
                } else {
                    Some(self.pod_cover.clone())
                },
                title: self.pod_title.clone(),
                subtitle: self.pod_subtitle.clone(),
                style: self.pod_style.clone(),
                auto_chapters: self.pod_auto_chapters,
                remove_fillers: true,
                ..Default::default()
            };
            self.emit(Command::Podcast { req });
        }
        for line in &self.pod_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn tutorial_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "tut.title"));
        ui.label(RichText::new(tr(self.lang, "tut.note"))
            .small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["cursor", "zoom", "keys", "blur", "full"] {
                let key = format!("tut.action.{action}");
                if ui.selectable_label(self.tut_action == action, tr(self.lang, &key)).clicked() {
                    self.tut_action = action.to_string();
                }
            }
        });
        ui.label(tr(self.lang, "tut.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.tut_spec)
            .desired_rows(6)
            .code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "tut.color"));
            ui.text_edit_singleline(&mut self.tut_color);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.tut_output);
        });
        if ui.button(RichText::new(tr(self.lang, "tut.run"))
            .strong().color(pal().accent)).clicked()
        {
            match serde_json::from_str::<serde_json::Value>(&self.tut_spec) {
                Ok(mut v) => {
                    if let Some(obj) = v.as_object_mut() {
                        obj.insert("action".into(), self.tut_action.clone().into());
                        obj.insert("source".into(), self.source_path.clone().into());
                        obj.insert("output".into(), self.tut_output.clone().into());
                        obj.insert("color".into(), self.tut_color.clone().into());
                    }
                    match serde_json::from_value::<ali_studio::tutorial::TutorialRequest>(v) {
                        Ok(req) => self.emit(Command::Tutorial { req }),
                        Err(e) => self.log.push(format!("[input] tutorial spec: {e}")),
                    }
                }
                Err(e) => self.log.push(format!("[input] tutorial spec JSON: {e}")),
            }
        }
        for line in &self.tut_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn dataviz_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "dv.title"));
        ui.label(RichText::new(tr(self.lang, "dv.note"))
            .small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["bar", "line", "pie", "counter"] {
                let key = format!("dv.action.{action}");
                if ui.selectable_label(self.dv_action == action, tr(self.lang, &key)).clicked() {
                    self.dv_action = action.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "dv.csv"));
            ui.text_edit_singleline(&mut self.dv_csv);
            if ui.button(tr(self.lang, "d3.browse")).clicked() {
                if let Some(f) = rfd::FileDialog::new()
                    .add_filter("csv", &["csv"]).pick_file()
                {
                    self.dv_csv = f.display().to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "dv.title_text"));
            ui.text_edit_singleline(&mut self.dv_title);
        });
        ui.checkbox(&mut self.dv_transparent, tr(self.lang, "dv.transparent"));
        ui.checkbox(&mut self.dv_fa_digits, tr(self.lang, "dv.fa_digits"));
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.dv_output);
        });
        if ui.button(RichText::new(tr(self.lang, "dv.run"))
            .strong().color(pal().accent)).clicked()
        {
            let demo_data = if self.dv_csv.trim().is_empty() {
                // Labelled demo data so the panel renders before
                // the owner picks a CSV.
                vec![
                    ali_studio::dataviz::DataPoint { label: "فروردین".into(), value: 120.0, color: String::new() },
                    ali_studio::dataviz::DataPoint { label: "اردیبهشت".into(), value: 190.0, color: String::new() },
                    ali_studio::dataviz::DataPoint { label: "خرداد".into(), value: 160.0, color: String::new() },
                    ali_studio::dataviz::DataPoint { label: "تیر".into(), value: 240.0, color: String::new() },
                ]
            } else {
                Vec::new()
            };
            let output = if self.dv_transparent
                && !self.dv_output.to_ascii_lowercase().ends_with(".mov")
            {
                format!("{}.mov", self.dv_output.trim_end_matches(".mp4"))
            } else {
                self.dv_output.clone()
            };
            let req = ali_studio::dataviz::DatavizRequest {
                action: self.dv_action.clone(),
                output,
                data: demo_data,
                csv_path: if self.dv_csv.trim().is_empty() {
                    None
                } else {
                    Some(self.dv_csv.clone())
                },
                title: self.dv_title.clone(),
                transparent: self.dv_transparent,
                fa_digits: self.dv_fa_digits,
                ..Default::default()
            };
            self.emit(Command::Dataviz { req });
        }
        for line in &self.dv_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }

    fn map_route_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "mp.title"));
        ui.label(RichText::new(tr(self.lang, "mp.note"))
            .small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["route", "info"] {
                let key = format!("mp.action.{action}");
                if ui.selectable_label(self.mp_action == action, tr(self.lang, &key)).clicked() {
                    self.mp_action = action.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "mp.file"));
            ui.text_edit_singleline(&mut self.mp_file);
            if ui.button(tr(self.lang, "d3.browse")).clicked() {
                if let Some(f) = rfd::FileDialog::new()
                    .add_filter("route", &["gpx", "geojson", "json"]).pick_file()
                {
                    self.mp_file = f.display().to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "mp.title_text"));
            ui.text_edit_singleline(&mut self.mp_title);
        });
        ui.horizontal_wrapped(|ui| {
            for style in ["dark", "light", "terrain", "blueprint"] {
                let key = format!("mp.style.{style}");
                if ui.selectable_label(self.mp_style == style, tr(self.lang, &key)).clicked() {
                    self.mp_style = style.to_string();
                }
            }
        });
        ui.checkbox(&mut self.mp_follow, tr(self.lang, "mp.follow"));
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.mp_output);
        });
        if ui.button(RichText::new(tr(self.lang, "mp.run"))
            .strong().color(pal().accent)).clicked()
        {
            let lower = self.mp_file.to_ascii_lowercase();
            let (gpx_path, geojson_path, coords) = if lower.ends_with(".gpx") {
                (Some(self.mp_file.clone()), None, Vec::new())
            } else if lower.ends_with(".geojson") || lower.ends_with(".json") {
                (None, Some(self.mp_file.clone()), Vec::new())
            } else {
                // Labelled demo route (Kabul -> Jalalabad) so the
                // panel renders before the owner picks a file.
                (None, None, vec![
                    ali_studio::map_route::Coord { lat: 34.5328, lon: 69.1655, ele: Some(1791.0), label: "کابل".into() },
                    ali_studio::map_route::Coord { lat: 34.55, lon: 69.65, ele: Some(1500.0), label: String::new() },
                    ali_studio::map_route::Coord { lat: 34.48, lon: 70.05, ele: Some(900.0), label: String::new() },
                    ali_studio::map_route::Coord { lat: 34.4342, lon: 70.4478, ele: Some(575.0), label: "جلال‌آباد".into() },
                ])
            };
            let req = ali_studio::map_route::MapRouteRequest {
                action: self.mp_action.clone(),
                output: self.mp_output.clone(),
                coords,
                gpx_path,
                geojson_path,
                title: self.mp_title.clone(),
                style: self.mp_style.clone(),
                follow: self.mp_follow,
                fa_digits: self.lang != "en",
                ..Default::default()
            };
            self.emit(Command::MapRoute { req });
        }
        for line in &self.mp_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn lyric_video_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "lyr.title"));
        ui.label(RichText::new(tr(self.lang, "lyr.note"))
            .small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["kinetic", "karaoke", "visualizer", "full"] {
                let key = format!("lyr.action.{action}");
                if ui.selectable_label(self.lyr_action == action, tr(self.lang, &key)).clicked() {
                    self.lyr_action = action.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "lyr.file"));
            ui.text_edit_singleline(&mut self.lyr_file);
            if ui.button(tr(self.lang, "d3.browse")).clicked() {
                if let Some(f) = rfd::FileDialog::new()
                    .add_filter("lyrics", &["srt", "lrc"]).pick_file()
                {
                    self.lyr_file = f.display().to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "lyr.title_text"));
            ui.text_edit_singleline(&mut self.lyr_title);
        });
        ui.horizontal_wrapped(|ui| {
            for style in ["kinetic", "karaoke", "minimal", "bold"] {
                let key = format!("lyr.style.{style}");
                if ui.selectable_label(self.lyr_style == style, tr(self.lang, &key)).clicked() {
                    self.lyr_style = style.to_string();
                }
            }
        });
        ui.label(RichText::new(tr(self.lang, "lyr.audio_note"))
            .small().color(pal().muted));
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.lyr_output);
        });
        if ui.button(RichText::new(tr(self.lang, "lyr.run"))
            .strong().color(pal().accent)).clicked()
        {
            let lower = self.lyr_file.to_ascii_lowercase();
            let (srt_path, lrc_path, lines) = if lower.ends_with(".srt") {
                (Some(self.lyr_file.clone()), None, Vec::new())
            } else if lower.ends_with(".lrc") {
                (None, Some(self.lyr_file.clone()), Vec::new())
            } else {
                // Labelled demo lines so the panel renders first.
                (None, None, vec![
                    ali_studio::lyric_video::LyricLine { start_ms: 0, end_ms: 2000, text: "سلام دنیا سلام".into(), words: Vec::new() },
                    ali_studio::lyric_video::LyricLine { start_ms: 2000, end_ms: 4000, text: "این یک ترانه است".into(), words: Vec::new() },
                    ali_studio::lyric_video::LyricLine { start_ms: 4000, end_ms: 6000, text: "با ریتم و نور".into(), words: Vec::new() },
                ])
            };
            let audio_path = if self.source_path.trim().is_empty() {
                None
            } else {
                Some(self.source_path.clone())
            };
            let req = ali_studio::lyric_video::LyricRequest {
                action: self.lyr_action.clone(),
                output: self.lyr_output.clone(),
                lines,
                srt_path,
                lrc_path,
                audio_path,
                title: self.lyr_title.clone(),
                style: self.lyr_style.clone(),
                ..Default::default()
            };
            self.emit(Command::LyricVideo { req });
        }
        for line in &self.lyr_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn sports_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "sp.title"));
        ui.label(RichText::new(tr(self.lang, "sp.note"))
            .small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["telestrate", "freeze", "scorebug", "full"] {
                let key = format!("sp.action.{action}");
                if ui.selectable_label(self.sp_action == action, tr(self.lang, &key)).clicked() {
                    self.sp_action = action.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "sp.home"));
            ui.text_edit_singleline(&mut self.sp_home);
            ui.label(tr(self.lang, "sp.away"));
            ui.text_edit_singleline(&mut self.sp_away);
        });
        ui.label(tr(self.lang, "sp.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.sp_spec)
            .desired_rows(6).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.sp_output);
        });
        if ui.button(RichText::new(tr(self.lang, "sp.run"))
            .strong().color(pal().accent)).clicked()
        {
            let parsed: std::result::Result<ali_studio::sports::SportsRequest, String> =
                serde_json::from_str::<serde_json::Value>(&self.sp_spec)
                    .map_err(|e| e.to_string())
                    .and_then(|mut v| {
                        if let Some(obj) = v.as_object_mut() {
                            obj.entry("action").or_insert_with(|| {
                                serde_json::Value::String(self.sp_action.clone())
                            });
                            if !obj.contains_key("scorebug") {
                                obj.insert("scorebug".into(), serde_json::json!({
                                    "home": self.sp_home,
                                    "away": self.sp_away,
                                    "home_score": 1,
                                    "away_score": 0,
                                    "clock": "12:30",
                                    "period": "1H",
                                    "template": "broadcast",
                                    "running_clock": true
                                }));
                            }
                        }
                        serde_json::from_value(v).map_err(|e| e.to_string())
                    });
            match parsed {
                Ok(mut req) => {
                    req.action = self.sp_action.clone();
                    if req.source.as_deref().unwrap_or_default().is_empty()
                        && !self.source_path.trim().is_empty()
                    {
                        req.source = Some(self.source_path.clone());
                    }
                    req.output = self.sp_output.clone();
                    self.emit(Command::Sports { req });
                }
                Err(e) => {
                    self.log.push(format!("sports: [input] spec JSON: {e}"));
                }
            }
        }
        for line in &self.sp_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn whiteboard_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "wb.title"));
        ui.label(RichText::new(tr(self.lang, "wb.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["render", "scenes", "text"] {
                let key = format!("wb.action.{action}");
                if ui.selectable_label(self.wb_action == action, tr(self.lang, &key)).clicked() {
                    self.wb_action = action.to_string();
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for board in ["white", "chalk", "paper", "dark"] {
                let key = format!("wb.board.{board}");
                if ui.selectable_label(self.wb_board == board, tr(self.lang, &key)).clicked() {
                    self.wb_board = board.to_string();
                }
            }
            ui.checkbox(&mut self.wb_hand, tr(self.lang, "wb.hand"));
            ui.checkbox(&mut self.wb_keep, tr(self.lang, "wb.keep"));
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "wb.title_text"));
            ui.text_edit_singleline(&mut self.wb_title);
        });
        ui.label(tr(self.lang, "wb.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.wb_spec).desired_rows(6).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.wb_output);
        });
        if ui.button(RichText::new(tr(self.lang, "wb.run")).strong().color(pal().accent)).clicked() {
            let parsed: std::result::Result<ali_studio::whiteboard::WhiteboardRequest, String> =
                serde_json::from_str(&self.wb_spec).map_err(|e| e.to_string());
            match parsed {
                Ok(mut req) => {
                    req.action = self.wb_action.clone();
                    req.output = self.wb_output.clone();
                    if req.title.is_empty() { req.title = self.wb_title.clone(); }
                    req.board = self.wb_board.clone();
                    req.hand = self.wb_hand;
                    req.keep_previous = self.wb_keep;
                    self.emit(Command::Whiteboard { req });
                }
                Err(e) => self.log.push(format!("whiteboard: [input] spec JSON: {e}")),
            }
        }
        for line in &self.wb_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn meme_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "meme.title"));
        ui.label(RichText::new(tr(self.lang, "meme.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["caption", "reaction", "duet", "stitch", "full"] {
                let key = format!("meme.action.{action}");
                if ui.selectable_label(self.meme_action == action, tr(self.lang, &key)).clicked() {
                    self.meme_action = action.to_string();
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for style in ["classic", "subtitle", "bold", "karaoke"] {
                let key = format!("meme.style.{style}");
                if ui.selectable_label(self.meme_style == style, tr(self.lang, &key)).clicked() {
                    self.meme_style = style.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "meme.top"));
            ui.text_edit_singleline(&mut self.meme_top);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "meme.bottom"));
            ui.text_edit_singleline(&mut self.meme_bottom);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "meme.second"));
            ui.text_edit_singleline(&mut self.meme_second);
            if ui.button(tr(self.lang, "d3.browse")).clicked() {
                if let Some(p) = rfd::FileDialog::new()
                    .add_filter("media", &["mp4", "mov", "mkv", "webm", "png", "jpg", "jpeg", "webp"])
                    .pick_file()
                {
                    self.meme_second = p.display().to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.meme_output);
        });
        if ui.button(RichText::new(tr(self.lang, "meme.run")).strong().color(pal().accent)).clicked() {
            if self.source_path.trim().is_empty() {
                self.log.push("meme: [input] source path is empty — import a clip/image first".into());
            } else {
                let req = ali_studio::meme::MemeRequest {
                    action: self.meme_action.clone(),
                    source: Some(self.source_path.clone()),
                    second_source: if self.meme_second.trim().is_empty() {
                        None
                    } else {
                        Some(self.meme_second.clone())
                    },
                    output: self.meme_output.clone(),
                    top_text: self.meme_top.clone(),
                    bottom_text: self.meme_bottom.clone(),
                    caption_style: self.meme_style.clone(),
                    caption_text: self.meme_bottom.clone(),
                    ..Default::default()
                };
                self.emit(Command::Meme { req });
            }
        }
        for line in &self.meme_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn tour_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "tour.title"));
        ui.label(RichText::new(tr(self.lang, "tour.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["render", "floorplan", "full"] {
                let key = format!("tour.action.{action}");
                if ui.selectable_label(self.tour_action == action, tr(self.lang, &key)).clicked() {
                    self.tour_action = action.to_string();
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for style in ["modern", "luxury", "minimal"] {
                let key = format!("tour.style.{style}");
                if ui.selectable_label(self.tour_style == style, tr(self.lang, &key)).clicked() {
                    self.tour_style = style.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "tour.title_text"));
            ui.text_edit_singleline(&mut self.tour_title);
            ui.label(tr(self.lang, "tour.price"));
            ui.text_edit_singleline(&mut self.tour_price);
        });
        ui.label(tr(self.lang, "tour.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.tour_spec).desired_rows(6).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.tour_output);
        });
        if ui.button(RichText::new(tr(self.lang, "tour.run")).strong().color(pal().accent)).clicked() {
            let parsed: std::result::Result<ali_studio::tour::TourRequest, String> =
                serde_json::from_str(&self.tour_spec).map_err(|e| e.to_string());
            match parsed {
                Ok(mut req) => {
                    req.action = self.tour_action.clone();
                    req.output = self.tour_output.clone();
                    if req.title.is_empty() { req.title = self.tour_title.clone(); }
                    if req.price.is_empty() { req.price = self.tour_price.clone(); }
                    req.style = self.tour_style.clone();
                    req.fa_digits = self.lang != "en";
                    self.emit(Command::Tour { req });
                }
                Err(e) => self.log.push(format!("tour: [input] spec JSON: {e}")),
            }
        }
        for line in &self.tour_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }

    fn event_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "event.title"));
        ui.label(RichText::new(tr(self.lang, "event.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["intro", "photo-film", "duck", "highlight", "credits", "full"] {
                let key = format!("event.action.{action}");
                if ui.selectable_label(self.ev_action == action, tr(self.lang, &key)).clicked() {
                    self.ev_action = action.to_string();
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for style in ["wedding", "birthday", "corporate", "minimal"] {
                let key = format!("event.style.{style}");
                if ui.selectable_label(self.ev_style == style, tr(self.lang, &key)).clicked() {
                    self.ev_style = style.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "event.title_text"));
            ui.text_edit_singleline(&mut self.ev_title);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "event.date"));
            ui.text_edit_singleline(&mut self.ev_date);
            ui.label(tr(self.lang, "event.venue"));
            ui.text_edit_singleline(&mut self.ev_venue);
        });
        ui.label(tr(self.lang, "event.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.ev_spec).desired_rows(6).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.ev_output);
        });
        if ui.button(RichText::new(tr(self.lang, "event.run")).strong().color(pal().accent)).clicked() {
            let parsed: std::result::Result<ali_studio::event::EventRequest, String> =
                serde_json::from_str(&self.ev_spec).map_err(|e| e.to_string());
            match parsed {
                Ok(mut req) => {
                    req.action = self.ev_action.clone();
                    req.output = self.ev_output.clone();
                    if req.title.is_empty() { req.title = self.ev_title.clone(); }
                    if req.date.is_empty() { req.date = self.ev_date.clone(); }
                    if req.venue.is_empty() { req.venue = self.ev_venue.clone(); }
                    if req.source.is_none() && !self.source_path.trim().is_empty() {
                        req.source = Some(self.source_path.clone());
                    }
                    req.style = self.ev_style.clone();
                    req.fa_digits = self.lang != "en";
                    self.emit(Command::Event { req });
                }
                Err(e) => self.log.push(format!("event: [input] spec JSON: {e}")),
            }
        }
        for line in &self.ev_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn news_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "news.title"));
        ui.label(RichText::new(tr(self.lang, "news.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["lower-third", "ticker", "split", "weather", "breaking", "full"] {
                let key = format!("news.action.{action}");
                if ui.selectable_label(self.news_action == action, tr(self.lang, &key)).clicked() {
                    self.news_action = action.to_string();
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for style in ["studio", "classic", "minimal"] {
                let key = format!("news.style.{style}");
                if ui.selectable_label(self.news_style == style, tr(self.lang, &key)).clicked() {
                    self.news_style = style.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "news.headline"));
            ui.text_edit_singleline(&mut self.news_headline);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "news.location"));
            ui.text_edit_singleline(&mut self.news_location);
        });
        ui.label(tr(self.lang, "news.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.news_spec).desired_rows(6).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.news_output);
        });
        if ui.button(RichText::new(tr(self.lang, "news.run")).strong().color(pal().accent)).clicked() {
            let parsed: std::result::Result<ali_studio::news::NewsRequest, String> =
                serde_json::from_str(&self.news_spec).map_err(|e| e.to_string());
            match parsed {
                Ok(mut req) => {
                    req.action = self.news_action.clone();
                    req.output = self.news_output.clone();
                    if req.headline.is_empty() { req.headline = self.news_headline.clone(); }
                    if req.location.is_empty() { req.location = self.news_location.clone(); }
                    if req.source.is_none() && !self.source_path.trim().is_empty() {
                        req.source = Some(self.source_path.clone());
                    }
                    req.style = self.news_style.clone();
                    req.fa_digits = self.lang != "en";
                    self.emit(Command::News { req });
                }
                Err(e) => self.log.push(format!("news: [input] spec JSON: {e}")),
            }
        }
        for line in &self.news_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn education_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "edu.title"));
        ui.label(RichText::new(tr(self.lang, "edu.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["quiz", "flashcard", "chapters", "worksheet", "full"] {
                let key = format!("edu.action.{action}");
                if ui.selectable_label(self.edu_action == action, tr(self.lang, &key)).clicked() {
                    self.edu_action = action.to_string();
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for style in ["classroom", "playful", "minimal"] {
                let key = format!("edu.style.{style}");
                if ui.selectable_label(self.edu_style == style, tr(self.lang, &key)).clicked() {
                    self.edu_style = style.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "edu.title_text"));
            ui.text_edit_singleline(&mut self.edu_title);
            ui.label(tr(self.lang, "edu.subject"));
            ui.text_edit_singleline(&mut self.edu_subject);
        });
        ui.label(tr(self.lang, "edu.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.edu_spec).desired_rows(6).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.edu_output);
        });
        if ui.button(RichText::new(tr(self.lang, "edu.run")).strong().color(pal().accent)).clicked() {
            let parsed: std::result::Result<ali_studio::education::EducationRequest, String> =
                serde_json::from_str(&self.edu_spec).map_err(|e| e.to_string());
            match parsed {
                Ok(mut req) => {
                    req.action = self.edu_action.clone();
                    req.output = self.edu_output.clone();
                    if req.title.is_empty() { req.title = self.edu_title.clone(); }
                    if req.subject.is_empty() { req.subject = self.edu_subject.clone(); }
                    req.style = self.edu_style.clone();
                    req.fa_digits = self.lang != "en";
                    self.emit(Command::Education { req });
                }
                Err(e) => self.log.push(format!("education: [input] spec JSON: {e}")),
            }
        }
        for line in &self.edu_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }

    fn gaming_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "game.title"));
        ui.label(RichText::new(tr(self.lang, "game.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["montage", "facecam", "intro", "outro", "full"] {
                let key = format!("game.action.{action}");
                if ui.selectable_label(self.game_action == action, tr(self.lang, &key)).clicked() {
                    self.game_action = action.to_string();
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for style in ["neon", "esports", "minimal"] {
                let key = format!("game.style.{style}");
                if ui.selectable_label(self.game_style == style, tr(self.lang, &key)).clicked() {
                    self.game_style = style.to_string();
                }
            }
            ui.checkbox(&mut self.game_beat, tr(self.lang, "game.beat_sync"));
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "game.player"));
            ui.text_edit_singleline(&mut self.game_player);
            ui.label(tr(self.lang, "game.game"));
            ui.text_edit_singleline(&mut self.game_game);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "game.facecam"));
            ui.text_edit_singleline(&mut self.game_facecam);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "game.music"));
            ui.text_edit_singleline(&mut self.game_music);
        });
        ui.label(tr(self.lang, "game.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.game_spec).desired_rows(6).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.game_output);
        });
        if ui.button(RichText::new(tr(self.lang, "game.run")).strong().color(pal().accent)).clicked() {
            let parsed: std::result::Result<ali_studio::gaming::GamingRequest, String> =
                serde_json::from_str(&self.game_spec).map_err(|e| e.to_string());
            match parsed {
                Ok(mut req) => {
                    req.action = self.game_action.clone();
                    req.output = self.game_output.clone();
                    if req.player.is_empty() { req.player = self.game_player.clone(); }
                    if req.game.is_empty() { req.game = self.game_game.clone(); }
                    if req.facecam.is_none() && !self.game_facecam.trim().is_empty() {
                        req.facecam = Some(self.game_facecam.clone());
                    }
                    if req.music_path.is_none() && !self.game_music.trim().is_empty() {
                        req.music_path = Some(self.game_music.clone());
                    }
                    if req.source.is_none() && !self.source_path.trim().is_empty() {
                        req.source = Some(self.source_path.clone());
                    }
                    req.beat_sync = self.game_beat;
                    req.style = self.game_style.clone();
                    req.fa_digits = self.lang != "en";
                    self.emit(Command::Gaming { req });
                }
                Err(e) => self.log.push(format!("gaming: [input] spec JSON: {e}")),
            }
        }
        for line in &self.game_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn cooking_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "cook.title"));
        ui.label(RichText::new(tr(self.lang, "cook.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["full", "steps", "ingredients", "timer", "guide"] {
                let key = format!("cook.action.{action}");
                if ui.selectable_label(self.cook_action == action, tr(self.lang, &key)).clicked() {
                    self.cook_action = action.to_string();
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for style in ["warm", "fresh", "minimal"] {
                let key = format!("cook.style.{style}");
                if ui.selectable_label(self.cook_style == style, tr(self.lang, &key)).clicked() {
                    self.cook_style = style.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "cook.title_text"));
            ui.text_edit_singleline(&mut self.cook_title);
        });
        ui.label(tr(self.lang, "cook.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.cook_spec).desired_rows(6).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.cook_output);
        });
        if ui.button(RichText::new(tr(self.lang, "cook.run")).strong().color(pal().accent)).clicked() {
            let parsed: std::result::Result<ali_studio::cooking::CookingRequest, String> =
                serde_json::from_str(&self.cook_spec).map_err(|e| e.to_string());
            match parsed {
                Ok(mut req) => {
                    req.action = self.cook_action.clone();
                    req.output = self.cook_output.clone();
                    if req.title.is_empty() { req.title = self.cook_title.clone(); }
                    if req.source.is_none() && !self.source_path.trim().is_empty() {
                        req.source = Some(self.source_path.clone());
                    }
                    req.style = self.cook_style.clone();
                    req.fa_digits = self.lang != "en";
                    self.emit(Command::Cooking { req });
                }
                Err(e) => self.log.push(format!("cooking: [input] spec JSON: {e}")),
            }
        }
        for line in &self.cook_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn fitness_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "fit.title"));
        ui.label(RichText::new(tr(self.lang, "fit.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["full", "timer", "cards"] {
                let key = format!("fit.action.{action}");
                if ui.selectable_label(self.fit_action == action, tr(self.lang, &key)).clicked() {
                    self.fit_action = action.to_string();
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for style in ["energy", "calm", "minimal"] {
                let key = format!("fit.style.{style}");
                if ui.selectable_label(self.fit_style == style, tr(self.lang, &key)).clicked() {
                    self.fit_style = style.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "fit.title_text"));
            ui.text_edit_singleline(&mut self.fit_title);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "fit.music"));
            ui.text_edit_singleline(&mut self.fit_music);
        });
        ui.label(tr(self.lang, "fit.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.fit_spec).desired_rows(6).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.fit_output);
        });
        if ui.button(RichText::new(tr(self.lang, "fit.run")).strong().color(pal().accent)).clicked() {
            let parsed: std::result::Result<ali_studio::fitness::FitnessRequest, String> =
                serde_json::from_str(&self.fit_spec).map_err(|e| e.to_string());
            match parsed {
                Ok(mut req) => {
                    req.action = self.fit_action.clone();
                    req.output = self.fit_output.clone();
                    if req.title.is_empty() { req.title = self.fit_title.clone(); }
                    if req.music_path.is_none() && !self.fit_music.trim().is_empty() {
                        req.music_path = Some(self.fit_music.clone());
                    }
                    if req.source.is_none() && !self.source_path.trim().is_empty() {
                        req.source = Some(self.source_path.clone());
                    }
                    req.style = self.fit_style.clone();
                    req.fa_digits = self.lang != "en";
                    self.emit(Command::Fitness { req });
                }
                Err(e) => self.log.push(format!("fitness: [input] spec JSON: {e}")),
            }
        }
        for line in &self.fit_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }

    fn subtitle_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "sub.title"));
        ui.label(RichText::new(tr(self.lang, "sub.note")).small().color(pal().muted));
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "sub.input"));
            ui.text_edit_singleline(&mut self.sub_input);
            if ui.button(tr(self.lang, "sub.load")).clicked() {
                let mut req = ali_studio::subtitle_editor::SubtitleEditRequest::default();
                req.action = "check".into();
                req.input = Some(self.sub_input.clone());
                req.language = self.sub_lang.clone();
                self.emit(Command::SubtitleEdit { req });
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "sub.media"));
            ui.text_edit_singleline(&mut self.sub_media);
            if ui.button(tr(self.lang, "sub.snap")).clicked() {
                let mut req = ali_studio::subtitle_editor::SubtitleEditRequest::default();
                req.action = "snap".into();
                req.cues = self.sub_cues.clone();
                req.media_path = Some(self.sub_media.clone());
                self.emit(Command::SubtitleEdit { req });
            }
        });
        // Waveform strip: cached peaks for the snap media when
        // available, cue spans always (selected highlighted).
        let total_ms = self.sub_cues.iter().map(|c| c.end_ms).max().unwrap_or(0).max(1) as f32;
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), 44.0), egui::Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, CornerRadius::same(RADIUS_SM), pal().panel_2);
        if let Some(w) = self.waveforms.get(&self.sub_media) {
            let n = w.peaks.len().max(1);
            for (i, pk) in w.peaks.iter().enumerate() {
                let x = rect.left() + rect.width() * i as f32 / n as f32;
                let h = (*pk).clamp(0.0, 1.0) * rect.height() * 0.45;
                painter.line_segment(
                    [egui::pos2(x, rect.center().y - h), egui::pos2(x, rect.center().y + h)],
                    Stroke::new(1.0_f32, pal().muted));
            }
        }
        for (i, cue) in self.sub_cues.iter().enumerate() {
            let x0 = rect.left() + rect.width() * cue.start_ms as f32 / total_ms;
            let x1 = rect.left() + rect.width() * cue.end_ms as f32 / total_ms;
            let col = if i == self.sub_selected { pal().accent } else { pal().green };
            painter.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(x0, rect.bottom() - 9.0), egui::pos2(x1.max(x0 + 2.0), rect.bottom() - 3.0)),
                CornerRadius::same(2), col);
        }
        ui.label(RichText::new(format!("{} {}", self.sub_cues.len(), tr(self.lang, "sub.cues")))
            .small().color(pal().muted));
        // Cue list editor.
        let mut split_at: Option<usize> = None;
        let mut merge_at: Option<usize> = None;
        let mut delete_at: Option<usize> = None;
        egui::ScrollArea::vertical().max_height(300.0).id_salt("sub_cues").show(ui, |ui| {
            for i in 0..self.sub_cues.len() {
                ui.horizontal(|ui| {
                    if ui.selectable_label(self.sub_selected == i, format!("#{}", i + 1)).clicked() {
                        self.sub_selected = i;
                    }
                    let cue = &mut self.sub_cues[i];
                    ui.add(egui::DragValue::new(&mut cue.start_ms).range(0..=3_600_000).suffix("ms"));
                    ui.add(egui::DragValue::new(&mut cue.end_ms).range(0..=3_600_000).suffix("ms"));
                    ui.text_edit_singleline(&mut cue.text);
                });
                if self.sub_selected == i {
                    ui.horizontal(|ui| {
                        if ui.button(tr(self.lang, "sub.split")).clicked() { split_at = Some(i); }
                        if ui.button(tr(self.lang, "sub.merge")).clicked() { merge_at = Some(i); }
                        if ui.button(tr(self.lang, "sub.delete")).clicked() { delete_at = Some(i); }
                    });
                }
            }
        });
        if let Some(i) = split_at {
            let mid = (self.sub_cues[i].start_ms + self.sub_cues[i].end_ms) / 2;
            if let Err(e) = ali_studio::subtitle_editor::split_cue(&mut self.sub_cues, i, mid) {
                self.log.push(format!("subtitle-edit: {e}"));
            }
        }
        if let Some(i) = merge_at {
            if let Err(e) = ali_studio::subtitle_editor::merge_cues(&mut self.sub_cues, i) {
                self.log.push(format!("subtitle-edit: {e}"));
            }
        }
        if let Some(i) = delete_at {
            if i < self.sub_cues.len() {
                self.sub_cues.remove(i);
                self.sub_selected = self.sub_selected.min(self.sub_cues.len().saturating_sub(1));
            }
        }
        ui.horizontal(|ui| {
            if ui.button(tr(self.lang, "sub.insert")).clicked() {
                let start = self.sub_cues.last().map(|c| c.end_ms + 200).unwrap_or(0);
                self.sub_cues.push(ali_studio::interchange::SubCue {
                    start_ms: start, end_ms: start + 2000,
                    text: String::new(), style: None });
                self.sub_selected = self.sub_cues.len() - 1;
            }
            if ui.button(tr(self.lang, "sub.fix_overlaps")).clicked() {
                ali_studio::subtitle_editor::fix_overlaps(&mut self.sub_cues);
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "sub.shift"));
            ui.text_edit_singleline(&mut self.sub_shift);
            if ui.button(tr(self.lang, "sub.apply_shift")).clicked() {
                if let Ok(d) = self.sub_shift.trim().parse::<i64>() {
                    ali_studio::subtitle_editor::shift_cues(&mut self.sub_cues, -1, d);
                }
            }
        });
        ui.label(tr(self.lang, "sub.dict"));
        ui.add(egui::TextEdit::multiline(&mut self.sub_dict).desired_rows(3).code_editor());
        ui.horizontal(|ui| {
            for lang in ["auto", "fa", "en"] {
                if ui.selectable_label(self.sub_lang == lang, lang).clicked() {
                    self.sub_lang = lang.to_string();
                }
            }
            if ui.button(tr(self.lang, "sub.spell")).clicked() {
                let mut req = ali_studio::subtitle_editor::SubtitleEditRequest::default();
                req.action = "spellcheck".into();
                req.cues = self.sub_cues.clone();
                req.language = self.sub_lang.clone();
                req.dictionary = serde_json::from_str(&self.sub_dict).unwrap_or_default();
                self.emit(Command::SubtitleEdit { req });
            }
            if ui.button(tr(self.lang, "sub.translate")).clicked() {
                match serde_json::from_str(&self.sub_dict) {
                    Ok(dict) => {
                        let mut req = ali_studio::subtitle_editor::SubtitleEditRequest::default();
                        req.action = "translate".into();
                        req.cues = self.sub_cues.clone();
                        req.dictionary = dict;
                        self.emit(Command::SubtitleEdit { req });
                    }
                    Err(e) => self.log.push(format!("subtitle-edit: [input] dictionary JSON: {e}")),
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.sub_output);
            if ui.button(RichText::new(tr(self.lang, "sub.save")).strong().color(pal().accent)).clicked() {
                let mut req = ali_studio::subtitle_editor::SubtitleEditRequest::default();
                req.action = "export".into();
                req.cues = self.sub_cues.clone();
                req.output = self.sub_output.clone();
                self.emit(Command::SubtitleEdit { req });
            }
        });
        for line in &self.sub_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn color_match_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "cm.title"));
        ui.label(RichText::new(tr(self.lang, "cm.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for (action, key) in [("white-balance", "cm.action.wb"), ("match", "cm.action.match"),
                                  ("skin-protect", "cm.action.skin"), ("kelvin", "cm.action.kelvin"),
                                  ("stats", "cm.action.stats")] {
                if ui.selectable_label(self.cm_action == action, tr(self.lang, key)).clicked() {
                    self.cm_action = action.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "cm.source"));
            ui.text_edit_singleline(&mut self.cm_source);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "cm.reference"));
            ui.text_edit_singleline(&mut self.cm_reference);
        });
        ui.add(egui::Slider::new(&mut self.cm_strength, 0.0..=1.0)
            .text(tr(self.lang, "cm.strength")));
        ui.add(egui::Slider::new(&mut self.cm_skin, 0.0..=1.0)
            .text(tr(self.lang, "cm.skin")));
        ui.add(egui::Slider::new(&mut self.cm_kelvin, 2000.0..=12000.0)
            .text(tr(self.lang, "cm.kelvin")));
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.cm_output);
        });
        if ui.button(RichText::new(tr(self.lang, "cm.run")).strong().color(pal().accent)).clicked() {
            let mut req = ali_studio::color_match::ColorMatchRequest::default();
            req.action = self.cm_action.clone();
            req.source = Some(if self.cm_source.trim().is_empty() {
                self.source_path.clone()
            } else { self.cm_source.clone() });
            req.reference = if self.cm_reference.trim().is_empty() {
                None
            } else { Some(self.cm_reference.clone()) };
            req.output = self.cm_output.clone();
            req.strength = self.cm_strength;
            req.skin_protect = self.cm_skin;
            req.kelvin = self.cm_kelvin;
            self.emit(Command::ColorMatch { req });
        }
        for line in &self.cm_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn export_farm_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "farm.title"));
        ui.label(RichText::new(tr(self.lang, "farm.note")).small().color(pal().muted));
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "farm.source"));
            ui.text_edit_singleline(&mut self.farm_source);
        });
        ui.horizontal_wrapped(|ui| {
            for (name, on) in self.farm_platforms.iter_mut() {
                ui.checkbox(on, name.as_str());
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "farm.title_text"));
            ui.text_edit_singleline(&mut self.farm_title);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "farm.srt"));
            ui.text_edit_singleline(&mut self.farm_srt);
            ui.checkbox(&mut self.farm_burn, tr(self.lang, "farm.burn"));
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "farm.fit"));
            for fit in ["pad", "crop"] {
                if ui.selectable_label(self.farm_fit == fit, fit).clicked() {
                    self.farm_fit = fit.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "farm.outdir"));
            ui.text_edit_singleline(&mut self.farm_outdir);
        });
        ui.horizontal(|ui| {
            for (action, key) in [("run", "farm.run"), ("plan", "farm.plan")] {
                if ui.button(RichText::new(tr(self.lang, key)).strong().color(pal().accent)).clicked() {
                    let mut req = ali_studio::export_farm::ExportFarmRequest::default();
                    req.action = action.to_string();
                    req.source = Some(if self.farm_source.trim().is_empty() {
                        self.source_path.clone()
                    } else { self.farm_source.clone() });
                    req.output = self.farm_outdir.clone();
                    req.platforms = self.farm_platforms.iter()
                        .filter(|(_, on)| *on).map(|(n, _)| n.clone()).collect();
                    req.title = self.farm_title.clone();
                    req.srt_path = if self.farm_srt.trim().is_empty() { None } else { Some(self.farm_srt.clone()) };
                    req.burn_captions = self.farm_burn;
                    req.fit = self.farm_fit.clone();
                    req.language = self.lang.to_string();
                    self.emit(Command::ExportFarm { req });
                }
            }
        });
        for line in &self.farm_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn privacy_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "priv.title"));
        ui.label(RichText::new(tr(self.lang, "priv.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["blur", "pixelate", "blackout", "spotlight", "punch-in", "full"] {
                if ui.selectable_label(self.priv_action == action,
                    tr(self.lang, &format!("priv.action.{action}"))).clicked() {
                    self.priv_action = action.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "priv.source"));
            ui.text_edit_singleline(&mut self.priv_source);
        });
        ui.label(tr(self.lang, "priv.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.priv_spec).desired_rows(6).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.priv_output);
            ui.checkbox(&mut self.priv_labels, tr(self.lang, "priv.labels"));
        });
        if ui.button(RichText::new(tr(self.lang, "priv.run")).strong().color(pal().accent)).clicked() {
            match serde_json::from_str::<ali_studio::privacy::PrivacyRequest>(&self.priv_spec) {
                Ok(mut req) => {
                    req.action = self.priv_action.clone();
                    req.output = self.priv_output.clone();
                    req.show_labels = self.priv_labels;
                    if req.source.as_deref().unwrap_or("").trim().is_empty() {
                        req.source = Some(if self.priv_source.trim().is_empty() {
                            self.source_path.clone()
                        } else { self.priv_source.clone() });
                    }
                    self.emit(Command::Privacy { req });
                }
                Err(e) => self.log.push(format!("privacy: [input] spec JSON: {e}")),
            }
        }
        for line in &self.priv_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn visualizer_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "viz.title"));
        ui.label(RichText::new(tr(self.lang, "viz.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["bars", "circle", "waveform", "particles", "full"] {
                if ui.selectable_label(self.viz_action == action,
                    tr(self.lang, &format!("viz.action.{action}"))).clicked() {
                    self.viz_action = action.to_string();
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for style in ["neon", "sunset", "mono", "pastel"] {
                if ui.selectable_label(self.viz_style == style, style).clicked() {
                    self.viz_style = style.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "viz.audio"));
            ui.text_edit_singleline(&mut self.viz_source);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "viz.song"));
            ui.text_edit_singleline(&mut self.viz_title);
            ui.text_edit_singleline(&mut self.viz_artist);
        });
        ui.label(tr(self.lang, "viz.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.viz_spec).desired_rows(4).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.viz_output);
        });
        if ui.button(RichText::new(tr(self.lang, "viz.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.viz_spec.trim().is_empty() { "{}".to_string() } else { self.viz_spec.clone() };
            match serde_json::from_str::<ali_studio::visualizer::VisualizerRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.viz_action.clone();
                    req.style = self.viz_style.clone();
                    req.output = self.viz_output.clone();
                    if !self.viz_title.trim().is_empty() { req.title = self.viz_title.clone(); }
                    if !self.viz_artist.trim().is_empty() { req.artist = self.viz_artist.clone(); }
                    if req.audio_path.as_deref().unwrap_or("").trim().is_empty() {
                        req.audio_path = Some(if self.viz_source.trim().is_empty() {
                            self.source_path.clone()
                        } else { self.viz_source.clone() });
                    }
                    self.emit(Command::Visualizer { req });
                }
                Err(e) => self.log.push(format!("visualizer: [input] spec JSON: {e}")),
            }
        }
        for line in &self.viz_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn intro_outro_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "intro.title"));
        ui.label(RichText::new(tr(self.lang, "intro.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["intro", "outro", "subscribe", "end-screen", "full"] {
                if ui.selectable_label(self.intro_action == action,
                    tr(self.lang, &format!("intro.action.{action}"))).clicked() {
                    self.intro_action = action.to_string();
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for style in ["zoom", "slide", "wipe", "rings", "minimal"] {
                if ui.selectable_label(self.intro_style == style, style).clicked() {
                    self.intro_style = style.to_string();
                }
            }
            for theme in ["dark", "light", "brand"] {
                if ui.selectable_label(self.intro_theme == theme, theme).clicked() {
                    self.intro_theme = theme.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "intro.channel"));
            ui.text_edit_singleline(&mut self.intro_channel);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "intro.tagline"));
            ui.text_edit_singleline(&mut self.intro_tagline);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "intro.logo"));
            ui.text_edit_singleline(&mut self.intro_logo);
            ui.label(tr(self.lang, "intro.music"));
            ui.text_edit_singleline(&mut self.intro_music);
        });
        ui.label(tr(self.lang, "intro.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.intro_spec).desired_rows(4).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.intro_output);
        });
        if ui.button(RichText::new(tr(self.lang, "intro.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.intro_spec.trim().is_empty() { "{}".to_string() } else { self.intro_spec.clone() };
            match serde_json::from_str::<ali_studio::intro_outro::IntroOutroRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.intro_action.clone();
                    req.style = self.intro_style.clone();
                    req.theme = self.intro_theme.clone();
                    req.output = self.intro_output.clone();
                    if !self.intro_channel.trim().is_empty() { req.channel = self.intro_channel.clone(); }
                    if !self.intro_tagline.trim().is_empty() { req.tagline = self.intro_tagline.clone(); }
                    if !self.intro_logo.trim().is_empty() { req.logo = Some(self.intro_logo.clone()); }
                    if !self.intro_music.trim().is_empty() { req.music_path = Some(self.intro_music.clone()); }
                    self.emit(Command::IntroOutro { req });
                }
                Err(e) => self.log.push(format!("intro-outro: [input] spec JSON: {e}")),
            }
        }
        for line in &self.intro_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn stopmotion_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "sm.title"));
        ui.label(RichText::new(tr(self.lang, "sm.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["import", "onion", "hold", "camera", "full"] {
                if ui.selectable_label(self.sm_action == action,
                    tr(self.lang, &format!("sm.action.{action}"))).clicked() {
                    self.sm_action = action.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "sm.source"));
            ui.text_edit_singleline(&mut self.sm_source);
        });
        ui.label(tr(self.lang, "sm.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.sm_spec).desired_rows(5).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.sm_output);
        });
        if ui.button(RichText::new(tr(self.lang, "sm.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.sm_spec.trim().is_empty() { "{}".to_string() } else { self.sm_spec.clone() };
            match serde_json::from_str::<ali_studio::stopmotion::StopMotionRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.sm_action.clone();
                    req.output = self.sm_output.clone();
                    if req.frames.is_empty()
                        && req.source_dir.as_deref().unwrap_or("").trim().is_empty() {
                        let src = if self.sm_source.trim().is_empty() {
                            self.source_path.clone()
                        } else { self.sm_source.clone() };
                        if !src.trim().is_empty() { req.source_dir = Some(src); }
                    }
                    self.emit(Command::StopMotion { req });
                }
                Err(e) => self.log.push(format!("stopmotion: [input] spec JSON: {e}")),
            }
        }
        for line in &self.sm_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn timelapse_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "tl.title"));
        ui.label(RichText::new(tr(self.lang, "tl.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["deflicker", "day-night", "astro", "trails", "full"] {
                if ui.selectable_label(self.tl_action == action,
                    tr(self.lang, &format!("tl.action.{action}"))).clicked() {
                    self.tl_action = action.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "tl.source"));
            ui.text_edit_singleline(&mut self.tl_source);
        });
        ui.label(tr(self.lang, "tl.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.tl_spec).desired_rows(5).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.tl_output);
        });
        if ui.button(RichText::new(tr(self.lang, "tl.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.tl_spec.trim().is_empty() { "{}".to_string() } else { self.tl_spec.clone() };
            match serde_json::from_str::<ali_studio::timelapse::TimelapseRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.tl_action.clone();
                    req.output = self.tl_output.clone();
                    if req.frames.is_empty()
                        && req.source.as_deref().unwrap_or("").trim().is_empty()
                        && req.source_dir.as_deref().unwrap_or("").trim().is_empty() {
                        let src = if self.tl_source.trim().is_empty() {
                            self.source_path.clone()
                        } else { self.tl_source.clone() };
                        if !src.trim().is_empty() {
                            // Directory = frame sequence, file = clip.
                            if std::path::Path::new(&src).is_dir() {
                                req.source_dir = Some(src);
                            } else {
                                req.source = Some(src);
                            }
                        }
                    }
                    self.emit(Command::Timelapse { req });
                }
                Err(e) => self.log.push(format!("timelapse: [input] spec JSON: {e}")),
            }
        }
        for line in &self.tl_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn docscan_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "doc.title"));
        ui.label(RichText::new(tr(self.lang, "doc.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["correct", "flip", "overlay", "full"] {
                if ui.selectable_label(self.doc_action == action,
                    tr(self.lang, &format!("doc.action.{action}"))).clicked() {
                    self.doc_action = action.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "doc.source"));
            ui.text_edit_singleline(&mut self.doc_source);
        });
        ui.label(tr(self.lang, "doc.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.doc_spec).desired_rows(5).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.doc_output);
        });
        if ui.button(RichText::new(tr(self.lang, "doc.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.doc_spec.trim().is_empty() { "{}".to_string() } else { self.doc_spec.clone() };
            match serde_json::from_str::<ali_studio::docscan::DocScanRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.doc_action.clone();
                    req.output = self.doc_output.clone();
                    if req.pages.is_empty() && req.images.is_empty() {
                        let src = if self.doc_source.trim().is_empty() {
                            self.source_path.clone()
                        } else { self.doc_source.clone() };
                        if !src.trim().is_empty() { req.images = vec![src]; }
                    }
                    self.emit(Command::DocScan { req });
                }
                Err(e) => self.log.push(format!("docscan: [input] spec JSON: {e}")),
            }
        }
        for line in &self.doc_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }

    fn music_video_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "mv.title"));
        ui.label(RichText::new(tr(self.lang, "mv.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["beat-cuts", "lyric", "visualizer", "colour-pulse", "full"] {
                if ui.selectable_label(self.mv_action == action,
                    tr(self.lang, &format!("mv.action.{action}"))).clicked() {
                    self.mv_action = action.to_string();
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for style in ["neon", "sunset", "mono", "pastel"] {
                if ui.selectable_label(self.mv_style == style, style).clicked() {
                    self.mv_style = style.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "mv.source"));
            ui.text_edit_singleline(&mut self.mv_source);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "mv.audio"));
            ui.text_edit_singleline(&mut self.mv_audio);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "mv.song"));
            ui.text_edit_singleline(&mut self.mv_title);
            ui.text_edit_singleline(&mut self.mv_artist);
        });
        ui.label(tr(self.lang, "mv.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.mv_spec).desired_rows(5).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.mv_output);
        });
        if ui.button(RichText::new(tr(self.lang, "mv.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.mv_spec.trim().is_empty() { "{}".to_string() } else { self.mv_spec.clone() };
            match serde_json::from_str::<ali_studio::music_video::MusicVideoRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.mv_action.clone();
                    req.style = self.mv_style.clone();
                    req.output = self.mv_output.clone();
                    if !self.mv_title.trim().is_empty() { req.title = self.mv_title.clone(); }
                    if !self.mv_artist.trim().is_empty() { req.artist = self.mv_artist.clone(); }
                    if req.source.is_none() && req.sources.is_empty() {
                        let src = if self.mv_source.trim().is_empty() {
                            self.source_path.clone()
                        } else { self.mv_source.clone() };
                        if !src.trim().is_empty() { req.sources = vec![src]; }
                    }
                    if req.music_path.as_deref().unwrap_or("").trim().is_empty()
                        && !self.mv_audio.trim().is_empty() {
                        req.music_path = Some(self.mv_audio.clone());
                    }
                    self.emit(Command::MusicVideo { req });
                }
                Err(e) => self.log.push(format!("music-video: [input] spec JSON: {e}")),
            }
        }
        for line in &self.mv_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn interview_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "iv.title"));
        ui.label(RichText::new(tr(self.lang, "iv.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["auto-switch", "lower-thirds", "quote-cards", "full"] {
                if ui.selectable_label(self.iv_action == action,
                    tr(self.lang, &format!("iv.action.{action}"))).clicked() {
                    self.iv_action = action.to_string();
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for style in ["studio", "news", "minimal"] {
                if ui.selectable_label(self.iv_style == style, style).clicked() {
                    self.iv_style = style.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "iv.source"));
            ui.text_edit_singleline(&mut self.iv_source);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "iv.second"));
            ui.text_edit_singleline(&mut self.iv_second);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "iv.people"));
            ui.text_edit_singleline(&mut self.iv_host);
            ui.text_edit_singleline(&mut self.iv_guest);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "iv.topic"));
            ui.text_edit_singleline(&mut self.iv_topic);
        });
        ui.label(tr(self.lang, "iv.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.iv_spec).desired_rows(5).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.iv_output);
        });
        if ui.button(RichText::new(tr(self.lang, "iv.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.iv_spec.trim().is_empty() { "{}".to_string() } else { self.iv_spec.clone() };
            match serde_json::from_str::<ali_studio::interview::InterviewRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.iv_action.clone();
                    req.style = self.iv_style.clone();
                    req.output = self.iv_output.clone();
                    if !self.iv_host.trim().is_empty() { req.name_a = self.iv_host.clone(); }
                    if !self.iv_guest.trim().is_empty() { req.name_b = self.iv_guest.clone(); }
                    if !self.iv_topic.trim().is_empty() { req.title = self.iv_topic.clone(); }
                    if req.cam_a.as_deref().unwrap_or("").trim().is_empty() {
                        let src = if self.iv_source.trim().is_empty() {
                            self.source_path.clone()
                        } else { self.iv_source.clone() };
                        if !src.trim().is_empty() { req.cam_a = Some(src); }
                    }
                    if req.cam_b.as_deref().unwrap_or("").trim().is_empty()
                        && !self.iv_second.trim().is_empty() {
                        req.cam_b = Some(self.iv_second.clone());
                    }
                    self.emit(Command::Interview { req });
                }
                Err(e) => self.log.push(format!("interview: [input] spec JSON: {e}")),
            }
        }
        for line in &self.iv_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn travel_vlog_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "tv.title"));
        ui.label(RichText::new(tr(self.lang, "tv.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["map", "chapters", "speed-ramp", "photos", "budget", "full"] {
                if ui.selectable_label(self.tv_action == action,
                    tr(self.lang, &format!("tv.action.{action}"))).clicked() {
                    self.tv_action = action.to_string();
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for style in ["sunset", "ocean", "minimal"] {
                if ui.selectable_label(self.tv_style == style, style).clicked() {
                    self.tv_style = style.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "tv.source"));
            ui.text_edit_singleline(&mut self.tv_source);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "tv.audio"));
            ui.text_edit_singleline(&mut self.tv_audio);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "tv.trip"));
            ui.text_edit_singleline(&mut self.tv_title);
            ui.text_edit_singleline(&mut self.tv_destination);
        });
        ui.label(tr(self.lang, "tv.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.tv_spec).desired_rows(5).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.tv_output);
        });
        if ui.button(RichText::new(tr(self.lang, "tv.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.tv_spec.trim().is_empty() { "{}".to_string() } else { self.tv_spec.clone() };
            match serde_json::from_str::<ali_studio::travel_vlog::TravelVlogRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.tv_action.clone();
                    req.style = self.tv_style.clone();
                    req.output = self.tv_output.clone();
                    if !self.tv_title.trim().is_empty() { req.title = self.tv_title.clone(); }
                    if !self.tv_destination.trim().is_empty() { req.destination = self.tv_destination.clone(); }
                    if req.source.is_none() && req.sources.is_empty() {
                        let src = if self.tv_source.trim().is_empty() {
                            self.source_path.clone()
                        } else { self.tv_source.clone() };
                        if !src.trim().is_empty() { req.sources = vec![src]; }
                    }
                    if req.music_path.as_deref().unwrap_or("").trim().is_empty()
                        && !self.tv_audio.trim().is_empty() {
                        req.music_path = Some(self.tv_audio.clone());
                    }
                    self.emit(Command::TravelVlog { req });
                }
                Err(e) => self.log.push(format!("travel-vlog: [input] spec JSON: {e}")),
            }
        }
        for line in &self.tv_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }

    fn anim_studio_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "anim.title"));
        ui.label(RichText::new(tr(self.lang, "anim.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["rig", "lip-sync", "walk", "full"] {
                if ui.selectable_label(self.anim_action == action,
                    tr(self.lang, &format!("anim.action.{action}"))).clicked() {
                    self.anim_action = action.to_string();
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for style in ["studio", "paper", "night"] {
                if ui.selectable_label(self.anim_style == style, style).clicked() {
                    self.anim_style = style.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "anim.audio"));
            ui.text_edit_singleline(&mut self.anim_audio);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "anim.name"));
            ui.text_edit_singleline(&mut self.anim_title);
        });
        ui.label(tr(self.lang, "anim.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.anim_spec).desired_rows(5).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.anim_output);
        });
        if ui.button(RichText::new(tr(self.lang, "anim.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.anim_spec.trim().is_empty() { "{}".to_string() } else { self.anim_spec.clone() };
            match serde_json::from_str::<ali_studio::anim_studio::AnimStudioRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.anim_action.clone();
                    req.style = self.anim_style.clone();
                    req.output = self.anim_output.clone();
                    if !self.anim_title.trim().is_empty() { req.title = self.anim_title.clone(); }
                    if req.audio_path.as_deref().unwrap_or("").trim().is_empty()
                        && !self.anim_audio.trim().is_empty() {
                        req.audio_path = Some(self.anim_audio.clone());
                    }
                    self.emit(Command::AnimStudio { req });
                }
                Err(e) => self.log.push(format!("anim-studio: [input] spec JSON: {e}")),
            }
        }
        for line in &self.anim_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn comic_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "comic.title"));
        ui.label(RichText::new(tr(self.lang, "comic.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["panels", "bubbles", "page-turn", "full"] {
                if ui.selectable_label(self.comic_action == action,
                    tr(self.lang, &format!("comic.action.{action}"))).clicked() {
                    self.comic_action = action.to_string();
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for reading in ["comic", "manga"] {
                if ui.selectable_label(self.comic_reading == reading, reading).clicked() {
                    self.comic_reading = reading.to_string();
                }
            }
            for style in ["ink", "colour", "sepia"] {
                if ui.selectable_label(self.comic_style == style, style).clicked() {
                    self.comic_style = style.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "comic.audio"));
            ui.text_edit_singleline(&mut self.comic_audio);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "comic.name"));
            ui.text_edit_singleline(&mut self.comic_title);
        });
        ui.label(tr(self.lang, "comic.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.comic_spec).desired_rows(5).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.comic_output);
        });
        if ui.button(RichText::new(tr(self.lang, "comic.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.comic_spec.trim().is_empty() { "{}".to_string() } else { self.comic_spec.clone() };
            match serde_json::from_str::<ali_studio::comic::ComicRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.comic_action.clone();
                    req.reading = self.comic_reading.clone();
                    req.style = self.comic_style.clone();
                    req.output = self.comic_output.clone();
                    if !self.comic_title.trim().is_empty() { req.title = self.comic_title.clone(); }
                    if req.audio_path.as_deref().unwrap_or("").trim().is_empty()
                        && !self.comic_audio.trim().is_empty() {
                        req.audio_path = Some(self.comic_audio.clone());
                    }
                    self.emit(Command::Comic { req });
                }
                Err(e) => self.log.push(format!("comic: [input] spec JSON: {e}")),
            }
        }
        for line in &self.comic_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn audiobook_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "book.title"));
        ui.label(RichText::new(tr(self.lang, "book.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["build", "waveform", "info", "full"] {
                if ui.selectable_label(self.book_action == action,
                    tr(self.lang, &format!("book.action.{action}"))).clicked() {
                    self.book_action = action.to_string();
                    if action == "waveform" && self.book_output.ends_with(".m4b") {
                        self.book_output = "ali-studio-audiobook-wave.mp4".into();
                    }
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for style in ["ink", "warm", "night"] {
                if ui.selectable_label(self.book_style == style, style).clicked() {
                    self.book_style = style.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "book.source"));
            ui.text_edit_singleline(&mut self.book_source);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "book.cover"));
            ui.text_edit_singleline(&mut self.book_cover);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "book.meta"));
            ui.text_edit_singleline(&mut self.book_title);
            ui.text_edit_singleline(&mut self.book_author);
        });
        ui.horizontal(|ui| {
            ui.text_edit_singleline(&mut self.book_narrator);
        });
        ui.label(tr(self.lang, "book.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.book_spec).desired_rows(5).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.book_output);
        });
        if ui.button(RichText::new(tr(self.lang, "book.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.book_spec.trim().is_empty() { "{}".to_string() } else { self.book_spec.clone() };
            match serde_json::from_str::<ali_studio::audiobook::AudiobookRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.book_action.clone();
                    req.style = self.book_style.clone();
                    req.output = self.book_output.clone();
                    if !self.book_title.trim().is_empty() { req.title = self.book_title.clone(); }
                    if !self.book_author.trim().is_empty() { req.author = self.book_author.clone(); }
                    if !self.book_narrator.trim().is_empty() { req.narrator = self.book_narrator.clone(); }
                    if req.source.is_none() && req.sources.is_empty() {
                        let src = if self.book_source.trim().is_empty() {
                            self.source_path.clone()
                        } else { self.book_source.clone() };
                        if !src.trim().is_empty() { req.sources = vec![src]; }
                    }
                    if req.cover.as_deref().unwrap_or("").trim().is_empty()
                        && !self.book_cover.trim().is_empty() {
                        req.cover = Some(self.book_cover.clone());
                    }
                    self.emit(Command::Audiobook { req });
                }
                Err(e) => self.log.push(format!("audiobook: [input] spec JSON: {e}")),
            }
        }
        for line in &self.book_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }

    fn live_stream_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "live.title"));
        ui.label(RichText::new(tr(self.lang, "live.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["scenes", "overlays", "countdown", "rtmp-plan", "record", "full"] {
                if ui.selectable_label(self.live_action == action,
                    tr(self.lang, &format!("live.action.{action}"))).clicked() {
                    self.live_action = action.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "live.name"));
            ui.text_edit_singleline(&mut self.live_title);
            ui.text_edit_singleline(&mut self.live_host);
        });
        ui.label(tr(self.lang, "live.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.live_spec).desired_rows(6).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.live_output);
        });
        if ui.button(RichText::new(tr(self.lang, "live.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.live_spec.trim().is_empty() { "{}".to_string() } else { self.live_spec.clone() };
            match serde_json::from_str::<ali_studio::live_stream::LiveStreamRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.live_action.clone();
                    req.output = self.live_output.clone();
                    if !self.live_title.trim().is_empty() { req.title = self.live_title.clone(); }
                    if !self.live_host.trim().is_empty() { req.host = self.live_host.clone(); }
                    self.emit(Command::LiveStream { req });
                }
                Err(e) => self.log.push(format!("live-stream: [input] spec JSON: {e}")),
            }
        }
        for line in &self.live_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn repair_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "repair.title"));
        ui.label(RichText::new(tr(self.lang, "repair.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["probe", "remux", "sync", "deinterlace", "fps", "full"] {
                if ui.selectable_label(self.repair_action == action,
                    tr(self.lang, &format!("repair.action.{action}"))).clicked() {
                    self.repair_action = action.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "repair.source"));
            ui.text_edit_singleline(&mut self.repair_source);
            if ui.button(tr(self.lang, "d3.browse")).clicked() {
                if let Some(f) = rfd::FileDialog::new().pick_file() {
                    self.repair_source = f.display().to_string();
                }
            }
        });
        ui.label(tr(self.lang, "repair.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.repair_spec).desired_rows(4).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.repair_output);
        });
        if ui.button(RichText::new(tr(self.lang, "repair.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.repair_spec.trim().is_empty() { "{}".to_string() } else { self.repair_spec.clone() };
            match serde_json::from_str::<ali_studio::repair::RepairRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.repair_action.clone();
                    req.output = self.repair_output.clone();
                    let src = if self.repair_source.trim().is_empty() {
                        self.source_path.clone()
                    } else { self.repair_source.clone() };
                    if !src.trim().is_empty() { req.source = Some(src); }
                    self.emit(Command::Repair { req });
                }
                Err(e) => self.log.push(format!("repair: [input] spec JSON: {e}")),
            }
        }
        for line in &self.repair_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn library_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "lib.title"));
        ui.label(RichText::new(tr(self.lang, "lib.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["scan", "rename-plan", "rename", "organize", "duplicates", "catalog", "full"] {
                if ui.selectable_label(self.lib_action == action,
                    tr(self.lang, &format!("lib.action.{action}"))).clicked() {
                    self.lib_action = action.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "lib.dir"));
            ui.text_edit_singleline(&mut self.lib_dir);
            if ui.button(tr(self.lang, "d3.browse")).clicked() {
                if let Some(f) = rfd::FileDialog::new().pick_folder() {
                    self.lib_dir = f.display().to_string();
                }
            }
        });
        ui.label(tr(self.lang, "lib.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.lib_spec).desired_rows(4).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.lib_output);
        });
        if ui.button(RichText::new(tr(self.lang, "lib.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.lib_spec.trim().is_empty() { "{}".to_string() } else { self.lib_spec.clone() };
            match serde_json::from_str::<ali_studio::library::LibraryRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.lib_action.clone();
                    if !self.lib_dir.trim().is_empty() { req.source_dir = self.lib_dir.clone(); }
                    if req.action == "organize" {
                        if req.output_dir.trim().is_empty() { req.output_dir = "ali-studio-organized".into(); }
                    } else if req.output.trim().is_empty() {
                        req.output = self.lib_output.clone();
                    }
                    self.emit(Command::Library { req });
                }
                Err(e) => self.log.push(format!("library: [input] spec JSON: {e}")),
            }
        }
        for line in &self.lib_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }

    fn presentation_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "pres.title"));
        ui.label(RichText::new(tr(self.lang, "pres.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["slides", "speaker", "pointer", "chapters", "full"] {
                if ui.selectable_label(self.pres_action == action,
                    tr(self.lang, &format!("pres.action.{action}"))).clicked() {
                    self.pres_action = action.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "pres.speaker"));
            ui.text_edit_singleline(&mut self.pres_speaker);
            if ui.button(tr(self.lang, "d3.browse")).clicked() {
                if let Some(f) = rfd::FileDialog::new().pick_file() {
                    self.pres_speaker = f.display().to_string();
                }
            }
        });
        ui.label(tr(self.lang, "pres.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.pres_spec).desired_rows(5).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.pres_output);
        });
        if ui.button(RichText::new(tr(self.lang, "pres.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.pres_spec.trim().is_empty() { "{}".to_string() } else { self.pres_spec.clone() };
            match serde_json::from_str::<ali_studio::presentation::PresentationRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.pres_action.clone();
                    if !self.pres_speaker.trim().is_empty() { req.speaker_path = Some(self.pres_speaker.clone()); }
                    if req.output.trim().is_empty() { req.output = self.pres_output.clone(); }
                    self.emit(Command::Presentation { req });
                }
                Err(e) => self.log.push(format!("presentation: [input] spec JSON: {e}")),
            }
        }
        for line in &self.pres_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn kids_story_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "kids.title"));
        ui.label(RichText::new(tr(self.lang, "kids.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["pages", "narration", "highlight", "sfx", "full"] {
                if ui.selectable_label(self.kids_action == action,
                    tr(self.lang, &format!("kids.action.{action}"))).clicked() {
                    self.kids_action = action.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "kids.narration"));
            ui.text_edit_singleline(&mut self.kids_narration);
            if ui.button(tr(self.lang, "d3.browse")).clicked() {
                if let Some(f) = rfd::FileDialog::new().pick_file() {
                    self.kids_narration = f.display().to_string();
                }
            }
        });
        ui.label(tr(self.lang, "kids.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.kids_spec).desired_rows(5).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.kids_output);
        });
        if ui.button(RichText::new(tr(self.lang, "kids.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.kids_spec.trim().is_empty() { "{}".to_string() } else { self.kids_spec.clone() };
            match serde_json::from_str::<ali_studio::kids_story::KidsStoryRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.kids_action.clone();
                    if !self.kids_narration.trim().is_empty() { req.narration_path = Some(self.kids_narration.clone()); }
                    if req.output.trim().is_empty() { req.output = self.kids_output.clone(); }
                    self.emit(Command::KidsStory { req });
                }
                Err(e) => self.log.push(format!("kids-story: [input] spec JSON: {e}")),
            }
        }
        for line in &self.kids_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn ad_product_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "ad.title"));
        ui.label(RichText::new(tr(self.lang, "ad.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["variants", "price-cta", "logo", "crops", "full"] {
                if ui.selectable_label(self.ad_action == action,
                    tr(self.lang, &format!("ad.action.{action}"))).clicked() {
                    self.ad_action = action.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "ad.product"));
            ui.text_edit_singleline(&mut self.ad_product_name);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "ad.price"));
            ui.text_edit_singleline(&mut self.ad_price);
            ui.label(tr(self.lang, "ad.cta"));
            ui.text_edit_singleline(&mut self.ad_cta);
        });
        ui.label(tr(self.lang, "ad.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.ad_spec).desired_rows(5).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.ad_output);
        });
        if ui.button(RichText::new(tr(self.lang, "ad.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.ad_spec.trim().is_empty() { "{}".to_string() } else { self.ad_spec.clone() };
            match serde_json::from_str::<ali_studio::ad_product::AdProductRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.ad_action.clone();
                    if !self.ad_product_name.trim().is_empty() { req.product = self.ad_product_name.clone(); }
                    if !self.ad_price.trim().is_empty() { req.price = self.ad_price.clone(); }
                    if !self.ad_cta.trim().is_empty() { req.cta = self.ad_cta.clone(); }
                    if req.output.trim().is_empty() { req.output = self.ad_output.clone(); }
                    self.emit(Command::AdProduct { req });
                }
                Err(e) => self.log.push(format!("ad-product: [input] spec JSON: {e}")),
            }
        }
        for line in &self.ad_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }

    fn documentary_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "docu.title"));
        ui.label(RichText::new(tr(self.lang, "docu.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["narration", "archive", "map", "timeline", "credits", "full"] {
                if ui.selectable_label(self.docu_action == action,
                    tr(self.lang, &format!("docu.action.{action}"))).clicked() {
                    self.docu_action = action.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "docu.narration"));
            ui.text_edit_singleline(&mut self.docu_narration);
            if ui.button(tr(self.lang, "d3.browse")).clicked() {
                if let Some(f) = rfd::FileDialog::new().pick_file() {
                    self.docu_narration = f.display().to_string();
                }
            }
        });
        ui.label(tr(self.lang, "docu.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.docu_spec).desired_rows(5).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.docu_output);
        });
        if ui.button(RichText::new(tr(self.lang, "docu.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.docu_spec.trim().is_empty() { "{}".to_string() } else { self.docu_spec.clone() };
            match serde_json::from_str::<ali_studio::documentary::DocumentaryRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.docu_action.clone();
                    if !self.docu_narration.trim().is_empty() { req.narration_path = Some(self.docu_narration.clone()); }
                    if req.output.trim().is_empty() { req.output = self.docu_output.clone(); }
                    self.emit(Command::Documentary { req });
                }
                Err(e) => self.log.push(format!("documentary: [input] spec JSON: {e}")),
            }
        }
        for line in &self.docu_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn music_practice_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "mprac.title"));
        ui.label(RichText::new(tr(self.lang, "mprac.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["loop", "metronome", "chords", "tuner", "full"] {
                if ui.selectable_label(self.mprac_action == action,
                    tr(self.lang, &format!("mprac.action.{action}"))).clicked() {
                    self.mprac_action = action.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "mprac.audio"));
            ui.text_edit_singleline(&mut self.mprac_audio);
            if ui.button(tr(self.lang, "d3.browse")).clicked() {
                if let Some(f) = rfd::FileDialog::new().pick_file() {
                    self.mprac_audio = f.display().to_string();
                }
            }
        });
        ui.label(tr(self.lang, "mprac.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.mprac_spec).desired_rows(5).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.mprac_output);
        });
        if ui.button(RichText::new(tr(self.lang, "mprac.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.mprac_spec.trim().is_empty() { "{}".to_string() } else { self.mprac_spec.clone() };
            match serde_json::from_str::<ali_studio::music_practice::MusicPracticeRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.mprac_action.clone();
                    if !self.mprac_audio.trim().is_empty() { req.audio_path = Some(self.mprac_audio.clone()); }
                    if req.output.trim().is_empty() { req.output = self.mprac_output.clone(); }
                    self.emit(Command::MusicPractice { req });
                }
                Err(e) => self.log.push(format!("music-practice: [input] spec JSON: {e}")),
            }
        }
        for line in &self.mprac_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn language_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "lang.title"));
        ui.label(RichText::new(tr(self.lang, "lang.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["shadowing", "dual-subtitles", "vocab", "pronunciation", "full"] {
                if ui.selectable_label(self.lang_action == action,
                    tr(self.lang, &format!("lang.action.{action}"))).clicked() {
                    self.lang_action = action.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "lang.source"));
            ui.text_edit_singleline(&mut self.lang_source);
            if ui.button(tr(self.lang, "d3.browse")).clicked() {
                if let Some(f) = rfd::FileDialog::new().pick_file() {
                    self.lang_source = f.display().to_string();
                }
            }
        });
        ui.label(tr(self.lang, "lang.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.lang_spec).desired_rows(5).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.lang_output);
        });
        if ui.button(RichText::new(tr(self.lang, "lang.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.lang_spec.trim().is_empty() { "{}".to_string() } else { self.lang_spec.clone() };
            match serde_json::from_str::<ali_studio::language::LanguageRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.lang_action.clone();
                    if !self.lang_source.trim().is_empty() { req.source_path = Some(self.lang_source.clone()); }
                    if req.output.trim().is_empty() { req.output = self.lang_output.clone(); }
                    self.emit(Command::Language { req });
                }
                Err(e) => self.log.push(format!("language: [input] spec JSON: {e}")),
            }
        }
        for line in &self.lang_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn shop_live_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "shop.title"));
        ui.label(RichText::new(tr(self.lang, "shop.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["product", "countdown", "ticker", "recipe", "full"] {
                if ui.selectable_label(self.shop_action == action,
                    tr(self.lang, &format!("shop.action.{action}"))).clicked() {
                    self.shop_action = action.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "shop.source"));
            ui.text_edit_singleline(&mut self.shop_source);
            if ui.button(tr(self.lang, "d3.browse")).clicked() {
                if let Some(f) = rfd::FileDialog::new().pick_file() {
                    self.shop_source = f.display().to_string();
                }
            }
        });
        ui.label(tr(self.lang, "shop.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.shop_spec).desired_rows(5).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.shop_output);
        });
        if ui.button(RichText::new(tr(self.lang, "shop.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.shop_spec.trim().is_empty() { "{\"action\":\"full\"}".to_string() } else { self.shop_spec.clone() };
            match serde_json::from_str::<ali_studio::shop_live::ShopLiveRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.shop_action.clone();
                    if !self.shop_source.trim().is_empty() { req.source_path = Some(self.shop_source.clone()); }
                    if req.output.trim().is_empty() { req.output = self.shop_output.clone(); }
                    self.emit(Command::ShopLive { req });
                }
                Err(e) => self.log.push(format!("shop-live: [input] spec JSON: {e}")),
            }
        }
        for line in &self.shop_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn sermon_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "sermon.title"));
        ui.label(RichText::new(tr(self.lang, "sermon.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["quote", "chapters", "audio-clean", "full"] {
                if ui.selectable_label(self.sermon_action == action,
                    tr(self.lang, &format!("sermon.action.{action}"))).clicked() {
                    self.sermon_action = action.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "sermon.source"));
            ui.text_edit_singleline(&mut self.sermon_source);
            if ui.button(tr(self.lang, "d3.browse")).clicked() {
                if let Some(f) = rfd::FileDialog::new().pick_file() {
                    self.sermon_source = f.display().to_string();
                }
            }
        });
        ui.label(tr(self.lang, "sermon.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.sermon_spec).desired_rows(5).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.sermon_output);
        });
        if ui.button(RichText::new(tr(self.lang, "sermon.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.sermon_spec.trim().is_empty() { "{\"action\":\"full\"}".to_string() } else { self.sermon_spec.clone() };
            match serde_json::from_str::<ali_studio::sermon::SermonRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.sermon_action.clone();
                    if !self.sermon_source.trim().is_empty() { req.source_path = Some(self.sermon_source.clone()); }
                    if req.output.trim().is_empty() { req.output = self.sermon_output.clone(); }
                    self.emit(Command::Sermon { req });
                }
                Err(e) => self.log.push(format!("sermon: [input] spec JSON: {e}")),
            }
        }
        for line in &self.sermon_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn security_cam_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "seccam.title"));
        ui.label(RichText::new(tr(self.lang, "seccam.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["events", "timelapse", "privacy", "full"] {
                if ui.selectable_label(self.seccam_action == action,
                    tr(self.lang, &format!("seccam.action.{action}"))).clicked() {
                    self.seccam_action = action.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "seccam.source"));
            ui.text_edit_singleline(&mut self.seccam_source);
            if ui.button(tr(self.lang, "d3.browse")).clicked() {
                if let Some(f) = rfd::FileDialog::new().pick_file() {
                    self.seccam_source = f.display().to_string();
                }
            }
        });
        ui.label(tr(self.lang, "seccam.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.seccam_spec).desired_rows(5).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.seccam_output);
        });
        if ui.button(RichText::new(tr(self.lang, "seccam.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.seccam_spec.trim().is_empty() { "{\"action\":\"full\"}".to_string() } else { self.seccam_spec.clone() };
            match serde_json::from_str::<ali_studio::security_cam::SecurityCamRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.seccam_action.clone();
                    if !self.seccam_source.trim().is_empty() { req.source = Some(self.seccam_source.clone()); }
                    if req.output.trim().is_empty() { req.output = self.seccam_output.clone(); }
                    self.emit(Command::SecurityCam { req });
                }
                Err(e) => self.log.push(format!("security-cam: [input] spec JSON: {e}")),
            }
        }
        for line in &self.seccam_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn karaoke_party_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "kparty.title"));
        ui.label(RichText::new(tr(self.lang, "kparty.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["dual", "score", "countdown", "full"] {
                if ui.selectable_label(self.kparty_action == action,
                    tr(self.lang, &format!("kparty.action.{action}"))).clicked() {
                    self.kparty_action = action.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "kparty.source"));
            ui.text_edit_singleline(&mut self.kparty_source);
            if ui.button(tr(self.lang, "d3.browse")).clicked() {
                if let Some(f) = rfd::FileDialog::new().pick_file() {
                    self.kparty_source = f.display().to_string();
                }
            }
        });
        ui.label(tr(self.lang, "kparty.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.kparty_spec).desired_rows(5).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.kparty_output);
        });
        if ui.button(RichText::new(tr(self.lang, "kparty.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.kparty_spec.trim().is_empty() { "{\"action\":\"full\"}".to_string() } else { self.kparty_spec.clone() };
            match serde_json::from_str::<ali_studio::karaoke_party::KaraokePartyRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.kparty_action.clone();
                    if !self.kparty_source.trim().is_empty() { req.source_path = Some(self.kparty_source.clone()); }
                    if req.output.trim().is_empty() { req.output = self.kparty_output.clone(); }
                    self.emit(Command::KaraokeParty { req });
                }
                Err(e) => self.log.push(format!("karaoke-party: [input] spec JSON: {e}")),
            }
        }
        for line in &self.kparty_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn weather_cards_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "wcards.title"));
        ui.label(RichText::new(tr(self.lang, "wcards.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["today", "forecast", "news", "full"] {
                if ui.selectable_label(self.wcards_action == action,
                    tr(self.lang, &format!("wcards.action.{action}"))).clicked() {
                    self.wcards_action = action.to_string();
                }
            }
        });
        ui.label(tr(self.lang, "wcards.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.wcards_spec).desired_rows(5).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.wcards_output);
        });
        if ui.button(RichText::new(tr(self.lang, "wcards.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.wcards_spec.trim().is_empty() { "{\"action\":\"full\"}".to_string() } else { self.wcards_spec.clone() };
            match serde_json::from_str::<ali_studio::weather_cards::WeatherCardsRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.wcards_action.clone();
                    if req.output.trim().is_empty() { req.output = self.wcards_output.clone(); }
                    self.emit(Command::WeatherCards { req });
                }
                Err(e) => self.log.push(format!("weather-cards: [input] spec JSON: {e}")),
            }
        }
        for line in &self.wcards_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn family_archive_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "famarch.title"));
        ui.label(RichText::new(tr(self.lang, "famarch.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["chapters", "restore", "slideshow", "full"] {
                if ui.selectable_label(self.famarch_action == action,
                    tr(self.lang, &format!("famarch.action.{action}"))).clicked() {
                    self.famarch_action = action.to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "famarch.source"));
            ui.text_edit_singleline(&mut self.famarch_source);
            if ui.button(tr(self.lang, "d3.browse")).clicked() {
                if let Some(f) = rfd::FileDialog::new().pick_file() {
                    self.famarch_source = f.display().to_string();
                }
            }
        });
        ui.label(tr(self.lang, "famarch.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.famarch_spec).desired_rows(5).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.famarch_output);
        });
        if ui.button(RichText::new(tr(self.lang, "famarch.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.famarch_spec.trim().is_empty() { "{\"action\":\"full\"}".to_string() } else { self.famarch_spec.clone() };
            match serde_json::from_str::<ali_studio::family_archive::FamilyArchiveRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.famarch_action.clone();
                    if !self.famarch_source.trim().is_empty() { req.source_path = Some(self.famarch_source.clone()); }
                    if req.output.trim().is_empty() { req.output = self.famarch_output.clone(); }
                    self.emit(Command::FamilyArchive { req });
                }
                Err(e) => self.log.push(format!("family-archive: [input] spec JSON: {e}")),
            }
        }
        for line in &self.famarch_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn code_tutorial_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "codetut.title"));
        ui.label(RichText::new(tr(self.lang, "codetut.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["typing", "highlight", "terminal", "full"] {
                if ui.selectable_label(self.codetut_action == action,
                    tr(self.lang, &format!("codetut.action.{action}"))).clicked() {
                    self.codetut_action = action.to_string();
                }
            }
        });
        ui.label(tr(self.lang, "codetut.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.codetut_spec).desired_rows(5).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.codetut_output);
        });
        if ui.button(RichText::new(tr(self.lang, "codetut.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.codetut_spec.trim().is_empty() { "{\"action\":\"full\"}".to_string() } else { self.codetut_spec.clone() };
            match serde_json::from_str::<ali_studio::code_tutorial::CodeTutorialRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.codetut_action.clone();
                    if req.output.trim().is_empty() { req.output = self.codetut_output.clone(); }
                    self.emit(Command::CodeTutorial { req });
                }
                Err(e) => self.log.push(format!("code-tutorial: [input] spec JSON: {e}")),
            }
        }
        for line in &self.codetut_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn finance_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "fin.title"));
        ui.label(RichText::new(tr(self.lang, "fin.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["chart", "ticker", "portfolio", "full"] {
                if ui.selectable_label(self.fin_action == action,
                    tr(self.lang, &format!("fin.action.{action}"))).clicked() {
                    self.fin_action = action.to_string();
                }
            }
        });
        ui.label(tr(self.lang, "fin.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.fin_spec).desired_rows(5).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.fin_output);
        });
        if ui.button(RichText::new(tr(self.lang, "fin.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.fin_spec.trim().is_empty() { "{\"action\":\"full\"}".to_string() } else { self.fin_spec.clone() };
            match serde_json::from_str::<ali_studio::finance::FinanceRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.fin_action.clone();
                    if req.output.trim().is_empty() { req.output = self.fin_output.clone(); }
                    self.emit(Command::Finance { req });
                }
                Err(e) => self.log.push(format!("finance: [input] spec JSON: {e}")),
            }
        }
        for line in &self.fin_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn health_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "health.title"));
        ui.label(RichText::new(tr(self.lang, "health.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["charts", "meditation", "breathing", "full"] {
                if ui.selectable_label(self.health_action == action,
                    tr(self.lang, &format!("health.action.{action}"))).clicked() {
                    self.health_action = action.to_string();
                }
            }
        });
        ui.label(tr(self.lang, "health.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.health_spec).desired_rows(5).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.health_output);
        });
        if ui.button(RichText::new(tr(self.lang, "health.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.health_spec.trim().is_empty() { "{\"action\":\"full\"}".to_string() } else { self.health_spec.clone() };
            match serde_json::from_str::<ali_studio::health::HealthRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.health_action.clone();
                    if req.output.trim().is_empty() { req.output = self.health_output.clone(); }
                    self.emit(Command::Health { req });
                }
                Err(e) => self.log.push(format!("health: [input] spec JSON: {e}")),
            }
        }
        for line in &self.health_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn virtual_bg_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "vbg.title"));
        ui.label(RichText::new(tr(self.lang, "vbg.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["plate", "blur", "relight", "full"] {
                if ui.selectable_label(self.vbg_action == action,
                    tr(self.lang, &format!("vbg.action.{action}"))).clicked() {
                    self.vbg_action = action.to_string();
                }
            }
        });
        ui.label(tr(self.lang, "vbg.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.vbg_spec).desired_rows(5).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.vbg_output);
        });
        if ui.button(RichText::new(tr(self.lang, "vbg.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.vbg_spec.trim().is_empty() { "{\"action\":\"full\"}".to_string() } else { self.vbg_spec.clone() };
            match serde_json::from_str::<ali_studio::virtual_bg::VirtualBgRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.vbg_action.clone();
                    if req.output.trim().is_empty() { req.output = self.vbg_output.clone(); }
                    self.emit(Command::VirtualBg { req });
                }
                Err(e) => self.log.push(format!("vbg: [input] spec JSON: {e}")),
            }
        }
        for line in &self.vbg_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn product_spin_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "pspin.title"));
        ui.label(RichText::new(tr(self.lang, "pspin.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["spin", "unboxing", "specs", "full"] {
                if ui.selectable_label(self.pspin_action == action,
                    tr(self.lang, &format!("pspin.action.{action}"))).clicked() {
                    self.pspin_action = action.to_string();
                }
            }
        });
        ui.label(tr(self.lang, "pspin.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.pspin_spec).desired_rows(5).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.pspin_output);
        });
        if ui.button(RichText::new(tr(self.lang, "pspin.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.pspin_spec.trim().is_empty() { "{\"action\":\"full\"}".to_string() } else { self.pspin_spec.clone() };
            match serde_json::from_str::<ali_studio::product_spin::ProductSpinRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.pspin_action.clone();
                    if req.output.trim().is_empty() { req.output = self.pspin_output.clone(); }
                    self.emit(Command::ProductSpin { req });
                }
                Err(e) => self.log.push(format!("pspin: [input] spec JSON: {e}")),
            }
        }
        for line in &self.pspin_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn event_promo_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "epromo.title"));
        ui.label(RichText::new(tr(self.lang, "epromo.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["countdown", "tickets", "schedule", "full"] {
                if ui.selectable_label(self.epromo_action == action,
                    tr(self.lang, &format!("epromo.action.{action}"))).clicked() {
                    self.epromo_action = action.to_string();
                }
            }
        });
        ui.label(tr(self.lang, "epromo.spec"));
        ui.add(egui::TextEdit::multiline(&mut self.epromo_spec).desired_rows(5).code_editor());
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "d3.output"));
            ui.text_edit_singleline(&mut self.epromo_output);
        });
        if ui.button(RichText::new(tr(self.lang, "epromo.run")).strong().color(pal().accent)).clicked() {
            let spec = if self.epromo_spec.trim().is_empty() { "{\"action\":\"full\"}".to_string() } else { self.epromo_spec.clone() };
            match serde_json::from_str::<ali_studio::event_promo::EventPromoRequest>(&spec) {
                Ok(mut req) => {
                    req.action = self.epromo_action.clone();
                    if req.output.trim().is_empty() { req.output = self.epromo_output.clone(); }
                    self.emit(Command::EventPromo { req });
                }
                Err(e) => self.log.push(format!("epromo: [input] spec JSON: {e}")),
            }
        }
        for line in &self.epromo_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn archive_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "archive.title"));
        ui.label(RichText::new(tr(self.lang, "archive.note"))
            .small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            for action in ["pack", "unpack", "verify", "snapshot", "snapshots", "diff", "consolidate"] {
                let key = format!("archive.action.{action}");
                if ui.selectable_label(self.archive_action == action, tr(self.lang, &key)).clicked() {
                    self.archive_action = action.to_string();
                    self.archive_output = match action {
                        "pack" => "ali-studio-project.alipack".into(),
                        "unpack" => "ali-studio-restored".into(),
                        "consolidate" => "ali-studio-consolidated".into(),
                        _ => self.archive_output.clone(),
                    };
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "archive.project"));
            ui.text_edit_singleline(&mut self.archive_project);
            if ui.button(tr(self.lang, "d3.browse")).clicked() {
                if let Some(f) = rfd::FileDialog::new()
                    .add_filter("aliproject", &["aliproject", "json"]).pick_file()
                {
                    self.archive_project = f.display().to_string();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "archive.pack_path"));
            ui.text_edit_singleline(&mut self.archive_pack);
            if ui.button(tr(self.lang, "d3.browse")).clicked() {
                if let Some(f) = rfd::FileDialog::new()
                    .add_filter("alipack", &["alipack"]).pick_file()
                {
                    self.archive_pack = f.display().to_string();
                }
            }
        });
        if self.archive_action == "diff" {
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "archive.other"));
                ui.text_edit_singleline(&mut self.archive_other);
            });
        }
        if self.archive_action == "snapshot" {
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "archive.name"));
                ui.text_edit_singleline(&mut self.archive_name);
            });
        }
        if matches!(self.archive_action.as_str(), "pack" | "unpack" | "consolidate") {
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "archive.output"));
                ui.text_edit_singleline(&mut self.archive_output);
            });
        }
        if self.archive_action == "consolidate" {
            ui.horizontal(|ui| {
                ui.label(tr(self.lang, "archive.handles"));
                ui.add(egui::DragValue::new(&mut self.archive_handles_ms).range(0..=10000));
            });
        }
        if self.archive_action == "pack" {
            ui.checkbox(&mut self.archive_allow_missing, tr(self.lang, "archive.allow_missing"));
        }
        if matches!(self.archive_action.as_str(), "unpack" | "consolidate" | "snapshot") {
            ui.checkbox(&mut self.archive_overwrite, tr(self.lang, "archive.overwrite"));
        }
        if ui.button(RichText::new(tr(self.lang, "archive.run"))
            .strong().color(pal().accent)).clicked()
        {
            // Empty project field = the current editor project,
            // saved to the work dir first (never faked).
            let mut project_path = self.archive_project.clone();
            if project_path.trim().is_empty()
                && matches!(self.archive_action.as_str(), "pack" | "snapshot" | "consolidate" | "diff")
            {
                let path = format!("{}/archive-current.aliproject", self.work_dir);
                match std::fs::create_dir_all(&self.work_dir)
                    .map_err(|e| e.to_string())
                    .and_then(|_| self.current_ali_project()
                        .save(std::path::Path::new(&path))
                        .map_err(|e| e.to_string()))
                {
                    Ok(()) => project_path = path,
                    Err(e) => self.log.push(format!("[input] archive current project save failed: {e}")),
                }
            }
            let req = ali_studio::archive::ArchiveRequest {
                action: self.archive_action.clone(),
                project_path,
                pack_path: self.archive_pack.clone(),
                output: self.archive_output.clone(),
                other_project_path: self.archive_other.clone(),
                snapshot_dir: format!("{}/snapshots", self.work_dir),
                snapshot_name: self.archive_name.clone(),
                allow_missing: self.archive_allow_missing,
                overwrite: self.archive_overwrite,
                handles_ms: self.archive_handles_ms,
                ..Default::default()
            };
            self.emit(Command::Archive { req });
        }
        for line in &self.archive_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }
    fn draw_snapshot(&mut self) {
        self.draw_undo.push(self.draw_project.clone());
        if self.draw_undo.len() > 50 {
            self.draw_undo.drain(..self.draw_undo.len() - 50);
        }
        self.draw_redo.clear();
    }

    fn node_demo_graph(&self) -> ali_studio::node_graph::NodeGraph {
        use ali_studio::node_graph::{GraphNode, NodeGraph, NodeKind, Wire};
        use ali_studio::rust_form::real_render::RealEffect;
        let mut eq = RealEffect::new("eq");
        eq.contrast = Some(1.15);
        eq.saturation = Some(1.2);
        let mut blur = RealEffect::new("blur");
        blur.radius = Some(1.5);
        let mut fade = RealEffect::new("fade_out");
        fade.duration_ms = Some(500);
        let source = if self.source_path.trim().is_empty() {
            "input.mp4".to_string()
        } else {
            self.source_path.clone()
        };
        NodeGraph {
            nodes: vec![
                GraphNode::new("src", NodeKind::Source {
                    path: source, start_ms: None, end_ms: None,
                }, 30.0, 120.0),
                GraphNode::new("eq", NodeKind::Effect { effect: eq }, 240.0, 60.0),
                GraphNode::new("blur", NodeKind::Effect { effect: blur }, 240.0, 190.0),
                GraphNode::new("shape", NodeKind::Shape {
                    shape: "baocut".into(),
                    spec: serde_json::json!({
                        "scope": "cut the talking head, add subtitles, export MP4",
                        "source_duration_ms": 10000,
                        "words": [
                            {"text": "hello", "range": {"start_ms": 0, "end_ms": 1000}, "is_filler": false, "is_restart": false},
                            {"text": "world", "range": {"start_ms": 4000, "end_ms": 5000}, "is_filler": false, "is_restart": false}
                        ],
                        "subtitles": [{"range": {"start_ms": 0, "end_ms": 5000}, "text": "hello world", "track": "Original"}],
                        "cut_ops": ["RemoveFillers"],
                        "style_bundles": [{"contract": "Baocut1", "seekable": true, "assets_vendored": true}],
                        "template": "Explainer",
                        "review_approved": true,
                        "export_kinds": ["Mp4"],
                        "receipt": {"frames_checked": [0, 30], "checks": [["duration", true]], "needs_human": []},
                        "real_clips": [{"source": "upstream.mp4", "start_ms": 0, "end_ms": 2000}],
                    }),
                }, 450.0, 120.0),
                GraphNode::new("fade", NodeKind::Effect { effect: fade }, 660.0, 120.0),
                GraphNode::new("out", NodeKind::Output {
                    path: "ali-studio-nodes-out.mp4".into(),
                    vertical: false, width: None, height: None,
                }, 870.0, 120.0),
            ],
            wires: vec![
                Wire { from: "src".into(), to: "eq".into() },
                Wire { from: "eq".into(), to: "blur".into() },
                Wire { from: "blur".into(), to: "shape".into() },
                Wire { from: "shape".into(), to: "fade".into() },
                Wire { from: "fade".into(), to: "out".into() },
            ],
        }
    }

    fn node_add(&mut self, kind: ali_studio::node_graph::NodeKind) {
        use ali_studio::node_graph::GraphNode;
        loop {
            self.node_next_id += 1;
            let id = format!("n{}", self.node_next_id);
            if self.node_graph.node(&id).is_none() {
                let offset = (self.node_graph.nodes.len() % 6) as f32 * 36.0;
                self.node_graph.nodes.push(GraphNode::new(
                    &id, kind, 60.0 + offset, 60.0 + offset));
                self.node_selected = Some(id);
                self.node_sync_params();
                self.autosave();
                break;
            }
        }
    }

    fn node_sync_params(&mut self) {
        self.node_params = match self.node_selected.as_ref()
            .and_then(|id| self.node_graph.node(id))
        {
            Some(node) => serde_json::to_string_pretty(&node.kind)
                .unwrap_or_else(|_| "{}".into()),
            None => "{}".into(),
        };
        self.node_params_error = None;
    }

    fn nodes_panel(&mut self, ui: &mut egui::Ui) {
        use ali_studio::node_graph::NodeKind;
        use ali_studio::rust_form::real_render::RealEffect;
        section_title(ui, tr(self.lang, "nodes.title"));
        ui.label(RichText::new(tr(self.lang, "nodes.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr(self.lang, "nodes.add_source")).clicked() {
                let path = if self.source_path.trim().is_empty() {
                    "input.mp4".to_string()
                } else {
                    self.source_path.clone()
                };
                self.node_add(NodeKind::Source { path, start_ms: None, end_ms: None });
            }
            ui.label(tr(self.lang, "nodes.add_effect"));
            egui::ComboBox::from_id_salt("node-effect-kind")
                .selected_text(self.node_effect_kind.clone())
                .show_ui(ui, |ui| {
                    for kind in ali_studio::node_graph::EFFECT_KINDS {
                        ui.selectable_value(
                            &mut self.node_effect_kind, kind.to_string(), *kind);
                    }
                });
            if ui.button("+").clicked() {
                let mut effect = RealEffect::new(&self.node_effect_kind);
                match self.node_effect_kind.as_str() {
                    "eq" => effect.contrast = Some(1.1),
                    "hue" => effect.degrees = Some(10.0),
                    "blur" => effect.radius = Some(2.0),
                    "sharpen" => effect.amount = Some(0.5),
                    "vignette" => effect.amount = Some(0.35),
                    "chromakey" => {
                        effect.color = Some("00FF00".into());
                        effect.similarity = Some(0.3);
                    }
                    "crop" => {
                        effect.w = Some(0.8);
                        effect.h = Some(0.8);
                    }
                    "zoom" => effect.zoom = Some(1.25),
                    "fade_in" | "fade_out" => effect.duration_ms = Some(500),
                    "volume" => effect.gain_db = Some(-3.0),
                    "brightness_keyframes" => {
                        effect.keyframes = vec![
                            ali_studio::rust_form::real_render::EffectKeyframe { at_ms: 0, value: 0.0 },
                            ali_studio::rust_form::real_render::EffectKeyframe { at_ms: 2000, value: 0.15 },
                        ];
                    }
                    "zoom_keyframes" | "zoompan" => {
                        effect.from_zoom = Some(1.0);
                        effect.to_zoom = Some(1.3);
                        effect.duration_ms = Some(3000);
                    }
                    "opacity_keyframes" => {
                        effect.keyframes = vec![
                            ali_studio::rust_form::real_render::EffectKeyframe { at_ms: 0, value: 0.0 },
                            ali_studio::rust_form::real_render::EffectKeyframe { at_ms: 1000, value: 1.0 },
                        ];
                    }
                    "volume_keyframes" => {
                        effect.keyframes = vec![
                            ali_studio::rust_form::real_render::EffectKeyframe { at_ms: 0, value: -12.0 },
                            ali_studio::rust_form::real_render::EffectKeyframe { at_ms: 1000, value: 0.0 },
                        ];
                    }
                    "eq_bands" => effect.bass_db = Some(3.0),
                    "compressor" => {
                        effect.threshold_db = Some(-18.0);
                        effect.ratio = Some(4.0);
                    }
                    "reverb" => {
                        effect.delay_ms = Some(120);
                        effect.decay = Some(0.35);
                    }
                    "denoise" => effect.noise_reduction = Some(12.0),
                    _ => {}
                }
                self.node_add(NodeKind::Effect { effect });
            }
            if ui.button(tr(self.lang, "nodes.add_shape")).clicked() {
                let shape = self.selected_shape
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "baocut".into());
                self.node_add(NodeKind::Shape { shape, spec: serde_json::json!({}) });
            }
            if ui.button(tr(self.lang, "nodes.add_decorate")).clicked() {
                self.node_add(NodeKind::Decorate {
                    spec: ali_studio::decorate::DecorateSpec {
                        source_path: String::new(),
                        output_path: String::new(),
                        work_dir: None,
                        titles: Vec::new(),
                        watermark: None,
                        subtitles: None,
                        stabilize: None,
                        speed_ramp: Vec::new(),
                        loudnorm: true,
                    },
                });
            }
            if ui.button(tr(self.lang, "nodes.add_merge")).clicked() {
                self.node_add(NodeKind::Merge { transitions: Vec::new() });
            }
            if ui.button(tr(self.lang, "nodes.add_output")).clicked() {
                self.node_add(NodeKind::Output {
                    path: "ali-studio-nodes-out.mp4".into(),
                    vertical: false, width: None, height: None,
                });
            }
            if ui.button(tr(self.lang, "nodes.demo")).clicked() {
                self.node_graph = self.node_demo_graph();
                self.node_selected = Some("eq".into());
                self.node_sync_params();
                self.autosave();
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "nodes.zoom"));
            ui.add(egui::Slider::new(&mut self.node_zoom, 0.4..=1.6).show_value(false));
        });
        match &self.node_selected {
            Some(id) => ui.label(tr_fmt(self.lang, "nodes.selected", &[("id", id)])),
            None => ui.label(tr(self.lang, "nodes.none")),
        };
        ui.label(tr(self.lang, "nodes.params"));
        ui.add(egui::TextEdit::multiline(&mut self.node_params)
            .code_editor()
            .desired_rows(7)
            .desired_width(f32::INFINITY));
        if let Some(err) = &self.node_params_error {
            ui.label(RichText::new(err).small().color(pal().red));
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr(self.lang, "nodes.apply")).clicked() {
                match serde_json::from_str::<NodeKind>(&self.node_params) {
                    Ok(kind) => {
                        if let Some(id) = self.node_selected.clone() {
                            if let Some(node) = self.node_graph.nodes.iter_mut()
                                .find(|n| n.id == id)
                            {
                                node.kind = kind;
                            }
                            self.node_params_error = None;
                            self.autosave();
                            self.log.push(format!("nodes: params applied to {id}"));
                        }
                    }
                    Err(e) => {
                        self.node_params_error = Some(format!("[input] {e}"));
                    }
                }
            }
            if ui.button(tr(self.lang, "nodes.delete_node")).clicked() {
                if let Some(id) = self.node_selected.take() {
                    self.node_graph.nodes.retain(|n| n.id != id);
                    self.node_graph.wires.retain(|w| w.from != id && w.to != id);
                    self.node_sync_params();
                    self.autosave();
                }
            }
            if ui.button(tr(self.lang, "nodes.validate")).clicked() {
                let req = ali_studio::node_graph::NodeGraphRequest {
                    graph: self.node_graph.clone(),
                    execute_real: false,
                    ..Default::default()
                };
                match ali_studio::node_graph::run_node_graph(&req) {
                    Ok(r) => {
                        self.node_lines = r.nodes.iter()
                            .map(|n| format!("[{}] {} ({}) {}", n.status, n.id, n.kind, n.note))
                            .collect();
                        self.log.push(format!(
                            "nodes: validate ok, order [{}]", r.order.join(" -> ")));
                    }
                    Err(e) => {
                        self.node_lines = vec![format!("[{}] {e}", e.mcp_kind())];
                        self.log.push(format!("nodes: validate refused [{}] {e}", e.mcp_kind()));
                    }
                }
            }
            if ui.button(RichText::new(tr(self.lang, "nodes.run"))
                .strong().color(pal().accent)).clicked()
            {
                let req = ali_studio::node_graph::NodeGraphRequest {
                    graph: self.node_graph.clone(),
                    execute_real: true,
                    work_dir: format!("{}/nodes", self.work_dir),
                    ..Default::default()
                };
                self.emit(Command::RunNodeGraph { req });
            }
        });
        // Wire list with delete.
        let wires = self.node_graph.wires.clone();
        for (i, w) in wires.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{} -> {}", w.from, w.to))
                    .small().monospace().color(pal().muted));
                if ui.small_button(tr(self.lang, "nodes.delete_wire")).clicked() {
                    self.node_graph.wires.remove(i);
                    self.autosave();
                }
            });
        }
        ui.label(RichText::new(tr(self.lang, "nodes.help")).small().color(pal().muted));
        for line in &self.node_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }

    fn node_canvas(&mut self, ui: &mut egui::Ui) {
        let avail = ui.available_size();
        let (rect, resp) = ui.allocate_exact_size(avail, Sense::click_and_drag());
        let painter = ui.painter_at(rect).with_clip_rect(rect);
        painter.rect_filled(rect, CornerRadius::same(RADIUS_SM), pal().panel_2);
        let zoom = self.node_zoom;
        let pan = self.node_pan;
        let origin = rect.left_top() + pan;
        // Grid dots.
        let step = 24.0 * zoom;
        if step > 6.0 {
            let mut gx = rect.left() + (pan.x % step);
            while gx < rect.right() {
                let mut gy = rect.top() + (pan.y % step);
                while gy < rect.bottom() {
                    painter.circle_filled(egui::pos2(gx, gy), 1.2, pal().border);
                    gy += step;
                }
                gx += step;
            }
        }
        let node_size = Vec2::new(168.0 * zoom, 54.0 * zoom);
        let node_rect = |n: &ali_studio::node_graph::GraphNode| {
            egui::Rect::from_min_size(
                origin + Vec2::new(n.x * zoom, n.y * zoom), node_size)
        };
        let out_port = |n: &ali_studio::node_graph::GraphNode| {
            let r = node_rect(n);
            egui::pos2(r.right(), r.center().y)
        };
        let in_port = |n: &ali_studio::node_graph::GraphNode| {
            let r = node_rect(n);
            egui::pos2(r.left(), r.center().y)
        };
        // Wires (bezier approximated by polyline).
        for w in &self.node_graph.wires.clone() {
            if let (Some(a), Some(b)) = (
                self.node_graph.node(&w.from).cloned(),
                self.node_graph.node(&w.to).cloned(),
            ) {
                let p0 = out_port(&a);
                let p3 = in_port(&b);
                let bend = ((p3.x - p0.x).abs() * 0.5).max(40.0 * zoom);
                let p1 = p0 + Vec2::new(bend, 0.0);
                let p2 = p3 - Vec2::new(bend, 0.0);
                let selected = self.node_selected.as_deref() == Some(w.from.as_str())
                    || self.node_selected.as_deref() == Some(w.to.as_str());
                let col = if selected { pal().accent } else { pal().muted };
                let mut prev = p0;
                for i in 1..=24 {
                    let t = i as f32 / 24.0;
                    let mt = 1.0 - t;
                    let p = egui::pos2(
                        mt.powi(3) * p0.x + 3.0 * mt.powi(2) * t * p1.x
                            + 3.0 * mt * t.powi(2) * p2.x + t.powi(3) * p3.x,
                        mt.powi(3) * p0.y + 3.0 * mt.powi(2) * t * p1.y
                            + 3.0 * mt * t.powi(2) * p2.y + t.powi(3) * p3.y,
                    );
                    painter.line_segment([prev, p], Stroke::new(2.0_f32, col));
                    prev = p;
                }
                painter.circle_filled(p3, 3.5 * zoom, col);
            }
        }
        // Rubber-band wire.
        if let (Some(from), Some(pos)) = (&self.node_wire_from, resp.hover_pos()) {
            if let Some(a) = self.node_graph.node(from).cloned() {
                painter.line_segment([out_port(&a), pos],
                    Stroke::new(2.0_f32, pal().accent));
            }
        }
        // Nodes.
        for node in self.node_graph.nodes.clone() {
            let r = node_rect(&node);
            let selected = self.node_selected.as_deref() == Some(node.id.as_str());
            painter.rect_filled(r, CornerRadius::same(RADIUS_SM),
                if selected { pal().panel_3 } else { pal().panel });
            painter.rect_stroke(r, CornerRadius::same(RADIUS_SM),
                Stroke::new(if selected { 2.0_f32 } else { 1.0_f32 },
                    if selected { pal().accent } else { pal().border }),
                egui::StrokeKind::Middle);
            painter.text(r.left_top() + Vec2::new(10.0 * zoom, 6.0 * zoom),
                egui::Align2::LEFT_TOP,
                disp(self.lang, &node.title()),
                egui::FontId::proportional(14.0 * zoom), pal().text);
            painter.text(r.left_top() + Vec2::new(10.0 * zoom, 28.0 * zoom),
                egui::Align2::LEFT_TOP,
                node.kind.subtitle(),
                egui::FontId::monospace(11.0 * zoom), pal().muted);
            if let Some(status) = self.node_status.get(&node.id) {
                painter.text(r.right_top() - Vec2::new(8.0 * zoom, -6.0 * zoom),
                    egui::Align2::RIGHT_TOP, status,
                    egui::FontId::monospace(10.0 * zoom), pal().green);
            }
            if !matches!(node.kind, ali_studio::node_graph::NodeKind::Source { .. }) {
                painter.circle_filled(in_port(&node), 6.0 * zoom, pal().accent);
            }
            if !matches!(node.kind, ali_studio::node_graph::NodeKind::Output { .. }) {
                painter.circle_filled(out_port(&node), 6.0 * zoom, pal().green);
            }
        }
        // Pointer interactions.
        let pointer = resp.interact_pointer_pos();
        if resp.drag_started() {
            if let Some(pos) = pointer {
                let mut hit: Option<String> = None;
                for node in self.node_graph.nodes.iter().rev() {
                    if node_rect(node).contains(pos) {
                        hit = Some(node.id.clone());
                        break;
                    }
                }
                match hit {
                    Some(id) => {
                        self.node_selected = Some(id.clone());
                        self.node_sync_params();
                        let node = self.node_graph.node(&id).unwrap();
                        self.node_drag = Some((id, pos - (origin + Vec2::new(node.x * zoom, node.y * zoom))));
                    }
                    None => {
                        self.node_drag = None;
                    }
                }
            }
        }
        if resp.dragged() {
            if let Some(pos) = pointer {
                if let Some((id, grab)) = self.node_drag.clone() {
                    let target = pos - grab - origin;
                    if let Some(node) = self.node_graph.nodes.iter_mut().find(|n| n.id == id) {
                        node.x = target.x / zoom;
                        node.y = target.y / zoom;
                    }
                } else {
                    self.node_pan += resp.drag_delta();
                }
            }
        }
        if resp.drag_stopped() && self.node_drag.take().is_some() {
            self.autosave();
        }
        if resp.clicked() {
            if let Some(pos) = pointer {
                // Port clicks first.
                let mut acted = false;
                for node in self.node_graph.nodes.clone() {
                    if !matches!(node.kind, ali_studio::node_graph::NodeKind::Output { .. })
                        && pos.distance(out_port(&node)) <= 10.0 * zoom
                    {
                        self.node_wire_from = Some(node.id.clone());
                        self.node_selected = Some(node.id.clone());
                        self.node_sync_params();
                        acted = true;
                        break;
                    }
                    if !matches!(node.kind, ali_studio::node_graph::NodeKind::Source { .. })
                        && pos.distance(in_port(&node)) <= 10.0 * zoom
                    {
                        if let Some(from) = self.node_wire_from.take() {
                            if from == node.id {
                                self.log.push("[input] nodes: self-wire refused".into());
                            } else if self.node_graph.wires.iter()
                                .any(|w| w.from == from && w.to == node.id)
                            {
                                self.log.push("[input] nodes: duplicate wire refused".into());
                            } else {
                                self.node_graph.wires.push(
                                    ali_studio::node_graph::Wire {
                                        from: from.clone(), to: node.id.clone(),
                                    });
                                // Live arity check via core validate;
                                // keep the wire so the user sees the
                                // refusal, Validate names it.
                                if let Err(e) = self.node_graph.validate() {
                                    self.log.push(format!(
                                        "nodes: wire {from} -> {} added; graph now: [{}] {e}",
                                        node.id, e.mcp_kind()));
                                } else {
                                    self.log.push(format!("nodes: wire {from} -> {}", node.id));
                                }
                                self.autosave();
                            }
                        }
                        self.node_selected = Some(node.id.clone());
                        self.node_sync_params();
                        acted = true;
                        break;
                    }
                }
                if !acted {
                    let mut hit: Option<String> = None;
                    for node in self.node_graph.nodes.iter().rev() {
                        if node_rect(node).contains(pos) {
                            hit = Some(node.id.clone());
                            break;
                        }
                    }
                    self.node_selected = hit;
                    self.node_sync_params();
                }
            }
        }
    }


    fn script_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "script.title"));
        ui.label(RichText::new(tr(self.lang, "script.note")).small().color(pal().muted));
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr(self.lang, "script.example_rename")).clicked() {
                self.script_source = ali_studio::script::EXAMPLE_RENAME.to_string();
            }
            if ui.button(tr(self.lang, "script.example_timeline")).clicked() {
                self.script_source = ali_studio::script::EXAMPLE_TIMELINE.to_string();
            }
        });
        ui.add(egui::TextEdit::multiline(&mut self.script_source)
            .code_editor()
            .desired_rows(16)
            .desired_width(f32::INFINITY));
        ui.horizontal(|ui| {
            if ui.button(tr(self.lang, "script.dry_run")).clicked() {
                self.emit(Command::RunScript {
                    source: self.script_source.clone(),
                    project: self.current_ali_project(),
                    dry_run: true,
                });
            }
            if ui.button(RichText::new(tr(self.lang, "script.apply"))
                .strong().color(pal().accent)).clicked()
            {
                self.emit(Command::RunScript {
                    source: self.script_source.clone(),
                    project: self.current_ali_project(),
                    dry_run: false,
                });
            }
        });
        ui.label(RichText::new(tr(self.lang, "script.docs")).small().color(pal().muted));
        for line in &self.script_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }

    fn draw_panel(&mut self, ui: &mut egui::Ui) {
        use ali_studio::draw_anim::{DrawColor, DrawElement, DrawFrame};
        section_title(ui, tr(self.lang, "draw.title"));
        ui.label(RichText::new(tr(self.lang, "draw.note")).small().color(pal().muted));
        // Playback advance (preview only, repaint-driven).
        if self.draw_playing {
            if let Some(started) = self.draw_play_started {
                let elapsed_ms = started.elapsed().as_millis() as u64;
                let total = self.draw_project.total_duration_ms().max(1);
                let mut t = elapsed_ms % total;
                let mut idx = 0usize;
                for (i, f) in self.draw_project.frames.iter().enumerate() {
                    let d = self.draw_project.frame_duration_ms(f);
                    if t < d {
                        idx = i;
                        break;
                    }
                    t -= d;
                    idx = i;
                }
                self.draw_current = idx;
            }
            ui.ctx().request_repaint();
        }
        if self.draw_current >= self.draw_project.frames.len() {
            self.draw_current = self.draw_project.frames.len().saturating_sub(1);
        }
        // Toolbar.
        ui.horizontal_wrapped(|ui| {
            for tool in ["brush", "eraser", "line", "rect", "ellipse"] {
                let key = format!("draw.tool.{tool}");
                if ui.selectable_label(self.draw_tool == tool, tr(self.lang, &key)).clicked() {
                    self.draw_tool = tool.to_string();
                }
            }
            ui.color_edit_button_srgba(&mut self.draw_color);
            for (r, g, b) in [(0u8, 0u8, 0u8), (255, 255, 255), (224, 49, 49), (25, 113, 194), (47, 158, 68), (255, 212, 59)] {
                let c = Color32::from_rgb(r, g, b);
                if ui.button(RichText::new("  ").background_color(c)).clicked() {
                    self.draw_color = c;
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "draw.width"));
            ui.add(egui::Slider::new(&mut self.draw_width, 0.002..=0.06).show_value(false));
            ui.checkbox(&mut self.draw_filled, tr(self.lang, "draw.filled"));
            ui.checkbox(&mut self.draw_onion, tr(self.lang, "draw.onion"));
        });
        // Canvas.
        let avail = ui.available_width().max(120.0);
        let aspect = self.draw_project.height as f32 / self.draw_project.width.max(1) as f32;
        let size = Vec2::new(avail, (avail * aspect).min(430.0));
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let painter = ui.painter_at(rect).with_clip_rect(rect);
        let bg = self.draw_project.background;
        painter.rect_filled(rect, CornerRadius::same(RADIUS_SM),
            Color32::from_rgba_unmultiplied(bg.r, bg.g, bg.b, bg.a));
        let to_screen = |p: [f32; 2]| egui::pos2(
            rect.left() + p[0] * rect.width(),
            rect.top() + p[1] * rect.height(),
        );
        let paint_element = |painter: &egui::Painter, e: &DrawElement, alpha: u8, tint: Option<Color32>| {
            let col = |c: DrawColor| {
                let base = tint.unwrap_or_else(|| Color32::from_rgba_unmultiplied(c.r, c.g, c.b, c.a));
                Color32::from_rgba_unmultiplied(base.r(), base.g(), base.b(),
                    ((c.a as u32 * alpha as u32) / 255) as u8)
            };
            let stroke_w = (e.width * rect.width()).max(1.0);
            match e.kind.as_str() {
                "stroke" | "eraser" | "line" => {
                    let pts: Vec<egui::Pos2> = e.points.iter().map(|p| to_screen(*p)).collect();
                    if pts.len() == 1 {
                        painter.circle_filled(pts[0], stroke_w / 2.0, col(e.color));
                    } else if pts.len() > 1 {
                        painter.add(egui::Shape::line(pts, Stroke::new(stroke_w, col(e.color))));
                    }
                }
                "rect" => {
                    let r = egui::Rect::from_min_max(
                        to_screen([e.x, e.y]), to_screen([e.x + e.w, e.y + e.h]));
                    if let Some(f) = e.fill {
                        painter.rect_filled(r, CornerRadius::ZERO, col(f));
                    }
                    if e.width > 0.0 {
                        painter.rect_stroke(r, CornerRadius::ZERO,
                            Stroke::new(stroke_w, col(e.color)), egui::StrokeKind::Middle);
                    }
                }
                "ellipse" => {
                    let centre = to_screen([e.x + e.w / 2.0, e.y + e.h / 2.0]);
                    let radius = Vec2::new(e.w / 2.0 * rect.width(), e.h / 2.0 * rect.height());
                    if let Some(f) = e.fill {
                        painter.add(egui::Shape::ellipse_filled(centre, radius, col(f)));
                    }
                    if e.width > 0.0 {
                        painter.add(egui::Shape::ellipse_stroke(centre, radius,
                            Stroke::new(stroke_w, col(e.color))));
                    }
                }
                "polygon" => {
                    let pts: Vec<egui::Pos2> = e.points.iter().map(|p| to_screen(*p)).collect();
                    painter.add(egui::epaint::PathShape {
                        points: pts,
                        closed: true,
                        fill: e.fill.map(|f| col(f)).unwrap_or(Color32::TRANSPARENT),
                        stroke: egui::epaint::PathStroke::new(stroke_w, col(e.color)),
                    });
                }
                _ => {}
            }
        };
        if self.draw_onion && !self.draw_playing {
            if self.draw_current > 0 {
                let prev = self.draw_project.frames[self.draw_current - 1].clone();
                for e in &prev.elements {
                    paint_element(&painter, e, 90, Some(Color32::from_rgb(230, 64, 51)));
                }
            }
            if self.draw_current + 1 < self.draw_project.frames.len() {
                let next = self.draw_project.frames[self.draw_current + 1].clone();
                for e in &next.elements {
                    paint_element(&painter, e, 90, Some(Color32::from_rgb(51, 191, 77)));
                }
            }
        }
        if let Some(frame) = self.draw_project.frames.get(self.draw_current).cloned() {
            for e in &frame.elements {
                // Eraser preview paints background (export erases alpha).
                if e.kind == "eraser" {
                    let mut ghost = e.clone();
                    ghost.color = bg;
                    paint_element(&painter, &ghost, 255, None);
                } else {
                    paint_element(&painter, e, 255, None);
                }
            }
        }
        if let Some(e) = self.draw_stroke.clone() {
            if e.kind == "eraser" {
                let mut ghost = e.clone();
                ghost.color = bg;
                paint_element(&painter, &ghost, 255, None);
            } else {
                paint_element(&painter, &e, 255, None);
            }
        }
        painter.rect_stroke(rect, CornerRadius::same(RADIUS_SM),
            Stroke::new(1.0_f32, pal().border), egui::StrokeKind::Middle);
        // Pointer drawing.
        let to_norm = |pos: egui::Pos2| [
            ((pos.x - rect.left()) / rect.width()).clamp(-0.5, 1.5),
            ((pos.y - rect.top()) / rect.height()).clamp(-0.5, 1.5),
        ];
        if resp.drag_started() || (resp.clicked() && self.draw_stroke.is_none()) {
            if let Some(pos) = resp.interact_pointer_pos() {
                self.draw_snapshot();
                let p = to_norm(pos);
                let color = DrawColor::new(
                    self.draw_color.r(), self.draw_color.g(),
                    self.draw_color.b(), self.draw_color.a());
                self.draw_stroke = Some(match self.draw_tool.as_str() {
                    "rect" | "ellipse" => DrawElement {
                        kind: self.draw_tool.clone(),
                        points: vec![p],
                        x: p[0], y: p[1], w: 0.0, h: 0.0,
                        color,
                        fill: if self.draw_filled { Some(color) } else { None },
                        width: self.draw_width,
                    },
                    "line" => DrawElement {
                        kind: "line".into(),
                        points: vec![p, p],
                        x: 0.0, y: 0.0, w: 0.0, h: 0.0,
                        color, fill: None, width: self.draw_width,
                    },
                    tool => DrawElement {
                        kind: if tool == "eraser" { "eraser".into() } else { "stroke".into() },
                        points: vec![p],
                        x: 0.0, y: 0.0, w: 0.0, h: 0.0,
                        color, fill: None, width: self.draw_width,
                    },
                });
            }
        }
        if resp.dragged() {
            if let (Some(pos), Some(e)) = (resp.interact_pointer_pos(), &mut self.draw_stroke) {
                let p = to_norm(pos);
                match e.kind.as_str() {
                    "stroke" | "eraser" => {
                        let last = *e.points.last().unwrap_or(&p);
                        if (p[0] - last[0]).abs() + (p[1] - last[1]).abs() > 0.002 {
                            e.points.push(p);
                        }
                    }
                    "line" => {
                        if e.points.len() == 2 {
                            e.points[1] = p;
                        }
                    }
                    "rect" | "ellipse" => {
                        let a = e.points[0];
                        e.x = a[0].min(p[0]);
                        e.y = a[1].min(p[1]);
                        e.w = (p[0] - a[0]).abs().max(0.001);
                        e.h = (p[1] - a[1]).abs().max(0.001);
                    }
                    _ => {}
                }
            }
        }
        if resp.drag_stopped() || (resp.clicked() && self.draw_stroke.is_some()) {
            if let Some(mut e) = self.draw_stroke.take() {
                if (e.kind == "rect" || e.kind == "ellipse") && (e.w < 0.002 || e.h < 0.002) {
                    e.w = e.w.max(0.05);
                    e.h = e.h.max(0.05);
                }
                if let Some(frame) = self.draw_project.frames.get_mut(self.draw_current) {
                    frame.elements.push(e);
                }
            }
        }
        // Frame strip + frame ops.
        ui.label(tr_fmt(self.lang, "draw.frame", &[
            ("n", &(self.draw_current + 1).to_string()),
            ("total", &self.draw_project.frames.len().to_string()),
        ]));
        ui.horizontal_wrapped(|ui| {
            for i in 0..self.draw_project.frames.len() {
                let hold = self.draw_project.frames[i].hold_ms;
                let label = if hold > 0 { format!("{}·{}", i + 1, hold) } else { format!("{}", i + 1) };
                if ui.selectable_label(self.draw_current == i, label).clicked() {
                    self.draw_current = i;
                    self.draw_playing = false;
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr(self.lang, "draw.add_frame")).clicked() {
                self.draw_snapshot();
                self.draw_project.frames.insert(self.draw_current + 1, DrawFrame::default());
                self.draw_current += 1;
            }
            if ui.button(tr(self.lang, "draw.duplicate_frame")).clicked() {
                self.draw_snapshot();
                let f = self.draw_project.frames[self.draw_current].clone();
                self.draw_project.frames.insert(self.draw_current + 1, f);
                self.draw_current += 1;
            }
            if ui.button(tr(self.lang, "draw.delete_frame")).clicked()
                && self.draw_project.frames.len() > 1
            {
                self.draw_snapshot();
                self.draw_project.frames.remove(self.draw_current);
                self.draw_current = self.draw_current.min(self.draw_project.frames.len() - 1);
            }
            if ui.button(if self.draw_playing {
                tr(self.lang, "draw.stop")
            } else {
                tr(self.lang, "draw.play")
            }).clicked() {
                self.draw_playing = !self.draw_playing;
                self.draw_play_started = if self.draw_playing {
                    Some(std::time::Instant::now())
                } else {
                    None
                };
            }
            if ui.button(tr(self.lang, "draw.undo")).clicked() {
                if let Some(prev) = self.draw_undo.pop() {
                    self.draw_redo.push(self.draw_project.clone());
                    self.draw_project = prev;
                }
            }
            if ui.button(tr(self.lang, "draw.redo")).clicked() {
                if let Some(next) = self.draw_redo.pop() {
                    self.draw_undo.push(self.draw_project.clone());
                    self.draw_project = next;
                }
            }
            if ui.button(tr(self.lang, "draw.clear")).clicked() {
                self.draw_snapshot();
                if let Some(f) = self.draw_project.frames.get_mut(self.draw_current) {
                    f.elements.clear();
                }
            }
            if ui.button(tr(self.lang, "draw.demo")).clicked() {
                self.draw_snapshot();
                self.draw_project = ali_studio::draw_anim::demo_project();
                self.draw_current = 0;
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "draw.hold"));
            if let Some(f) = self.draw_project.frames.get_mut(self.draw_current) {
                ui.add(egui::DragValue::new(&mut f.hold_ms).range(0..=5000));
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "draw.canvas"));
            ui.add(egui::DragValue::new(&mut self.draw_project.width).range(16..=3840));
            ui.add(egui::DragValue::new(&mut self.draw_project.height).range(16..=3840));
            ui.add(egui::DragValue::new(&mut self.draw_project.fps).range(1..=60));
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "draw.output"));
            ui.text_edit_singleline(&mut self.draw_output);
        });
        ui.horizontal(|ui| {
            ui.label(tr(self.lang, "draw.audio"));
            ui.text_edit_singleline(&mut self.draw_audio);
        });
        ui.horizontal_wrapped(|ui| {
            let mk_req = |app: &Self, action: &str, output: String| ali_studio::draw_anim::DrawRequest {
                action: action.into(),
                project: Some(app.draw_project.clone()),
                output,
                frames_dir: format!("{}/draw-frames", app.work_dir),
                frame: app.draw_current,
                onion: app.draw_onion,
                audio_path: if app.draw_audio.trim().is_empty() {
                    None
                } else {
                    Some(app.draw_audio.clone())
                },
                shape: app.draw_shape.clone(),
                shape_spec: Some(serde_json::json!({
                    "review_score": 9,
                    "preset": "camera-field",
                    "fps": app.draw_project.fps,
                    "camera_field": [app.draw_project.width, app.draw_project.height],
                })),
                keep_frames: true,
                ..Default::default()
            };
            if ui.button(RichText::new(tr(self.lang, "draw.export")).strong().color(pal().accent)).clicked() {
                let req = mk_req(self, "render", self.draw_output.clone());
                self.emit(Command::DrawAnim { req });
            }
            if ui.button(tr(self.lang, "draw.frames")).clicked() {
                let dir = format!("{}/draw-frames", self.work_dir);
                let req = mk_req(self, "frames", dir);
                self.emit(Command::DrawAnim { req });
            }
            if ui.button(tr(self.lang, "draw.frame_png")).clicked() {
                let out = format!("{}/draw-frame-{}.png", self.work_dir, self.draw_current + 1);
                let req = mk_req(self, "frame-png", out);
                self.emit(Command::DrawAnim { req });
            }
            ui.label(tr(self.lang, "draw.shape"));
            egui::ComboBox::from_id_salt("draw-shape")
                .selected_text(self.draw_shape.clone())
                .show_ui(ui, |ui| {
                    for name in ali_studio::draw_anim::ANIMATION_SHAPES {
                        ui.selectable_value(&mut self.draw_shape, name.to_string(), *name);
                    }
                });
            if ui.button(tr(self.lang, "draw.shape_render")).clicked() {
                let req = mk_req(self, "shape-render", self.draw_output.clone());
                self.emit(Command::DrawAnim { req });
            }
        });
        ui.label(RichText::new(tr(self.lang, "draw.preview_note")).small().color(pal().muted));
        for line in &self.draw_lines {
            ui.label(RichText::new(line).small().monospace().color(pal().muted));
        }
    }


    /// Consolidation: switch inspector tab, record recent
    /// (persisted slugs in settings), run tab side-effects
    /// that the old tab strip did inline.
    fn goto_tab(&mut self, id: u8) {
        if self.right_tab != id {
            self.right_tab = id;
            if let Some(tab) = crate::nav::tab_by_id(id) {
                let _ = self.settings.touch_recent_tab(tab.slug);
                self.save_settings_logged(false);
            }
        }
        match id {
            2 => self.refresh_batch_jobs(),
            5 if self.doctor_lines.is_empty() => self.refresh_doctor(),
            7 if !self.plugins_loaded => self.refresh_plugins(),
            _ => {}
        }
    }

    fn tab_label(&self, tab: &crate::nav::TabDef) -> String {
        if tab.slug == "shapes" {
            tr_fmt(self.lang, tab.i18n_key, &[("count",
                &ali_studio::rust_form::catalog::SHAPE_CATALOG.len().to_string())])
        } else {
            tr(self.lang, tab.i18n_key)
        }
    }

    fn nav_chip(&mut self, ui: &mut egui::Ui, tab: &crate::nav::TabDef) {
        let fav = self.settings.is_favourite_tab(tab.slug);
        let label = if fav {
            format!("★ {}", self.tab_label(tab))
        } else {
            self.tab_label(tab)
        };
        if ui.selectable_label(self.right_tab == tab.id, label).clicked() {
            self.goto_tab(tab.id);
        }
    }

    /// Consolidation category navigation replacing the flat
    /// 49-tab strip: Home, search, favourites, recent, then
    /// Edit/Color/Audio/Shapes/Social/Tools/Settings groups.
    /// Search results replace the groups while a query is typed.
    fn nav_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if let Some(home) = crate::nav::tab_by_id(crate::nav::HOME_TAB) {
                self.nav_chip(ui, home);
            }
            if ui.button(tr(self.lang, "nav.palette_title")).clicked() {
                self.palette_open = true;
                self.palette_index = 0;
            }
            if let Some(cur) = crate::nav::tab_by_id(self.right_tab) {
                let fav = self.settings.is_favourite_tab(cur.slug);
                let key = if fav { "nav.favourite_remove" } else { "nav.favourite_add" };
                if ui.button(if fav { "★" } else { "☆" })
                    .on_hover_text(tr(self.lang, key)).clicked()
                {
                    match self.settings.toggle_favourite_tab(cur.slug) {
                        Ok(_) => self.save_settings_logged(false),
                        Err(e) => self.log.push(format!("[input] favourite refused: {e}")),
                    }
                }
            }
        });
        ui.add(egui::TextEdit::singleline(&mut self.nav_query)
            .desired_width(f32::INFINITY)
            .hint_text(tr(self.lang, "nav.search_hint")));
        egui::ScrollArea::vertical().id_salt("nav-scroll")
            .max_height(330.0).show(ui, |ui| {
        let query = self.nav_query.trim().to_string();
        if !query.is_empty() {
            let results = crate::nav::search(&query, |tab| {
                (crate::i18n::raw("en", tab.i18n_key).unwrap_or(tab.slug).to_string(),
                 crate::i18n::raw("fa", tab.i18n_key).unwrap_or("").to_string())
            });
            if results.is_empty() {
                ui.label(RichText::new(tr(self.lang, "nav.no_results"))
                    .small().color(pal().muted));
            }
            ui.horizontal_wrapped(|ui| {
                for tab in results {
                    self.nav_chip(ui, tab);
                }
            });
            return;
        }
        let favourites: Vec<&crate::nav::TabDef> = self.settings.favourite_tabs.iter()
            .filter_map(|slug| crate::nav::tab_by_slug(slug)).collect();
        if !favourites.is_empty() {
            ui.label(RichText::new(tr(self.lang, "nav.favourites"))
                .small().strong().color(pal().accent));
            ui.horizontal_wrapped(|ui| {
                for tab in favourites {
                    self.nav_chip(ui, tab);
                }
            });
        }
        let recent: Vec<&crate::nav::TabDef> = self.settings.recent_tabs.iter()
            .filter_map(|slug| crate::nav::tab_by_slug(slug))
            .filter(|t| t.id != self.right_tab)
            .take(6).collect();
        if !recent.is_empty() {
            ui.label(RichText::new(tr(self.lang, "nav.recent"))
                .small().strong().color(pal().accent));
            ui.horizontal_wrapped(|ui| {
                for tab in recent {
                    self.nav_chip(ui, tab);
                }
            });
        }
        for cat in crate::nav::Category::ALL {
            ui.label(RichText::new(tr(self.lang, cat.i18n_key()))
                .small().strong().color(pal().accent));
            ui.horizontal_wrapped(|ui| {
                for tab in crate::nav::tabs_in(cat) {
                    if tab.id != crate::nav::HOME_TAB {
                        self.nav_chip(ui, tab);
                    }
                }
            });
        }
            });
    }

    /// Consolidation Home dashboard (tab 49): recent projects,
    /// templates, quick pipeline, doctor status, favourites.
    fn home_panel(&mut self, ui: &mut egui::Ui) {
        section_title(ui, tr(self.lang, "home.title"));
        egui::ScrollArea::vertical().id_salt("home").max_height(660.0).show(ui, |ui| {
            let catalog = ali_studio::rust_form::catalog::SHAPE_CATALOG;
            ui.label(RichText::new(tr_fmt(self.lang, "home.counts", &[
                ("shapes", &catalog.len().to_string()),
                ("real", &catalog.iter().filter(|s| s.real_capable).count().to_string()),
                ("tools", &ali_studio::mcp::TOOL_NAMES.len().to_string()),
                ("tabs", &crate::nav::TABS.len().to_string()),
            ])).small().color(pal().muted));
            ui.separator();
            ui.label(RichText::new(tr(self.lang, "home.recent_projects"))
                .strong().color(pal().accent));
            if self.settings.recent_projects.is_empty() {
                ui.label(RichText::new(tr(self.lang, "home.no_recent"))
                    .small().color(pal().muted));
            }
            let recents = self.settings.recent_projects.clone();
            for path in &recents {
                let exists = std::path::Path::new(path).is_file();
                ui.horizontal(|ui| {
                    if ui.add_enabled(exists, egui::Button::new(tr(self.lang, "common.open"))).clicked() {
                        self.open_project_from(path);
                    }
                    ui.label(RichText::new(path).small().monospace()
                        .color(if exists { pal().muted } else { pal().red }));
                    if !exists {
                        chip(ui, tr(self.lang, "home.missing"), pal().red);
                    }
                });
            }
            ui.separator();
            ui.label(RichText::new(tr(self.lang, "home.templates"))
                .strong().color(pal().accent));
            let dir = if self.template_dir.trim().is_empty() {
                None
            } else {
                Some(std::path::Path::new(&self.template_dir))
            };
            for info in ali_studio::templates::list_templates(dir).into_iter().take(8) {
                let label = format!("{} — {} [{}]", info.name, info.frame, info.preset);
                if ui.selectable_label(false, disp(self.lang, &label)).clicked() {
                    self.selected_template = if info.origin == "builtin" {
                        info.id.clone()
                    } else {
                        info.origin.clone()
                    };
                    self.goto_tab(4);
                }
            }
            ui.separator();
            ui.label(RichText::new(tr(self.lang, "home.quick_pipeline"))
                .strong().color(pal().accent));
            ui.label(RichText::new(tr(self.lang, "home.quick_note"))
                .small().color(pal().muted));
            ui.horizontal_wrapped(|ui| {
                if ui.button(RichText::new(tr(self.lang, "topbar.run_pipeline"))
                    .strong().color(pal().accent)).clicked()
                {
                    let (src, _label) = self.effective_source();
                    self.emit(Command::RunPipeline {
                        source: src,
                        srt: Some(self.srt_path.clone()),
                        preset: self.export_preset.clone(),
                        output: self.output_path.clone(),
                        work_dir: self.work_dir.clone(),
                    });
                    self.goto_tab(0);
                }
                if ui.button(tr(self.lang, "tab.pipeline")).clicked() {
                    self.goto_tab(0);
                }
                if ui.button(tr(self.lang, "tab.shapes")).clicked() {
                    self.goto_tab(1);
                }
            });
            ui.separator();
            ui.label(RichText::new(tr(self.lang, "home.doctor"))
                .strong().color(pal().accent));
            if self.doctor_lines.is_empty() {
                self.refresh_doctor();
            }
            let (mut ok, mut warn, mut fail) = (0usize, 0usize, 0usize);
            for line in &self.doctor_lines {
                if line.contains("[OK]") { ok += 1; }
                else if line.contains("[WARN]") { warn += 1; }
                else if line.contains("[FAIL]") { fail += 1; }
            }
            ui.horizontal_wrapped(|ui| {
                chip(ui, format!("[OK] {ok}"), pal().green);
                chip(ui, format!("[WARN] {warn}"), pal().accent);
                chip(ui, format!("[FAIL] {fail}"),
                    if fail > 0 { pal().red } else { pal().muted });
                if ui.button(tr(self.lang, "home.doctor_run")).clicked() {
                    self.refresh_doctor();
                }
                if ui.button(tr(self.lang, "home.doctor_open")).clicked() {
                    self.goto_tab(5);
                }
            });
            let favourites: Vec<&crate::nav::TabDef> = self.settings.favourite_tabs.iter()
                .filter_map(|slug| crate::nav::tab_by_slug(slug)).collect();
            if !favourites.is_empty() {
                ui.separator();
                ui.label(RichText::new(tr(self.lang, "home.favourites"))
                    .strong().color(pal().accent));
                ui.horizontal_wrapped(|ui| {
                    for tab in favourites {
                        self.nav_chip(ui, tab);
                    }
                });
            }
            let recent: Vec<&crate::nav::TabDef> = self.settings.recent_tabs.iter()
                .filter_map(|slug| crate::nav::tab_by_slug(slug)).take(8).collect();
            if !recent.is_empty() {
                ui.label(RichText::new(tr(self.lang, "home.recent_tools"))
                    .strong().color(pal().accent));
                ui.horizontal_wrapped(|ui| {
                    for tab in recent {
                        self.nav_chip(ui, tab);
                    }
                });
            }
        });
    }

    /// Ctrl+K command palette: actions + every tab, filtered
    /// by the same nav search. Enter/click runs, Esc closes.
    fn command_palette(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.key_pressed(egui::Key::K)
            && (i.modifiers.ctrl || i.modifiers.command))
        {
            self.palette_open = !self.palette_open;
            self.palette_index = 0;
        }
        if !self.palette_open {
            return;
        }
        // (label, action id) — action ids: tab:<id> or verb.
        let mut entries: Vec<(String, String)> = Vec::new();
        for (key, verb) in [
            ("nav.action.open_project", "open"),
            ("nav.action.save_project", "save"),
            ("nav.action.run_pipeline", "pipeline"),
            ("nav.action.export", "export"),
            ("nav.action.undo", "undo"),
            ("nav.action.redo", "redo"),
        ] {
            entries.push((tr(self.lang, key), verb.to_string()));
        }
        for tab in crate::nav::TABS {
            entries.push((format!("{} · {}",
                tr(self.lang, tab.category.i18n_key()), self.tab_label(tab)),
                format!("tab:{}", tab.id)));
        }
        let q = crate::nav::normalize(self.palette_query.trim());
        let filtered: Vec<(String, String)> = if q.is_empty() {
            entries
        } else {
            let tab_hits: std::collections::HashSet<u8> =
                crate::nav::search(self.palette_query.trim(), |tab| {
                    (crate::i18n::raw("en", tab.i18n_key).unwrap_or(tab.slug).to_string(),
                     crate::i18n::raw("fa", tab.i18n_key).unwrap_or("").to_string())
                }).iter().map(|t| t.id).collect();
            entries.into_iter().filter(|(label, action)| {
                crate::nav::normalize(label).contains(&q)
                    || action.strip_prefix("tab:")
                        .and_then(|id| id.parse::<u8>().ok())
                        .is_some_and(|id| tab_hits.contains(&id))
            }).collect()
        };
        if self.palette_index >= filtered.len() {
            self.palette_index = filtered.len().saturating_sub(1);
        }
        let mut run: Option<String> = None;
        let mut close = false;
        egui::Window::new(tr(self.lang, "nav.palette_title"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_TOP, egui::Vec2::new(0.0, 80.0))
            .show(ctx, |ui| {
                let edit = ui.add(egui::TextEdit::singleline(&mut self.palette_query)
                    .desired_width(420.0)
                    .hint_text(tr(self.lang, "nav.palette_hint")));
                edit.request_focus();
                if edit.changed() {
                    self.palette_index = 0;
                }
                egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                    if filtered.is_empty() {
                        ui.label(RichText::new(tr(self.lang, "nav.no_results"))
                            .small().color(pal().muted));
                    }
                    for (i, (label, action)) in filtered.iter().enumerate() {
                        if ui.selectable_label(i == self.palette_index, label).clicked() {
                            run = Some(action.clone());
                        }
                    }
                });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
            self.palette_index = (self.palette_index + 1).min(filtered.len().saturating_sub(1));
        }
        if ctx.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
            self.palette_index = self.palette_index.saturating_sub(1);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Enter)) {
            if let Some((_, action)) = filtered.get(self.palette_index) {
                run = Some(action.clone());
            }
        }
        if close {
            self.palette_open = false;
        }
        if let Some(action) = run {
            self.palette_open = false;
            self.palette_query.clear();
            self.palette_index = 0;
            if let Some(id) = action.strip_prefix("tab:")
                .and_then(|id| id.parse::<u8>().ok())
            {
                self.goto_tab(id);
            } else {
                match action.as_str() {
                    "open" => self.open_project_dialog(),
                    "save" => {
                        if self.project_path.trim().is_empty() {
                            self.save_project_dialog();
                        } else {
                            let path = self.project_path.clone();
                            self.save_project_to(&path);
                        }
                    }
                    "pipeline" => {
                        let (src, _label) = self.effective_source();
                        self.emit(Command::RunPipeline {
                            source: src,
                            srt: Some(self.srt_path.clone()),
                            preset: self.export_preset.clone(),
                            output: self.output_path.clone(),
                            work_dir: self.work_dir.clone(),
                        });
                        self.goto_tab(0);
                    }
                    "export" => {
                        let (src, _label) = self.effective_source();
                        self.emit(Command::Export {
                            source: src,
                            preset: self.export_preset.clone(),
                            output: self.output_path.clone(),
                        });
                    }
                    "undo" => self.do_undo(),
                    "redo" => self.do_redo(),
                    _ => {}
                }
            }
        }
    }

    fn inspector_panel(&mut self, ui: &mut egui::Ui) {
                panel_frame().show(ui, |ui| {
                    self.nav_panel(ui);
                    ui.separator();
                    if self.right_tab == crate::nav::HOME_TAB {
                        self.home_panel(ui);
                    } else if self.right_tab == 1 {
                        self.shape_browser(ui);
                    } else if self.right_tab == 2 {
                        self.queue_panel(ui);
                    } else if self.right_tab == 3 {
                        self.color_audio_panel(ui);
                    } else if self.right_tab == 4 {
                        self.templates_panel(ui);
                    } else if self.right_tab == 5 {
                        self.doctor_panel(ui);
                    } else if self.right_tab == 6 {
                        self.settings_panel(ui);
                    } else if self.right_tab == 7 {
                        self.plugins_panel(ui);
                    } else if self.right_tab == 8 {
                        self.review_panel(ui);
                    } else if self.right_tab == 9 {
                        self.mixer_panel(ui);
                    } else if self.right_tab == 10 {
                        self.keyframe_panel(ui);
                    } else if self.right_tab == 11 {
                        self.jobs_panel(ui);
                    } else if self.right_tab == 12 {
                        self.interchange_panel(ui);
                    } else if self.right_tab == 13 {
                        self.record_panel(ui);
                    } else if self.right_tab == 14 {
                        self.smart_panel(ui);
                    } else if self.right_tab == 15 {
                        self.three_d_panel(ui);
                    } else if self.right_tab == 16 {
                        self.vfx_panel(ui);
                    } else if self.right_tab == 17 {
                        self.audio_panel(ui);
                    } else if self.right_tab == 18 {
                        self.photo_panel(ui);
                    } else if self.right_tab == 19 {
                        self.social_panel(ui);
                    } else if self.right_tab == 20 {
                        self.qc_panel(ui);
                    } else if self.right_tab == 21 {
                        self.archive_panel(ui);
                    } else if self.right_tab == 22 {
                        self.draw_panel(ui);
                    } else if self.right_tab == 23 {
                        self.nodes_panel(ui);
                    } else if self.right_tab == 24 {
                        self.script_panel(ui);
                    } else if self.right_tab == 25 {
                        self.grade_panel(ui);
                    } else if self.right_tab == 26 {
                        self.restore_panel(ui);
                    } else if self.right_tab == 27 {
                        self.video360_panel(ui);
                    } else if self.right_tab == 28 {
                        self.tracker_panel(ui);
                    } else if self.right_tab == 29 {
                        self.remove_panel(ui);
                    } else if self.right_tab == 30 {
                        self.greenscreen_panel(ui);
                    } else if self.right_tab == 31 {
                        self.hdr_panel(ui);
                    } else if self.right_tab == 32 {
                        self.retime_panel(ui);
                    } else if self.right_tab == 33 {
                        self.scale_panel(ui);
                    } else if self.right_tab == 34 {
                        self.podcast_panel(ui);
                    } else if self.right_tab == 35 {
                        self.tutorial_panel(ui);
                    } else if self.right_tab == 36 {
                        self.dataviz_panel(ui);
                    } else if self.right_tab == 37 {
                        self.map_route_panel(ui);
                    } else if self.right_tab == 38 {
                        self.lyric_video_panel(ui);
                    } else if self.right_tab == 39 {
                        self.sports_panel(ui);
                    } else if self.right_tab == 40 {
                        self.whiteboard_panel(ui);
                    } else if self.right_tab == 41 {
                        self.meme_panel(ui);
                    } else if self.right_tab == 42 {
                        self.tour_panel(ui);
                    } else if self.right_tab == 43 {
                        self.event_panel(ui);
                    } else if self.right_tab == 44 {
                        self.news_panel(ui);
                    } else if self.right_tab == 45 {
                        self.education_panel(ui);
                    } else if self.right_tab == 46 {
                        self.gaming_panel(ui);
                    } else if self.right_tab == 47 {
                        self.cooking_panel(ui);
                    } else if self.right_tab == 48 {
                        self.fitness_panel(ui);
                    } else if self.right_tab == 50 {
                        self.subtitle_panel(ui);
                    } else if self.right_tab == 51 {
                        self.color_match_panel(ui);
                    } else if self.right_tab == 52 {
                        self.export_farm_panel(ui);
                    } else if self.right_tab == 53 {
                        self.privacy_panel(ui);
                    } else if self.right_tab == 54 {
                        self.visualizer_panel(ui);
                    } else if self.right_tab == 55 {
                        self.intro_outro_panel(ui);
                    } else if self.right_tab == 56 {
                        self.stopmotion_panel(ui);
                    } else if self.right_tab == 57 {
                        self.timelapse_panel(ui);
                    } else if self.right_tab == 58 {
                        self.docscan_panel(ui);
                    } else if self.right_tab == 59 {
                        self.music_video_panel(ui);
                    } else if self.right_tab == 60 {
                        self.interview_panel(ui);
                    } else if self.right_tab == 61 {
                        self.travel_vlog_panel(ui);
                    } else if self.right_tab == 62 {
                        self.anim_studio_panel(ui);
                    } else if self.right_tab == 63 {
                        self.comic_panel(ui);
                    } else if self.right_tab == 64 {
                        self.audiobook_panel(ui);
                    } else if self.right_tab == 65 {
                        self.live_stream_panel(ui);
                    } else if self.right_tab == 66 {
                        self.repair_panel(ui);
                    } else if self.right_tab == 67 {
                        self.library_panel(ui);
                    } else if self.right_tab == 68 {
                        self.presentation_panel(ui);
                    } else if self.right_tab == 69 {
                        self.kids_story_panel(ui);
                    } else if self.right_tab == 70 {
                        self.ad_product_panel(ui);
                    } else if self.right_tab == 71 {
                        self.documentary_panel(ui);
                    } else if self.right_tab == 72 {
                        self.music_practice_panel(ui);
                    } else if self.right_tab == 73 {
                        self.language_panel(ui);
                    } else if self.right_tab == 74 {
                        self.shop_live_panel(ui);
                    } else if self.right_tab == 75 {
                        self.sermon_panel(ui);
                    } else if self.right_tab == 76 {
                        self.security_cam_panel(ui);
                    } else if self.right_tab == 77 {
                        self.karaoke_party_panel(ui);
                    } else if self.right_tab == 78 {
                        self.weather_cards_panel(ui);
                    } else if self.right_tab == 79 {
                        self.family_archive_panel(ui);
                    } else if self.right_tab == 80 {
                        self.code_tutorial_panel(ui);
                    } else if self.right_tab == 81 {
                        self.finance_panel(ui);
                    } else if self.right_tab == 82 {
                        self.health_panel(ui);
                    } else if self.right_tab == 83 {
                        self.virtual_bg_panel(ui);
                    } else if self.right_tab == 84 {
                        self.product_spin_panel(ui);
                    } else if self.right_tab == 85 {
                        self.event_promo_panel(ui);
                    } else {
                    section_title(ui, tr(self.lang, "inspector.title"));
                    for (i, s) in self.stages.iter().enumerate() {
                        let col = match s.state {
                            StageState::Done => pal().green,
                            StageState::Running => pal().accent,
                            StageState::Queued => pal().muted,
                            StageState::Refused => pal().red,
                        };
                        let selected = self.selected_stage == Some(i);
                        let resp = egui::Frame::new()
                            .fill(if selected { pal().panel_3 } else { pal().panel_2 })
                            .stroke(Stroke::new(1.0_f32, if selected { col } else { pal().border }))
                            .corner_radius(CornerRadius::same(RADIUS_SM))
                            .inner_margin(egui::Margin::same(8))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    chip(ui, state_text(s.state), col);
                                    ui.label(RichText::new(disp(self.lang, if self.lang == "en" { s.label_en } else { s.label_fa })).strong());
                                });
                                ui.label(
                                    RichText::new(disp(self.lang, &s.decision)).small().color(pal().muted),
                                );
                                if s.state == StageState::Running {
                                    ui.add(
                                        egui::ProgressBar::new(s.progress)
                                            .fill(pal().accent)
                                            .desired_height(6.0),
                                    );
                                }
                            })
                            .response
                            .interact(Sense::click());
                        if resp.clicked() {
                            self.selected_stage = Some(i);
                        }
                        ui.add_space(4.0);
                    }
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui.button(tr(self.lang, "stage.caption")).clicked() {
                            self.emit(Command::Caption {
                                source: self.source_path.clone(),
                                srt: self.srt_path.clone(),
                                output: "ali-studio-captioned.mp4".into(),
                            });
                        }
                        if ui.button(tr(self.lang, "inspector.loudness_button")).clicked() {
                            self.emit(Command::Loudness {
                                source: self.source_path.clone(),
                                output: "ali-studio-loud.mp4".into(),
                            });
                        }
                        if ui.button(RichText::new(tr(self.lang, "common.stop")).color(pal().red)).clicked() {
                            self.emit(Command::Cancel);
                        }
                    });
                    }
                });
                ui.add_space(10.0);
                panel_frame().show(ui, |ui| {
                    section_title(ui, tr(self.lang, "log.title"));
                    egui::ScrollArea::vertical()
                        .max_height(150.0)
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            for line in &self.log {
                                ui.label(
                                    RichText::new(line)
                                        .monospace()
                                        .small()
                                        .color(pal().muted),
                                );
                            }
                        });
                });
                }
    fn shape_browser(&mut self, ui: &mut egui::Ui) {
        use ali_studio::rust_form::catalog::SHAPE_CATALOG;
        let real_n = SHAPE_CATALOG.iter().filter(|s| s.real_capable).count();
        section_title(ui, tr(self.lang, "shapes.title"));
        ui.label(
            RichText::new(tr_fmt(self.lang, "shapes.count", &[
                ("total", &SHAPE_CATALOG.len().to_string()),
                ("real", &real_n.to_string()),
                ("plan", &(SHAPE_CATALOG.len() - real_n).to_string()),
            ]))
            .small()
            .color(pal().muted),
        );
        ui.horizontal(|ui| {
            ui.text_edit_singleline(&mut self.shape_query);
            if ui.button("x").clicked() {
                self.shape_query.clear();
            }
        });
        ui.horizontal(|ui| {
            for (v, label) in [
                (0u8, format!("All {}", SHAPE_CATALOG.len())),
                (1, format!("[REAL] {real_n}")),
                (2, format!("[PLAN] {}", SHAPE_CATALOG.len() - real_n)),
            ] {
                if ui
                    .selectable_label(self.shape_filter == v, label)
                    .clicked()
                {
                    self.shape_filter = v;
                }
            }
        });
        let q = self.shape_query.trim().to_lowercase().replace(['_', ' '], "-");
        let mut rows: Vec<_> = SHAPE_CATALOG
            .iter()
            .filter(|s| match self.shape_filter {
                1 => s.real_capable,
                2 => !s.real_capable,
                _ => true,
            })
            .filter(|s| {
                q.is_empty()
                    || s.name.contains(&q)
                    || s.module.replace('_', "-").contains(&q)
            })
            .collect();
        rows.sort_by_key(|s| s.name);
        let list_h = (ui.available_height() - 340.0).max(120.0);
        egui::ScrollArea::vertical()
            .id_salt("shape_list")
            .max_height(list_h)
            .show(ui, |ui| {
                if rows.is_empty() {
                    ui.label(
                        RichText::new(tr(self.lang, "shapes.no_match"))
                            .small()
                            .color(pal().muted),
                    );
                }
                for s in rows {
                    let selected = self.selected_shape == Some(s.name);
                    let (badge, col) = if s.name == "openvideogen" {
                        ("[CLI ONLY]", pal().red)
                    } else if s.real_capable {
                        ("[REAL]", pal().green)
                    } else {
                        ("[PLAN]", pal().muted)
                    };
                    let resp = egui::Frame::new()
                        .fill(if selected { pal().panel_3 } else { pal().panel_2 })
                        .stroke(Stroke::new(
                            1.0_f32,
                            if selected { pal().accent } else { pal().border },
                        ))
                        .corner_radius(CornerRadius::same(RADIUS_SM))
                        .inner_margin(egui::Margin::same(6))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(s.name).strong().small());
                                ui.label(
                                    RichText::new(s.module).small().color(pal().muted),
                                );
                                ui.with_layout(
                                    Layout::right_to_left(Align::Center),
                                    |ui| chip(ui, badge, col),
                                );
                            });
                        })
                        .response
                        .interact(Sense::click());
                    if resp.clicked() {
                        self.selected_shape = Some(s.name);
                        self.shape_error = None;
                        if !s.real_capable {
                            self.shape_execute_real = false;
                        }
                    }
                    ui.add_space(3.0);
                }
            });
        ui.separator();
        let Some(info) = self
            .selected_shape
            .and_then(ali_studio::rust_form::catalog::shape_info)
        else {
            ui.label(
                RichText::new(tr(self.lang, "shapes.select_one"))
                    .small()
                    .color(pal().muted),
            );
            return;
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(info.name).strong());
            if info.real_capable {
                chip(ui, tr(self.lang, "shapes.badge_real"), pal().green);
            } else {
                chip(ui, tr(self.lang, "shapes.badge_plan"), pal().muted);
            }
        });
        if let Some(blocker) = info.blocker {
            ui.label(
                RichText::new(tr_fmt(self.lang, "shapes.plan_only", &[("blocker", blocker)]))
                    .small()
                    .color(pal().red),
            );
        }
        if info.name == "openvideogen" {
            ui.label(
                RichText::new(tr(self.lang, "shapes.cli_only_note"))
                    .small()
                    .color(pal().red),
            );
        }
        ui.label(
            RichText::new(tr(self.lang, "shapes.spec_json"))
                .small()
                .color(pal().muted),
        );
        ui.add(
            egui::TextEdit::multiline(&mut self.shape_spec)
                .code_editor()
                .desired_rows(8)
                .desired_width(f32::INFINITY),
        );
        if let Some(e) = &self.shape_error {
            ui.label(RichText::new(e).small().color(pal().red));
        }
        ui.add_enabled_ui(info.real_capable, |ui| {
            ui.checkbox(
                &mut self.shape_execute_real,
                tr(self.lang, "shapes.execute_real"),
            );
        });
        ui.horizontal(|ui| {
            let can_run = info.name != "openvideogen" && !self.busy;
            if ui
                .add_enabled(
                    can_run,
                    egui::Button::new(
                        RichText::new(tr(self.lang, "shapes.run"))
                            .strong()
                            .color(pal().accent),
                    ),
                )
                .clicked()
            {
                match serde_json::from_str::<serde_json::Value>(&self.shape_spec) {
                    Ok(mut spec) if spec.is_object() => {
                        self.shape_error = None;
                        if self.shape_execute_real && info.real_capable {
                            let obj = spec.as_object_mut().unwrap();
                            obj.insert(
                                "execute_real".into(),
                                serde_json::Value::Bool(true),
                            );
                            if !self.source_path.trim().is_empty() {
                                obj.entry("source_path").or_insert_with(|| {
                                    serde_json::Value::String(self.source_path.clone())
                                });
                            }
                            obj.entry("output_path").or_insert_with(|| {
                                serde_json::Value::String(self.output_path.clone())
                            });
                            obj.entry("work_dir").or_insert_with(|| {
                                serde_json::Value::String(self.work_dir.clone())
                            });
                        }
                        self.emit(Command::RunShape {
                            name: info.name.to_string(),
                            spec,
                        });
                    }
                    Ok(_) => {
                        self.shape_error =
                            Some("spec must be a JSON object".into());
                    }
                    Err(e) => {
                        self.shape_error = Some(format!("bad spec JSON: {e}"));
                    }
                }
            }
            if ui.button(tr(self.lang, "shapes.spec_file")).clicked() {
                if let Some(f) = rfd::FileDialog::new()
                    .add_filter("json", &["json"])
                    .pick_file()
                {
                    match std::fs::read_to_string(&f) {
                        Ok(text) => {
                            self.shape_spec = text;
                            self.shape_error = None;
                        }
                        Err(e) => {
                            self.shape_error =
                                Some(format!("cannot read spec: {e}"));
                        }
                    }
                }
            }
            if ui.button(tr(self.lang, "shapes.spec_reset")).clicked() {
                self.shape_spec = "{}".into();
                self.shape_error = None;
            }
        });
    }
}
/// Piecewise-linear keyframe value at `at_ms` (hold outside).
fn kf_value_at(
    keys: &[ali_studio::rust_form::real_render::EffectKeyframe],
    at_ms: u64,
    default_v: f64,
) -> f64 {
    if keys.is_empty() {
        return default_v;
    }
    if at_ms <= keys[0].at_ms {
        return keys[0].value;
    }
    for w in keys.windows(2) {
        if at_ms <= w[1].at_ms {
            let span = (w[1].at_ms - w[0].at_ms) as f64;
            if span <= 0.0 {
                return w[1].value;
            }
            let f = (at_ms - w[0].at_ms) as f64 / span;
            return w[0].value + (w[1].value - w[0].value) * f;
        }
    }
    keys[keys.len() - 1].value
}

/// Validate keyframe effects through core effect_chains (ranges,
/// >= 2 keys, strictly increasing, within clip duration).
fn kf_validate(
    effects: &[ali_studio::rust_form::real_render::RealEffect],
    dur_ms: u64,
) -> Result<(), String> {
    let kf: Vec<_> = effects
        .iter()
        .filter(|e| e.kind.ends_with("_keyframes"))
        .cloned()
        .collect();
    ali_studio::rust_form::real_render::effect_chains_dims(
        &kf,
        dur_ms,
        Some((1920, 1080)),
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

fn panel_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(pal().panel)
        .stroke(Stroke::new(1.0_f32, pal().border))
        .corner_radius(CornerRadius::same(RADIUS))
        .inner_margin(egui::Margin::same(12))
}
fn section_title(ui: &mut egui::Ui, title: String) {
    ui.label(RichText::new(title).strong().color(pal().text));
    ui.add_space(4.0);
}
/// Display user/data text: shaped only in fa mode, never in en.
fn disp(lang: &str, text: &str) -> String {
    if lang == "en" { text.to_string() } else { fa_display(text) }
}
/// Text badge for a pipeline stage state. Text, not a glyph:
/// the bundled font stack lacks the circle glyphs (tofu boxes).
fn state_text(state: StageState) -> &'static str {
    match state {
        StageState::Done => "DONE",
        StageState::Running => "RUNNING",
        StageState::Queued => "QUEUED",
        StageState::Refused => "REFUSED",
    }
}
fn chip(ui: &mut egui::Ui, text: impl AsRef<str>, color: Color32) {
    let text = text.as_ref();
    egui::Frame::new()
        .fill(Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 36))
        .stroke(Stroke::new(1.0_f32, color))
        .corner_radius(CornerRadius::same(255))
        .inner_margin(egui::Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).small().color(color));
        });
}

impl eframe::App for AliStudioApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // i18n/theme: re-apply palette/zoom/language when
        // settings change (panel, project load, env at boot).
        if self.applied_settings.as_ref() != Some(&self.settings) {
            self.lang = if self.settings.language == "en" { "en" } else { "fa" };
            crate::theme::apply(
                ctx,
                crate::theme::palette(
                    &self.settings.theme, &self.settings.accent,
                    self.settings.high_contrast),
                self.settings.ui_scale,
            );
            self.applied_settings = Some(self.settings.clone());
        }
        self.drain_worker(ctx);
        if !self.seeded {
            self.seeded = true;
            // Screenshot/CI seeding: ALI_STUDIO_IMPORT=a.mp4;b.wav
            if let Ok(list) = std::env::var("ALI_STUDIO_IMPORT") {
                let paths: Vec<String> = list
                    .split(';')
                    .map(|p| p.trim().to_string())
                    .filter(|p| !p.is_empty())
                    .collect();
                self.import_paths(paths);
            }
            if std::env::var("ALI_STUDIO_MARKERS").is_ok()
                && self.project.timeline.markers.is_empty()
            {
                let _ = ali_studio::media::add_marker(&mut self.project, 0, "Intro");
                let _ = ali_studio::media::add_marker(&mut self.project, 300, "Middle");
                let _ = ali_studio::media::add_marker(&mut self.project, 600, "Outro");
            }
            // Color/audio screenshot seeding: ALI_STUDIO_SCOPES=1
            // renders scopes for the seeded source once.
            if std::env::var("ALI_STUDIO_SCOPES").is_ok()
                && !self.source_path.trim().is_empty()
            {
                self.spawn_bg(
                    Command::Scopes {
                        source: self.source_path.clone(),
                        at_ms: 1000,
                        out_dir: format!("{}/scopes", self.work_dir),
                    });
            }
        }
        // Autosave restore prompt (media round): offered once,
        // never auto-loaded; Discard renames, never deletes.
        if let Some(path) = self.recovery_prompt.clone() {
            let mut choice: Option<&str> = None;
            egui::Window::new(tr(self.lang, "recovery.title"))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .show(ctx, |ui| {
                    let body = crate::i18n::raw(self.lang, "recovery.body")
                        .unwrap_or("recovery.body")
                        .replace("{path}", &path)
                        .lines()
                        .map(|line| {
                            if line.contains(&path) {
                                line.to_string()
                            } else {
                                disp(self.lang, line)
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    ui.label(RichText::new(body).small());
                    ui.horizontal(|ui| {
                        if ui.button(RichText::new(tr(self.lang, "recovery.restore")).strong().color(pal().accent)).clicked() {
                            choice = Some("restore");
                        }
                        if ui.button(tr(self.lang, "recovery.discard")).clicked() {
                            choice = Some("discard");
                        }
                        if ui.button(tr(self.lang, "recovery.later")).clicked() {
                            choice = Some("later");
                        }
                    });
                });
            match choice {
                Some("restore") => {
                    self.recovery_prompt = None;
                    self.open_project_from(&path);
                    self.log.push(format!("restored autosave recovery {path}"));
                }
                Some("discard") => {
                    self.recovery_prompt = None;
                    let renamed = format!("{path}.discarded");
                    match std::fs::rename(&path, &renamed) {
                        Ok(()) => self.log.push(format!("recovery discarded -> {renamed}")),
                        Err(e) => self.log.push(format!("[input] discard rename failed: {e}")),
                    }
                }
                Some(_) => {
                    self.recovery_prompt = None;
                    self.log.push("recovery prompt postponed (file kept)".into());
                }
                None => {}
            }
        }
        self.command_palette(ctx);
        if !self.palette_open {
            self.handle_keys(ctx);
        }
        if self.right_tab == 5 && self.doctor_lines.is_empty() {
            self.refresh_doctor();
        }
        self.render_toasts(ctx);
        // Drag-and-drop a media file sets the source (rfd fallback).
        let dropped: Vec<_> = ctx.input(|i| i.raw.dropped_files.clone());
        if !dropped.is_empty() {
            let paths: Vec<String> = dropped
                .iter()
                .filter_map(|f| f.path.as_ref().map(|p| p.to_string_lossy().into_owned()))
                .collect();
            if let Some(first) = paths.first() {
                self.source_path = first.clone();
                self.preview_frame_requested = -1;
            }
            self.import_paths(paths);
        }
        if self.preview.is_none() && !self.source_path.trim().is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
        // Color/audio tab receives background worker events
        // (scopes/sync/beats); poll so results land without input.
        if self.right_tab == 3 {
            ctx.request_repaint_after(std::time::Duration::from_millis(300));
        }
        // Capture countdown: emit only when it reaches zero.
        if let Some(until) = self.cap_countdown_until {
            if std::time::Instant::now() >= until {
                self.cap_countdown_until = None;
                if let Some(req) = self.cap_pending.take() {
                    self.emit(Command::Capture { req });
                }
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
        // Live capture preview stills (~5 fps, consent-armed only).
        if self.cap_live_preview && self.cap_armed.is_some() && self.right_tab == 13 {
            let due = self.cap_last_preview
                .map(|t| t.elapsed() >= std::time::Duration::from_millis(200))
                .unwrap_or(true);
            if due && self.cap_kind != "mic" {
                self.cap_last_preview = Some(std::time::Instant::now());
                self.preview_seq += 1;
                worker::spawn(Command::CapturePreview {
                    kind: self.cap_kind.clone(),
                    device: if self.cap_device.trim().is_empty() {
                        None
                    } else {
                        Some(self.cap_device.trim().to_string())
                    },
                    seq: self.preview_seq,
                }, self.tx.clone(), self.cancel.clone());
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        // Real preview frame on seek (debounced by frame change).
        if !self.source_path.trim().is_empty()
            && self.playhead_frame != self.preview_frame_requested
            && (!self.playing || self.playhead_frame % 3 == 0)
        {
            self.preview_frame_requested = self.playhead_frame;
            self.preview_seq += 1;
            let fps = self.project.timeline.fps.max(1) as f64;
            let (preview_source, _label) = self.effective_source();
            worker::spawn(Command::PreviewFrame {
                source: preview_source,
                t_s: self.playhead_frame as f64 / fps,
                seq: self.preview_seq,
            }, self.tx.clone(), self.cancel.clone());
        }
        // Transport clock — moves the playhead only; preview is a
        // labelled placeholder, never a faked render.
        if self.playing {
            let dt = ctx.input(|i| i.stable_dt).min(0.1);
            self.playhead_frame += (dt * self.project.timeline.fps as f32).round() as i64;
            if self.playhead_frame >= self.project.timeline.duration_frames() {
                self.playhead_frame = 0;
            }
            ctx.request_repaint();
        }

        // ---------- top bar ----------
        egui::TopBottomPanel::top("topbar")
            .frame(egui::Frame::new().fill(pal().panel).inner_margin(egui::Margin::symmetric(14, 10)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr(self.lang, "app.logo")).color(pal().accent).size(20.0));
                    ui.label(RichText::new(tr(self.lang, "app.name")).heading().strong());
                    ui.separator();
                    ui.label(RichText::new(disp(self.lang, &self.project.name)).color(pal().muted));
                    chip(ui, tr(self.lang, "topbar.chip_rust_native"), pal().green);
                    if ui.selectable_label(self.right_tab == crate::nav::HOME_TAB,
                        tr(self.lang, "tab.home")).clicked() {
                        self.goto_tab(crate::nav::HOME_TAB);
                    }
                    if ui.button(tr(self.lang, "nav.search_hint")).clicked() {
                        self.palette_open = true;
                        self.palette_index = 0;
                    }
                    if ui.button(tr(self.lang, "common.open")).clicked() {
                        self.open_project_dialog();
                    }
                    if ui.button(tr(self.lang, "common.save")).clicked() {
                        if self.project_path.trim().is_empty() {
                            self.save_project_dialog();
                        } else {
                            let path = self.project_path.clone();
                            self.save_project_to(&path);
                        }
                    }
                    if ui.add_enabled(self.undo.can_undo(), egui::Button::new(tr(self.lang, "common.undo"))).clicked() {
                        self.do_undo();
                    }
                    if ui.add_enabled(self.undo.can_redo(), egui::Button::new(tr(self.lang, "common.redo"))).clicked() {
                        self.do_redo();
                    }
                    if !self.arabic_font {
                        chip(ui, tr(self.lang, "topbar.chip_no_arabic_font"), pal().red);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .button(RichText::new(tr(self.lang, "topbar.export")).strong())
                            .clicked()
                        {
                            let (src, label) = self.effective_source();
                            if label != "original" {
                                self.log.push(format!("export source: {label} ({src})"));
                            }
                            self.emit(Command::Export {
                                source: src,
                                preset: self.export_preset.clone(),
                                output: self.output_path.clone(),
                            });
                        }
                        egui::ComboBox::from_id_salt("preset")
                            .selected_text(&self.export_preset)
                            .show_ui(ui, |ui| {
                                for p in ali_studio::tools::export::preset_names() {
                                    ui.selectable_value(&mut self.export_preset, p.into(), p);
                                }
                            });
                        if ui
                            .button(RichText::new(tr(self.lang, "topbar.run_pipeline")).strong().color(pal().accent))
                            .clicked()
                        {
                            let (src, label) = self.effective_source();
                            if label != "original" {
                                self.log.push(format!("pipeline source: {label} ({src})"));
                            }
                            self.emit(Command::RunPipeline {
                                source: src,
                                srt: Some(self.srt_path.clone()),
                                preset: self.export_preset.clone(),
                                output: self.output_path.clone(),
                                work_dir: self.work_dir.clone(),
                            });
                        }
                        if self.busy {
                            ui.spinner();
                        }
                    });
                });
            });

        // ---------- pipeline progress strip ----------
        egui::TopBottomPanel::top("pipeline_strip")
            .frame(egui::Frame::new().fill(pal().bg).inner_margin(egui::Margin::symmetric(14, 8)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr(self.lang, "pipeline.title")).strong().color(pal().accent));
                    for (i, s) in self.stages.iter().enumerate() {
                        let (state, col) = match s.state {
                            StageState::Done => ("[DONE]", pal().green),
                            StageState::Running => ("[RUN]", pal().accent),
                            StageState::Queued => ("[WAIT]", pal().muted),
                            StageState::Refused => ("[REFUSED]", pal().red),
                        };
                        let label = format!("{state} {}", disp(self.lang, if self.lang == "en" { s.label_en } else { s.label_fa }));
                        if ui
                            .selectable_label(
                                self.selected_stage == Some(i),
                                RichText::new(label).color(col),
                            )
                            .clicked()
                        {
                            self.selected_stage = Some(i);
                        }
                        if i + 1 < self.stages.len() {
                            ui.label(RichText::new("›").color(pal().muted));
                        }
                    }
                });
            });

        // ---------- side panels (RTL experimental swap) ----------
        // egui has no true RTL layout; rtl_panels swaps media-bin
        // and inspector sides only, labelled experimental.
        let rtl = self.settings.rtl_panels;
        egui::SidePanel::left(if rtl { "inspector" } else { "media_bin" })
            .resizable(true)
            .default_width(if rtl { 330.0 } else { 248.0 })
            .frame(egui::Frame::new().fill(pal().bg).inner_margin(egui::Margin::same(10)))
            .show(ctx, |ui| {
                if rtl { self.inspector_panel(ui) } else { self.media_bin_panel(ui) }
            });
        egui::SidePanel::right(if rtl { "media_bin" } else { "inspector" })
            .resizable(true)
            .default_width(if rtl { 248.0 } else { 330.0 })
            .frame(egui::Frame::new().fill(pal().bg).inner_margin(egui::Margin::same(10)))
            .show(ctx, |ui| {
                if rtl { self.media_bin_panel(ui) } else { self.inspector_panel(ui) }
            });

        // ---------- bottom: timeline ----------
        egui::TopBottomPanel::bottom("timeline")
            .resizable(true)
            .default_height(265.0)
            .frame(egui::Frame::new().fill(pal().bg).inner_margin(egui::Margin::same(10)))
            .show(ctx, |ui| {
                panel_frame().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        section_title(ui, tr(self.lang, "timeline.title"));
                        ui.label(
                            RichText::new(tr_fmt(self.lang, "timeline.meta", &[
                                ("fps", &self.project.timeline.fps.to_string()),
                                ("frames", &self.project.timeline.duration_frames().to_string()),
                            ]))
                            .small()
                            .color(pal().muted),
                        );
                    });
                    ui.horizontal(|ui| {
                        if ui.button(tr(self.lang, "timeline.split")).clicked() {
                            self.do_split();
                        }
                        if ui.button(tr(self.lang, "timeline.trim_head")).clicked() {
                            let fps = self.project.timeline.fps as i64;
                            self.do_trim(fps, 0);
                        }
                        if ui.button(tr(self.lang, "timeline.trim_tail")).clicked() {
                            let fps = self.project.timeline.fps as i64;
                            self.do_trim(0, fps);
                        }
                        if ui.button(tr(self.lang, "timeline.delete_ripple")).clicked() {
                            self.do_delete(ali_studio::timeline_edit::DeleteMode::Ripple);
                        }
                        if ui.button(tr(self.lang, "timeline.delete_gap")).clicked() {
                            self.do_delete(ali_studio::timeline_edit::DeleteMode::LeaveGap);
                        }
                        if ui.button(tr(self.lang, "timeline.toggle_enabled")).clicked() {
                            self.do_toggle_clip_enabled();
                        }
                        if ui.button(tr(self.lang, "timeline.toggle_mask")).clicked() {
                            self.do_toggle_mask();
                        }
                        if ui.button(tr(self.lang, "timeline.add_adjustment")).clicked() {
                            self.do_add_adjustment();
                        }
                        if ui.add_enabled(self.undo.can_undo(), egui::Button::new(tr(self.lang, "timeline.undo"))).clicked() {
                            self.do_undo();
                        }
                        if ui.add_enabled(self.undo.can_redo(), egui::Button::new(tr(self.lang, "timeline.redo"))).clicked() {
                            self.do_redo();
                        }
                        if let Some((t, i)) = self.selected_clip {
                            ui.label(RichText::new(tr_fmt(self.lang, "timeline.selected", &[
                                ("track", &t.to_string()), ("item", &i.to_string()),
                            ])).small().color(pal().muted));
                        }
                        ui.label(RichText::new(tr(self.lang, "timeline.shortcuts")).small().color(pal().muted));
                    });
                    ui.horizontal(|ui| {
                        // Breadcrumb: main > sequence > nested…
                        ui.label(RichText::new(tr(self.lang, "timeline.sequence_main"))
                            .small().strong().color(
                                if self.seq_stack.is_empty() { pal().accent } else { pal().muted }));
                        for session in &self.seq_stack {
                            ui.label(RichText::new(format!("› {}", session.name))
                                .small().strong().color(pal().accent));
                        }
                        if !self.seq_stack.is_empty()
                            && ui.button(tr(self.lang, "timeline.back")).clicked() {
                            self.do_close_sequence();
                        }
                        if ui.button(tr(self.lang, "timeline.open_sequence")).clicked() {
                            self.do_open_sequence();
                        }
                        ui.separator();
                        let fps = self.project.timeline.fps.max(1) as f32;
                        let total_s = (self.project.timeline.duration_frames().max(1) as f32 / fps).max(1.0);
                        let mut zoom = self.tl_zoom.unwrap_or(24.0);
                        if ui.add(egui::Slider::new(&mut zoom, 1.0..=600.0)
                            .logarithmic(true).suffix(" px/s").show_value(true)).changed() {
                            self.tl_zoom = Some(zoom);
                        }
                        if ui.button(tr(self.lang, "timeline.fit")).clicked() {
                            self.tl_zoom = None;
                            self.tl_scroll_frame = 0.0;
                        }
                        let _ = total_s;
                        ui.checkbox(&mut self.tl_ripple, tr(self.lang, "timeline.ripple"));
                        ui.separator();
                        ui.label(RichText::new(tr(self.lang, "timeline.trim_mode"))
                            .small().color(pal().muted));
                        for (mode, key) in [
                            (0u8, "timeline.trim_normal"),
                            (1, "timeline.trim_roll"),
                            (2, "timeline.trim_slip"),
                        ] {
                            if ui.selectable_label(self.tl_trim_mode == mode,
                                tr(self.lang, key)).clicked() {
                                self.tl_trim_mode = mode;
                            }
                        }
                        let fps_i = self.project.timeline.fps as i64;
                        if ui.button(tr(self.lang, "timeline.roll_back")).clicked() {
                            self.do_roll(-fps_i);
                        }
                        if ui.button(tr(self.lang, "timeline.roll_fwd")).clicked() {
                            self.do_roll(fps_i);
                        }
                        if ui.button(tr(self.lang, "timeline.slip_back")).clicked() {
                            self.do_slip(-fps_i);
                        }
                        if ui.button(tr(self.lang, "timeline.slip_fwd")).clicked() {
                            self.do_slip(fps_i);
                        }
                        if ui.button(tr(self.lang, "timeline.group")).clicked() {
                            self.do_group(true);
                        }
                        if ui.button(tr(self.lang, "timeline.ungroup")).clicked() {
                            self.do_group(false);
                        }
                        ui.label(RichText::new(tr_fmt(self.lang, "timeline.selected_count", &[
                            ("count", &self.multi_selected.len().to_string()),
                        ])).small().color(pal().accent));
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr(self.lang, "timeline.marker_label")).small().color(pal().muted));
                        ui.add(egui::TextEdit::singleline(&mut self.marker_text)
                            .desired_width(140.0)
                            .hint_text(tr(self.lang, "timeline.marker_hint")));
                        if ui.button(tr(self.lang, "timeline.add_marker")).clicked() {
                            self.add_marker_here();
                        }
                        ui.label(RichText::new(tr_fmt(self.lang, "timeline.markers_count", &[
                            ("count", &self.project.timeline.markers.len().to_string()),
                        ])).small().color(pal().muted));
                        if ui.button(tr(self.lang, "timeline.youtube_chapters")).clicked() {
                            match ali_studio::media::youtube_chapters_text(&self.project) {
                                Ok(text) => {
                                    let out = format!("{}/chapters.txt", self.work_dir);
                                    let _ = std::fs::create_dir_all(&self.work_dir);
                                    match std::fs::write(&out, &text) {
                                        Ok(()) => self.log.push(format!(
                                            "youtube chapters -> {out}:\n{text}")),
                                        Err(e) => self.log.push(format!(
                                            "[input] chapters write failed: {e}")),
                                    }
                                }
                                Err(e) => self.log.push(format!(
                                    "[input] chapters refused: {e}")),
                            }
                        }
                        ui.label(RichText::new(tr(self.lang, "timeline.drag_hint")).small().color(pal().muted));
                        if ui.button(tr(self.lang, "timeline.embed_chapters")).clicked() {
                            let (src, _l) = self.effective_source();
                            self.emit(Command::EmbedChapters {
                                input: src,
                                output: "ali-studio-chaptered.mp4".into(),
                                project: self.project_snapshot(),
                            });
                        }
                    });
                    self.timeline(ui);
                });
            });

        // ---------- center: preview + transport ----------
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(pal().bg).inner_margin(egui::Margin::same(10)))
            .show(ctx, |ui| {
                if self.right_tab == 23 {
                    panel_frame().show(ui, |ui| self.node_canvas(ui));
                    return;
                }
                panel_frame().show(ui, |ui| {
                    let avail = ui.available_size();
                    let preview_h = (avail.y - 64.0).max(160.0);
                    let (rect, _) =
                        ui.allocate_exact_size(Vec2::new(avail.x, preview_h), Sense::hover());
                    let painter = ui.painter_at(rect);
                    // Placeholder gradient from the palette
                    // (panel_3 -> bg), so light/high-contrast
                    // themes recolour the preview too.
                    let bands = 24;
                    for i in 0..bands {
                        let t = i as f32 / bands as f32;
                        let (top, bot) = (pal().panel_3, pal().bg);
                        let mix = |a: u8, b: u8| {
                            (a as f32 + (b as f32 - a as f32) * t) as u8
                        };
                        let c = Color32::from_rgb(
                            mix(top.r(), bot.r()),
                            mix(top.g(), bot.g()),
                            mix(top.b(), bot.b()),
                        );
                        let y0 = rect.top() + rect.height() * t;
                        let y1 = rect.top() + rect.height() * (i + 1) as f32 / bands as f32;
                        painter.rect_filled(
                            egui::Rect::from_min_max(
                                egui::pos2(rect.left(), y0),
                                egui::pos2(rect.right(), y1),
                            ),
                            0.0,
                            c,
                        );
                    }
                    painter.rect_stroke(
                        rect,
                        CornerRadius::same(RADIUS),
                        Stroke::new(1.0_f32, pal().border),
                        egui::StrokeKind::Inside,
                    );
                    if let Some(tex) = &self.preview {
                        let size = tex.size_vec2();
                        let scale = (rect.width() / size.x).min(rect.height() / size.y);
                        let draw = egui::Rect::from_center_size(rect.center(), size * scale);
                        painter.image(tex.id(), draw,
                            egui::Rect::from_min_max(egui::pos2(0.0,0.0), egui::pos2(1.0,1.0)),
                            Color32::WHITE);
                    }
                    if self.social_overlay {
                        // Safe-zone overlay: approximate platform
                        // UI danger areas over the aspect-fit
                        // preview frame (9:16 target rect when no
                        // texture yet). Fractions come from core
                        // social::safe_zones — one source of truth.
                        let frame = if let Some(tex) = &self.preview {
                            let size = tex.size_vec2();
                            let scale = (rect.width() / size.x)
                                .min(rect.height() / size.y);
                            egui::Rect::from_center_size(rect.center(), size * scale)
                        } else {
                            let h = rect.height();
                            let w = (h * 9.0 / 16.0).min(rect.width());
                            egui::Rect::from_center_size(rect.center(), Vec2::new(w, h))
                        };
                        if let Ok(zones) = ali_studio::social::safe_zones(&self.social_platform) {
                            for zn in &zones {
                                let zr = egui::Rect::from_min_size(
                                    egui::pos2(
                                        frame.left() + frame.width() * zn.x as f32,
                                        frame.top() + frame.height() * zn.y as f32),
                                    Vec2::new(
                                        frame.width() * zn.w as f32,
                                        frame.height() * zn.h as f32));
                                painter.rect_filled(zr, 0.0,
                                    Color32::from_rgba_unmultiplied(230, 40, 40, 70));
                                painter.rect_stroke(zr, 0.0,
                                    Stroke::new(1.5_f32, Color32::from_rgb(230, 40, 40)),
                                    egui::StrokeKind::Inside);
                                painter.text(
                                    zr.left_top() + Vec2::new(4.0, 2.0),
                                    egui::Align2::LEFT_TOP,
                                    &zn.name,
                                    egui::FontId::monospace(10.0),
                                    Color32::from_rgb(255, 120, 120));
                            }
                        }
                    }
                    let clip_name = clip_at(&self.project, self.playhead_frame)
                        .map(|c| c.name.clone())
                        .unwrap_or_else(|| tr(self.lang, "preview.gap"));
                    painter.text(
                        rect.center() - Vec2::new(0.0, 26.0),
                        egui::Align2::CENTER_CENTER,
                        disp(self.lang, &clip_name),
                        egui::FontId::proportional(30.0),
                        pal().text,
                    );
                    painter.text(
                        rect.center() + Vec2::new(0.0, 8.0),
                        egui::Align2::CENTER_CENTER,
                        &tr(self.lang, "preview.label") ,
                        egui::FontId::proportional(13.0),
                        pal().muted,
                    );
                    painter.text(
                        rect.center() + Vec2::new(0.0, 34.0),
                        egui::Align2::CENTER_CENTER,
                        self.timecode(),
                        egui::FontId::monospace(15.0),
                        pal().accent,
                    );
                    ui.add_space(10.0);
                    // transport
                    ui.horizontal(|ui| {
                        if ui.button("⏮").clicked() {
                            self.playhead_frame = 0;
                        }
                        if ui.button("◀").clicked() {
                            self.playhead_frame = (self.playhead_frame - 1).max(0);
                        }
                        let play_label = if self.playing { tr(self.lang, "transport.pause") } else { tr(self.lang, "transport.play") };
                        if ui
                            .button(RichText::new(play_label).strong().color(pal().accent))
                            .clicked()
                        {
                            self.playing = !self.playing;
                        }
                        if ui.button(tr(self.lang, "transport.next_frame")).clicked() {
                            self.playhead_frame += 1;
                        }
                        if ui.button("⏭").clicked() {
                            self.playhead_frame = self.project.timeline.duration_frames() - 1;
                        }
                        ui.separator();
                        ui.label(
                            RichText::new(tr_fmt(self.lang, "transport.frame_counter", &[
                                ("frame", &self.playhead_frame.to_string()),
                                ("total", &self.project.timeline.duration_frames().to_string()),
                            ]))
                            .monospace()
                            .color(pal().muted),
                        );
                        // Levels meter: measured peak of the source
                        // waveform bucket at the playhead (honest:
                        // decode-measured, not live playback metering).
                        if let Some(w) = self.waveforms.get(&self.source_path) {
                            let fps = self.project.timeline.fps.max(1) as u64;
                            let t_ms = self.playhead_frame.max(0) as u64 * 1000 / fps;
                            let db = ali_studio::media::level_dbfs_at(w, t_ms);
                            let frac = ((db + 60.0) / 60.0).clamp(0.0, 1.0) as f32;
                            ui.add(egui::ProgressBar::new(frac)
                                .desired_width(90.0)
                                .desired_height(10.0)
                                .fill(if db > -3.0 { pal().red } else { pal().green }));
                            ui.label(RichText::new(format!("{db:.1} dBFS"))
                                .monospace().small().color(pal().muted));
                            // Waveform sync indicator: mini peaks
                            // strip with playhead marker (measured
                            // peaks; playback itself has no audio out).
                            let (rect, _) = ui.allocate_exact_size(
                                Vec2::new(120.0, 18.0), egui::Sense::hover());
                            let painter = ui.painter_at(rect);
                            painter.rect_filled(rect, 3.0, pal().panel_2);
                            let n = w.peaks.len().max(1);
                            for i in 0..60usize {
                                let peak = w.peaks[i * n / 60].abs().clamp(0.0, 1.0) as f32;
                                let x = rect.left() + rect.width() * i as f32 / 60.0;
                                let hh = (rect.height() * peak).max(1.0);
                                painter.line_segment(
                                    [egui::pos2(x, rect.center().y - hh / 2.0),
                                     egui::pos2(x, rect.center().y + hh / 2.0)],
                                    Stroke::new(1.0_f32, pal().muted));
                            }
                            let total = self.project.timeline.duration_frames().max(1) as f32;
                            let x = rect.left() + rect.width()
                                * (self.playhead_frame.max(0) as f32 / total).clamp(0.0, 1.0);
                            painter.line_segment(
                                [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
                                Stroke::new(2.0_f32, pal().accent));
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button(tr(self.lang, "transport.cut_1s")).clicked() {
                                let fps = self.project.timeline.fps.max(1) as f64;
                                let start_s = self.playhead_frame as f64 / fps;
                                self.emit(Command::Cut {
                                    source: self.source_path.clone(),
                                    start_s,
                                    end_s: start_s + 1.0,
                                    output: "ali-studio-cut.mp4".into(),
                                });
                            }
                        });
                    });
                });
            });
    }
}

impl AliStudioApp {
    fn timeline(&mut self, ui: &mut egui::Ui) {
        // Timeline-UX: zoom (px/sec, None = fit) + horizontal scroll
        // (frame offset) with fixed track-label column; adaptive
        // ruler; drag move/trim with snapping; shift-click
        // multi-select. All edits commit through core timeline_edit.
        let total = self.project.timeline.duration_frames().max(1);
        let fps = self.project.timeline.fps.max(1) as f32;
        let label_w = 196.0;
        let lane_w = (ui.available_width() - label_w - 18.0).max(200.0);
        let track_h = 34.0;
        let fit_pps = lane_w / (total as f32 / fps);
        let px_per_sec = self.tl_zoom.unwrap_or(fit_pps).clamp(1.0, 600.0);
        let ppf = (px_per_sec / fps).max(0.001); // px per frame
        let visible_frames = lane_w / ppf;
        let max_scroll = (total as f32 - visible_frames).max(0.0);
        let mut scroll = (self.tl_scroll_frame as f32).clamp(0.0, max_scroll);
        let mut new_zoom: Option<Option<f32>> = None;
        let mut seek: Option<i64> = None;
        let mut click_select: Option<(usize, usize, bool)> = None;
        let mut drag = self.tl_drag.clone();
        let mut commit: Option<DragState> = None;
        let mut track_action: Option<(usize, &'static str)> = None;
        let (shift, alt) = ui.input(|i| (i.modifiers.shift, i.modifiers.alt));
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            drag = None;
        }
        let snap_pts = ali_studio::timeline_edit::snap_points(
            &self.project, self.playhead_frame);
        let snap_threshold = (8.0 / ppf).ceil() as i64;
        // Cross-track drag: hover lane from last frame's lane
        // rects + global pointer Y (zone 0, normal mode only).
        if let Some(d) = &mut drag {
            if d.zone == 0 && d.mode == 0 {
                if let Some(ptr) = ui.input(|i| i.pointer.interact_pos()) {
                    for (idx, r) in self.tl_lane_rects.iter().enumerate() {
                        if ptr.y >= r.top() - 2.0 && ptr.y <= r.bottom() + 2.0 {
                            d.target_track = idx;
                        }
                    }
                }
            }
        }
        let mut lane_rects: Vec<egui::Rect> = Vec::new();

        // ---- ruler (adaptive ticks, scrub surface) ----
        ui.horizontal(|ui| {
            ui.allocate_exact_size(Vec2::new(label_w, 18.0), Sense::hover());
            let (rect, resp) =
                ui.allocate_exact_size(Vec2::new(lane_w, 18.0), Sense::click_and_drag());
            let p = ui.painter_at(rect);
            p.rect_filled(rect, CornerRadius::same(RADIUS_SM), pal().panel_2);
            let step_s = [0.1f32, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0]
                .into_iter()
                .find(|s| s * px_per_sec >= 64.0)
                .unwrap_or(600.0);
            let start_s = (scroll / fps / step_s).floor() * step_s;
            let mut sec = start_s;
            while sec * fps <= scroll + visible_frames && sec * fps <= total as f32 {
                let x = rect.left() + (sec * fps - scroll) * ppf;
                if x >= rect.left() {
                    // minor ticks
                    for k in 1..5 {
                        let mx = x + step_s * px_per_sec * k as f32 / 5.0;
                        if mx < rect.right() {
                            p.line_segment(
                                [egui::pos2(mx, rect.bottom() - 4.0),
                                 egui::pos2(mx, rect.bottom())],
                                Stroke::new(1.0_f32, pal().border));
                        }
                    }
                    p.line_segment(
                        [egui::pos2(x, rect.bottom() - 7.0), egui::pos2(x, rect.bottom())],
                        Stroke::new(1.0_f32, pal().muted));
                    let label = if step_s < 1.0 {
                        format!("{sec:.1}s")
                    } else if sec >= 60.0 {
                        format!("{}:{:02}", (sec / 60.0) as i64, (sec % 60.0) as i64)
                    } else {
                        format!("{sec:.0}s")
                    };
                    p.text(egui::pos2(x + 3.0, rect.top() + 2.0),
                        egui::Align2::LEFT_TOP, label,
                        egui::FontId::monospace(10.0), pal().muted);
                }
                sec += step_s;
            }
            let px = rect.left() + (self.playhead_frame as f32 - scroll) * ppf;
            if px >= rect.left() && px <= rect.right() {
                p.add(egui::Shape::convex_polygon(
                    vec![egui::pos2(px - 5.0, rect.top()), egui::pos2(px + 5.0, rect.top()),
                         egui::pos2(px, rect.top() + 7.0)],
                    pal().accent, Stroke::NONE));
            }
            if (resp.clicked() || resp.dragged()) && drag.is_none() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    seek = Some((scroll + (pos.x - rect.left()) / ppf)
                        .round().clamp(0.0, total as f32) as i64);
                }
            }
            if resp.hovered() {
                let (sd, zd) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta()));
                if zd != 1.0 {
                    new_zoom = Some(Some((px_per_sec * zd).clamp(1.0, 600.0)));
                } else if sd.x != 0.0 || sd.y != 0.0 {
                    scroll = (scroll - (sd.x + sd.y) / ppf).clamp(0.0, max_scroll);
                }
            }
        });

        // ---- markers row ----
        if !self.project.timeline.markers.is_empty() {
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(label_w, 18.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.label(RichText::new(tr(self.lang, "timeline.markers_row"))
                            .small().color(pal().accent));
                    },
                );
                let (rect, resp) =
                    ui.allocate_exact_size(Vec2::new(lane_w, 18.0), Sense::click());
                let p = ui.painter_at(rect);
                p.rect_filled(rect, CornerRadius::same(RADIUS_SM), pal().panel_2);
                for m in &self.project.timeline.markers {
                    let x = rect.left() + (m.time.value as f32 - scroll) * ppf;
                    if x < rect.left() || x > rect.right() { continue; }
                    let c = egui::pos2(x, rect.center().y);
                    p.add(egui::Shape::convex_polygon(
                        vec![c + Vec2::new(0.0, -6.0), c + Vec2::new(5.0, 0.0),
                             c + Vec2::new(0.0, 6.0), c + Vec2::new(-5.0, 0.0)],
                        pal().accent, Stroke::NONE));
                    if !m.comment.is_empty() {
                        p.text(c + Vec2::new(8.0, 0.0), egui::Align2::LEFT_CENTER,
                            disp(self.lang, &m.comment),
                            egui::FontId::proportional(10.5), pal().text);
                    }
                }
                if resp.clicked() {
                    if let Some(pos) = resp.interact_pointer_pos() {
                        seek = Some((scroll + (pos.x - rect.left()) / ppf)
                            .round().clamp(0.0, total as f32) as i64);
                    }
                }
            });
            ui.add_space(4.0);
        }

        // ---- tracks ----
        for (track_idx, track) in self.project.timeline.tracks.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(label_w, track_h),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.label(RichText::new(disp(self.lang, &track.name)).small().strong());
                        for (letter, field, on, key, show) in [
                            ("L", "locked", track.locked, "timeline.lock", true),
                            ("M", "muted", track.muted, "timeline.mute", track.kind == TrackKind::Audio),
                            ("S", "solo", track.solo, "timeline.solo", track.kind != TrackKind::Adjustment),
                            ("H", "hidden", track.hidden, "timeline.hide", track.kind != TrackKind::Audio),
                        ] {
                            if show {
                                let btn = egui::Button::new(
                                    RichText::new(letter).small().color(
                                        if on { pal().accent } else { pal().muted }))
                                    .small();
                                if ui.add(btn).on_hover_text(tr(self.lang, key)).clicked() {
                                    track_action = Some((track_idx, field));
                                }
                            }
                        }
                    },
                );
                let (rect, resp) =
                    ui.allocate_exact_size(Vec2::new(lane_w, track_h), Sense::click_and_drag());
                lane_rects.push(rect);
                let p = ui.painter_at(rect).with_clip_rect(rect);
                p.rect_filled(rect, CornerRadius::same(RADIUS_SM), pal().panel_2);
                let x_of = |frame: i64| rect.left() + (frame as f32 - scroll) * ppf;
                let frame_at = |x: f32| (scroll + (x - rect.left()) / ppf).round() as i64;
                let mut pos = 0i64;
                // Hit-test data for this lane.
                let mut hit: Option<(usize, i64, i64, i8)> = None;
                for (item_idx, item) in track.items.iter().enumerate() {
                    let d = item.duration_frames();
                    let x0 = x_of(pos);
                    let x1 = x_of(pos + d);
                    match item {
                        TimelineItem::Clip(c) => {
                            let base_fill = if track.kind == TrackKind::Adjustment
                                || track.name.starts_with("A2") {
                                pal().clip_caption
                            } else if track.kind == TrackKind::Audio {
                                pal().clip_audio
                            } else {
                                pal().clip_video
                            };
                            let dim = !c.enabled || track.hidden || track.muted;
                            let fill = if dim {
                                Color32::from_rgba_unmultiplied(
                                    base_fill.r() / 2, base_fill.g() / 2, base_fill.b() / 2, 160)
                            } else { base_fill };
                            let r = egui::Rect::from_min_max(
                                egui::pos2(x0 + 1.0, rect.top() + 3.0),
                                egui::pos2(x1 - 1.0, rect.bottom() - 3.0));
                            if r.right() >= rect.left() && r.left() <= rect.right() {
                                p.rect_filled(r, CornerRadius::same(RADIUS_SM), fill);
                                let selected = self.multi_selected.contains(&(track_idx, item_idx));
                                p.rect_stroke(r, CornerRadius::same(RADIUS_SM),
                                    Stroke::new(if selected { 2.0_f32 } else { 1.0_f32 },
                                        if selected { pal().accent } else { pal().border }),
                                    egui::StrokeKind::Inside);
                                if track.kind == TrackKind::Audio {
                                    if let Some(w) = self.waveforms
                                        .get(&c.source.to_string_lossy().into_owned()) {
                                        let src_start = c.source_range.seconds_start();
                                        let src_dur = c.source_range.seconds_duration();
                                        let total_s = w.duration_ms as f64 / 1000.0;
                                        if total_s > 0.0 && r.width() > 8.0 {
                                            let mid = r.center().y;
                                            let amp = (r.height() / 2.0 - 3.0).max(1.0);
                                            let cols = r.width() as usize;
                                            for col in 0..cols {
                                                let t = src_start + src_dur * col as f64 / cols.max(1) as f64;
                                                let idx = ((t / total_s) * w.peaks.len() as f64) as usize;
                                                let peak = w.peaks
                                                    .get(idx.min(w.peaks.len().saturating_sub(1)))
                                                    .cloned().unwrap_or(0.0);
                                                let x = r.left() + col as f32;
                                                let h = (peak * amp).max(0.5);
                                                p.line_segment(
                                                    [egui::pos2(x, mid - h), egui::pos2(x, mid + h)],
                                                    Stroke::new(1.0_f32,
                                                        Color32::from_rgba_unmultiplied(240, 168, 50, 170)));
                                            }
                                        }
                                    }
                                }
                                if r.width() > 52.0 {
                                    p.text(r.left_center() + Vec2::new(7.0, 0.0),
                                        egui::Align2::LEFT_CENTER,
                                        disp(self.lang, &c.name),
                                        egui::FontId::proportional(11.5), pal().text);
                                }
                                let badge = if !c.enabled { Some("[OFF]") }
                                    else if track.kind == TrackKind::Adjustment { Some("[ADJ]") }
                                    else if c.sequence_ref.is_some() { Some("[SEQ]") }
                                    else if c.mask.is_some() { Some("[MASK]") }
                                    else if c.group.is_some() { Some("[GRP]") }
                                    else { None };
                                if let Some(b) = badge {
                                    if r.width() > 64.0 {
                                        p.text(r.right_center() - Vec2::new(6.0, 0.0),
                                            egui::Align2::RIGHT_CENTER, b,
                                            egui::FontId::monospace(10.0), pal().accent);
                                    }
                                }
                                // Edge handles on selected clip.
                                if selected && r.width() > 24.0 {
                                    for ex in [r.left() + 2.0, r.right() - 2.0] {
                                        p.line_segment(
                                            [egui::pos2(ex, r.top() + 4.0),
                                             egui::pos2(ex, r.bottom() - 4.0)],
                                            Stroke::new(2.0_f32, pal().accent));
                                    }
                                }
                            }
                            if let Some(ptr) = resp.interact_pointer_pos() {
                                if ptr.x >= x0 && ptr.x < x1.max(x0 + 2.0) {
                                    let zone = if ptr.x - x0 < 7.0 { -1 }
                                        else if x1 - ptr.x < 7.0 { 1 } else { 0 };
                                    hit = Some((item_idx, pos, d, zone));
                                }
                            }
                        }
                        TimelineItem::Gap { .. } => {
                            if x1 > rect.left() && x0 < rect.right() && x1 - x0 > 36.0 {
                                p.text(egui::pos2((x0 + x1) / 2.0, rect.center().y),
                                    egui::Align2::CENTER_CENTER,
                                    tr(self.lang, "timeline.gap"),
                                    egui::FontId::proportional(10.0), pal().muted);
                            }
                        }
                        TimelineItem::Transition(_) => {
                            p.line_segment(
                                [egui::pos2(x0, rect.top() + 3.0),
                                 egui::pos2(x0, rect.bottom() - 3.0)],
                                Stroke::new(2.0_f32, pal().accent));
                        }
                    }
                    pos += d;
                }
                // Drag ghost + snap line.
                if let Some(d) = &drag {
                    if let Some(sf) = d.snapped {
                        let sx = x_of(sf);
                        p.line_segment(
                            [egui::pos2(sx, rect.top() - 2.0), egui::pos2(sx, rect.bottom() + 2.0)],
                            Stroke::new(1.5_f32, pal().green));
                    }
                    let ghost_track = if d.zone == 0 && d.mode == 0 {
                        d.target_track
                    } else {
                        d.track
                    };
                    if ghost_track == track_idx {
                        let (g0, g1) = if d.mode == 2 && d.zone == 0 {
                            // Slip: clip stays, source window moves.
                            (d.clip_start, d.clip_start + d.clip_dur)
                        } else if d.zone == 0 {
                            let s = d.clip_start + (d.current_frame - d.start_frame);
                            (s, s + d.clip_dur)
                        } else if d.zone < 0 {
                            (d.current_frame, d.clip_start + d.clip_dur)
                        } else {
                            (d.clip_start, d.current_frame)
                        };
                        let gr = egui::Rect::from_min_max(
                            egui::pos2(x_of(g0), rect.top() + 3.0),
                            egui::pos2(x_of(g1), rect.bottom() - 3.0));
                        // Red ghost: cross-track target cannot accept
                        // (kind mismatch / locked) — core refuses too.
                        let invalid = ghost_track != d.track
                            && self.project.timeline.tracks.get(ghost_track)
                                .map(|tt| {
                                    tt.locked
                                        || tt.kind != self.project.timeline.tracks[d.track].kind
                                })
                                .unwrap_or(true);
                        let ghost_col = if invalid { pal().red } else { pal().accent };
                        p.rect_filled(gr, CornerRadius::same(RADIUS_SM),
                            Color32::from_rgba_unmultiplied(
                                ghost_col.r(), ghost_col.g(), ghost_col.b(), 70));
                        p.rect_stroke(gr, CornerRadius::same(RADIUS_SM),
                            Stroke::new(1.5_f32, ghost_col), egui::StrokeKind::Inside);
                        if d.mode == 2 && d.zone == 0 {
                            let delta = d.current_frame - d.start_frame;
                            p.text(gr.center(), egui::Align2::CENTER_CENTER,
                                format!("slip {delta:+}f"),
                                egui::FontId::monospace(10.5), pal().text);
                        }
                    }
                }
                // Playhead.
                let px = x_of(self.playhead_frame);
                if px >= rect.left() && px <= rect.right() {
                    p.line_segment(
                        [egui::pos2(px, rect.top() - 2.0), egui::pos2(px, rect.bottom() + 2.0)],
                        Stroke::new(2.0_f32, pal().accent));
                }
                // Interaction.
                if resp.drag_started() {
                    if let (Some((item_idx, start, dur, zone)), Some(ptr)) =
                        (hit, resp.interact_pointer_pos()) {
                        if !track.locked {
                            click_select = Some((track_idx, item_idx, shift));
                            drag = Some(DragState {
                                track: track_idx, item: item_idx, zone,
                                start_frame: frame_at(ptr.x),
                                clip_start: start, clip_dur: dur,
                                current_frame: frame_at(ptr.x), snapped: None,
                                target_track: track_idx,
                                mode: self.tl_trim_mode,
                            });
                        }
                    }
                }
                if resp.dragged() {
                    if let Some(ptr) = resp.interact_pointer_pos() {
                        let f = frame_at(ptr.x);
                        match &mut drag {
                            Some(d) if d.track == track_idx => {
                                if alt {
                                    d.current_frame = f;
                                    d.snapped = None;
                                } else if d.zone == 0 {
                                    let cand = d.clip_start + (f - d.start_frame);
                                    let snapped = ali_studio::timeline_edit::snap_frame(
                                        cand, &snap_pts, snap_threshold);
                                    d.snapped = (snapped != cand).then_some(snapped);
                                    d.current_frame = d.start_frame + (snapped - d.clip_start);
                                } else {
                                    let snapped = ali_studio::timeline_edit::snap_frame(
                                        f, &snap_pts, snap_threshold);
                                    d.snapped = (snapped != f).then_some(snapped);
                                    d.current_frame = snapped;
                                }
                            }
                            _ => {
                                // No scrub-seek while a drag is active
                                // (cross-track hover is retargeting).
                                if drag.is_none() {
                                    seek = Some(f.clamp(0, total));
                                }
                            }
                        }
                    }
                }
                if resp.drag_stopped() {
                    if let Some(d) = drag.take() {
                        if d.track == track_idx {
                            commit = Some(d);
                        } else {
                            drag = Some(d);
                        }
                    }
                }
                if resp.clicked() {
                    if let Some(ptr) = resp.interact_pointer_pos() {
                        seek = Some(frame_at(ptr.x).clamp(0, total));
                        if let Some((item_idx, _, _, _)) = hit {
                            click_select = Some((track_idx, item_idx, shift));
                        }
                    }
                }
                if resp.hovered() {
                    let (sd, zd) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta()));
                    if zd != 1.0 {
                        new_zoom = Some(Some((px_per_sec * zd).clamp(1.0, 600.0)));
                    } else if sd.x != 0.0 {
                        scroll = (scroll - sd.x / ppf).clamp(0.0, max_scroll);
                    }
                    if let Some((_, _, _, zone)) = hit {
                        ui.ctx().set_cursor_icon(if zone == 0 {
                            egui::CursorIcon::Grab
                        } else {
                            egui::CursorIcon::ResizeHorizontal
                        });
                    }
                }
            });
            ui.add_space(4.0);
        }

        // ---- horizontal scrollbar ----
        if max_scroll > 0.0 {
            ui.horizontal(|ui| {
                ui.allocate_exact_size(Vec2::new(label_w, 14.0), Sense::hover());
                let mut s = scroll;
                if ui.add_sized([lane_w, 14.0],
                    egui::Slider::new(&mut s, 0.0..=max_scroll).show_value(false)).changed() {
                    scroll = s;
                }
            });
        }

        // ---- apply deferred state ----
        self.tl_lane_rects = lane_rects;
        // Global release fallback: a drag released outside its
        // origin lane still commits (cross-track drop).
        if commit.is_none() && drag.is_some()
            && ui.input(|i| i.pointer.any_released())
        {
            if let Some(ptr) = ui.input(|i| i.pointer.interact_pos()) {
                if self.tl_lane_rects.iter().any(|r| r.contains(ptr)) {
                    commit = drag.take();
                }
            }
        }
        self.tl_scroll_frame = scroll as f64;
        if let Some(z) = new_zoom {
            self.tl_zoom = z;
        }
        self.tl_drag = drag;
        if let Some((t, field)) = track_action {
            self.do_track_toggle(t, field);
        }
        if let Some(f) = seek {
            self.playhead_frame = f;
        }
        if let Some((t, i, shift_click)) = click_select {
            if shift_click {
                if !self.multi_selected.remove(&(t, i)) {
                    self.multi_selected.insert((t, i));
                }
                self.selected_clip = Some((t, i));
            } else {
                // Grouped clips select together.
                let members = ali_studio::timeline_edit::group_members(&self.project, t, i);
                self.multi_selected = members.into_iter().collect();
                self.selected_clip = Some((t, i));
            }
        }
        if let Some(d) = commit {
            self.tl_drag = None;
            self.commit_drag(d);
        }
    }
}
