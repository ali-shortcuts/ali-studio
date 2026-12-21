//! State machines: layers of states and transitions guarded by inputs.
//!
//! A state machine owns states; each state plays one animation. A
//! transition moves from one state to another when its condition holds
//! (a trigger fired, a boolean true/false, or a number crossing a
//! threshold). The transition takes `duration_ms` to blend — during the
//! blend the output is a mix of the two states, linear in time.
//!
//! `advance` is deterministic: same input schedule, same frames. The
//! machine never reads a clock, a pointer, or live data.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::rust_form::rive::inputs::InputSet;

/// How a state's animation repeats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopMode {
    /// Play once, then hold the last frame.
    Once,
    /// Loop forever.
    Loop,
    /// Play forward then backward, forever.
    PingPong,
}

/// One state: a named animation with a duration.
#[derive(Debug, Clone, PartialEq)]
pub struct State {
    pub name: String,
    /// Animation (timeline) this state plays, by name.
    pub animation: String,
    /// Animation length in milliseconds. 0 means "holds a static pose".
    pub duration_ms: u64,
    pub loop_mode: LoopMode,
}

impl State {
    pub fn new(name: &str, animation: &str, duration_ms: u64, loop_mode: LoopMode) -> Self {
        Self {
            name: name.to_string(),
            animation: animation.to_string(),
            duration_ms,
            loop_mode,
        }
    }

    /// Local time inside the state's animation at machine time `elapsed_ms`
    /// since the state was entered. Pure function of time.
    pub fn local_time_ms(&self, elapsed_ms: u64) -> u64 {
        if self.duration_ms == 0 {
            return 0;
        }
        match self.loop_mode {
            LoopMode::Once => elapsed_ms.min(self.duration_ms),
            LoopMode::Loop => elapsed_ms % self.duration_ms,
            LoopMode::PingPong => {
                let cycle = 2 * self.duration_ms;
                let t = elapsed_ms % cycle;
                if t <= self.duration_ms {
                    t
                } else {
                    cycle - t
                }
            }
        }
    }
}

/// What must hold for a transition to fire.
#[derive(Debug, Clone, PartialEq)]
pub enum TransitionCondition {
    /// A trigger input fired since the last advance.
    OnTrigger(String),
    /// A boolean input equals the given value.
    BooleanIs(String, bool),
    /// A number input is >= the threshold.
    NumberAtLeast(String, f64),
    /// A number input is < the threshold.
    NumberBelow(String, f64),
    /// Always true (used for "exit time" style transitions).
    Always,
}

/// One directed transition between two states.
#[derive(Debug, Clone, PartialEq)]
pub struct Transition {
    pub from: String,
    pub to: String,
    pub condition: TransitionCondition,
    /// Blend duration in ms. 0 = instant cut.
    pub duration_ms: u64,
}

impl Transition {
    pub fn new(from: &str, to: &str, condition: TransitionCondition, duration_ms: u64) -> Self {
        Self {
            from: from.to_string(),
            to: to.to_string(),
            condition,
            duration_ms,
        }
    }

    fn condition_holds(&self, inputs: &InputSet, fired: &[String]) -> Result<bool> {
        Ok(match &self.condition {
            TransitionCondition::Always => true,
            TransitionCondition::OnTrigger(name) => fired.iter().any(|f| f == name),
            TransitionCondition::BooleanIs(name, want) => match inputs.get(name) {
                Some(i) => i.boolean_value() == Some(*want),
                None => {
                    return Err(DriverError::Input(format!(
                        "transition {} -> {} names unknown input {name}",
                        self.from, self.to
                    )))
                }
            },
            TransitionCondition::NumberAtLeast(name, threshold) => match inputs.get(name) {
                Some(i) => i.number_value().map(|v| v >= *threshold).unwrap_or(false),
                None => {
                    return Err(DriverError::Input(format!(
                        "transition {} -> {} names unknown input {name}",
                        self.from, self.to
                    )))
                }
            },
            TransitionCondition::NumberBelow(name, threshold) => match inputs.get(name) {
                Some(i) => i.number_value().map(|v| v < *threshold).unwrap_or(false),
                None => {
                    return Err(DriverError::Input(format!(
                        "transition {} -> {} names unknown input {name}",
                        self.from, self.to
                    )))
                }
            },
        })
    }
}

/// A blend in progress between two states.
#[derive(Debug, Clone, PartialEq)]
pub struct Blend {
    pub from: String,
    pub to: String,
    /// 0.0 = fully `from`, 1.0 = fully `to`.
    pub mix: f64,
    pub duration_ms: u64,
    pub elapsed_ms: u64,
}

