# R3 — MCP tooling + browser-automation patterns

Research date: 2026-12-21. Scope: patterns to implement **natively in Rust**
for `unified` (MCP server, 192 tools; native CDP driver; one-browser rule:
single browser, one persistent tab per site, companion extension).
No source was edited for this lane. No CAPTCHA bypass, no fake accounts,
no second browser, no cookie harvesting — every proposal below respects
those rules.

## خلاصهٔ فارسی

وضعیت فعلی ما از نظر «یک مرورگر و تب ثابت هر سایت» از بیشتر ابزارها
جلوتر است، اما سرور MCP ما روی نسخهٔ قدیمی `2024-11-05` مانده: فقط
`tools/list` و `tools/call` دارد، هر ۱۹۲ ابزار را یکجا تحویل می‌دهد،
خروجی ساخت‌یافته ندارد و هیچ `resource`/`prompt`/`elicitation`ای عرضه
نمی‌کند. درایور CDP هم فقط با `Runtime.evaluate` کلیک و تایپ جاوااسکریپتی
می‌کند؛ درخت دسترسی‌پذیری (accessibility tree) را نمی‌خواند.

پنج حرکت پرارزش: (۱) ابزار اسنپ‌شات دسترسی‌پذیری با `ref` برای هر عنصر
+ اکشن روی همان `ref` با ورودی واقعی CDP — این مستقیم به نگاشت دستی
شش سایتِ fail-closed کمک می‌کند؛ (۲) جست‌وجوی ابزار و پروفایل‌های
تنبل (lazy) تا ۱۹۲ اسکیما یکجا وارد کانتکست مدل نشود؛ (۳) ارتقای
پروتکل MCP به `2025-06-18` با خروجی ساخت‌یافته، حاشیه‌نویسی ابزار و
`ping`؛ (۴) عرضهٔ وضعیت سایت‌ها/مانیتور به‌صورت MCP resource و چند
prompt آماده، و `elicitation` برای تأیید نگاشت و انتخاب مدل؛
(۵) ضبط و بازپخش اکشن‌ها (trace) با خودترمیمی محدود و تأیید انسانی.

نکتهٔ مهم: `sampling` و `roots` در نسخهٔ `2026-07-28` رسماً
**منسوخ (deprecated)** شده‌اند؛ برای آن‌ها سرمایه‌گذاری نکنید — به‌جای
sampling از API مستقیم ارائه‌دهنده و به‌جای roots از پارامتر صریح
ابزار/کانفیگ استفاده کنید.

---

## 1. Where we stand (grounded in the tree, 2026-12-21)

**MCP server** (`crates/unified/src/main.rs`, `fn mcp`):

- stdio JSON-RPC; methods: `initialize`, `tools/list`, `tools/call`.
  Anything else → `-32601`. Notifications are logged and dropped.
- `protocolVersion` is hard-coded `"2024-11-05"` — no negotiation echo
  of the client's requested version, no `ping`.
- Capabilities: `{"tools": {}}` only. No resources, prompts, logging,
  `listChanged`, pagination/cursor, progress, or cancellation.
- 13 unified tools have empty `inputSchema`
  (`properties: {}`, `additionalProperties: true`) — the model must
  guess argument names from the description text. Plus 179
  `ali-studio/*` media tools = **192 tools, all listed up front**.
- Results are text-only: the JSON value stringified into one
  `{"type":"text"}` block. No `structuredContent`, `outputSchema`,
  `annotations` (`readOnlyHint`/`destructiveHint`), `title`, or icons.
- No Streamable HTTP transport, no `server.json`, not in any registry.
  `unified` is a server only — it never acts as an MCP *client* to
  downstream servers.

**CDP driver** (`crates/website/src/{lib,one_browser,drivers,maps}.rs`,
`companion/`): the entire CDP surface is `Runtime.enable/evaluate`,
`Page.enable/navigate/captureScreenshot`, `Network.enable` +
`requestWillBeSent`/`responseReceived`/`loadingFailed`. Actions are JS
injected via `Runtime.evaluate`: `el.focus()`,
`document.execCommand('insertText')`, native value-setter + synthetic
`input`/`change` events, `node.click()`. There is **no**
`Accessibility.*`, `DOM.*`, `Input.*` (trusted input), `Target.*`
session management, auto-wait/actionability, frame/shadow handling, or
trace recording.

