//! State-machine inputs: the three input kinds Rive exposes.
//!
//! Legacy Inputs system (deprecated in favour of Data Binding, but still
//! the shape every runtime exposes): Trigger (fire-once), Number
//! (continuous value), Boolean (on/off). A trigger has no stored value —
//! it is fired, then consumed by the next `advance`.


use crate::driver_common::DriverError;
use crate::rust_form::Result;
/// The three Rive input kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputKind {
    Trigger,
    Number,
    Boolean,
}

/// A value an input can hold. Triggers hold no value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum InputValue {
    Number(f64),
    Boolean(bool),
}

/// One declared input of a state machine, by name.
#[derive(Debug, Clone, PartialEq)]
pub struct Input {
    pub name: String,
    pub kind: InputKind,
    /// Current value. `None` for a trigger that has not been fired, and
    /// for a trigger after its fire has been consumed.
    pub value: Option<InputValue>,
    /// A fired trigger waits here until the next advance consumes it.
    pub fired: bool,
}

impl Input {
    pub fn trigger(name: &str) -> Self {
        Self {
            name: name.to_string(),
            kind: InputKind::Trigger,
            value: None,
            fired: false,
        }
    }

    pub fn number(name: &str, initial: f64) -> Result<Self> {
        if !initial.is_finite() {
            return Err(DriverError::Input(format!(
                "number input {name} initial value {initial} is not finite"
            )));
        }
        Self::number_unchecked(name, initial)
    }

    fn number_unchecked(name: &str, initial: f64) -> Result<Self> {
        Ok(Self {
            name: name.to_string(),
            kind: InputKind::Number,
            value: Some(InputValue::Number(initial)),
            fired: false,
        })
    }

    pub fn boolean(name: &str, initial: bool) -> Self {
        Self {
            name: name.to_string(),
            kind: InputKind::Boolean,
            value: Some(InputValue::Boolean(initial)),
            fired: false,
        }
    }

    /// Set a number or boolean value. Setting a trigger is an error —
    /// triggers are fired, never set.
    pub fn set(&mut self, value: InputValue) -> Result<()> {
        match (self.kind, value) {
            (InputKind::Number, InputValue::Number(v)) => {
                if !v.is_finite() {
                    return Err(DriverError::Input(format!(
                        "number input {} set to non-finite {v}",
                        self.name
                    )));
                }
                self.value = Some(InputValue::Number(v));
                Ok(())
            }
            (InputKind::Boolean, InputValue::Boolean(b)) => {
                self.value = Some(InputValue::Boolean(b));
                Ok(())
            }
            (InputKind::Trigger, _) => Err(DriverError::Input(format!(
                "trigger input {} cannot be set; fire it instead",
                self.name
            ))),
            (kind, value) => Err(DriverError::Input(format!(
                "input {} is {kind:?} but got value {value:?}",
                self.name
            ))),
        }
    }

    /// Fire a trigger. Firing anything else is an error.
    pub fn fire(&mut self) -> Result<()> {
        if self.kind != InputKind::Trigger {
            return Err(DriverError::Input(format!(
                "input {} is {:?}, only triggers can be fired",
                self.name, self.kind
            )));
        }
        self.fired = true;
        Ok(())
    }

    /// Consume a pending fire. Returns true if a fire was pending.
    pub fn take_fire(&mut self) -> bool {
        let was = self.fired;
        self.fired = false;
        was
    }

    pub fn number_value(&self) -> Option<f64> {
        match self.value {
            Some(InputValue::Number(v)) => Some(v),
            _ => None,
        }
    }

    pub fn boolean_value(&self) -> Option<bool> {
        match self.value {
            Some(InputValue::Boolean(b)) => Some(b),
            _ => None,
        }
    }
}

/// The declared input set of one state machine, looked up by name.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InputSet {
    inputs: Vec<Input>,
}

impl InputSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn declare(&mut self, input: Input) -> Result<()> {
        if self.inputs.iter().any(|i| i.name == input.name) {
            return Err(DriverError::Input(format!(
                "duplicate input name {}",
                input.name
            )));
        }
        self.inputs.push(input);
        Ok(())
    }

    pub fn get(&self, name: &str) -> Option<&Input> {
        self.inputs.iter().find(|i| i.name == name)
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut Input> {
        self.inputs.iter_mut().find(|i| i.name == name)
    }

    pub fn set(&mut self, name: &str, value: InputValue) -> Result<()> {
        match self.get_mut(name) {
            Some(input) => input.set(value),
            None => Err(DriverError::Input(format!("unknown input {name}"))),
        }
    }

    pub fn fire(&mut self, name: &str) -> Result<()> {
        match self.get_mut(name) {
            Some(input) => input.fire(),
            None => Err(DriverError::Input(format!("unknown input {name}"))),
        }
    }

    /// Consume all pending trigger fires. Returns the names that fired.
    pub fn take_fires(&mut self) -> Vec<String> {
        let mut fired = Vec::new();
        for input in self.inputs.iter_mut() {
            if input.take_fire() {
                fired.push(input.name.clone());
            }
        }
        fired
    }

    pub fn names(&self) -> Vec<&str> {
        self.inputs.iter().map(|i| i.name.as_str()).collect()
    }

    pub fn len(&self) -> usize {
        self.inputs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.inputs.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trigger_fire_and_consume() {
        let mut set = InputSet::new();
        set.declare(Input::trigger("bump")).unwrap();
        set.declare(Input::number("progress", 0.0).unwrap()).unwrap();
        set.declare(Input::boolean("hovered", false)).unwrap();
        assert_eq!(set.take_fires(), Vec::<String>::new());
        set.fire("bump").unwrap();
        assert_eq!(set.take_fires(), vec!["bump".to_string()]);
        assert_eq!(set.take_fires(), Vec::<String>::new());
    }

    #[test]
    fn set_wrong_kind_is_input_error() {
        let mut set = InputSet::new();
        set.declare(Input::boolean("hovered", false)).unwrap();
        assert!(set.set("hovered", InputValue::Number(1.0)).is_err());
        assert!(set.fire("hovered").is_err());
        assert!(set.set("nope", InputValue::Boolean(true)).is_err());
    }

    #[test]
    fn trigger_cannot_be_set() {
        let mut input = Input::trigger("bump");
        assert!(input.set(InputValue::Boolean(true)).is_err());
        assert!(input.fire().is_ok());
    }

    #[test]
    fn duplicate_name_refused() {
        let mut set = InputSet::new();
        set.declare(Input::boolean("hovered", false)).unwrap();
        assert!(set.declare(Input::boolean("hovered", true)).is_err());
    }

    #[test]
    fn non_finite_number_refused() {
        assert!(Input::number("x", f64::NAN).is_err());
        let mut input = Input::number("x", 0.0).unwrap();
        assert!(input.set(InputValue::Number(f64::INFINITY)).is_err());
    }
}