/// The live state machine. Deterministic: `advance` consumes inputs and
/// moves time forward; nothing else changes it.
#[derive(Debug, Clone)]
pub struct StateMachine {
    pub name: String,
    pub inputs: InputSet,
    states: Vec<State>,
    transitions: Vec<Transition>,
    /// Index of the current state.
    current: usize,
    /// Milliseconds spent in the current state.
    state_elapsed_ms: u64,
    /// Blend in progress, if any.
    blend: Option<Blend>,
}

impl StateMachine {
    pub fn new(name: &str, inputs: InputSet) -> Self {
        Self {
            name: name.to_string(),
            inputs,
            states: Vec::new(),
            transitions: Vec::new(),
            current: 0,
            state_elapsed_ms: 0,
            blend: None,
        }
    }

    pub fn add_state(&mut self, state: State) -> Result<()> {
        if self.states.iter().any(|s| s.name == state.name) {
            return Err(DriverError::Input(format!(
                "duplicate state name {}",
                state.name
            )));
        }
        self.states.push(state);
        Ok(())
    }

    pub fn add_transition(&mut self, transition: Transition) -> Result<()> {
        if !self.states.iter().any(|s| s.name == transition.from) {
            return Err(DriverError::Input(format!(
                "transition from unknown state {}",
                transition.from
            )));
        }
        if !self.states.iter().any(|s| s.name == transition.to) {
            return Err(DriverError::Input(format!(
                "transition to unknown state {}",
                transition.to
            )));
        }
        self.transitions.push(transition);
        Ok(())
    }

    /// The state the machine starts in. Defaults to the first added state.
    pub fn set_initial(&mut self, name: &str) -> Result<()> {
        match self.states.iter().position(|s| s.name == name) {
            Some(i) => {
                self.current = i;
                self.state_elapsed_ms = 0;
                self.blend = None;
                Ok(())
            }
            None => Err(DriverError::Input(format!("unknown state {name}"))),
        }
    }

    pub fn current_state(&self) -> Option<&State> {
        self.states.get(self.current)
    }

    pub fn current_state_name(&self) -> Option<&str> {
        self.current_state().map(|s| s.name.as_str())
    }

    /// Blend in progress, if any.
    pub fn blend(&self) -> Option<&Blend> {
        self.blend.as_ref()
    }

    /// Advance the machine by `delta_ms`. Consumes fired triggers, picks
    /// the first transition (in declaration order) whose condition holds
    /// from the current state, and steps any blend.
    pub fn advance(&mut self, delta_ms: u64) -> Result<()> {
        if self.states.is_empty() {
            return Err(DriverError::Input(
                "state machine has no states".to_string(),
            ));
        }
        let fired = self.inputs.take_fires();
        // Finish / step an in-progress blend first.
        if let Some(blend) = &mut self.blend {
            blend.elapsed_ms += delta_ms;
            if blend.duration_ms == 0 || blend.elapsed_ms >= blend.duration_ms {
                let to = blend.to.clone();
                self.blend = None;
                self.current = self
                    .states
                    .iter()
                    .position(|s| s.name == to)
                    .ok_or_else(|| DriverError::Input(format!("unknown state {to}")))?;
                self.state_elapsed_ms = 0;
            } else {
                blend.mix = blend.elapsed_ms as f64 / blend.duration_ms as f64;
            }
            return Ok(());
        }
        // Look for a transition out of the current state.
        let current_name = self.states[self.current].name.clone();
        let mut chosen: Option<Transition> = None;
        for t in &self.transitions {
            if t.from == current_name && t.condition_holds(&self.inputs, &fired)? {
                chosen = Some(t.clone());
                break;
            }
        }
        match chosen {
            Some(t) => {
                if t.duration_ms == 0 {
                    self.current = self
                        .states
                        .iter()
                        .position(|s| s.name == t.to)
                        .ok_or_else(|| DriverError::Input(format!("unknown state {}", t.to)))?;
                    self.state_elapsed_ms = 0;
                } else {
                    self.blend = Some(Blend {
                        from: current_name,
                        to: t.to,
                        mix: 0.0,
                        duration_ms: t.duration_ms,
                        elapsed_ms: 0,
                    });
                }
            }
            None => {
                self.state_elapsed_ms += delta_ms;
            }
        }
        Ok(())
    }

    /// Local animation time of the current state, in ms.
    pub fn current_local_time_ms(&self) -> u64 {
        match self.current_state() {
            Some(s) => s.local_time_ms(self.state_elapsed_ms),
            None => 0,
        }
    }

