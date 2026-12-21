//! Rive wrapper (Agent AD, round 11).
//!
//! Rust-form workflow shape only — NOT a port of rive-app/rive-runtime's
//! C++ code (MIT) and it does NOT decode `.riv` files: it re-expresses
//! the runtime's workflow shape — artboard, state machine, inputs,
//! advance — as a deterministic, seekable plan that Ali Studio Lane A
//! can render.
//!
//! DEDUP at merge: the work dir's `RiveError` was dropped for the
//! crate's single `driver_common::DriverError`; its `TimeRangeMs`
//! was dropped for the crate's shared `rust_form::TimeRangeMs`
//! (rive's own allowed end == start, the shared one requires end >
//! start — no call site relied on an empty range); its single-score
//! `ReviewGate` was dropped for the crate's shared
//! `rust_form::ReviewGate` (bar 8, max 3 rounds) — see
//! `render.rs::RiveJob::review_round` for the mapping. The work
//! dir's `Fps` (1..=120) stays module-local here.
//!
//! The one idea Rive adds over Lottie is *inputs*: a `.riv` file is
//! not a fixed movie, it is a small logic graph. Ali Studio is a
//! video tool, not a live app: there is no pointer, no hover, no
//! click at render time. So inputs are supplied here as DATA — an
//! input schedule (keyframes of input values over time). The machine
//! is then a pure function of frame, exactly Lane A's `seek(t)`
//! contract. Anything that needs a live human or live data is
//! refused `Unsupported` (`SceneSpec::live_input`, `RiveJob::
//! render_now`, `RiveFile::decode_riv_bytes`).

pub mod artboard;
pub mod inputs;
pub mod render;
pub mod scene;
pub mod state_machine;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::rust_form::TimeRangeMs;
use artboard::{Artboard, RiveFile};
use inputs::{Input, InputSet, InputValue};
use render::{RenderPlan, RiveJob, RiveJobStage};
use scene::{InputSchedule, SceneSpec};
use state_machine::{LoopMode, State, StateMachine, Transition, TransitionCondition};

/// Frames per second used by the render plan. Must be a sane video rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fps(pub u32);

impl Fps {
    pub fn new(fps: u32) -> Result<Self> {
        match fps {
            1..=120 => Ok(Fps(fps)),
            _ => Err(DriverError::Input(format!("fps {fps} out of range 1..=120"))),
        }
    }

    /// Milliseconds per frame, rounded down (matches Ali Studio's convention).
    pub fn frame_ms(&self) -> u64 {
        1000 / self.0 as u64
    }

    pub fn frame_at(&self, ms: u64) -> u64 {
        ms / self.frame_ms()
    }
}

/// One declared input, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RiveInputSpec {
    pub name: String,
    /// trigger | number | boolean.
    pub kind: String,
    #[serde(default)]
    pub initial_number: Option<f64>,
    #[serde(default)]
    pub initial_bool: Option<bool>,
}

/// One state of the state machine, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RiveStateSpec {
    pub name: String,
    pub animation: String,
    pub duration_ms: u64,
    /// once | loop | pingpong.
    pub loop_mode: String,
}

/// One transition, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RiveTransitionSpec {
    pub from: String,
    pub to: String,
    /// always | trigger:<name> | boolean:<name>=true|false |
    /// number:<name>>=<v> | number:<name><<v>.
    pub condition: String,
    pub duration_ms: u64,
}

/// One value keyframe of the input schedule, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RiveKeyframeSpec {
    pub input: String,
    pub at_ms: u64,
    #[serde(default)]
    pub value_number: Option<f64>,
    #[serde(default)]
    pub value_bool: Option<bool>,
}

