# tests-live/wave10-webchat — web chat live-proof harness

Proves the `webchat/` UI without the binary (coordinator wires serving):

```sh
cd tests-live/wave10-webchat && ./run.sh
```

What it checks, in order:

1. `node --check` on `webchat/logic.js` and `webchat/app.js`.
2. Self-containment audit: no external URLs/CDN/`@import` in the assets.
3. English-only audit: zero Arabic-script characters in `webchat/`
   (product UI rule; external content such as news is data, not UI).
4. Mock gateway (`mock_gateway.py`, stdlib only) serving the real assets
   under `/chat/` plus OpenAI-shaped `GET /v1/models` (gateway + website
   rows, one embedding-only row) and SSE `POST /v1/chat/completions`
   (reasoning, content, usage, `[DONE]`; agent mode emits a fragmented
   `calculate` tool call, then a final answer after the tool result;
   `Bearer wrong-key` gets 401). Curl checks every asset and endpoint.
5. `test_logic.js` (node, no deps): unit tests for model grouping, SSE
   parsing (split chunks/CRLF/comments), stream accumulation (fragmented
   tool calls), request building (attachments as base64), the safe
   calculator, markdown escaping — then a live client run against the mock
   using the exact `logic.js` code the page uses, including the full
   agent loop (tool call → browser tool → final answer) and the 401 path.
6. Headless Chrome **only if already installed** (nothing is installed):
   screenshot to `webchat-screenshot.png`, DOM assertions (English UI,
   model fetched from `/v1/models` rendered, `dir="ltr"`).

Exit code 1 on any failure. Port override: `WEBCHAT_PORT=19000 ./run.sh`.

Not proven here: serving from the real binary, real provider/website
models, real gateway tool-call passthrough, CORS for cross-origin base URL.
