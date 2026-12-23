//! OpenAI Responses API ingress (`POST /v1/responses`, wave 16).
//!
//! Modern OpenAI clients (the Responses-first SDKs and coding agents)
//! cannot talk to a chat-completions-only gateway. This module
//! translates a Responses request into the gateway's OpenAI chat
//! ingress shape — so routing, failover, hedging exactly-once guards,
//! virtual keys, guardrails, cache and accounting all apply unchanged
//! — and renders the chat outcome back as a Responses object, or as
//! the Responses SSE event sequence when `stream: true`.
//!
//! Supported: string or item-array `input` (`message`, `function_call`,
//! `function_call_output`, `reasoning` items are dropped as unsigned
//! history), `instructions`, function `tools` (flat Responses form),
//! `tool_choice`, `parallel_tool_calls`, `temperature`, `top_p`,
//! `max_output_tokens`, `reasoning.effort`, `text.format`
//! (`text`/`json_object`/`json_schema`), `metadata`, `user`, and
//! multimodal `input_text`/`input_image`/`input_file` content parts.
//!
//! Fail-closed (never silently dropped): `previous_response_id` and
//! `conversation` (the gateway is stateless; resend the full input),
//! hosted/built-in tools (`web_search`, `file_search`, `code_interpreter`,
//! … — they would run on OpenAI's side, there is no local twin),
//! `background: true`, and unknown input item types.
//!
//! Honest cap: streaming replies are rendered as the full Responses
//! event sequence from the completed outcome (the same buffered-SSE
//! contract `Gateway::handle` already gives chat streaming); the
//! events are protocol-shaped and exactly-once, but tokens do not
//! arrive incrementally on this ingress yet. Buffered chat streaming
//! via `handle_streaming` remains the incremental path.

use serde_json::{json, Value};

use crate::errors::GatewayError;

fn invalid(param: &str, message: impl Into<String>) -> GatewayError {
    GatewayError::invalid(param, message)
}

/// Translate a Responses request body into an OpenAI chat-completions
/// body for `Gateway::handle("openai", …)`. The returned body always
/// has `stream: false`; streaming is rendered by [`render_stream`].
pub fn responses_to_chat(body: &Value) -> Result<Value, GatewayError> {
    if !body.is_object() {
        return Err(invalid("body", "request body must be a JSON object"));
    }
    if body.get("previous_response_id").is_some_and(|v| !v.is_null()) {
        return Err(invalid(
            "previous_response_id",
            "previous_response_id is not supported by this stateless gateway; resend the full input",
        ));
    }
    if body.get("conversation").is_some_and(|v| !v.is_null()) {
        return Err(invalid(
            "conversation",
            "conversation is not supported by this stateless gateway; resend the full input",
        ));
    }
    if body["background"].as_bool() == Some(true) {
        return Err(invalid(
            "background",
            "background responses are not supported by this gateway",
        ));
    }
    let model = body["model"]
        .as_str()
        .filter(|m| !m.trim().is_empty())
        .ok_or_else(|| invalid("model", "model is required"))?;
    let mut messages: Vec<Value> = Vec::new();
    if let Some(instructions) = body["instructions"].as_str() {
        if !instructions.is_empty() {
            messages.push(json!({"role": "system", "content": instructions}));
        }
    }
    match &body["input"] {
        Value::String(text) => {
            messages.push(json!({"role": "user", "content": text}));
        }
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                translate_input_item(item, i, &mut messages)?;
            }
        }
        Value::Null => {
            return Err(invalid("input", "input is required"));
        }
        _ => {
            return Err(invalid(
                "input",
                "input must be a string or an array of items",
            ));
        }
    }
    if messages.iter().all(|m| m["role"] == "system") {
        return Err(invalid("input", "input must contain at least one non-system item"));
    }
    let mut chat = json!({
        "model": model,
        "messages": messages,
        "stream": false,
    });
    // Function tools: Responses flat form -> chat nested form.
    if let Some(tools) = body.get("tools").filter(|t| !t.is_null()) {
        let tools = tools
            .as_array()
            .ok_or_else(|| invalid("tools", "tools must be an array"))?;
        let mut out = Vec::new();
        for (i, tool) in tools.iter().enumerate() {
            let ty = tool["type"].as_str().unwrap_or("function");
            if ty != "function" {
                return Err(invalid(
                    &format!("tools[{i}].type"),
                    format!(
                        "hosted tool type {ty:?} has no gateway equivalent; only function tools translate"
                    ),
                ));
            }
            // Accept both the flat Responses form and the nested
            // chat form some clients send.
            let f = tool.get("function").unwrap_or(tool);
            let name = f["name"]
                .as_str()
                .filter(|n| !n.trim().is_empty())
                .ok_or_else(|| invalid(&format!("tools[{i}].name"), "tool name is required"))?;
            let mut function = json!({
                "name": name,
                "parameters": f.get("parameters").cloned().unwrap_or_else(|| json!({"type": "object"})),
            });
            if let Some(d) = f["description"].as_str() {
                function["description"] = json!(d);
            }
            if let Some(strict) = f["strict"].as_bool() {
                function["strict"] = json!(strict);
            }
            out.push(json!({"type": "function", "function": function}));
        }
        if !out.is_empty() {
            chat["tools"] = Value::Array(out);
        }
    }
    if let Some(choice) = body.get("tool_choice").filter(|c| !c.is_null()) {
        chat["tool_choice"] = translate_tool_choice(choice)?;
    }
    if let Some(parallel) = body["parallel_tool_calls"].as_bool() {
        chat["parallel_tool_calls"] = json!(parallel);
    }
    for (from, to) in [
        ("temperature", "temperature"),
        ("top_p", "top_p"),
        ("max_output_tokens", "max_tokens"),
        ("metadata", "metadata"),
        ("user", "user"),
        ("service_tier", "service_tier"),
        ("seed", "seed"),
    ] {
        if let Some(v) = body.get(from).filter(|v| !v.is_null()) {
            chat[to] = v.clone();
        }
    }
    if let Some(effort) = body["reasoning"]["effort"].as_str() {
        chat["reasoning_effort"] = json!(effort);
    }
    if let Some(format) = body["text"].get("format").filter(|f| !f.is_null()) {
        chat["response_format"] = translate_text_format(format)?;
    }
    Ok(chat)
}