    /// Number inputs as blend weights: for a state machine that blends
    /// between two animations on a number input (e.g. a gauge 0..100),
    /// returns the normalised value in [0, 1]. Refused when the input is
    /// missing or not a number.
    pub fn blend_weight(&self, input_name: &str, min: f64, max: f64) -> Result<f64> {
        if max <= min {
            return Err(DriverError::Input(format!(
                "blend range {min}..{max} is empty"
            )));
        }
        match self.inputs.get(input_name) {
            Some(i) => match i.number_value() {
                Some(v) => Ok(((v - min) / (max - min)).clamp(0.0, 1.0)),
                None => Err(DriverError::Input(format!(
                    "input {input_name} is not a number input"
                ))),
            },
            None => Err(DriverError::Input(format!(
                "unknown input {input_name}"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::rive::inputs::{Input, InputSet, InputValue};

    fn machine() -> StateMachine {
        let mut inputs = InputSet::new();
        inputs.declare(Input::trigger("bump")).unwrap();
        inputs.declare(Input::boolean("hovered", false)).unwrap();
        inputs.declare(Input::number("progress", 0.0).unwrap()).unwrap();
        let mut m = StateMachine::new("Main", inputs);
        m.add_state(State::new("Idle", "idle", 2000, LoopMode::Loop))
            .unwrap();
        m.add_state(State::new("Bump", "bump", 500, LoopMode::Once))
            .unwrap();
        m.add_state(State::new("Hover", "hover", 1000, LoopMode::Loop))
            .unwrap();
        m.add_transition(Transition::new(
            "Idle",
            "Bump",
            TransitionCondition::OnTrigger("bump".into()),
            150,
        ))
        .unwrap();
        m.add_transition(Transition::new(
            "Idle",
            "Hover",
            TransitionCondition::BooleanIs("hovered".into(), true),
            200,
        ))
        .unwrap();
        m.add_transition(Transition::new(
            "Bump",
            "Idle",
            TransitionCondition::Always,
            0,
        ))
        .unwrap();
        m
    }

    #[test]
    fn trigger_moves_state_after_blend() {
        let mut m = machine();
        m.advance(100).unwrap();
        assert_eq!(m.current_state_name(), Some("Idle"));
        m.inputs.fire("bump").unwrap();
        m.advance(16).unwrap();
        assert!(m.blend().is_some());
        m.advance(200).unwrap();
        assert_eq!(m.current_state_name(), Some("Bump"));
        assert!(m.blend().is_none());
    }

    #[test]
    fn boolean_transition_wins_in_declaration_order() {
        let mut m = machine();
        m.inputs.set("hovered", InputValue::Boolean(true)).unwrap();
        m.advance(16).unwrap();
        m.advance(300).unwrap();
        assert_eq!(m.current_state_name(), Some("Hover"));
    }

    #[test]
    fn blend_mix_is_linear_in_time() {
        let mut m = machine();
        m.inputs.fire("bump").unwrap();
        m.advance(16).unwrap();
        m.advance(75).unwrap();
        let blend = m.blend().unwrap();
        assert!((blend.mix - 0.5).abs() < 1e-9, "mix {}", blend.mix);
    }

    #[test]
    fn loop_and_pingpong_local_time() {
        let looping = State::new("L", "l", 1000, LoopMode::Loop);
        assert_eq!(looping.local_time_ms(2500), 500);
        let pp = State::new("P", "p", 1000, LoopMode::PingPong);
        assert_eq!(pp.local_time_ms(1500), 500);
        let once = State::new("O", "o", 1000, LoopMode::Once);
        assert_eq!(once.local_time_ms(5000), 1000);
    }

    #[test]
    fn blend_weight_clamps() {
        let m = machine();
        assert!((m.blend_weight("progress", 0.0, 100.0).unwrap() - 0.0).abs() < 1e-9);
        assert!(m.blend_weight("hovered", 0.0, 1.0).is_err());
        assert!(m.blend_weight("nope", 0.0, 1.0).is_err());
    }

    #[test]
    fn unknown_transition_target_refused() {
        let mut m = StateMachine::new("M", InputSet::new());
        m.add_state(State::new("A", "a", 100, LoopMode::Loop))
            .unwrap();
        assert!(m
            .add_transition(Transition::new(
                "A",
                "Ghost",
                TransitionCondition::Always,
                0
            ))
            .is_err());
    }

    #[test]
    fn advance_with_no_states_refused() {
        let mut m = StateMachine::new("M", InputSet::new());
        assert!(m.advance(16).is_err());
    }
}
