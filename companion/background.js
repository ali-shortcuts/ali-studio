// Unified Companion — one-browser helper for Ali's already-open Chrome.
//
// What it does (and only this):
//   * polls the local unified tool on http://127.0.0.1:17321 for a command
//   * "list": reports the open site tabs (url/title/active only)
//   * "open": focuses the site's EXISTING tab in this same browser, or
//     creates that one tab if absent; then reports the tab list plus
//     page signals (url/title/bounded visible-text snippet/composer,
//     login-control and CAPTCHA-widget presence) so the tool can
//     classify Ready / LoginRequired / SecurityVerification / Captcha.
// What it never does: click, type, sign in, solve or bypass any
// verification/CAPTCHA, read cookies/passwords/storage, navigate or
// close an existing tab, or open a second browser/window.
//
// Authentication (wave 6): pairing is mandatory. The tool shows a
// per-install pairing code once; Ali enters it in the popup and it is
// stored in chrome.storage.local. Every poll/report carries it as
// X-Companion-Token, and without a code this extension does not poll
// or report at all (fail closed — no unauthenticated fallback). Even
// with a code, a command is obeyed only if its URL is https on one of
// the 8 known site hosts, so a process squatting port 17321 cannot
// open arbitrary URLs in Ali's logged-in Chrome.

const BASE = "http://127.0.0.1:17321";

// The 8 site hosts (same registry as crates/website sites()).
const SITE_HOSTS = [
  "duck.ai",
  "gemmaai.online",
  "chat.deepseek.com",
  "g4f.dev",
  "askai.free",
  "t3.chat",
  "app.infinall.ai",
  "arena.ai",
];

async function pairingCode() {
  const { companionToken } = await chrome.storage.local.get("companionToken");
  return typeof companionToken === "string" ? companionToken.trim() : "";
}

async function headers() {
  const code = await pairingCode();
  if (!code) return null; // not paired: caller must not send anything
  return { "Content-Type": "application/json", "X-Companion-Token": code };
}

async function recordAuthState(state) {
  // "unpaired" | "ok" | "rejected" | "unreachable" — shown in popup.
  // Never stores the code itself here.
  await chrome.storage.local.set({ companionAuthState: state });
}

function hostOf(url) {
  try {
    return new URL(url).hostname.toLowerCase();
  } catch {
    return "";
  }
}

function hostMatchesSite(host, siteHost) {
  return !!host && (host === siteHost || host.endsWith("." + siteHost));
}

function isSiteUrl(url) {
  let parsed;
  try {
    parsed = new URL(url);
  } catch {
    return false;
  }
  if (parsed.protocol !== "https:") return false;
  return SITE_HOSTS.some((h) => hostMatchesSite(parsed.hostname.toLowerCase(), h));
}

// Same rule as the Rust side (one_browser::tab_matches_site): exact
// host or a subdomain of it; look-alikes never match.
function tabMatchesSite(tabUrl, siteUrl) {
  return hostMatchesSite(hostOf(tabUrl), hostOf(siteUrl));
}

async function tabList() {
  const tabs = await chrome.tabs.query({});
  return tabs
    .filter((t) => typeof t.url === "string" && isSiteUrl(t.url))
    .map((t) => ({ id: t.id ?? null, url: t.url, title: t.title || "", active: !!t.active }));
}

