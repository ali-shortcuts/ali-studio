//! Deterministic fixture model: a local mock provider speaking the
//! OpenAI chat-completions shape with tool calls. It is the planner
//! stand-in for this proof: it reads the natural-language request from
//! the conversation, derives a plan (template / preset / script) by
//! keyword rules, then drives the video tools one step at a time,
//! checking each tool result before issuing the next call.
//!
//! It is a scripted state machine, NOT a live website/API model, and
//! proves plumbing (plan -> tools -> render -> monitor), not reasoning
//! quality. The live-brain variant needs Ali's signed-in website model
//! in a browser, which this lane does not have.

use crate::http_util::{read_http_request, write_http_response};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const MODEL: &str = "fixture-model-1";

#[derive(Default)]
pub struct MockState {
    pub sends: AtomicUsize,
    pub timeout_injected: AtomicBool,
    pub log: Mutex<Vec<Value>>,
}

fn tool_call_json(id: &str, name: &str, arguments: Value) -> Value {
    json!({
        "id": id,
        "type": "function",
        "function": {"name": name, "arguments": arguments.to_string()}
    })
}

fn completion_json(content: Option<&str>, tool_calls: Vec<Value>, body_len: usize) -> String {
    let finish = if tool_calls.is_empty() { "stop" } else { "tool_calls" };
    let mut message = json!({"role": "assistant", "content": content});
    if !tool_calls.is_empty() {
        message["tool_calls"] = Value::Array(tool_calls);
    }
    json!({
        "id": "chatcmpl-fixture-wave11-video",
        "object": "chat.completion",
        "created": 1_767_000_000u64,
        "model": MODEL,
        "choices": [{
            "index": 0,
            "message": message,
            "finish_reason": finish
        }],
        "usage": {
            "prompt_tokens": (body_len / 4).max(1),
            "completion_tokens": 24,
            "total_tokens": (body_len / 4).max(1) + 24
        }
    })
    .to_string()
}

/// The plan the fixture planner derives from the request text.
/// Recorded in the mock send log so the evidence shows exactly how the
/// natural-language request was mapped onto real tools/presets.
pub struct DerivedPlan {
    pub template: &'static str,
    pub preset: &'static str,
    pub title: String,
    pub language: &'static str,
    pub script: String,
    pub output_file: &'static str,
    pub keywords: Vec<&'static str>,
}

pub fn derive_plan(request: &str) -> DerivedPlan {
    let text = request.to_ascii_lowercase();
    let mut keywords = Vec::new();
    let has = |kw: &'static str, list: &mut Vec<&'static str>| {
        if text.contains(kw) {
            list.push(kw);
            true
        } else {
            false
        }
    };
    // Format -> real render preset ids from studio_render::all_presets.
    let preset = if has("vertical", &mut keywords) || has("short", &mut keywords)
        || has("reel", &mut keywords)
    {
        "shorts-1080"
    } else if has("square", &mut keywords) {
        "square-1080"
    } else {
        "youtube-720"
    };
    // Intent -> real template kinds from studio_render::all_templates.
    let template = if has("promo", &mut keywords) || has("opening", &mut keywords)
        || has("advert", &mut keywords)
    {
        "promo"
    } else if has("news", &mut keywords) || has("report", &mut keywords) {
        "news"
    } else if has("tutorial", &mut keywords) || has("how to", &mut keywords) {
        "tutorial"
    } else {
        "promo"
    };
    let bakery = has("bakery", &mut keywords);
    let kabul = has("kabul", &mut keywords);
    let friday = has("friday", &mut keywords);
    let subtitles = has("subtitle", &mut keywords);
    let _ = subtitles; // subtitles are always generated from narration
    let (title, script) = if bakery {
        (
            "Bakery Opening Promo".to_string(),
            format!(
                "Fresh bread, baked every morning{}.\n\n\
                 Our new bakery opens{} with warm naan and sweet pastries.\n\n\
                 Come taste the first batch and celebrate with us.",
                if kabul { " in Kabul" } else { "" },
                if friday { " this Friday" } else { " soon" },
            ),
        )
    } else {
        (
            "Opening Promo".to_string(),
            "Something new is opening near you.\n\n\
             Fresh quality, made every day.\n\n\
             Come visit us and celebrate."
                .to_string(),
        )
    };
    DerivedPlan {
        template,
        preset,
        title,
        language: "en",
        script,
        output_file: "bakery-opening-promo.mp4",
        keywords,
    }
}

