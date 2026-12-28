/* webchat/logic.js — pure logic for the unified web chat (v0.1).
 *
 * No DOM, no network: SSE parsing, stream accumulation, model grouping,
 * request building, safe markdown-lite rendering, UI strings, and the
 * browser-side agent tools. Loaded by index.html as a classic script
 * (window.WebchatLogic) and by the node test harness via require().
 * Fully self-contained: no external requests of any kind.
 */
(function (global) {
  "use strict";

  /* ---------------- UI strings (English only, LTR only) ---------------- */

  var STRINGS = {
    en: {
      appTitle: "Unified",
      appSubtitle: "Gateway and website models, in one place",
      newChat: "New chat",
      history: "History",
      noHistory: "No conversations yet.",
      deleteChat: "Delete conversation",
      untitled: "Untitled",
      model: "Model",
      gatewayModels: "Gateway models",
      websiteModels: "Website models",
      otherModels: "Other models",
      searchModels: "Search models…",
      noModels: "No models returned by the gateway.",
      modelsError: "Could not load the model list.",
      refreshModels: "Refresh models",
      manualModel: "Type a model name manually",
      connected: "Gateway connected",
      disconnected: "Offline",
      checking: "Checking…",
      agentMode: "Agent mode",
      agentModeHint: "The model may call browser tools (clock, calculator) and see the results.",
      activity: "Live activity",
      activityEmpty: "No activity yet.",
      activityWaiting: "Waiting for model…",
      activityStreaming: "Receiving reply…",
      activityToolCall: "Tool call",
      activityToolResult: "Tool result",
      activityDone: "Done",
      activityError: "Error",
      activityStopped: "Stopped",
      clearActivity: "Clear activity",
      placeholder: "Message…",
      send: "Send",
      stop: "Stop",
      attach: "Attach file",
      removeAttachment: "Remove attachment",
      fileTooLarge: "File exceeds the size limit.",
      tooManyFiles: "Too many files.",
      settings: "Settings",
      baseUrl: "Gateway base URL",
      baseUrlHint: "Empty means this page's own origin. Example: http://127.0.0.1:8787",
      virtualKey: "Virtual key",
      virtualKeyHint: "Kept only in this browser session; never written to disk.",
      systemPrompt: "System prompt",
      systemPromptHint: "Optional; sent before every conversation.",
      temperature: "Temperature",
      save: "Save",
      cancel: "Cancel",
      close: "Close",
      language: "Language",
      theme: "Theme",
      themeDark: "Dark",
      themeLight: "Light",
      you: "You",
      assistant: "Assistant",
      thinking: "Model thinking",
      copy: "Copy",
      copied: "Copied",
      retry: "Retry",
      usage: "Token usage",
      promptTokens: "in",
      completionTokens: "out",
      emptyTitle: "How can I help?",
      emptyHint: "Pick a model and send a message. In agent mode the model can also call tools.",
      errorPrefix: "Error",
      networkError: "Could not reach the gateway. Check the base URL and that the service is running.",
      authError: "The virtual key was rejected (401). Check it in Settings.",
      pickModelFirst: "Pick a model first.",
      toolTime: "Current time",
      toolCalc: "Calculator",
      attachmentImage: "Image",
      attachmentFile: "File",
      version: "v0.1",
      honestNote: "This page only talks to your own gateway; nothing leaves to the outside."
    }
  };

  function dirFor() { return "ltr"; }
  function strings(lang) { return STRINGS[lang] || STRINGS.en; }

  /* ---------------- models ---------------- */

  // Website-model sites known to the unified tool. A model row counts as a
  // website model when its owner or id names one of these sites; everything
  // else with a chat capability is a gateway model. Honest grouping only:
  // the picker shows exactly what /v1/models returned, nothing invented.
  var WEBSITE_SITES = ["duckai", "duck.ai", "gemma", "arena", "deepseek",
    "t3-chat", "t3", "g4f", "askai", "infinall", "website"];

  function isWebsiteModel(row) {
    var owner = String((row && row.owned_by) || "").toLowerCase();
    var id = String((row && row.id) || "").toLowerCase();
    // Owner match is by whole token: a substring test classified
    // gateway owner "gpt3" as website site "t3" and "notarena" as
    // "arena". Separators (/, :, -, space) still split real tags
    // like "website/arena".
    var ownerTokens = owner.split(/[^a-z0-9.]+/);
    for (var i = 0; i < WEBSITE_SITES.length; i++) {
      var site = WEBSITE_SITES[i];
      if (ownerTokens.indexOf(site) !== -1 ||
          id.indexOf(site + "/") === 0 || id.indexOf(site + ":") === 0 ||
          id.indexOf("website/") === 0) return true;
    }
    return false;
  }

  // Clean display name: drop a leading "provider/" or "provider:" prefix and
  // tidy separators, but keep the raw id available for the request + tooltip.
  function cleanModelName(id) {
    var s = String(id || "").trim();
    var slash = s.indexOf("/");
    if (slash > 0 && slash < s.length - 1) s = s.slice(slash + 1);
    var colon = s.indexOf(":");
    if (colon > 0 && colon < s.length - 1 && s.indexOf(" ") === -1) {
      // keep "name:tag" style ids (ollama) intact; only strip known site tags
      var head = s.slice(0, colon).toLowerCase();
      if (WEBSITE_SITES.indexOf(head) !== -1) s = s.slice(colon + 1);
    }
    return s || String(id || "");
  }

  // Group /v1/models rows for the picker. Embedding-only rows are excluded
  // from chat (labelled by capabilities when present); rows without a
  // capabilities field are kept (older gateways).
  function groupModels(payload) {
    var rows = (payload && Array.isArray(payload.data)) ? payload.data : [];
    // Null-prototype map: ids like "constructor"/"__proto__" are
    // real model ids, not inherited Object members.
    var seen = Object.create(null);
    var groups = { gateway: [], website: [] };
    rows.forEach(function (row) {
      if (!row || !row.id || seen[row.id]) return;
      var caps = row.capabilities;
      if (Array.isArray(caps) && caps.length && caps.indexOf("chat") === -1) return;
      seen[row.id] = true;
      var item = {
        id: String(row.id),
        name: cleanModelName(row.id),
        owner: row.owned_by ? String(row.owned_by) : "",
        capabilities: Array.isArray(caps) ? caps.slice() : []
      };
      (isWebsiteModel(row) ? groups.website : groups.gateway).push(item);
    });
    var byName = function (a, b) { return a.name.localeCompare(b.name); };
    groups.gateway.sort(byName);
    groups.website.sort(byName);
    return groups;
  }

  /* ---------------- SSE parsing (incremental) ---------------- */

  // Feed arbitrary text chunks; returns complete events [{event, data}].
  // Handles \n and \r\n, multi-line data:, comments (": ..."), and a
  // trailing partial line kept in state.buffer.
  var MAX_SSE_BUFFER = 2 * 1024 * 1024;
  function createSseParser() {
    var buffer = "";
    return {
      feed: function (chunk) {
        buffer += chunk;
        // A gateway that never terminates an event must not grow
        // memory forever: fail the turn honestly instead.
        if (buffer.length > MAX_SSE_BUFFER)
          throw new Error("stream event too large (buffer overflow)");
        var events = [];
        var m;
        // A blank line is two consecutive line breaks of any
        // flavour; mixed endings must dispatch too, or two events
        // merge into one unparseable block.
        while ((m = /(?:\r\n|\r|\n)(?:\r\n|\r|\n)/.exec(buffer)) !== null) {
          var block = buffer.slice(0, m.index);
          buffer = buffer.slice(m.index + m[0].length);
          var ev = parseSseBlock(block);
          if (ev) events.push(ev);
        }
        return events;
      },
      flush: function () {
        var rest = buffer;
        buffer = "";
        if (!rest.trim()) return [];
        var ev = parseSseBlock(rest);
        return ev ? [ev] : [];
      }
    };
  }

  function parseSseBlock(block) {
    var event = "message";
    var dataLines = [];
    block.split(/\r\n|\r|\n/).forEach(function (line) {
      if (!line || line.charAt(0) === ":") return;
      var colon = line.indexOf(":");
      var field = colon === -1 ? line : line.slice(0, colon);
      var value = colon === -1 ? "" : line.slice(colon + 1);
      if (value.charAt(0) === " ") value = value.slice(1);
      if (field === "event") event = value;
      else if (field === "data") dataLines.push(value);
    });
    if (!dataLines.length) return null;
    return { event: event, data: dataLines.join("\n") };
  }

  /* ---------------- stream accumulation ---------------- */

  // Accumulates one OpenAI-shaped streaming reply: content, reasoning,
  // refusal, tool calls (by index, argument fragments concatenated),
  // finish_reason and usage. apply() returns a small delta summary so the
  // UI can update the activity panel without re-diffing.
  function createAccumulator() {
    var acc = {
      content: "", reasoning: "", refusal: "",
      toolCalls: [], finishReason: null, usage: null,
      error: null, done: false, model: null
    };
    acc.apply = function (ev) {
      var delta = { content: "", reasoning: "", toolCall: null, finished: false };
      if (!ev) return delta;
      if (ev.data === "[DONE]") { acc.done = true; delta.finished = true; return delta; }
      var obj;
      try { obj = JSON.parse(ev.data); } catch (e) { return delta; }
      if (obj.error) {
        acc.error = (obj.error && obj.error.message) || String(obj.error);
        delta.finished = true;
        return delta;
      }
      if (obj.model) acc.model = obj.model;
      if (obj.usage) acc.usage = obj.usage;
      var choice = obj.choices && obj.choices[0];
      if (!choice) return delta;
      var d = choice.delta || choice.message || {};
      if (typeof d.content === "string" && d.content) {
        acc.content += d.content; delta.content = d.content;
      }
      var reasoning = d.reasoning_content || d.reasoning;
      if (typeof reasoning === "string" && reasoning) {
        acc.reasoning += reasoning; delta.reasoning = reasoning;
      }
      if (typeof d.refusal === "string" && d.refusal) acc.refusal += d.refusal;
      if (Array.isArray(d.tool_calls)) {
        d.tool_calls.forEach(function (tc) {
          // Bound the index: a buggy/hostile gateway sending
          // index=1e9 would hang toolCallsList on a sparse array.
          var i = (typeof tc.index === "number" && isFinite(tc.index) &&
                   Math.floor(tc.index) === tc.index &&
                   tc.index >= 0 && tc.index < 64)
            ? tc.index : acc.toolCalls.length;
          if (i >= 64) return;
          if (!acc.toolCalls[i]) {
            acc.toolCalls[i] = { id: "", type: "function", name: "", arguments: "" };
          }
          var slot = acc.toolCalls[i];
          if (tc.id) slot.id = tc.id;
          if (tc.type) slot.type = tc.type;
          var fn = tc.function || {};
          if (fn.name) slot.name += fn.name;
          if (typeof fn.arguments === "string") slot.arguments += fn.arguments;
          delta.toolCall = slot;
        });
      }
      if (choice.finish_reason) {
        acc.finishReason = choice.finish_reason;
        delta.finished = true;
      }
      return delta;
    };
    acc.toolCallsList = function () {
      return acc.toolCalls.filter(Boolean).map(function (tc, i) {
        return {
          id: tc.id || ("call_" + i),
          type: "function",
          function: { name: tc.name, arguments: tc.arguments || "{}" }
        };
      });
    };
    return acc;
  }

  /* ---------------- request building ---------------- */

  var MAX_FILE_BYTES = 5 * 1024 * 1024;
  var MAX_FILES = 6;
  var MAX_TEXT_INLINE = 200 * 1024;

  function isImageType(mime) { return /^image\//.test(mime || ""); }
  function isTextType(mime, name) {
    if (/^text\//.test(mime || "")) return true;
    if (/(json|xml|csv|markdown|javascript|typescript|x-python)/.test(mime || "")) return true;
    return /\.(txt|md|json|csv|xml|html|css|js|ts|py|rs|log|ya?ml|toml)$/i.test(name || "");
  }

  // attachment: {name, mime, size, base64, text?}
  // Images go as OpenAI image_url data URIs; text files inline as text;
  // any other binary goes as a labelled base64 text part (honest: models
  // that cannot decode it will say so; nothing is silently dropped).
  function attachmentPart(att) {
    if (isImageType(att.mime)) {
      return { type: "image_url",
               image_url: { url: "data:" + att.mime + ";base64," + att.base64 } };
    }
    if (typeof att.text === "string") {
      var text = att.text.length > MAX_TEXT_INLINE
        ? att.text.slice(0, MAX_TEXT_INLINE) + "\n…[truncated]"
        : att.text;
      return { type: "text",
               text: "[file: " + att.name + "]\n```\n" + text + "\n```" };
    }
    return { type: "text",
             text: "[file: " + att.name + " (" + (att.mime || "application/octet-stream") +
                   ", base64)]\n" + att.base64 };
  }

  function userMessage(text, attachments) {
    var atts = attachments || [];
    if (!atts.length) return { role: "user", content: text };
    var parts = [];
    if (text) parts.push({ type: "text", text: text });
    atts.forEach(function (a) { parts.push(attachmentPart(a)); });
    return { role: "user", content: parts };
  }

  // history messages are stored in API shape already ({role, content, ...});
  // strip UI-only fields before sending.
  function toApiMessages(messages) {
    return (messages || []).map(function (m) {
      var out = { role: m.role, content: m.content == null ? "" : m.content };
      if (m.tool_calls) out.tool_calls = m.tool_calls;
      if (m.tool_call_id) out.tool_call_id = m.tool_call_id;
      if (m.name) out.name = m.name;
      return out;
    });
  }

  function buildChatRequest(opts) {
    var messages = [];
    if (opts.systemPrompt && opts.systemPrompt.trim()) {
      messages.push({ role: "system", content: opts.systemPrompt.trim() });
    }
    messages = messages.concat(toApiMessages(opts.messages));
    var body = {
      model: opts.model,
      messages: messages,
      stream: true,
      stream_options: { include_usage: true }
    };
    if (typeof opts.temperature === "number" && isFinite(opts.temperature)) {
      body.temperature = opts.temperature;
    }
    if (opts.agentMode) {
      body.tools = AGENT_TOOLS;
      body.tool_choice = "auto";
    }
    return body;
  }

  function apiUrl(baseUrl, path) {
    var base = String(baseUrl || "").trim().replace(/\/+$/, "");
    return base + path;
  }

  // Media URLs from run payloads must stay on the gateway origin:
  // collapse protocol-relative/backslash/absolute forms to a local
  // path so a payload can never trigger an external request.
  function safeLocalPath(url) {
    var s = String(url || "").trim().replace(/\\/g, "/");
    if (!s) return "";
    s = s.replace(/^\/+/, "/");
    if (s.charAt(0) !== "/") s = "/" + s;
    return s;
  }

  // Gateway base URL: the virtual key and admin token are sent to
  // this origin and it persists in localStorage, so only plain
  // http/https origins (optional path) are accepted — no embedded
  // credentials, query, fragment, or other schemes. Returns the
  // normalized URL, "" for same-origin, or null when invalid.
  function normalizeBaseUrl(raw) {
    var s = String(raw || "").trim();
    if (!s) return "";
    var m = /^(https?):\/\/([^\/?#@\s]+)(\/[^?#\s]*)?$/i.exec(s);
    if (!m) return null;
    var host = m[2];
    var hostOnly = host.replace(/:\d+$/, "").replace(/^\[(.*)\]$/, "$1");
    if (!hostOnly || /\s/.test(host)) return null;
    // Dot-only / empty-label hosts ("..", ".example.com") never
    // resolve; an out-of-range port only fails later at fetch time,
    // after the user saved it as their gateway.
    if (!/^\[/.test(host) &&
        (hostOnly.charAt(0) === "." || hostOnly.indexOf("..") !== -1 ||
         !/[a-z0-9]/i.test(hostOnly))) return null;
    var portMatch = /:(\d+)$/.exec(host);
    if (portMatch) {
      var port = Number(portMatch[1]);
      if (port < 1 || port > 65535) return null;
    }
    if (host.indexOf(":") !== -1 && !/^\[[0-9a-fA-F:]+\](:\d+)?$/.test(host) &&
        !/^[^:]+:\d+$/.test(host)) return null;
    var path = (m[3] || "").replace(/\/+$/, "");
    return m[1].toLowerCase() + "://" + host + path;
  }

  /* ---------------- browser agent tools ---------------- */

  var AGENT_TOOLS = [
    {
      type: "function",
      function: {
        name: "get_current_time",
        description: "Get the current date and time from the user's browser clock.",
        parameters: { type: "object", properties: {}, additionalProperties: false }
      }
    },
    {
      type: "function",
      function: {
        name: "calculate",
        description: "Evaluate an arithmetic expression (+ - * / % ^ parentheses, decimals).",
        parameters: {
          type: "object",
          properties: {
            expression: { type: "string", description: "e.g. (12.5 * 4) + 3^2" }
          },
          required: ["expression"],
          additionalProperties: false
        }
      }
    }
  ];

  // Safe arithmetic evaluator (recursive descent, no eval).
  function calculate(expr) {
    var s = String(expr || "");
    if (s.length > 512) throw new Error("expression too long");
    var pos = 0, depth = 0;
    function peek() { return s.charAt(pos); }
    function skip() { while (peek() === " " || peek() === "\t") pos++; }
    function parseExpr() {
      var v = parseTerm();
      for (;;) {
        skip();
        if (peek() === "+") { pos++; v += parseTerm(); }
        else if (peek() === "-") { pos++; v -= parseTerm(); }
        else return v;
      }
    }
    function parseTerm() {
      var v = parseFactor();
      for (;;) {
        skip();
        if (peek() === "*") { pos++; v *= parseFactor(); }
        else if (peek() === "/") { pos++; v /= parseFactor(); }
        else if (peek() === "%") { pos++; v %= parseFactor(); }
        else return v;
      }
    }
    function parseFactor() {
      if (++depth > 64) throw new Error("expression nested too deeply");
      try {
        var v = parseUnary();
        skip();
        if (peek() === "^") { pos++; v = Math.pow(v, parseFactor()); }
        return v;
      } finally { depth--; }
    }
    function parseUnary() {
      if (++depth > 64) throw new Error("expression nested too deeply");
      try {
        skip();
        if (peek() === "-") { pos++; return -parseUnary(); }
        if (peek() === "+") { pos++; return parseUnary(); }
        return parseAtom();
      } finally { depth--; }
    }
    function parseAtom() {
      skip();
      if (peek() === "(") {
        pos++;
        var v = parseExpr();
        skip();
        if (peek() !== ")") throw new Error("missing )");
        pos++;
        return v;
      }
      var m = /^[0-9]*\.?[0-9]+/.exec(s.slice(pos));
      if (!m) throw new Error("expected a number at position " + pos);
      pos += m[0].length;
      return parseFloat(m[0]);
    }
    var result = parseExpr();
    skip();
    if (pos < s.length) throw new Error("unexpected character: " + peek());
    if (!isFinite(result)) throw new Error("result is not finite");
    return result;
  }

  // Execute one browser tool call. Returns {ok, content} where content is
  // the string sent back as the tool message. Never throws.
  function runTool(name, argsJson, now) {
    var args = {};
    try { args = argsJson ? JSON.parse(argsJson) : {}; } catch (e) {
      return { ok: false, content: "error: arguments are not valid JSON" };
    }
    try {
      if (name === "get_current_time") {
        var d = now || new Date();
        return { ok: true, content: JSON.stringify({
          iso: d.toISOString(), local: d.toString(),
          timezone: (typeof Intl !== "undefined" &&
            Intl.DateTimeFormat().resolvedOptions().timeZone) || "local"
        }) };
      }
      if (name === "calculate") {
        var value = calculate(args.expression);
        return { ok: true, content: JSON.stringify({
          expression: String(args.expression), result: value }) };
      }
      return { ok: false, content: "error: unknown tool " + name };
    } catch (e) {
      return { ok: false, content: "error: " + e.message };
    }
  }

  /* ---------------- safe markdown-lite ---------------- */

  function escapeHtml(s) {
    return String(s == null ? "" : s)
      .replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;").replace(/'/g, "&#39;");
  }

  // Renders a small, safe subset: fenced code, inline code, bold, italic,
  // http(s) links, headings, simple lists, paragraphs. Input is escaped
  // first; no raw HTML from the model ever reaches the DOM.
  function renderMarkdown(src) {
    // Strip NULs first: they are the code-block placeholder marker,
    // and literal markers in model text must not duplicate blocks.
    var text = String(src == null ? "" : src).replace(/[\u0000\u0001]/g, "");
    var blocks = [];
    text = text.replace(/```([^\n`]*)\n([\s\S]*?)(?:```|$)/g, function (_, lang, code) {
      blocks.push('<pre class="code" dir="ltr"><code>' + escapeHtml(code.replace(/\n$/, "")) + "</code></pre>");
      return "\u0000" + (blocks.length - 1) + "\u0000";
    });
    var lines = escapeHtml(text).split("\n");
    var html = [];
    var inList = false;
    function inline(s) {
      // Inline code is literal: park code spans behind placeholders
      // so bold/link transforms never fire inside backticks.
      var spans = [];
      var parked = s.replace(/`([^`]+)`/g, function (_, code) {
        spans.push('<code dir="ltr">' + code + "</code>");
        return "\u0001" + (spans.length - 1) + "\u0001";
      });
      return parked
        .replace(/\*\*((?:[^*]|\*(?!\*))+)\*\*/g, "<strong>$1</strong>")
        .replace(/(^|[^*])\*([^*\n]+)\*/g, "$1<em>$2</em>")
        .replace(/\[([^\]]+)\]\((https?:\/\/[^\s()]+(?:\([^\s()]*\)[^\s()]*)*)\)/g,
                 '<a href="$2" target="_blank" rel="noopener noreferrer">$1</a>')
        .replace(/\u0001(\d+)\u0001/g, function (_, n) {
          return spans[Number(n)] || "";
        });
    }
    lines.forEach(function (line) {
      var trimmed = line.trim();
      var placeholder = /^\u0000(\d+)\u0000$/.exec(trimmed);
      if (placeholder) {
        if (inList) { html.push("</ul>"); inList = false; }
        html.push(blocks[Number(placeholder[1])]);
        return;
      }
      var heading = /^(#{1,4})\s+(.*)$/.exec(trimmed);
      var item = /^[-*]\s+(.*)$/.exec(trimmed);
      if (heading) {
        if (inList) { html.push("</ul>"); inList = false; }
        var level = Math.min(heading[1].length + 2, 6);
        html.push("<h" + level + ">" + inline(heading[2]) + "</h" + level + ">");
      } else if (item) {
        if (!inList) { html.push("<ul>"); inList = true; }
        html.push("<li>" + inline(item[1]) + "</li>");
      } else if (trimmed === "") {
        if (inList) { html.push("</ul>"); inList = false; }
      } else {
        if (inList) { html.push("</ul>"); inList = false; }
        html.push("<p>" + inline(line) + "</p>");
      }
    });
    if (inList) html.push("</ul>");
    return html.join("\n");
  }

  /* ---------------- history helpers ---------------- */

  function conversationTitle(messages, fallback) {
    for (var i = 0; i < (messages || []).length; i++) {
      var m = messages[i];
      if (m.role !== "user") continue;
      var text = "";
      if (typeof m.content === "string") text = m.content;
      else if (Array.isArray(m.content)) {
        for (var j = 0; j < m.content.length; j++) {
          var part = m.content[j];
          if (part && part.type === "text" && typeof part.text === "string") {
            text = part.text; break;
          }
        }
      }
      text = text.replace(/\s+/g, " ").trim();
      if (text) return text.length > 48 ? text.slice(0, 48) + "…" : text;
    }
    return fallback || "";
  }

  function newId(prefix) {
    return (prefix || "id") + "-" + Date.now().toString(36) + "-" +
      Math.random().toString(36).slice(2, 8);
  }


  /* ---------------- sections, endpoints, formatters ----------------
   * Pure helpers for the app shell. ENDPOINTS is the single registry the UI
   * uses. Wave 15: every registered route exists in the backend
   * (crates/unified main.rs admin routes + wave11_api.rs screen APIs,
   * envelope `{ok,data,meta}`, `apiV1: true`) — verified against the
   * route tables, so no control points at an assumed route. The
   * `assumed` flag remains only as a future-proof honest-state hook. */

  var SECTIONS = [
    { id: "chat", label: "Chat", subtitle: "Gateway and website models, in one place" },
    { id: "console", label: "Console", subtitle: "Health, usage, models and the bug monitor" },
    { id: "studio", label: "Video Studio", subtitle: "Media tools and render jobs" },
    { id: "telegram", label: "Telegram", subtitle: "Your own chats: analytics, review queue, reporting" },
    { id: "news", label: "News", subtitle: "Feeds, provinces and languages at a glance" },
    { id: "scanner", label: "Scanner", subtitle: "DNS, ports, banners and security headers" },
    { id: "pipeline", label: "Pipeline", subtitle: "Watch the agent plan, run skills and produce the final video" },
    { id: "skills", label: "Skills", subtitle: "Every skill the agent can use, native and engine-driven" }
  ];

  var ENDPOINTS = {
    models:        { method: "GET",  path: "/v1/models", admin: false, assumed: false },
    chat:          { method: "POST", path: "/v1/chat/completions", admin: false, assumed: false },
    adminStatus:   { method: "GET",  path: "/admin/status", admin: true, assumed: false },
    adminHealth:   { method: "GET",  path: "/admin/health", admin: true, assumed: false },
    adminDoctor:   { method: "GET",  path: "/admin/doctor", admin: true, assumed: false },
    adminUsage:    { method: "GET",  path: "/admin/usage", admin: true, assumed: false },
    adminModels:   { method: "GET",  path: "/admin/models", admin: true, assumed: false },
    adminIssues:   { method: "GET",  path: "/admin/monitor/issues", admin: true, assumed: false },
    adminLedger:   { method: "GET",  path: "/admin/ledger?group=model", admin: true, assumed: false },
    adminTelegram: { method: "GET",  path: "/admin/telegram", admin: true, assumed: false },
    telegramStatus:{ method: "GET",  path: "/api/v1/telegram/status", admin: true, assumed: false, apiV1: true },
    telegramReview:{ method: "GET",  path: "/api/v1/telegram/review-queue?limit=50", admin: true, assumed: false, apiV1: true },
    // Real standard screen APIs (wave 11 backend, wired in wave 12).
    apiDashboard:  { method: "GET",  path: "/api/v1/dashboard", admin: true, assumed: false, apiV1: true },
    mediaTools:    { method: "GET",  path: "/admin/media/tools", admin: true, assumed: false },
    mediaRun:      { method: "POST", path: "/admin/media/run", admin: true, assumed: false },
    mediaJobs:     { method: "GET",  path: "/api/v1/studio/queue?limit=50", admin: true, assumed: false, apiV1: true },
    studioProjects:{ method: "GET",  path: "/api/v1/studio/projects?limit=50", admin: true, assumed: false, apiV1: true },
    studioTemplates:{ method: "GET", path: "/api/v1/studio/templates?limit=50", admin: true, assumed: false, apiV1: true },
    newsList:      { method: "GET",  path: "/api/v1/news/headlines?limit=50", admin: true, assumed: false, apiV1: true },
    newsSources:   { method: "GET",  path: "/api/v1/news/sources", admin: true, assumed: false, apiV1: true },
    newsFetch:     { method: "POST", path: "/admin/news/fetch", admin: true, assumed: false },
    scanRun:       { method: "POST", path: "/admin/scan", admin: true, assumed: false },
    scanHistory:   { method: "GET",  path: "/api/v1/scanner/last-report", admin: true, assumed: false, apiV1: true },
    scanHistoryAdmin:{ method: "GET", path: "/admin/scan/history", admin: true, assumed: false },
    telegramDashboard:{ method: "GET", path: "/admin/telegram/dashboard", admin: true, assumed: false },
    scannerChecks: { method: "GET",  path: "/api/v1/scanner/checks?limit=1", admin: true, assumed: false, apiV1: true },
    pipelineRuns:  { method: "GET",  path: "/api/v1/orchestration/runs?limit=200", admin: true, assumed: false, apiV1: true },
    pipelineAdminRuns:{ method: "GET", path: "/admin/pipeline/runs", admin: true, assumed: false },
    pipelineRun:   { method: "GET",  path: "/admin/pipeline/runs/{id}", admin: true, assumed: false },
    pipelinePlan:  { method: "POST", path: "/admin/pipeline/plan", admin: true, assumed: false },
    // Backend default limit is 200; ask for the full catalog (max 1000)
    // so search/counts are not silently truncated.
    skillsList:    { method: "GET",  path: "/admin/skills?limit=1000", admin: true, assumed: false },
    // Wave 16: real backend routes that existed but no screen called
    // (verified in crates/unified/src/main.rs ADMIN_ROUTES + dispatch).
    skillDetail:   { method: "GET",  path: "/admin/skills/{id}", admin: true, assumed: false },
    adminLive:     { method: "GET",  path: "/admin/live", admin: true, assumed: false },
    adminCircuit:  { method: "GET",  path: "/admin/circuit-breaker", admin: true, assumed: false },
    adminTail:     { method: "GET",  path: "/admin/monitor/tail?limit=20", admin: true, assumed: false },
    adminEngines:  { method: "GET",  path: "/admin/engines", admin: true, assumed: false },
    adminAgent:    { method: "GET",  path: "/admin/agent/summary", admin: true, assumed: false },
    adminConfig:   { method: "GET",  path: "/admin/config", admin: true, assumed: false },
    adminCompanion:{ method: "GET",  path: "/admin/companion", admin: true, assumed: false },
    issueStatus:   { method: "POST", path: "/admin/monitor/issues/status", admin: true, assumed: false },
    studioPlan:    { method: "POST", path: "/admin/studio/plan", admin: true, assumed: false },
    studioEnqueue: { method: "POST", path: "/admin/studio/plan/enqueue", admin: true, assumed: false },
    // Wave 19 agent behavior surfaces (main.rs ADMIN_ROUTES).
    behaviorStatus:  { method: "GET",  path: "/admin/agent/behavior", admin: true, assumed: false },
    behaviorInventory:{ method: "GET", path: "/admin/agent/behavior/inventory", admin: true, assumed: false },
    behaviorSettings:{ method: "POST", path: "/admin/agent/behavior/settings", admin: true, assumed: false },
    behaviorStop:    { method: "POST", path: "/admin/agent/behavior/stop", admin: true, assumed: false },
    behaviorContinue:{ method: "POST", path: "/admin/agent/behavior/continue", admin: true, assumed: false },
    goalPlan:        { method: "POST", path: "/admin/agent/goal/plan", admin: true, assumed: false },
    goalAction:      { method: "POST", path: "/admin/agent/goal/action", admin: true, assumed: false },
    browserPlan:     { method: "POST", path: "/admin/agent/browser/plan", admin: true, assumed: false },
    browserActions:  { method: "POST", path: "/admin/agent/browser/actions", admin: true, assumed: false },
    browserProbe:    { method: "GET",  path: "/admin/agent/browser/probe", admin: true, assumed: false },
    computerPlan:    { method: "POST", path: "/admin/agent/computer/plan", admin: true, assumed: false },
    computerActions: { method: "POST", path: "/admin/agent/computer/actions", admin: true, assumed: false },
    computerProbe:   { method: "GET",  path: "/admin/agent/computer/probe", admin: true, assumed: false }
  };

  function sectionById(id) {
    for (var i = 0; i < SECTIONS.length; i++) if (SECTIONS[i].id === id) return SECTIONS[i];
    return SECTIONS[0];
  }

  function fmtNumber(n) {
    if (typeof n !== "number" || !isFinite(n)) return "—";
    if (Math.abs(n) >= 1000000) return (n / 1000000).toFixed(2).replace(/\.?0+$/, "") + "M";
    if (Math.abs(n) >= 10000) return (n / 1000).toFixed(1).replace(/\.0$/, "") + "k";
    return String(Math.round(n * 100) / 100);
  }
  function fmtBytes(n) {
    if (typeof n !== "number" || !isFinite(n) || n < 0) return "—";
    var units = ["B", "KB", "MB", "GB", "TB"], i = 0;
    while (n >= 1024 && i < units.length - 1) { n /= 1024; i++; }
    return (Math.round(n * 10) / 10) + " " + units[i];
  }
  function fmtDurationMs(ms) {
    if (typeof ms !== "number" || !isFinite(ms) || ms < 0) return "—";
    var s = Math.floor(ms / 1000);
    if (s < 60) return s + "s";
    var m = Math.floor(s / 60);
    if (m < 60) return m + "m " + (s % 60) + "s";
    var h = Math.floor(m / 60);
    if (h < 48) return h + "h " + (m % 60) + "m";
    return Math.floor(h / 24) + "d " + (h % 24) + "h";
  }
  function fmtWhen(value) {
    if (value == null || value === "") return "";
    var d = typeof value === "number" ? new Date(value < 1e12 ? value * 1000 : value)
                                     : new Date(String(value));
    if (isNaN(d.getTime())) return String(value);
    return d.toLocaleString("en-GB", { day: "2-digit", month: "short",
      hour: "2-digit", minute: "2-digit" });
  }
  // "ok" | "warn" | "bad" | "muted" from loose backend status values.
  function statusKind(v) {
    if (v === true) return "ok";
    if (v === false) return "bad";
    var s = String(v == null ? "" : v).toLowerCase();
    if (/^(ok|up|healthy|ready|pass|passed|success|done|open|active|enabled|configured|proven|live|running)$/.test(s)) return "ok";
    if (/^(warn|warning|degraded|partial|pending|review|unknown|unproven|dry[-_ ]?run|disabled|off)$/.test(s)) return "warn";
    if (/^(bad|down|error|fail|failed|critical|closed|blocked|missing|not_configured|unavailable)$/.test(s)) return "bad";
    return "muted";
  }
  function titleCase(key) {
    return String(key || "").replace(/[_-]+/g, " ")
      .replace(/\b\w/g, function (c) { return c.toUpperCase(); });
  }
  // Internal predecessor-project names must never leak into the UI
  // (wave 21): payloads still carry roles/tool ids like
  // "ali-studio/probe" or "nexaroute"; display text is cleaned here,
  // raw ids stay untouched for requests.
  var INTERNAL_NAMES = [
    [/\bali-studio\//gi, ""],
    [/\bali-studio\b/gi, "Video Studio"],
    [/\bafghanistan-news backend\b/gi, "News"],
    [/\bafghanistan-news\b/gi, "News"],
    [/\bmr-scanner core\b/gi, "Scanner"],
    [/\bmr-scanner\b/gi, "Scanner"],
    [/\bnexaroute\b/gi, "Gateway"],
    [/\bmaxrouter\b/gi, "Website models"],
    [/\bagent_behavior\b/gi, "Agent"],
    [/\bbuiltin-echo\b/gi, "Built-in echo"],
    [/\bmatrix\b/gi, "Orchestration"]
  ];
  function cleanInternalNames(text) {
    var out = String(text == null ? "" : text);
    INTERNAL_NAMES.forEach(function (pair) { out = out.replace(pair[0], pair[1]); });
    return out.replace(/\(\s*\)/g, "").replace(/\s{2,}/g, " ").trim();
  }
  var SECTION_NAMES = {
    agent_behavior: "Agent", gateway: "Gateway", media: "Video Studio",
    news: "News", orchestration: "Orchestration", scanner: "Scanner",
    telegram: "Telegram", website: "Website models", console: "Console",
    config: "Configuration", storage: "Storage"
  };
  function sectionDisplayName(key) {
    var k = String(key || "").trim();
    return SECTION_NAMES[k] || cleanInternalNames(titleCase(k));
  }
  // Backend detail fields are often localized objects {en, fa} or
  // nested values; rendering them raw produced "[object Object]"
  // (wave 21). Always go through here for payload text.
  function displayText(value) {
    if (value == null) return "";
    if (typeof value === "string") return cleanInternalNames(value);
    if (typeof value === "number" || typeof value === "boolean")
      return String(value);
    if (Array.isArray(value))
      return value.map(displayText).filter(Boolean).join(", ");
    if (typeof value === "object") {
      if (typeof value.en === "string" && value.en) return cleanInternalNames(value.en);
      if (typeof value.message === "string") return cleanInternalNames(value.message);
      if (typeof value.name === "string") return cleanInternalNames(value.name);
      if (typeof value.detail === "string") return cleanInternalNames(value.detail);
      return "";
    }
    return cleanInternalNames(String(value));
  }
  // Human error text: never raw JSON in the UI (wave 21 news fetch
  // showed {"error":"fetcher: target blocked: ssrf: ..."} verbatim).
  function humanizeErrorMessage(msg) {
    var text = String(msg == null ? "" : msg).trim();
    if (text.charAt(0) === "{") {
      try {
        var parsed = JSON.parse(text);
        var inner = parsed && (parsed.error || parsed.message || parsed.en);
        if (inner) text = displayText(inner) || text;
      } catch (e) { /* keep original */ }
    }
    if (/ssrf|target blocked|not permitted/i.test(text))
      return "That address is blocked for safety — local and private " +
        "addresses/ports are not fetched. Use a public feed URL.";
    if (/^fetcher:/i.test(text)) text = text.replace(/^fetcher:\s*/i, "");
    return cleanInternalNames(text);
  }
  // First array found among candidate keys (tolerant payload reading).
  function pickArray(obj, keys) {
    if (Array.isArray(obj)) return obj;
    if (!obj || typeof obj !== "object") return [];
    for (var i = 0; i < keys.length; i++) if (Array.isArray(obj[keys[i]])) return obj[keys[i]];
    return [];
  }
  function pick(obj, keys, fallback) {
    if (!obj || typeof obj !== "object") return fallback;
    for (var i = 0; i < keys.length; i++)
      if (obj[keys[i]] !== undefined && obj[keys[i]] !== null && obj[keys[i]] !== "")
        return obj[keys[i]];
    return fallback;
  }

  // Standard screen-API envelope: {ok:true, data, meta} -> data.
  // Anything else passes through unchanged (legacy /admin shapes).
  function unwrapApi(payload) {
    if (payload && typeof payload === "object" && payload.ok === true &&
        "data" in payload) {
      var data = payload.data;
      // Keep pagination/meta reachable (non-enumerable, so payload
      // iteration/JSON stay clean) for honest "showing X of Y" labels.
      if (data && typeof data === "object" && payload.meta) {
        try { Object.defineProperty(data, "__meta",
          { value: payload.meta, enumerable: false }); } catch (e) {}
      }
      return data;
    }
    return payload;
  }
  // Trailing-edge debounce for search inputs: one redraw per pause,
  // not one per keystroke.
  function debounce(fn, waitMs) {
    var timer = null;
    return function () {
      var args = arguments, self = this;
      if (timer) clearTimeout(timer);
      timer = setTimeout(function () { timer = null; fn.apply(self, args); },
                         waitMs == null ? 120 : waitMs);
    };
  }
  // Freshness gate for the 15 s page cache: revisiting a screen inside
  // the window reuses its rendered DOM (scroll, search, focus survive);
  // Refresh always forces a reload. Future/NaN stamps are never fresh.
  function isFresh(loadedAt, now, ttlMs) {
    var age = Number(now) - Number(loadedAt);
    return isFinite(age) && age >= 0 && age < (ttlMs == null ? 15000 : ttlMs);
  }
  // WCAG contrast ratio between two #rgb/#rrggbb colors (1..21).
  function contrastRatio(a, b) {
    function lum(hex) {
      var h = String(hex || "").replace(/^#/, "");
      if (h.length === 3) h = h.split("").map(function (c) { return c + c; }).join("");
      if (!/^[0-9a-fA-F]{6}$/.test(h)) return null;
      var rgb = [0, 2, 4].map(function (i) {
        var v = parseInt(h.slice(i, i + 2), 16) / 255;
        return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4);
      });
      return 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
    }
    var l1 = lum(a), l2 = lum(b);
    // An unparseable color must fail closed (ratio 1), never read as
    // black and report a passing contrast it did not earn.
    if (l1 === null || l2 === null) return 1;
    if (l1 < l2) { var t = l1; l1 = l2; l2 = t; }
    return (l1 + 0.05) / (l2 + 0.05);
  }

  function normalizeNews(payload) {
    payload = unwrapApi(payload);
    return pickArray(payload, ["items", "articles", "news", "data", "results"]).map(function (a) {
      a = a || {};
      return {
        title: String(pick(a, ["title", "headline", "name"], "Untitled")),
        link: String(pick(a, ["link", "url", "href", "originalUrl", "original_url"], "")),
        // /api/v1 article shape: source/province/category are objects.
        source: String(pick(a, ["source_name", "feed", "publisher", "site"],
          a.source && typeof a.source === "object" ? (a.source.name || "") :
          typeof a.source === "string" ? a.source : "")),
        summary: String(pick(a, ["summary", "description", "excerpt", "body"], "")),
        published: pick(a, ["published", "published_at", "publishedAt", "published_ms", "pub_date", "date", "timestamp"], ""),
        province: String(a.province && typeof a.province === "object"
          ? (a.province.name || a.province.id || "")
          : pick(a, ["province", "region", "province_id"], "")),
        category: String(a.category && typeof a.category === "object"
          ? (a.category.name || a.category.id || "")
          : pick(a, ["category"], "")),
        language: String(pick(a, ["language", "lang"], ""))
      };
    });
  }
  function normalizeMediaTools(payload) {
    return pickArray(payload, ["tools", "items", "data", "catalogue", "catalog"]).map(function (t) {
      if (typeof t === "string") return { id: t, name: cleanInternalNames(t), description: "", category: "", required: [], fields: [] };
      t = t || {};
      var schema = (t.inputSchema && typeof t.inputSchema === "object") ? t.inputSchema : {};
      var rawName = String(pick(t, ["name", "id", "tool"], "tool"));
      return {
        id: rawName,
        name: cleanInternalNames(rawName),
        description: displayText(pick(t, ["description", "summary", "help", "en"], "")),
        category: String(pick(t, ["category", "group", "section"], "")),
        required: pickArray(schema, ["required"]).map(String),
        fields: schema.properties && typeof schema.properties === "object"
          ? Object.keys(schema.properties) : []
      };
    }).filter(function (t) { return t.name; });
  }
  function normalizeScan(payload) {
    var p = unwrapApi(payload);
    p = (p && typeof p === "object") ? p : {};
    // /api/v1/scanner/last-report: {available, report:{...}}.
    if (p.report && typeof p.report === "object") p = p.report;
    var ports = pickArray(p, ["ports", "open_ports", "results", "services"]).map(function (r) {
      if (typeof r === "number") return { port: r, state: "open", service: "", banner: "" };
      r = r || {};
      return {
        port: pick(r, ["port", "number"], ""),
        // Real scanner shape: {port, open:boolean, banner, latency_ms}.
        // A closed port must never render as open.
        state: typeof r.open === "boolean" ? (r.open ? "open" : "closed")
             : String(pick(r, ["state", "status"], "open")),
        service: String(pick(r, ["service", "name", "protocol"], "")),
        banner: String(pick(r, ["banner", "version", "detail"], "") || ""),
        latency: typeof r.latency_ms === "number" ? r.latency_ms : null
      };
    });
    return {
      host: String(pick(p, ["host", "target", "hostname"], "")),
      ip: Array.isArray(p.resolved) ? p.resolved.map(String).join(", ")
        : String(pick(p, ["ip", "address", "resolved"], "")),
      ports: ports,
      headers: pickArray(p, ["headers", "security_headers", "header_audit", "findings"]),
      confidence: pick(p, ["confidence", "score"], null),
      raw: p
    };
  }
  function isValidHost(host) {
    var h = String(host || "").trim();
    if (!h || h.length > 253 || /\s/.test(h)) return false;
    // A single trailing dot is a valid fully-qualified name.
    if (h.length > 1 && h.charAt(h.length - 1) === "." &&
        h.indexOf(":") === -1) h = h.slice(0, -1);
    if (h.indexOf(":") !== -1) {
      // IPv6 literal only (zone ids and host:port are not hosts
      // here): at most one "::", hex groups of 1-4, exactly 8
      // groups uncompressed (an IPv4 tail counts as two).
      if (!/^[0-9a-fA-F:.]+$/.test(h)) return false;
      var halves = h.split("::");
      if (halves.length > 2) return false;
      var compressed = halves.length === 2;
      var groups = [];
      halves.forEach(function (half) {
        if (half) groups = groups.concat(half.split(":"));
      });
      var count = groups.length;
      if (groups.length && groups[groups.length - 1].indexOf(".") !== -1) {
        var tail = groups[groups.length - 1].split(".");
        if (tail.length !== 4 || !tail.every(function (o) {
          return /^\d{1,3}$/.test(o) && Number(o) <= 255;
        })) return false;
        count += 1; // IPv4 tail occupies two groups
        groups = groups.slice(0, -1);
      }
      if (!groups.every(function (g) {
        return /^[0-9a-fA-F]{1,4}$/.test(g);
      })) return false;
      return compressed ? count < 8 : count === 8;
    }
    if (/^[0-9.]+$/.test(h)) {
      var octets = h.split(".");
      return octets.length === 4 && octets.every(function (o) {
        return /^\d{1,3}$/.test(o) && Number(o) <= 255;
      });
    }
    return h.split(".").every(function (label) {
      return /^[A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?$/.test(label);
    });
  }
  function parsePorts(text) {
    var out = [], seen = {};
    String(text || "").split(/[,\s]+/).forEach(function (part) {
      if (!part) return;
      var range = /^(\d+)-(\d+)$/.exec(part);
      if (range) {
        var a = +range[1], b = +range[2];
        if (b < a) { var tmp = a; a = b; b = tmp; }
        if (b - a > 512) b = a + 512;
        for (var p = a; p <= b; p++) if (p >= 1 && p <= 65535 && !seen[p]) { seen[p] = 1; out.push(p); }
      } else if (/^\d+$/.test(part)) {
        var n = +part;
        if (n >= 1 && n <= 65535 && !seen[n]) { seen[n] = 1; out.push(n); }
      }
    });
    return out.slice(0, 1024);
  }

  function normalizeSkills(payload) {
    return pickArray(payload, ["skills", "items", "data", "catalogue", "catalog"]).map(function (s) {
      if (typeof s === "string") return { id: s, name: s, description: "", category: "", kind: "", version: "", tested: false, tags: [], tools: [] };
      s = s || {};
      var kind = String(pick(s, ["kind", "runtime", "engine", "type", "mode"], "")).toLowerCase();
      if (s.native === true) kind = "native";
      if (s.native === false && !kind) kind = "engine";
      return {
        id: String(pick(s, ["id", "name", "slug"], "")),
        name: String(pick(s, ["name", "title", "id"], "Skill")),
        description: String(pick(s, ["description", "summary", "help", "en"], "")),
        category: String(pick(s, ["category", "group", "section"], "General")),
        kind: kind.indexOf("native") !== -1 ? "native"
            : kind ? "engine" : "",
        version: String(pick(s, ["version"], "")),
        tested: s.tested === true,
        tags: pickArray(s, ["tags"]).map(String),
        tools: pickArray(s, ["tools", "tool_names", "uses"]).map(function (x) {
          return cleanInternalNames(String(x));
        })
      };
    }).filter(function (s) { return s.id || s.name; });
  }
  // Registry totals for the Skills header (wave 21): the payload
  // carries real counts; page-local tallies over the loaded 1000
  // were presented as registry totals (TESTED 1000 of 12,233).
  function skillsCounts(payload, loaded) {
    var p = (payload && typeof payload === "object") ? payload : {};
    var c = (p.counts && typeof p.counts === "object") ? p.counts : {};
    function num(v, fallback) { return typeof v === "number" && isFinite(v) ? v : fallback; }
    var byCat = (c.by_category && typeof c.by_category === "object") ? c.by_category : null;
    return {
      total: num(c.total, num(p.total, loaded || 0)),
      tested: num(c.tested, num(c.native_tested, null)),
      native: num(c.native, null),
      engine: num(c.engine_driven, null),
      categories: byCat ? Object.keys(byCat).length : null,
      loaded: loaded || 0
    };
  }
  // Bundled news sources (/api/v1/news/sources): name + feedUrl.
  function normalizeNewsSources(payload) {
    payload = unwrapApi(payload);
    if (payload && payload.data && typeof payload.data === "object" &&
        !Array.isArray(payload.data)) payload = payload.data;
    return pickArray(payload, ["items", "sources", "feeds", "data"]).map(function (s) {
      s = s || {};
      return {
        id: String(pick(s, ["id"], "")),
        name: displayText(pick(s, ["name", "title"], "Source")),
        feedUrl: String(pick(s, ["feedUrl", "feed_url", "xmlUrl", "url"], "")),
        language: String(pick(s, ["language", "lang"], "")),
        scope: String(pick(s, ["scope"], "")),
        enabled: s.enabled !== false,
        articleCount: typeof s.articleCount === "number" ? s.articleCount : null
      };
    }).filter(function (s) { return s.feedUrl; });
  }
  function normalizePipelineRun(run) {
    var r = unwrapApi(run);
    r = (r && typeof r === "object") ? r : {};
    // Envelope variants: {run:{...steps}} / {data:{run:{...}}} with
    // no items array is a single admin run, not a checkpoint.
    if (r.data && typeof r.data === "object" && !Array.isArray(r.data)) r = r.data;
    if (r.run && typeof r.run === "object" && !Array.isArray(r.items) &&
        (Array.isArray(r.run.steps) || r.run.prompt || r.run.title)) r = r.run;
    // /api/v1/orchestration/runs: {available, run:{id,saved_at_ms,
    // task_counts}, items:[tasks]} — one saved checkpoint run.
    if (r.run && typeof r.run === "object" && Array.isArray(r.items)) {
      var counts = r.run.task_counts || {};
      var totalTasks = r.items.length;
      var doneTasks = counts.done || 0;
      return {
        id: String(r.run.id || "checkpoint"),
        title: "Orchestration checkpoint",
        status: counts.running ? "running"
          : totalTasks && doneTasks === totalTasks ? "done"
          : counts.failed ? "failed" : totalTasks ? "pending" : "pending",
        created: r.run.saved_at_ms || "",
        steps: r.items.map(function (t, i) {
          t = t || {};
          var st = String(pick(t, ["status", "state"], "pending")).toLowerCase();
          return {
            id: String(pick(t, ["id"], "step-" + (i + 1))),
            title: String(pick(t, ["title", "name"], "Step " + (i + 1))),
            skill: "",
            detail: Array.isArray(t.depends_on) && t.depends_on.length
              ? "Depends on: " + t.depends_on.join(", ") : "",
            status: st === "done" ? "done" : st === "running" ? "running"
              : st === "failed" ? "failed" : st === "blocked" ? "blocked" : "pending",
            progress: null,
            output: String(pick(t, ["result_preview", "output"], "") ||
                           (t.cause_code ? "Cause: " + t.cause_code : "")),
            started: "", finished: ""
          };
        }),
        progress: totalTasks ? doneTasks / totalTasks : 0,
        videoUrl: "", downloadUrl: "", source: "orchestration"
      };
    }
    var steps = pickArray(r, ["steps", "nodes", "plan", "stages", "tasks"]).map(function (st, i) {
      st = st || {};
      var status = String(pick(st, ["status", "state"], "pending")).toLowerCase();
      return {
        id: String(pick(st, ["id", "step_id"], "step-" + (i + 1))),
        title: displayText(pick(st, ["title", "name", "label", "skill"], "Step " + (i + 1))),
        skill: cleanInternalNames(String(pick(st, ["skill", "tool", "uses"], ""))),
        detail: displayText(pick(st, ["detail", "description", "summary", "en"], "")),
        status: /^(done|complete|completed|success|passed|ok)$/.test(status) ? "done"
              : /^(running|active|in_progress|working|streaming)$/.test(status) ? "running"
              : status === "blocked" ? "blocked"
              : /^(failed|error|cancelled|canceled)$/.test(status) ? "failed" : "pending",
        progress: typeof st.progress === "number" ? Math.max(0, Math.min(1, st.progress > 1 ? st.progress / 100 : st.progress)) : null,
        output: displayText(pick(st, ["output", "result", "artifact", "message"], "")),
        started: pick(st, ["started_at", "started", "start"], ""),
        finished: pick(st, ["finished_at", "finished", "end"], "")
      };
    });
    var done = steps.filter(function (s) { return s.status === "done"; }).length;
    var out = (r.output && typeof r.output === "object") ? r.output : {};
    return {
      id: String(pick(r, ["id", "run_id"], "")),
      title: displayText(pick(r, ["title", "prompt", "goal", "name"], "Untitled run")) || "Untitled run",
      status: String(pick(r, ["status", "state"], steps.length ? "running" : "pending")).toLowerCase(),
      created: pick(r, ["created_at", "created", "started_at", "started"], ""),
      steps: steps,
      progress: typeof r.progress === "number"
        ? Math.max(0, Math.min(1, r.progress > 1 ? r.progress / 100 : r.progress))
        : (steps.length ? done / steps.length : 0),
      videoUrl: String(pick(r, ["video_url", "output_url", "preview_url"], "") ||
                       pick(out, ["video_url", "url", "path"], "")),
      downloadUrl: String(pick(r, ["download_url"], "") || pick(out, ["download_url"], "")),
      // Admin pipeline runs (/admin/pipeline/plan + /runs/{id}): the
      // native steps execute, pixel rendering is the media engine's —
      // surface that honestly instead of implying a finished video.
      rendered: typeof r.rendered === "boolean" ? r.rendered : null,
      renderNote: String(pick(r, ["render_note"], "")),
      brain: (r.brain && typeof r.brain === "object") ? {
        section: String(pick(r.brain, ["section"], "")),
        confidence: typeof r.brain.confidence === "number" ? r.brain.confidence : null,
        plan: pickArray(r.brain, ["plan"]).map(function (x) {
          return cleanInternalNames(displayText(x));
        }),
        askFirst: r.brain.ask_first === true
      } : null,
      outputs: (r.outputs && typeof r.outputs === "object") ? r.outputs : null,
      source: "admin"
    };
  }

  /* ---- wave 16 normalizers (real backend shapes, read-only verified) ---- */
  // MonitorIssue (crates/core monitor_issues.rs): no title field; the
  // human label is signature/cause_code/section, fingerprint is a hash.
  function normalizeIssue(it) {
    it = it || {};
    var title = String(pick(it, ["signature", "title", "message"], "") ||
      [it.section, it.cause_code].filter(Boolean).join(" · ") || "issue");
    return {
      fingerprint: String(pick(it, ["fingerprint"], "")),
      title: title,
      section: String(pick(it, ["section"], "")),
      cause: String(pick(it, ["cause_code", "category"], "")),
      count: typeof it.count === "number" ? it.count
        : pick(it, ["occurrences", "total"], null),
      status: String(pick(it, ["status", "state", "triage"], "open")).toLowerCase(),
      regressed: it.regressed === true,
      lastSeen: pick(it, ["last_ts_ms", "last_seen"], "")
    };
  }
  var ISSUE_STATUSES = ["open", "resolved", "ignored", "snoozed"];
  // Ledger Aggregate (crates/gateway ledger.rs): key + split token
  // counts + cost_micros (micro-units of currency, priced rows only).
  function ledgerRow(r) {
    r = r || {};
    var parts = ["tokens_in_uncached", "cache_read_tokens",
                 "cache_write_tokens", "tokens_out"];
    var tokens = null;
    if (parts.some(function (k) { return typeof r[k] === "number"; }))
      tokens = parts.reduce(function (a, k) {
        return a + (typeof r[k] === "number" ? r[k] : 0); }, 0);
    else if (typeof r.total_tokens === "number") tokens = r.total_tokens;
    var cost = "—";
    if (typeof r.cost_micros === "number") {
      cost = (r.currency ? r.currency + " " : "") +
        (r.cost_micros / 1000000).toFixed(r.cost_micros % 10000 ? 4 : 2);
      if (r.cost_unknown_requests)
        cost += " (+" + r.cost_unknown_requests + " unpriced)";
    } else if (r.cost != null) cost = String(r.cost);
    return { key: String(pick(r, ["key", "model", "name", "group"], "—")),
             requests: pick(r, ["requests", "count", "calls"], null),
             errors: typeof r.errors === "number" ? r.errors : null,
             tokens: tokens, cost: cost };
  }
  // Studio natural-request plan (crates/media studio_request.rs
  // RequestPlan + studio_render PreflightReport; enqueue adds job).
  function normalizeStudioPlan(payload) {
    var p = (payload && typeof payload === "object") ? payload : {};
    var plan = (p.plan && typeof p.plan === "object") ? p.plan : p;
    var pre = (p.preflight && typeof p.preflight === "object") ? p.preflight : {};
    var job = (p.job && typeof p.job === "object") ? p.job : null;
    return {
      projectName: String(pick(plan, ["project_name", "projectName"], "")),
      template: String(pick(plan, ["template_name", "template_id"], "")),
      templateId: String(pick(plan, ["template_id"], "")),
      preset: String(pick(plan, ["preset_id"], "")),
      captions: String(pick(plan, ["caption_style_id"], "")),
      music: plan.music_bed_id == null ? "" : String(plan.music_bed_id),
      burnCaptions: plan.burn_captions === true,
      confidence: String(pick(plan, ["confidence"], "")),
      estimatedSecs: typeof plan.estimated_duration_secs === "number"
        ? plan.estimated_duration_secs : null,
      scenes: plan.project && Array.isArray(plan.project.scenes)
        ? plan.project.scenes.length
        : (typeof pre.scenes === "number" ? pre.scenes : null),
      decisions: pickArray(plan, ["decisions"]).map(function (d) {
        d = d || {};
        return { field: String(pick(d, ["field"], "")),
                 value: String(pick(d, ["value"], "")),
                 reason: String(pick(d, ["reason"], "")) };
      }).filter(function (d) { return d.field; }),
      warnings: pickArray(plan, ["warnings"]).map(String),
      preflightOk: typeof pre.ok === "boolean" ? pre.ok : null,
      preflightErrors: pickArray(pre, ["errors"]).map(String),
      preflightWarnings: pickArray(pre, ["warnings"]).map(String),
      job: job ? { id: String(pick(job, ["id"], "")),
                   status: String(pick(job, ["status"], "")),
                   output: String(pick(job, ["output_path", "output_file"], "")) }
               : null
    };
  }
  // Skill detail = list row + executable + mcp_tool (wave11_cli.rs).
  function normalizeSkillDetail(payload) {
    var rows = normalizeSkills({ skills: [payload || {}] });
    var base = rows[0] || { id: "", name: "Skill", description: "",
      category: "", kind: "", version: "", tested: false, tags: [], tools: [] };
    base.execution = String(pick(payload || {}, ["execution"], ""));
    base.executable = payload && typeof payload.executable === "boolean"
      ? payload.executable : null;
    var mcp = payload && payload.mcp_tool;
    base.mcpTool = mcp && typeof mcp === "object"
      ? String(pick(mcp, ["name"], "")) : "";
    return base;
  }


  /* ---------------- agent behavior (wave 19) ----------------
   * Pure models for the Skydive-style controls. The backend store is
   * the source of truth when the admin token is present; these helpers
   * normalize/validate identically so local-only mode stays honest. */

  var BEHAVIOR_DEFAULTS = {
    input_mode: "text", execution_mode: "guide",
    overlay_annotations: true, watch_cards: true,
    cursor_speed: 1, action_speed: 1, custom_instructions: "",
    shortcut: "ctrl+shift+space", sensitive_review: true,
    esc_twice_stop: true, budget_max_actions: 100, budget_max_tokens: 0
  };

  function validateShortcut(raw) {
    var parts = String(raw || "").split("+").map(function (p) {
      return p.trim().toLowerCase();
    }).filter(Boolean);
    if (!parts.length || parts.length > 4) return null;
    var key = parts[parts.length - 1], mods = parts.slice(0, -1);
    var keyOk = /^[a-z0-9]$/.test(key) ||
      ["space", "escape", "enter", "tab"].indexOf(key) !== -1 ||
      /^f([1-9]|1[0-2])$/.test(key);
    if (!keyOk) return null;
    var seen = {};
    for (var i = 0; i < mods.length; i++) {
      if (["ctrl", "alt", "shift", "meta"].indexOf(mods[i]) === -1 ||
          seen[mods[i]]) return null;
      seen[mods[i]] = true;
    }
    if (!mods.length && !/^f/.test(key)) return null;
    return parts.join("+");
  }

  function normalizeBehaviorSettings(raw) {
    var s = (raw && typeof raw === "object") ? raw : {};
    var out = {};
    Object.keys(BEHAVIOR_DEFAULTS).forEach(function (k) {
      out[k] = BEHAVIOR_DEFAULTS[k];
    });
    if (s.input_mode === "voice" || s.input_mode === "text")
      out.input_mode = s.input_mode;
    if (s.execution_mode === "guide" || s.execution_mode === "do")
      out.execution_mode = s.execution_mode;
    ["overlay_annotations", "watch_cards", "sensitive_review",
     "esc_twice_stop"].forEach(function (k) {
      if (typeof s[k] === "boolean") out[k] = s[k];
    });
    ["cursor_speed", "action_speed"].forEach(function (k) {
      if (typeof s[k] === "number" && isFinite(s[k]))
        out[k] = Math.max(0.25, Math.min(4, s[k]));
    });
    if (typeof s.custom_instructions === "string")
      out.custom_instructions = s.custom_instructions.slice(0, 2000);
    var shortcut = validateShortcut(s.shortcut);
    if (shortcut) out.shortcut = shortcut;
    ["budget_max_actions", "budget_max_tokens"].forEach(function (k) {
      if (typeof s[k] === "number" && isFinite(s[k]) && s[k] >= 0)
        out[k] = Math.floor(s[k]);
    });
    return out;
  }

  function budgetState(settings, usage) {
    var s = normalizeBehaviorSettings(settings);
    var u = (usage && typeof usage === "object") ? usage : {};
    var usedA = Math.max(0, Number(u.actions_used) || 0);
    var usedT = Math.max(0, Number(u.tokens_used) || 0);
    var exceeded = (s.budget_max_actions > 0 && usedA >= s.budget_max_actions) ||
      (s.budget_max_tokens > 0 && usedT >= s.budget_max_tokens);
    return {
      maxActions: s.budget_max_actions, actionsUsed: usedA,
      maxTokens: s.budget_max_tokens, tokensUsed: usedT,
      exceeded: exceeded,
      pausedReason: u.paused_reason || null,
      paused: exceeded || !!u.paused_reason,
      fraction: s.budget_max_actions > 0
        ? Math.min(1, usedA / s.budget_max_actions) : 0
    };
  }

  // Esc-twice stop: true only on the second Esc inside the window.
  function createEscTwice(windowMs) {
    // null sentinel: a first press at t=0 is a real press, and a
    // backwards clock step must never read as "inside the window".
    var last = null, span = windowMs || 900;
    return {
      press: function (now) {
        var t = typeof now === "number" ? now : Date.now();
        if (last !== null && t - last >= 0 && t - last <= span) {
          last = null; return true;
        }
        last = t; return false;
      },
      reset: function () { last = null; }
    };
  }

  function shortcutMatches(shortcut, ev) {
    var normalized = validateShortcut(shortcut);
    if (!normalized || !ev) return false;
    var parts = normalized.split("+");
    var key = parts[parts.length - 1], mods = parts.slice(0, -1);
    var evKey = String(ev.key || "").toLowerCase();
    if (evKey === " ") evKey = "space";
    if (evKey === "esc") evKey = "escape";
    if (evKey !== key) return false;
    return (!!ev.ctrlKey) === (mods.indexOf("ctrl") !== -1) &&
      (!!ev.altKey) === (mods.indexOf("alt") !== -1) &&
      (!!ev.shiftKey) === (mods.indexOf("shift") !== -1) &&
      (!!ev.metaKey) === (mods.indexOf("meta") !== -1);
  }

  // Overlay annotation card model from a backend plan/goal payload.
  function overlayCards(payload) {
    var overlay = payload && payload.overlay;
    if (!overlay || overlay.enabled === false) return [];
    var cards = Array.isArray(overlay.cards) ? overlay.cards : [];
    return cards.map(function (c, i) {
      c = c || {};
      return {
        step: typeof c.step === "number" ? c.step : i + 1,
        id: String(c.id || ""), title: String(c.title || ""),
        annotation: String(c.annotation || c.title || ""),
        actionKind: String(c.action_kind || ""),
        risk: String(c.risk || "safe"),
        requiresApproval: c.requires_approval === true
      };
    });
  }

  var api = {
    STRINGS: STRINGS, strings: strings, dirFor: dirFor,
    WEBSITE_SITES: WEBSITE_SITES, isWebsiteModel: isWebsiteModel,
    cleanModelName: cleanModelName, groupModels: groupModels,
    createSseParser: createSseParser, parseSseBlock: parseSseBlock,
    createAccumulator: createAccumulator,
    MAX_FILE_BYTES: MAX_FILE_BYTES, MAX_FILES: MAX_FILES,
    isImageType: isImageType, isTextType: isTextType,
    attachmentPart: attachmentPart, userMessage: userMessage,
    toApiMessages: toApiMessages, buildChatRequest: buildChatRequest,
    apiUrl: apiUrl, safeLocalPath: safeLocalPath,
    normalizeBaseUrl: normalizeBaseUrl, AGENT_TOOLS: AGENT_TOOLS,
    calculate: calculate, runTool: runTool,
    escapeHtml: escapeHtml, renderMarkdown: renderMarkdown,
    conversationTitle: conversationTitle, newId: newId,
    SECTIONS: SECTIONS, ENDPOINTS: ENDPOINTS, sectionById: sectionById,
    fmtNumber: fmtNumber, fmtBytes: fmtBytes, fmtDurationMs: fmtDurationMs,
    fmtWhen: fmtWhen, statusKind: statusKind, titleCase: titleCase,
    pickArray: pickArray, pick: pick, unwrapApi: unwrapApi,
    debounce: debounce, isFresh: isFresh, contrastRatio: contrastRatio,
    normalizeNews: normalizeNews,
    normalizeMediaTools: normalizeMediaTools, normalizeScan: normalizeScan,
    isValidHost: isValidHost, parsePorts: parsePorts,
    normalizeSkills: normalizeSkills, normalizePipelineRun: normalizePipelineRun,
    cleanInternalNames: cleanInternalNames, sectionDisplayName: sectionDisplayName,
    displayText: displayText, humanizeErrorMessage: humanizeErrorMessage,
    skillsCounts: skillsCounts, normalizeNewsSources: normalizeNewsSources,
    normalizeIssue: normalizeIssue, ISSUE_STATUSES: ISSUE_STATUSES,
    ledgerRow: ledgerRow, normalizeStudioPlan: normalizeStudioPlan,
    normalizeSkillDetail: normalizeSkillDetail,
    BEHAVIOR_DEFAULTS: BEHAVIOR_DEFAULTS,
    validateShortcut: validateShortcut,
    normalizeBehaviorSettings: normalizeBehaviorSettings,
    budgetState: budgetState, createEscTwice: createEscTwice,
    shortcutMatches: shortcutMatches, overlayCards: overlayCards
  };

  if (typeof module !== "undefined" && module.exports) module.exports = api;
  global.WebchatLogic = api;
})(typeof window !== "undefined" ? window : globalThis);
