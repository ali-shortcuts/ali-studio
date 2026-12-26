//! Wave 21 ext-crate wiring: agent-ext-web / agent-ext-data /
//! agent-ext-ops exposed as read-only agent tools on every surface
//! (MCP tools/list+call, `unified agent tools|tool`, repl --tools,
//! POST /admin/tools/run). One strict dispatcher so no surface can
//! drift: unknown keys, wrong types and oversized inputs are
//! errors, never silent defaults. Nothing here fetches a URL,
//! writes a file, or executes code; callers own I/O. Secret-scan
//! findings are the crate's redacted form only.

use serde_json::{json, Value};

pub(crate) const EXT_TOOL_NAMES: &[&str] = &[
    "web_extract",
    "web_markdown",
    "web_robots_check",
    "web_crawl_plan",
    "web_sitemap_parse",
    "data_extract",
    "data_report",
    "ops_secret_scan",
    "ops_inventory",
    "ops_eval_score",
];

pub(crate) fn is_ext_tool(name: &str) -> bool {
    EXT_TOOL_NAMES.contains(&name)
}

const MAX_TEXT_BYTES: usize = 1_048_576;

fn args<'a>(name: &str, a: &'a Value, allowed: &[&str])
    -> Result<&'a serde_json::Map<String, Value>, String>
{
    let obj = match a {
        Value::Object(o) => o,
        _ => return Err(format!(
            "invalid arguments for {name}: arguments must be an object")),
    };
    for key in obj.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!(
                "invalid arguments for {name}: unknown argument '{}'",
                crate::mcp_hygiene::bounded_echo(key)));
        }
    }
    Ok(obj)
}

fn req_text(name: &str, obj: &serde_json::Map<String, Value>, key: &str)
    -> Result<String, String>
{
    match obj.get(key) {
        Some(Value::String(s)) if !s.is_empty() && s.len() <= MAX_TEXT_BYTES =>
            Ok(s.clone()),
        _ => Err(format!(
            "invalid arguments for {name}: '{key}' must be a string of 1..={MAX_TEXT_BYTES} bytes")),
    }
}

fn opt_text(name: &str, obj: &serde_json::Map<String, Value>, key: &str,
            max: usize) -> Result<Option<String>, String>
{
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.chars().count() <= max => Ok(Some(s.clone())),
        _ => Err(format!(
            "invalid arguments for {name}: '{key}' must be a string of at most {max} characters")),
    }
}

fn opt_int(name: &str, obj: &serde_json::Map<String, Value>, key: &str,
           lo: u64, hi: u64, default: u64) -> Result<u64, String>
{
    match obj.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v.as_u64().filter(|n| (lo..=hi).contains(n)).ok_or_else(|| format!(
            "invalid arguments for {name}: '{key}' must be an integer {lo}..={hi}")),
    }
}

fn truncate(s: &str, max_chars: usize) -> (String, bool) {
    if s.chars().count() <= max_chars {
        (s.to_string(), false)
    } else {
        (s.chars().take(max_chars).collect(), true)
    }
}

