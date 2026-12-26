/* Regression tests for the 2026-12-26 webchat bug-hunt cycle.
 * Run: node webchat/logic.bug-hunt.test.js */
"use strict";
const assert = require("assert");
const L = require("./logic.js");
let passed = 0;
function check(name, fn) {
  fn();
  passed++;
  console.log("ok - " + name);
}

// Model ids that collide with Object.prototype members must not vanish,
// and duplicates of them must still dedupe.
check("groupModels keeps prototype-named ids", () => {
  const g = L.groupModels({ data: [
    { id: "constructor" }, { id: "toString" },
    { id: "__proto__" }, { id: "__proto__" }, { id: "constructor" }
  ]});
  assert.deepStrictEqual(
    g.gateway.map((m) => m.id).sort(),
    ["__proto__", "constructor", "toString"]);
});

// Owner matching is by token, not substring: "gpt3" contains "t3" but is
// a gateway owner; a real website owner still classifies as website.
check("isWebsiteModel owner token match", () => {
  assert.strictEqual(L.isWebsiteModel({ id: "gpt-x", owned_by: "gpt3" }), false);
  assert.strictEqual(L.isWebsiteModel({ id: "m", owned_by: "notarena" }), false);
  assert.strictEqual(L.isWebsiteModel({ id: "m", owned_by: "arena" }), true);
  assert.strictEqual(L.isWebsiteModel({ id: "m", owned_by: "website/arena" }), true);
  assert.strictEqual(L.isWebsiteModel({ id: "arena/model-x" }), true);
});

// Mixed line endings still terminate an SSE event; two events must not
// merge into one unparseable block.
check("SSE mixed line endings dispatch separately", () => {
  const p = L.createSseParser();
  assert.deepStrictEqual(p.feed('data: {"a":1}\n\r\n'),
    [{ event: "message", data: '{"a":1}' }]);
  assert.deepStrictEqual(p.feed('data: {"b":2}\r\n\n'),
    [{ event: "message", data: '{"b":2}' }]);
  const p2 = L.createSseParser();
  assert.deepStrictEqual(p2.feed("data: x\r\r"), [{ event: "message", data: "x" }]);
  assert.deepStrictEqual(p2.feed("data: y\n\n"), [{ event: "message", data: "y" }]);
});

// Host validation: real IPv6 shapes only; trailing-dot FQDN is valid.
check("isValidHost IPv6 and FQDN", () => {
  assert.strictEqual(L.isValidHost(":::"), false);
  assert.strictEqual(L.isValidHost("1:2:3:4:5:6:7:8:9"), false);
  assert.strictEqual(L.isValidHost("1:2:3:4:5:6:7:8"), true);
  assert.strictEqual(L.isValidHost("::1"), true);
  assert.strictEqual(L.isValidHost("fe80::1"), true);
  assert.strictEqual(L.isValidHost("::ffff:1.2.3.4"), true);
  assert.strictEqual(L.isValidHost("example.com."), true);
  assert.strictEqual(L.isValidHost("example..com"), false);
});

// Base URL: out-of-range ports and dot-only hosts are refused before the
// key is ever sent there.
check("normalizeBaseUrl port and host", () => {
  assert.strictEqual(L.normalizeBaseUrl("http://example.com:99999"), null);
  assert.strictEqual(L.normalizeBaseUrl("http://example.com:0"), null);
  assert.strictEqual(L.normalizeBaseUrl("http://.."), null);
  assert.strictEqual(L.normalizeBaseUrl("http://example.com:8080/"),
    "http://example.com:8080");
  assert.strictEqual(L.normalizeBaseUrl("http://[::1]:8080"), "http://[::1]:8080");
  assert.strictEqual(L.normalizeBaseUrl("http://[::1]:99999"), null);
});

// Esc-twice: first press at t=0 counts; a backwards clock never triggers.
check("esc twice epoch and backwards clock", () => {
  const e = L.createEscTwice(900);
  assert.strictEqual(e.press(0), false);
  assert.strictEqual(e.press(100), true);
  const e2 = L.createEscTwice(900);
  assert.strictEqual(e2.press(5000), false);
  assert.strictEqual(e2.press(1000), false);
  assert.strictEqual(e2.press(1500), true);
});

// Inline code is literal: markdown inside backticks is not rendered.
check("renderMarkdown inline code literal", () => {
  const html = L.renderMarkdown("`**not bold** [x](https://e.com)` and **bold**");
  assert.ok(html.includes("<code dir=\"ltr\">**not bold** [x](https://e.com)</code>"), html);
  assert.ok(html.includes("<strong>bold</strong>"), html);
});


// 2026-12-26 later cycle: parenthesised URLs (Wikipedia-style) must keep
// their full href; nested italic inside bold renders; an invalid color
// fails closed instead of reporting maximum contrast.
check("renderMarkdown parenthesised link and nested bold", () => {
  const html = L.renderMarkdown("[w](https://en.wikipedia.org/wiki/X_(disambiguation))");
  assert.ok(html.includes('href="https://en.wikipedia.org/wiki/X_(disambiguation)"'), html);
  assert.ok(!html.endsWith(")</p>"), html);
  assert.strictEqual(L.renderMarkdown("**a *b* c**"),
    "<p><strong>a <em>b</em> c</strong></p>");
  assert.strictEqual(L.renderMarkdown("[x](javascript:alert(1))"),
    "<p>[x](javascript:alert(1))</p>");
});
check("contrastRatio invalid color fails closed", () => {
  assert.strictEqual(L.contrastRatio("#zzz", "#ffffff"), 1);
  assert.strictEqual(L.contrastRatio("#000000", "#ffffff"), 21);
  assert.strictEqual(L.contrastRatio("#fff", "#fff"), 1);
});

console.log(passed + " regression checks passed");