fn translate_tool_choice(choice: &Value) -> Result<Value, GatewayError> {
    match choice {
        Value::String(s) => match s.as_str() {
            "auto" | "none" | "required" => Ok(json!(s)),
            other => Err(invalid(
                "tool_choice",
                format!("unsupported tool_choice {other:?}"),
            )),
        },
        Value::Object(_) => {
            let ty = choice["type"].as_str().unwrap_or("");
            match ty {
                "function" => {
                    let name = choice["name"]
                        .as_str()
                        .filter(|n| !n.is_empty())
                        .ok_or_else(|| invalid("tool_choice.name", "tool name is required"))?;
                    Ok(json!({"type": "function", "function": {"name": name}}))
                }
                "allowed_tools" => {
                    let mode = choice["mode"].as_str().unwrap_or("auto");
                    let names: Vec<Value> = choice["tools"]
                        .as_array()
                        .map(|tools| {
                            tools
                                .iter()
                                .filter_map(|t| t["name"].as_str().map(|n| json!(n)))
                                .collect()
                        })
                        .unwrap_or_default();
                    Ok(json!({
                        "type": "allowed_tools",
                        "allowed_tools": {"mode": mode, "tools": names},
                    }))
                }
                other => Err(invalid(
                    "tool_choice.type",
                    format!("hosted tool_choice type {other:?} has no gateway equivalent"),
                )),
            }
        }
        _ => Err(invalid("tool_choice", "tool_choice must be a string or object")),
    }
}

fn translate_text_format(format: &Value) -> Result<Value, GatewayError> {
    match format["type"].as_str() {
        Some("text") | None => Ok(json!({"type": "text"})),
        Some("json_object") => Ok(json!({"type": "json_object"})),
        Some("json_schema") => {
            let schema = format
                .get("schema")
                .filter(|s| s.is_object())
                .ok_or_else(|| invalid("text.format.schema", "json_schema format requires a schema"))?;
            Ok(json!({
                "type": "json_schema",
                "json_schema": {
                    "name": format["name"].as_str().unwrap_or("structured_output"),
                    "schema": schema,
                    "strict": format["strict"].as_bool().unwrap_or(false),
                },
            }))
        }
        Some(other) => Err(invalid(
            "text.format.type",
            format!("unsupported text format type {other:?}"),
        )),
    }
}

