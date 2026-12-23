# Gateway wave 15 — streaming hedging

Hedged execution now covers the streaming chat path
(`Gateway::handle_streaming` with `stream: true`), not only the
buffered path (wave 14). It stays **opt-in and off by default**:
`Gateway::with_hedge_policy`, `UNIFIED_GATEWAY_HEDGE=1` (optional
`UNIFIED_GATEWAY_HEDGE_DELAY_MS` / `UNIFIED_GATEWAY_HEDGE_MAX_ATTEMPTS`),
or a `"hedging": {...}` config-file section. Disabled, ineligible,
and single-candidate requests keep the exact sequential semantics.

## Commit-point racing

Bytes committed to the client cannot be un-sent, so streaming
attempts race only to the **commit point**:

1. Each attempt runs on its own thread against private head/frame
   sinks. Nothing reaches the client yet.
2. The first commit-ready attempt (upstream head parsed and first
   body bytes peeked, or a complete buffered/JSON/echo reply
   rendered) wins exactly once. The coordinator writes its head to
   the real client (with `x-hedge-attempts`, plus `x-hedged: true`
   when attempts overlapped), then forwards its frames one by one,
   acking each frame to the attempt only after the real client
   write succeeds — monitor frame counts describe the real client,
   never a private buffer.
3. Losers are cancelled by **socket shutdown** in every phase
   (connect, TLS handshake, head read, peek, body streaming) via
   the wave-14 `tls::RequestCancel` token, now threaded through
   `streaming::open_upstream_stream_cancellable` /
   `tls::open_https_stream_cancellable` and linked to the pump's
   `CancelToken`. A loser reaching the commit gate is answered
   `LOST`: it writes no client bytes, opens no stream monitor
   lifecycle, and records no usage, health, or credential outcome.
   Its `hedge_loser_discarded` monitor event still names the
   outcome and whether its request was fully sent upstream (a sent
   loser may still be processed/billed by its provider).
4. After commit there is **no failover and no second stream**. A
   mid-stream upstream failure ends the winner's stream with its
   terminal error event; a client disconnect cancels the winner's
   upstream socket. Partial usage is recorded exactly once with
   the true terminal (`completed` / `client_disconnected` /
   `upstream_error`).

Pre-commit behaviour matches the buffered coordinator: a fast
failure fails over immediately, the hedge delay starts the next
candidate while earlier attempts still run (at most `max_attempts`
concurrent, sequential failover beyond that bounded by the
failover attempt budget), a return-immediately error (malformed
request / guardrail block) cancels concurrent attempts and
returns at once, one credential per provider (no rotation inside
a hedge), and error precedence is last attempted error, then
quota, then circuit-open, then rate-limited. Key-quota
reservation, attempt budget, and the single ledger record are the
shared `route_with_ledger` wrapper, so accounting cannot drift
between paths.

## Exactly-once guard

Requests carrying tool definitions or a forced tool choice are
never hedged (buffered or streaming): a duplicated upstream call
could elicit two tool-call replies for one client turn. They stay
sequential, with a `hedge_skipped` monitor event naming the
reason. Plain text / tool-result history without tool definitions
stays eligible.

## Monitor events

Same `hedge_*` vocabulary as wave 14, with `streaming=true` on
streaming events, plus `hedge_committed` at the commit point
(provider, winner attempt, attempts, hedged, elapsed). `hedge_won`
fires after loser drain with `terminal=...` and
`frames_forwarded=...`, so a stream that commits and then fails
mid-stream is never reported as a clean win. Exactly one stream
lifecycle (`stream-open` … `stream-end`) is opened per served
stream: the winner's, at commit.

## Root bugs fixed on the way

- The streaming transport had **no external cancellation before
  the response head**: `open_upstream_stream` created its cancel
  token internally, so a slow primary blocked in connect /
  handshake / head-read could not be aborted at all — the exact
  phase streaming hedging must cancel. The cancellable forms now
  poll cancellation during connect, check before the request
  write (a cancelled attempt is never submitted, and the safe
  HTTP/1.1 retry after an h2 failure is suppressed), shut the
  socket down on cancel, and track `request_fully_sent`.
- A hedge loser that had already rendered a buffered reply would
  have opened a stream monitor lifecycle for a stream the client
  never saw. Buffered-stream guard creation now waits for the
  head verdict on hedged attempts.

## Proof

`crates/gateway/tests/wave15_streaming_hedging.rs` — live fault
injection against scripted local mock upstreams: slow primary /
fast secondary SSE (loser disconnect observed at its socket,
exactly one `[DONE]`, winner-only usage/health, monitor events
asserted against reality), pre-commit failure failover,
mid-stream failure after commit (partial stream + one terminal
error, no secondary frames), return-immediately 400 cancelling a
concurrent attempt, tool stream never hedged, disabled-by-default
waits for the slow primary, client disconnect cancelling the
winner, JSON-answer winner, both-fail pre-commit, and the
streaming transport cancel token directly. The wave-14
"streaming never hedged" test now asserts the commit-point race.

## Honest caps

- DNS resolution is not interruptible; a loser stuck resolving
  drains only when resolution returns (same as buffered hedging).
- Winner latency includes loser drain before the response
  completes (accounting/monitor complete when the stream is),
  prompt in connect/handshake/read phases via socket shutdown.
- A sent loser may still be processed/billed upstream; the
  monitor says whether it was fully sent.
- HTTPS/h2 loser cancellation is wired through the same token
  (socket shutdown aborts handshake/head/body) but live-proven
  here only over plain HTTP mocks; no real provider was called.
