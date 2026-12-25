# Wave 20 — News mobile/PWA push equivalent (lane E)

Scope: `crates/news` only (news crate + its reader web assets), disjoint
from other wave-20 lanes. Transport wiring in the unified binary is the
integrator's step; everything here is callable without it.

## What was missing

Wave 19 shipped a PWA shell (manifest/service worker/offline/icon), an
FCM payload/delivery core that needs Ali's Firebase project, and an APK
packaging plan. It did **not** ship: any push handler in the service
worker, any way to subscribe from the reader, a push channel that works
without Firebase, a mobile API dispatcher, or a manifest/service-worker
link in the reader HTML itself (install/push could silently never
happen). Wave 20 closes those.

## Built

- `src/webpush.rs` — native Web Push, the FCM-equivalent:
  - VAPID (RFC 8292): P-256 keypair via `ring`, ES256 JWT
    (`aud`/`exp`/`sub`), env `NEWS_VAPID_PRIVATE_KEY_PKCS8` (base64url
    PKCS#8) + `NEWS_VAPID_SUBJECT`; absent = honest `DRY_RUN`,
    present-but-invalid = fail closed; private key redacted, never in
    status JSON. `generate_vapid_keys` mints a pair for the operator
    secret store.
  - Message encryption (RFC 8291 + RFC 8188 `aes128gcm`): ephemeral
    ECDH, HKDF key combining, single record. Verified byte-for-byte
    against the RFC 8291 §5 published body; receiver-side decrypt
    helper proves round-trips and rejects tampering.
  - Subscription registry: SSRF-guarded https endpoint validation
    (same guard as feed fetch), on-curve P-256 key validation, auth
    secret size, topics, dedup, caps, JSON persistence with full
    re-validation on load, prune-on-gone.
  - Delivery (RFC 8030) over an injectable transport: TTL/Urgency/
    Topic headers, 201 sent / 404+410 gone-prune / 429+5xx retryable
    (Retry-After) / other 4xx permanent; mock transport records shapes
    only (never the endpoint capability path).
- `src/mobile.rs` — transport-agnostic mobile API dispatcher:
  `GET /v1/mobile/bootstrap|health|home|articles|articles/{id}|
  articles/{id}/related|search|categories|provinces|sources|
  trending|notifications|push/status`,
  `POST /v1/mobile/push/subscribe` (one shape, `channel:"web-push"`
  or `channel:"fcm"`), `DELETE /v1/mobile/push/subscribe/{id}`.
  Strong ETag + `If-None-Match` 304 on cacheable GETs, contract error
  envelope, 404/405(+Allow)/413 handling, percent-decoded query.
  Web-push subscribe is refused 503 `PUSH_NOT_CONFIGURED` when no
  VAPID key is set, rather than stranding subscribers.
- `src/pwa.rs` — service worker v3: `push` renders the encrypted
  payload, `notificationclick` focuses/opens the article deep link
  (forced same-origin under `/reader/`), `pushsubscriptionchange`
  re-subscribes and re-registers. New `/reader/push-client.js` asset:
  `NewsPush.enable/disable/status` (permission → bootstrap VAPID key
  → subscribe → mobile API), distinct unsupported/denied/unconfigured
  states. APK plan updated (below).
- `src/console.rs` — reader pages now carry manifest link,
  theme-color, icon and the push client; Settings gains working
  Enable/Disable notifications controls with live status text.
- `examples/wave20_mobile_push_live.rs` — live proof: probes the
  bundled sources through the production pipeline, serves the mobile
  API over the ingested store, subscribes a generated receiver,
  encrypts + mock-delivers a breaking notification and decrypts it
  receiver-side; also re-probes previously-dead candidate feeds and
  reports them honestly (not bundled unless they pass).

## Dropped by design (Ali rule — not deletion blockers)

Incompatible/meaningless/harmful original parts are dropped entirely
and replaced with a compatible stronger equivalent; they must not
block deleting the original afghanistan-news tool. Machine-readable
copy: `apk_packaging_plan()["droppedByDesign"]` in `src/pwa.rs`.

| Original part | Why dropped | Stronger equivalent |
|---|---|---|
| Native Android APK codebase (separate Kotlin/Java reader) | Second codebase duplicating the reader; incompatible with one-binary/one-reader, would drift | Installable PWA reader + optional TWA wrapper for an APK/AAB shell around the same reader |
| FCM-only push (Firebase project required for any notification) | Harmful dependency: Google/Firebase account + `google-services.json` gate basic alerts; setup constrained for Afghanistan | Native Web Push (VAPID + RFC 8291) to the installed PWA/TWA, no Firebase; FCM kept as optional second channel behind the same subscribe shape |
| Play-Store-only distribution | Play merchant registration unavailable for Afghanistan; store review must not gate reader fixes | Direct PWA install from reader URL, optional direct APK/AAB; Play stays an optional later channel |

## Still unproven / owner steps

- Real push delivery to Ali's phone: needs the reader served on a
  public HTTPS origin, VAPID env vars set from a generated keypair,
  and one install + Enable-notifications tap on the phone. The
  encryption/VAPID/delivery logic is RFC-vector and mock proven; the
  last mile is his device, honestly labelled.
- FCM real send: still needs his Firebase project (optional now).
- Transport wiring: unified binary must route `/reader/*` assets,
  reader HTML and `/v1/mobile/*` to these handlers (integrator lane;
  this lane stayed disjoint inside `crates/news`).