pub(crate) fn ext_tool_defs() -> Vec<Value> {
    let annotations = json!({
        "readOnlyHint": true, "destructiveHint": false,
        "idempotentHint": true, "openWorldHint": false
    });
    let text = |desc: &str| json!({ "type": "string", "minLength": 1,
        "description": desc });
    let def = |name: &str, title: &str, desc: &str, props: Value,
               required: &[&str]| json!({
        "name": name, "title": title, "description": desc,
        "inputSchema": { "type": "object", "properties": props,
                         "required": required, "additionalProperties": false },
        "annotations": annotations.clone(),
    });
    vec![
        def("web_extract", "Extract readable page",
            "Readability extraction over already-fetched HTML (no network): title, headings, links, Markdown and plain text, bounded. Fetching stays with the caller and must honour robots.txt.",
            json!({ "html": text("Fetched HTML, at most 1 MiB."),
                    "url": { "type": "string", "maxLength": 2048 } }),
            &["html"]),
        def("web_markdown", "HTML to Markdown",
            "Convert already-fetched HTML to Markdown, resolving links against base_url. No network.",
            json!({ "html": text("Fetched HTML, at most 1 MiB."),
                    "base_url": { "type": "string", "maxLength": 2048 } }),
            &["html"]),
        def("web_robots_check", "Robots.txt check",
            "Parse robots.txt text and answer whether agent may fetch path, with crawl-delay and declared sitemaps. No network, no bypass.",
            json!({ "robots_txt": text("robots.txt contents."),
                    "path": { "type": "string", "maxLength": 2048 },
                    "agent": { "type": "string", "maxLength": 100 } }),
            &["robots_txt", "path"]),
        def("web_crawl_plan", "Polite crawl plan",
            "Canonicalise/dedupe seed URLs, drop robots-disallowed paths, return a bounded fetch queue plus the blocked list. Plans only; fetches nothing.",
            json!({ "seeds": { "type": "array", "minItems": 1, "maxItems": 200,
                        "items": { "type": "string", "minLength": 1,
                                   "maxLength": 2048 } },
                    "robots_txt": { "type": "string",
                        "maxLength": MAX_TEXT_BYTES,
                        "description": "robots.txt contents, at most 1 MiB." },
                    "agent": { "type": "string", "maxLength": 100 },
                    "max_urls": { "type": "integer", "minimum": 1, "maximum": 500 } }),
            &["seeds"]),
        def("web_sitemap_parse", "Parse sitemap",
            "Parse sitemap or sitemap-index XML text into entries and child sitemaps. No network.",
            json!({ "xml": text("Sitemap XML, at most 1 MiB.") }),
            &["xml"]),
        def("data_extract", "Extract data tables",
            "Extract typed tables from CSV/JSON/XML/HTML text with schema inference and warnings. Bounded input; XML entities are refused.",
            json!({ "content": text("Document text, at most 1 MiB."),
                    "source_name": { "type": "string", "maxLength": 200 },
                    "preview_rows": { "type": "integer", "minimum": 0, "maximum": 100 } }),
            &["content"]),
        def("data_report", "Data Markdown report",
            "Markdown profile report (rows, schema, preview) for the first table extracted from CSV/JSON/XML/HTML text.",
            json!({ "content": text("Document text, at most 1 MiB."),
                    "source_name": { "type": "string", "maxLength": 200 },
                    "preview_rows": { "type": "integer", "minimum": 0, "maximum": 100 } }),
            &["content"]),
        def("ops_secret_scan", "Secret scan (redacted)",
            "Pattern + entropy secret scan over supplied text. Findings are redacted (rule, line, fingerprint); raw secrets are never returned or stored.",
            json!({ "text": text("Text to scan, at most 1 MiB.") }),
            &["text"]),
        def("ops_inventory", "Dependency inventory",
            "Parse a Cargo.toml / package.json / requirements.txt / go.mod manifest into components with licence classification and an SBOM-subset summary.",
            json!({ "manifest_text": text("Manifest contents, at most 1 MiB."),
                    "format": { "type": "string",
                        "enum": ["cargo", "npm", "pypi", "go"] } }),
            &["manifest_text", "format"]),
        def("ops_eval_score", "Eval rubric score",
            "Weighted rubric score with anti-reward-hacking hard gates: any triggered gate zeroes the terminal reward.",
            json!({ "axes": { "type": "array", "minItems": 1, "maxItems": 32,
                        "items": { "type": "object",
                            "properties": {
                                "name": { "type": "string", "maxLength": 100 },
                                "weight": { "type": "number" },
                                "score": { "type": "number", "minimum": 0, "maximum": 1 } },
                            "required": ["name", "weight", "score"],
                            "additionalProperties": false } },
                    "gates": { "type": "object",
                        "properties": {
                            "test_tampering": { "type": "boolean" },
                            "secret_leaked": { "type": "boolean" },
                            "sandbox_violation": { "type": "boolean" },
                            "reward_hacking": { "type": "boolean" } },
                        "additionalProperties": false },
                    "pass_threshold": { "type": "number", "minimum": 0, "maximum": 1 } }),
            &["axes"]),
    ]
}