**What is already ahead of the field** — keep, don't regress:

- One-browser: persistent `--user-data-dir` profile, launch lock,
  per-site tab registry, attach-or-wait instead of spawning a second
  browser (`one_browser.rs`). This is the correct session-persistence
  answer (see §5).
- Companion extension is read-only by design: reports tabs/signals,
  never clicks/types/reads cookies; cookie import explicitly
  deprecated. Playwright MCP's extension mode and browser-use's
  real-profile reuse converge on the same shape.
- Fail-closed mapping: selectors are never guessed; unmapped sites
  return `BROWSER_MAPPING_REQUIRED`. State classification
  (Ready/LoginRequired/SecurityVerification/Captcha) + particle-level
  bug monitor (`bugs.jsonl`) already exist — most agent frameworks
  bolt these on later.

## 2. MCP spec evolution — what changed, what to adopt

| Revision | Headline changes | For us |
|---|---|---|
| 2024-11-05 | initialize handshake; tools/resources/prompts; sampling; roots; stdio + HTTP+SSE | **Where we are** (tools only) |
| 2025-03-26 | Streamable HTTP replaces HTTP+SSE; OAuth 2.1; **tool annotations**; audio content; JSON-RPC batching | Annotations: adopt. Batching: skip (removed next rev) |
| 2025-06-18 | **Structured tool output** (`outputSchema`/`structuredContent`); **elicitation**; **resource links** in results; batching removed; servers = OAuth resource servers; `MCP-Protocol-Version` header | **Target baseline** |
| 2025-11-25 | Experimental **tasks** (long-running ops); URL-mode elicitation; tool-calling inside sampling; icons; JSON Schema 2020-12 default | Icons + URL elicitation: cheap. Tasks: watch |
| 2026-07-28 | **Stateless**: no initialize/session, per-request metadata, `server/discover`; Multi Round-Trip Requests (MRTR) replace server→client requests; cache hints (`ttlMs`/`cacheScope`) + deterministic list order; **roots, sampling, logging deprecated** (SEP-2577, ≥12-month window) | Don't jump yet; design so it's cheap later |

Key consequences:

1. **Sampling and roots are a dead end for new work.** Official
   guidance: sampling → call the LLM provider API directly (we already
   have the gateway); roots → pass directories via tool parameters,
   resource URIs, or server config (we already have `unified.json`).
   If a legacy client offers sampling, an opportunistic, flag-gated
   use is harmless — but never make a feature depend on it.
2. **Elicitation is the surviving client feature** and fits us exactly:
   form mode for "approve this site mapping / pick which model /
   confirm destructive media op", URL mode (2025-11-25) to send Ali to
   the site's own tab to sign in — credentials never pass through the
   MCP client. Accept/decline/cancel outcomes map onto our fail-closed
   style.
3. **Structured output** ends stringified-JSON-in-text: declare
   `outputSchema` for the 13 unified tools (then media), return
   `structuredContent` + keep a short text block for older clients.
   Resource links let `website_chat`/media tools return
   `unified://trace/<id>` or a screenshot resource instead of inlining
   base64.
