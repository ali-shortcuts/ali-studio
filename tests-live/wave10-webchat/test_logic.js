/* Node tests for webchat/logic.js + a live client run against the mock
 * gateway (started by run.sh; base URL in WEBCHAT_MOCK_URL).
 * Plain node, no dependencies. Exit 1 on any failure. */
"use strict";
const assert = require("assert");
const path = require("path");
const L = require(path.join(__dirname, "..", "..", "webchat", "logic.js"));

let passed = 0;
function check(name, fn) {
  return Promise.resolve()
    .then(fn)
    .then(() => { passed++; console.log("PASS " + name); })
    .catch((e) => { console.error("FAIL " + name + ": " + e.message); process.exitCode = 1; });
}

async function main() {
  await check("english-only strings, LTR", () => {
    assert.strictEqual(L.dirFor(), "ltr");
    assert.ok(!("fa" in L.STRINGS), "no fa strings shipped");
    assert.strictEqual(L.strings("fa").appTitle, L.strings("en").appTitle);
  });

  await check("groupModels: gateway vs website, embedding-only excluded, dedup", () => {
    const g = L.groupModels({ data: [
      { id: "openai/gpt-4o-mini", owned_by: "openai", capabilities: ["chat"] },
      { id: "openai/gpt-4o-mini", owned_by: "openai", capabilities: ["chat"] },
      { id: "openai/text-embedding-3-small", owned_by: "openai", capabilities: ["embedding"] },
      { id: "duckai/gpt-4o-mini", owned_by: "duckai", capabilities: ["chat"] },
      { id: "gemma-3-27b", owned_by: "gemma", capabilities: ["chat"] },
      { id: "legacy-model", owned_by: "local" },
    ]});
    assert.deepStrictEqual(g.gateway.map(m => m.id),
      ["openai/gpt-4o-mini", "legacy-model"]); // sorted by clean name
    assert.deepStrictEqual(g.website.map(m => m.id),
      ["gemma-3-27b", "duckai/gpt-4o-mini"]);
  });

  await check("cleanModelName strips provider prefix, keeps ollama tag", () => {
    assert.strictEqual(L.cleanModelName("openai/gpt-4o-mini"), "gpt-4o-mini");
    assert.strictEqual(L.cleanModelName("ollama/llama3.1:8b"), "llama3.1:8b");
    assert.strictEqual(L.cleanModelName("plain"), "plain");
  });

  await check("SSE parser: split chunks, CRLF, comments, multi-line data", () => {
    const p = L.createSseParser();
    let evs = [];
    evs = evs.concat(p.feed(": keepalive\r\n\r\ndata: {\"a\":"));
    evs = evs.concat(p.feed("1}\r\n\r\ndata: line1\ndata: line2\n\n"));
    evs = evs.concat(p.feed("event: error\ndata: {\"error\":{}}\n\n"));
    evs = evs.concat(p.feed("data: [DONE]")); // no trailing blank line
    evs = evs.concat(p.flush());
    assert.strictEqual(evs.length, 4);
    assert.strictEqual(evs[0].data, '{"a":1}');
    assert.strictEqual(evs[1].data, "line1\nline2");
    assert.strictEqual(evs[2].event, "error");
    assert.strictEqual(evs[3].data, "[DONE]");
  });

  await check("accumulator: content, reasoning, fragmented tool call, usage", () => {
    const acc = L.createAccumulator();
    const feed = (o) => acc.apply({ event: "message",
      data: typeof o === "string" ? o : JSON.stringify(o) });
    feed({ model: "m1", choices: [{ delta: { reasoning_content: "think " }, finish_reason: null }] });
    feed({ choices: [{ delta: { content: "Hel" }, finish_reason: null }] });
    feed({ choices: [{ delta: { content: "lo" }, finish_reason: null }] });
    feed({ choices: [{ delta: { tool_calls: [{ index: 0, id: "c1", type: "function",
      function: { name: "calculate", arguments: "{\"expression\":\"6*7" } }] }, finish_reason: null }] });
    feed({ choices: [{ delta: { tool_calls: [{ index: 0,
      function: { arguments: "+2\"}" } }] }, finish_reason: null }] });
    feed({ choices: [{ delta: {}, finish_reason: "tool_calls" }] });
    feed({ choices: [], usage: { prompt_tokens: 3, completion_tokens: 5 } });
    feed("[DONE]");
    assert.strictEqual(acc.content, "Hello");
    assert.strictEqual(acc.reasoning, "think ");
    assert.strictEqual(acc.finishReason, "tool_calls");
    assert.strictEqual(acc.usage.completion_tokens, 5);
    assert.strictEqual(acc.done, true);
    const calls = acc.toolCallsList();
    assert.strictEqual(calls[0].id, "c1");
    assert.strictEqual(calls[0].function.arguments, '{"expression":"6*7+2"}');
  });

  await check("buildChatRequest: system, stream+usage, agent tools, attachments", () => {
    const body = L.buildChatRequest({
      model: "m1", systemPrompt: "Be brief.", temperature: 0.5, agentMode: true,
      messages: [L.userMessage("look", [
        { name: "a.png", mime: "image/png", base64: "QUJD" },
        { name: "n.txt", mime: "text/plain", base64: "aGk=", text: "hi" },
        { name: "b.bin", mime: "application/octet-stream", base64: "AAE=" },
      ])],
    });
    assert.strictEqual(body.stream, true);
    assert.strictEqual(body.stream_options.include_usage, true);
    assert.strictEqual(body.messages[0].role, "system");
    assert.strictEqual(body.tools.length, 2);
    const parts = body.messages[1].content;
    assert.strictEqual(parts[1].type, "image_url");
    assert.strictEqual(parts[1].image_url.url, "data:image/png;base64,QUJD");
    assert.ok(parts[2].text.includes("[file: n.txt]"));
    assert.ok(parts[3].text.includes("base64"));
    const plain = L.buildChatRequest({ model: "m1", agentMode: false,
      messages: [{ role: "user", content: "hi" }] });
    assert.ok(!("tools" in plain));
  });

  await check("calculate: precedence, parens, power, rejects junk (no eval)", () => {
    assert.strictEqual(L.calculate("6*7+2"), 44);
    assert.strictEqual(L.calculate("(2+3)^2 / 5"), 5);
    assert.strictEqual(L.calculate("-3 + 10 % 4"), -1);
    assert.throws(() => L.calculate("1; process.exit()"));
    assert.throws(() => L.calculate("alert(1)"));
    assert.throws(() => L.calculate("2 +"));
  });

  await check("runTool: time, calc, unknown tool, bad JSON", () => {
    const t = L.runTool("get_current_time", "{}", new Date("2026-12-22T00:00:00Z"));
    assert.ok(t.ok && t.content.includes("2026-12-22"));
    assert.strictEqual(JSON.parse(L.runTool("calculate",
      '{"expression":"2^10"}').content).result, 1024);
    assert.strictEqual(L.runTool("nope", "{}").ok, false);
    assert.strictEqual(L.runTool("calculate", "{bad").ok, false);
  });

  await check("renderMarkdown escapes HTML, renders code/bold/links safely", () => {
    const html = L.renderMarkdown(
      "# Hi <script>alert(1)</script>\n\n**bold** `x<y`\n\n```js\nif (a<b) {}\n```\n\n- [ok](https://example.com)\n- [bad](javascript:alert(1))");
    assert.ok(!html.includes("<script>"), "script escaped");
    assert.ok(html.includes("<strong>bold</strong>"));
    assert.ok(html.includes('href="https://example.com"'));
    assert.ok(!html.includes('href="javascript:'), "javascript: link not rendered");
    assert.ok(html.includes("a&lt;b"));
  });

  /* ---- live client run against the mock gateway ---- */
  const base = process.env.WEBCHAT_MOCK_URL;
  if (!base) { console.log("SKIP live mock run (WEBCHAT_MOCK_URL unset)"); return; }

  async function streamChat(messages, agentMode) {
    const res = await fetch(base + "/v1/chat/completions", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(L.buildChatRequest({
        model: "openai/gpt-4o-mini", messages, agentMode, temperature: 0.7 })),
    });
    assert.strictEqual(res.status, 200);
    const parser = L.createSseParser();
    const acc = L.createAccumulator();
    const decoder = new TextDecoder();
    for await (const bytes of res.body) {
      parser.feed(decoder.decode(bytes, { stream: true }))
        .forEach((ev) => acc.apply(ev));
    }
    parser.flush().forEach((ev) => acc.apply(ev));
    return acc;
  }

  await check("live: /v1/models grouping from mock gateway", async () => {
    const res = await fetch(base + "/v1/models");
    const g = L.groupModels(await res.json());
    assert.strictEqual(g.gateway.length, 2);
    assert.strictEqual(g.website.length, 3);
  });

  await check("live: streaming chat with reasoning + usage + image attach", async () => {
    const acc = await streamChat([L.userMessage("hello mock", [
      { name: "a.png", mime: "image/png", base64: "QUJD" }])], false);
    assert.ok(acc.content.includes("Mock reply to: hello mock"), acc.content);
    assert.ok(acc.content.includes("1 image attachment"), acc.content);
    assert.ok(acc.reasoning.includes("thinking"), acc.reasoning);
    assert.strictEqual(acc.finishReason, "stop");
    assert.strictEqual(acc.usage.total_tokens, 30);
    assert.strictEqual(acc.done, true);
  });

  await check("live: agent loop tool call -> browser tool -> final answer", async () => {
    const messages = [{ role: "user", content: "what is 6*7+2?" }];
    const first = await streamChat(messages, true);
    const calls = first.toolCallsList();
    assert.strictEqual(calls.length, 1);
    assert.strictEqual(calls[0].function.name, "calculate");
    messages.push({ role: "assistant", content: first.content, tool_calls: calls });
    const result = L.runTool(calls[0].function.name, calls[0].function.arguments);
    assert.ok(result.ok);
    assert.strictEqual(JSON.parse(result.content).result, 44);
    messages.push({ role: "tool", tool_call_id: calls[0].id,
                    name: calls[0].function.name, content: result.content });
    const second = await streamChat(messages, true);
    assert.ok(second.content.includes("44"), second.content);
  });

  await check("live: wrong virtual key -> 401", async () => {
    const res = await fetch(base + "/v1/models",
      { headers: { Authorization: "Bearer wrong-key" } });
    assert.strictEqual(res.status, 401);
  });
}

main().then(() => {
  console.log(passed + " checks passed" + (process.exitCode ? " (with failures)" : ""));
});