/// Decide the fixture model's next move from the request + tool results
/// actually present in the conversation. Returns (action label,
/// response body, stall flag for the one timeout injection).
fn mock_decide(state: &MockState, request_body: &Value) -> (String, String, bool) {
    let body_len = request_body.to_string().len();
    let messages = request_body["messages"].as_array().cloned().unwrap_or_default();
    let user_text = messages
        .iter()
        .filter(|m| m["role"].as_str() == Some("user"))
        .filter_map(|m| m["content"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let plan = derive_plan(&user_text);
    let mut results: BTreeMap<String, String> = BTreeMap::new();
    for m in &messages {
        if m["role"].as_str() == Some("tool") {
            if let (Some(id), Some(content)) =
                (m["tool_call_id"].as_str(), m["content"].as_str())
            {
                results.insert(id.to_string(), content.to_string());
            }
        }
    }
    let has = |id: &str| results.contains_key(id);
    let calls = |label: &str, list: Vec<Value>| {
        (label.to_string(), completion_json(None, list, body_len), false)
    };
    let fail = |why: &str| {
        (
            format!("final_failure:{why}"),
            completion_json(Some(&format!("VIDEO_FAILED {why}")), vec![], body_len),
            false,
        )
    };

    if !has("call-plan") {
        return calls(
            "tool:plan_video",
            vec![tool_call_json(
                "call-plan",
                "plan_video",
                json!({
                    "template": plan.template,
                    "preset": plan.preset,
                    "title": plan.title,
                    "language": plan.language,
                    "script": plan.script,
                    "derived_keywords": plan.keywords,
                }),
            )],
        );
    }
    if !results["call-plan"].contains("PLAN_OK")
        || !results["call-plan"].contains(plan.preset)
    {
        return fail("plan_video did not confirm the derived preset");
    }
    if !has("call-voiceover") {
        return calls(
            "tool:plan_voiceover",
            vec![tool_call_json("call-voiceover", "plan_voiceover", json!({}))],
        );
    }
    if !results["call-voiceover"].contains("VOICEOVER_OK") {
        return fail("plan_voiceover did not confirm");
    }
    if !has("call-subtitles") {
        return calls(
            "tool:make_subtitles",
            vec![tool_call_json("call-subtitles", "make_subtitles", json!({}))],
        );
    }
    if !results["call-subtitles"].contains("SUBTITLES_OK") {
        return fail("make_subtitles did not confirm");
    }
    if !has("call-render") {
        return calls(
            "tool:render_video",
            vec![tool_call_json(
                "call-render",
                "render_video",
                json!({"output_file": plan.output_file}),
            )],
        );
    }
    if !results["call-render"].contains("RENDER_OK")
        || !results["call-render"].contains(plan.output_file)
    {
        return fail("render_video did not confirm the MP4");
    }
    if !has("call-probe") {
        if !state.timeout_injected.swap(true, Ordering::SeqCst) {
            // One stall past the gateway upstream timeout, AFTER the
            // expensive render already finished. The agent loop retries
            // the model call; on the retry this branch re-emits the
            // already-dispatched render call id (uncertain-outcome
            // repeat) together with the real next step, probe. The
            // duplicate render must be a cache hit: the MP4 must not
            // be rendered a second time.
            return (
                "timeout_injection_stall".to_string(),
                completion_json(Some("late reply nobody should see"), vec![], body_len),
                true,
            );
        }
        return calls(
            "tool:duplicate_render+probe_after_retry",
            vec![
                tool_call_json(
                    "call-render",
                    "render_video",
                    json!({"output_file": plan.output_file}),
                ),
                tool_call_json("call-probe", "probe_video", json!({})),
            ],
        );
    }
    if !results["call-probe"].contains("PROBE_OK")
        || !results["call-probe"].contains("h264")
    {
        return fail("probe_video did not confirm an h264 MP4");
    }
    if !has("call-delivery") {
        return calls(
            "tool:write_delivery_note",
            vec![tool_call_json(
                "call-delivery",
                "write_delivery_note",
                json!({
                    "summary": format!(
                        "Vertical {} promo rendered to {} with English subtitles; \
                         probe confirmed h264 video, aac audio and a mov_text \
                         subtitle track.",
                        plan.template, plan.output_file
                    )
                }),
            )],
        );
    }
    if !results["call-delivery"].contains("DELIVERY_OK") {
        return fail("write_delivery_note did not confirm");
    }
    (
        "final_text".to_string(),
        completion_json(
            Some(&format!(
                "VIDEO_COMPLETE {} is ready: {} template, {} preset, \
                 English subtitles muxed in, probe-verified h264/aac/mov_text. \
                 Delivery note written.",
                plan.output_file, plan.template, plan.preset
            )),
            vec![],
            body_len,
        ),
        false,
    )
}

pub fn serve_mock_upstream(state: Arc<MockState>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock upstream");
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let state = Arc::clone(&state);
            std::thread::spawn(move || {
                let Some(req) = read_http_request(&mut stream) else { return };
                let send_no = state.sends.fetch_add(1, Ordering::SeqCst) + 1;
                if req.method != "POST" || !req.path.starts_with("/v1/chat/completions") {
                    state.log.lock().unwrap().push(json!({
                        "send": send_no, "action": "unexpected_route",
                        "method": req.method, "path": req.path
                    }));
                    write_http_response(
                        &mut stream,
                        404,
                        "application/json",
                        "{\"error\":{\"message\":\"fixture mock: unknown route\"}}",
                    );
                    return;
                }
                let body: Value = serde_json::from_str(&req.body).unwrap_or(Value::Null);
                let messages = body["messages"].as_array().cloned().unwrap_or_default();
                let tool_result_ids: Vec<String> = messages
                    .iter()
                    .filter(|m| m["role"].as_str() == Some("tool"))
                    .filter_map(|m| m["tool_call_id"].as_str().map(str::to_string))
                    .collect();
                let (action, response, stall) = mock_decide(&state, &body);
                state.log.lock().unwrap().push(json!({
                    "send": send_no,
                    "action": action,
                    "messages_count": messages.len(),
                    "tool_result_ids_seen": tool_result_ids,
                    "tools_offered": body["tools"].as_array().map(|t| t.len()).unwrap_or(0),
                    "model_requested": body["model"].as_str().unwrap_or("")
                }));
                if stall {
                    // Gateway upstream timeout is 800 ms; stall well past it.
                    std::thread::sleep(Duration::from_millis(2_500));
                }
                write_http_response(&mut stream, 200, "application/json", &response);
            });
        }
    });
    format!("http://{addr}")
}
