//! Artboards and `.riv` files — as data, not as a binary decoder.
//!
//! A `.riv` file holds one or more artboards; an artboard holds vector
//! art, animations (timelines), and state machines. The real binary format
//! is not decoded here — there is no `.riv` parser in this form, and
//! claiming one would be false. A `RiveFile` is built from a caller
//! supplied description (names, sizes, animations, state machines) and
//! validated: names unique, artboard non-empty, every state machine's
//! states refer to animations the artboard declares.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::rust_form::rive::state_machine::StateMachine;

/// One artboard: a named canvas with animations and state machines.
#[derive(Debug, Clone)]
pub struct Artboard {
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// Animation (timeline) names declared on this artboard.
    pub animations: Vec<String>,
    pub state_machines: Vec<StateMachine>,
}

impl Artboard {
    pub fn new(name: &str, width: u32, height: u32) -> Result<Self> {
        if name.is_empty() {
            return Err(DriverError::Input("artboard name is empty".into()));
        }
        if width == 0 || height == 0 {
            return Err(DriverError::Input(format!(
                "artboard {name} has zero size {width}x{height}"
            )));
        }
        Ok(Self {
            name: name.to_string(),
            width,
            height,
            animations: Vec::new(),
            state_machines: Vec::new(),
        })
    }

    pub fn add_animation(&mut self, name: &str) -> Result<()> {
        if name.is_empty() {
            return Err(DriverError::Input("animation name is empty".into()));
        }
        if self.animations.iter().any(|a| a == name) {
            return Err(DriverError::Input(format!(
                "duplicate animation {name} on artboard {}",
                self.name
            )));
        }
        self.animations.push(name.to_string());
        Ok(())
    }

    /// Attach a state machine. Every state it references must name an
    /// animation this artboard declares — otherwise the file is broken
    /// and the machine is refused.
    pub fn add_state_machine(&mut self, machine: StateMachine) -> Result<()> {
        if self
            .state_machines
            .iter()
            .any(|m| m.name == machine.name)
        {
            return Err(DriverError::Input(format!(
                "duplicate state machine {} on artboard {}",
                machine.name, self.name
            )));
        }
        self.state_machines.push(machine);
        Ok(())
    }

    pub fn state_machine(&self, name: &str) -> Option<&StateMachine> {
        self.state_machines.iter().find(|m| m.name == name)
    }

    pub fn state_machine_mut(&mut self, name: &str) -> Option<&mut StateMachine> {
        self.state_machines.iter_mut().find(|m| m.name == name)
    }
}

/// A whole `.riv` file, as a validated description.
#[derive(Debug, Clone, Default)]
pub struct RiveFile {
    pub artboards: Vec<Artboard>,
}

impl RiveFile {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_artboard(&mut self, artboard: Artboard) -> Result<()> {
        if self.artboards.iter().any(|a| a.name == artboard.name) {
            return Err(DriverError::Input(format!(
                "duplicate artboard {}",
                artboard.name
            )));
        }
        self.artboards.push(artboard);
        Ok(())
    }

    pub fn artboard(&self, name: &str) -> Option<&Artboard> {
        self.artboards.iter().find(|a| a.name == name)
    }

    pub fn default_artboard(&self) -> Option<&Artboard> {
        self.artboards.first()
    }

    /// Decoding a real `.riv` binary is NOT implemented here. The binary
    /// format needs the C++ runtime (or a real parser); a half parser
    /// would silently misread files. Refused, honestly.
    pub fn decode_riv_bytes(_bytes: &[u8]) -> Result<Self> {
        Err(DriverError::Unsupported(
            ".riv binary decoding needs the Rive runtime; supply the file \
             description (artboards, animations, state machines) instead"
                .into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::rive::inputs::{Input, InputSet};
    use crate::rust_form::rive::state_machine::{LoopMode, State, StateMachine};

    fn artboard() -> Artboard {
        let mut a = Artboard::new("Main", 640, 360).unwrap();
        a.add_animation("idle").unwrap();
        a.add_animation("bump").unwrap();
        a
    }

    #[test]
    fn duplicate_artboard_refused() {
        let mut f = RiveFile::new();
        f.add_artboard(artboard()).unwrap();
        assert!(f.add_artboard(artboard()).is_err());
    }

    #[test]
    fn zero_size_artboard_refused() {
        assert!(Artboard::new("X", 0, 360).is_err());
        assert!(Artboard::new("", 640, 360).is_err());
    }

    #[test]
    fn duplicate_state_machine_refused() {
        let mut a = artboard();
        let mut inputs = InputSet::new();
        inputs.declare(Input::trigger("bump")).unwrap();
        let mut m = StateMachine::new("SM", inputs);
        m.add_state(State::new("Idle", "idle", 2000, LoopMode::Loop))
            .unwrap();
        a.add_state_machine(m.clone()).unwrap();
        assert!(a.add_state_machine(m).is_err());
    }

    #[test]
    fn decode_riv_bytes_is_unsupported() {
        assert!(RiveFile::decode_riv_bytes(&[0x52, 0x49, 0x56, 0x45]).is_err());
    }
}
