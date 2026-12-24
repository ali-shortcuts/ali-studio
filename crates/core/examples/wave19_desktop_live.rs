//! Wave19 virtual desktop live scenario.
//!
//! Demonstrates Operator/CUA depth + Skydive-style live assistance
//! against the in-memory VirtualDesktop fixture only. No real desktop
//! is touched: the local probe is read-only (env/PATH presence, spawns
//! nothing, injects no input), all time is a virtual clock, and frame
//! / audio payloads are dropped under the default privacy policy.
//!
//! Run: cargo run -p unified-core --example wave19_desktop_live

use unified_core::computer_use::*;

fn center(vd: &VirtualDesktop, id: &str) -> Point {
    vd.observation
        .nodes()
        .into_iter()
        .find(|n| n.id == id)
        .and_then(|n| n.bounds)
        .unwrap()
        .center()
}

fn check(label: &str, ok: bool) {
    println!("{} {label}", if ok { "PASS" } else { "FAIL" });
    assert!(ok, "{label}");
}

fn main() {
    let mut timeline = MonitorTimeline::default();
    let policy = SafetyPolicy { mode: RunMode::AutoSafe, ..Default::default() };
    let permissions = PermissionSet::all_granted();
    let privacy = PrivacyPolicy::default();
    let custom = CustomInstructions {
        rules: vec!["never share externally".into()],
        forbidden_keywords: vec!["share".into()],
        always_confirm_keywords: vec!["send".into()],
    };

    println!("== read-only local desktop probe (no input injected) ==");
    let probe = probe_local_desktop_readonly();
    println!("session={:?} tools={:?} input_injection_attempted={}",
        probe.session, probe.tools_present, probe.input_injection_attempted);
    println!("{}", probe.note);
    check("probe is read-only", !probe.input_injection_attempted);

    println!("\n== permissions are separate ==");
    let mut perms = permissions;
    perms.microphone = PermissionState::Denied;
    check("screen granted while mic denied",
        perms.require_screen().is_ok() && perms.require_microphone().is_err());

    println!("\n== incremental voice/text instruction + mid-task redirect ==");
    let mut instructions = InstructionStream::new();
    let ready = instructions.push_voice_chunk(
        "Click the title field. Then type the", b"audio".to_vec(), &privacy, false);
    check("first step ready before full request", ready.len() == 1);
    check("audio payload not retained", instructions.audio_payloads_retained == 0);
    let _ = instructions.push_text_chunk(" report. Then save it.");
    let cancelled = instructions.redirect("Actually open report.txt instead.");
    check("redirect cancels queued steps", cancelled >= 1 && instructions.redirects == 1);
    timeline.push("redirect", format!("cancelled={cancelled} goal={}", instructions.goal));

    let mut vd = VirtualDesktop::fixture();
    let perception = vd.perceive().unwrap();
    println!("\nperception source={:?} screenshot={} tree={} display={}x{} scale={}",
        perception.source, perception.has_screenshot, perception.has_tree,
        vd.observation.display.width, vd.observation.display.height,
        vd.observation.display.scale_milli);

    println!("\n== display scaling / coordinate transform ==");
    let vt = ViewportTransform::new(vd.observation.display, 640, 400)
        .with_origin(Point::new(1280, 0));
    let logical = vt.model_to_logical(Point::new(320, 200));
    println!("model 320,200 -> logical {},{} -> desktop {:?} -> physical {:?}",
        logical.x, logical.y, vt.model_to_desktop(Point::new(320, 200)),
        vt.logical_to_physical(logical));
    check("transform round-trips", (vt.logical_to_model(logical).x - 320).abs() <= 1);

    println!("\n== grounding with confidence ==");
    let grounded = assess_grounding(&vd.observation,
        &GroundingQuery::role_text("button", "Save"), 55);
    println!("Save score={} confidence={:?} confirm={}",
        grounded.score, grounded.confidence, grounded.requires_confirmation);
    check("confident grounding needs no confirmation", !grounded.requires_confirmation);

    println!("\n== guide mode: annotate, never execute ==");
    let mut overlay = Overlay::default();
    let before = vd.observation.structural_fingerprint();
    let save = center(&vd, "save");
    let guidance = guide_action(&mut overlay, &Action::click(save.x, save.y), &vd.observation, 0);
    println!("guide: {}", guidance.instruction);
    for line in overlay.render_lines() { println!("overlay {line}"); }
    check("guide executed nothing",
        !guidance.executed && vd.observation.structural_fingerprint() == before);
    let x = overlay.annotations[0].close_button_bounds().center();
    check("hover X dismisses annotation", overlay.click(x) && overlay.annotations.is_empty());
    overlay.add(AnnotationKind::Pointer, save, "agent pointer", 0);
    overlay.add(AnnotationKind::Note, Point::new(700, 80), "watch this card", 0);
    overlay.clear();
    check("overlay clear", overlay.annotations.is_empty());

    println!("\n== live frame stream during action (backpressure, no retention) ==");
    let mut stream = FrameStream::new(8, 20);
    let card = center(&vd, "card");
    let agent_cursor = AgentCursor { point: vd.cursor, visible: true, label: "agent".into() };
    println!("agent cursor {:?} (user cursor {:?} stays separate)",
        agent_cursor.point, vd.user_cursor);
    println!("action speed Balanced={}ms vs Fast={}ms; model speed budget={}ms (separate knob)",
        ActionSpeed::Balanced.duration_ms(&Action::click(0, 0)),
        ActionSpeed::Fast.duration_ms(&Action::click(0, 0)),
        ModelSpeed::Balanced.thinking_budget_ms());
    vd.perform_streaming(
        &Action::Drag { path: vec![card, Point::new(card.x + 80, card.y + 40)], held_keys: vec![] },
        &mut stream, ActionSpeed::Balanced).unwrap();
    println!("frames produced={} dropped={} queued={} measured_fps={:.1} retained_payloads={}",
        stream.produced, stream.dropped, stream.queued(),
        stream.measured_fps(), stream.retained_payload_count());
    let mut during = 0;
    while let Some(frame) = stream.poll() {
        if frame.during_action.as_deref() == Some("drag") { during += 1; }
    }
    check("frames flowed during drag", during > 0);
    check("no video retention by default", stream.retained_payload_count() == 0);
    timeline.push("frame_stream", format!("produced={} during_drag={during}", stream.produced));

    println!("\n== batched actions with stale-screen revalidation ==");
    let mut control = SessionController::new(ControlMode::AutoSafe);
    let title = center(&vd, "title");
    let batch = vec![
        ActionEnvelope::new(Action::click(title.x, title.y)),
        ActionEnvelope::new(Action::Type { text: "Quarterly report".into(), sensitive: false }),
        ActionEnvelope::new(Action::Key { keys: vec!["ctrl".into(), "s".into()] }),
    ];
    let report = execute_batch(&policy, &mut control, &mut vd,
        &mut ApproveAllApprover, &batch, "title + save", &mut timeline).unwrap();
    check("batch executed in order", report.executed == 3);
    check("title typed", vd.value_of("title").as_deref() == Some("Quarterly report"));

    let obs = vd.observe().unwrap();
    let stale = ActionEnvelope::new(Action::click(save.x, save.y)).planned_from(&obs);
    vd.perform(&Action::Scroll { point: Point::new(100, 100), delta_x: 0, delta_y: 120 }).unwrap();
    let outcome = execute_envelope(&policy, &control, &mut vd,
        &mut ApproveAllApprover, &stale, "save", &mut timeline).unwrap();
    check("stale screen refused", matches!(outcome, GatedOutcome::StaleScreen { .. }));

    println!("\n== sensitive input privacy + safeguard before say/do ==");
    let password = center(&vd, "password");
    vd.perform(&Action::click(password.x, password.y)).unwrap();
    vd.perform(&Action::Type { text: "hunter2secret".into(), sensitive: true }).unwrap();
    let obs = vd.observe().unwrap();
    check("password never rendered or serialized",
        !obs.render_compact(50).contains("hunter2secret")
            && !serde_json::to_string(&obs.sanitized()).unwrap().contains("hunter2secret"));
    check("safeguard blocks secret before speaking",
        safeguard_say("the password is hunter2secret").is_blocked());
    let share = center(&vd, "share");
    check("custom instruction blocks Share before acting",
        safeguard_do(&Action::click(share.x, share.y), &vd.observation, &custom).is_blocked());

    println!("\n== sensitive review pause before Send ==");
    let send = center(&vd, "send");
    let send_action = Action::click(send.x, send.y);
    let category = sensitive_category(&send_action, &vd.observation).unwrap();
    let pause = ReviewPause::begin(category, &ReviewPolicy::default(), vd.clock_ms);
    let budget = UsageBudget::new(100);
    let blocked = pre_action_checks(&send_action, &vd.observation,
        &CustomInstructions::default(), &permissions, &budget, Some(&pause), vd.clock_ms);
    check("send blocked during review pause", blocked.is_blocked());
    vd.clock_ms += 6000; // virtual time: the 5s review elapses, nothing sleeps
    let ready = pre_action_checks(&send_action, &vd.observation,
        &CustomInstructions::default(), &permissions, &budget, Some(&pause), vd.clock_ms);
    check("send allowed after review pause", !ready.is_blocked());
    timeline.push("review_pause", format!("{category:?} reviewed 5s, then allowed"));

    println!("\n== destructive: pending-check acknowledgement + human gate ==");
    let obs = vd.observe().unwrap();
    let delete = center(&vd, "delete");
    let envelope = ActionEnvelope::new(Action::click(delete.x, delete.y)).planned_from(&obs);
    println!("pending checks: {:?}", envelope.pending_checks.iter().map(|c| &c.code).collect::<Vec<_>>());
    let outcome = execute_envelope(&policy, &control, &mut vd,
        &mut ApproveAllApprover, &envelope, "delete", &mut timeline).unwrap();
    check("unacknowledged destructive blocked", matches!(outcome, GatedOutcome::Denied { .. }));
    let envelope = envelope.acknowledge_all("human");
    let outcome = execute_envelope(&policy, &control, &mut vd,
        &mut DenyAllApprover, &envelope, "delete", &mut timeline).unwrap();
    check("human denial blocks destructive", matches!(outcome, GatedOutcome::Denied { .. }));
    check("file still present", vd.observation.nodes().iter().any(|n| n.id == "file"));

    println!("\n== watch / takeover / user interrupt priority ==");
    control.takeover();
    let outcome = execute_envelope(&policy, &control, &mut vd,
        &mut ApproveAllApprover, &ActionEnvelope::new(Action::click(save.x, save.y)),
        "save", &mut timeline).unwrap();
    check("takeover refuses agent input", matches!(outcome, GatedOutcome::Denied { .. }));
    control.resume(ControlMode::ConfirmEach);
    timeline.push("takeover", format!("count={} resumed=confirm_each", control.takeover_count));

    println!("\n== stop: Esc twice within 1s (not in text field) + shortcut ==");
    let mut stop = StopDetector::new();
    check("esc in text field ignored", !stop.feed_escape(0, true));
    check("first esc arms", !stop.feed_escape(100, false));
    check("second esc within 1s stops", stop.feed_escape(600, false) && stop.stopped);
    let open = ShortcutBinding::parse("ctrl+shift+space", ShortcutAction::Open).unwrap();
    let mut window = AssistantWindow::default();
    if open.matches(&["ctrl".into(), "shift".into(), "space".into()]) {
        window.apply(open.action);
    }
    window.apply(ShortcutAction::Minimize);
    check("shortcut opens, then minimizes", window.open && window.minimized);

    println!("\n== usage budget: pause at 50%, continue, exhaust ==");
    let mut budget = UsageBudget::new(100);
    let event = budget.record(60);
    println!("record 60 -> {event:?}; notices={:?}", budget.notices);
    check("paused at 50% awaiting continue",
        event == BudgetEvent::Notice50Paused && !budget.can_proceed());
    budget.continue_after_pause();
    check("explicit continue resumes", budget.can_proceed());
    check("exhaustion hard-stops", budget.record(40) == BudgetEvent::Exhausted);

    println!("\n== no-progress recovery escalation ==");
    let mut tracker = ProgressTracker::new();
    let fp = vd.observation.structural_fingerprint();
    let _ = tracker.observe(&fp);
    let mut last = String::new();
    for _ in 0..4 {
        if let ProgressVerdict::NoProgress { recovery, .. } = tracker.observe(&fp) {
            last = format!("{recovery:?}");
        }
    }
    check("no-progress escalates to abort", last == "Abort");

    println!("\n== monitor timeline (redacted) ==");
    print!("{}", timeline.to_jsonl());
    println!();
    check("timeline has no typed secret",
        !timeline.to_jsonl().contains("hunter2secret"));

    println!("\n== proven / unproven ==");
    println!("PROVEN (virtual fixture, unit-tested): full action space incl. buttons/held keys/");
    println!("  double/triple/drag-path/move/scroll-x-y/keypress/type/wait/screenshot, batched");
    println!("  actions, pending safety-check acknowledgement, before-action approval, display");
    println!("  scaling + coordinate transforms, screenshot+AX perception abstraction, grounding");
    println!("  confidence, stale-screen fingerprint revalidation, watch/confirm/takeover,");
    println!("  sensitive-input privacy, destructive human gate, no-progress recovery, monitor");
    println!("  timeline, live frame stream with backpressure, incremental instruction +");
    println!("  redirect, guide-vs-do, overlay annotations with hover X, own cursor, separate");
    println!("  action/model speeds, user interrupt priority, Stop + double-Esc, sensitive");
    println!("  review pause, safeguard before say/do, custom instructions, shortcuts,");
    println!("  separate screen/accessibility/mic permissions, no video/audio retention,");
    println!("  usage budget pause-at-50%/continue.");
    println!("UNPROVEN: real X11/Wayland/Windows input injection, real screenshot capture,");
    println!("  AT-SPI/UIAutomation/AX collectors, real microphone/voice, real overlay window,");
    println!("  real global shortcuts. Local probe above is read-only; nothing was injected");
    println!("  into a real desktop.");
}