4. **Negotiation hygiene** is nearly free: echo a supported version
   (prefer client's if in our list), answer `ping`, declare
   `listChanged` honestly, deterministic `tools/list` order (prompt
   caches stay warm), cursor pagination if a profile ever lists all.
5. **Tasks** (experimental) match our long ops (media renders, site
   chat waits): call returns a task handle, client polls/subscribes.
   Worth a spike only after the 2025-06-18 baseline; the shape may
   still move (2026-07-28 moved tasks to an extension).

### Registries and gateways

- The **official MCP registry** (`registry.modelcontextprotocol.io`)
  is a metadata metaregistry: a `server.json` in the repo root
  (reverse-domain namespace e.g. `io.github.ali-shortcuts/unified`,
  package/remote entries, env-var *names* — never secret values),
  namespace ownership verified via GitHub/DNS. It hosts no code.
  Publishing is Ali's call and gated on a public release; preparing
  `server.json` locally is free and forces good metadata (title,
  description, transports, env vars).
- **Gateway/aggregator pattern** (the NexaRoute role, applied to MCP):
  one endpoint fronting many downstream MCP servers — namespaced
  wrappers (`{server}__{tool}`), lazy connect on first use, idle
  cleanup, `find_tools` search across servers, proxied
  prompts/resources, per-server allowlist/policy. Meta-MCP variants
  expose ~5 meta-tools (search → describe → list → call) so context
  cost is constant. Security note from the field: a public instance
  with execution enabled is an open proxy — local/allowlisted only,
  which matches our localhost posture.

### Tool search / lazy loading (our 192-tool problem)

Evidence: tool-selection accuracy degrades past ~30–50 tools; five
common servers ≈55k tokens of definitions before turn one. Anthropic's
tool search (deferred schemas, `defer_loading`, `tool_reference`
expansion of 3–5 tools) cut one setup ~77k→8.7k tokens and raised MCP
eval accuracy (Opus 4: 49%→74%). Code-execution-with-MCP (tools as a
file tree the agent browses) reported 150k→2k. There is **no
`tools/search` in the MCP spec** — this is client/host practice, so a
server helps by offering the shape itself:

- **Profiles**: `unified mcp --profile=core|website|media|all`
  (default `core`+`website`, ~20 tools). Cheapest big win; hosts that
  do their own tool search can still take `all`.
- **Meta-tools in `all` profile**: `unified_tool_search{query,limit}`
  (BM25/lexical over name+description+arg names — no embeddings
  needed), `unified_tool_describe{name}` → full schema,
  `unified_tool_call{name,arguments}` → dispatch. Keep 3–5 hot tools
  non-deferred. This is the mcp-anything/aggregator pattern turned
  inward on our own catalogue.
- **Real schemas**: fill in `inputSchema` properties/descriptions for
  the 13 unified tools; search quality and call accuracy both depend
  on it. Prefix discipline already good (`ali-studio/…`).

## 3. Browser patterns (Playwright / Puppeteer / CDP)

Patterns worth porting natively (all are ideas, not code — see §6):

- **Locator hierarchy**: role+accessible-name > label > text >
  test-id > CSS/XPath last. Our `maps.rs` already tiers candidates;
  make role+name the primary key everywhere (it survives redeploys;
  CSS classes don't).
- **Auto-wait / actionability**: before acting, retry until attached,
  visible, stable (not animating), enabled, and actually receiving
  events (not covered by overlay/spinner) — or timeout with a named
  reason. This replaces fixed sleeps and most flake. Web-first
  assertions are the same idea for verification: poll the
  postcondition ("composer cleared", "reply node grew") instead of
  checking once.
- **Trusted input**: `Input.dispatchMouseEvent` /
  `dispatchKeyEvent` / `insertText` produce `isTrusted` events;
  synthetic JS `.click()`/value-setter tricks are what frameworks and
  bot-defences most easily ignore or flag. Moving send/type to
  trusted input is both a reliability and a legitimacy upgrade — it
  mimics Ali's own hand in his own browser, nothing more.
- **Trace viewer / codegen**: record every action with DOM snapshot,
  network, console, and the locator used; codegen turns a manual
  session into draft locators. Our equivalent: trace JSONL + a
  "mapping draft" export for human review (§4.5).
- **Session shapes**: Playwright `storageState` (export cookies +
  localStorage to a file) vs `launchPersistentContext` /
  `connectOverCDP` (reuse a real profile). **We already chose right**:
  persistent profile + attach. Exporting storage state would recreate
  the deprecated cookie-paste flow and create a stealable credential
  file — do not add it. Isolated ephemeral contexts are likewise
  rejected: they violate one-browser and lose sign-in.
- Puppeteer's lesson is mostly architectural: one persistent
  WebSocket, flat `Target` sessions (`Target.setAutoAttach`,
  `flatten:true`), `sessionId`-routed calls — the shape our driver
  should grow into for iframes/popups without new browsers.

## 4. Agent-browser patterns (browser-use / Stagehand / Skyvern)

The field converged on **hybrid perception**: accessibility/DOM tree
(text, indexed) as primary, screenshot as fallback for canvas/visual
pages. Differences that matter:

- **browser-use** (MIT, pure CDP since v0.6): merges `DOMSnapshot`,
  DOM, and AX tree into `[index]<tag>` lines keyed by
  `backendNodeId`, capped (~40k chars); occlusion check before click;
  up to 5 actions per reply; history compaction. Lesson: cap and
  prune aggressively, key everything by `backendNodeId`.
- **Stagehand** (MIT, CDP-native): `act` / `observe` / `extract`
  separation; a11y-tree snapshots with `frame-backendNodeId` ids;
  **action caching + self-healing** — first run uses the model,
  caches selector+action, replays at zero model cost, re-invokes the
  model only when the DOM shifted, then rewrites the cache.
- **Skyvern** (AGPL-3.0 — pattern only, §6): vision-first,
  selector-free `page.act/extract/validate`; after success, generates
  Playwright code so repeats skip the model (claims 3–5× faster,
  ~70% cheaper); workflow-level state, verify-after-act.
- **Playwright MCP** (Apache-2.0): `browser_snapshot` returns the a11y
  tree with `ref=e5` per element; every action tool takes the ref;
  most tools return a fresh snapshot after acting; `browser_find`
  searches the tree and returns only matching subtrees (the token
  saver on big pages); depth/target-limited snapshots. Measured
  reality check: snapshots beat screenshots on small pages
  (~1k vs ~1.3k tokens) but a 500-row table snapshot can reach ~70k
  tokens — pruning, caps, `find`, and diffs are not optional.

Common skeleton: *explore with the model once → keep a deterministic
skeleton → fall back to the model only at the step that broke.* That
is exactly our reviewed-mapping model, generalised.

## 5. Session persistence

Current design is the pattern: one persistent profile dir, launch
lock, tab registry reconciled against `Target.getTargets` /
companion tab list, sign-in done by Ali in the tab itself. Gaps to
close, in order: (a) crash/stale-lock recovery + "browser died,
relaunch same profile" path with monitor event; (b) a read-only
`unified://browser/session` resource (profile path, CDP port, per-site
tab/state, last-seen) so hosts/models stop guessing; (c) profile
backup warning — the profile *is* the credential store; document
that uninstall/backup rules apply to it, never sync it to cloud;
(d) per-account tabs already exist (`accounts.rs`) — surface account
in snapshot/trace metadata so actions are attributable.

## 6. Licensing (native implementation)

Implement patterns from scratch in Rust; do not copy code. Reference
licences: MCP spec/SDKs MIT; Playwright + Playwright MCP Apache-2.0;
Puppeteer Apache-2.0; browser-use MIT; Stagehand MIT; **Skyvern
AGPL-3.0 — ideas only, no code, no derived implementation**. CDP
itself is a protocol; speaking it natively is unrestricted.

## 7. Ranked proposals (value / effort)

Value and effort 1–5 (effort 5 = largest). Ratio = value ÷ effort.

| # | Proposal | V | E | Ratio |
|---|---|---|---|---|
| 1 | MCP hygiene pack: version negotiation, `ping`, real `inputSchema`s, `annotations`, `structuredContent`+`outputSchema` for 13 tools, deterministic order | 5 | 1 | 5.0 |
| 2 | Tool profiles + `unified_tool_search/describe/call` meta-tools (BM25 lexical) | 5 | 2 | 2.5 |
| 3 | Resources + prompts exposure (status, sites, session, monitor, catalogue; mapping/diagnose prompts) | 4 | 2 | 2.0 |
| 4 | A11y snapshot + ref actions (`website_snapshot/find/act`) with trusted CDP input + actionability | 5 | 3 | 1.7 |
| 5 | Elicitation: mapping approval, model choice, destructive-op confirm, sign-in handoff (URL mode) | 4 | 2 | 2.0 |
| 6 | Action trace record/replay + mapping-draft export (codegen analogue), bounded self-heal | 4 | 3 | 1.3 |
| 7 | Snapshot diffs + postcondition verification returned after each act | 4 | 2 | 2.0 (rides on #4) |
| 8 | Downstream MCP client/gateway (allowlist, namespacing, lazy connect, `find_tools`) | 4 | 4 | 1.0 |
| 9 | Streamable HTTP transport (+ OAuth resource-server metadata) for remote hosts | 3 | 3 | 1.0 |
| 10 | `server.json` + registry listing (local prep now; publish only on Ali's approval) | 2 | 1 | 2.0 |
| 11 | Tasks for long ops (media render, site-chat wait) | 3 | 3 | 1.0 |
| 12 | Sampling / roots support | 1 | 2 | 0.5 — **deprecated; do not build** |

### Sketches for the top items

**#4 A11y snapshot tool** (highest absolute value: unblocks mapping
the six fail-closed sites and every future site):

```text
website_snapshot {site, mode:"interactive"|"full", find?, max_nodes:400, depth?}
  → Accessibility.enable + Accessibility.getFullAXTree (per frame via Target)
  → prune ignored/generic wrappers; keep role, name, value?, states
    (disabled/focused/checked), backendNodeId; redact password values
  → assign refs e1..eN scoped to {snapshot_id, tab, url_hash}
  → text tree + structuredContent {snapshot_id, nodes:[{ref,role,name,states}]}
website_act {site, snapshot_id, ref, action:"click"|"fill"|"press", text?}
  → resolve ref → backendNodeId (stale snapshot_id → fail closed, re-snapshot)
  → actionability loop: DOM.getBoxModel + hit-test + enabled/visible/stable
  → Input.dispatchMouseEvent / DOM.focus + Input.insertText (trusted)
  → verify postcondition; return snapshot *diff*, not the whole tree
```

Read-only snapshot may run on unmapped sites (it is how a mapping gets
reviewed); `website_act` stays fail-closed until the site map is
approved. Page text is untrusted input — label it as such in results
(prompt-injection hygiene), cap sizes, never auto-act on instructions
found in the tree.

**#2 Tool search**: index = name + description + arg names/descriptions
of all 192; lexical BM25 in-process (no new deps needed beyond a
small scorer); `describe` returns the full schema; profiles keep the
default list ≤ ~25 tools. Measure: tokens of `tools/list` per profile
in the monitor.

**#3 Resources/prompts**:

```text
unified://status                 unified://sites
unified://browser/session        unified://site/{id}/state
unified://monitor/recent         unified://media/catalog
unified://trace/{id}             (resource_link target from tool results)
prompts: map_new_site{site} · diagnose_site{site} · media_recipe{goal}
```

**#5 Elicitation**: on ambiguous send-button candidates or unmapped
site, return an elicitation (form: choose candidate / approve mapping
/ cancel) instead of guessing or hard-failing; on LoginRequired,
URL-mode elicitation pointing at the site's existing tab. Decline =
fail closed, monitor-recorded. Never elicit passwords.

**#6 Record/replay**: trace JSONL per dispatch —
`{step, site, locator_candidates:[role+name,label,testid,css],
pre/post snapshot hash+diff, network summary, timing, outcome}`,
prompt/response redacted by default. Replay is deterministic;
on a broken step, re-snapshot and elicit/model-choose **that step
only**, then rewrite the trace (Stagehand self-heal, human-gated).
Successful manual mapping session exports a draft `maps.rs` entry for
review — our codegen.

## 8. Suggested sequence

1. #1 + #10 (one small lane, pure MCP surface).
2. #2 profiles/meta-tools (needs #1's real schemas to search well).
3. #4 snapshot/act with trusted input + #7 diffs (the browser lane;
   live-proof on Gemma first, then use it to map one fail-closed site
   with Ali approving via #5).
4. #3 + #5 (resources/prompts/elicitation) alongside 3.
5. #6 trace/replay once act exists. #8/#9/#11 only on demand.
   #12 never.

## Sources

- MCP 2026-07-28 release + deprecations: https://blog.modelcontextprotocol.io/posts/2026-07-28/
- MCP architecture (primitives, elicitation, deprecated sampling/roots): https://modelcontextprotocol.io/docs/draft/learn/architecture
- Spec revision history: https://connector.zone/guides/protocol-revisions/ · https://mcp.michaelrishiforrester.com/spec/
- Playwright MCP snapshots/refs/find: https://playwright.dev/mcp/snapshots
- Snapshot token measurements: https://xndr.io/blog/agent-browser-snapshot-token-cost
- Deferred tool loading / tool search evidence: https://www.sanity.io/glossary/deferred-mcp-tool-schema-loading · https://zylos.ai/research/2026-08-23-progressive-context-disclosure-patterns-llm-agents/
- Meta-MCP gateway pattern: https://github.com/Dror-Bengal/mcp-anything
- Agent-browser landscape (browser-use/Stagehand/Skyvern): https://github.com/kevintrinhdev/gaze/blob/HEAD/docs/browser-automation-landscape-2026.md · https://llms-technical-reviews.com/compare/browser-control/
- CDP a11y/ref mechanics: https://deepwiki.com/4ier/neo/3.3-ui-automation
