//! Studio API surface for the web UI / agent (wave 11, lane 2).
//!
//! These are pure request/response functions over the native studio
//! state -- no HTTP here. The integration lane wires them to routes
//! (see `docs/studio-wave11.md` for the endpoint map) behind the
//! existing admin-token gate; this module owns validation and the
//! exact JSON shapes so the frontend and backend cannot drift.

use crate::studio_assets::{AssetKind, AssetLibrary, AssetSearch, AssetSort};
use crate::studio_gallery::gallery_json;
use crate::studio_queue::StudioQueue;
use crate::studio_render::{all_presets, apply_template_by_id, preflight_render,
    template_by_id, JobStatus, RenderJob, RenderOptions};
use crate::studio_tts::tts_status;
use serde_json::{json, Value};

/// `GET /admin/studio/templates?query=&category=`
pub fn templates_response(query: &str, category: Option<&str>) -> Value {
    gallery_json(query, category)
}

/// `GET /admin/studio/caption-styles` (wave 12)
pub fn caption_styles_response() -> Value {
    json!({
        "version": 1,
        "count": crate::studio_subtitle::all_caption_styles().len(),
        "styles": crate::studio_subtitle::all_caption_styles(),
    })
}

/// `GET /admin/studio/presets`
pub fn presets_response() -> Value {
    json!({ "version": 1, "presets": all_presets() })
}

/// `GET /admin/studio/tts`
pub fn tts_response() -> Value {
    json!({ "version": 1, "tts": tts_status() })
}

fn parse_kind(raw: Option<&str>) -> Result<Option<AssetKind>, String> {
    match raw.map(|s| s.trim().to_lowercase()).as_deref() {
        None | Some("") => Ok(None),
        Some("video") => Ok(Some(AssetKind::Video)),
        Some("audio") => Ok(Some(AssetKind::Audio)),
        Some("image") => Ok(Some(AssetKind::Image)),
        Some("subtitle") => Ok(Some(AssetKind::Subtitle)),
        Some("font") => Ok(Some(AssetKind::Font)),
        Some("other") => Ok(Some(AssetKind::Other)),
        Some(other) => Err(format!("unknown asset kind: {other}")),
    }
}

/// `GET /admin/studio/assets?query=&kind=&tag=`
pub fn assets_response(
    library: &AssetLibrary,
    query: &str,
    kind: Option<&str>,
    tag: Option<&str>,
) -> Result<Value, String> {
    Ok(library.list_json(query, parse_kind(kind)?, tag))
}

/// `GET /admin/studio/jobs` -- the pollable batch state.
pub fn jobs_response(queue: &StudioQueue) -> Value {
    queue.snapshot_json()
}

/// `GET /admin/studio/jobs/{id}`
pub fn job_response(queue: &StudioQueue, id: &str) -> Result<Value, String> {
    queue
        .job_snapshot_json(id)
        .ok_or_else(|| format!("unknown job: {id}"))
}

