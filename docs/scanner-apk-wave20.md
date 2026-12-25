# Scanner APK analyser + live multi-protocol — wave 20 (lane F)

Local only, v0.1, no push. English only. Output is **JSON only**
(schema `unified-scanner-apk/1` for APK reports;
`unified-scanner-wave20-live/1` for the live proof envelope).
No CSV/text output was added.

## What was built

`crates/scanner/src/apk.rs` — the mr-scanner `core/apkanalyzer`
equivalent (`ApkStaticAnalyzer` + `AxmlParser` + `DexHeaderReader` +
`SignatureInspector`, inventory item B4, previously the largest
non-excluded missing scanner feature), as one pure-Rust std-only
module. No new dependency: ZIP, DEFLATE, AXML, DEX, DER and the APK
signing block are parsed by hand, reusing the crate's existing
SHA-256 and X.509 parser.

| Original capability | Wave-20 implementation | Status |
|---|---|---|
| Package / version / SDK | binary AXML + text-manifest fallback: package, versionCode/Name, compile/min/target/max SDK | ✅ |
| Permissions | all `uses-permission*` + maxSdk, dangerous-group classification (location/sms/mic/camera/contacts/phone/storage/…) | ✅ better |
| Components + exported-without-permission | activity/alias/service/receiver/provider, explicit exported + Android default rules (intent-filter, provider targetSdk≤16), permission/read/write guards, authorities, intent actions/categories/data schemes+hosts | ✅ better |
| debuggable / allowBackup / cleartext / network-security-config | manifest flags + default-aware findings (allowBackup default true, cleartext default by targetSdk, missing NSC) | ✅ |
| DEX counts | every `classes*.dex`: version, string/type/proto/field/method/class-def counts, checksum, SHA-1 signature, header validation; DEX string table scanned | ✅ |
| v1/v2/v3 signature + cert subject/self-signed/expired/SHA-256 | v1 META-INF PKCS#7 certs, signing-block v2/v3/v3.1 signer certs + v3 SDK range, per-cert SHA-256 fingerprint, subject/issuer, serial, validity vs injectable clock, self-signed, Android-Debug, weak-RSA findings | ✅ (structure; see limits) |
| ABIs | `lib/<abi>/*.so` inventory + ELF class/machine per library | ✅ |
| Strings of interest | DEX strings + small assets/res-raw: private-key material, possible secrets (**value redacted**), Runtime.exec, custom TrustManager/HostnameVerifier, WebView JS bridge, weak crypto, dynamic code loading, root indicators, cleartext endpoints; URLs with query/fragment stripped | ✅ safer |
| Findings | severity-ranked deterministic list (critical→info): debuggable, unsigned, debug cert, v1-only (Janus), exported components, Android-12 exported-unspecified, dangerous/install/overlay/accessibility permissions, low minSdk, key-material entries, unsafe/duplicate/encrypted ZIP entries, invalid DEX | ✅ better |

Hardening beyond the original: file/entry/decompressed-size caps
(zip-bomb guard), CRC-32 verification per decompressed entry,
ZIP64 sizes/offsets, duplicate-name and path-traversal reporting,
encrypted/unsupported-method entries labelled not skipped silently,
truncation/mutation fuzz-style tests (no panics), secret values
never emitted.

## Dropped by design (Ali's rule — not deletion blockers)

Per Ali's standing rule, original parts that are incompatible,
meaningless, or harmful in the unified desktop tool are dropped
entirely and replaced by a compatible stronger equivalent where one
exists. These are **dropped-by-design, not gaps and not blockers**
for deleting the original mr-scanner:

- **Cellular / zero-rating stack** (SIM binding, operator detection,
  zero-rate packs, `knownapps`/`zerorated` plugins): Android/SIM-only
  and zero-rating exploitation — dropped; the desktop scanner's
  lawful equivalent is the multi-protocol suite on named hosts.
- **Bypass/injection plugins** (TLS/record fragmentation, SNI
  spoofing/fronting, DoH bypass use, payload/header injection):
  harmful DPI-bypass behaviour — dropped; reachability is reported
  honestly (fail-closed, never faked) instead.
- **Android APK tab / native Android app surface**: the equivalent
  is this desktop analyser + JSON report (CLI/MCP/web wiring is a
  coordinator step outside the scanner crate); rebuilding a phone
  app is not required for parity of the analysis capability.
- **Unbounded CIDR streaming / concurrency to 4096**: incompatible
  with the unified safety model — replaced by capped, rate-limited,
  policy-gated scanning (stronger, deliberate).
- **Committed `debug.keystore` and historical `dist/` APKs**:
  secret-adjacent / historical artifacts — never migrated; signing
  material belongs in secure storage, not the repo.

## Honest limits

- Certificate and APK **signatures are not cryptographically
  verified** (`signature_verified: false`): structure, identity and
  validity windows are parsed; there is no crypto stack in this
  crate. Same honesty rule as the TLS inspector.
- `resources.arsc` is inventoried, not resolved: resource-reference
  label/NSC values appear as `@0x7f…` ids.
- DEX analysis is header + string table (no bytecode disassembly /
  call-graph); string indicators are heuristics, labelled as such.
- v4 (`.idsig` sidecar) is out of scope: it does not live inside
  the APK file.
- Split/config APKs without DEX are reported (`no-dex` finding),
  not rejected.

## Live proof

`crates/scanner/examples/wave20_live.rs` (JSON only, exit non-zero
unless APK + localhost pass):

1. APK: path argument, or a synthetic in-memory APK when none.
2. Localhost multi-protocol: HTTP + SSH + SMTP TCP banners, UDP
   echo, fake DNS resolver (A record + wildcard check), loopback-only
   policy.
3. Public: one gentle `example.com` check (named host, T2 polite
   timing, TCP 80/443, UDP 53, HTTP + DNS; no templates, no
   subdomain enumeration). Sandbox-blocked public traffic is
   labelled `environment_blocked`, never claimed as a pass; rerun
   on Ali's machine/network for the real public proof.
   `--no-public` skips it.

## Proof (2026-12-24, this environment)

- `cargo test -j2 --offline -p unified-scanner --lib`:
  **131 passed, 0 failed, 1 ignored** (126 before + 5 new `apk::`
  tests: full synthetic APK with binary AXML + DEX + v1 PKCS#7 +
  v2/v3 signing block + deflated entry, UTF-8 pool + text manifest,
  adversarial truncation/mutation, inflate vectors,
  duplicate/unsafe/encrypted/CRC cases). The 1 ignored test is the
  pre-existing live-network watch proof.
- Live example exit 0, JSON `all_ok: true`, `apk_ok: true`,
  `localhost_ok: true`: HTTP 200 + title, SSH/SMTP/HTTP services
  identified, UDP echo `open`, fake-resolver DNS A=127.0.0.1,
  wildcard=false.
- Public `example.com`: `public_status: environment_blocked`
  (sandbox proxy address 198.18.11.247, TCP 80/443 answered by the
  proxy, HTTP probe no status) — **not** a real public proof;
  rerun on Ali's machine/network.
- Real-file path proof: a DEFLATE-compressed APK written by an
  external zip writer and analysed via `analyze_apk_path`:
  `is_apk: true`, package/DEX version correct, no warnings.