fn translate_input_item(
    item: &Value,
    index: usize,
    messages: &mut Vec<Value>,
) -> Result<(), GatewayError> {
    // Bare message objects without a type are common in the wild.
    let ty = item["type"].as_str().unwrap_or("message");
    match ty {
        "message" => {
            let role = item["role"].as_str().unwrap_or("user");
            let role = match role {
                "developer" => "system",
                "system" | "user" | "assistant" => role,
                other => {
                    return Err(invalid(
                        &format!("input[{index}].role"),
                        format!("unsupported message role {other:?}"),
                    ))
                }
            };
            let content = translate_content(&item["content"], index)?;
            messages.push(json!({"role": role, "content": content}));
            Ok(())
        }
        "function_call" => {
            let name = item["name"]
                .as_str()
                .filter(|n| !n.is_empty())
                .ok_or_else(|| invalid(&format!("input[{index}].name"), "function_call name is required"))?;
            let call_id = item["call_id"]
                .as_str()
                .or_else(|| item["id"].as_str())
                .unwrap_or("call_0");
            let arguments = match &item["arguments"] {
                Value::String(s) => s.clone(),
                Value::Object(_) => item["arguments"].to_string(),
                _ => "{}".to_string(),
            };
            // Merge into the previous assistant message when it only
            // carries tool calls (parallel calls arrive as items).
            if let Some(last) = messages.last_mut() {
                if last["role"] == "assistant" && last["tool_calls"].is_array() {
                    if let Some(calls) = last["tool_calls"].as_array_mut() {
                        calls.push(json!({
                            "id": call_id,
                            "type": "function",
                            "function": {"name": name, "arguments": arguments},
                        }));
                        return Ok(());
                    }
                }
            }
            messages.push(json!({
                "role": "assistant",
                "content": "",
                "tool_calls": [{
                    "id": call_id,
                    "type": "function",
                    "function": {"name": name, "arguments": arguments},
                }],
            }));
            Ok(())
        }
        "function_call_output" => {
            let call_id = item["call_id"]
                .as_str()
                .ok_or_else(|| invalid(&format!("input[{index}].call_id"), "function_call_output call_id is required"))?;
            let output = match &item["output"] {
                Value::String(s) => s.clone(),
                Value::Array(parts) => {
                    // Content-part output: keep the text parts.
                    let mut text = String::new();
                    for part in parts {
                        if let Some(t) = part["text"].as_str() {
                            text.push_str(t);
                        }
                    }
                    text
                }
                other => other.to_string(),
            };
            messages.push(json!({
                "role": "tool",
                "tool_call_id": call_id,
                "content": output,
            }));
            Ok(())
        }
        // Unsigned reasoning history cannot be replayed to another
        // provider; dropping it matches the chat ingress treatment
        // of reasoning_content for Anthropic.
        "reasoning" => Ok(()),
        other => Err(invalid(
            &format!("input[{index}].type"),
            format!("unsupported input item type {other:?}"),
        )),
    }
}