/// `POST /admin/studio/jobs` body:
/// ```json
/// {
///   "id": "optional-job-id",
///   "project_name": "my video",
///   "template_id": "news",
///   "preset_id": "youtube-720",
///   "output_path": "/path/to/out.mp4",
///   "priority": 0,
///   "burn_captions": true
/// }
/// ```
/// `preset_id` defaults to the template's preset (or youtube-720).
/// Returns the created job snapshot.
pub fn enqueue_job_request(queue: &mut StudioQueue, body: &Value) -> Result<Value, String> {
    let project_name = body["project_name"]
        .as_str()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .ok_or("project_name is required")?
        .to_string();
    let output_path = body["output_path"]
        .as_str()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .ok_or("output_path is required")?
        .to_string();
    if !output_path.to_lowercase().ends_with(".mp4") {
        return Err(format!("output_path must end in .mp4: {output_path}"));
    }
    let template_id = body["template_id"]
        .as_str()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let template = match &template_id {
        Some(id) => Some(
            template_by_id(id).ok_or_else(|| format!("unknown template: {id}"))?,
        ),
        None => None,
    };
    let preset_id = body["preset_id"]
        .as_str()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| template.as_ref().map(|t| t.default_preset_id.to_string()))
        .unwrap_or_else(|| "youtube-720".to_string());
    let priority = body["priority"].as_i64().unwrap_or(0);
    if !(-100..=100).contains(&priority) {
        return Err(format!("priority {priority} out of range -100..=100"));
    }
    let burn_captions = body["burn_captions"].as_bool().unwrap_or(true);
    // Caption style: explicit body value, else the template's
    // suggested style, else classic. Unknown ids are refused.
    let caption_style_id = body["caption_style_id"]
        .as_str()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| template.as_ref().map(|t| t.caption_style_id.to_string()))
        .unwrap_or_else(|| "classic".to_string());
    if crate::studio_subtitle::caption_style_by_id(&caption_style_id).is_none() {
        return Err(format!("unknown caption style: {caption_style_id}"));
    }
    let max_attempts = body["max_attempts"].as_u64().unwrap_or(1);
    if !(1..=5).contains(&max_attempts) {
        return Err(format!("max_attempts {max_attempts} out of range 1..=5"));
    }
    let music_bed_id = body["music_bed_id"]
        .as_str()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("none"));
    if let Some(id) = &music_bed_id {
        if crate::studio_native::MusicBed::from_id(id).is_none() {
            return Err(format!("unknown music bed: {id}"));
        }
    }
    let id = body["id"]
        .as_str()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| queue.generate_id());
    let job = RenderJob {
        id: id.clone(),
        project_name,
        preset_id,
        output_path,
        priority: priority as i32,
        status: JobStatus::Queued,
    };
    queue.enqueue_with_render_options(job, template_id, burn_captions,
        &caption_style_id, max_attempts as u32, music_bed_id.as_deref())?;
    job_response(queue, &id)
}

/// `POST /admin/studio/jobs/{id}/cancel` and `.../retry`
/// (wave 12 adds `remove`; priority via `job_priority_request`).
pub fn job_action_request(
    queue: &mut StudioQueue,
    id: &str,
    action: &str,
) -> Result<Value, String> {
    match action {
        "cancel" => queue.cancel(id)?,
        "retry" => queue.retry(id)?,
        "remove" => {
            queue.remove_job(id)?;
            return Ok(json!({ "version": 1, "removed": id }));
        }
        other => return Err(format!("unknown job action: {other}")),
    }
    job_response(queue, id)
}

/// `POST /admin/studio/jobs/{id}/priority` body `{ "priority": 10 }`.
pub fn job_priority_request(queue: &mut StudioQueue, id: &str, body: &Value) -> Result<Value, String> {
    let priority = body["priority"].as_i64().ok_or("priority is required")?;
    queue.set_priority(id, priority as i32)?;
    job_response(queue, id)
}

/// `POST /admin/studio/jobs/{action}` queue-level actions (wave 12):
/// pause | resume | cancel-queued | retry-finished | clear-finished.
pub fn queue_action_request(queue: &mut StudioQueue, action: &str) -> Result<Value, String> {
    let affected = match action {
        "pause" => { queue.pause(); 0 }
        "resume" => { queue.resume(); 0 }
        "cancel-queued" => queue.cancel_all_queued(),
        "retry-finished" => queue.retry_all_finished(),
        "clear-finished" => queue.clear_finished(),
        other => return Err(format!("unknown queue action: {other}")),
    };
    let mut snap = queue.snapshot_json();
    snap["affected"] = json!(affected);
    Ok(snap)
}

/// `POST /admin/studio/assets/search` (wave 12): body is an
/// `AssetSearch` JSON object (`query` supports `tag:`/`kind:`/`ext:`
/// tokens; `sort` is name|newest|oldest|largest|smallest|path).
pub fn assets_search_response(library: &AssetLibrary, body: &Value) -> Result<Value, String> {
    let mut search: AssetSearch = serde_json::from_value(body.clone())
        .map_err(|e| format!("invalid asset search: {e}"))?;
    if let Some(sort) = body["sort"].as_str() {
        search.sort = AssetSort::from_id(sort)
            .ok_or_else(|| format!("unknown asset sort: {sort}"))?;
    }
    let (total, page) = library.search_advanced(&search)?;
    Ok(json!({
        "version": 1,
        "total_matches": total,
        "count": page.len(),
        "offset": search.offset,
        "limit": search.limit,
        "assets": page,
        "stats": library.stats_json(),
    }))
}

