// Popup: one-time pairing code entry (English only), stored in
// chrome.storage.local; the code is sent only to 127.0.0.1:17321 as
// X-Companion-Token and is never displayed back (not even masked in DOM).
const TEXT = {
  title: "Unified Companion (one browser)",
  about:
    "Reports this already-open browser's site tabs to the local tool and finds/opens each site's one tab in this same browser. It never clicks, types, signs in, or bypasses verification. Without a pairing code it sends nothing.",
  codeLabel: "Pairing code (shown once by the local tool)",
  save: "Save code & pair",
  clear: "Remove code from extension",
  poll: "Report now",
  saved: "Code saved; checking the connection...",
  cleared: "Code removed; the extension will send nothing.",
  empty: "Enter the pairing code first.",
  sent: "Report requested.",
  states: {
    unpaired: "Status: not paired - get the code from the local tool and enter it here.",
    ok: "Status: paired and connected.",
    rejected:
      "Status: code rejected - wrong/revoked code; run `pair rotate` in the local tool and enter the new code.",
    unreachable:
      "Status: local tool unreachable - start it first (companion-endpoint serve).",
  },
};

const tokenInput = document.getElementById("token");
const status = document.getElementById("status");

function render() {
  document.getElementById("title").textContent = TEXT.title;
  document.getElementById("about").textContent = TEXT.about;
  document.getElementById("code-label").textContent = TEXT.codeLabel;
  document.getElementById("save").textContent = TEXT.save;
  document.getElementById("clear").textContent = TEXT.clear;
  document.getElementById("poll").textContent = TEXT.poll;
}

// Honest controls (wave 18): actions that cannot do anything yet are
// disabled with the reason in their title, never dead buttons.
function syncButtons(hasToken) {
  const save = document.getElementById("save");
  save.disabled = !tokenInput.value.trim();
  save.title = save.disabled ? "Enter the pairing code first" : "";
  for (const id of ["poll", "clear"]) {
    const b = document.getElementById(id);
    b.disabled = !hasToken;
    b.title = hasToken ? "" : "Pair first — enter the code above";
  }
}

async function renderState() {
  const { companionToken, companionAuthState } =
    await chrome.storage.local.get(["companionToken", "companionAuthState"]);
  const state = companionToken ? companionAuthState || "unreachable" : "unpaired";
  status.textContent = TEXT.states[state] || TEXT.states.unpaired;
  syncButtons(!!companionToken);
}

render();
renderState();
tokenInput.addEventListener("input", () => {
  const save = document.getElementById("save");
  save.disabled = !tokenInput.value.trim();
  save.title = save.disabled ? "Enter the pairing code first" : "";
});
tokenInput.addEventListener("keydown", (e) => {
  if (e.key === "Enter" && tokenInput.value.trim())
    document.getElementById("save").click();
});

document.getElementById("save").addEventListener("click", async () => {
  const code = tokenInput.value.trim();
  if (!code) {
    status.textContent = TEXT.empty;
    return;
  }
  await chrome.storage.local.set({ companionToken: code });
  tokenInput.value = "";
  syncButtons(true);
  status.textContent = TEXT.saved;
  chrome.runtime.sendMessage({ type: "poll-now" });
  setTimeout(renderState, 800);
});

document.getElementById("clear").addEventListener("click", async () => {
  await chrome.storage.local.remove(["companionToken", "companionAuthState"]);
  tokenInput.value = "";
  syncButtons(false);
  status.textContent = TEXT.cleared;
});

document.getElementById("poll").addEventListener("click", () => {
  chrome.runtime.sendMessage({ type: "poll-now" });
  status.textContent = TEXT.sent;
  setTimeout(renderState, 800);
});