fn translate_content(content: &Value, index: usize) -> Result<Value, GatewayError> {
    match content {
        Value::String(s) => Ok(json!(s)),
        Value::Array(parts) => {
            let mut out: Vec<Value> = Vec::new();
            let mut all_text = true;
            let mut text_only = String::new();
            for (j, part) in parts.iter().enumerate() {
                match part["type"].as_str().unwrap_or("input_text") {
                    "input_text" | "output_text" | "text" => {
                        let text = part["text"].as_str().unwrap_or("");
                        text_only.push_str(text);
                        out.push(json!({"type": "text", "text": text}));
                    }
                    "input_image" => {
                        all_text = false;
                        let url = part["image_url"]
                            .as_str()
                            .or_else(|| part["url"].as_str())
                            .ok_or_else(|| {
                                invalid(
                                    &format!("input[{index}].content[{j}].image_url"),
                                    "input_image requires image_url",
                                )
                            })?;
                        let mut image = json!({"url": url});
                        if let Some(detail) = part["detail"].as_str() {
                            image["detail"] = json!(detail);
                        }
                        out.push(json!({"type": "image_url", "image_url": image}));
                    }
                    "input_file" => {
                        all_text = false;
                        if let Some(file_id) = part["file_id"].as_str() {
                            out.push(json!({"type": "file", "file": {"file_id": file_id}}));
                        } else if let Some(file_data) = part["file_data"].as_str() {
                            out.push(json!({"type": "file", "file": {
                                "file_data": file_data,
                                "filename": part["filename"].as_str().unwrap_or("file"),
                            }}));
                        } else {
                            return Err(invalid(
                                &format!("input[{index}].content[{j}]"),
                                "input_file requires file_id or file_data",
                            ));
                        }
                    }
                    "refusal" => {
                        let text = part["refusal"].as_str().unwrap_or("");
                        text_only.push_str(text);
                        out.push(json!({"type": "text", "text": text}));
                    }
                    other => {
                        return Err(invalid(
                            &format!("input[{index}].content[{j}].type"),
                            format!("unsupported content part type {other:?}"),
                        ))
                    }
                }
            }
            if all_text {
                Ok(json!(text_only))
            } else {
                Ok(Value::Array(out))
            }
        }
        Value::Null => Ok(json!("")),
        _ => Err(invalid(
            &format!("input[{index}].content"),
            "content must be a string or an array of parts",
        )),
    }
}

/// Render a chat-completions outcome JSON as a Responses object.
/// `request` is the original Responses body (echoed fields), `id` /
/// `created_at` are minted by the caller.
pub fn chat_to_responses(
    chat: &Value,
    request: &Value,
    id: &str,
    created_at: u64,
) -> Value {
    let choice = &chat["choices"][0];
    let message = &choice["message"];
    let finish = choice["finish_reason"].as_str().unwrap_or("stop");
    let mut output: Vec<Value> = Vec::new();
    if let Some(reasoning) = message["reasoning_content"]
        .as_str()
        .filter(|s| !s.is_empty())
    {
        output.push(json!({
            "id": format!("rs_{created_at}"),
            "type": "reasoning",
            "summary": [{"type": "summary_text", "text": reasoning}],
        }));
    }
    let text = message["content"].as_str().unwrap_or("");
    let refusal = message["refusal"].as_str().filter(|s| !s.is_empty());
    if !text.is_empty() || refusal.is_some() || message["tool_calls"].as_array().is_none_or(|c| c.is_empty()) {
        let mut content: Vec<Value> = Vec::new();
        if !text.is_empty() || refusal.is_none() {
            content.push(json!({
                "type": "output_text",
                "text": text,
                "annotations": [],
            }));
        }
        if let Some(refusal) = refusal {
            content.push(json!({"type": "refusal", "refusal": refusal}));
        }
        output.push(json!({
            "id": format!("msg_{created_at}"),
            "type": "message",
            "status": "completed",
            "role": "assistant",
            "content": content,
        }));
    }
    if let Some(calls) = message["tool_calls"].as_array() {
        for (i, call) in calls.iter().enumerate() {
            output.push(json!({
                "id": format!("fc_{created_at}_{i}"),
                "type": "function_call",
                "status": "completed",
                "call_id": call["id"].as_str().unwrap_or("call_0"),
                "name": call["function"]["name"].as_str().unwrap_or(""),
                "arguments": call["function"]["arguments"].as_str().unwrap_or("{}"),
            }));
        }
    }
    let usage = &chat["usage"];
    let input_tokens = usage["prompt_tokens"].as_u64().unwrap_or(0);
    let output_tokens = usage["completion_tokens"].as_u64().unwrap_or(0);
    let cached = usage["prompt_tokens_details"]["cached_tokens"]
        .as_u64()
        .unwrap_or(0);
    let (status, incomplete) = match finish {
        "length" => (
            "incomplete",
            json!({"reason": "max_output_tokens"}),
        ),
        "content_filter" => ("incomplete", json!({"reason": "content_filter"})),
        _ => ("completed", Value::Null),
    };
    json!({
        "id": id,
        "object": "response",
        "created_at": created_at,
        "status": status,
        "error": null,
        "incomplete_details": incomplete,
        "instructions": request.get("instructions").cloned().unwrap_or(Value::Null),
        "max_output_tokens": request.get("max_output_tokens").cloned().unwrap_or(Value::Null),
        "model": chat["model"].as_str().unwrap_or_else(|| request["model"].as_str().unwrap_or("")),
        "output": output,
        "parallel_tool_calls": request["parallel_tool_calls"].as_bool().unwrap_or(true),
        "previous_response_id": null,
        "reasoning": {"effort": request["reasoning"]["effort"].clone(), "summary": null},
        "store": false,
        "temperature": request.get("temperature").cloned().unwrap_or(Value::Null),
        "text": {"format": request["text"].get("format").cloned().unwrap_or_else(|| json!({"type": "text"}))},
        "tool_choice": request.get("tool_choice").cloned().unwrap_or_else(|| json!("auto")),
        "tools": request.get("tools").cloned().unwrap_or_else(|| json!([])),
        "top_p": request.get("top_p").cloned().unwrap_or(Value::Null),
        "truncation": "disabled",
        "usage": {
            "input_tokens": input_tokens,
            "input_tokens_details": {"cached_tokens": cached},
            "output_tokens": output_tokens,
            "output_tokens_details": {"reasoning_tokens": 0},
            "total_tokens": input_tokens + output_tokens,
        },
        "metadata": request.get("metadata").cloned().unwrap_or_else(|| json!({})),
    })
}