/// `POST /admin/studio/assets/tags/rename` `{old,new}` and
/// `.../tags/delete` `{tag}` (wave 12).
pub fn asset_tag_request(library: &mut AssetLibrary, action: &str, body: &Value) -> Result<Value, String> {
    let changed = match action {
        "rename" => {
            let old = body["old"].as_str().ok_or("old is required")?;
            let new = body["new"].as_str().ok_or("new is required")?;
            library.rename_tag(old, new)?
        }
        "delete" => {
            let tag = body["tag"].as_str().ok_or("tag is required")?;
            library.delete_tag(tag)?
        }
        other => return Err(format!("unknown asset tag action: {other}")),
    };
    Ok(json!({
        "version": 1,
        "changed_assets": changed,
        "tag_counts": library.stats_json()["tag_counts"],
    }))
}


/// `GET /admin/studio/music-beds` (wave 13): native synthesized beds.
pub fn music_beds_response() -> Value {
    json!({
        "version": 1,
        "count": crate::studio_native::MusicBed::all().len(),
        "beds": crate::studio_native::MusicBed::all().iter().map(|b| json!({
            "id": b.id(), "label": b.label(), "native": true,
        })).collect::<Vec<_>>(),
        "note": "synthesized chord pads generated natively; not recorded music.                  A sourced Music track in the project is ducked the same way.",
    })
}

/// `GET /admin/studio/poster-variants` (wave 13)
pub fn poster_variants_response() -> Value {
    json!({
        "version": 1,
        "count": crate::studio_poster::all_poster_variants().len(),
        "variants": crate::studio_poster::all_poster_variants(),
    })
}

/// `POST /admin/studio/posters` (wave 13) body:
/// `{ "video_path": "...", "out_dir": "...", "stem": "my-video",
///    "title": "Watch this", "variants": ["wide-1280"],
///    "candidates": 7 }`
/// Scores candidate frames natively, renders posters via ffmpeg.
pub fn poster_request(body: &Value) -> Result<Value, String> {
    let video = body["video_path"].as_str().map(|s| s.trim())
        .filter(|s| !s.is_empty()).ok_or("video_path is required")?;
    let out_dir = body["out_dir"].as_str().map(|s| s.trim())
        .filter(|s| !s.is_empty()).ok_or("out_dir is required")?;
    let stem = body["stem"].as_str().map(|s| s.trim())
        .filter(|s| !s.is_empty()).unwrap_or("poster");
    if stem.contains('/') || stem.contains('\\') || stem.contains("..") {
        return Err(format!("invalid stem: {stem}"));
    }
    let title = body["title"].as_str().unwrap_or("");
    let variants: Vec<String> = body["variants"].as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();
    for id in &variants {
        if crate::studio_poster::poster_variant_by_id(id).is_none() {
            return Err(format!("unknown poster variant: {id}"));
        }
    }
    let candidates = body["candidates"].as_u64().unwrap_or(7);
    if !(1..=15).contains(&candidates) {
        return Err(format!("candidates {candidates} out of range 1..=15"));
    }
    let variant_refs: Vec<&str> = variants.iter().map(|s| s.as_str()).collect();
    let report = crate::studio_poster::generate_posters(
        std::path::Path::new(video), std::path::Path::new(out_dir),
        stem, title, &variant_refs, candidates as usize)?;
    Ok(json!({ "version": 1, "poster": report }))
}