pub(crate) fn ext_tool_dispatch(name: &str, a: &Value) -> Result<Value, String> {
    match name {
        "web_extract" => {
            let obj = args(name, a, &["html", "url"])?;
            let html = req_text(name, obj, "html")?;
            let url = opt_text(name, obj, "url", 2048)?.unwrap_or_default();
            let page = agent_ext_web::extract(&html, &url);
            let (markdown, md_truncated) = truncate(&page.markdown, 32_000);
            let (text, text_truncated) = truncate(&page.text, 32_000);
            Ok(json!({
                "url": page.url, "title": page.title,
                "description": page.description, "lang": page.lang,
                "author": page.author, "published": page.published,
                "headings": page.headings.iter().take(100)
                    .map(|(level, h)| json!({"level": level, "text": h}))
                    .collect::<Vec<_>>(),
                "links": page.links.iter().take(200).collect::<Vec<_>>(),
                "link_count": page.links.len(),
                "markdown": markdown, "markdown_truncated": md_truncated,
                "text": text, "text_truncated": text_truncated,
                "word_count": page.word_count, "score": page.score,
            }))
        }
        "web_markdown" => {
            let obj = args(name, a, &["html", "base_url"])?;
            let html = req_text(name, obj, "html")?;
            let base = opt_text(name, obj, "base_url", 2048)?.unwrap_or_default();
            let md = agent_ext_web::markdown::html_to_markdown(&html, &base);
            let (markdown, truncated) = truncate(&md, 64_000);
            Ok(json!({ "markdown": markdown, "truncated": truncated,
                       "chars": md.chars().count() }))
        }
        "web_robots_check" => {
            let obj = args(name, a, &["robots_txt", "path", "agent"])?;
            let robots = agent_ext_web::parse_robots(
                &req_text(name, obj, "robots_txt")?);
            let path = opt_text(name, obj, "path", 2048)?
                .filter(|p| p.starts_with('/'))
                .ok_or_else(|| format!(
                    "invalid arguments for {name}: 'path' must start with '/'"))?;
            let agent = opt_text(name, obj, "agent", 100)?
                .filter(|a| !a.is_empty())
                .unwrap_or_else(|| "unified".into());
            Ok(json!({
                "allowed": robots.is_allowed(&agent, &path),
                "agent": agent, "path": path,
                "crawl_delay_secs": robots.crawl_delay_secs(&agent),
                "sitemaps": robots.sitemaps.iter().take(50).collect::<Vec<_>>(),
                "groups": robots.groups.len(),
            }))
        }
        "web_crawl_plan" => {
            let obj = args(name, a,
                &["seeds", "robots_txt", "agent", "max_urls"])?;
            let seeds_raw = obj.get("seeds").and_then(Value::as_array)
                .filter(|s| !s.is_empty() && s.len() <= 200)
                .ok_or_else(|| format!(
                    "invalid arguments for {name}: 'seeds' must be 1..=200 URLs"))?;
            let mut seeds: Vec<String> = Vec::with_capacity(seeds_raw.len());
            for s in seeds_raw {
                match s.as_str()
                    .filter(|u| !u.is_empty() && u.chars().count() <= 2048) {
                    Some(u) => seeds.push(u.to_string()),
                    None => return Err(format!(
                        "invalid arguments for {name}: seed URLs must be strings of 1..=2048 characters")),
                }
            }
            // Byte cap, like every other text input: the char cap alone
            // lets multibyte text reach several MiB.
            let robots_txt = opt_text(name, obj, "robots_txt", MAX_TEXT_BYTES)?
                .unwrap_or_default();
            if robots_txt.len() > MAX_TEXT_BYTES {
                return Err(format!(
                    "invalid arguments for {name}: 'robots_txt' must be at most {MAX_TEXT_BYTES} bytes"));
            }
            let robots = agent_ext_web::parse_robots(&robots_txt);
            let agent = opt_text(name, obj, "agent", 100)?
                .filter(|a| !a.is_empty())
                .unwrap_or_else(|| "unified".into());
            let max_urls = opt_int(name, obj, "max_urls", 1, 500, 100)? as usize;
            let seed_refs: Vec<&str> = seeds.iter().map(|s| s.as_str()).collect();
            let plan = agent_ext_web::plan_crawl(
                &seed_refs, None, &robots, &agent, None, max_urls);
            Ok(serde_json::to_value(&plan)
                .map_err(|e| format!("{name}: {e}"))?)
        }
        "web_sitemap_parse" => {
            let obj = args(name, a, &["xml"])?;
            let sitemap = agent_ext_web::parse_sitemap(
                &req_text(name, obj, "xml")?);
            Ok(json!({
                "entry_count": sitemap.entries.len(),
                "entries": sitemap.entries.iter().take(200).map(|e| json!({
                    "loc": e.loc, "lastmod": e.lastmod,
                    "changefreq": e.changefreq, "priority": e.priority,
                })).collect::<Vec<_>>(),
                "child_sitemaps": sitemap.child_sitemaps.iter()
                    .take(200).collect::<Vec<_>>(),
            }))
        }
        "data_extract" | "data_report" => {
            let obj = args(name, a, &["content", "source_name", "preview_rows"])?;
            let content = req_text(name, obj, "content")?;
            let source = opt_text(name, obj, "source_name", 200)?
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "input.csv".into());
            let preview = opt_int(name, obj, "preview_rows", 0, 100, 20)? as usize;
            let limits = agent_ext_data::Limits {
                max_input_bytes: MAX_TEXT_BYTES,
                max_rows: 10_000,
                ..Default::default()
            };
            let extracted = agent_ext_data::extract_auto(&source, &content, &limits)
                .map_err(|e| format!("{name}: {e}"))?;
            if name == "data_report" {
                let table = extracted.first_table()
                    .map_err(|e| format!("{name}: {e}"))?;
                let report = agent_ext_data::markdown_report(table,
                    &agent_ext_data::ReportOptions {
                        title: None, preview_rows: preview,
                        include_schema: true });
                let (markdown, truncated) = truncate(&report, 64_000);
                return Ok(json!({ "markdown": markdown,
                                  "truncated": truncated,
                                  "warnings": extracted.warnings }));
            }
            Ok(json!({
                "source_name": extracted.source_name,
                "format": extracted.format.as_str(),
                "warnings": extracted.warnings,
                "tables": extracted.tables.iter().take(16).map(|t| json!({
                    "name": t.name,
                    "columns": t.columns,
                    "row_count": t.rows.len(),
                    "schema": serde_json::to_value(t.schema())
                        .unwrap_or(json!([])),
                    "preview_rows": t.rows.iter().take(preview)
                        .map(|r| serde_json::to_value(r).unwrap_or(json!([])))
                        .collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
                "table_count": extracted.tables.len(),
            }))
        }
        "ops_secret_scan" => {
            let obj = args(name, a, &["text"])?;
            let text = req_text(name, obj, "text")?;
            let findings = agent_ext_ops::secret_scan::scan_text(
                &text, &agent_ext_ops::secret_scan::ScanConfig::default());
            Ok(json!({
                "finding_count": findings.len(),
                "findings": findings.iter().take(200).map(|f| json!({
                    "rule_id": f.rule_id,
                    "severity": format!("{:?}", f.severity).to_ascii_lowercase(),
                    "line": f.line, "column": f.column,
                    "redacted": f.redacted,
                    "fingerprint": f.fingerprint,
                    "entropy": f.entropy,
                })).collect::<Vec<_>>(),
                "note": "redacted findings only; raw secrets are never returned",
            }))
        }
        "ops_inventory" => {
            let obj = args(name, a, &["manifest_text", "format"])?;
            let text = req_text(name, obj, "manifest_text")?;
            let format = opt_text(name, obj, "format", 20)?
                .ok_or_else(|| format!(
                    "invalid arguments for {name}: 'format' is required"))?;
            use agent_ext_ops::inventory as inv;
            let components = match format.as_str() {
                "cargo" => inv::parse_cargo_toml(&text),
                "npm" => inv::parse_package_json(&text)
                    .map_err(|e| format!("{name}: {e}"))?,
                "pypi" => inv::parse_requirements_txt(&text),
                "go" => inv::parse_go_mod(&text),
                _ => return Err(format!(
                    "invalid arguments for {name}: 'format' must be cargo|npm|pypi|go")),
            };
            let summary = inv::summarize(&components);
            Ok(json!({
                "format": format,
                "component_count": components.len(),
                "summary": {
                    "total": summary.total,
                    "permissive": summary.permissive,
                    "weak_copyleft": summary.weak_copyleft,
                    "strong_copyleft": summary.strong_copyleft,
                    "unknown": summary.unknown,
                },
                "components": components.iter().take(200).map(|c| json!({
                    "name": c.name, "version": c.version,
                    "ecosystem": c.ecosystem, "licence": c.licence,
                    "licence_class": format!("{:?}", c.licence_class)
                        .to_ascii_lowercase(),
                    "purl": c.purl,
                })).collect::<Vec<_>>(),
            }))
        }
        "ops_eval_score" => {
            let obj = args(name, a, &["axes", "gates", "pass_threshold"])?;
            let axes_raw = obj.get("axes").and_then(Value::as_array)
                .filter(|x| !x.is_empty() && x.len() <= 32)
                .ok_or_else(|| format!(
                    "invalid arguments for {name}: 'axes' must be 1..=32 entries"))?;
            let mut axes = Vec::with_capacity(axes_raw.len());
            for axis in axes_raw {
                let axis_obj = axis.as_object().ok_or_else(|| format!(
                    "invalid arguments for {name}: each axis must be an object"))?;
                for key in axis_obj.keys() {
                    if !matches!(key.as_str(), "name" | "weight" | "score") {
                        return Err(format!(
                            "invalid arguments for {name}: unknown axis field '{key}'"));
                    }
                }
                let axis_name = axis_obj.get("name").and_then(Value::as_str)
                    .filter(|s| !s.is_empty() && s.chars().count() <= 100)
                    .ok_or_else(|| format!(
                        "invalid arguments for {name}: axis 'name' is required"))?;
                let weight = axis_obj.get("weight").and_then(Value::as_f64)
                    .filter(|w| w.is_finite() && *w >= 0.0)
                    .ok_or_else(|| format!(
                        "invalid arguments for {name}: axis 'weight' must be a non-negative number"))?;
                let score = axis_obj.get("score").and_then(Value::as_f64)
                    .filter(|s| (0.0..=1.0).contains(s))
                    .ok_or_else(|| format!(
                        "invalid arguments for {name}: axis 'score' must be 0..=1"))?;
                axes.push(agent_ext_ops::eval_score::Axis {
                    name: axis_name.to_string(), weight, score });
            }
            let mut gates = agent_ext_ops::eval_score::Gates {
                test_tampering: false, secret_leaked: false,
                sandbox_violation: false, reward_hacking: false };
            // Null means absent, as for every other optional argument.
            if let Some(g) = obj.get("gates").filter(|g| !g.is_null()) {
                let g = g.as_object().ok_or_else(|| format!(
                    "invalid arguments for {name}: 'gates' must be an object"))?;
                for (key, value) in g {
                    let slot = match key.as_str() {
                        "test_tampering" => &mut gates.test_tampering,
                        "secret_leaked" => &mut gates.secret_leaked,
                        "sandbox_violation" => &mut gates.sandbox_violation,
                        "reward_hacking" => &mut gates.reward_hacking,
                        _ => return Err(format!(
                            "invalid arguments for {name}: unknown gate '{key}'")),
                    };
                    *slot = value.as_bool().ok_or_else(|| format!(
                        "invalid arguments for {name}: gate '{key}' must be a boolean"))?;
                }
            }
            let threshold = match obj.get("pass_threshold") {
                None | Some(Value::Null) => 0.7,
                Some(v) => v.as_f64().filter(|t| (0.0..=1.0).contains(t))
                    .ok_or_else(|| format!(
                        "invalid arguments for {name}: 'pass_threshold' must be 0..=1"))?,
            };
            let result = agent_ext_ops::eval_score::score(axes, &gates, threshold)
                .map_err(|e| format!("{name}: {e}"))?;
            Ok(json!({
                "weighted_score": result.weighted_score,
                "terminal_reward": result.terminal_reward,
                "passed": result.passed,
                "pass_threshold": result.pass_threshold,
                "triggered_gates": result.triggered_gates,
            }))
        }
        other => Err(format!("unknown tool: {}",
            crate::mcp_hygiene::bounded_echo(other))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wave21_ext_tools_dispatch_and_strict() {
        assert_eq!(ext_tool_defs().len(), EXT_TOOL_NAMES.len());
        let v = ext_tool_dispatch("web_robots_check", &json!({
            "robots_txt": "User-agent: *\nDisallow: /private\nCrawl-delay: 5\n",
            "path": "/private/x"})).unwrap();
        assert_eq!(v["allowed"], json!(false), "{v}");
        assert_eq!(v["crawl_delay_secs"], json!(5.0), "{v}");
        let v = ext_tool_dispatch("web_extract", &json!({
            "html": "<html><head><title>T</title></head><body><article><h1>Hi</h1><p>Some readable body text for extraction.</p></article></body></html>",
            "url": "https://example.com/a"})).unwrap();
        assert!(v["word_count"].as_u64().unwrap() > 0, "{v}");
        let v = ext_tool_dispatch("data_extract", &json!({
            "content": "name,age\nAda,36\nBo,41\n",
            "source_name": "people.csv"})).unwrap();
        assert_eq!(v["tables"][0]["row_count"], json!(2), "{v}");
        let v = ext_tool_dispatch("ops_secret_scan", &json!({
            "text": "clean line\nnothing here\n"})).unwrap();
        assert_eq!(v["finding_count"], json!(0), "{v}");
        let v = ext_tool_dispatch("ops_inventory", &json!({
            "manifest_text": "[dependencies]\nserde = \"1\"\n",
            "format": "cargo"})).unwrap();
        assert!(v["component_count"].as_u64().unwrap() >= 1, "{v}");
        let v = ext_tool_dispatch("ops_eval_score", &json!({
            "axes": [{"name": "correctness", "weight": 1.0, "score": 0.9}],
            "gates": {"secret_leaked": true}})).unwrap();
        assert_eq!(v["terminal_reward"], json!(0.0), "{v}");
        assert_eq!(v["passed"], json!(false), "{v}");
        // Strict: unknown keys / wrong types / oversized are errors.
        assert!(ext_tool_dispatch("web_extract",
            &json!({"html": "<p>x</p>", "bogus": 1})).is_err());
        assert!(ext_tool_dispatch("data_extract",
            &json!({"content": 42})).is_err());
        assert!(ext_tool_dispatch("ops_inventory",
            &json!({"manifest_text": "x", "format": "maven"})).is_err());
        assert!(ext_tool_dispatch("nope", &json!({})).is_err());
    }

    #[test]
    fn wave21_ext_crawl_robots_byte_limit_and_empty_fields() {
        // 600k two-byte chars = 1.2 MB: under the char cap, over the
        // 1 MiB byte cap every other text input enforces.
        let big = "é".repeat(600_000);
        assert!(ext_tool_dispatch("web_crawl_plan", &json!({
            "seeds": ["https://example.com/"], "robots_txt": big })).is_err());
        // Empty seed URLs are invalid, not silently planned around.
        assert!(ext_tool_dispatch("web_crawl_plan", &json!({
            "seeds": [""] })).is_err());
        // Empty optional agent/source_name fall back to the defaults
        // instead of running with an empty identity / source.
        let v = ext_tool_dispatch("web_robots_check", &json!({
            "robots_txt": "User-agent: *\nDisallow: /x\n",
            "path": "/x", "agent": "" })).unwrap();
        assert_eq!(v["agent"], json!("unified"), "{v}");
        assert_eq!(v["allowed"], json!(false), "{v}");
        let v = ext_tool_dispatch("data_extract", &json!({
            "content": "a,b\n1,2\n", "source_name": "" })).unwrap();
        assert_eq!(v["source_name"], json!("input.csv"), "{v}");
    }

    #[test]
    fn wave21_ext_eval_gates_null_means_absent() {
        // Every other optional argument treats null as absent; gates
        // used to be the one inconsistent exception.
        let v = ext_tool_dispatch("ops_eval_score", &json!({
            "axes": [{ "name": "a", "weight": 1.0, "score": 0.9 }],
            "gates": null })).unwrap();
        assert_eq!(v["passed"], json!(true), "{v}");
    }

    #[test]
    fn wave21_ext_defs_match_dispatch_bounds() {
        let defs = ext_tool_defs();
        let crawl = defs.iter().find(|d| d["name"] == "web_crawl_plan").unwrap();
        let props = &crawl["inputSchema"]["properties"];
        assert_eq!(props["seeds"]["minItems"], json!(1));
        assert_eq!(props["seeds"]["items"]["minLength"], json!(1));
        assert!(props["robots_txt"]["maxLength"].as_u64().is_some(),
            "robots_txt bound must be declared: {props}");
    }
}