/// One Rive render job: file -> machine -> schedule -> drive frames ->
/// frame check -> render plan -> review -> deliver.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RiveRequest {
    pub artboard: String,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub animations: Vec<String>,
    pub machine: String,
    #[serde(default)]
    pub inputs: Vec<RiveInputSpec>,
    #[serde(default)]
    pub states: Vec<RiveStateSpec>,
    #[serde(default)]
    pub transitions: Vec<RiveTransitionSpec>,
    #[serde(default)]
    pub keyframes: Vec<RiveKeyframeSpec>,
    /// Trigger fires: [input name, at_ms].
    #[serde(default)]
    pub fires: Vec<(String, u64)>,
    pub range_start_ms: u64,
    pub range_end_ms: u64,
    pub fps: u32,
    /// Caller-measured frames drawn / whether they differ.
    #[serde(default)]
    pub frames_drawn: Option<u64>,
    pub frames_differ: bool,
    /// Review score 0..=10 (pass needs >= 8).
    pub review_score: u8,
    /// Caller-measured output duration in ms (absent: not_measured).
    #[serde(default)]
    pub measured_duration_ms: Option<u64>,
    /// Round 4 opt-in real render (default false = plan only).
    /// Caller media: `real_frames` or `real_clips` (+
    /// `real_transitions`) or a single `source_path` rendered
    /// whole; result carries measured `real_output`.
    #[serde(flatten)]
    pub real: crate::rust_form::real_render::RealRenderFields,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RiveResult {
    pub state: String,
    pub artboard: String,
    pub machine: String,
    pub frames: u64,
    pub duration_ms: u64,
    pub fps: u32,
    /// Distinct states the machine visited while driving the frames.
    pub states_seen: Vec<String>,
    pub ffmpeg_command: String,
    pub loudness_lufs: f32,
    /// Round 4: measured real render, present only when
    /// `execute_real` rendered caller media.
    #[serde(default)]
    pub real_output: Option<crate::rust_form::real_render::RealOutput>,
}

fn parse_loop_mode(mode: &str) -> Result<LoopMode> {
    match mode {
        "once" => Ok(LoopMode::Once),
        "loop" => Ok(LoopMode::Loop),
        "pingpong" => Ok(LoopMode::PingPong),
        other => Err(DriverError::Input(format!(
            "unknown loop mode {other:?} (once | loop | pingpong)"
        ))),
    }
}

fn parse_condition(cond: &str) -> Result<TransitionCondition> {
    if cond == "always" {
        return Ok(TransitionCondition::Always);
    }
    if let Some(name) = cond.strip_prefix("trigger:") {
        return Ok(TransitionCondition::OnTrigger(name.to_string()));
    }
    if let Some(rest) = cond.strip_prefix("boolean:") {
        let (name, val) = rest.split_once('=').ok_or_else(|| {
            DriverError::Input(format!(
                "boolean condition {cond:?} needs name=true|false"
            ))
        })?;
        let b: bool = val.parse().map_err(|_| {
            DriverError::Input(format!("boolean condition {cond:?} needs true|false"))
        })?;
        return Ok(TransitionCondition::BooleanIs(name.to_string(), b));
    }
    if let Some(rest) = cond.strip_prefix("number:") {
        if let Some((name, v)) = rest.split_once(">=") {
            let v: f64 = v.parse().map_err(|_| {
                DriverError::Input(format!("number condition {cond:?} needs a numeric threshold"))
            })?;
            return Ok(TransitionCondition::NumberAtLeast(name.to_string(), v));
        }
        if let Some((name, v)) = rest.split_once('<') {
            let v: f64 = v.parse().map_err(|_| {
                DriverError::Input(format!("number condition {cond:?} needs a numeric threshold"))
            })?;
            return Ok(TransitionCondition::NumberBelow(name.to_string(), v));
        }
    }
    Err(DriverError::Input(format!(
        "unknown transition condition {cond:?} (always | trigger:<name> | boolean:<name>=true|false | number:<name>>=<v> | number:<name><<v>)"
    )))
}

