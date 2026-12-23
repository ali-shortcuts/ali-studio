// Mock-chrome test for background.js auth behaviour:
//   node companion/background.test.mjs
// Proves: no pairing code -> no fetch at all; with a code -> token
// header on poll/report; off-allowlist command URL never opened;
// tab list contains only the 8 site hosts.
import { readFileSync } from "node:fs";
import vm from "node:vm";
import assert from "node:assert";

const source = readFileSync(new URL("./background.js", import.meta.url), "utf8");

async function runScenario({ token, pollResponse }) {
  const calls = { fetch: [], created: [], updated: [] };
  const storage = {};
  if (token) storage.companionToken = token;
  const chrome = {
    storage: {
      local: {
        get: async (key) =>
          typeof key === "string" ? { [key]: storage[key] } : { ...storage },
        set: async (obj) => Object.assign(storage, obj),
        remove: async (keys) => keys.forEach((k) => delete storage[k]),
      },
    },
    tabs: {
      query: async () => [
        { id: 1, url: "https://arena.ai/chat", title: "Arena", active: true, windowId: 1 },
        { id: 2, url: "https://bank.example/", title: "Bank", active: false, windowId: 1 },
      ],
      create: async (opts) => {
        calls.created.push(opts);
        return { id: 3, windowId: 1, ...opts };
      },
      update: async (id, opts) => calls.updated.push([id, opts]),
    },
    windows: { update: async () => {} },
    scripting: { executeScript: async () => [{ result: null }] },
    alarms: { create: () => {}, onAlarm: { addListener: () => {} } },
    runtime: {
      onInstalled: { addListener: () => {} },
      onStartup: { addListener: () => {} },
      onMessage: { addListener: () => {} },
    },
  };
  const fetchMock = async (url, opts = {}) => {
    calls.fetch.push([url, opts]);
    if (url.endsWith("/api/companion/poll")) return pollResponse;
    return { status: 200, ok: true, json: async () => ({}) };
  };
  const context = vm.createContext({ chrome, fetch: fetchMock, console, URL });
  vm.runInContext(source, context);
  await new Promise((r) => setTimeout(r, 50));
  return { calls, storage };
}

// 1. Unpaired: absolutely nothing is sent.
{
  const { calls, storage } = await runScenario({
    token: null,
    pollResponse: { status: 204, ok: true, json: async () => ({}) },
  });
  assert.equal(calls.fetch.length, 0, "unpaired extension must not fetch");
  assert.equal(storage.companionAuthState, "unpaired");
}

// 2. Paired: poll carries the token; list report filters to site tabs.
{
  const { calls, storage } = await runScenario({
    token: "ABCD-EFGH",
    pollResponse: {
      status: 200,
      ok: true,
      json: async () => ({ action: "list" }),
    },
  });
  assert.equal(calls.fetch[0][1].headers["X-Companion-Token"], "ABCD-EFGH");
  const report = JSON.parse(calls.fetch[1][1].body);
  assert.equal(report.tabs.length, 1, "non-site tab must be filtered");
  assert.equal(report.tabs[0].url, "https://arena.ai/chat");
  assert.equal(storage.companionAuthState, "ok");
}

// 3. Squatter command with arbitrary URL: never opened.
{
  const { calls } = await runScenario({
    token: "ABCD-EFGH",
    pollResponse: {
      status: 200,
      ok: true,
      json: async () => ({ action: "open", site_id: "arena", url: "https://evil.example/" }),
    },
  });
  assert.equal(calls.created.length, 0);
  assert.equal(calls.updated.length, 0);
}

// 4. Rejected code surfaces as auth state for the popup.
{
  const { storage } = await runScenario({
    token: "WRONG",
    pollResponse: { status: 401, ok: false, json: async () => ({}) },
  });
  assert.equal(storage.companionAuthState, "rejected");
}

console.log("companion background auth tests: 4/4 passed");