/// Render the Responses SSE event sequence for a completed outcome:
/// `response.created` → per-output-item added/delta/done events →
/// `response.completed`, each exactly once, `sequence_number`
/// strictly increasing.
pub fn render_stream(response: &Value) -> String {
    let mut out = String::new();
    let mut seq: u64 = 0;
    let event = |out: &mut String, seq: &mut u64, name: &str, mut payload: Value| {
        payload["type"] = json!(name);
        payload["sequence_number"] = json!(*seq);
        *seq += 1;
        out.push_str(&format!("event: {name}\ndata: {payload}\n\n"));
    };
    let mut created = response.clone();
    created["status"] = json!("in_progress");
    created["output"] = json!([]);
    event(&mut out, &mut seq, "response.created", json!({"response": created}));
    event(&mut out, &mut seq, "response.in_progress", json!({"response": created}));
    if let Some(items) = response["output"].as_array() {
        for (output_index, item) in items.iter().enumerate() {
            let mut added = item.clone();
            if item["type"] == "message" {
                added["status"] = json!("in_progress");
                added["content"] = json!([]);
            }
            if item["type"] == "function_call" {
                added["status"] = json!("in_progress");
                added["arguments"] = json!("");
            }
            event(
                &mut out,
                &mut seq,
                "response.output_item.added",
                json!({"output_index": output_index, "item": added}),
            );
            match item["type"].as_str() {
                Some("message") => {
                    if let Some(parts) = item["content"].as_array() {
                        for (content_index, part) in parts.iter().enumerate() {
                            let mut part_added = part.clone();
                            if part["type"] == "output_text" {
                                part_added["text"] = json!("");
                            }
                            if part["type"] == "refusal" {
                                part_added["refusal"] = json!("");
                            }
                            event(
                                &mut out,
                                &mut seq,
                                "response.content_part.added",
                                json!({
                                    "item_id": item["id"],
                                    "output_index": output_index,
                                    "content_index": content_index,
                                    "part": part_added,
                                }),
                            );
                            if part["type"] == "output_text" {
                                event(
                                    &mut out,
                                    &mut seq,
                                    "response.output_text.delta",
                                    json!({
                                        "item_id": item["id"],
                                        "output_index": output_index,
                                        "content_index": content_index,
                                        "delta": part["text"],
                                    }),
                                );
                                event(
                                    &mut out,
                                    &mut seq,
                                    "response.output_text.done",
                                    json!({
                                        "item_id": item["id"],
                                        "output_index": output_index,
                                        "content_index": content_index,
                                        "text": part["text"],
                                    }),
                                );
                            } else if part["type"] == "refusal" {
                                event(
                                    &mut out,
                                    &mut seq,
                                    "response.refusal.delta",
                                    json!({
                                        "item_id": item["id"],
                                        "output_index": output_index,
                                        "content_index": content_index,
                                        "delta": part["refusal"],
                                    }),
                                );
                                event(
                                    &mut out,
                                    &mut seq,
                                    "response.refusal.done",
                                    json!({
                                        "item_id": item["id"],
                                        "output_index": output_index,
                                        "content_index": content_index,
                                        "refusal": part["refusal"],
                                    }),
                                );
                            }
                            event(
                                &mut out,
                                &mut seq,
                                "response.content_part.done",
                                json!({
                                    "item_id": item["id"],
                                    "output_index": output_index,
                                    "content_index": content_index,
                                    "part": part,
                                }),
                            );
                        }
                    }
                }
                Some("function_call") => {
                    event(
                        &mut out,
                        &mut seq,
                        "response.function_call_arguments.delta",
                        json!({
                            "item_id": item["id"],
                            "output_index": output_index,
                            "delta": item["arguments"],
                        }),
                    );
                    event(
                        &mut out,
                        &mut seq,
                        "response.function_call_arguments.done",
                        json!({
                            "item_id": item["id"],
                            "output_index": output_index,
                            "arguments": item["arguments"],
                        }),
                    );
                }
                _ => {}
            }
            event(
                &mut out,
                &mut seq,
                "response.output_item.done",
                json!({"output_index": output_index, "item": item}),
            );
        }
    }
    let terminal = if response["status"] == "incomplete" {
        "response.incomplete"
    } else {
        "response.completed"
    };
    event(&mut out, &mut seq, terminal, json!({"response": response}));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translate_items_and_render_stream_sequence() {
        let chat = responses_to_chat(&json!({
            "model": "m1",
            "instructions": "sys",
            "input": [
                {"type": "message", "role": "developer", "content": "dev"},
                {"type": "message", "role": "user", "content": [
                    {"type": "input_text", "text": "hi"},
                    {"type": "input_image", "image_url": "data:image/png;base64,AA=="}
                ]},
                {"type": "reasoning", "summary": []},
                {"type": "function_call", "call_id": "c1", "name": "ping", "arguments": "{}"},
                {"type": "function_call", "call_id": "c2", "name": "pong", "arguments": "{}"},
                {"type": "function_call_output", "call_id": "c1", "output": "ok"}
            ],
            "max_output_tokens": 42,
            "reasoning": {"effort": "high"},
            "text": {"format": {"type": "json_object"}}
        }))
        .unwrap();
        let messages = chat["messages"].as_array().unwrap();
        assert_eq!(messages[0]["content"], "sys");
        assert_eq!(messages[1]["role"], "system");
        assert_eq!(messages[2]["content"][1]["type"], "image_url");
        // Parallel calls merge into one assistant message.
        assert_eq!(messages[3]["tool_calls"].as_array().unwrap().len(), 2);
        assert_eq!(messages[4]["role"], "tool");
        assert_eq!(chat["max_tokens"], 42);
        assert_eq!(chat["reasoning_effort"], "high");
        assert_eq!(chat["response_format"]["type"], "json_object");

        let response = chat_to_responses(
            &json!({
                "model": "m1",
                "choices": [{
                    "message": {"role": "assistant", "content": "done"},
                    "finish_reason": "stop"
                }],
                "usage": {"prompt_tokens": 3, "completion_tokens": 1}
            }),
            &json!({"model": "m1", "input": "hi"}),
            "resp_1",
            100,
        );
        let stream = render_stream(&response);
        let seqs: Vec<u64> = stream
            .lines()
            .filter(|l| l.starts_with("data: "))
            .map(|l| {
                let v: Value = serde_json::from_str(&l[6..]).unwrap();
                v["sequence_number"].as_u64().unwrap()
            })
            .collect();
        assert_eq!(seqs, (0..seqs.len() as u64).collect::<Vec<_>>());
        assert_eq!(stream.matches("event: response.completed").count(), 1);
    }

    #[test]
    fn fail_closed_surfaces() {
        for body in [
            json!({"model": "m", "input": "x", "conversation": "conv_1"}),
            json!({"model": "m", "input": "x", "background": true}),
            json!({"model": "m", "input": [{"type": "web_search_call"}]}),
            json!({"model": "m", "input": "x", "tools": [{"type": "code_interpreter"}]}),
            json!({"input": "x"}),
        ] {
            assert!(responses_to_chat(&body).is_err(), "{body}");
        }
    }
}