pub fn run_rive(req: RiveRequest) -> Result<RiveResult> {
    // Round 4 execute_real: caller media rendered for real;
    // default plan unchanged.
    let real_output = req.real.execute("rive")?;
    // 1. Describe the .riv file (caller-supplied description; no
    //    binary decoding happens here).
    let mut file = RiveFile::new();
    let mut artboard = Artboard::new(&req.artboard, req.width, req.height)?;
    for anim in &req.animations {
        artboard.add_animation(anim)?;
    }

    // 2. Build the state machine.
    let mut inputs = InputSet::new();
    for spec in &req.inputs {
        let input = match spec.kind.as_str() {
            "trigger" => Input::trigger(&spec.name),
            "number" => Input::number(&spec.name, spec.initial_number.unwrap_or(0.0))?,
            "boolean" => Input::boolean(&spec.name, spec.initial_bool.unwrap_or(false)),
            other => {
                return Err(DriverError::Input(format!(
                    "unknown input kind {other:?} (trigger | number | boolean)"
                )))
            }
        };
        inputs.declare(input)?;
    }
    let mut sm = StateMachine::new(&req.machine, inputs);
    for st in &req.states {
        sm.add_state(State::new(
            &st.name,
            &st.animation,
            st.duration_ms,
            parse_loop_mode(&st.loop_mode)?,
        ))?;
    }
    for tr in &req.transitions {
        sm.add_transition(Transition::new(
            &tr.from,
            &tr.to,
            parse_condition(&tr.condition)?,
            tr.duration_ms,
        ))?;
    }
    artboard.add_state_machine(sm)?;
    file.add_artboard(artboard)?;

    // 3. Input schedule, written ahead of time.
    let mut schedule = InputSchedule::new();
    for kf in &req.keyframes {
        let value = if let Some(v) = kf.value_number {
            InputValue::Number(v)
        } else if let Some(b) = kf.value_bool {
            InputValue::Boolean(b)
        } else {
            return Err(DriverError::Input(format!(
                "keyframe for input {:?} at {} ms needs value_number or value_bool",
                kf.input, kf.at_ms
            )));
        };
        schedule.keyframe(&kf.input, kf.at_ms, value)?;
    }
    for (name, at_ms) in &req.fires {
        schedule.fire_at(name, *at_ms);
    }

    // 4. Scene spec + job flow.
    let mut scene = SceneSpec::new(
        &req.artboard,
        &req.machine,
        TimeRangeMs::new(req.range_start_ms, req.range_end_ms)?,
        Fps::new(req.fps)?,
        req.width,
        req.height,
    )?;
    scene.schedule = schedule.clone();
    let frame_count = scene.frame_count();

    // Drive the machine frame by frame from the schedule, the way
    // Lane A would render it (pure function of frame, no live input).
    let mut machine = file
        .default_artboard()
        .ok_or_else(|| DriverError::Input("no artboard in file".into()))?
        .state_machine(&req.machine)
        .ok_or_else(|| {
            DriverError::Input(format!("no state machine {:?} on artboard", req.machine))
        })?
        .clone();
    let frame_ms = 1000 / u64::from(req.fps);
    let mut states_seen: Vec<String> = Vec::new();
    let mut prev_t = 0u64;
    for frame in 0..frame_count {
        let t = frame * frame_ms;
        for spec in &req.inputs {
            if spec.kind == "number" {
                if let Some(v) = schedule.number_at(&spec.name, t) {
                    machine.inputs.set(&spec.name, InputValue::Number(v))?;
                }
            } else if spec.kind == "boolean" {
                if let Some(b) = schedule.boolean_at(&spec.name, t) {
                    machine.inputs.set(&spec.name, InputValue::Boolean(b))?;
                }
            }
        }
        let window_start = if frame == 0 { 0 } else { prev_t };
        for name in schedule.fires_in_window(window_start, t) {
            machine.inputs.fire(name)?;
        }
        prev_t = t;
        machine.advance(frame_ms)?;
        if let Some(state) = machine.current_state_name() {
            if !states_seen.iter().any(|s| s == state) {
                states_seen.push(state.to_string());
            }
        }
    }

    let mut job = RiveJob::new();
    job.load_spec(scene)?;
    job.frame_check(req.frames_drawn, req.frames_differ)?;
    let plan: RenderPlan = job.plan_render()?;
    job.deliver(req.review_score, req.measured_duration_ms)?;
    Ok(RiveResult {
            real_output,
        state: format!("{:?}", RiveJobStage::Delivered),
        artboard: req.artboard,
        machine: req.machine,
        frames: plan.frame_count,
        duration_ms: plan.duration_ms,
        fps: plan.fps,
        states_seen,
        ffmpeg_command: plan.ffmpeg_command,
        loudness_lufs: plan.loudness_lufs,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    fn sample_request() -> RiveRequest {
        RiveRequest {
            real: Default::default(),
            artboard: "Badge".to_string(),
            width: 640,
            height: 360,
            animations: vec!["idle".to_string(), "bump".to_string()],
            machine: "Main".to_string(),
            inputs: vec![
                RiveInputSpec {
                    name: "bump".to_string(),
                    kind: "trigger".to_string(),
                    initial_number: None,
                    initial_bool: None,
                },
                RiveInputSpec {
                    name: "progress".to_string(),
                    kind: "number".to_string(),
                    initial_number: Some(0.0),
                    initial_bool: None,
                },
                RiveInputSpec {
                    name: "hovered".to_string(),
                    kind: "boolean".to_string(),
                    initial_number: None,
                    initial_bool: Some(false),
                },
            ],
            states: vec![
                RiveStateSpec {
                    name: "Idle".to_string(),
                    animation: "idle".to_string(),
                    duration_ms: 2000,
                    loop_mode: "loop".to_string(),
                },
                RiveStateSpec {
                    name: "Bump".to_string(),
                    animation: "bump".to_string(),
                    duration_ms: 500,
                    loop_mode: "once".to_string(),
                },
            ],
            transitions: vec![
                RiveTransitionSpec {
                    from: "Idle".to_string(),
                    to: "Bump".to_string(),
                    condition: "trigger:bump".to_string(),
                    duration_ms: 150,
                },
                RiveTransitionSpec {
                    from: "Bump".to_string(),
                    to: "Idle".to_string(),
                    condition: "always".to_string(),
                    duration_ms: 0,
                },
            ],
            keyframes: vec![
                RiveKeyframeSpec {
                    input: "progress".to_string(),
                    at_ms: 0,
                    value_number: Some(0.0),
                    value_bool: None,
                },
                RiveKeyframeSpec {
                    input: "progress".to_string(),
                    at_ms: 2000,
                    value_number: Some(100.0),
                    value_bool: None,
                },
            ],
            fires: vec![("bump".to_string(), 500)],
            range_start_ms: 0,
            range_end_ms: 2000,
            fps: 30,
            frames_drawn: Some(61),
            frames_differ: true,
            review_score: 9,
            measured_duration_ms: Some(2000),
        }
    }

    #[test]
    fn rive_delivers_badge_shape_with_bump_seen() {
        let r = run_rive(sample_request()).unwrap();
        assert_eq!(r.state, "Delivered");
        assert_eq!(r.frames, 61);
        assert_eq!(r.duration_ms, 2000);
        assert_eq!(r.fps, 30);
        assert!(r.states_seen.contains(&"Bump".to_string()));
        assert!(r.ffmpeg_command.contains("libx264"));
    }

    #[test]
    fn rive_frame_check_without_measurement_is_not_measured() {
        let mut req = sample_request();
        req.frames_drawn = None;
        assert_eq!(
            run_rive(req).unwrap_err().mcp_kind(),
            "not_measured"
        );
    }

    #[test]
    fn rive_live_input_and_riv_decode_stay_unsupported() {
        assert_eq!(
            SceneSpec::live_input("pointer").unwrap_err().mcp_kind(),
            "unsupported"
        );
        assert_eq!(
            RiveFile::decode_riv_bytes(&[0; 8]).unwrap_err().mcp_kind(),
            "unsupported"
        );
        assert_eq!(
            RiveJob::render_now().unwrap_err().mcp_kind(),
            "unsupported"
        );
    }

    #[test]
    fn rive_review_below_bar_blocks_delivery() {
        let mut req = sample_request();
        req.review_score = 5;
        assert_eq!(run_rive(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn rive_unknown_condition_is_input() {
        let mut req = sample_request();
        req.transitions[0].condition = "gesture:swipe".to_string();
        assert_eq!(run_rive(req).unwrap_err().mcp_kind(), "input");
    }
}
