# Contributing to unified

Thank you for helping with **unified v0.1**. This project is still in
preparation and has not been published yet, so please read the rules
below before opening a change — several of them are enforced by tests
and gates, not just by convention.

## Ground rules

1. **English only in shipped surfaces.** The product, its UI, installer,
   and shipped documentation are English-only. External content the tool
   processes at runtime (for example news articles) is data, not shipped
   text. Run the gate before submitting:

   ```sh
   python3 scripts/english-gate.py --source
   ```

2. **Two-number versions only.** The user-visible version is exactly
   **v0.1** — in the program, docs, installer, and changelog. Never use a
   three-number form on any user-visible surface.

3. **Honest proven/unproven labelling.** A green test run is not
   "complete". State plainly what was actually run live, what is covered
   only by tests or fixtures, and what remains unproven. Never present
   an external engine (FFmpeg, Blender, a website, a provider) as native
   Rust, and never inflate counts: skills, checks, capabilities, and
   test totals must be measured from the code.

4. **Fail closed.** Unmapped website selectors are never guessed,
   login-gated sites stay closed until manually mapped, and unknown
   models or total provider failure return an honest error — never a
   fake answer.

5. **One browser.** Website-model work uses only the one already-open
   browser, one tab per site, with the profile/session preserved. Never
   launch a second browser, bypass a captcha or security verification,
   sign in for a user, or resend a request a site has refused.

6. **Lawful Telegram only.** Bot API only, in chats where the bot is an
   administrator. No spam, forced member adding, mass/fake reporting,
   artificial views/reactions, or private scraping. A ban is always
   Telegram's decision.

7. **No secrets, ever.** Tokens, cookies, and API keys never go in code,
   config files, issues, logs, test fixtures, or `bugs.jsonl`. Keys are
   read from environment variables named in config. Use synthetic
   canaries in tests.

8. **Complete uninstall.** Anything the tool creates — files, logs,
   settings, cache, memory, certificates, shortcuts, registry entries —
   must be removed by uninstall. If your change creates state, extend
   uninstall and its tests in the same change.

## Development workflow

```sh
cargo build --release -p unified
cargo test --workspace
python3 scripts/english-gate.py --source
./target/release/unified doctor
```

- Keep changes scoped to one section/crate where possible, and say in
  the pull request which crates and docs you touched.
- Add or update tests with every behaviour change. New scanner checks
  need labelled positive and negative fixtures; new skills need a
  canonical example input executed by the suite; new monitor behaviour
  needs an adversarial case.
- Record failures through the shared bug monitor (`bugs.jsonl`) with
  operation codes only — no prompt text, no secrets.
- Update the README's proven/unproven tables and `CHANGELOG.md` in the
  same change whenever a claim, count, or proof level changes.

## Pull requests

- One logical change per pull request, with a clear title.
- Describe: what changed, how it was tested, what was proven live, and
  what remains unproven.
- CI must be green on the exact head commit before merge.
- Do not publish, rename, tag, or release anything without the owner's
  explicit approval for that step.

## Reporting bugs

Open an issue with:

- the exact version shown by the program (**v0.1**),
- your operating system and how you installed it,
- steps to reproduce, expected vs actual behaviour,
- the relevant `bugs.jsonl` lines (check first that they contain no
  secrets — the monitor redacts, but verify before posting).

For security problems, do **not** open a public issue — follow
[SECURITY.md](SECURITY.md) instead.
