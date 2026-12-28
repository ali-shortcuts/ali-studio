/* webchat/app.js — DOM wiring for the Unified app shell (v0.1, wave 12).
 * Pure logic lives in logic.js (window.WebchatLogic). Sections: Chat,
 * Console, Video Studio, Telegram, News, Scanner, Pipeline, Skills.
 * Storage: localStorage = settings + history; sessionStorage = virtual
 * key + admin token only (never persisted to disk). No external requests:
 * every fetch goes to the user's own gateway (same origin by default). */
(function () {
  "use strict";
  var L = window.WebchatLogic;
  var $ = function (id) { return document.getElementById(id); };
  function el(tag, cls, text) {
    var n = document.createElement(tag);
    if (cls) n.className = cls;
    if (text != null) n.textContent = text;
    return n;
  }

  var LS_SETTINGS = "unified-webchat.settings.v1";
  var LS_HISTORY = "unified-webchat.history.v1";
  var SS_KEY = "unified-webchat.virtual-key";
  // Same sessionStorage key as the /console page (same origin):
  // signing in (or rotating the token) in one surface must apply
  // to the other. SS_ADMIN_LEGACY is migrated on first read.
  var SS_ADMIN = "unified-admin-token";
  var SS_ADMIN_LEGACY = "unified-webchat.admin-token";

  var state = {
    theme: "dark", baseUrl: "", systemPrompt: "", temperature: 0.7,
    agentMode: false, model: "", section: "chat",
    models: { gateway: [], website: [] }, modelsLoaded: false,
    conversations: [], activeId: null, attachments: [],
    busy: false, abort: null, lastFailed: null, busyConvId: null,
    modelsSeq: 0, pendingPipelinePrompt: "",
    pageCache: {}, pageSeq: {}, pipelineTimer: null, pipelineRunId: null,
    pipelinePlanTimer: null, pendingPipelineResult: null, tokenCardShown: false
  };

  var ICONS = {
    chat: '<path d="M21 12a8 8 0 0 1-8 8H4l-1 1V12a8 8 0 0 1 8-8h2a8 8 0 0 1 8 8z"/><path d="M8.5 11h7M8.5 14.5h4"/>',
    console: '<rect x="3" y="4" width="18" height="16" rx="3"/><path d="M7 9l3 3-3 3M12.5 15.5H17"/>',
    studio: '<rect x="3" y="5" width="18" height="14" rx="3"/><path d="M10 9.5v5l4.5-2.5z" class="fill-current"/>',
    telegram: '<path d="M21 4L3.5 11.2l6 2.3 2.2 6L15 16l4.5 3.4z"/><path d="M9.5 13.5L21 4"/>',
    news: '<path d="M5 4h13v16H6a1 1 0 0 1-1-1z"/><path d="M8.5 8.5h6M8.5 12h6M8.5 15.5h4"/>',
    scanner: '<circle cx="12" cy="12" r="2.2"/><path d="M12 5a7 7 0 0 1 7 7M12 2.5A9.5 9.5 0 0 1 21.5 12M12 19a7 7 0 0 1-7-7M12 21.5A9.5 9.5 0 0 1 2.5 12"/>',
    pipeline: '<circle cx="5" cy="6" r="2.4"/><circle cx="12" cy="12" r="2.4"/><circle cx="19" cy="18" r="2.4"/><path d="M7 7.5l3 3M14 13.5l3 3"/>',
    skills: '<path d="M12 3l2.2 4.8L19.5 9l-3.9 3.6 1 5.2L12 15.3 7.4 17.8l1-5.2L4.5 9l5.3-1.2z"/>'
  };
  // Wave 18: one inline-SVG icon set for every control/state (no emoji,
  // no text glyphs, no CDN). Paths only; stroke comes from style.css.
  Object.assign(ICONS, {
    close: '<path d="M6 6l12 12M18 6L6 18"/>',
    refresh: '<path d="M20 12a8 8 0 1 1-2.3-5.6M20 3.5v4h-4"/>',
    key: '<circle cx="8" cy="15.5" r="4.5"/><path d="M11.2 12.3L20 3.5M16.5 7l3 3M13.8 9.7l2.2 2.2"/>',
    puzzle: '<path d="M10 4a2 2 0 1 1 4 0h4v5a2 2 0 1 0 0 4v7h-5a2 2 0 1 1-4 0H4v-5a2 2 0 1 0 0-4V4z"/>',
    empty: '<circle cx="12" cy="12" r="8.5" stroke-dasharray="3.5 3.5"/><circle cx="12" cy="12" r="2.6"/>',
    alert: '<path d="M12 4L2.8 20h18.4z"/><path d="M12 10v4.5M12 17.4h.01"/>',
    check: '<path d="M4.5 12.5l5 5L19.5 7"/>',
    spark: '<path d="M12 3l1.9 5.6L19.5 10l-5.6 1.9L12 17.5l-1.9-5.6L4.5 10l5.6-1.4z" class="fill-current"/>',
    image: '<rect x="3.5" y="5" width="17" height="14" rx="2.5"/><circle cx="9" cy="10" r="1.8"/><path d="M4 17l5-4.5 3.5 3L16 12l4 4"/>',
    file: '<path d="M7 3.5h7L19 8v12.5H7z"/><path d="M14 3.5V8h5M10 13h5M10 16.5h5"/>',
    copy: '<rect x="9" y="9" width="11" height="11" rx="2.5"/><path d="M5.5 15h-1a1 1 0 0 1-1-1V4.5a1 1 0 0 1 1-1H14a1 1 0 0 1 1 1v1"/>'
  });
  function iconSvg(id) {
    return '<svg viewBox="0 0 24 24" aria-hidden="true" focusable="false">' + (ICONS[id] || ICONS.chat) + "</svg>";
  }
  function iconEl(id, cls) {
    var n = el("span", "ui-icon" + (cls ? " " + cls : ""));
    n.setAttribute("aria-hidden", "true");
    n.innerHTML = iconSvg(id);
    return n;
  }
  // Button with icon + label span, so busy/label swaps keep the icon.
  function iconBtn(cls, icon, label) {
    var b = el("button", cls);
    b.type = "button";
    b.appendChild(iconEl(icon));
    b.appendChild(el("span", "btn-label", label));
    return b;
  }

  /* ---------- persistence ---------- */
  function loadSettings() {
    try {
      var s = JSON.parse(localStorage.getItem(LS_SETTINGS) || "{}");
      ["theme", "baseUrl", "systemPrompt", "model", "section"].forEach(function (k) {
        if (typeof s[k] === "string") state[k] = s[k];
      });
      // A stored base URL is where tokens get sent: drop anything
      // that is not a plain http/https origin (see logic.js).
      state.baseUrl = L.normalizeBaseUrl(state.baseUrl) || "";
      if (state.theme !== "light") state.theme = "dark";
      if (typeof s.temperature === "number" && isFinite(s.temperature))
        state.temperature = Math.max(0, Math.min(2, s.temperature));
      if (typeof s.agentMode === "boolean") state.agentMode = s.agentMode;
    } catch (e) { /* fresh start */ }
    try {
      var h = JSON.parse(localStorage.getItem(LS_HISTORY) || "[]");
      if (Array.isArray(h)) state.conversations = h.filter(function (c) {
        return c && typeof c.id === "string" && Array.isArray(c.messages);
      });
    } catch (e) { state.conversations = []; }
    if (state.conversations.length) state.activeId = state.conversations[0].id;
  }
  function saveSettings() {
    try {
      localStorage.setItem(LS_SETTINGS, JSON.stringify({
        theme: state.theme, baseUrl: state.baseUrl, systemPrompt: state.systemPrompt,
        temperature: state.temperature, agentMode: state.agentMode,
        model: state.model, section: state.section
      }));
    } catch (e) { /* in-memory still works */ }
  }
  function saveHistory() {
    try {
      localStorage.setItem(LS_HISTORY, JSON.stringify(state.conversations.slice(0, 60)));
    } catch (e) {
      try {
        var light = state.conversations.slice(0, 20).map(function (c) {
          return { id: c.id, title: c.title, model: c.model, updated: c.updated,
                   messages: c.messages.map(stripHeavy) };
        });
        localStorage.setItem(LS_HISTORY, JSON.stringify(light));
      } catch (e2) { /* keep in-memory */ }
    }
  }
  function stripHeavy(m) {
    if (!Array.isArray(m.content)) return m;
    return { role: m.role, content: m.content.map(function (p) {
      if (!p || typeof p !== "object") return { type: "text", text: "" };
      if (p.type === "image_url") return { type: "text", text: "[image]" };
      if (p.type === "text" && typeof p.text === "string" && p.text.length > 4000)
        return { type: "text", text: p.text.slice(0, 4000) + "…" };
      return p;
    }) };
  }
  function sessionGet(k) { try { return sessionStorage.getItem(k) || ""; } catch (e) { return ""; } }
  function sessionSet(k, v) {
    try { if (v) sessionStorage.setItem(k, v); else sessionStorage.removeItem(k); } catch (e) {}
  }
  function virtualKey() { return sessionGet(SS_KEY); }
  function adminToken() {
    var v = sessionGet(SS_ADMIN);
    if (!v) {
      v = sessionGet(SS_ADMIN_LEGACY);
      if (v) { sessionSet(SS_ADMIN, v); sessionSet(SS_ADMIN_LEGACY, ""); }
    }
    return v;
  }
  function t() { return L.strings("en"); }

  /* ---------- toasts ---------- */
  function toast(msg, isError) {
    var box = $("toasts");
    var n = el("div", "toast" + (isError ? " error" : ""));
    n.setAttribute("role", isError ? "alert" : "status");
    n.appendChild(el("span", "toast-text", msg));
    var close = el("button", "toast-close"); close.appendChild(iconEl("close"));
    close.type = "button"; close.setAttribute("aria-label", "Dismiss notification");
    close.addEventListener("click", function () { n.remove(); });
    n.appendChild(close);
    box.appendChild(n);
    setTimeout(function () { n.remove(); }, isError ? 8000 : 4200);
    while (box.children.length > 4) box.removeChild(box.firstChild);
  }

  /* ---------- data layer ---------- */
  // One fetch helper for every screen. Throws {status, message, assumed}
  // so screens can render honest 401 / 404-unavailable / error states.
  function apiFetch(endpoint, opts) {
    opts = opts || {};
    var path = typeof endpoint === "string" ? endpoint : endpoint.path;
    if (opts.pathParams) Object.keys(opts.pathParams).forEach(function (k) {
      path = path.replace("{" + k + "}", encodeURIComponent(opts.pathParams[k]));
    });
    var headers = {};
    if (endpoint && endpoint.admin) {
      var tok = adminToken();
      if (tok) headers["X-Unified-Token"] = tok;
    } else {
      var key = virtualKey();
      if (key) headers["Authorization"] = "Bearer " + key;
    }
    var init = { method: opts.method || (endpoint && endpoint.method) || "GET", headers: headers };
    if (opts.body !== undefined) {
      headers["Content-Type"] = "application/json";
      init.body = JSON.stringify(opts.body);
    }
    if (opts.signal) init.signal = opts.signal;
    var ctrl = null, timer = null;
    if (!opts.signal && typeof AbortController !== "undefined") {
      ctrl = new AbortController();
      init.signal = ctrl.signal;
      timer = setTimeout(function () { ctrl.abort(); }, opts.timeoutMs || 20000);
    }
    function fail(e) {
      if (timer) clearTimeout(timer);
      if (e && e.name === "AbortError" && ctrl) {
        var err = new Error("The gateway did not answer in time.");
        err.status = 0; err.assumed = !!(endpoint && endpoint.assumed); err.path = path;
        throw err;
      }
      var err2 = new Error(t().networkError);
      err2.status = 0; err2.assumed = !!(endpoint && endpoint.assumed); err2.path = path;
      throw err2;
    }
    return fetch(L.apiUrl(state.baseUrl, path), init).then(function (res) {
      // The timeout stays armed until the body is fully read: a
      // gateway that sends headers then stalls must not hang the
      // screen (and its disabled Refresh button) forever.
      return res.text().then(function (text) {
        if (timer) clearTimeout(timer);
        var data = null;
        try { data = text ? JSON.parse(text) : null; } catch (e) { data = null; }
        if (!res.ok) {
          var rawMsg = (data && data.error) || (data && (data.en || data.message)) ||
                    text || ("HTTP " + res.status);
          var msg = L.humanizeErrorMessage(L.displayText(rawMsg) || rawMsg);
          var err = new Error(String(msg || ("HTTP " + res.status)).slice(0, 300));
          err.status = res.status;
          err.assumed = !!(endpoint && endpoint.assumed);
          err.path = path;
          throw err;
        }
        // Standard screen APIs wrap payloads in {ok,data,meta}.
        return endpoint && endpoint.apiV1 ? L.unwrapApi(data) : data;
      }, fail);
    }, fail);
  }

  /* ---------- shared page components ---------- */
  function pageHead(title, sub, actions) {
    var head = el("div", "page-head");
    var left = el("div");
    left.appendChild(el("h2", null, title));
    if (sub) left.appendChild(el("p", null, sub));
    head.appendChild(left);
    head.appendChild(el("div", "spacer"));
    (actions || []).forEach(function (a) { head.appendChild(a); });
    return head;
  }
  function setPanelBusy(panel, busy) {
    if (panel) panel.setAttribute("aria-busy", busy ? "true" : "false");
    if (panel && !busy) sweepAuthLock(panel);
  }
  function markLoaded(panel) {
    if (panel) { panel.dataset.loadedAt = String(Date.now()); setPanelBusy(panel, false); }
  }
  // 15 s rendered-page cache (wave 13): revisiting a screen keeps its
  // scroll/search/focus and skips refetch; Refresh/settings/token pass
  // force=true. Errors are never marked loaded, so they retry on revisit.
  function freshEnough(panel, force) {
    return !force && panel && panel.children.length > 1 &&
      L.isFresh(panel.dataset.loadedAt, Date.now(), 15000);
  }
  function busyButton(b, label) {
    if (!b || b.disabled) return false;
    b.disabled = true; b.setAttribute("aria-busy", "true");
    if (label) {
      var lab = b.querySelector ? b.querySelector(".btn-label") : null;
      if (lab) lab.textContent = label.replace(/^\S+\s+(?=\w)/, "");
      else b.textContent = label;
    }
    return true;
  }
  // Re-renders replace the focused control; put focus back on its
  // successor once the panel settles instead of dropping it to <body>.
  function refocusWhenReady(panelId, selector) {
    var tries = 0;
    (function poll() {
      var panel = $(panelId);
      var target = panel && panel.querySelector(selector);
      if (target && panel.getAttribute("aria-busy") !== "true" && !target.disabled) {
        if (document.activeElement === document.body) target.focus();
        return;
      }
      if (++tries < 60) setTimeout(poll, 100);
    })();
  }
  function refocusChip(box, label) {
    if (!box) return;
    box.querySelectorAll(".filter-chip").forEach(function (c) {
      if (c.textContent === label) c.focus();
    });
  }
  function refreshBtn(onClick) {
    var b = iconBtn("ghost-btn refresh-btn", "refresh", "Refresh");
    b.addEventListener("click", function () {
      var panel = b.closest ? b.closest(".panel") : null;
      if (!busyButton(b, "Refreshing…")) return;
      if (panel) refocusWhenReady(panel.id, ".refresh-btn");
      onClick();
    });
    return b;
  }
  // Standard tab bar (wave 16): tablist + roving tabindex +
  // Arrow/Home/End, aria-selected/controls. Panes are the caller's
  // divs with role=tabpanel; onSelect(id) lazy-loads a pane once.
  function tabBar(tabs, onSelect, label) {
    var bar = el("div", "tab-bar");
    bar.setAttribute("role", "tablist");
    bar.setAttribute("aria-label", label || "Sections");
    var btns = {};
    function select(id, focus) {
      tabs.forEach(function (tab) {
        var on = tab.id === id;
        btns[tab.id].setAttribute("aria-selected", on ? "true" : "false");
        btns[tab.id].tabIndex = on ? 0 : -1;
        if (tab.pane) tab.pane.hidden = !on;
      });
      if (focus) btns[id].focus();
      onSelect(id);
    }
    tabs.forEach(function (tab, i) {
      var b = el("button", "tab-btn", tab.label);
      b.type = "button"; b.id = "tab-" + tab.id;
      b.setAttribute("role", "tab");
      b.setAttribute("aria-selected", i === 0 ? "true" : "false");
      b.setAttribute("aria-controls", "tabpanel-" + tab.id);
      b.tabIndex = i === 0 ? 0 : -1;
      b.addEventListener("click", function () { select(tab.id, false); });
      b.addEventListener("keydown", function (ev) {
        var idx = tabs.map(function (x) { return x.id; }).indexOf(tab.id);
        var next = null;
        if (ev.key === "ArrowRight") next = tabs[(idx + 1) % tabs.length];
        else if (ev.key === "ArrowLeft") next = tabs[(idx - 1 + tabs.length) % tabs.length];
        else if (ev.key === "Home") next = tabs[0];
        else if (ev.key === "End") next = tabs[tabs.length - 1];
        if (next) { ev.preventDefault(); select(next.id, true); }
      });
      btns[tab.id] = b; bar.appendChild(b);
      if (tab.pane) {
        tab.pane.id = "tabpanel-" + tab.id;
        tab.pane.setAttribute("role", "tabpanel");
        tab.pane.setAttribute("aria-labelledby", "tab-" + tab.id);
        tab.pane.tabIndex = 0;
        tab.pane.hidden = i !== 0;
      }
    });
    return { bar: bar, select: select };
  }
  function settle(promise) {
    return promise.then(function (v) { return { ok: true, value: v }; },
                        function (e) { return { ok: false, error: e }; });
  }
  function clearSearchCard(title, body, onClear) {
    var wrap = stateCard(null, null, { title: title, body: body });
    var actions = el("div", "state-actions");
    var b = el("button", "primary-btn", "Clear search");
    b.type = "button";
    b.addEventListener("click", onClear);
    actions.appendChild(b); wrap.appendChild(actions);
    return wrap;
  }
  function updatedNote() {
    return el("span", "updated-note", "Updated " + new Date().toLocaleTimeString("en-GB"));
  }
  function skeletonGrid(n, kind) {
    var wrap = el("div");
    var status = el("span", "visually-hidden", "Loading…");
    status.setAttribute("role", "status");
    wrap.appendChild(status);
    var g = el("div", "grid " + (kind === "cards" ? "cards" : "stats"));
    g.setAttribute("aria-hidden", "true");
    for (var i = 0; i < (n || 4); i++) g.appendChild(el("div", "skeleton"));
    wrap.appendChild(g);
    return wrap;
  }
  function badge(text, kind) {
    return el("span", "badge " + (kind || L.statusKind(text)),
      L.cleanInternalNames(String(text)));
  }
  function statCard(label, value, note) {
    var c = el("div", "stat");
    c.appendChild(el("div", "stat-label", label));
    c.appendChild(el("div", "stat-value",
      value == null || value === "" ? "—" : L.cleanInternalNames(String(value))));
    if (note) c.appendChild(el("div", "stat-note", L.cleanInternalNames(note)));
    return c;
  }
  function card(title, sub) {
    var c = el("section", "card");
    var h = el("h3", null, L.cleanInternalNames(title));
    if (sub) h.appendChild(el("span", "card-sub", sub));
    c.appendChild(h);
    return c;
  }
  function kvList(pairs) {
    var dl = el("dl", "kv");
    pairs.forEach(function (pair) {
      if (pair[1] === undefined || pair[1] === null || pair[1] === "") return;
      dl.appendChild(el("dt", null, pair[0]));
      var dd = el("dd");
      if (pair[1] instanceof Node) dd.appendChild(pair[1]);
      else dd.textContent = L.displayText(pair[1]) || String(pair[1]);
      dl.appendChild(dd);
    });
    return dl;
  }
  function dataTable(headers, rows) {
    var wrap = el("div", "table-wrap");
    wrap.tabIndex = 0;
    wrap.setAttribute("role", "region");
    wrap.setAttribute("aria-label", "Table: " + headers.join(", "));
    var table = el("table", "data");
    var thead = el("thead"), htr = el("tr");
    headers.forEach(function (h) { var th = el("th", null, h); th.scope = "col"; htr.appendChild(th); });
    thead.appendChild(htr); table.appendChild(thead);
    var tbody = el("tbody");
    rows.forEach(function (row) {
      var tr = el("tr");
      row.forEach(function (cell) {
        var td = el("td");
        if (cell instanceof Node) td.appendChild(cell);
        else td.textContent = cell == null || cell === "" ? "—"
          : (L.displayText(cell) || String(cell));
        tr.appendChild(td);
      });
      tbody.appendChild(tr);
    });
    table.appendChild(tbody); wrap.appendChild(table);
    return wrap;
  }
  // Honest states: 401 -> token form; 404 on assumed route -> not wired yet;
  // anything else -> error with retry. Never a dead/blank screen.
  function stateIcon(icon) {
    var n = el("div", "state-icon");
    n.setAttribute("aria-hidden", "true");
    n.innerHTML = iconSvg(icon);
    return n;
  }
  function stateCard(err, retry, context) {
    var wrap = el("div", "state-card" + (err && err.status && err.status !== 401 && err.status !== 404 ? " error" : ""));
    wrap.setAttribute("role", "status");
    if (err && err.status === 401) {
      wrap.classList.add("token-card");
      // One token form per screen (wave 21: Video Studio showed 4).
      // The flag alone goes stale: a forced re-render (Refresh with a
      // wrong token) wipes the form via innerHTML but not the flag,
      // leaving a pointer to a form that no longer exists. Only
      // suppress when a form is actually on screen.
      if (state.tokenCardShown && document.querySelector(".token-form")) {
        wrap.appendChild(el("p", "muted",
          "Admin token needed — paste it in the form above and this fills in."));
        return wrap;
      }
      state.tokenCardShown = true;
      wrap.appendChild(stateIcon("key"));
      wrap.appendChild(el("h3", null, "Admin token needed"));
      wrap.appendChild(el("p", null,
        (context || "This screen") + " reads the local admin API, which needs the per-install token. " +
        "Run unified admin-token show, paste it here — it stays in this browser session only."));
      var form = el("div", "token-form");
      var input = el("input", "text-input");
      input.type = "password"; input.placeholder = "Paste admin token";
      input.setAttribute("aria-label", "Admin token"); input.autocomplete = "off";
      var btn = el("button", "primary-btn", "Save & load");
      btn.type = "button";
      function submit() {
        if (!input.value.trim()) { input.focus(); return; }
        sessionSet(SS_ADMIN, input.value.trim());
        state.tokenCardShown = false;
        toast("Admin token saved for this session.");
        retry(true);
      }
      btn.addEventListener("click", submit);
      input.addEventListener("keydown", function (ev) { if (ev.key === "Enter") submit(); });
      form.appendChild(input); form.appendChild(btn);
      wrap.appendChild(form);
      return wrap;
    }
    if (err && err.status === 404 && err.assumed) {
      wrap.appendChild(stateIcon("puzzle"));
      wrap.appendChild(el("h3", null, "Not wired in this build yet"));
      wrap.appendChild(el("p", null,
        "The screen is ready, but the backend route " + (err.path || "") +
        " does not exist in this build yet, so there is no live data to show. " +
        "Nothing is faked here — once the route lands, this page fills in automatically."));
      var actions = el("div", "state-actions");
      actions.appendChild(refreshBtn(function () { retry(true); }));
      wrap.appendChild(actions);
      return wrap;
    }
    if (!err) { // plain empty state; caller passes message via context
      wrap.appendChild(stateIcon("empty"));
      wrap.appendChild(el("h3", null, (context && context.title) || "Nothing here yet"));
      wrap.appendChild(el("p", null, (context && context.body) || ""));
      if (retry) {
        var a2 = el("div", "state-actions");
        a2.appendChild(refreshBtn(function () { retry(true); }));
        wrap.appendChild(a2);
      }
      return wrap;
    }
    wrap.appendChild(stateIcon("alert"));
    wrap.appendChild(el("h3", null, "Could not load"));
    wrap.appendChild(el("p", null, err.message || "Something went wrong."));
    var a3 = el("div", "state-actions");
    var rb = el("button", "primary-btn", "Try again");
    rb.type = "button";
    rb.addEventListener("click", function () {
      var panel = rb.closest ? rb.closest(".panel") : null;
      if (!busyButton(rb, "Loading…")) return;
      if (panel) refocusWhenReady(panel.id, ".refresh-btn, .state-card .primary-btn");
      retry(true);
    });
    a3.appendChild(rb); wrap.appendChild(a3);
    return wrap;
  }

  // Wrong-token screens: once a token card is on a panel, its action
  // buttons must not stay clickable only to fail (wave 21). Refresh
  // and the token form itself stay live.
  function sweepAuthLock(panel) {
    if (!panel || !panel.querySelector || !panel.querySelector(".token-card")) return;
    panel.querySelectorAll("button").forEach(function (b) {
      if (b.classList.contains("refresh-btn") || b.closest(".token-form")) return;
      b.disabled = true;
      b.title = "Add the admin token first";
    });
    panel.querySelectorAll("input, textarea, select").forEach(function (n) {
      if (!n.closest(".token-form")) n.disabled = true;
    });
  }
  // No token at all: one honest gate instead of firing 401s from
  // every sub-card (also stops inflating the bug monitor).
  function tokenGate(panel, title, sub, renderer) {
    if (adminToken()) return false;
    state.tokenCardShown = false;
    setPanelBusy(panel, false);
    panel.innerHTML = "";
    panel.appendChild(pageHead(title, sub,
      [refreshBtn(function () { renderer(true); })]));
    var err = new Error("Admin token needed"); err.status = 401;
    panel.appendChild(stateCard(err, renderer, title));
    panel.appendChild(el("p", "small muted",
      "Actions on this screen stay disabled until the token is added. " +
      "Chat works without it; the header shows gateway connection only."));
    return true;
  }
  function closeOverlays() {
    $("sidebar").classList.remove("open");
    $("activity-panel").classList.remove("open");
    $("sidebar-toggle").setAttribute("aria-expanded", "false");
    $("activity-toggle").setAttribute("aria-expanded", "false");
  }

  /* ---------- navigation / shell ---------- */
  function buildRail() {
    var box = $("rail-tabs");
    box.innerHTML = "";
    L.SECTIONS.forEach(function (sec, i) {
      var b = el("button", "rail-tab");
      b.type = "button";
      b.id = "tab-" + sec.id;
      b.setAttribute("role", "tab");
      b.setAttribute("aria-controls", "panel-" + sec.id);
      b.setAttribute("aria-selected", sec.id === state.section ? "true" : "false");
      b.tabIndex = sec.id === state.section ? 0 : -1;
      b.title = sec.label + " (Alt+" + (i + 1) + ")";
      b.innerHTML = iconSvg(sec.id);
      b.appendChild(el("span", null, sec.label));
      b.addEventListener("click", function () { showSection(sec.id, true); });
      b.addEventListener("keydown", function (ev) {
        var idx = L.SECTIONS.indexOf(sec), next = null;
        if (ev.key === "ArrowDown" || ev.key === "ArrowRight") next = (idx + 1) % L.SECTIONS.length;
        if (ev.key === "ArrowUp" || ev.key === "ArrowLeft") next = (idx - 1 + L.SECTIONS.length) % L.SECTIONS.length;
        if (ev.key === "Home") next = 0;
        if (ev.key === "End") next = L.SECTIONS.length - 1;
        if (next !== null) {
          ev.preventDefault();
          showSection(L.SECTIONS[next].id, true);
          $("tab-" + L.SECTIONS[next].id).focus();
        }
      });
      box.appendChild(b);
    });
  }
  var PAGE_RENDERERS = {};
  function showSection(id, pushHash, focusTitle) {
    var sec = L.sectionById(id);
    state.section = sec.id;
    document.body.setAttribute("data-section", sec.id);
    L.SECTIONS.forEach(function (s) {
      var panel = $("panel-" + s.id);
      if (panel) panel.hidden = s.id !== sec.id;
      var tab = $("tab-" + s.id);
      if (tab) {
        tab.setAttribute("aria-selected", s.id === sec.id ? "true" : "false");
        tab.tabIndex = s.id === sec.id ? 0 : -1;
      }
    });
    $("panel-title").textContent = sec.label;
    $("panel-subtitle").textContent = sec.subtitle;
    document.title = (sec.id === "chat" ? "Unified Chat" : "Unified — " + sec.label) + " — v0.1";
    var chatOnly = sec.id === "chat";
    $("model-picker").hidden = !chatOnly;
    $("agent-toggle-wrap").hidden = !chatOnly;
    if (pushHash && location.hash !== "#/" + sec.id) {
      try { history.replaceState(null, "", "#/" + sec.id); } catch (e) { location.hash = "#/" + sec.id; }
    }
    saveSettings();
    if (sec.id !== "pipeline" && state.pipelineTimer) {
      clearInterval(state.pipelineTimer); state.pipelineTimer = null;
    }
    state.tokenCardShown = false;
    if (PAGE_RENDERERS[sec.id]) PAGE_RENDERERS[sec.id]();
    if (focusTitle) $("panel-title").focus();
  }
  function sectionFromHash() {
    var m = /^#\/([a-z]+)/.exec(location.hash || "");
    return m ? L.sectionById(m[1]).id : null;
  }

  /* ================= CHAT ================= */
  function setConn(kind, text) {
    $("conn-status").className = "conn" + (kind === "ok" ? " ok" : kind === "bad" ? " bad" : "");
    $("conn-text").textContent = text;
  }
  function loadModels() {
    setConn("", t().checking);
    var seq = ++state.modelsSeq;
    return apiFetch(L.ENDPOINTS.models).then(function (payload) {
      if (seq !== state.modelsSeq) return; // a newer load superseded this one
      state.models = L.groupModels(payload);
      state.modelsLoaded = true;
      var all = state.models.gateway.concat(state.models.website);
      if (!all.some(function (m) { return m.id === state.model; }) && all.length && !state.model)
        state.model = all[0].id;
      setConn("ok", t().connected);
      renderModelGroups(); renderModelButton(); saveSettings();
    }).catch(function (err) {
      if (seq !== state.modelsSeq) return;
      state.modelsLoaded = false;
      setConn("bad", err && err.status === 401 ? "Key rejected" : t().disconnected);
      renderModelGroups(); renderModelButton();
    });
  }
  function renderModelButton() {
    $("model-button-name").textContent = state.model ? L.cleanModelName(state.model) : "Pick a model";
    $("model-button").title = state.model || "Choose a model";
  }
  function modelItems() {
    var query = $("model-search").value.trim().toLowerCase();
    var out = [];
    [["gateway", t().gatewayModels], ["website", t().websiteModels]].forEach(function (pair) {
      var items = state.models[pair[0]].filter(function (m) {
        return !query || m.id.toLowerCase().indexOf(query) !== -1 ||
               m.owner.toLowerCase().indexOf(query) !== -1;
      });
      if (items.length) out.push({ label: pair[1], items: items });
    });
    return out;
  }
  function renderModelGroups() {
    var box = $("model-groups");
    box.innerHTML = "";
    var groups = modelItems(), total = 0;
    groups.forEach(function (g) {
      total += g.items.length;
      box.appendChild(el("div", "model-group-label", g.label));
      g.items.forEach(function (m, mi) {
        var btn = el("button", "model-item" + (m.id === state.model ? " selected" : ""));
        btn.id = "model-opt-" + g.label.replace(/[^A-Za-z0-9_-]/g, "-") + "-" + mi;
        btn.type = "button";
        btn.setAttribute("role", "option");
        btn.setAttribute("aria-selected", m.id === state.model ? "true" : "false");
        btn.title = m.id;
        btn.appendChild(el("span", "m-name", m.name));
        if (m.owner) btn.appendChild(el("span", "m-owner", m.owner));
        if (m.id === state.model) btn.appendChild(iconEl("check", "m-check"));
        btn.addEventListener("click", function () { pickModel(m.id); });
        box.appendChild(btn);
      });
    });
    if (!total) box.appendChild(el("div", "model-empty",
      state.modelsLoaded ? t().noModels : t().modelsError + " Check Settings, then Refresh."));
  }
  function pickModel(id) {
    state.model = id; saveSettings();
    renderModelButton(); renderModelGroups(); closeModelMenu();
    $("input").focus();
  }
  function closeModelMenu(returnFocus) {
    var wasOpen = !$("model-menu").hidden;
    $("model-menu").hidden = true;
    $("model-button").setAttribute("aria-expanded", "false");
    $("model-search").removeAttribute("aria-activedescendant");
    // Never leave focus inside the hidden menu (Escape used to).
    if (wasOpen && (returnFocus ||
        $("model-menu").contains(document.activeElement)))
      $("model-button").focus();
  }

  function activeConv() {
    return state.conversations.find(function (c) { return c.id === state.activeId; }) || null;
  }
  function ensureConv() {
    var c = activeConv();
    if (c) return c;
    c = { id: L.newId("chat"), title: "", model: state.model, messages: [], updated: Date.now() };
    state.conversations.unshift(c);
    state.activeId = c.id;
    return c;
  }
  function touchConv(c) {
    c.updated = Date.now();
    c.title = L.conversationTitle(c.messages, t().untitled);
    state.conversations.sort(function (a, b) { return b.updated - a.updated; });
    saveHistory(); renderHistory();
  }
  function renderHistory() {
    var list = $("history-list");
    list.innerHTML = "";
    if (!state.conversations.length) {
      list.appendChild(el("div", "history-empty", t().noHistory));
      return;
    }
    state.conversations.forEach(function (c) {
      var row = el("div", "history-item" + (c.id === state.activeId ? " active" : ""));
      var title = el("button", "h-title", c.title || t().untitled);
      title.type = "button";
      title.title = title.textContent;
      if (c.id === state.activeId) title.setAttribute("aria-current", "true");
      var del = el("button", "h-del"); del.appendChild(iconEl("close"));
      del.type = "button"; del.title = t().deleteChat;
      del.setAttribute("aria-label", t().deleteChat + ": " + (c.title || t().untitled));
      del.addEventListener("click", function (ev) {
        ev.stopPropagation();
        if (state.busy && state.busyConvId === c.id) {
          toast("That conversation is still receiving a reply — stop it first, then delete.", true);
          return;
        }
        var idx = state.conversations.indexOf(c);
        state.conversations = state.conversations.filter(function (x) { return x.id !== c.id; });
        if (state.activeId === c.id)
          state.activeId = state.conversations.length ? state.conversations[0].id : null;
        saveHistory(); renderHistory(); renderMessages();
        var titles = $("history-list").querySelectorAll(".h-title");
        var next = titles[Math.min(idx, titles.length - 1)];
        (next || $("new-chat")).focus();
        toast("Conversation deleted.");
      });
      row.appendChild(title); row.appendChild(del);
      function open() {
        state.activeId = c.id;
        if (c.model) { state.model = c.model; renderModelButton(); }
        renderHistory(); renderMessages();
        closeOverlays();
      }
      title.addEventListener("click", open);
      list.appendChild(row);
    });
  }

  function messageText(m) {
    if (typeof m.content === "string") return m.content;
    if (Array.isArray(m.content))
      return m.content.filter(function (p) {
          return p && p.type === "text" && typeof p.text === "string";
        }).map(function (p) { return p.text; }).join("\n");
    return "";
  }
  var SUGGESTIONS = [
    "Explain what you can do in this app",
    "What is 128 * 46 + 7? Use a tool if you can",
    "Write a short plan for a 30-second product video",
    "Summarize the idea of a local-first AI gateway"
  ];
  function renderMessages() {
    var box = $("messages");
    box.innerHTML = "";
    var conv = activeConv();
    var visible = conv ? conv.messages.filter(function (m) {
      return m.role === "user" || (m.role === "assistant" && (messageText(m) || m.reasoning));
    }) : [];
    if (!visible.length) {
      var empty = el("div", "empty-state");
      var hero = el("div", "hero-mark"); hero.setAttribute("aria-hidden", "true");
      hero.innerHTML = iconSvg("spark"); empty.appendChild(hero);
      empty.appendChild(el("h2", null, t().emptyTitle));
      empty.appendChild(el("p", null, t().emptyHint));
      var sug = el("div", "suggestions");
      SUGGESTIONS.forEach(function (text) {
        var b = el("button", "suggestion", text);
        b.type = "button";
        b.addEventListener("click", function () {
          // Chips send immediately (wave 21: they only filled the
          // composer, which read as a dead button).
          $("input").value = text;
          autoGrow(); refreshSendState();
          if (state.busy || !state.model) { $("input").focus(); return; }
          send();
        });
        sug.appendChild(b);
      });
      empty.appendChild(sug);
      box.appendChild(empty);
      updateScrollBtn();
      return;
    }
    visible.forEach(function (m) { box.appendChild(messageEl(m)); });
    box.scrollTop = box.scrollHeight;
    updateScrollBtn();
  }
  function messageEl(m, streaming) {
    var row = el("div", "msg-row " + m.role);
    var avatar = el("div", "avatar", m.role === "user" ? "Y" : null);
    if (m.role !== "user") avatar.innerHTML = iconSvg("spark");
    avatar.setAttribute("aria-hidden", "true");
    if (m.role === "user") avatar.textContent = "Y";
    row.appendChild(avatar);
    var wrap = el("div", "msg");
    wrap.appendChild(el("div", "msg-who",
      m.role === "user" ? t().you
        : t().assistant + (m.model ? " · " + L.cleanModelName(m.model) : "")));
    if (m.reasoning) {
      var det = el("details", "thinking");
      if (streaming && !messageText(m)) det.open = true;
      det.appendChild(el("summary", null, t().thinking));
      det.appendChild(el("div", null, m.reasoning));
      wrap.appendChild(det);
    }
    var bubble = el("div", "bubble" + (streaming ? " cursor-blink" : ""));
    if (streaming && !messageText(m) && !m.reasoning) {
      var typing = el("span", "typing");
      typing.setAttribute("aria-label", "Waiting for the model");
      typing.innerHTML = "<i></i><i></i><i></i>";
      bubble.appendChild(typing);
    } else {
      bubble.innerHTML = L.renderMarkdown(messageText(m));
    }
    if (Array.isArray(m.content)) m.content.forEach(function (p) {
      if (p.type === "image_url")
        { var note = el("div", "att-note"); note.appendChild(iconEl("image"));
          note.appendChild(el("span", null, t().attachmentImage)); bubble.appendChild(note); }
    });
    wrap.appendChild(bubble);
    if (!streaming && m.role === "assistant" && messageText(m)) {
      var foot = el("div", "msg-foot");
      var copy = iconBtn("copy-btn", "copy", t().copy);
      copy.addEventListener("click", function () {
        function done(ok) {
          copy.innerHTML = "";
          copy.appendChild(iconEl(ok ? "check" : "alert"));
          copy.appendChild(el("span", "btn-label", ok ? t().copied : "Copy failed"));
          if (!ok) toast("Copy failed — select the text and copy it manually.", true);
          setTimeout(function () {
            copy.innerHTML = "";
            copy.appendChild(iconEl("copy"));
            copy.appendChild(el("span", "btn-label", t().copy));
          }, 1800);
        }
        if (navigator.clipboard && navigator.clipboard.writeText)
          navigator.clipboard.writeText(messageText(m)).then(
            function () { done(true); }, function () { done(false); });
        else done(false);
      });
      foot.appendChild(copy);
      if (m.usage) foot.appendChild(el("span", null,
        t().usage + ": " + t().promptTokens + " " + (m.usage.prompt_tokens || 0) +
        " · " + t().completionTokens + " " + (m.usage.completion_tokens || 0)));
      wrap.appendChild(foot);
    }
    row.appendChild(wrap);
    return row;
  }
  function updateScrollBtn() {
    var box = $("messages");
    var away = box.scrollHeight - box.scrollTop - box.clientHeight > 240;
    $("scroll-bottom").hidden = !away;
  }

  /* activity timeline */
  function activity(kind, label, detail) {
    var list = $("activity-list");
    var li = el("li", kind || "");
    li.appendChild(el("span", "a-kind", label));
    li.appendChild(el("span", "a-time", new Date().toLocaleTimeString("en-GB")));
    if (detail) li.appendChild(el("div", "a-detail", detail));
    list.appendChild(li);
    while (list.children.length > 120) list.removeChild(list.firstChild);
    li.scrollIntoView({ block: "nearest" });
    $("activity-empty").hidden = list.children.length > 0;
    var clr = $("activity-clear");
    clr.disabled = list.children.length === 0;
    clr.title = clr.disabled ? "Nothing to clear yet" : "Clear the activity timeline";
  }

  /* attachments */
  function renderChips() {
    var box = $("attachment-chips");
    box.innerHTML = "";
    state.attachments.forEach(function (att, i) {
      var chip = el("span", "chip");
      var name = el("span", "chip-name");
      name.appendChild(iconEl(L.isImageType(att.mime) ? "image" : "file"));
      name.appendChild(el("span", null, att.name + " · " + L.fmtBytes(att.size)));
      name.title = att.name;
      var rm = el("button", null); rm.appendChild(iconEl("close"));
      rm.type = "button"; rm.title = t().removeAttachment;
      rm.setAttribute("aria-label", t().removeAttachment + " " + att.name);
      rm.addEventListener("click", function () {
        state.attachments.splice(i, 1); renderChips(); refreshSendState();
      });
      chip.appendChild(name); chip.appendChild(rm);
      box.appendChild(chip);
    });
  }
  var pendingFiles = 0;
  function addFiles(files) {
    Array.prototype.forEach.call(files, function (file) {
      // Count in-flight reads too: checking only finished
      // attachments let a 10-file drop exceed MAX_FILES.
      if (state.attachments.length + pendingFiles >= L.MAX_FILES) {
        showError(t().tooManyFiles); return;
      }
      if (file.size > L.MAX_FILE_BYTES) { showError(t().fileTooLarge + " (" + file.name + ")"); return; }
      pendingFiles++;
      var reader = new FileReader();
      reader.onerror = function () {
        pendingFiles--;
        showError("Could not read file (" + file.name + ").");
      };
      reader.onload = function () {
        pendingFiles--;
        var dataUrl = String(reader.result || "");
        var base64 = dataUrl.slice(dataUrl.indexOf(",") + 1);
        var att = { name: file.name, mime: file.type || "", size: file.size, base64: base64 };
        if (L.isTextType(att.mime, att.name)) {
          try { att.text = decodeURIComponent(escape(atob(base64))); }
          catch (e) { try { att.text = atob(base64); } catch (e2) {} }
        }
        state.attachments.push(att);
        renderChips(); refreshSendState();
      };
      reader.readAsDataURL(file);
    });
  }
  function showError(msg, retryable) {
    $("error-text").textContent = t().errorPrefix + ": " + msg;
    $("error-retry").hidden = !retryable;
    $("error-banner").hidden = false;
  }
  function hideError() { $("error-banner").hidden = true; }
  function refreshSendState() {
    $("send-btn").disabled = state.busy ||
      (!$("input").value.trim() && !state.attachments.length);
  }
  function setBusy(busy) {
    state.busy = busy;
    $("stop-btn").hidden = !busy;
    $("activity-live").hidden = !busy;
    refreshSendState();
  }

  function streamOnce(conv, draftEl, noTools) {
    var body = L.buildChatRequest({
      model: state.model, messages: conv.messages,
      systemPrompt: state.systemPrompt, temperature: state.temperature,
      agentMode: state.agentMode && !noTools
    });
    var acc = L.createAccumulator();
    var parser = L.createSseParser();
    var sawFirst = false, started = Date.now();
    activity("", t().activityWaiting, state.model);
    var headers = { "Content-Type": "application/json" };
    var vk = virtualKey(); if (vk) headers["Authorization"] = "Bearer " + vk;
    return fetch(L.apiUrl(state.baseUrl, L.ENDPOINTS.chat.path), {
      method: "POST", headers: headers, body: JSON.stringify(body),
      signal: state.abort.signal
      }).then(function (res) {
        if (!res.ok) return res.text().then(function (text) {
          var msg = text;
          try { var p = JSON.parse(text); msg = L.displayText(p.error) || p.en || text; }
          catch (e) {}
          msg = L.humanizeErrorMessage(msg);
          var err = new Error(String(msg || ("HTTP " + res.status)).slice(0, 300));
          err.status = res.status;
          throw err;
        });
        if (!res.body || !res.body.getReader) {
          return res.text().then(function (text) {
            parser.feed(text).concat(parser.flush()).forEach(function (ev) { acc.apply(ev); });
            return acc;
          });
        }
        var reader = res.body.getReader();
        var decoder = new TextDecoder();
        function pump() {
          return reader.read().then(function (chunk) {
            if (chunk.done) {
              parser.flush().forEach(function (ev) { acc.apply(ev); });
              return acc;
            }
            parser.feed(decoder.decode(chunk.value, { stream: true })).forEach(function (ev) {
              var delta = acc.apply(ev);
              if (!sawFirst && (delta.content || delta.reasoning)) {
                sawFirst = true;
                activity("", t().activityStreaming,
                  "first token after " + L.fmtDurationMs(Date.now() - started));
              }
            });
            updateDraft(draftEl, acc);
            return pump();
          });
        }
        return pump();
      }).then(function (done) {
        if (done.error) throw new Error(done.error);
        return done;
      });
  }
  function updateDraft(draftEl, acc) {
    var draft = { role: "assistant", content: acc.content || acc.refusal,
                  reasoning: acc.reasoning, model: state.model };
    var fresh = messageEl(draft, true);
    (updateDraft.current || draftEl).replaceWith(fresh);
    updateDraft.current = fresh;
    var box = $("messages");
    var nearBottom = box.scrollHeight - box.scrollTop - box.clientHeight < 320;
    if (nearBottom) box.scrollTop = box.scrollHeight;
    updateScrollBtn();
  }
  function send() {
    if (state.busy) return;
    var text = $("input").value.trim();
    if (!text && !state.attachments.length) return;
    if (!state.model) { showError(t().pickModelFirst); return; }
    hideError();
    var conv = ensureConv();
    conv.model = state.model;
    conv.messages.push(L.userMessage(text, state.attachments));
    state.attachments = [];
    renderChips(); refreshSendState();
    $("input").value = "";
    autoGrow();
    touchConv(conv);
    renderMessages();
    runTurn(conv);
  }
  function runTurn(conv) {
    state.busyConvId = conv.id;
    setBusy(true);
    state.abort = new AbortController();
    var rounds = 0;
    function round(noTools) {
      rounds++;
      var box = $("messages");
      var draftEl = messageEl({ role: "assistant", content: "", model: state.model }, true);
      box.appendChild(draftEl);
      box.scrollTop = box.scrollHeight;
      updateDraft.current = draftEl;
      return streamOnce(conv, draftEl, noTools).then(function (acc) {
        var toolCalls = acc.toolCallsList();
        var assistantMsg = {
          role: "assistant", content: acc.content || acc.refusal || "",
          reasoning: acc.reasoning || undefined, model: state.model,
          usage: acc.usage || undefined
        };
        if (toolCalls.length) assistantMsg.tool_calls = toolCalls;
        conv.messages.push(assistantMsg);
        touchConv(conv);
        renderMessages();
        if (state.agentMode && toolCalls.length && rounds < 8) {
          toolCalls.forEach(function (tc) {
            activity("tool", t().activityToolCall + ": " + tc.function.name, tc.function.arguments);
            var result = L.runTool(tc.function.name, tc.function.arguments);
            activity(result.ok ? "tool" : "error",
              t().activityToolResult + (result.ok ? " (ok): " : " (failed): ") + tc.function.name, result.content);
            conv.messages.push({ role: "tool", tool_call_id: tc.id,
                                 name: tc.function.name, content: result.content });
          });
          touchConv(conv);
          return round();
        }
        activity("done", t().activityDone,
          acc.finishReason ? "finish_reason: " + acc.finishReason : "");
        state.busyConvId = null;
        setBusy(false);
      });
    }
    round(false).catch(function (err) {
      // A model/gateway that rejects tools must not dead-end Agent
      // mode: retry the same turn once without tools and say so.
      if (state.agentMode && err && (err.status === 400 || err.status === 422) &&
          /tool/i.test(err.message || "")) {
        activity("tool", "Model rejected tools — retrying without tools", err.message);
        toast("This model does not accept tools; retrying without them.");
        return round(true).catch(function (err2) { throw err2; });
      }
      throw err;
    }).catch(function (err) {
      state.busyConvId = null;
      renderMessages();
      setBusy(false);
      if (err && err.name === "AbortError") { activity("", t().activityStopped, ""); return; }
      var msg = err && err.status === 401 ? t().authError
        : err && err.message && err.message !== "Failed to fetch" ? err.message
        : t().networkError;
      activity("error", t().activityError, msg);
      state.lastFailed = conv.id;
      showError(msg, true);
    });
  }
  function autoGrow() {
    var input = $("input");
    input.style.height = "auto";
    input.style.height = Math.min(input.scrollHeight, 180) + "px";
  }

  /* ================= CONSOLE ================= */
  function sectionRows(status) {
    // Real /admin/status shape (wave 21): sections is an OBJECT map
    // {gateway:{role,providers,...}, media:{tools,...}, ...} with no
    // ok/status field — the old array-only reader rendered it empty.
    function detailFor(key, v) {
      var bits = [];
      if (typeof v.providers === "number") bits.push(v.providers + " provider(s)");
      if (Array.isArray(v.models)) bits.push(v.models.length + " model(s)");
      if (typeof v.tools === "number") bits.push(v.tools + " tools");
      if (typeof v.dispatchable === "number") bits.push(v.dispatchable + " dispatchable");
      if (typeof v.feeds_configured === "number")
        bits.push(v.feeds_configured + " feed(s) configured");
      if (typeof v.sites === "number") bits.push(v.sites + " sites, " + (v.mapped || 0) + " mapped");
      if (typeof v.surfaces === "number") bits.push(v.surfaces + " surfaces");
      if (Array.isArray(v.probes) && v.probes.length)
        bits.push("probes: " + v.probes.join(", "));
      if (typeof v.mcp_tools === "number") bits.push(v.mcp_tools + " MCP tools");
      if (v.execution_mode) bits.push(L.displayText(v.execution_mode));
      if (v.token_configured === true) bits.push("bot token configured");
      if (v.token_configured === false) bits.push("bot token not set");
      if (v.live_proven === false && key === "agent_behavior")
        bits.push("live proof pending");
      ["dag", "memory", "verifier"].forEach(function (k) {
        if (v[k] === true) bits.push(k);
      });
      if (!bits.length) {
        var d = L.displayText(L.pick(v, ["detail", "en", "message", "note"], ""));
        if (d) bits.push(d);
      }
      return bits.join(" · ");
    }
    function stateFor(key, v) {
      var raw = L.pick(v, ["status", "state", "health"], null);
      if (raw) return String(raw);
      if (v.ok === true) return "ok";
      if (v.ok === false) return "bad";
      if (key === "telegram" && v.token_configured === false) return "not configured";
      if (key === "agent_behavior" && v.live_proven === false) return "guide";
      if (key === "news" && v.feeds_configured === 0) return "no feeds yet";
      return "ready";
    }
    var secs = status && status.sections;
    if (secs && typeof secs === "object" && !Array.isArray(secs)) {
      return Object.keys(secs).map(function (key) {
        var v = (secs[key] && typeof secs[key] === "object") ? secs[key] : {};
        var st = stateFor(key, v);
        return [L.sectionDisplayName(key),
                badge(st, /not configured|no feeds|guide/.test(st) ? "warn" : undefined),
                detailFor(key, v)];
      });
    }
    var arr = L.pickArray(status, ["sections", "section_status", "components"]);
    if (arr.length) return arr.map(function (row) {
      if (typeof row === "string") return [L.sectionDisplayName(row), badge("unknown", "warn"), ""];
      row = row || {};
      var key = String(L.pick(row, ["name", "section", "id"], "section"));
      return [L.sectionDisplayName(key), badge(stateFor(key, row)), detailFor(key, row)];
    });
    return [];
  }
  PAGE_RENDERERS.console = function (force) {
    var panel = $("panel-console");
    if (freshEnough(panel, force)) return;
    if (tokenGate(panel, "Console",
      "Live health of every section, from the local admin API.",
      PAGE_RENDERERS.console)) return;
    setPanelBusy(panel, true);
    var seq = (state.pageSeq.console = (state.pageSeq.console || 0) + 1);
    panel.innerHTML = "";
    panel.appendChild(pageHead("Console",
      "Live health of every section, from the local admin API. Overview, live traffic and system cards; issue triage writes only the monitor sidecar.",
      [updatedNote(), refreshBtn(function () { PAGE_RENDERERS.console(true); })]));
    panel.appendChild(skeletonGrid(4));
    var calls = {
      status: apiFetch(L.ENDPOINTS.adminStatus),
      health: apiFetch(L.ENDPOINTS.adminHealth),
      doctor: apiFetch(L.ENDPOINTS.adminDoctor),
      usage: apiFetch(L.ENDPOINTS.adminUsage),
      models: apiFetch(L.ENDPOINTS.adminModels),
      issues: apiFetch(L.ENDPOINTS.adminIssues),
      ledger: apiFetch(L.ENDPOINTS.adminLedger)
    };
    var keys = Object.keys(calls);
    // Progressive render (wave 21: panel sat on "Loading…" while the
    // slow doctor call finished). Status/health render first; the
    // remaining cards fill in as each call settles.
    var settled = {};
    keys.forEach(function (k) {
      settled[k] = calls[k].then(function (v) { return { ok: true, value: v }; },
                                 function (e) { return { ok: false, error: e }; });
    });
    Promise.all([settled.status, settled.health]).then(function (first) {
      if (state.pageSeq.console !== seq || state.section !== "console") return null;
      return Promise.all(keys.map(function (k) {
        return k === "status" || k === "health"
          ? Promise.resolve(first[k === "status" ? 0 : 1])
          : Promise.race([settled[k],
              new Promise(function (res) {
                setTimeout(function () { res({ ok: false, pending: true }); }, 1);
              })]);
      }));
    }).then(function (results) {
      if (!results) return;
      if (state.pageSeq.console !== seq || state.section !== "console") return;
      var data = {};
      keys.forEach(function (k, i) { data[k] = results[i]; });
      panel.innerHTML = "";
      panel.appendChild(pageHead("Console",
        "Live health of every section, from the local admin API. Overview, live traffic and system cards; issue triage writes only the monitor sidecar.",
        [updatedNote(), refreshBtn(function () { PAGE_RENDERERS.console(true); })]));
      if (!data.status.ok && !data.health.ok) {
        setPanelBusy(panel, false);
        panel.appendChild(stateCard(data.status.error, PAGE_RENDERERS.console, "The Console"));
        return;
      }
      // Standard tabs: Overview (below) / Live / System. Live and
      // System lazy-load their real routes on first open only.
      var ovPane = el("div", "tab-pane");
      var livePane = el("div", "tab-pane");
      var sysPane = el("div", "tab-pane");
      var loaded = {};
      var tabs = tabBar([
        { id: "console-overview", label: "Overview", pane: ovPane },
        { id: "console-live", label: "Live & breakers", pane: livePane },
        { id: "console-system", label: "System", pane: sysPane }
      ], function (id) {
        if (id === "console-live" && !loaded.live) { loaded.live = true; loadConsoleLive(livePane); }
        if (id === "console-system" && !loaded.system) { loaded.system = true; loadConsoleSystem(sysPane); }
      }, "Console views");
      panel.appendChild(tabs.bar);
      panel.appendChild(ovPane); panel.appendChild(livePane); panel.appendChild(sysPane);
      var status = data.status.ok ? data.status.value : {};
      var health = data.health.ok ? data.health.value : {};
      var usage = data.usage.ok ? data.usage.value : {};
      var live = (status && status.live) || {};
      var liveUsage = live.usage || {};
      var gw = health.gateway || {};
      var stats = el("div", "grid stats");
      stats.appendChild(statCard("Gateway",
        !data.health.ok ? "Unknown" : health.ok === false ? "Down" : "Up",
        !data.health.ok ? "health check failed"
          : "127.0.0.1" + (gw.port ? ":" + gw.port : "") +
            (gw.tls && gw.tls.enabled ? " · HTTPS on" : "")));
      stats.appendChild(statCard("Uptime", L.fmtDurationMs(
        L.pick(live, ["uptime_ms"], L.pick(health.live || {}, ["uptime_ms"], null))), "this process"));
      stats.appendChild(statCard("Chat requests", L.fmtNumber(
        L.pick(liveUsage, ["chat_requests", "requests"], L.pick(usage, ["chat_requests", "requests", "total_requests"], null))),
        L.fmtNumber(L.pick(liveUsage, ["chat_failed", "failed"], null)) + " failed"));
      stats.appendChild(statCard("Models enabled", L.fmtNumber(
        L.pick(gw, ["models_enabled"], null)),
        L.fmtNumber(L.pick(gw, ["providers_enabled"], null)) + " of " +
        L.fmtNumber(L.pick(gw, ["providers_total"], null)) + " providers"));
      stats.appendChild(statCard("Bugs recorded", L.fmtNumber(
        L.pick(status, ["bugs_recorded"], null)), "in the local bug monitor"));
      ovPane.appendChild(stats);

      var grid = el("div", "grid two");
      var secCard = card("Sections", "from /admin/status");
      var rows = sectionRows(status);
      if (rows.length) secCard.appendChild(dataTable(["Section", "State", "Detail"], rows));
      else secCard.appendChild(el("p", "muted", "The status payload carried no per-section rows."));
      grid.appendChild(secCard);

      function doctorCard(res) {
        var docCard = card("Doctor checks", "from /admin/doctor");
        docCard.dataset.pendingKey = "doctor";
        if (res.pending) {
          docCard.appendChild(el("p", "muted", "Loading doctor checks…"));
          return docCard;
        }
        if (res.ok) {
          var dv = res.value || {};
          if (dv.summary) docCard.appendChild(el("p", "small muted",
            (dv.summary.pass || 0) + " pass · " + (dv.summary.warn || 0) +
            " warn · " + (dv.summary.fail || 0) + " fail"));
          var checks = L.pickArray(dv, ["checks", "results", "items"]);
          if (checks.length) docCard.appendChild(dataTable(["Check", "Result", "Detail"],
            checks.slice(0, 30).map(function (c) {
              c = c || {};
              // detail/hint are {en,fa} objects (wave 21 [object Object]).
              var detail = L.displayText(c.detail) ||
                L.displayText(L.pick(c, ["en", "message"], ""));
              var hint = L.displayText(c.hint);
              return [String(L.pick(c, ["id", "name", "check"], "check")),
                      badge(String(L.pick(c, ["status", "result", "state"], c.ok ? "ok" : "bad"))),
                      detail + (hint ? " — " + hint : "")];
            })));
          else docCard.appendChild(el("p", "muted", "No doctor checks reported."));
        } else docCard.appendChild(stateCard(res.error, PAGE_RENDERERS.console, "Doctor checks"));
        return docCard;
      }
      grid.appendChild(doctorCard(data.doctor));
      ovPane.appendChild(grid);

      var grid2 = el("div", "grid two");
      function usageCard(res) {
      var useCard = card("Usage", "from /admin/usage");
      useCard.dataset.pendingKey = "usage";
      if (res.pending) { useCard.appendChild(el("p", "muted", "Loading usage…")); return useCard; }
      if (res.ok) {
        var pairs = [];
        (function walk(obj, prefix, depth) {
          if (!obj || typeof obj !== "object" || depth > 2 || pairs.length > 18) return;
          Object.keys(obj).forEach(function (k) {
            var v = obj[k];
            if (typeof v === "number") pairs.push([L.titleCase(prefix + k), L.fmtNumber(v)]);
            else if (v && typeof v === "object" && !Array.isArray(v)) walk(v, prefix + k + " ", depth + 1);
          });
        })(res.value || {}, "", 0);
        useCard.appendChild(pairs.length ? kvList(pairs)
          : el("p", "muted", "No usage recorded yet in this process."));
      } else useCard.appendChild(stateCard(res.error, PAGE_RENDERERS.console, "Usage"));
      return useCard;
      }
      grid2.appendChild(usageCard(data.usage));

      function issuesCard(res) {
      var issCard = card("Monitor issues", "from /admin/monitor/issues");
      issCard.dataset.pendingKey = "issues";
      if (res.pending) { issCard.appendChild(el("p", "muted", "Loading monitor issues…")); return issCard; }
      if (res.ok) {
        var iv = res.value || {};
        var counts = ["open", "resolved", "ignored", "snoozed", "regressed"]
          .filter(function (k) { return typeof iv[k + "_count"] === "number"; })
          .map(function (k) { return iv[k + "_count"] + " " + k; }).join(" · ");
        if (counts) issCard.appendChild(el("p", "small muted", counts +
          (iv.truncated ? " · scan truncated, counts cover the scanned prefix" : "")));
        var issues = L.pickArray(iv, ["issues", "groups", "items", "data"])
          .map(L.normalizeIssue);
        if (issues.length) issCard.appendChild(dataTable(
          ["Issue", "Section", "Count", "State", "Triage"],
          issues.slice(0, 15).map(function (it) {
            var sel = el("select", "select-input triage-select");
            sel.setAttribute("aria-label", "Triage status for " + it.title);
            L.ISSUE_STATUSES.forEach(function (st) {
              var o = el("option", null, st); o.value = st;
              if (st === it.status) o.selected = true;
              sel.appendChild(o);
            });
            if (!it.fingerprint) sel.disabled = true;
            sel.addEventListener("change", function () {
              var wanted = sel.value, before = it.status;
              sel.disabled = true;
              apiFetch(L.ENDPOINTS.issueStatus, { method: "POST",
                body: { fingerprint: it.fingerprint, status: wanted } })
                .then(function (res) {
                  it.status = (res && res.status) || wanted;
                  sel.value = it.status;
                  toast("Issue marked " + it.status + ".");
                })
                .catch(function (err) {
                  sel.value = before;
                  toast("Triage failed: " + err.message, true);
                })
                .then(function () { sel.disabled = false; });
            });
            return [it.title.slice(0, 90) + (it.regressed ? " (regressed)" : ""),
                    it.section ? L.sectionDisplayName(it.section) : "—",
                    L.fmtNumber(it.count),
                    badge(it.status), sel];
          })));
        else issCard.appendChild(el("p", "muted", "No grouped issues. The monitor is quiet — good sign."));
      } else issCard.appendChild(stateCard(res.error, PAGE_RENDERERS.console, "Monitor issues"));
      return issCard;
      }
      grid2.appendChild(issuesCard(data.issues));
      ovPane.appendChild(grid2);

      function modelsCard(res) {
      var modCard = card("Providers & models", "from /admin/models");
      modCard.dataset.pendingKey = "models";
      if (res.pending) { modCard.appendChild(el("p", "muted", "Loading providers…")); return modCard; }
      if (res.ok) {
        var providers = L.pickArray(res.value, ["providers"]);
        if (providers.length) modCard.appendChild(dataTable(["Provider", "Kind", "State", "Models", "Key env"],
          providers.map(function (p) {
            p = p || {};
            return [String(L.pick(p, ["id", "name"], "provider")),
                    String(L.pick(p, ["kind", "type"], "")),
                    badge(p.enabled === false ? "disabled" : "enabled"),
                    L.pickArray(p, ["models"]).map(String).join(", ") || "—",
                    p.api_key_env ? String(p.api_key_env) + (p.api_key_env_set ? " (set)" : " (not set)") : "—"];
          })));
        else modCard.appendChild(el("p", "muted", "No providers configured yet. The built-in echo model still answers in Chat."));
      } else modCard.appendChild(stateCard(res.error, PAGE_RENDERERS.console, "Providers"));
      return modCard;
      }
      ovPane.appendChild(modelsCard(data.models));

      function ledgerCard(res) {
      var ledCard = card("Ledger by model", "from /admin/ledger?group=model");
      ledCard.dataset.pendingKey = "ledger";
      if (res.pending) { ledCard.appendChild(el("p", "muted", "Loading ledger…")); return ledCard; }
      if (res.ok) {
        var rowsL = L.pickArray(res.value, ["rows", "groups", "items", "data", "ledger"])
          .map(L.ledgerRow);
        if (rowsL.length) ledCard.appendChild(dataTable(
          ["Model", "Requests", "Errors", "Tokens", "Cost (estimate)"],
          rowsL.slice(0, 20).map(function (r) {
            return [r.key, L.fmtNumber(r.requests), L.fmtNumber(r.errors),
                    L.fmtNumber(r.tokens), r.cost];
          })));
        else ledCard.appendChild(el("p", "muted",
          res.value && res.value.available === false
            ? "Ledger unavailable: " + (res.value.reason || "recording is off") + "."
            : "The ledger is empty until real requests flow through the gateway."));
      } else ledCard.appendChild(stateCard(res.error, PAGE_RENDERERS.console, "The ledger"));
      return ledCard;
      }
      ovPane.appendChild(ledgerCard(data.ledger));
      // Fill pending cards in place as their calls settle.
      var builders = { doctor: doctorCard, usage: usageCard, issues: issuesCard,
                       models: modelsCard, ledger: ledgerCard };
      var pendingKeys = keys.filter(function (k) { return data[k].pending; });
      pendingKeys.forEach(function (k) {
        settled[k].then(function (res) {
          if (state.pageSeq.console !== seq || state.section !== "console") return;
          data[k] = res;
          var old = panel.querySelector('[data-pending-key="' + k + '"]');
          if (old && builders[k]) old.replaceWith(builders[k](res));
          sweepAuthLock(panel);
          if (keys.every(function (x) { return data[x].ok; })) markLoaded(panel);
        });
      });
      // Cache only a fully successful load: a partial failure must
      // retry on revisit, not pose as fresh for 15 s.
      if (keys.every(function (k) { return data[k].ok; })) markLoaded(panel);
      else setPanelBusy(panel, false);
    });
  };

  // Console "Live & breakers" tab: /admin/live + /admin/circuit-breaker
  // + /admin/monitor/tail (all real routes, lazy-loaded on first open).
  function paneHead(pane, title, reload) {
    var row = el("div", "toolbar");
    row.appendChild(el("h3", "pane-title", title));
    row.appendChild(el("div", "spacer"));
    row.appendChild(refreshBtn(reload));
    pane.appendChild(row);
  }
  function loadConsoleLive(pane) {
    pane.innerHTML = ""; pane.setAttribute("aria-busy", "true");
    paneHead(pane, "Live traffic", function () { loadConsoleLive(pane); });
    pane.appendChild(skeletonGrid(3, "cards"));
    Promise.all([
      settle(apiFetch(L.ENDPOINTS.adminLive)),
      settle(apiFetch(L.ENDPOINTS.adminCircuit)),
      settle(apiFetch(L.ENDPOINTS.adminTail))
    ]).then(function (res) {
      if (state.section !== "console") return;
      pane.innerHTML = ""; pane.setAttribute("aria-busy", "false");
      paneHead(pane, "Live traffic", function () { loadConsoleLive(pane); });
      var retry = function () { loadConsoleLive(pane); };
      var live = res[0], circuit = res[1], tail = res[2];
      if (live.ok) {
        var v = live.value || {}, http = v.http || {};
        var stats = el("div", "grid stats");
        stats.appendChild(statCard("Uptime", L.fmtDurationMs(v.uptime_ms), "this process"));
        stats.appendChild(statCard("HTTP requests", L.fmtNumber(http.requests),
          L.fmtNumber(http.errors) + " errors"));
        var usage = v.usage || {};
        stats.appendChild(statCard("Chat requests",
          L.fmtNumber(L.pick(usage, ["chat_requests", "requests"], null)),
          L.fmtNumber(L.pick(usage, ["chat_failed", "failed"], null)) + " failed"));
        pane.appendChild(stats);
        var routes = L.pickArray(http, ["by_route"]);
        var rc = card("Requests by route", "from /admin/live");
        if (routes.length) rc.appendChild(dataTable(["Route", "OK", "Errors"],
          routes.slice(0, 20).map(function (r) {
            r = r || {};
            return [String(L.pick(r, ["route"], "—")), L.fmtNumber(r.ok),
                    L.fmtNumber(r.errors)];
          })));
        else rc.appendChild(el("p", "muted", "No HTTP traffic recorded yet in this process."));
        pane.appendChild(rc);
      } else pane.appendChild(stateCard(live.error, retry, "Live traffic"));

      var bc = card("Circuit breakers", "from /admin/circuit-breaker");
      if (circuit.ok) {
        var providers = L.pickArray(circuit.value, ["providers"]);
        if (providers.length) bc.appendChild(dataTable(
          ["Provider", "Kind", "Breaker", "Failures in a row", "Opens", "Last error"],
          providers.map(function (pr) {
            pr = pr || {};
            return [String(L.pick(pr, ["provider", "id"], "provider")),
                    String(L.pick(pr, ["kind"], "")),
                    // Breaker semantics invert statusKind: closed is
                    // healthy, open is refusing traffic.
                    badge(String(L.pick(pr, ["state"], "closed")),
                      pr.state === "open" ? "bad"
                      : pr.state === "closed" ? "ok" : "warn"),
                    L.fmtNumber(pr.consecutive_failures),
                    L.fmtNumber(pr.opens),
                    String(L.pick(pr, ["last_error_code"], "") || "—")];
          })));
        else bc.appendChild(el("p", "muted", "No providers configured, so no breakers to watch."));
        var note = circuit.value && circuit.value.note;
        if (note && note.en) bc.appendChild(el("p", "small muted", String(note.en)));
      } else bc.appendChild(stateCard(circuit.error, retry, "Circuit breakers"));
      pane.appendChild(bc);

      var tc = card("Monitor tail", "from /admin/monitor/tail?limit=20");
      if (tail.ok) {
        var tv = tail.value || {};
        var events = L.pickArray(tv, ["events"]);
        if (typeof tv.total_matching === "number")
          tc.appendChild(el("p", "small muted", "Showing the latest " + events.length +
            " of " + tv.total_matching + " monitor events" +
            (tv.malformed_lines ? " (" + tv.malformed_lines + " malformed lines skipped)" : "") + "."));
        if (events.length) tc.appendChild(dataTable(["When", "Section", "Event", "Detail"],
          events.slice().reverse().slice(0, 20).map(function (e) {
            e = e || {};
            return [L.fmtWhen(L.pick(e, ["ts_ms", "timestamp_ms", "ts", "time"], "")) || "—",
                    String(L.pick(e, ["section"], "—")),
                    String(L.pick(e, ["operation", "kind", "code", "event"], "event")).slice(0, 60),
                    String(L.pick(e, ["en", "message", "detail", "error"], "")).slice(0, 90)];
          })));
        else tc.appendChild(el("p", "muted", "The monitor file has no events yet."));
      } else tc.appendChild(stateCard(tail.error, retry, "Monitor tail"));
      pane.appendChild(tc);
    });
  }
  // Console "System" tab: engines + agent pack + config + companion.
  function loadConsoleSystem(pane) {
    pane.innerHTML = ""; pane.setAttribute("aria-busy", "true");
    paneHead(pane, "System", function () { loadConsoleSystem(pane); });
    pane.appendChild(skeletonGrid(3, "cards"));
    Promise.all([
      settle(apiFetch(L.ENDPOINTS.adminEngines)),
      settle(apiFetch(L.ENDPOINTS.adminAgent)),
      settle(apiFetch(L.ENDPOINTS.adminConfig)),
      settle(apiFetch(L.ENDPOINTS.adminCompanion))
    ]).then(function (res) {
      if (state.section !== "console") return;
      pane.innerHTML = ""; pane.setAttribute("aria-busy", "false");
      paneHead(pane, "System", function () { loadConsoleSystem(pane); });
      var retry = function () { loadConsoleSystem(pane); };
      var grid = el("div", "grid two");

      var ec = card("Media engines", "from /admin/engines");
      if (res[0].ok) {
        var ev = res[0].value || {};
        if (ev.summary) ec.appendChild(el("p", "muted", String(ev.summary)));
        ec.appendChild(kvList([
          ["FFmpeg", badge(ev.ffmpeg_present ? "present" : "missing")],
          ["Blender", badge(ev.blender_present ? "present" : "missing")]
        ]));
        var caps = L.pickArray(ev, ["capabilities"]);
        if (caps.length) ec.appendChild(dataTable(["Capability", "Execution"],
          caps.slice(0, 20).map(function (c) {
            c = c || {};
            return [String(L.pick(c, ["capability", "name"], "capability")),
                    badge(String(L.pick(c, ["execution"], "")), "plain")];
          })));
      } else ec.appendChild(stateCard(res[0].error, retry, "Media engines"));
      grid.appendChild(ec);

      var ac = card("Agent training pack", "from /admin/agent/summary");
      if (res[1].ok) {
        var av = res[1].value || {};
        ac.appendChild(kvList([
          ["Pack version", av.pack_version ? "v" + String(av.pack_version).replace(/^v/, "") : ""],
          ["Instruction sections", L.fmtNumber(av.instruction_sections)],
          ["Routing examples", L.fmtNumber(av.routing_examples)],
          ["Eval tasks", L.fmtNumber(av.eval_tasks)],
          ["Validation problems",
            Array.isArray(av.validation_problems) ? String(av.validation_problems.length) : ""]
        ]));
        if (av.honest_label) ac.appendChild(el("p", "small muted", String(av.honest_label)));
      } else ac.appendChild(stateCard(res[1].error, retry, "Agent summary"));
      grid.appendChild(ac);
      pane.appendChild(grid);

      var grid2 = el("div", "grid two");
      var cc = card("Configuration", "from /admin/config (secrets redacted)");
      if (res[2].ok) {
        var cv = res[2].value || {}, cfg = cv.config || {};
        cc.appendChild(kvList([
          ["Valid", badge(cv.valid ? "valid" : "problems", cv.valid ? "ok" : "bad")],
          ["Source", String(L.pick(cfg, ["config_source"], ""))],
          ["Port", cfg.port != null ? String(cfg.port) : ""],
          ["HTTPS", cfg.tls ? (cfg.tls.enabled ? "on (port " + (cfg.tls.port || "?") + ")" : "off") : ""],
          ["Providers", String(L.pickArray(cfg, ["providers"]).length)]
        ]));
        var problems = L.pickArray(cv, ["errors"]).concat(L.pickArray(cv, ["warnings"]));
        if (problems.length) cc.appendChild(dataTable(["Problem", "Field", "Detail"],
          problems.slice(0, 15).map(function (pr) {
            pr = pr || {};
            return [String(L.pick(pr, ["code"], "problem")),
                    String(L.pick(pr, ["field"], "")),
                    String(L.pick(pr, ["en", "message"], "")).slice(0, 100)];
          })));
        else cc.appendChild(el("p", "muted", "No configuration errors or warnings."));
      } else cc.appendChild(stateCard(res[2].error, retry, "Configuration"));
      grid2.appendChild(cc);

      var pc = card("Browser companion", "from /admin/companion");
      if (res[3].ok) {
        var pv = res[3].value || {};
        if (pv.running) {
          pc.appendChild(kvList([
            ["Endpoint", badge("running", "ok")],
            ["Port", pv.port != null ? String(pv.port) : ""],
            ["Paired", pv.paired ? "yes" : "not yet"],
            ["Revoked", pv.revoked ? "yes" : "no"]
          ]));
          var rep = pv.last_report;
          if (rep) pc.appendChild(el("p", "small muted",
            "Last tab report: " + (rep.site_id || "site") + ", " +
            L.pickArray(rep, ["tabs"]).length + " tab(s)."));
          else pc.appendChild(el("p", "muted", "No tab report from the extension yet."));
        } else {
          pc.appendChild(el("p", "muted",
            String(L.pick(pv, ["en"], "Companion endpoint is not running in this process.")) +
            (pv.error ? " (" + pv.error + ")" : "")));
        }
      } else pc.appendChild(stateCard(res[3].error, retry, "Browser companion"));
      grid2.appendChild(pc);
      pane.appendChild(grid2);
    });
  }

  /* ================= VIDEO STUDIO ================= */
  PAGE_RENDERERS.studio = function (force) {
    var panel = $("panel-studio");
    if (freshEnough(panel, force)) return;
    if (tokenGate(panel, "Video Studio", "Media tools and render jobs.",
      PAGE_RENDERERS.studio)) return;
    setPanelBusy(panel, true);
    var seq = (state.pageSeq.studio = (state.pageSeq.studio || 0) + 1);
    panel.innerHTML = "";
    panel.appendChild(pageHead("Video Studio",
      "Media tools, browsable and runnable. Pick a tool, describe the job, watch it in Pipeline.",
      [refreshBtn(function () { PAGE_RENDERERS.studio(true); })]));
    panel.appendChild(skeletonGrid(3, "cards"));
    function settle(promise) {
      return promise.then(function (v) { return { ok: true, value: v }; },
                          function (e) { return { ok: false, error: e }; });
    }
    Promise.all([
      settle(apiFetch(L.ENDPOINTS.mediaTools)),
      settle(apiFetch(L.ENDPOINTS.mediaJobs)),
      settle(apiFetch(L.ENDPOINTS.studioProjects)),
      settle(apiFetch(L.ENDPOINTS.studioTemplates))
    ]).then(function (res) {
      if (state.pageSeq.studio !== seq || state.section !== "studio") return;
      var toolsRes = res[0], jobsRes = res[1], projRes = res[2], tplRes = res[3];
      panel.innerHTML = "";
      panel.appendChild(pageHead("Video Studio",
        "Media tools, browsable and runnable. Pick a tool, describe the job, watch it in Pipeline.",
        [updatedNote(), refreshBtn(function () { PAGE_RENDERERS.studio(true); })]));
      if (!toolsRes.ok) {
        panel.appendChild(stateCard(toolsRes.error, PAGE_RENDERERS.studio, "Video Studio"));
        panel.appendChild(studioPlanCard());
        // Projects/templates/queue are separate live routes: show them
        // even if the tool catalogue call failed.
        panel.appendChild(studioProjectsCard(projRes));
        panel.appendChild(studioTemplatesCard(tplRes));
        panel.appendChild(studioJobsCard(jobsRes));
        setPanelBusy(panel, false); // error state: retry on revisit
        return;
      }
      panel.appendChild(studioPlanCard());
      var tools = L.normalizeMediaTools(toolsRes.value);
      var categories = ["All"].concat(Array.from(new Set(tools.map(function (t) { return t.category; }).filter(Boolean))).sort());
      var activeCat = "All", query = "";
      var toolbar = el("div", "toolbar");
      var search = el("input", "text-input grow");
      search.type = "search"; search.placeholder = "Search " + tools.length + " tools…";
      search.setAttribute("aria-label", "Search media tools");
      toolbar.appendChild(search);
      panel.appendChild(toolbar);
      var chips = el("div", "chip-row");
      chips.setAttribute("role", "group"); chips.setAttribute("aria-label", "Tool categories");
      panel.appendChild(chips);
      var gridBox = el("div");
      panel.appendChild(gridBox);
      function drawChips() {
        chips.innerHTML = "";
        categories.forEach(function (cat) {
          var b = el("button", "filter-chip", cat);
          b.type = "button";
          b.setAttribute("aria-pressed", cat === activeCat ? "true" : "false");
          b.addEventListener("click", function () { activeCat = cat; drawChips(); drawTools(); refocusChip(chips, cat); });
          chips.appendChild(b);
        });
      }
      function drawTools() {
        gridBox.innerHTML = "";
        var shown = tools.filter(function (t) {
          return (activeCat === "All" || t.category === activeCat) &&
            (!query || (t.name + " " + t.description).toLowerCase().indexOf(query) !== -1);
        });
        if (!shown.length) {
          gridBox.appendChild(clearSearchCard("No tools match",
            "Try a different search or category.", function () {
              query = ""; search.value = ""; activeCat = "All";
              drawChips(); drawTools(); search.focus();
            }));
          return;
        }
        var grid = el("div", "grid cards");
        shown.forEach(function (tool) {
          var c = el("article", "item-card");
          c.appendChild(el("h4", null, tool.name));
          if (tool.description) c.appendChild(el("p", null, tool.description));
          var meta = el("div", "item-meta");
          if (tool.category) meta.appendChild(badge(tool.category, "accent"));
          c.appendChild(meta);
          var actions = el("div", "card-actions");
          var run = el("button", "primary-btn", "Run tool");
          run.type = "button";
          run.addEventListener("click", function () { openRunForm(tool); });
          actions.appendChild(run);
          c.appendChild(actions);
          grid.appendChild(c);
        });
        gridBox.appendChild(grid);
      }
      search.addEventListener("input", L.debounce(function () {
        query = search.value.trim().toLowerCase(); drawTools();
      }));
      drawChips(); drawTools();

      panel.appendChild(studioProjectsCard(projRes));
      panel.appendChild(studioTemplatesCard(tplRes));
      panel.appendChild(studioJobsCard(jobsRes));
      if (jobsRes.ok && projRes.ok && tplRes.ok) markLoaded(panel);
      else setPanelBusy(panel, false);
    });
  };
  // Natural-request planner: POST /admin/studio/plan (renders
  // nothing) and /admin/studio/plan/enqueue (persists a queue job).
  function studioPlanCard() {
    var c = card("Plan a video from a request",
      "POST /admin/studio/plan · /plan/enqueue");
    c.appendChild(el("p", "muted",
      "Describe the video in plain words. Planning shows every decision and a preflight check; queueing also saves the job to the render queue."));
    var reqLabel = el("label", "field");
    reqLabel.appendChild(el("span", null, "Request"));
    var req = el("textarea", "text-input");
    req.rows = 3;
    req.placeholder = "Make a 20 second vertical workout video with karaoke captions and bright music. Script: Warm up gently…";
    req.setAttribute("aria-label", "Video request");
    reqLabel.appendChild(req);
    c.appendChild(reqLabel);
    var outLabel = el("label", "field");
    outLabel.appendChild(el("span", null, "Output path (.mp4, for queueing)"));
    var out = el("input", "text-input mono");
    out.type = "text"; out.value = "out/video.mp4"; out.spellcheck = false;
    out.setAttribute("aria-label", "Output path for the queued render");
    outLabel.appendChild(out);
    c.appendChild(outLabel);
    var row = el("div", "toolbar");
    var planBtn = el("button", "primary-btn", "Plan only");
    planBtn.type = "button";
    var queueBtn = el("button", "ghost-btn", "Plan & queue render");
    queueBtn.type = "button";
    row.appendChild(planBtn); row.appendChild(queueBtn);
    c.appendChild(row);
    var result = el("div", "plan-result");
    result.setAttribute("aria-live", "polite");
    c.appendChild(result);
    function run(enqueue, btn) {
      var request = req.value.trim();
      if (!request) { result.textContent = "Describe the video first."; req.focus(); return; }
      var output = out.value.trim();
      if (enqueue && !/\.mp4$/i.test(output)) {
        result.textContent = "Output path must end in .mp4 to queue a render.";
        out.focus(); return;
      }
      planBtn.disabled = true; queueBtn.disabled = true;
      result.textContent = enqueue ? "Planning and queueing…" : "Planning…";
      apiFetch(enqueue ? L.ENDPOINTS.studioEnqueue : L.ENDPOINTS.studioPlan,
        { method: "POST", timeoutMs: 60000,
          body: { request: request, output_path: output || "out/video.mp4" } })
        .then(function (payload) {
          var plan = L.normalizeStudioPlan(payload);
          result.innerHTML = "";
          result.appendChild(kvList([
            ["Project", plan.projectName],
            ["Template", plan.template + (plan.templateId && plan.template !== plan.templateId
              ? " (" + plan.templateId + ")" : "")],
            ["Preset", plan.preset],
            ["Captions", plan.captions + (plan.burnCaptions ? " (burned in)" : "")],
            ["Music", plan.music || "none"],
            ["Scenes", plan.scenes == null ? "" : String(plan.scenes)],
            ["Estimated length", plan.estimatedSecs == null ? ""
              : Math.round(plan.estimatedSecs) + "s"],
            ["Match confidence", plan.confidence],
            ["Preflight", plan.preflightOk == null ? ""
              : badge(plan.preflightOk ? "ok" : "problems",
                      plan.preflightOk ? "ok" : "warn")]
          ]));
          plan.preflightErrors.forEach(function (e) {
            result.appendChild(el("p", "small plan-error", "Preflight: " + e));
          });
          plan.warnings.concat(plan.preflightWarnings).forEach(function (w) {
            result.appendChild(el("p", "small muted", "Warning: " + w));
          });
          if (plan.decisions.length) result.appendChild(dataTable(
            ["Decision", "Value", "Why"],
            plan.decisions.map(function (d) { return [d.field, d.value, d.reason]; })));
          if (plan.job) {
            result.appendChild(el("p", "small",
              "Queued job " + plan.job.id + " (" + plan.job.status + ") → " +
              plan.job.output + ". Press Refresh to see it in the render queue below."));
            toast("Render queued: " + plan.job.id);
          } else toast("Plan ready — nothing rendered or queued.");
        })
        .catch(function (err) { result.textContent = "Failed: " + err.message; })
        .then(function () { planBtn.disabled = false; queueBtn.disabled = false; });
    }
    planBtn.addEventListener("click", function () { run(false, planBtn); });
    queueBtn.addEventListener("click", function () { run(true, queueBtn); });
    return c;
  }
  function studioProjectsCard(res) {
    var c = card("Projects", "from /api/v1/studio/projects");
    if (!res.ok) { c.appendChild(stateCard(res.error, PAGE_RENDERERS.studio, "Studio projects")); return c; }
    var data = res.value || {};
    var items = L.pickArray(data, ["items", "projects", "data"]);
    var total = data.__meta && data.__meta.pagination ? data.__meta.pagination.total : items.length;
    if (!items.length) {
      c.appendChild(el("p", "muted", data.available === false
        ? "No studio projects saved yet. Create one from the CLI (unified studio …) or Pipeline and it will appear here."
        : "No studio projects saved yet."));
      return c;
    }
    c.appendChild(dataTable(["Project", "Language", "Scenes", "Duration", "Valid"],
      items.slice(0, 15).map(function (pr) {
        pr = pr || {};
        return [String(L.pick(pr, ["name", "id"], "project")),
                String(L.pick(pr, ["language"], "—")),
                L.fmtNumber(L.pick(pr, ["scenes"], null)),
                typeof pr.duration_secs === "number" ? Math.round(pr.duration_secs) + "s" : "—",
                badge(pr.valid === false ? "problems: " + (pr.validation_problems || "?") : "valid",
                      pr.valid === false ? "warn" : "ok")];
      })));
    if (total > items.length)
      c.appendChild(el("p", "small muted", "Showing " + items.length + " of " + total + " projects."));
    if (data.invalid_project_files)
      c.appendChild(el("p", "small muted", data.invalid_project_files + " project file(s) could not be read and were skipped."));
    return c;
  }
  function studioTemplatesCard(res) {
    var c = card("Templates", "from /api/v1/studio/templates");
    if (!res.ok) { c.appendChild(stateCard(res.error, PAGE_RENDERERS.studio, "Studio templates")); return c; }
    var data = res.value || {};
    var items = L.pickArray(data, ["items", "templates", "data"]);
    var total = data.__meta && data.__meta.pagination ? data.__meta.pagination.total : items.length;
    if (!items.length) { c.appendChild(el("p", "muted", "No templates reported by the backend.")); return c; }
    var grid = el("div", "grid cards");
    items.slice(0, 12).forEach(function (tpl) {
      tpl = tpl || {};
      var item = el("article", "item-card");
      item.appendChild(el("h4", null, String(L.pick(tpl, ["name", "id"], "Template"))));
      if (tpl.description) item.appendChild(el("p", null, String(tpl.description)));
      var meta = el("div", "item-meta");
      if (tpl.category) meta.appendChild(badge(String(tpl.category), "accent"));
      if (tpl.default_preset_id) meta.appendChild(badge(String(tpl.default_preset_id), "plain"));
      L.pickArray(tpl, ["tags"]).slice(0, 3).forEach(function (tag) {
        meta.appendChild(badge(String(tag), "plain"));
      });
      item.appendChild(meta);
      var actions = el("div", "card-actions");
      var use = el("button", "ghost-btn", "Use in Pipeline");
      use.type = "button";
      use.setAttribute("aria-label", "Use template " + String(L.pick(tpl, ["name", "id"], "")) + " in Pipeline");
      use.addEventListener("click", function () {
        state.pendingPipelinePrompt =
          "Make a video with the \"" + String(L.pick(tpl, ["name", "id"], "template")) + "\" template: ";
        showSection("pipeline", true);
        var promptInput = document.querySelector("#panel-pipeline .toolbar input");
        if (promptInput) {
          promptInput.focus();
          promptInput.setSelectionRange(promptInput.value.length, promptInput.value.length);
        }
        toast("Template added to the Pipeline prompt — describe your video.");
      });
      actions.appendChild(use);
      item.appendChild(actions);
      grid.appendChild(item);
    });
    c.appendChild(grid);
    if (total > Math.min(items.length, 12))
      c.appendChild(el("p", "small muted",
        "Showing " + Math.min(items.length, 12) + " of " + total + " templates."));
    return c;
  }
  function studioJobsCard(jobsRes) {
    var jobsCard = card("Render queue", "from /api/v1/studio/queue");
    if (!jobsRes.ok) {
      jobsCard.appendChild(stateCard(jobsRes.error, PAGE_RENDERERS.studio, "Render queue"));
      return jobsCard;
    }
    var data = jobsRes.value || {};
    var jobs = L.pickArray(data, ["items", "jobs", "data", "runs"]);
    if (jobs.length) jobsCard.appendChild(dataTable(["Job", "Project", "State", "Progress"],
      jobs.slice(0, 15).map(function (j) {
        j = j || {};
        var pct = L.pick(j, ["progress_percent", "progress"], null);
        return [String(L.pick(j, ["id", "job_id", "name"], "job")),
                String(L.pick(j, ["project_name", "tool", "name", "template_id"], "")),
                badge(String(L.pick(j, ["status", "state"], "unknown"))),
                pct === null ? String(L.pick(j, ["stage"], "—"))
                             : Math.round(pct) + "%" +
                               (j.stage ? " · " + j.stage : "")];
      })));
    else jobsCard.appendChild(el("p", "muted", data.available === false
      ? "No render queue has been saved yet. Queue a render from the CLI or Pipeline and it will appear here."
      : "The render queue is empty."));
    return jobsCard;
  }
  function openRunForm(tool) {
    var panel = $("panel-studio");
    var existing = $("studio-run-card");
    if (existing) existing.remove();
    var c = card("Run: " + tool.name, "POST /admin/media/run");
    c.id = "studio-run-card";
    if (tool.description) c.appendChild(el("p", "muted", tool.description));
    var required = tool.required || [];
    if (required.length)
      c.appendChild(el("p", "small muted", "Required arguments: " + required.join(", ") +
        ((tool.fields || []).length > required.length
          ? " · optional: " + tool.fields.filter(function (f) { return required.indexOf(f) === -1; }).join(", ")
          : "")));
    var label = el("label", "field");
    label.appendChild(el("span", null, "Arguments (JSON)"));
    var area = el("textarea", "text-input mono");
    area.rows = 4; area.spellcheck = false;
    var template = {};
    required.forEach(function (f) { template[f] = ""; });
    area.value = JSON.stringify(template, null, 2);
    area.setAttribute("aria-label", "Arguments for " + tool.name + " as JSON");
    label.appendChild(area);
    label.appendChild(el("small", null, "Passed to the tool exactly as written. Invalid JSON and empty required fields are rejected here, before sending."));
    c.appendChild(label);
    var row = el("div", "toolbar");
    var runBtn = el("button", "primary-btn", "Run now");
    runBtn.type = "button";
    var out = el("div", "small muted");
    out.setAttribute("aria-live", "polite");
    runBtn.addEventListener("click", function () {
      var args;
      try { args = JSON.parse(area.value || "{}"); }
      catch (e) { out.textContent = "Arguments are not valid JSON: " + e.message; area.focus(); return; }
      if (!args || typeof args !== "object" || Array.isArray(args)) {
        out.textContent = "Arguments must be a JSON object."; area.focus(); return;
      }
      var missing = required.filter(function (f) {
        return args[f] === undefined || args[f] === "" || args[f] === null;
      });
      // Rust-form tools accept spec/spec_file instead of flat fields.
      if (missing.length && !args.spec && !args.spec_file) {
        out.textContent = "Fill the required argument(s): " + missing.join(", ") + ".";
        area.focus(); return;
      }
      runBtn.disabled = true;
      out.textContent = "Running…";
      apiFetch(L.ENDPOINTS.mediaRun, { method: "POST", body: { tool: tool.id || tool.name, args: args }, timeoutMs: 120000 })
        .then(function (res) {
          out.textContent = "";
          var pre = el("pre", "json-out", JSON.stringify(res, null, 2).slice(0, 4000));
          out.appendChild(pre);
          toast(tool.name + " finished.");
        })
        .catch(function (err) {
          out.textContent = "Failed: " + err.message;
        })
        .then(function () { runBtn.disabled = false; });
    });
    row.appendChild(runBtn); row.appendChild(out);
    c.appendChild(row);
    panel.insertBefore(c, panel.children[1] || null);
    c.scrollIntoView({ behavior: "smooth", block: "start" });
    area.focus();
  }

  /* ================= TELEGRAM ================= */
  // The dashboard HTML route needs the token header, so a plain
  // link 401s (wave 21). Fetch it authenticated and open the blob.
  function openTelegramDashboard(btn) {
    var win = window.open("", "_blank");
    if (btn) btn.disabled = true;
    fetch(L.apiUrl(state.baseUrl, L.ENDPOINTS.telegramDashboard.path), {
      headers: { "X-Unified-Token": adminToken() }
    }).then(function (res) {
      if (!res.ok) throw new Error("Dashboard request failed (HTTP " + res.status + ").");
      return res.blob();
    }).then(function (blob) {
      var url = URL.createObjectURL(blob);
      if (win) win.location = url;
      else window.location = url;
      setTimeout(function () { URL.revokeObjectURL(url); }, 60000);
    }).catch(function (err) {
      if (win) win.close();
      toast(err.message || "Could not open the Telegram dashboard.", true);
    }).then(function () { if (btn) btn.disabled = false; });
  }
  function telegramDashboardBtn() {
    var b = el("button", "ghost-btn", "Open full dashboard");
    b.type = "button";
    b.title = "Chats, analytics, ingestion, schedule and reporting (authenticated)";
    b.addEventListener("click", function () { openTelegramDashboard(b); });
    return b;
  }
  PAGE_RENDERERS.telegram = function (force) {
    var panel = $("panel-telegram");
    if (freshEnough(panel, force)) return;
    if (tokenGate(panel, "Telegram",
      "Lawful Bot-API management for your own chats.",
      PAGE_RENDERERS.telegram)) return;
    setPanelBusy(panel, true);
    var seq = (state.pageSeq.telegram = (state.pageSeq.telegram || 0) + 1);
    panel.innerHTML = "";
    panel.appendChild(pageHead("Telegram",
      "Lawful Bot-API management for your own chats: analytics, anti-scam review queue and evidence-based reporting. A ban is always Telegram's decision.",
      [refreshBtn(function () { PAGE_RENDERERS.telegram(true); })]));
    panel.appendChild(skeletonGrid(4));
    Promise.all([
      apiFetch(L.ENDPOINTS.telegramStatus).then(function (v) { return { ok: true, value: v }; },
                                                function (e) { return { ok: false, error: e }; }),
      apiFetch(L.ENDPOINTS.telegramReview).then(function (v) { return { ok: true, value: v }; },
                                                function (e) { return { ok: false, error: e }; })
    ]).then(function (res) {
      if (state.pageSeq.telegram !== seq || state.section !== "telegram") return;
      if (!res[0].ok) throw res[0].error;
      var data = res[0].value || {};
      var reviewData = res[1].ok ? (res[1].value || {}) : {};
      var reviewError = res[1].ok ? null : res[1].error;
      panel.innerHTML = "";
      panel.appendChild(pageHead("Telegram",
        "Lawful Bot-API management for your own chats: analytics, anti-scam review queue and evidence-based reporting. A ban is always Telegram's decision.",
        [updatedNote(), telegramDashboardBtn(),
         refreshBtn(function () { PAGE_RENDERERS.telegram(true); })]));
      var chats = L.pickArray(data, ["chats"]);
      var cases = L.pickArray(data, ["cases"]);
      var review = L.pickArray(reviewData, ["items", "review_items"]);
      var counts = reviewData.counts || {};
      var tokenSet = L.pick(data, ["token_configured", "bot_token_configured", "configured"], null);
      var proven = L.pick(data, ["real_telegram_proven"], null);
      var stats = el("div", "grid stats");
      stats.appendChild(statCard("Bot token", tokenSet === true ? "Configured" : tokenSet === false ? "Not set" : "Unknown",
        "value is never shown"));
      stats.appendChild(statCard("Chats",
        L.fmtNumber(L.pick(data, ["registered_chats"], L.pick(counts, ["registered_chats"], chats.length))),
        "your own groups & channels"));
      stats.appendChild(statCard("Report cases",
        L.fmtNumber(L.pick(data, ["report_cases"], L.pick(counts, ["report_cases"], cases.length))),
        L.fmtNumber(L.pick(data, ["open_report_cases"], L.pick(counts, ["open_report_cases"], null))) + " open"));
      stats.appendChild(statCard("Review queue",
        L.fmtNumber(L.pick(counts, ["review_items"], review.length)),
        L.fmtNumber(L.pick(data, ["pending_scam_flags"], L.pick(counts, ["pending_scam_flags"], null))) +
          " pending scam flags"));
      stats.appendChild(statCard("Real Telegram", proven === true ? "Proven" : "Not proven yet",
        proven === true ? "live bot verified" : "needs your bot + test group"));
      panel.appendChild(stats);
      if (data.store_error)
        panel.appendChild(stateCard({ status: 0, message: "Store error: " + data.store_error },
          PAGE_RENDERERS.telegram, "Telegram"));

      var grid = el("div", "grid two");
      var chatCard = card("Your chats", chats.length + " total");
      if (chats.length) chatCard.appendChild(dataTable(["Chat", "Type", "Members", "Automation"],
        chats.map(function (c) {
          c = c || {};
          return [String(L.pick(c, ["title", "username", "chat_id"], "chat")),
                  String(L.pick(c, ["chat_type", "type"], "")),
                  L.fmtNumber(L.pick(c, ["member_count", "members"], null)),
                  badge(c.automation_enabled ? (c.dry_run ? "dry-run" : "active") : "off")];
        })));
      else chatCard.appendChild(el("p", "muted",
        "No chats registered yet. Add your bot to your own group, then register it from the CLI (unified telegram …)."));
      grid.appendChild(chatCard);

      var revCard = card("Anti-scam review queue",
        L.fmtNumber(L.pick(counts, ["review_items"], review.length)) + " waiting · /api/v1/telegram/review-queue");
      if (reviewError) revCard.appendChild(stateCard(reviewError, PAGE_RENDERERS.telegram, "The review queue"));
      else if (review.length) revCard.appendChild(dataTable(["Sender", "Chat / message", "Score", "Rules", "State"],
        review.slice(0, 20).map(function (r) {
          r = r || {};
          return [String(L.pick(r, ["sender_id", "sender"], "—")),
                  [r.chat_id, r.message_id].filter(function (x) { return x !== undefined && x !== null; }).join(" / ") || "—",
                  L.fmtNumber(L.pick(r, ["score"], null)),
                  L.pickArray(r, ["rules", "flags"]).map(String).join(", ") || "—",
                  badge(String(L.pick(r, ["state", "status"], "pending")))];
        })));
      else revCard.appendChild(el("p", "muted",
        "Nothing flagged. Suspicious messages in your chats will land here for your decision — never auto-banned."));
      grid.appendChild(revCard);
      panel.appendChild(grid);

      var caseCard = card("Reporting Center", "evidence-based, official route only");
      if (cases.length) caseCard.appendChild(dataTable(["Case", "Target", "Category", "Evidence", "State", "Created"],
        cases.slice(0, 20).map(function (c) {
          c = c || {};
          return [String(L.pick(c, ["title", "case_id", "id"], "case")),
                  String(L.pick(c, ["target", "username", "chat_id"], "—")),
                  String(L.pick(c, ["category"], "—")),
                  c.evidence_items === undefined ? "—"
                    : L.fmtNumber(c.evidence_items) + (c.bundle_verified ? " · verified" : ""),
                  badge(String(L.pick(c, ["status", "state"], "open"))),
                  L.fmtWhen(L.pick(c, ["created_unix", "created_at", "updated_at", "updated"], ""))];
        })));
      else caseCard.appendChild(el("p", "muted",
        "No report cases yet. When you report a scammer, the evidence bundle and its status will be tracked here. " +
        "Submission always goes through Telegram's official route; mass or fake reporting is never used."));
      if (typeof data.official_route_guidance === "string" && data.official_route_guidance)
        caseCard.appendChild(el("p", "small muted", data.official_route_guidance));
      if (typeof data.boundaries === "string" && data.boundaries)
        panel.appendChild(el("p", "small muted", data.boundaries));
      if (data.token_configured === true && data.token_format_valid === false)
        panel.appendChild(stateCard({ status: 0, message: "A bot token is configured but its format looks invalid — check the environment variable named in the status payload." },
          PAGE_RENDERERS.telegram, "Telegram"));
      panel.appendChild(caseCard);
      if (data.store_error || reviewError) setPanelBusy(panel, false);
      else markLoaded(panel);
    }).catch(function (err) {
      if (state.pageSeq.telegram !== seq || state.section !== "telegram") return;
      setPanelBusy(panel, false);
      panel.innerHTML = "";
      panel.appendChild(pageHead("Telegram",
        "Lawful Bot-API management for your own chats.",
        [refreshBtn(function () { PAGE_RENDERERS.telegram(true); })]));
      panel.appendChild(stateCard(err, PAGE_RENDERERS.telegram, "Telegram"));
    });
  };

  /* ================= NEWS ================= */
  PAGE_RENDERERS.news = function (force) {
    var panel = $("panel-news");
    if (freshEnough(panel, force)) return;
    if (tokenGate(panel, "News", "Afghanistan-focused feeds.",
      PAGE_RENDERERS.news)) return;
    setPanelBusy(panel, true);
    var seq = (state.pageSeq.news = (state.pageSeq.news || 0) + 1);
    panel.innerHTML = "";
    panel.appendChild(pageHead("News",
      "Afghanistan-focused feeds with province and language detection. Headlines are data from the feeds — the app chrome stays English.",
      [refreshBtn(function () { PAGE_RENDERERS.news(true); })]));
    var fetchCard = card("Fetch a feed", "POST /admin/news/fetch");
    var form = el("div", "toolbar");
    var url = el("input", "text-input grow");
    url.type = "url"; url.placeholder = "Feed URL (RSS or Atom)";
    url.setAttribute("aria-label", "Feed URL");
    var fetchBtn = el("button", "primary-btn", "Fetch feed");
    fetchBtn.type = "button";
    var fetchOut = el("div", "small muted");
    fetchOut.setAttribute("aria-live", "polite");
    function renderFetched(fetched, label) {
      fetchOut.innerHTML = "";
      fetchOut.appendChild(el("p", "small",
        label + ": " + fetched.length + " stor" +
        (fetched.length === 1 ? "y" : "ies") +
        " fetched just now (shown here; stored headlines below are unchanged " +
        "until a feed ingest runs)."));
      fetched.slice(0, 15).forEach(function (item) {
        var row = el("div", "fetch-row");
        if (/^https?:\/\//i.test(item.link)) {
          var a = el("a", null, item.title);
          a.href = item.link; a.target = "_blank"; a.rel = "noopener noreferrer";
          row.appendChild(a);
        } else row.appendChild(el("span", null, item.title));
        var meta = [item.source, item.category,
                    item.published ? L.fmtWhen(item.published) : ""]
          .filter(Boolean).join(" · ");
        if (meta) row.appendChild(el("span", "small muted", " — " + meta));
        fetchOut.appendChild(row);
      });
      if (fetched.length > 15)
        fetchOut.appendChild(el("p", "small muted", "…and " + (fetched.length - 15) + " more."));
    }
    function fetchFeed(feedUrl) {
      return apiFetch(L.ENDPOINTS.newsFetch,
        { method: "POST", body: { url: feedUrl }, timeoutMs: 60000 })
        .then(function (data) { return L.normalizeNews(data); });
    }
    function runFetch() {
      var v = url.value.trim();
      if (!/^https?:\/\//i.test(v)) { fetchOut.textContent = "Enter a full feed URL (it must start with the http or https scheme)."; url.focus(); return; }
      fetchBtn.disabled = true; fetchOut.textContent = "Fetching…";
      fetchFeed(v)
        .then(function (fetched) { renderFetched(fetched, "Feed"); })
        .catch(function (err) {
          fetchOut.textContent = "Fetch failed: " + L.humanizeErrorMessage(err.message);
        })
        .then(function () { fetchBtn.disabled = false; });
    }
    fetchBtn.addEventListener("click", runFetch);
    url.addEventListener("keydown", function (ev) { if (ev.key === "Enter") runFetch(); });
    form.appendChild(url); form.appendChild(fetchBtn);
    fetchCard.appendChild(form); fetchCard.appendChild(fetchOut);
    panel.appendChild(fetchCard);
    // Bundled sources (wave 21: fresh install had 7 sources, 0
    // stories and no UI action to populate). One click fetches them
    // all; each source can also be fetched on its own.
    var srcCard = card("Bundled sources", "from /api/v1/news/sources");
    var srcOut = el("div", "small muted");
    srcOut.setAttribute("aria-live", "polite");
    srcOut.textContent = "Loading bundled sources…";
    srcCard.appendChild(srcOut);
    panel.appendChild(srcCard);
    apiFetch(L.ENDPOINTS.newsSources).then(function (data) {
      if (state.pageSeq.news !== seq || state.section !== "news") return;
      var sources = L.normalizeNewsSources(data)
        .filter(function (x) { return x.enabled; });
      srcOut.innerHTML = "";
      if (!sources.length) {
        srcOut.textContent = "No bundled sources are configured in this build.";
        return;
      }
      var row = el("div", "toolbar");
      var allBtn = el("button", "primary-btn",
        "Fetch bundled feeds (" + sources.length + " sources)");
      allBtn.type = "button";
      row.appendChild(allBtn);
      srcOut.appendChild(row);
      var list = el("div");
      sources.forEach(function (src) {
        var r = el("div", "fetch-row source-row");
        r.appendChild(el("span", null, src.name));
        var meta = [src.language, src.scope,
          src.articleCount != null ? src.articleCount + " stored" : ""]
          .filter(Boolean).join(" · ");
        if (meta) r.appendChild(el("span", "small muted", " — " + meta));
        var one = el("button", "ghost-btn small", "Fetch");
        one.type = "button";
        one.setAttribute("aria-label", "Fetch " + src.name);
        one.addEventListener("click", function () {
          one.disabled = true;
          fetchOut.textContent = "Fetching " + src.name + "…";
          fetchFeed(src.feedUrl)
            .then(function (items) { renderFetched(items, src.name); })
            .catch(function (err) {
              fetchOut.textContent = src.name + " failed: " +
                L.humanizeErrorMessage(err.message);
            })
            .then(function () { one.disabled = false; });
        });
        r.appendChild(one);
        list.appendChild(r);
      });
      srcOut.appendChild(list);
      allBtn.addEventListener("click", function () {
        allBtn.disabled = true;
        var done = 0, all = [], failures = [];
        fetchOut.textContent = "Fetching bundled feeds… 0/" + sources.length;
        // Sequential: gentle on the local fetcher, honest progress.
        sources.reduce(function (chain, src) {
          return chain.then(function () {
            return fetchFeed(src.feedUrl).then(function (items) {
              items.forEach(function (it) { if (!it.source) it.source = src.name; });
              all = all.concat(items);
            }).catch(function (err) {
              failures.push(src.name + ": " + L.humanizeErrorMessage(err.message));
            }).then(function () {
              done++;
              fetchOut.textContent = "Fetching bundled feeds… " + done + "/" + sources.length;
            });
          });
        }, Promise.resolve()).then(function () {
          renderFetched(all, "Bundled feeds");
          failures.forEach(function (f) {
            fetchOut.appendChild(el("p", "small plan-error", f));
          });
          allBtn.disabled = false;
          toast("Bundled feeds fetched: " + all.length + " stories" +
            (failures.length ? ", " + failures.length + " source(s) failed." : "."),
            failures.length > 0 && !all.length);
        });
      });
    }).catch(function (err) {
      if (state.pageSeq.news !== seq || state.section !== "news") return;
      srcOut.innerHTML = "";
      srcOut.appendChild(stateCard(err, PAGE_RENDERERS.news, "Bundled sources"));
      sweepAuthLock(panel);
    });
    var listBox = el("div");
    listBox.appendChild(skeletonGrid(3, "cards"));
    panel.appendChild(listBox);
    apiFetch(L.ENDPOINTS.newsList).then(function (data) {
      if (state.pageSeq.news !== seq || state.section !== "news") return;
      var items = L.normalizeNews(data);
      listBox.innerHTML = "";
      if (!items.length) {
        markLoaded(panel);
        listBox.appendChild(stateCard(null, PAGE_RENDERERS.news, {
          title: "No stories yet",
          body: "The local news store is empty — no feed ingest has run yet. " +
            "Use \u201cFetch bundled feeds\u201d above to pull the bundled sources " +
            "now, or fetch any feed URL."
        }));
        return;
      }
      var newsTotal = data && data.__meta && data.__meta.pagination
        ? data.__meta.pagination.total : items.length;
      if (newsTotal > items.length)
        listBox.appendChild(el("p", "small muted",
          "Showing the latest " + items.length + " of " + newsTotal + " stored stories."));
      var provinces = ["All"].concat(Array.from(new Set(items.map(function (i) { return i.province; }).filter(Boolean))).sort());
      var active = "All", query = "";
      var toolbar = el("div", "toolbar");
      var search = el("input", "text-input grow");
      search.type = "search"; search.placeholder = "Search " + items.length + " stories…";
      search.setAttribute("aria-label", "Search stories");
      toolbar.appendChild(search);
      listBox.appendChild(toolbar);
      var chips = el("div", "chip-row");
      listBox.appendChild(chips);
      var gridBox = el("div");
      listBox.appendChild(gridBox);
      function drawChips() {
        chips.innerHTML = "";
        provinces.forEach(function (p) {
          var b = el("button", "filter-chip", p);
          b.type = "button"; b.setAttribute("aria-pressed", p === active ? "true" : "false");
          b.addEventListener("click", function () { active = p; drawChips(); draw(); refocusChip(chips, p); });
          chips.appendChild(b);
        });
      }
      function draw() {
        gridBox.innerHTML = "";
        var shown = items.filter(function (i) {
          return (active === "All" || i.province === active) &&
            (!query || (i.title + " " + i.summary + " " + i.source).toLowerCase().indexOf(query) !== -1);
        });
        if (!shown.length) {
          gridBox.appendChild(clearSearchCard("No stories match",
            "Try another search or province.", function () {
              query = ""; search.value = ""; active = "All";
              drawChips(); draw(); search.focus();
            }));
          return;
        }
        var grid = el("div", "grid cards");
        shown.forEach(function (item) {
          var c = el("article", "item-card");
          var h = el("h4");
          if (/^https?:\/\//i.test(item.link)) {
            var a = el("a", null, item.title);
            a.href = item.link; a.target = "_blank"; a.rel = "noopener noreferrer";
            h.appendChild(a);
          } else h.textContent = item.title;
          c.appendChild(h);
          if (item.summary) c.appendChild(el("p", null, item.summary));
          var meta = el("div", "item-meta");
          if (item.source) meta.appendChild(badge(item.source, "plain"));
          if (item.province) meta.appendChild(badge(item.province, "accent"));
          if (item.category) meta.appendChild(badge(item.category, "plain"));
          if (item.language) meta.appendChild(badge(item.language, "info"));
          if (item.published) meta.appendChild(el("span", "small muted", L.fmtWhen(item.published)));
          c.appendChild(meta);
          grid.appendChild(c);
        });
        gridBox.appendChild(grid);
      }
      search.addEventListener("input", L.debounce(function () {
        query = search.value.trim().toLowerCase(); draw();
      }));
      drawChips(); draw();
      markLoaded(panel);
    }).catch(function (err) {
      if (state.pageSeq.news !== seq || state.section !== "news") return;
      setPanelBusy(panel, false);
      listBox.innerHTML = "";
      listBox.appendChild(stateCard(err, PAGE_RENDERERS.news, "News"));
    });
  };

  /* ================= SCANNER ================= */
  // UI scans are not persisted by the backend (wave 21: history
  // stayed empty after a UI scan). Save them in this browser and
  // merge with whatever the backend history returns.
  var LS_SCAN_HISTORY = "unified-webchat.scan-history.v1";
  function loadScanHistory() {
    try {
      var rows = JSON.parse(localStorage.getItem(LS_SCAN_HISTORY) || "[]");
      return Array.isArray(rows) ? rows.filter(function (r) {
        return r && r.scan && r.scan.host;
      }) : [];
    } catch (e) { return []; }
  }
  function saveScanHistory(scan) {
    var rows = loadScanHistory();
    rows.unshift({ at: Date.now(), scan: {
      host: scan.host, ip: scan.ip, ports: scan.ports,
      headers: scan.headers, confidence: scan.confidence } });
    rows = rows.slice(0, 20);
    try { localStorage.setItem(LS_SCAN_HISTORY, JSON.stringify(rows)); } catch (e) {}
    return rows;
  }
  PAGE_RENDERERS.scanner = function (force) {
    var panel = $("panel-scanner");
    if (freshEnough(panel, force)) return;
    if (tokenGate(panel, "Scanner",
      "Check a host you own or are allowed to test.",
      PAGE_RENDERERS.scanner)) return;
    setPanelBusy(panel, true);
    var seq = (state.pageSeq.scanner = (state.pageSeq.scanner || 0) + 1);
    panel.innerHTML = "";
    panel.appendChild(pageHead("Scanner",
      "Check a host you own or are allowed to test: DNS, open ports, service banners and security headers.",
      [refreshBtn(function () { PAGE_RENDERERS.scanner(true); })]));
    var formCard = card("New scan", "POST /admin/scan");
    var form = el("div", "toolbar");
    var host = el("input", "text-input grow");
    host.type = "text"; host.placeholder = "Host — e.g. example.com or 127.0.0.1";
    host.setAttribute("aria-label", "Host to scan"); host.autocomplete = "off"; host.spellcheck = false;
    var ports = el("input", "text-input");
    ports.type = "text"; ports.placeholder = "Ports — 80,443,8080 (optional)";
    ports.setAttribute("aria-label", "Ports, comma separated");
    ports.style.maxWidth = "280px";
    var scanBtn = el("button", "primary-btn", "Scan host");
    scanBtn.type = "button";
    form.appendChild(host); form.appendChild(ports); form.appendChild(scanBtn);
    formCard.appendChild(form);
    var out = el("div");
    out.setAttribute("aria-live", "polite");
    formCard.appendChild(out);
    panel.appendChild(formCard);
    function runScan() {
      var h = host.value.trim();
      if (!L.isValidHost(h)) {
        out.innerHTML = "";
        out.appendChild(el("p", "small", "Enter a valid host name or IP address (no spaces, no scheme)."));
        host.focus(); return;
      }
      var portList = L.parsePorts(ports.value);
      scanBtn.disabled = true;
      out.innerHTML = "";
      var prog = el("div", "progress indeterminate");
      prog.appendChild(el("i"));
      out.appendChild(el("p", "small muted", "Scanning " + h + "…"));
      out.appendChild(prog);
      apiFetch(L.ENDPOINTS.scanRun, {
        method: "POST",
        body: portList.length ? { host: h, ports: portList } : { host: h },
        timeoutMs: 120000
      }).then(function (data) {
        var scan = L.normalizeScan(data);
        out.innerHTML = "";
        out.appendChild(scanResultCard(scan));
        saveScanHistory(scan);
        renderScanHistory();
        toast("Scan finished for " + h + " — saved to scan history below.");
      }).catch(function (err) {
        out.innerHTML = "";
        out.appendChild(stateCard(err, runScan, "The scanner"));
      }).then(function () { scanBtn.disabled = false; });
    }
    scanBtn.addEventListener("click", runScan);
    host.addEventListener("keydown", function (ev) { if (ev.key === "Enter") runScan(); });
    ports.addEventListener("keydown", function (ev) { if (ev.key === "Enter") runScan(); });

    var histCard = card("Scan history", "this browser + backend");
    histCard.appendChild(skeletonGrid(2));
    panel.appendChild(histCard);
    var backendReport = null, backendScans = [], catalogTotal = null;
    function renderScanHistory() {
      histCard.innerHTML = "";
      var h = el("h3", null, "Scan history");
      h.appendChild(el("span", "card-sub", "this browser + backend"));
      histCard.appendChild(h);
      if (catalogTotal != null)
        histCard.appendChild(el("p", "small muted",
          catalogTotal + " checks in the scanner catalog " +
          "(headers, TLS, DNS, ports, cookies, watch)."));
      var local = loadScanHistory();
      var rows = local.map(function (r) {
        return { at: r.at, scan: r.scan, source: "this browser" };
      });
      backendScans.forEach(function (raw) {
        var scan = L.normalizeScan(raw);
        if (scan.host) rows.push({ at: raw.at || raw.created_at || "",
          scan: scan, source: "backend" });
      });
      if (backendReport) rows.unshift({ at: "", scan: backendReport,
        source: "backend last report" });
      if (!rows.length) {
        histCard.appendChild(el("p", "muted",
          "No scans saved yet. Run a scan above — it is saved here " +
          "automatically (the backend history is empty in this build)."));
        return;
      }
      histCard.appendChild(dataTable(
        ["When", "Host", "Open ports", "Confidence", "Saved in", ""],
        rows.slice(0, 20).map(function (r) {
          var open = (r.scan.ports || []).filter(function (x) {
            return /open/i.test(x.state);
          }).length;
          var view = el("button", "ghost-btn small", "View");
          view.type = "button";
          view.setAttribute("aria-label", "View scan of " + r.scan.host);
          view.addEventListener("click", function () {
            out.innerHTML = "";
            out.appendChild(scanResultCard(r.scan));
            out.scrollIntoView({ behavior: "smooth", block: "start" });
          });
          return [r.at ? L.fmtWhen(r.at) : "—", r.scan.host,
                  L.fmtNumber(open) + " of " + (r.scan.ports || []).length,
                  typeof r.scan.confidence === "number"
                    ? Math.round(r.scan.confidence <= 1
                        ? r.scan.confidence * 100 : r.scan.confidence) + "%" : "—",
                  r.source, view];
        })));
      var clear = el("button", "ghost-btn small", "Clear browser history");
      clear.type = "button";
      clear.disabled = !local.length;
      clear.addEventListener("click", function () {
        try { localStorage.removeItem(LS_SCAN_HISTORY); } catch (e) {}
        renderScanHistory();
        toast("Browser scan history cleared.");
      });
      histCard.appendChild(clear);
    }
    renderScanHistory();
    Promise.all([
      settle(apiFetch(L.ENDPOINTS.scanHistory)),
      settle(apiFetch(L.ENDPOINTS.scanHistoryAdmin)),
      settle(apiFetch(L.ENDPOINTS.scannerChecks))
    ]).then(function (res) {
      if (state.pageSeq.scanner !== seq || state.section !== "scanner") return;
      if (res[0].ok && res[0].value && res[0].value.report)
        backendReport = L.normalizeScan(res[0].value);
      if (res[1].ok)
        backendScans = L.pickArray(res[1].value, ["scans", "history", "items"]);
      if (res[2].ok && typeof (res[2].value || {}).catalog_total === "number")
        catalogTotal = res[2].value.catalog_total;
      renderScanHistory();
      if (res.every(function (r) { return r.ok; })) markLoaded(panel);
      else {
        setPanelBusy(panel, false);
        var firstErr = res.filter(function (r) { return !r.ok; })[0];
        if (firstErr && firstErr.error && firstErr.error.status === 401)
          histCard.appendChild(stateCard(firstErr.error, PAGE_RENDERERS.scanner, "Scan history"));
        sweepAuthLock(panel);
      }
    });
  };
  function scanResultCard(scan) {
    var c = card("Result — " + (scan.host || "host"), scan.ip ? "resolved " + scan.ip : "");
    var open = scan.ports.filter(function (p) { return /open/i.test(p.state); });
    var stats = el("div", "grid stats");
    stats.appendChild(statCard("Open ports", L.fmtNumber(open.length), "of " + scan.ports.length + " reported"));
    if (typeof scan.confidence === "number")
      stats.appendChild(statCard("Confidence",
        Math.round((scan.confidence <= 1 ? scan.confidence * 100 : scan.confidence)) + "%",
        open.length ? "open port(s) answered"
          : "no open ports — filtered, closed, or host may not exist"));
    c.appendChild(stats);
    if (scan.ports.length) c.appendChild(dataTable(["Port", "State", "Service", "Latency", "Banner"],
      scan.ports.map(function (p) {
        return [String(p.port), badge(p.state), p.service || "—",
                p.latency === null || p.latency === undefined ? "—" : p.latency + " ms",
                p.banner || "—"];
      })));
    else c.appendChild(el("p", "muted", "No port rows in the result payload."));
    if (scan.headers.length) {
      c.appendChild(el("h3", null, "Findings & security headers"));
      c.appendChild(dataTable(["Check", "State", "Detail"], scan.headers.map(function (h) {
        h = h || {};
        if (typeof h === "string") return [h, badge("present", "ok"), "—"];
        return [String(L.pick(h, ["name", "header", "title", "check", "id"], "check")),
                badge(String(L.pick(h, ["status", "state", "severity"],
                                     h.present ? "present" : "missing"))),
                String(L.pick(h, ["value", "detail", "evidence", "remediation"], "—"))];
      })));
    }
    return c;
  }

  /* ================= PIPELINE ================= */
  function pipeNode(step, index) {
    var node = el("article", "pipe-node " + step.status);
    node.setAttribute("aria-label", "Step " + (index + 1) + ": " + step.title + ", " + step.status);
    node.appendChild(el("div", "node-step", "Step " + (index + 1)));
    node.appendChild(el("h4", null, step.title));
    if (step.detail) node.appendChild(el("p", null, step.detail));
    var meta = el("div", "item-meta");
    meta.appendChild(badge(step.status === "done" ? "done" : step.status,
      step.status === "done" ? "ok" : step.status === "running" ? "info"
        : step.status === "failed" ? "bad" : "warn")); // pending + blocked
    if (step.skill) meta.appendChild(badge(step.skill, "accent"));
    node.appendChild(meta);
    if (step.status === "running") {
      var prog = el("div", "progress" + (step.progress === null ? " indeterminate" : ""));
      var bar = el("i");
      if (step.progress !== null) bar.style.width = Math.round(step.progress * 100) + "%";
      prog.appendChild(bar);
      prog.setAttribute("role", "progressbar");
      if (step.progress !== null) {
        prog.setAttribute("aria-valuenow", String(Math.round(step.progress * 100)));
        prog.setAttribute("aria-valuemin", "0"); prog.setAttribute("aria-valuemax", "100");
      }
      node.appendChild(prog);
    }
    if (step.output) node.appendChild(el("div", "node-out", step.output));
    return node;
  }
  function pipelineRunView(run, onRefresh) {
    var wrap = el("div", "pipeline-wrap");
    var head = card(run.title, run.id ? "run " + run.id : "");
    var meta = el("div", "item-meta");
    meta.appendChild(badge(run.status, L.statusKind(run.status)));
    if (run.created) meta.appendChild(el("span", "small muted", "Started " + L.fmtWhen(run.created)));
    meta.appendChild(el("span", "small muted",
      run.steps.filter(function (s) { return s.status === "done"; }).length +
      " of " + run.steps.length + " steps done"));
    head.appendChild(meta);
    var prog = el("div", "progress");
    var bar = el("i");
    bar.style.width = Math.round(run.progress * 100) + "%";
    prog.appendChild(bar);
    prog.setAttribute("role", "progressbar");
    prog.setAttribute("aria-valuenow", String(Math.round(run.progress * 100)));
    prog.setAttribute("aria-valuemin", "0"); prog.setAttribute("aria-valuemax", "100");
    prog.setAttribute("aria-label", "Overall progress");
    head.appendChild(prog);
    if (run.brain && (run.brain.section || run.brain.plan.length)) {
      head.appendChild(el("p", "small muted",
        "Native agent router" +
        (run.brain.section ? " chose section \"" + run.brain.section + "\"" : "") +
        (run.brain.confidence !== null
          ? " (" + Math.round(run.brain.confidence * 100) + "% confidence)" : "") +
        (run.brain.plan.length ? " · plan: " + run.brain.plan.join(" → ") : "") +
        (run.brain.askFirst ? " · asks before acting" : "")));
    }
    if (run.rendered === false)
      head.appendChild(el("p", "small muted",
        "Final video not rendered yet" +
        (run.renderNote ? " — " + run.renderNote : "") + "."));
    wrap.appendChild(head);
    if (run.steps.length) {
      var flow = el("div", "pipe-flow");
      flow.setAttribute("role", "list");
      flow.setAttribute("aria-label", "Pipeline steps");
      run.steps.forEach(function (step, i) {
        if (i > 0) {
          var prev = run.steps[i - 1];
          flow.appendChild(el("div", "pipe-connector " +
            (prev.status === "done" ? "done" : prev.status === "running" ? "running" : "")));
        }
        var node = pipeNode(step, i);
        node.setAttribute("role", "listitem");
        flow.appendChild(node);
      });
      var flowCard = card("Plan & skills pipeline", "live");
      flowCard.appendChild(flow);
      wrap.appendChild(flowCard);
    } else {
      wrap.appendChild(stateCard(null, onRefresh, {
        title: "No steps reported yet",
        body: "The run exists but the backend has not reported its plan steps yet. This view refreshes automatically while a run is active."
      }));
    }
    if (run.videoUrl) {
      var vCard = card("Final video", "preview & download");
      var video = el("video", "video-preview");
      video.controls = true;
      video.preload = "metadata";
      video.src = L.apiUrl(state.baseUrl, L.safeLocalPath(run.videoUrl));
      vCard.appendChild(video);
      var actions = el("div", "toolbar");
      var dl = el("a", "primary-btn", "Download video");
      dl.href = L.apiUrl(state.baseUrl,
        L.safeLocalPath(run.downloadUrl || run.videoUrl));
      dl.setAttribute("download", "");
      actions.appendChild(dl);
      vCard.appendChild(actions);
      wrap.appendChild(vCard);
    }
    return wrap;
  }
  PAGE_RENDERERS.pipeline = function () {
    var panel = $("panel-pipeline");
    if (tokenGate(panel, "Pipeline",
      "Watch the agent plan, run skills and produce the final video.",
      PAGE_RENDERERS.pipeline)) return;
    setPanelBusy(panel, true);
    var seq = (state.pageSeq.pipeline = (state.pageSeq.pipeline || 0) + 1);
    if (state.pipelineTimer) { clearInterval(state.pipelineTimer); state.pipelineTimer = null; }
    panel.innerHTML = "";
    panel.appendChild(pageHead("Pipeline",
      "When the agent makes a video you see the whole journey here: plan steps, the skill each step uses, live status and progress, outputs, and the final video.",
      [refreshBtn(function () { PAGE_RENDERERS.pipeline(true); })]));
    var planCard = card("Ask the agent to make a video", "POST /admin/pipeline/plan");
    var form = el("div", "toolbar");
    var prompt = el("input", "text-input grow");
    prompt.type = "text";
    prompt.placeholder = "Describe the video — e.g. 30-second ad for a Kabul bakery, warm light";
    prompt.setAttribute("aria-label", "Describe the video");
    var planBtn = el("button", "primary-btn", "Plan & run");
    planBtn.type = "button";
    form.appendChild(prompt); form.appendChild(planBtn);
    if (state.pendingPipelinePrompt) {
      prompt.value = state.pendingPipelinePrompt;
      state.pendingPipelinePrompt = "";
    }
    planCard.appendChild(form);
    var planOut = el("div", "small muted");
    planOut.setAttribute("aria-live", "polite");
    planCard.appendChild(planOut);
    panel.appendChild(planCard);
    var runsBox = el("div", "pipeline-wrap");
    runsBox.appendChild(skeletonGrid(3));
    panel.appendChild(runsBox);

    function loadRuns(selectId) {
      function settle(promise) {
        return promise.then(function (v) { return { ok: true, value: v }; },
                            function (e) { return { ok: false, error: e }; });
      }
      // Two real sources: agent plan runs persisted by
      // POST /admin/pipeline/plan (GET /admin/pipeline/runs) and the
      // orchestration checkpoint (/api/v1/orchestration/runs).
      return Promise.all([
        settle(apiFetch(L.ENDPOINTS.pipelineAdminRuns)),
        settle(apiFetch(L.ENDPOINTS.pipelineRuns))
      ]).then(function (res) {
        if (state.pageSeq.pipeline !== seq || state.section !== "pipeline") return;
        if (!res[0].ok && !res[1].ok) throw res[0].error;
        var runs = [];
        if (res[0].ok) {
          var payload = L.unwrapApi(res[0].value) || {};
          var rawRuns = L.pickArray(payload, ["runs", "items"]);
          if (!rawRuns.length && payload.data && typeof payload.data === "object")
            rawRuns = L.pickArray(payload.data, ["runs", "items"]);
          runs = runs.concat(rawRuns.map(L.normalizePipelineRun).reverse());
        }
        // A just-planned run must render even if the backend list
        // has not caught up / a Refresh raced the POST (wave 21).
        if (state.pendingPipelineResult) {
          var pending = state.pendingPipelineResult;
          if (runs.some(function (r) { return r.id && r.id === pending.id; }))
            state.pendingPipelineResult = null;
          else runs.unshift(pending);
        }
        var data = res[1].ok ? res[1].value : null;
        if (data && data.available !== false && data.run)
          runs.push(L.normalizePipelineRun(data));
        runsBox.innerHTML = "";
        setPanelBusy(panel, false);
        if (!runs.length) {
          runsBox.appendChild(stateCard(null, function () { loadRuns(); }, {
            title: "No pipeline runs yet",
            body: "Describe a video above and choose Plan & run — the agent's plan steps, " +
              "the skill each step uses, status and progress will appear here. " +
              "Saved orchestration checkpoints appear here too."
          }));
          return;
        }
        var listCard = card("Runs", runs.length + " total");
        runs.slice(0, 12).forEach(function (run) {
          var row = el("button", "run-row");
          row.type = "button";
          var main = el("div", "run-main");
          main.appendChild(el("h4", null, run.title));
          main.appendChild(el("p", null,
            run.steps.length + " steps · " + Math.round(run.progress * 100) + "%" +
            (run.created ? " · " + L.fmtWhen(run.created) : "")));
          row.appendChild(main);
          row.appendChild(badge(run.source === "orchestration" ? "checkpoint" : "agent plan", "plain"));
          row.appendChild(badge(run.status, L.statusKind(run.status)));
          row.setAttribute("aria-label", "Open run: " + run.title + ", " + run.status);
          row.addEventListener("click", function () {
            if (run.source === "orchestration") {
              state.pipelineRunId = run.id;
              var old = runsBox.querySelector(".pipeline-wrap");
              var view = pipelineRunView(run, function () { loadRuns(run.id); });
              if (old && runsBox.children.length > 1) runsBox.replaceChild(view, runsBox.lastChild);
              else runsBox.appendChild(view);
              schedulePoll(run);
            } else openRun(run.id);
          });
          listCard.appendChild(row);
        });
        runsBox.appendChild(listCard);
        var initial = runs.filter(function (r) { return r.id === (selectId || state.pipelineRunId); })[0] || runs[0];
        runsBox.appendChild(pipelineRunView(initial, function () { loadRuns(initial.id); }));
        schedulePoll(initial);
      }).catch(function (err) {
        if (state.pageSeq.pipeline !== seq || state.section !== "pipeline") return;
        setPanelBusy(panel, false);
        runsBox.innerHTML = "";
        runsBox.appendChild(stateCard(err, function () { loadRuns(); }, "Pipeline"));
      });
    }
    function openRun(id) {
      if (!id) { loadRuns(); return; }
      state.pipelineRunId = id;
      apiFetch(L.ENDPOINTS.pipelineRun, { pathParams: { id: id } })
        .then(function (data) {
          if (state.section !== "pipeline") return;
          var run = L.normalizePipelineRun(
            (data && (data.run || data.pipeline)) || data);
          var old = runsBox.querySelector(".pipeline-wrap");
          var view = pipelineRunView(run, function () { openRun(id); });
          if (old && runsBox.children.length > 1) runsBox.replaceChild(view, runsBox.lastChild);
          else runsBox.appendChild(view);
          schedulePoll(run);
        })
        .catch(function () { loadRuns(id); });
    }
    function schedulePoll(run) {
      if (state.pipelineTimer) clearInterval(state.pipelineTimer);
      var active = run && (run.status === "running" || run.status === "pending" ||
        run.steps.some(function (s) { return s.status === "running"; }));
      if (!active) return;
      state.pipelineTimer = setInterval(function () {
        if (state.section !== "pipeline") {
          clearInterval(state.pipelineTimer); state.pipelineTimer = null; return;
        }
        // Never clobber a focused control, a playing video, or a
        // hidden tab with a poll re-render; the next tick retries.
        var video = runsBox.querySelector("video");
        if (document.hidden || runsBox.contains(document.activeElement) ||
            (video && !video.paused)) return;
        // Orchestration runs refresh from the checkpoint list; only
        // assumed-route runs use the per-run endpoint.
        if (run.id && run.source !== "orchestration") openRun(run.id);
        else loadRuns(run.id);
      }, 4000);
    }
    planBtn.addEventListener("click", function () {
      var v = prompt.value.trim();
      if (!v) { planOut.textContent = "Describe the video first."; prompt.focus(); return; }
      planBtn.disabled = true;
      var startedAt = Date.now();
      function tick() {
        planOut.textContent = "Asking the agent to plan… " +
          L.fmtDurationMs(Date.now() - startedAt) +
          " elapsed. Planning can take a while; the runs list below " +
          "refreshes automatically and your prompt stays here until it lands.";
      }
      tick();
      if (state.pipelinePlanTimer) clearInterval(state.pipelinePlanTimer);
      var elapsedTimer = setInterval(tick, 1000);
      // Poll the runs list while planning so a persisted run appears
      // even if the POST is slow or the user hits Refresh.
      state.pipelinePlanTimer = setInterval(function () {
        if (state.section !== "pipeline") {
          clearInterval(state.pipelinePlanTimer);
          state.pipelinePlanTimer = null;
          return;
        }
        loadRuns(state.pipelineRunId || undefined);
      }, 6000);
      apiFetch(L.ENDPOINTS.pipelinePlan,
        { method: "POST", body: { prompt: v }, timeoutMs: 600000 })
        .then(function (data) {
          var run = L.normalizePipelineRun(data);
          if (!run.title || run.title === "Untitled run") run.title = v;
          state.pendingPipelineResult = run;
          state.pipelineRunId = run.id || state.pipelineRunId;
          prompt.value = "";
          planOut.textContent = run.status === "failed"
            ? "The plan ran but a step failed — see the run below."
            : "Plan ready — see the run below. Native steps are done; " +
              "rendering runs through the media engine.";
          toast("Pipeline plan ready.");
          if (state.section === "pipeline") {
            if (state.pageSeq.pipeline !== seq) PAGE_RENDERERS.pipeline();
            else loadRuns(run.id || undefined);
          }
        })
        .catch(function (err) {
          planOut.textContent = "Could not start: " +
            L.humanizeErrorMessage(err.message) +
            " Your prompt is kept — try again, or check the runs below.";
        })
        .then(function () {
          clearInterval(elapsedTimer);
          if (state.pipelinePlanTimer) {
            clearInterval(state.pipelinePlanTimer);
            state.pipelinePlanTimer = null;
          }
          planBtn.disabled = false;
        });
    });
    prompt.addEventListener("keydown", function (ev) { if (ev.key === "Enter") planBtn.click(); });
    loadRuns();
  };

  /* ================= SKILLS ================= */
  PAGE_RENDERERS.skills = function (force) {
    var panel = $("panel-skills");
    if (freshEnough(panel, force)) return;
    if (tokenGate(panel, "Skills", "Everything the agent can do, in one catalog.",
      PAGE_RENDERERS.skills)) return;
    if (tokenGate(panel, "Skills", "Everything the agent can do, in one catalog.",
      PAGE_RENDERERS.skills)) return;
    setPanelBusy(panel, true);
    var seq = (state.pageSeq.skills = (state.pageSeq.skills || 0) + 1);
    panel.innerHTML = "";
    panel.appendChild(pageHead("Skills",
      "Everything the agent can do, in one catalog. Native skills run inside the binary; engine-driven skills call a media engine.",
      [refreshBtn(function () { PAGE_RENDERERS.skills(true); })]));
    panel.appendChild(skeletonGrid(3, "cards"));
    apiFetch(L.ENDPOINTS.skillsList).then(function (data) {
      if (state.pageSeq.skills !== seq || state.section !== "skills") return;
      var skills = L.normalizeSkills(data);
      panel.innerHTML = "";
      panel.appendChild(pageHead("Skills",
        "Everything the agent can do, in one catalog. Native skills run inside the binary; engine-driven skills call a media engine.",
        [updatedNote(), refreshBtn(function () { PAGE_RENDERERS.skills(true); })]));
      if (!skills.length) {
        markLoaded(panel);
        panel.appendChild(stateCard(null, PAGE_RENDERERS.skills, {
          title: "No skills reported",
          body: "The catalog route answered, but it listed no skills yet."
        }));
        return;
      }
      // Registry totals from payload counts (wave 21: page-local
      // tallies over the loaded 1000 posed as totals).
      var counts = L.skillsCounts(data, skills.length);
      var pageNative = skills.filter(function (s) { return s.kind === "native"; }).length;
      var pageEngine = skills.filter(function (s) { return s.kind === "engine"; }).length;
      var pageTested = skills.filter(function (s) { return s.tested; }).length;
      var stats = el("div", "grid stats");
      stats.appendChild(statCard("Skills", L.fmtNumber(counts.total),
        counts.total > skills.length
          ? "registry total · " + skills.length + " loaded here"
          : "in the catalog"));
      stats.appendChild(statCard("Tested",
        L.fmtNumber(counts.tested != null ? counts.tested : pageTested),
        counts.tested != null ? "registry total" : "of the loaded skills"));
      stats.appendChild(statCard("Native",
        L.fmtNumber(counts.native != null ? counts.native : pageNative),
        counts.native != null ? "registry total · run inside the binary"
          : "of the loaded skills"));
      stats.appendChild(statCard("Engine-driven",
        L.fmtNumber(counts.engine != null ? counts.engine : pageEngine),
        counts.engine != null ? "registry total · call a media engine"
          : "of the loaded skills"));
      stats.appendChild(statCard("Categories",
        L.fmtNumber(counts.categories != null ? counts.categories
          : new Set(skills.map(function (s) { return s.category; })).size),
        counts.categories != null ? "registry groups" : "loaded groups"));
      panel.appendChild(stats);

      var categories = ["All"].concat(Array.from(new Set(skills.map(function (s) { return s.category; }))).sort());
      var activeCat = "All", activeKind = "all", query = "";
      var toolbar = el("div", "toolbar");
      var search = el("input", "text-input grow");
      search.type = "search"; search.placeholder = "Search skills…";
      search.setAttribute("aria-label", "Search skills");
      toolbar.appendChild(search);
      [["all", "All kinds"], ["native", "Native"], ["engine", "Engine-driven"]].forEach(function (pair) {
        var b = el("button", "filter-chip", pair[1]);
        b.type = "button";
        b.setAttribute("aria-pressed", pair[0] === activeKind ? "true" : "false");
        b.dataset.kind = pair[0];
        b.addEventListener("click", function () {
          activeKind = pair[0];
          toolbar.querySelectorAll("[data-kind]").forEach(function (x) {
            x.setAttribute("aria-pressed", x.dataset.kind === activeKind ? "true" : "false");
          });
          draw();
        });
        toolbar.appendChild(b);
      });
      panel.appendChild(toolbar);
      var chips = el("div", "chip-row");
      chips.setAttribute("role", "group"); chips.setAttribute("aria-label", "Skill categories");
      panel.appendChild(chips);
      var gridBox = el("div");
      panel.appendChild(gridBox);
      function drawChips() {
        chips.innerHTML = "";
        categories.forEach(function (cat) {
          var b = el("button", "filter-chip", cat);
          b.type = "button"; b.setAttribute("aria-pressed", cat === activeCat ? "true" : "false");
          b.addEventListener("click", function () { activeCat = cat; drawChips(); draw(); refocusChip(chips, cat); });
          chips.appendChild(b);
        });
      }
      function draw() {
        var stale = $("skill-detail-card");
        if (stale) stale.remove();
        gridBox.innerHTML = "";
        var shown = skills.filter(function (s) {
          return (activeCat === "All" || s.category === activeCat) &&
            (activeKind === "all" || s.kind === activeKind) &&
            (!query || (s.name + " " + s.id + " " + s.description + " " + s.category +
              " " + (s.tags || []).join(" ")).toLowerCase().indexOf(query) !== -1);
        });
        if (!shown.length) {
          gridBox.appendChild(clearSearchCard("No skills match",
            activeKind === "engine" && counts.engine === 0
              ? "This registry has no engine-driven skills — every skill " +
                "runs natively inside the binary."
              : "Try a different search, category or kind.", function () {
              query = ""; search.value = ""; activeCat = "All"; activeKind = "all";
              toolbar.querySelectorAll("[data-kind]").forEach(function (x) {
                x.setAttribute("aria-pressed", x.dataset.kind === "all" ? "true" : "false");
              });
              drawChips(); draw(); search.focus();
            }));
          return;
        }
        if (shown.length > 120)
          gridBox.appendChild(el("p", "small muted",
            "Showing the first 120 of " + shown.length +
            " matching skills — search or pick a category to narrow it down."));
        var grid = el("div", "grid cards");
        shown.slice(0, 120).forEach(function (skill) {
          var c = el("article", "item-card");
          c.appendChild(el("h4", null, skill.name));
          if (skill.description) c.appendChild(el("p", null, skill.description));
          var meta = el("div", "item-meta");
          if (skill.kind === "native") meta.appendChild(badge("native", "ok"));
          else if (skill.kind === "engine") meta.appendChild(badge("engine-driven", "info"));
          meta.appendChild(badge(skill.category, "accent"));
          if (skill.tested) meta.appendChild(badge("tested", "ok"));
          if (skill.version) meta.appendChild(badge("v" + skill.version.replace(/^v/, ""), "plain"));
          c.appendChild(meta);
          if (skill.tools.length)
            c.appendChild(el("div", "small muted", "Tools: " + skill.tools.slice(0, 6).join(", ")));
          var actions = el("div", "card-actions");
          var details = el("button", "ghost-btn", "Details");
          details.type = "button";
          details.setAttribute("aria-label", "Details for skill " + skill.name);
          details.addEventListener("click", function () {
            openSkillDetail(skill, details, gridBox);
          });
          actions.appendChild(details);
          var use = el("button", "ghost-btn", "Use in Pipeline");
          use.type = "button";
          use.addEventListener("click", function () {
            // Actually carry the skill into Pipeline (prefilled
            // prompt), not just a toast that forgets it.
            state.pendingPipelinePrompt =
              "Make a video using the \"" + skill.name + "\" skill: ";
            showSection("pipeline", true);
            var promptInput = document.querySelector("#panel-pipeline .toolbar input");
            if (promptInput) {
              promptInput.focus();
              promptInput.setSelectionRange(promptInput.value.length,
                                            promptInput.value.length);
            }
            toast("Skill added to the Pipeline prompt — describe your video.");
          });
          actions.appendChild(use);
          c.appendChild(actions);
          grid.appendChild(c);
        });
        gridBox.appendChild(grid);
      }
      search.addEventListener("input", L.debounce(function () {
        query = search.value.trim().toLowerCase(); draw();
      }));
      drawChips(); draw();
      markLoaded(panel);
    }).catch(function (err) {
      if (state.pageSeq.skills !== seq || state.section !== "skills") return;
      setPanelBusy(panel, false);
      panel.innerHTML = "";
      panel.appendChild(pageHead("Skills",
        "Everything the agent can do, in one catalog.",
        [refreshBtn(function () { PAGE_RENDERERS.skills(true); })]));
      panel.appendChild(stateCard(err, PAGE_RENDERERS.skills, "Skills"));
    });
  };

  // Skill detail: GET /admin/skills/{id} (descriptor + executable +
  // MCP tool). Inline card above the grid; Close returns focus.
  function openSkillDetail(skill, opener, gridBox) {
    var existing = $("skill-detail-card");
    if (existing) existing.remove();
    var c = card("Skill: " + skill.name, "GET /admin/skills/" + skill.id);
    c.id = "skill-detail-card";
    var body = el("div");
    body.setAttribute("aria-live", "polite");
    body.appendChild(el("p", "muted", "Loading skill detail…"));
    c.appendChild(body);
    var row = el("div", "toolbar");
    var close = el("button", "ghost-btn", "Close details");
    close.type = "button";
    close.addEventListener("click", function () {
      c.remove();
      if (opener && opener.offsetParent !== null) opener.focus();
    });
    row.appendChild(close);
    c.appendChild(row);
    gridBox.parentNode.insertBefore(c, gridBox);
    c.scrollIntoView({ behavior: "smooth", block: "start" });
    close.focus();
    apiFetch(L.ENDPOINTS.skillDetail, { pathParams: { id: skill.id } })
      .then(function (payload) {
        if (!document.body.contains(c)) return;
        var d = L.normalizeSkillDetail(payload);
        body.innerHTML = "";
        if (d.description) body.appendChild(el("p", null, d.description));
        body.appendChild(kvList([
          ["Id", d.id],
          ["Category", d.category],
          ["Execution", d.execution || d.kind],
          ["Executable here", d.executable == null ? ""
            : badge(d.executable ? "yes" : "no", d.executable ? "ok" : "warn")],
          ["Tested", d.tested ? "yes" : "not marked tested"],
          ["Version", d.version ? "v" + d.version.replace(/^v/, "") : ""],
          ["Tags", d.tags.join(", ")],
          ["MCP tool", d.mcpTool]
        ]));
      })
      .catch(function (err) {
        if (!document.body.contains(c)) return;
        body.innerHTML = "";
        body.appendChild(stateCard(err, function () {
          openSkillDetail(skill, opener, gridBox);
        }, "Skill detail"));
      });
  }

  /* ================= agent behavior (wave 19) =================
   * Skydive-style controls over the same backend store as CLI/MCP:
   * voice/text toggle, guide/do, overlay annotation cards, stop +
   * Esc-twice, cursor/action speed, custom instructions, shortcut,
   * sensitive review, usage budget pause/continue, live timeline,
   * goal plan/run/status/resume/cancel/schedule/takeover, and
   * browser-use / computer-use probe/plan/actions. Guide mode never
   * dispatches; browser actions go only into the one already-open
   * tab; live desktop execution fails closed on the backend and the
   * exact refusal is shown here — never a simulated success. */
  var agent = {
    settings: L.normalizeBehaviorSettings(null),
    status: null, goal: null, payload: null, connected: false,
    objective: "", actionsJson: "[{\"type\":\"screenshot\"}]",
    port: "", esc: L.createEscTwice(900), recognition: null,
    listening: false, loading: false, timer: null
  };
  function agentNote(text) { return el("p", "agent-note", text); }
  function agentBtn(cls, label, focusKey, onClick) {
    var b = el("button", cls, label);
    b.type = "button";
    if (focusKey) b.dataset.agentFocus = focusKey;
    b.addEventListener("click", function () { onClick(b); });
    return b;
  }
  function renderAgentPanel() {
    var panel = $("agent-panel");
    if (!panel) return;
    var active = document.activeElement;
    var focusKey = active && panel.contains(active) && active.dataset
      ? active.dataset.agentFocus : null;
    var s = agent.settings;
    panel.innerHTML = "";
    var c = el("section", "agent-card");
    c.setAttribute("aria-label", "Agent behavior controls");
    var h = el("h3", null, "Agent");
    h.appendChild(badge(s.execution_mode === "do" ? "Do" : "Guide",
      s.execution_mode === "do" ? "warn" : "ok"));
    c.appendChild(h);
    c.appendChild(agentNote(agent.connected
      ? "Connected to the local behavior store (same settings as CLI/MCP). " +
        "Guide annotates only; live browser/desktop proof is still pending."
      : "Local controls only — add the admin token in Settings to sync " +
        "with CLI/MCP. Nothing here simulates a live browser or desktop."));

    function seg(label, values, current, key, onPick) {
      c.appendChild(el("div", "agent-note", label));
      var row = el("div", "agent-seg");
      row.setAttribute("role", "group");
      row.setAttribute("aria-label", label);
      values.forEach(function (v) {
        var b = agentBtn("", v.label, key + "-" + v.value, function () {
          onPick(v.value);
        });
        b.setAttribute("aria-pressed", String(current === v.value));
        row.appendChild(b);
      });
      c.appendChild(row);
    }
    seg("Input", [{ value: "text", label: "Text" },
                  { value: "voice", label: "Voice" }],
      s.input_mode, "input", setInputMode);
    seg("Mode", [{ value: "guide", label: "Guide — annotate" },
                 { value: "do", label: "Do — execute" }],
      s.execution_mode, "mode", function (v) {
        saveBehavior({ execution_mode: v });
      });

    [["overlay_annotations", "Overlay annotation cards"],
     ["watch_cards", "Watch cards"],
     ["sensitive_review", "Sensitive review pause"],
     ["esc_twice_stop", "Esc twice to stop"]].forEach(function (pair) {
      var row = el("div", "agent-row");
      var lab = el("label", null, pair[1]);
      lab.htmlFor = "agent-" + pair[0];
      var box = el("input");
      box.type = "checkbox"; box.id = "agent-" + pair[0];
      box.checked = s[pair[0]] === true;
      box.dataset.agentFocus = pair[0];
      box.addEventListener("change", function () {
        var patch = {}; patch[pair[0]] = box.checked;
        saveBehavior(patch);
      });
      row.appendChild(lab); row.appendChild(box);
      c.appendChild(row);
    });

    [["cursor_speed", "Cursor speed"], ["action_speed", "Action speed"]]
      .forEach(function (pair) {
        var row = el("div", "agent-row");
        var lab = el("label", null, pair[1]);
        lab.htmlFor = "agent-" + pair[0];
        var range = el("input");
        range.type = "range"; range.id = "agent-" + pair[0];
        range.min = "0.25"; range.max = "4"; range.step = "0.25";
        range.value = String(s[pair[0]]);
        range.dataset.agentFocus = pair[0];
        var out = el("output", null, Number(s[pair[0]]).toFixed(2) + "×");
        out.htmlFor = range.id;
        range.addEventListener("input", function () {
          out.textContent = Number(range.value).toFixed(2) + "×";
        });
        range.addEventListener("change", function () {
          var patch = {}; patch[pair[0]] = Number(range.value);
          saveBehavior(patch);
        });
        row.appendChild(lab); row.appendChild(range); row.appendChild(out);
        c.appendChild(row);
      });

    var instr = el("textarea");
    instr.rows = 2; instr.maxLength = 2000;
    instr.placeholder = "Custom instructions — how you like to work " +
      "(never overrides safety gates)";
    instr.setAttribute("aria-label", "Custom instructions");
    instr.dataset.agentFocus = "instructions";
    // Drafts survive unrelated panel re-renders (any other control
    // calls renderAgentPanel); without this, typed-but-unsaved
    // instructions/shortcut were silently wiped.
    instr.value = agent.instructionsDraft != null
      ? agent.instructionsDraft : (s.custom_instructions || "");
    instr.addEventListener("input", function () {
      agent.instructionsDraft = instr.value;
    });
    c.appendChild(instr);
    var shortcutRow = el("div", "agent-row");
    var shortcut = el("input");
    shortcut.type = "text";
    shortcut.value = agent.shortcutDraft != null ? agent.shortcutDraft : s.shortcut;
    shortcut.addEventListener("input", function () {
      agent.shortcutDraft = shortcut.value;
    });
    shortcut.setAttribute("aria-label", "Agent shortcut chord");
    shortcut.dataset.agentFocus = "shortcut";
    shortcutRow.appendChild(el("label", null, "Shortcut"));
    shortcutRow.appendChild(shortcut);
    c.appendChild(shortcutRow);
    var saveRow = el("div", "agent-actions");
    saveRow.appendChild(agentBtn("ghost-btn", "Save instructions",
      "save-instructions", function () {
        agent.instructionsDraft = null;
        saveBehavior({ custom_instructions: instr.value });
      }));
    saveRow.appendChild(agentBtn("ghost-btn", "Apply shortcut",
      "apply-shortcut", function () {
        var normalized = L.validateShortcut(shortcut.value);
        if (!normalized) {
          toast("Shortcut needs a modifier + key, e.g. ctrl+shift+space.", true);
          shortcut.focus(); return;
        }
        agent.shortcutDraft = null;
        saveBehavior({ shortcut: normalized });
      }));
    c.appendChild(saveRow);
    c.appendChild(agentNote("Shortcut works inside web chat (focuses the " +
      "message box / starts voice). No OS-global hotkey is registered."));

    // Usage budget: meter, pause state, explicit continue.
    var budget = L.budgetState(s, agent.status && agent.status.usage);
    var meter = el("div", "budget-meter" + (budget.paused ? " paused" : ""));
    meter.setAttribute("role", "progressbar");
    meter.setAttribute("aria-label", "Usage budget");
    meter.setAttribute("aria-valuemin", "0");
    meter.setAttribute("aria-valuemax", "100");
    meter.setAttribute("aria-valuenow",
      String(Math.round(budget.fraction * 100)));
    var fill = el("span");
    fill.style.width = Math.round(budget.fraction * 100) + "%";
    meter.appendChild(fill);
    c.appendChild(meter);
    c.appendChild(agentNote("Usage: " + budget.actionsUsed + " / " +
      (budget.maxActions || "∞") + " actions · " + budget.tokensUsed +
      " / " + (budget.maxTokens || "∞") + " tokens" +
      (budget.paused ? " — paused (" +
        (budget.pausedReason || "budget reached") + ")" : "")));
    if (budget.paused) {
      var cont = el("div", "agent-actions");
      cont.appendChild(agentBtn("primary-btn", "Continue past pause",
        "continue", function (b) {
          if (!busyButton(b, "Continuing…")) return;
          apiFetch(L.ENDPOINTS.behaviorContinue, { body: {} })
            .then(function () {
              toast("Usage pause cleared; counters reset.");
              return loadBehavior(true);
            })
            .catch(function (e) { toast(e.message, true); renderAgentPanel(); });
        }));
      c.appendChild(cont);
    }

    // Goal: plan, then run/resume/cancel/schedule/takeover/status.
    var objective = el("input");
    objective.type = "text"; objective.value = agent.objective;
    objective.placeholder = "Goal — e.g. research the report totals";
    objective.setAttribute("aria-label", "Goal objective");
    objective.dataset.agentFocus = "objective";
    objective.addEventListener("input", function () {
      agent.objective = objective.value;
    });
    c.appendChild(objective);
    var goalRow = el("div", "agent-actions");
    goalRow.appendChild(agentBtn("primary-btn", "Plan goal", "plan-goal",
      function (b) {
        var text = objective.value.trim();
        if (!text) { objective.focus(); return; }
        if (!busyButton(b, "Planning…")) return;
        apiFetch(L.ENDPOINTS.goalPlan, { body: { objective: text } })
          .then(function (data) {
            agent.payload = data;
            agent.goal = data.goal || null;
            activity("", "Goal planned",
              (agent.goal && agent.goal.id) || "");
            renderAgentPanel(); loadBehavior(true);
          })
          .catch(function (e) { toast(e.message, true); renderAgentPanel(); });
      }));
    c.appendChild(goalRow);
    if (agent.goal) {
      var g = agent.goal;
      c.appendChild(agentNote("Goal " + g.id + " — " + g.status +
        " · " + (g.nodes || 0) + " nodes" +
        ((g.pending_approvals || []).length
          ? " · awaiting review: " + g.pending_approvals.join(", ") : "")));
      var actions = el("div", "agent-actions");
      function goalAction(label, action, extra, focus) {
        actions.appendChild(agentBtn("ghost-btn", label, focus,
          function (b) {
            if (!busyButton(b, label + "…")) return;
            var body = { action: action, id: g.id };
            Object.keys(extra || {}).forEach(function (k) {
              body[k] = extra[k];
            });
            apiFetch(L.ENDPOINTS.goalAction, { body: body })
              .then(function (data) {
                agent.payload = data;
                if (data.goal) agent.goal = data.goal;
                activity("", "Goal " + action,
                  (agent.goal && agent.goal.status) || "");
                renderAgentPanel(); loadBehavior(true);
              })
              .catch(function (e) {
                toast(e.message, true); renderAgentPanel();
              });
          }));
      }
      goalAction(s.execution_mode === "guide" ? "Guide me" : "Run",
        "run", { execution_mode: s.execution_mode }, "goal-run");
      if ((g.pending_approvals || []).length) {
        goalAction("Approve & resume", "resume",
          { execution_mode: "do", approved: g.pending_approvals },
          "goal-approve");
      }
      goalAction("Status", "status", {}, "goal-status");
      goalAction("Take over", "takeover", {}, "goal-takeover");
      goalAction("Schedule +1h", "schedule", { delay_secs: 3600 },
        "goal-schedule");
      goalAction("Cancel", "cancel", {}, "goal-cancel");
      c.appendChild(actions);
    }

    // Browser-use / computer-use: probe, plan, actions (fail closed).
    var probe = agent.status || {};
    var bu = probe.browser_use || {}, cu = probe.computer_use || {};
    c.appendChild(agentNote("Browser-use: " +
      (bu.browser_reachable === true ? "already-open browser reachable"
        : bu.browser_reachable === false ? "browser not reachable"
        : "not probed (pass a debug port)") +
      " · live_proven=false. Computer-use: live desktop unproven, " +
      "execution fails closed."));
    var portRow = el("div", "agent-row");
    var port = el("input");
    port.type = "text"; port.inputMode = "numeric"; port.value = agent.port;
    port.placeholder = "CDP port";
    port.setAttribute("aria-label", "Already-open browser debug port");
    port.dataset.agentFocus = "port";
    port.addEventListener("input", function () { agent.port = port.value; });
    portRow.appendChild(el("label", null, "Browser port"));
    portRow.appendChild(port);
    c.appendChild(portRow);
    var details = el("details", "agent-details");
    details.appendChild(el("summary", null, "Typed actions JSON"));
    var actionsBox = el("textarea");
    actionsBox.rows = 3; actionsBox.value = agent.actionsJson;
    actionsBox.setAttribute("aria-label", "Typed browser or computer actions JSON");
    actionsBox.dataset.agentFocus = "actions-json";
    actionsBox.addEventListener("input", function () {
      agent.actionsJson = actionsBox.value;
    });
    details.appendChild(actionsBox);
    details.appendChild(agentNote("Browser: navigate/click/type/scroll/" +
      "drag/key/wait/screenshot. Computer: click/move/drag/type/key/" +
      "scroll/wait/screenshot. Sign-in, CAPTCHA and passwords stay " +
      "human-only; unknown actions are rejected by the backend."));
    c.appendChild(details);
    function surfaceCall(endpoint, body, label, b) {
      if (!busyButton(b, label + "…")) return;
      apiFetch(endpoint, { body: body })
        .then(function (data) {
          agent.payload = data;
          activity("", label, data.status ||
            (data.executed ? "executed" : "planned / guided"));
          renderAgentPanel(); loadBehavior(true);
        })
        .catch(function (e) {
          // Fail-closed refusals (no browser, desktop unavailable)
          // are the honest result — show them verbatim.
          activity("error", label + " refused", e.message);
          toast(e.message, true);
          renderAgentPanel();
        });
    }
    function typedActions() {
      try {
        var parsed = JSON.parse(agent.actionsJson);
        if (!Array.isArray(parsed) || !parsed.length) throw new Error("empty");
        return parsed;
      } catch (e) {
        toast("Actions must be a non-empty JSON array.", true);
        return null;
      }
    }
    var surfaceRow = el("div", "agent-actions");
    surfaceRow.appendChild(agentBtn("ghost-btn", "Probe", "probe",
      function (b) {
        if (!busyButton(b, "Probing…")) return;
        var p = parseInt(agent.port, 10);
        var path = L.ENDPOINTS.browserProbe.path +
          (p > 0 && p <= 65535 ? "?port=" + p : "");
        Promise.all([
          settle(apiFetch({ method: "GET", path: path, admin: true })),
          settle(apiFetch(L.ENDPOINTS.computerProbe))
        ]).then(function (res) {
          agent.status = agent.status || {};
          if (res[0].ok) agent.status.browser_use = res[0].value;
          if (res[1].ok) agent.status.computer_use = res[1].value;
          var err = (!res[0].ok && res[0].error) ||
            (!res[1].ok && res[1].error);
          if (err) toast(err.message, true);
          else activity("", "Probe", "browser + computer state refreshed");
          renderAgentPanel();
        });
      }));
    surfaceRow.appendChild(agentBtn("ghost-btn", "Browser plan",
      "browser-plan", function (b) {
        var acts = typedActions(); if (!acts) return;
        surfaceCall(L.ENDPOINTS.browserPlan,
          { objective: agent.objective.trim() || "Browser actions",
            actions: acts }, "Browser plan", b);
      }));
    surfaceRow.appendChild(agentBtn("ghost-btn", "Browser actions",
      "browser-actions", function (b) {
        var acts = typedActions(); if (!acts) return;
        var body = { objective: agent.objective.trim() || "Browser actions",
          actions: acts, execution_mode: s.execution_mode };
        var p = parseInt(agent.port, 10);
        if (p > 0 && p <= 65535) body.debug_port = p;
        surfaceCall(L.ENDPOINTS.browserActions, body, "Browser actions", b);
      }));
    surfaceRow.appendChild(agentBtn("ghost-btn", "Computer plan",
      "computer-plan", function (b) {
        var acts = typedActions(); if (!acts) return;
        surfaceCall(L.ENDPOINTS.computerPlan,
          { objective: agent.objective.trim() || "Computer actions",
            actions: acts }, "Computer plan", b);
      }));
    surfaceRow.appendChild(agentBtn("ghost-btn", "Computer actions",
      "computer-actions", function (b) {
        var acts = typedActions(); if (!acts) return;
        surfaceCall(L.ENDPOINTS.computerActions,
          { objective: agent.objective.trim() || "Computer actions",
            actions: acts, execution_mode: s.execution_mode },
          "Computer actions", b);
      }));
    c.appendChild(surfaceRow);

    // Overlay annotation + watch/approval/budget/takeover cards.
    var payload = agent.payload || {};
    if (payload.watch) {
      var watch = el("div", "watch-card");
      watch.appendChild(el("div", "ov-title",
        payload.watch.title || "Watch"));
      watch.appendChild(el("div", "ov-meta",
        (payload.watch.status || "") + " — " +
        (payload.watch.detail || "")));
      c.appendChild(watch);
    }
    (payload.cards || []).forEach(function (cardData) {
      var cardEl = el("div", "overlay-card sensitive");
      cardEl.appendChild(el("div", "ov-title",
        L.titleCase(cardData.kind || "card") + " — " +
        (cardData.status || "")));
      if (cardData.detail)
        cardEl.appendChild(el("div", "ov-meta", cardData.detail));
      if ((cardData.pending_approvals || []).length)
        cardEl.appendChild(el("div", "ov-meta",
          "Awaiting review: " + cardData.pending_approvals.join(", ")));
      c.appendChild(cardEl);
    });
    L.overlayCards(payload).forEach(function (cardData) {
      var cardEl = el("div", "overlay-card " + cardData.risk);
      cardEl.appendChild(el("div", "ov-step", "STEP " + cardData.step));
      cardEl.appendChild(el("div", "ov-title",
        cardData.annotation || cardData.title));
      cardEl.appendChild(el("div", "ov-meta",
        cardData.actionKind + " · " + cardData.risk +
        (cardData.requiresApproval ? " · needs approval" : "")));
      c.appendChild(cardEl);
    });

    var stopRow = el("div", "agent-actions");
    var stop = agentBtn("agent-stop", "Stop agent", "stop", function () {
      stopAgent("Stop button");
    });
    stopRow.appendChild(stop);
    c.appendChild(stopRow);
    c.appendChild(agentNote("Stop cancels live goals and pauses usage " +
      "until Continue. Esc twice does the same when enabled."));

    // Live timeline (persisted cross-surface, newest first).
    var timeline = (agent.status && agent.status.timeline) || [];
    if (timeline.length) {
      c.appendChild(el("div", "agent-note", "Live timeline"));
      var list = el("ol", "agent-timeline");
      timeline.slice(0, 8).forEach(function (ev) {
        var li = el("li", null,
          (ev.kind || "") + (ev.detail ? " — " + ev.detail : ""));
        li.title = ev.surface || "";
        list.appendChild(li);
      });
      c.appendChild(list);
    }
    panel.appendChild(c);
    if (focusKey) {
      var next = panel.querySelector(
        "[data-agent-focus=\"" + focusKey + "\"]");
      if (next && document.activeElement === document.body) next.focus();
    }
    syncVoiceButton();
    syncShortcutHint();
  }
  // The composer hint span shipped empty and nothing ever filled
  // it; show the currently bound agent shortcut there.
  function syncShortcutHint() {
    var hint = $("composer-shortcut-hint");
    if (!hint) return;
    var chord = String((agent.settings && agent.settings.shortcut) || "")
      .split("+").map(function (part) {
        return part.charAt(0).toUpperCase() + part.slice(1);
      }).join("+");
    hint.textContent = chord ? chord + " agent shortcut" : "";
  }
  function saveBehavior(patch) {
    agent.settings = L.normalizeBehaviorSettings(
      Object.assign({}, agent.settings, patch));
    renderAgentPanel();
    apiFetch(L.ENDPOINTS.behaviorSettings, { body: { patch: patch } })
      .then(function (data) {
        agent.connected = true;
        if (data.settings)
          agent.settings = L.normalizeBehaviorSettings(data.settings);
        renderAgentPanel();
      })
      .catch(function (e) {
        agent.connected = false;
        toast("Behavior setting kept locally only: " + e.message, true);
        renderAgentPanel();
      });
  }
  function loadBehavior(force) {
    if (agent.loading && !force) return Promise.resolve();
    agent.loading = true;
    return apiFetch(L.ENDPOINTS.behaviorStatus)
      .then(function (data) {
        agent.connected = true;
        agent.status = data;
        if (data.settings)
          agent.settings = L.normalizeBehaviorSettings(data.settings);
        if (!agent.goal && (data.goals || []).length)
          agent.goal = data.goals[data.goals.length - 1];
        else if (agent.goal) {
          var fresh = (data.goals || []).filter(function (g) {
            return g.id === agent.goal.id;
          })[0];
          if (fresh) agent.goal = fresh;
        }
      })
      .catch(function () { agent.connected = false; })
      .then(function () {
        agent.loading = false;
        // Never yank the card away while the user is typing in it.
        var panel = $("agent-panel");
        var active = document.activeElement;
        var editing = panel && active && panel.contains(active) &&
          /^(TEXTAREA|INPUT)$/.test(active.tagName);
        if (!editing) renderAgentPanel();
      });
  }
  function stopAgent(source) {
    if (state.abort) state.abort.abort();
    stopVoice();
    activity("", "Agent stopped", source);
    apiFetch(L.ENDPOINTS.behaviorStop, { body: {} })
      .then(function (data) {
        toast("Stopped " + ((data.stopped_goals || []).length) +
          " goal(s); usage paused until Continue.");
        return loadBehavior(true);
      })
      .catch(function (e) {
        toast("Chat stopped locally; backend stop failed: " +
          e.message, true);
        renderAgentPanel();
      });
  }
  function speechCtor() {
    return window.SpeechRecognition || window.webkitSpeechRecognition || null;
  }
  function syncVoiceButton() {
    var btn = $("voice-btn");
    if (!btn) return;
    var available = !!speechCtor();
    btn.hidden = !available;
    btn.setAttribute("aria-pressed", String(agent.listening));
    btn.title = available
      ? "Voice input (browser speech recognition)"
      : "Voice input unavailable in this browser — text stays on";
  }
  function setInputMode(mode) {
    if (mode === "voice" && !speechCtor()) {
      toast("Voice input is unavailable in this browser; staying on text. " +
        "No transcript is faked.", true);
      saveBehavior({ input_mode: "text" });
      return;
    }
    saveBehavior({ input_mode: mode });
    if (mode === "voice") startVoice();
    else stopVoice();
  }
  function startVoice() {
    var Ctor = speechCtor();
    if (!Ctor) { setInputMode("text"); return; }
    if (agent.listening) { stopVoice(); return; }
    var rec = new Ctor();
    rec.lang = navigator.language || "en-US";
    rec.interimResults = true;
    rec.continuous = false;
    var base = $("input").value;
    rec.onresult = function (ev) {
      var text = "";
      for (var i = 0; i < ev.results.length; i++)
        text += ev.results[i][0].transcript;
      $("input").value = (base ? base.replace(/\s+$/, "") + " " : "") + text;
      autoGrow(); refreshSendState();
    };
    rec.onerror = function (ev) {
      agent.listening = false;
      toast("Voice input stopped (" + (ev.error || "error") +
        "); text input is still on.", true);
      syncVoiceButton();
    };
    rec.onend = function () {
      agent.listening = false;
      agent.recognition = null;
      syncVoiceButton();
    };
    try {
      rec.start();
      agent.recognition = rec;
      agent.listening = true;
      activity("", "Listening", "voice input — speak, then review before sending");
    } catch (e) {
      toast("Voice input could not start; staying on text.", true);
    }
    syncVoiceButton();
  }
  function stopVoice() {
    if (agent.recognition) {
      try { agent.recognition.stop(); } catch (e) { /* already stopped */ }
    }
    agent.listening = false;
    syncVoiceButton();
  }
  function initAgentPanel() {
    renderAgentPanel();
    loadBehavior(true);
    $("voice-btn").addEventListener("click", function () {
      if (agent.settings.input_mode !== "voice") setInputMode("voice");
      else if (agent.listening) stopVoice();
      else startVoice();
    });
    if (agent.timer) clearInterval(agent.timer);
    agent.timer = setInterval(function () {
      if (document.hidden || state.section !== "chat") return;
      loadBehavior(false);
    }, 5000);
  }

  /* ================= settings / shortcuts / init ================= */
  var lastFocus = null;
  function openDialog(backdropId, focusId) {
    lastFocus = document.activeElement;
    $(backdropId).hidden = false;
    if (focusId) $(focusId).focus();
  }
  function closeDialog(backdropId, keepFocus) {
    $(backdropId).hidden = true;
    if (!keepFocus && lastFocus && lastFocus.focus &&
        lastFocus.offsetParent !== null) lastFocus.focus();
  }
  function trapTab(backdropId, ev) {
    if (ev.key !== "Tab") return;
    var focusables = $(backdropId).querySelectorAll(
      "button, input, textarea, select, a[href], [tabindex]:not([tabindex='-1'])");
    var list = Array.prototype.filter.call(focusables, function (n) { return !n.disabled && n.offsetParent !== null; });
    if (!list.length) return;
    var first = list[0], last = list[list.length - 1];
    if (ev.shiftKey && document.activeElement === first) { ev.preventDefault(); last.focus(); }
    else if (!ev.shiftKey && document.activeElement === last) { ev.preventDefault(); first.focus(); }
  }
  function openSettings() {
    $("set-base-url").value = state.baseUrl;
    $("set-base-url").placeholder =
      "Leave empty for " + (location.origin || "this page's origin");
    $("set-virtual-key").value = virtualKey();
    $("set-virtual-key").type = "password";
    $("set-admin-token").value = adminToken();
    $("set-admin-token").type = "password";
    $("set-system-prompt").value = state.systemPrompt;
    $("set-temperature").value = state.temperature;
    $("temp-value").textContent = Number(state.temperature).toFixed(1);
    $("settings-agent").checked = state.agentMode;
    openDialog("settings-backdrop", null);
    // Focusing the first field scrolled the title off-screen
    // (wave 21 clipping); start at the top, focus without scroll.
    var dlg = $("settings-dialog");
    if (dlg) dlg.scrollTop = 0;
    try { $("set-base-url").focus({ preventScroll: true }); }
    catch (e) { $("set-base-url").focus(); }
  }
  function saveSettingsDialog() {
    var baseUrl = L.normalizeBaseUrl($("set-base-url").value);
    if (baseUrl === null) {
      toast("Gateway base URL must be a plain http:// or https:// address " +
            "(no user name, password, query or fragment). Nothing was saved.", true);
      $("set-base-url").focus();
      return;
    }
    state.baseUrl = baseUrl;
    state.systemPrompt = $("set-system-prompt").value;
    state.temperature = parseFloat($("set-temperature").value);
    sessionSet(SS_KEY, $("set-virtual-key").value.trim());
    sessionSet(SS_ADMIN, $("set-admin-token").value.trim());
    state.tokenCardShown = false;
    saveSettings();
    closeDialog("settings-backdrop");
    toast("Settings saved.");
    loadModels();
    loadBehavior(true);
    if (state.section !== "chat") PAGE_RENDERERS[state.section](true);
  }
  var SHORTCUTS = [
    ["Alt+1 … Alt+8", "Switch section (Chat, Console, Studio, Telegram, News, Scanner, Pipeline, Skills)"],
    ["Arrow keys on tabs", "Move between section tabs"],
    ["Ctrl+Shift+N", "New chat"],
    ["Enter", "Send message (Shift+Enter for a new line)"],
    ["/", "Jump to the message box (in Chat)"],
    ["Ctrl+/", "This shortcuts list"],
    ["Esc", "Close menu or dialog"],
    ["Esc Esc", "Stop agent work (when Esc-twice stop is enabled)"],
    ["Ctrl+Shift+Space", "Agent shortcut — focus message box / start voice (rebindable in the Agent card)"]
  ];
  function applyTheme() {
    document.documentElement.setAttribute("data-theme", state.theme);
    var light = state.theme === "light";
    $("theme-toggle").setAttribute("aria-pressed", String(light));
    $("theme-toggle").setAttribute("aria-label",
      light ? "Switch to dark theme" : "Switch to light theme");
    $("settings-theme").textContent =
      light ? "Switch to dark" : "Switch to light";
  }
  function newChat() {
    state.activeId = null;
    renderHistory(); renderMessages();
    closeOverlays();
    showSection("chat", true);
    $("input").focus();
  }

  function init() {
    loadSettings();
    applyTheme();
    $("agent-toggle").checked = state.agentMode;
    $("input").placeholder = t().placeholder;
    $("model-search").placeholder = t().searchModels;
    $("model-manual").placeholder = t().manualModel;
    $("model-refresh").textContent = t().refreshModels;
    $("version-label").textContent = t().version;
    buildRail();
    renderHistory(); renderMessages(); renderModelButton();
    refreshSendState();
    var start = sectionFromHash() || state.section || "chat";
    showSection(start, false);
    loadModels();
    initAgentPanel();

    $("new-chat").addEventListener("click", newChat);
    $("sidebar-toggle").addEventListener("click", function () {
      var open = $("sidebar").classList.toggle("open");
      this.setAttribute("aria-expanded", String(open));
    });
    $("activity-toggle").addEventListener("click", function () {
      var open = $("activity-panel").classList.toggle("open");
      this.setAttribute("aria-expanded", String(open));
    });
    $("activity-clear").addEventListener("click", function () {
      $("activity-list").innerHTML = "";
      $("activity-empty").hidden = false;
      this.disabled = true; this.title = "Nothing to clear yet";
      $("input").focus();
    });
    $("scroll-bottom").addEventListener("click", function () {
      var box = $("messages");
      box.scrollTop = box.scrollHeight;
      updateScrollBtn();
    });
    var scrollRaf = null;
    $("messages").addEventListener("scroll", function () {
      if (scrollRaf) return;
      scrollRaf = requestAnimationFrame(function () {
        scrollRaf = null; updateScrollBtn();
      });
    }, { passive: true });

    /* model picker + keyboard navigation */
    $("model-button").addEventListener("click", function (ev) {
      ev.stopPropagation();
      var menu = $("model-menu");
      menu.hidden = !menu.hidden;
      this.setAttribute("aria-expanded", String(!menu.hidden));
      if (!menu.hidden) { renderModelGroups(); $("model-search").focus(); }
    });
    document.addEventListener("click", function (ev) {
      if (!$("model-menu").hidden && !ev.target.closest(".model-picker")) closeModelMenu();
    });
    $("model-search").addEventListener("input", L.debounce(renderModelGroups, 80));
    $("model-search").addEventListener("keydown", function (ev) {
      var items = Array.prototype.slice.call($("model-groups").querySelectorAll(".model-item"));
      if (!items.length) return;
      var idx = items.findIndex(function (n) { return n.classList.contains("kbd-active"); });
      if (ev.key === "ArrowDown" || ev.key === "ArrowUp" ||
          ev.key === "Home" || ev.key === "End") {
        ev.preventDefault();
        idx = ev.key === "Home" ? 0
          : ev.key === "End" ? items.length - 1
          : ev.key === "ArrowDown" ? Math.min(idx + 1, items.length - 1)
          : Math.max(idx - 1, 0);
        items.forEach(function (n, i) { n.classList.toggle("kbd-active", i === idx); });
        this.setAttribute("aria-activedescendant", items[idx].id);
        items[idx].scrollIntoView({ block: "nearest" });
      } else if (ev.key === "Enter" && idx >= 0) {
        ev.preventDefault();
        items[idx].click();
      }
    });
    $("model-manual").addEventListener("keydown", function (ev) {
      if (ev.key === "Enter" && this.value.trim()) pickModel(this.value.trim());
    });
    $("model-refresh").addEventListener("click", function () {
      var b = this;
      if (!busyButton(b, "Refreshing…")) return;
      loadModels().then(function () {
        b.disabled = false; b.removeAttribute("aria-busy");
        b.textContent = t().refreshModels;
      });
    });
    $("agent-toggle").addEventListener("change", function () {
      state.agentMode = this.checked;
      saveSettings();
      activity("", t().agentMode + ": " + (this.checked ? "on" : "off"), "");
      toast("Agent mode " + (this.checked ? "on — the model may call browser tools." : "off."));
    });
    function toggleTheme() {
      state.theme = state.theme === "dark" ? "light" : "dark";
      saveSettings(); applyTheme();
    }
    $("theme-toggle").addEventListener("click", toggleTheme);
    $("settings-theme").addEventListener("click", toggleTheme);
    $("settings-agent").addEventListener("change", function () {
      state.agentMode = this.checked;
      $("agent-toggle").checked = this.checked;
      saveSettings();
    });

    /* settings + shortcuts dialogs */
    $("settings-open").addEventListener("click", openSettings);
    $("settings-close").addEventListener("click", function () { closeDialog("settings-backdrop"); });
    $("settings-cancel").addEventListener("click", function () { closeDialog("settings-backdrop"); });
    $("settings-save").addEventListener("click", saveSettingsDialog);
    $("settings-backdrop").addEventListener("click", function (ev) {
      if (ev.target === this) closeDialog("settings-backdrop");
    });
    $("settings-backdrop").addEventListener("keydown", function (ev) { trapTab("settings-backdrop", ev); });
    $("set-temperature").addEventListener("input", function () {
      $("temp-value").textContent = Number(this.value).toFixed(1);
    });
    [["key-eye", "set-virtual-key"], ["admin-eye", "set-admin-token"]].forEach(function (pair) {
      $(pair[0]).addEventListener("click", function () {
        var f = $(pair[1]);
        var show = f.type === "password";
        f.type = show ? "text" : "password";
        this.setAttribute("aria-pressed", String(show));
        this.setAttribute("aria-label",
          (show ? "Hide " : "Show ") + (pair[1] === "set-admin-token" ? "admin token" : "virtual key"));
        f.focus();
      });
    });
    var dl = $("shortcut-list");
    SHORTCUTS.forEach(function (pair) {
      var dt = el("dt"); dt.appendChild(el("kbd", null, pair[0]));
      dl.appendChild(dt);
      dl.appendChild(el("dd", null, pair[1]));
    });
    $("shortcuts-open").addEventListener("click", function () {
      openDialog("shortcuts-backdrop", "shortcuts-close");
    });
    $("settings-shortcuts").addEventListener("click", function () {
      var opener = lastFocus; // settings opener, still the return target
      closeDialog("settings-backdrop", true);
      openDialog("shortcuts-backdrop", "shortcuts-close");
      lastFocus = opener;
    });
    $("shortcuts-close").addEventListener("click", function () { closeDialog("shortcuts-backdrop"); });
    $("shortcuts-backdrop").addEventListener("click", function (ev) {
      if (ev.target === this) closeDialog("shortcuts-backdrop");
    });
    $("shortcuts-backdrop").addEventListener("keydown", function (ev) { trapTab("shortcuts-backdrop", ev); });

    /* composer */
    $("attach-btn").addEventListener("click", function () { $("file-input").click(); });
    $("file-input").addEventListener("change", function () { addFiles(this.files); this.value = ""; });
    $("input").addEventListener("paste", function (ev) {
      var files = ev.clipboardData && ev.clipboardData.files;
      if (files && files.length) { ev.preventDefault(); addFiles(files); }
    });
    var dragDepth = 0;
    document.addEventListener("dragenter", function (ev) {
      ev.preventDefault(); dragDepth++;
      if (state.section === "chat") $("drop-overlay").hidden = false;
    });
    document.addEventListener("dragleave", function () {
      dragDepth = Math.max(0, dragDepth - 1);
      if (!dragDepth) $("drop-overlay").hidden = true;
    });
    document.addEventListener("dragover", function (ev) { ev.preventDefault(); });
    document.addEventListener("drop", function (ev) {
      ev.preventDefault();
      dragDepth = 0; $("drop-overlay").hidden = true;
      if (ev.dataTransfer && ev.dataTransfer.files.length) {
        showSection("chat", true);
        addFiles(ev.dataTransfer.files);
      }
    });
    $("input").addEventListener("input", function () { autoGrow(); refreshSendState(); });
    $("input").addEventListener("keydown", function (ev) {
      if (ev.key === "Enter" && !ev.shiftKey) { ev.preventDefault(); send(); }
    });
    $("send-btn").addEventListener("click", send);
    $("stop-btn").addEventListener("click", function () { if (state.abort) state.abort.abort(); });
    $("error-close").addEventListener("click", hideError);
    $("error-retry").addEventListener("click", function () {
      hideError();
      var conv = state.conversations.find(function (c) {
        return c.id === state.lastFailed;
      }) || activeConv();
      if (conv && !state.busy) {
        state.activeId = conv.id;
        renderHistory(); renderMessages();
        runTurn(conv);
      }
    });

    $("skip-link").addEventListener("click", function (ev) {
      ev.preventDefault();
      var panel = $("panel-" + state.section);
      var head = panel && panel.querySelector("h2");
      if (head) { head.tabIndex = -1; head.focus(); }
      else $("panel-title").focus();
    });
    document.addEventListener("click", function (ev) {
      if (window.innerWidth > 1180) return;
      if (ev.target.closest("#sidebar, #activity-panel, " +
          "#sidebar-toggle, #activity-toggle")) return;
      closeOverlays();
    });

    /* global keys + hash routing */
    document.addEventListener("keydown", function (ev) {
      var typing = /^(INPUT|TEXTAREA|SELECT)$/.test(document.activeElement.tagName) ||
                   document.activeElement.isContentEditable;
      if (ev.key === "Escape") {
        closeModelMenu(true);
        if (!$("settings-backdrop").hidden) closeDialog("settings-backdrop");
        if (!$("shortcuts-backdrop").hidden) closeDialog("shortcuts-backdrop");
        closeOverlays();
        if (agent.settings.esc_twice_stop && agent.esc.press()) {
          ev.preventDefault();
          stopAgent("Esc twice");
        }
        return;
      }
      if (L.shortcutMatches(agent.settings.shortcut, ev) &&
          !(document.activeElement &&
            document.activeElement.dataset &&
            document.activeElement.dataset.agentFocus === "shortcut")) {
        ev.preventDefault();
        showSection("chat", true);
        if (agent.settings.input_mode === "voice") startVoice();
        else $("input").focus();
        return;
      }
      if (ev.altKey && /^[1-8]$/.test(ev.key)) {
        ev.preventDefault();
        showSection(L.SECTIONS[Number(ev.key) - 1].id, true);
        return;
      }
      if ((ev.ctrlKey || ev.metaKey) && ev.shiftKey && (ev.key === "N" || ev.key === "n")) {
        ev.preventDefault(); newChat(); return;
      }
      if ((ev.ctrlKey || ev.metaKey) && ev.key === "/") {
        ev.preventDefault();
        openDialog("shortcuts-backdrop", "shortcuts-close");
        return;
      }
      if (ev.key === "/" && !typing && state.section === "chat") {
        ev.preventDefault(); $("input").focus();
      }
    });
    window.addEventListener("hashchange", function () {
      var id = sectionFromHash();
      if (id && id !== state.section) showSection(id, false);
    });
  }

  if (document.readyState === "loading")
    document.addEventListener("DOMContentLoaded", init);
  else init();
})();