/// `POST /admin/studio/preflight` (wave 13) body:
/// `{ "template_id": "news", "script": "...", "preset_id": "shorts-540",
///    "output_path": "out.mp4", "caption_style_id": "karaoke-pop",
///    "music_bed_id": "calm-pad" }`
/// Reports every late render failure up front; renders nothing.
pub fn preflight_request(body: &Value) -> Result<Value, String> {
    let template_id = body["template_id"].as_str().map(|s| s.trim())
        .filter(|s| !s.is_empty()).ok_or("template_id is required")?;
    let script = body["script"].as_str().unwrap_or("");
    let project = apply_template_by_id(template_id, "preflight", "en", script)?;
    let preset_id = body["preset_id"].as_str().map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| template_by_id(template_id)
            .map(|t| t.default_preset_id.to_string())
            .unwrap_or_else(|| "youtube-720".to_string()));
    let output = body["output_path"].as_str().unwrap_or("out.mp4");
    let options = RenderOptions {
        caption_style_id: body["caption_style_id"].as_str()
            .map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
            .unwrap_or_else(|| template_by_id(template_id)
                .map(|t| t.caption_style_id.to_string())
                .unwrap_or_else(|| "classic".to_string())),
        music_bed_id: body["music_bed_id"].as_str()
            .map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
        music_gain_db: body["music_gain_db"].as_f64().unwrap_or(-14.0),
        duck_db: body["duck_db"].as_f64().unwrap_or(9.0),
        ..RenderOptions::default()
    };
    let report = preflight_render(&project, &preset_id, &options,
        std::path::Path::new(output));
    Ok(json!({ "version": 1, "preflight": report }))
}

fn overrides_from_body(body: &Value) -> crate::studio_request::RequestOverrides {
    let text = |k: &str| body[k].as_str()
        .map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    crate::studio_request::RequestOverrides {
        title: text("title"),
        script: text("script"),
        language: text("language"),
        template_id: text("template_id"),
        preset_id: text("preset_id"),
        caption_style_id: text("caption_style_id"),
        music_bed_id: text("music_bed_id"),
        burn_captions: body["burn_captions"].as_bool(),
    }
}

/// `POST /admin/studio/plan` (wave 14) body:
/// `{ "request": "make a 20 second vertical workout video with
/// karaoke captions and bright music. Script: ...",
///    "output_path": "out/demo.mp4" }`
/// Natural request -> full plan (template/preset/captions/music/
/// project/scenes) with a reason per decision, plus preflight.
/// Renders nothing. Optional override fields (`template_id`,
/// `preset_id`, `caption_style_id`, `music_bed_id`, `script`,
/// `title`, `burn_captions`) always win over inference.
pub fn request_plan_request(body: &Value) -> Result<Value, String> {
    let request = body["request"].as_str().map(|s| s.trim())
        .filter(|s| !s.is_empty()).ok_or("request is required")?;
    let plan = crate::studio_request::plan_from_request(
        request, &overrides_from_body(body))?;
    let output = body["output_path"].as_str().map(|s| s.trim())
        .filter(|s| !s.is_empty()).unwrap_or("out.mp4");
    let preflight = preflight_render(
        &plan.project, &plan.preset_id, &plan.render_options,
        std::path::Path::new(output));
    Ok(json!({ "version": 1, "plan": plan, "preflight": preflight }))
}

/// `POST /admin/studio/plan/enqueue` (wave 14): plan from a natural
/// request and enqueue it in one call. Body is the plan body plus
/// required `output_path` (`.mp4`), optional `priority` /
/// `max_attempts` / `id`. Returns `{plan, job}`; the caller keeps
/// `plan.project` for the queue runner's resolver (the queue stores
/// render choices, not projects).
pub fn enqueue_plan_request(queue: &mut StudioQueue, body: &Value) -> Result<Value, String> {
    let output_path = body["output_path"].as_str().map(|s| s.trim())
        .filter(|s| !s.is_empty()).ok_or("output_path is required")?;
    if !output_path.to_lowercase().ends_with(".mp4") {
        return Err(format!("output_path must end in .mp4: {output_path}"));
    }
    let planned = request_plan_request(body)?;
    let plan = &planned["plan"];
    let priority = body["priority"].as_i64().unwrap_or(0);
    if !(-100..=100).contains(&priority) {
        return Err(format!("priority {priority} out of range -100..=100"));
    }
    let max_attempts = body["max_attempts"].as_u64().unwrap_or(1);
    if !(1..=5).contains(&max_attempts) {
        return Err(format!("max_attempts {max_attempts} out of range 1..=5"));
    }
    let id = body["id"].as_str().map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty()).unwrap_or_else(|| queue.generate_id());
    let job = RenderJob {
        id: id.clone(),
        project_name: plan["project_name"].as_str().unwrap_or("Studio video").to_string(),
        preset_id: plan["preset_id"].as_str().unwrap_or("youtube-720").to_string(),
        output_path: output_path.to_string(),
        priority: priority as i32,
        status: JobStatus::Queued,
    };
    queue.enqueue_with_render_options(
        job,
        plan["template_id"].as_str().map(|s| s.to_string()),
        plan["burn_captions"].as_bool().unwrap_or(true),
        plan["caption_style_id"].as_str().unwrap_or("classic"),
        max_attempts as u32,
        plan["music_bed_id"].as_str(),
    )?;
    Ok(json!({
        "version": 1,
        "plan": planned["plan"],
        "preflight": planned["preflight"],
        "job": job_response(queue, &id)?,
    }))
}

