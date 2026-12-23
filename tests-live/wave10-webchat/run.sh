#!/usr/bin/env bash
# Wave 10 webchat harness: syntax + logic tests, live mock-gateway run,
# asset self-containment + English-only audit, headless Chrome render.
# No installs; uses node, python3, curl, and Chrome only if already present.
set -u
cd "$(dirname "$0")"
ROOT="$(cd ../.. && pwd)"
WEBCHAT="$ROOT/webchat"
PORT="${WEBCHAT_PORT:-18787}"
BASE="http://127.0.0.1:$PORT"
FAIL=0
say() { printf '%s\n' "$*"; }
bad() { say "FAIL $*"; FAIL=1; }

say "== syntax =="
node --check "$WEBCHAT/logic.js" && node --check "$WEBCHAT/app.js" \
  && say "PASS node --check logic.js app.js" || bad "node --check"

say "== self-contained + English-only audit =="
if grep -rE 'https?://|//cdn|@import|url\(' "$WEBCHAT" \
     | grep -v '127.0.0.1' | grep -v 'www.w3.org/2000/svg'; then
  bad "external reference found in webchat assets"
else
  say "PASS no external URLs/CDN in webchat assets"
fi
python3 - "$WEBCHAT" <<'PY' && say "PASS no Arabic-script characters in webchat assets" || bad "Arabic-script characters present"
import pathlib, sys
bad = []
for p in pathlib.Path(sys.argv[1]).rglob("*"):
    if p.is_file():
        for i, line in enumerate(p.read_text(errors="ignore").splitlines(), 1):
            for ch in line:
                o = ord(ch)
                if (0x0600 <= o <= 0x06FF or 0x0750 <= o <= 0x077F or
                        0x08A0 <= o <= 0x08FF or 0xFB50 <= o <= 0xFDFF or
                        0xFE70 <= o <= 0xFEFF):
                    bad.append(f"{p}:{i} U+{o:04X}")
print("\n".join(bad) if bad else "clean")
sys.exit(1 if bad else 0)
PY

say "== mock gateway =="
python3 mock_gateway.py "$PORT" > /tmp/webchat-mock.log 2>&1 &
MOCK_PID=$!
trap 'kill $MOCK_PID 2>/dev/null' EXIT
for _ in $(seq 1 50); do
  curl -sf "$BASE/healthz" >/dev/null && break
  sleep 0.1
done
curl -sf "$BASE/healthz" >/dev/null || { bad "mock gateway did not start"; exit 1; }

for asset in "" "index.html" "style.css" "logic.js" "app.js"; do
  code=$(curl -s -o /dev/null -w '%{http_code}' "$BASE/chat/$asset")
  [ "$code" = "200" ] && say "PASS GET /chat/$asset -> 200" || bad "GET /chat/$asset -> $code"
done
curl -sf "$BASE/chat/" | grep -q 'id="messages"' \
  && say "PASS page shell contains chat UI" || bad "page shell missing chat UI"
curl -sf "$BASE/v1/models" | grep -q 'duckai/gpt-4o-mini' \
  && say "PASS /v1/models serves website rows" || bad "/v1/models"
curl -sf -X POST "$BASE/v1/chat/completions" -H 'Content-Type: application/json' \
  -d '{"model":"openai/gpt-4o-mini","messages":[{"role":"user","content":"hi"}],"stream":true}' \
  | grep -q 'data: \[DONE\]' \
  && say "PASS SSE stream ends with [DONE]" || bad "SSE stream"

say "== logic + live client tests (node) =="
WEBCHAT_MOCK_URL="$BASE" node test_logic.js || FAIL=1

say "== headless Chrome render (if present) =="
CHROME="$(command -v google-chrome || command -v chromium || command -v chromium-browser || true)"
if [ -n "$CHROME" ]; then
  OUT="$(mktemp -d)"
  "$CHROME" --headless=new --no-sandbox --disable-gpu \
    --virtual-time-budget=6000 --window-size=1400,900 \
    --screenshot="$OUT/webchat.png" "$BASE/chat/" >/dev/null 2>&1
  if [ -s "$OUT/webchat.png" ]; then
    cp "$OUT/webchat.png" ./webchat-screenshot.png
    say "PASS screenshot saved: tests-live/wave10-webchat/webchat-screenshot.png"
  else
    bad "headless screenshot produced no file"
  fi
  DOM="$("$CHROME" --headless=new --no-sandbox --disable-gpu \
    --virtual-time-budget=6000 --dump-dom "$BASE/chat/" 2>/dev/null)"
  echo "$DOM" | grep -q 'Unified Chat' \
    && say "PASS DOM renders English UI" || bad "DOM missing UI text"
  echo "$DOM" | grep -q 'gpt-4o-mini' \
    && say "PASS DOM shows model fetched from /v1/models" \
    || bad "DOM does not show fetched model"
  echo "$DOM" | grep -q 'dir="ltr"' \
    && say "PASS DOM is LTR" || bad "DOM not LTR"
  rm -rf "$OUT"
else
  say "SKIP no headless Chrome found (not installing anything)"
fi

[ "$FAIL" = "0" ] && say "ALL WEBCHAT CHECKS PASSED" || say "WEBCHAT CHECKS FAILED"
exit "$FAIL"
