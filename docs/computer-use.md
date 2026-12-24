# Computer Use (Wave 17+)

Native Rust computer-use in `crates/core/src/computer_use.rs`
(`unified_core::computer_use`). It gives Ali Studio the Skyvern /
OpenAI Computer Use pattern — perceive the screen, plan one action,
execute it through a local driver, observe again, verify, recover —
without copying any third-party code and without new dependencies
(core stays std + serde).

## Licence map (clean-room)

| Source | Licence | What was used |
|---|---|---|
| Skyvern (`skyvern-ai/skyvern`) | AGPL-3.0 (copyleft) | Published idea only: vision/accessibility perception instead of brittle selectors, see-plan-act loop, per-step validation, human intervention. **No code, prompts, or schemas** — AGPL code cannot merge into this MIT OR Apache-2.0 workspace. |
| OpenAI Computer Use | Proprietary model, public driver contract | Contract shape only: model emits `click/type/scroll/drag/keypress/wait/screenshot`, local driver executes and returns a fresh screenshot, pending safety checks need explicit human approval. See https://developers.openai.com/api/docs/guides/tools-computer-use-sdk-drivers |
| Anthropic computer use | Proprietary model; MIT reference samples | Same loop idea; nothing ported. |
| browser-use / Stagehand | MIT | Not used; browser-only Python/TypeScript stacks. |

Ali said "SkyDive GPT/OpenAI"; this lane read that as Skyvern +
OpenAI Computer Use. If he meant a different product, the module
still stands on its own as a generic computer-use core.

## Architecture

```
Goal ──> Planner (model / script / built-in brain) ──> PlanStep
            ^                                            |
            |                                            v
      Observation <── Executor <── Approver <── SafetyPolicy gate
   (screenshot meta     (dry-run /     (human)     (risk classify,
    + a11y tree)         Linux /                   allowlists)
                         Windows stub)
            |
            └──> verify(Expectation) ──> MonitorTimeline (JSONL, redacted)
```

- **Perception** — `Observation { screenshot: ScreenshotMeta, root:
  A11yNode, app, window_title, url, display }`. Raw pixels are never
  stored in the observation or timeline; only a fingerprint for
  change detection. `render_compact()` produces a redacted prompt
  rendering (password values are length-only). `diff()` reports
  screenshot/app/url/focus changes and added/removed nodes.
- **Grounding** — `ground(obs, GroundingQuery)` scores accessibility
  nodes deterministically (exact name, contains, token overlap, role,
  compactness, focus). Close top scores return `Ambiguous` instead of
  guessing; an explicit role is a hard filter. Vision models may also
  emit 0–1000 normalised coordinates (`Display::from_normalized`).
- **Actions** — `Click / Move / Drag / Type / Key / Scroll / Wait /
  Screenshot / LaunchApp`, validated (bounds, caps, known keys,
  no shell metacharacters in `app_id`), with
  `to_model_json`/`from_model_json` mirroring the public driver shape
  (`keypress` chord). Unknown model actions fail closed.
- **Safety gates** — `classify()` raises risk from the target label
  (Delete… = destructive; Pay/Send/Submit/Save… = sensitive),
  password-field typing, submit-Enter, and dangerous chords
  (Alt+F4, Ctrl+Alt+Delete). Screen text can only raise risk, never
  grant permission. `SafetyPolicy` modes: `ObserveOnly`,
  `ApproveEach` (default), `AutoSafe`. Destructive actions **always**
  need human approval — `confirm_destructive: false` is ignored by
  design. App and URL-host allowlists fail closed (unknown app +
  allowlist = deny). `launch_app` is off by default.
- **Loop + recovery** — `ComputerUseAgent::run(goal, planner,
  executor, approver)`. Idempotent actions (move/scroll/wait/
  screenshot) retry on executor error; mutating actions never
  auto-retry (they may have landed) — the loop re-observes and
  replans. Verify failures replan from the fresh observation;
  repeated identical action+UI-state is detected as `Stuck`; a
  planner `Done` is accepted only if the goal's success
  `Expectation` verifies. Step limit, consecutive-failure limit,
  and human denial all stop the run with a named status.
- **Monitor** — `MonitorTimeline` records run/observe/plan/gate/
  approval/act/verify/recovery events as JSONL. Typed text is
  length-only everywhere in the timeline (`redacted_summary`).

## Executors

| Executor | State |
|---|---|
| `DryRunExecutor` | **Proven** by unit tests. Virtual desktop: click focuses, type fills (sensitive/password masked), Tab moves focus, launch sets app. Touches no real input. |
| `LinuxExecutor` | Command plans proven by tests (`xdotool`/`scrot` on X11, `ydotool`/`grim` on Wayland; typed text via stdin, never argv; unknown Wayland keys/scroll fail closed). Live execution requires explicit `allow_live = true`, a real session, and the tool on PATH. **Unproven on a real desktop** — this environment has no `DISPLAY`/`WAYLAND_DISPLAY`. Accessibility tree (AT-SPI) and focused-app detection are not implemented; `observe()` returns screenshot metadata only, `root`/`app` stay `None`. |
| `WindowsExecutor` | cfg-gated stub. `windows_action_plan()` describes the intended `SetCursorPos`/`SendInput`/`UIAutomation` steps as pure data; no Win32 call is linked yet (no `windows` crate in core). Fails closed with an honest reason on every platform. |

`platform_capabilities()` reports this split at runtime and never
claims live input is proven.

## Integration sketch

```rust
use unified_core::computer_use::*;

let agent = ComputerUseAgent::new(SafetyPolicy::default()); // ApproveEach
let goal = Goal::new("fill the name field")
    .with_success(Expectation::TextPresent { text: "Ali".into() });
let mut planner = ScriptedPlanner::new(vec![/* or a model planner */]);
let mut executor = DryRunExecutor::new(observation); // or LinuxExecutor
let report = agent.run(&goal, &mut planner, &mut executor, &mut DenyAllApprover);
println!("{:?}\n{}", report.status, report.timeline.to_jsonl());
```

A model planner implements `Planner::next(goal, observation, history)`
and returns `PlanStep::Act` with an `Expectation`; it only proposes —
policy and the human approver decide.

## Proven / unproven

Proven (15 targeted unit tests, `cargo test -p unified-core`):
geometry/normalised coordinates, PNG/JPEG header sniffing, grounding
found/ambiguous/not-found, action validation + model-JSON round-trip,
risk classification, policy gates (destructive-always-confirm,
allowlists, observe-only), dry-run desktop behaviour + password
masking, full agent loop with approval, human denial executing
nothing, false-`Done` rejection, idempotent-only retry, stuck
detection, Linux session detection + command plans (stdin typing,
redacted `Debug`), fail-closed Linux/Windows executors, observation
diff/prune, serde round-trips.

Unproven / not yet built:

- Live X11/Wayland input and screenshot on a real desktop (no
  desktop in this environment; tools not installed here).
- Windows `SendInput` + UIAutomation backend (plan descriptors only).
- AT-SPI (Linux) accessibility collector and focused-app detection.
- A real vision-model planner wired to this loop (trait is ready;
  `ScriptedPlanner` proves the loop shape).
- Multi-monitor, fractional scaling beyond `scale_milli`, and
  Wayland scroll/keycode coverage beyond the mapped subset.

## CLI / MCP surface (wave 17 wiring)

- CLI: `unified computer-use probe [--json]` — read-only
  `platform_capabilities()` report; performs no live input.
- MCP: `computer_use_probe` (no arguments), listed in every
  profile, strict arguments.
- Running a goal still goes through `ComputerUseAgent::run` with a
  planner, executor and human approver.