/// `POST /admin/studio/assets/ingest` body:
/// `{ "path": "/path/to/file.mp4", "tags": ["news"] }`
/// Returns the ingest outcome (deduplicated flag included).
pub fn ingest_asset_request(
    library: &mut AssetLibrary,
    body: &Value,
) -> Result<Value, String> {
    let path = body["path"]
        .as_str()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .ok_or("path is required")?;
    let tags: Vec<String> = body["tags"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|t| t.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let outcome = library.ingest_file(std::path::Path::new(path), &tags)?;
    Ok(json!({
        "version": 1,
        "deduplicated": outcome.deduplicated,
        "asset": outcome.asset,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enqueue_request_validates_and_defaults_preset() {
        let mut q = StudioQueue::new();
        // Template supplies the default preset.
        let created = enqueue_job_request(
            &mut q,
            &json!({
                "project_name": "demo",
                "template_id": "promo",
                "output_path": "out/demo.mp4"
            }),
        )
        .unwrap();
        assert_eq!(created["preset_id"], "shorts-1080");
        assert_eq!(created["status"], "queued");
        assert_eq!(created["burn_captions"], true);
        assert!(created["id"].as_str().unwrap().starts_with("job-"));

        assert!(enqueue_job_request(&mut q, &json!({"output_path": "x.mp4"})).is_err());
        assert!(enqueue_job_request(
            &mut q,
            &json!({"project_name": "x", "output_path": "x.mov"})
        )
        .is_err());
        assert!(enqueue_job_request(
            &mut q,
            &json!({"project_name": "x", "output_path": "x.mp4", "template_id": "nope"})
        )
        .is_err());
        assert!(enqueue_job_request(
            &mut q,
            &json!({"project_name": "x", "output_path": "x.mp4", "preset_id": "nope"})
        )
        .is_err());
        assert!(enqueue_job_request(
            &mut q,
            &json!({"project_name": "x", "output_path": "y.mp4", "priority": 999})
        )
        .is_err());

        let id = created["id"].as_str().unwrap().to_string();
        let cancelled = job_action_request(&mut q, &id, "cancel").unwrap();
        assert_eq!(cancelled["status"], "cancelled");
        let retried = job_action_request(&mut q, &id, "retry").unwrap();
        assert_eq!(retried["status"], "queued");
        assert!(job_action_request(&mut q, &id, "explode").is_err());
        assert!(job_response(&q, "nope").is_err());
        assert_eq!(jobs_response(&q)["counts"]["total"], 1);
    }

    #[test]
    fn catalogue_responses_have_stable_shapes() {
        let templates = templates_response("", None);
        assert_eq!(templates["count"], 28);
        let presets = presets_response();
        assert_eq!(presets["presets"].as_array().unwrap().len(), 13);
        let tts = tts_response();
        assert!(tts["tts"]["provider_label"].is_string());
        assert!(tts["tts"]["engines"].as_array().unwrap().len() >= 5);
        let lib = AssetLibrary::default();
        assert!(assets_response(&lib, "", Some("video"), None).is_ok());
        assert!(assets_response(&lib, "", Some("banana"), None).is_err());
    }

    #[test]
    fn wave12_caption_queue_and_asset_actions() {
        let styles = caption_styles_response();
        assert_eq!(styles["count"], 14);
        assert!(styles["styles"].as_array().unwrap().iter()
            .any(|s| s["id"] == "bold-yellow" && s["position"] == "bottom-center"));
        let mut q = StudioQueue::new();
        // Template supplies caption style; explicit style + attempts win.
        let created = enqueue_job_request(&mut q, &json!({
            "project_name": "demo", "template_id": "cooking-recipe",
            "output_path": "out/demo.mp4", "max_attempts": 3
        })).unwrap();
        assert_eq!(created["caption_style_id"], "boxed-news");
        assert_eq!(created["max_attempts"], 3);
        assert_eq!(created["preset_id"], "portrait-4x5");
        assert!(enqueue_job_request(&mut q, &json!({
            "project_name": "x", "output_path": "x.mp4", "caption_style_id": "nope"
        })).is_err());
        assert!(enqueue_job_request(&mut q, &json!({
            "project_name": "x", "output_path": "y.mp4", "max_attempts": 9
        })).is_err());
        let id = created["id"].as_str().unwrap().to_string();
        let prio = job_priority_request(&mut q, &id, &json!({"priority": 20})).unwrap();
        assert_eq!(prio["priority"], 20);
        assert!(job_priority_request(&mut q, &id, &json!({})).is_err());
        let paused = queue_action_request(&mut q, "pause").unwrap();
        assert_eq!(paused["paused"], true);
        queue_action_request(&mut q, "resume").unwrap();
        let cancelled = queue_action_request(&mut q, "cancel-queued").unwrap();
        assert_eq!(cancelled["affected"], 1);
        let removed = job_action_request(&mut q, &id, "remove").unwrap();
        assert_eq!(removed["removed"], id);
        assert!(queue_action_request(&mut q, "explode").is_err());
        // Asset search/tag API over an in-memory library.
        let mut lib = AssetLibrary::default();
        lib.assets.push(crate::studio_assets::Asset {
            path: "/lib/a.mp4".into(), name: "a.mp4".into(),
            kind: AssetKind::Video, extension: "mp4".into(), size_bytes: 10,
            hash_sha256: "ab".into(), tags: vec!["news".into()], added_unix: 5,
        });
        let found = assets_search_response(&lib, &json!({"query": "tag:news", "sort": "largest"})).unwrap();
        assert_eq!(found["total_matches"], 1);
        assert_eq!(found["stats"]["by_kind"]["video"]["count"], 1);
        assert!(assets_search_response(&lib, &json!({"sort": "random"})).is_err());
        let renamed = asset_tag_request(&mut lib, "rename", &json!({"old": "news", "new": "report"})).unwrap();
        assert_eq!(renamed["changed_assets"], 1);
        assert_eq!(lib.assets[0].tags, vec!["report".to_string()]);
        assert!(asset_tag_request(&mut lib, "explode", &json!({})).is_err());
    }
    #[test]
    fn wave14_plan_and_enqueue_from_natural_request() {
        let planned = request_plan_request(&json!({
            "request": "Make a 20 second vertical workout video with karaoke captions \
                        and bright music. Script: Warm up gently and breathe in. \
                        Now ten slow squats, back straight.",
            "output_path": "out/demo.mp4"
        })).unwrap();
        assert_eq!(planned["plan"]["template_id"], "fitness-workout");
        assert_eq!(planned["plan"]["caption_style_id"], "karaoke-pop");
        assert_eq!(planned["plan"]["music_bed_id"], "bright-pad");
        assert!(planned["plan"]["project"]["scenes"].as_array().unwrap().len() >= 3);
        assert!(planned["preflight"]["errors"].as_array().unwrap().iter()
            .all(|e| e.as_str().unwrap().contains("ffmpeg")), "{planned}");
        assert!(request_plan_request(&json!({})).is_err());
        // Enqueue in one call: music bed survives into the job.
        let mut q = StudioQueue::new();
        let out = enqueue_plan_request(&mut q, &json!({
            "request": "Quick draft shorts promo for our bakery opening with big \
                        yellow captions and calm music. Script: Fresh bread every \
                        morning. Come and taste it today.",
            "output_path": "out/bakery.mp4", "max_attempts": 2
        })).unwrap();
        assert_eq!(out["job"]["status"], "queued");
        assert_eq!(out["job"]["preset_id"], "shorts-540");
        assert_eq!(out["job"]["caption_style_id"], "bold-yellow");
        assert_eq!(out["job"]["music_bed_id"], "calm-pad");
        assert_eq!(out["job"]["max_attempts"], 2);
        assert!(enqueue_plan_request(&mut q, &json!({
            "request": "a video about something nice today",
            "output_path": "out/x.mov" })).is_err());
        // Plain enqueue also honours (and validates) music_bed_id.
        let created = enqueue_job_request(&mut q, &json!({
            "project_name": "demo", "template_id": "promo",
            "output_path": "out/demo.mp4", "music_bed_id": "deep-pad"
        })).unwrap();
        assert_eq!(created["music_bed_id"], "deep-pad");
        assert!(enqueue_job_request(&mut q, &json!({
            "project_name": "x", "output_path": "x.mp4",
            "music_bed_id": "orchestra" })).is_err());
    }

    #[test]
    fn plain_language_plan_and_enqueue() {
        // Wave 21 UI #9 exact repro through the API shapes the UI
        // calls: no script:, no about-clause — must plan and queue.
        let planned = request_plan_request(&json!({
            "request": "Make a 20 second vertical workout video with captions",
            "output_path": "out/workout.mp4"
        })).unwrap();
        assert_eq!(planned["plan"]["template_id"], "fitness-workout");
        assert_eq!(planned["plan"]["script_source"], "derived-from-request");
        assert!(planned["plan"]["warnings"].as_array().unwrap().iter()
            .any(|w| w.as_str().unwrap().contains("derived from your request")));
        let mut q = StudioQueue::new();
        let out = enqueue_plan_request(&mut q, &json!({
            "request": "Make a 20 second vertical workout video with captions",
            "output_path": "out/workout.mp4"
        })).unwrap();
        assert_eq!(out["job"]["status"], "queued");
        assert_eq!(q.snapshot_json()["counts"]["total"], 1);
    }

    #[test]
    fn wave13_music_poster_preflight_api() {
        let beds = music_beds_response();
        assert_eq!(beds["count"], 3);
        assert!(beds["beds"].as_array().unwrap().iter()
            .any(|b| b["id"] == "calm-pad" && b["native"] == true));
        assert_eq!(poster_variants_response()["count"], 3);
        // Poster request validation (no rendering on bad input).
        assert!(poster_request(&json!({})).is_err());
        assert!(poster_request(&json!({
            "video_path": "/nonexistent.mp4", "out_dir": "out",
            "variants": ["nope"] })).is_err());
        assert!(poster_request(&json!({
            "video_path": "/nonexistent.mp4", "out_dir": "out",
            "stem": "../evil" })).is_err());
        assert!(poster_request(&json!({
            "video_path": "/nonexistent.mp4", "out_dir": "out",
            "candidates": 99 })).is_err());
        // Preflight: good request ok (modulo ffmpeg presence), bad
        // style/bed reported as errors, unknown template refused.
        let good = preflight_request(&json!({
            "template_id": "fitness-workout",
            "script": "Warm up gently. Then ten squats, slowly and safely.",
            "preset_id": "shorts-540", "output_path": "out/demo.mp4",
            "music_bed_id": "bright-pad" })).unwrap();
        assert!(good["preflight"]["errors"].as_array().unwrap().iter()
            .all(|e| e.as_str().unwrap().contains("ffmpeg")), "{good}");
        assert!(good["preflight"]["cue_quality"]["grade"].is_string());
        let bad = preflight_request(&json!({
            "template_id": "news", "script": "Hello.",
            "caption_style_id": "nope", "music_bed_id": "orchestra",
            "output_path": "out.mov" })).unwrap();
        assert_eq!(bad["preflight"]["ok"], false);
        assert!(bad["preflight"]["errors"].as_array().unwrap().len() >= 3);
        assert!(preflight_request(&json!({"template_id": "nope"})).is_err());
        assert!(preflight_request(&json!({})).is_err());
    }
}