// Read classification signals only — mirrors one_browser::page_signals_expr.
function readSignals() {
  const visible = (el) => {
    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) return false;
    const s = getComputedStyle(el);
    return s.display !== "none" && s.visibility !== "hidden" && Number(s.opacity) !== 0;
  };
  const composer = [...document.querySelectorAll('textarea,[contenteditable="true"]')].some(visible);
  const loginLabels = ["log in", "sign in", "sign up", "continue with google", "\u0648\u0631\u0648\u062f", "\u062b\u0628\u062a‌\u0646\u0627\u0645"];
  const login = [...document.querySelectorAll('button,a,[role="button"]')].some(
    (el) => visible(el) &&
      loginLabels.includes((el.getAttribute("aria-label") || el.innerText || "").trim().toLowerCase())
  );
  const captcha = [...document.querySelectorAll("iframe")].some((f) =>
    /hcaptcha|recaptcha|turnstile|challenges\.cloudflare\.com|captcha/i.test(
      (f.src || "") + " " + (f.title || "")
    )
  );
  return {
    url: location.href,
    title: document.title,
    visible_text: (document.body ? document.body.innerText : "").slice(0, 6000),
    composer_visible: composer,
    login_control_visible: login,
    captcha_frame_present: captcha,
  };
}

async function report(body) {
  const h = await headers();
  if (!h) return; // unpaired: send nothing
  const res = await fetch(BASE + "/api/companion/report", {
    method: "POST",
    headers: h,
    body: JSON.stringify(body),
  });
  await recordAuthState(res.ok ? "ok" : "rejected");
}

async function handleCommand(cmd) {
  if (!cmd || cmd.action === "list") {
    await report({ tabs: await tabList() });
    return;
  }
  if (cmd.action === "open") {
    // Never obey an off-allowlist URL, whoever sent it.
    if (!cmd.url || !isSiteUrl(cmd.url)) return;
    const tabs = await chrome.tabs.query({});
    let tab = tabs.find((t) => t.url && tabMatchesSite(t.url, cmd.url));
    if (tab) {
      // Reuse the existing logged-in tab: focus only, never navigate,
      // reload, or close it — its session/verification state is Ali's.
      await chrome.tabs.update(tab.id, { active: true });
      if (tab.windowId != null) {
        await chrome.windows.update(tab.windowId, { focused: true });
      }
    } else {
      // The site's one tab does not exist yet: create it in this
      // same browser/window.
      tab = await chrome.tabs.create({ url: cmd.url, active: true });
    }
    let signals = null;
    try {
      const [injected] = await chrome.scripting.executeScript({
        target: { tabId: tab.id },
        func: readSignals,
      });
      signals = injected?.result ?? null;
    } catch {
      // Page still loading or not scriptable: report without signals;
      // the tool classifies that as Unknown, never as ready/cleared.
      signals = null;
    }
    await report({ tabs: await tabList(), site_id: cmd.site_id ?? null, signals });
  }
}

let polling = false;
async function pollOnce() {
  if (polling) return;
  polling = true;
  try {
    const h = await headers();
    if (!h) {
      await recordAuthState("unpaired");
      return; // fail closed: no code, no poll
    }
    const res = await fetch(BASE + "/api/companion/poll", { headers: h });
    if (res.status === 200) {
      await recordAuthState("ok");
      await handleCommand(await res.json());
    } else if (res.status === 204) {
      await recordAuthState("ok");
    } else if (res.status === 401 || res.status === 403 || res.status === 429) {
      // Wrong/revoked code (or lockout): surface it in the popup so
      // Ali re-pairs instead of the extension silently doing nothing.
      await recordAuthState("rejected");
    }
  } catch {
    // Local tool not running yet: stay quiet, retry on the next tick.
    await recordAuthState("unreachable");
  } finally {
    polling = false;
  }
}

// MV3 service workers sleep; an alarm keeps the poll alive. 0.5 min is
// Chrome's practical floor, so worst-case command latency is ~30 s —
// acceptable for connect/report, and the popup button forces a poll now.
chrome.alarms.create("companion-poll", { periodInMinutes: 0.5 });
chrome.alarms.onAlarm.addListener((alarm) => {
  if (alarm.name === "companion-poll") pollOnce();
});
chrome.runtime.onInstalled.addListener(pollOnce);
chrome.runtime.onStartup.addListener(pollOnce);
chrome.runtime.onMessage.addListener((msg) => {
  if (msg && msg.type === "poll-now") pollOnce();
});
pollOnce();
