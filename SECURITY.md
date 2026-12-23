# Security policy — unified v0.1

## Supported versions

| Version | Supported |
|---|---|
| **v0.1** (in preparation, not yet published) | ✅ Security fixes land here |

Only **v0.1** exists. Version numbers in this project are always exactly
two numbers. There are no older supported releases.

## Reporting a vulnerability

Please report vulnerabilities **privately** — do not open a public issue
for a security problem.

- Preferred: use GitHub's private vulnerability reporting
  (**Security → Report a vulnerability**) on this repository once it is
  published.
- Include: the affected section/crate, steps to reproduce, impact, and
  any proof of concept. Redact all real tokens, cookies, and API keys;
  use synthetic values.
- Please allow time for a fix before public disclosure. You will get an
  acknowledgement, an honest assessment of severity, and credit in the
  changelog if you want it.

## Security model (what the tool promises)

- **Localhost by default.** The gateway binds localhost only. Admin and
  console routes require a per-install admin token stored in an
  owner-only file; rotation invalidates the old token immediately.
- **Secrets stay out of files.** Provider API keys, the Telegram bot
  token, and webhook secrets are read from environment variables /
  secure config only. They are never written to config files, logs, the
  bug monitor (`bugs.jsonl`), journals, or the UI, and monitor redaction
  is covered by adversarial tests.
- **No verification bypass.** The tool never solves captchas, bypasses
  sign-in or security verification, creates fake accounts, or resends a
  request a site has refused. Login-gated or unmapped sites fail closed.
- **One browser.** Website models use only the one already-open browser,
  one tab per site, preserving the user's own session. Disconnecting
  never closes tabs, profiles, or sessions.
- **Lawful Telegram only.** Bot API only, in the owner's own chats where
  the bot is an administrator. No spam, forced adding, mass/fake
  reporting, artificial engagement, or private scraping. Reporting is
  evidence-based and human-reviewed; a ban is Telegram's decision.
- **SSRF and input guards.** Feed/news fetching refuses private,
  reserved, and intranet targets; scanner and gateway inputs are
  validated and fail with honest errors rather than fake success.
- **Complete uninstall.** Uninstall removes everything the tool created,
  including settings, logs, memory, certificates, and registry entries.

## Known limitations (stated honestly)

- **v0.1 is not yet published**, and the Windows setup is **unsigned**
  (SmartScreen may warn) and not yet proven on real Windows.
- Real Chrome attach, real Telegram, and login-gated website chat are
  **unproven**; those paths fail closed until proven.
- The agent brain is a native router/planner trained on synthetic data,
  not a language model; its safety routing is partly deterministic rules
  and is labelled as such.
- A third-party site's own refusal (for example HTTP 418) cannot be
  eliminated by this tool; it is detected, reported, and failed fast.

## Safe use

- Keep provider keys and bot tokens in environment variables, never in
  shared config or screenshots.
- Before sending a `bugs.jsonl` file for diagnosis, skim it once to
  confirm no secret slipped in.
- Only scan systems you own or are authorised to test, and only manage
  Telegram chats where your bot is an administrator with the owner's
  consent.
