//! `KernelHost`: the embeddable registry both sides meet at.
//!
//! Ali Studio registers its sections here; the Living Kernel (later)
//! negotiates capabilities against the host's offer and drives tools
//! through it. The host owns lifecycle ordering: sections init/start
//! in registration order and stop in reverse order; a failing section
//! stops the ones already started instead of leaving a half-up host.

use crate::capability::{caps, Capability, CapabilityOffer};
use crate::error::{BridgeError, BridgeResult};
use crate::lifecycle::{Health, InitConfig, Lifecycle, LifecycleGuard, LifecycleState};
use crate::traits::{CallContext, SectionProvider};
use crate::types::{SectionDescriptor, ToolCall, ToolDescriptor, ToolResult};
use crate::version::API_VERSION;
use std::collections::BTreeSet;

pub struct KernelHost {
    guard: LifecycleGuard,
    sections: Vec<Box<dyn SectionProvider>>,
}

impl Default for KernelHost {
    fn default() -> Self {
        Self::new()
    }
}

impl KernelHost {
    pub fn new() -> Self {
        Self { guard: LifecycleGuard::new(), sections: Vec::new() }
    }

    /// Register a section. Only before `init`; duplicate section ids
    /// and duplicate tool names across sections are rejected here so
    /// routing is never ambiguous.
    pub fn register(&mut self, section: Box<dyn SectionProvider>) -> BridgeResult<()> {
        if self.guard.state() != LifecycleState::Uninitialized
            && self.guard.state() != LifecycleState::Stopped
        {
            return Err(BridgeError::invalid_state("register sections before init"));
        }
        let desc = section.descriptor();
        if !desc.id.is_valid() {
            return Err(BridgeError::invalid_input(format!("invalid section id: {}", desc.id)));
        }
        if self.sections.iter().any(|s| s.descriptor().id == desc.id) {
            return Err(BridgeError::invalid_input(format!("duplicate section: {}", desc.id)));
        }
        let existing: BTreeSet<String> =
            self.sections.iter().flat_map(|s| s.tools()).map(|t| t.name).collect();
        for tool in section.tools() {
            if existing.contains(&tool.name) {
                return Err(BridgeError::invalid_input(format!(
                    "duplicate tool name across sections: {}",
                    tool.name
                )));
            }
            if tool.section != desc.id {
                return Err(BridgeError::invalid_input(format!(
                    "tool {} claims section {} but is registered under {}",
                    tool.name, tool.section, desc.id
                )));
            }
        }
        self.sections.push(section);
        Ok(())
    }

    pub fn sections(&self) -> Vec<SectionDescriptor> {
        self.sections.iter().map(|s| s.descriptor()).collect()
    }

    pub fn tools(&self) -> Vec<ToolDescriptor> {
        let mut tools: Vec<_> = self.sections.iter().flat_map(|s| s.tools()).collect();
        tools.sort_by(|a, b| a.name.cmp(&b.name));
        tools
    }

    /// Capability offer for negotiation: bridge basics plus every
    /// section's declared capabilities and `section.<id>`.
    pub fn offer(&self) -> CapabilityOffer {
        let mut capabilities: BTreeSet<Capability> = [
            caps::tools_call(),
            caps::tools_list(),
            caps::monitor_report(),
            caps::events_publish(),
        ]
        .into_iter()
        .collect();
        for s in &self.sections {
            let d = s.descriptor();
            capabilities.insert(caps::section(d.id.as_str()));
            capabilities.extend(d.capabilities);
        }
        CapabilityOffer { api: API_VERSION, capabilities }
    }

    pub fn call_tool(
        &mut self,
        call: &ToolCall,
        ctx: &mut dyn CallContext,
    ) -> BridgeResult<ToolResult> {
        self.guard.require_running("tools/call")?;
        for section in &mut self.sections {
            if section.tools().iter().any(|t| t.name == call.name) {
                return section.call_tool(call, ctx);
            }
        }
        Err(BridgeError::not_found("tool", &call.name))
    }
}

impl Lifecycle for KernelHost {
    fn state(&self) -> LifecycleState {
        self.guard.state()
    }

    fn init(&mut self, config: &InitConfig) -> BridgeResult<()> {
        self.guard.init()?;
        for section in &mut self.sections {
            if let Err(e) = section.init(config) {
                self.guard.fail();
                return Err(e);
            }
        }
        Ok(())
    }

    fn start(&mut self) -> BridgeResult<()> {
        self.guard.start()?;
        let mut started = 0usize;
        for section in &mut self.sections {
            if let Err(e) = section.start() {
                // Roll back: stop what already started, fail closed.
                for s in self.sections[..started].iter_mut().rev() {
                    let _ = s.stop();
                }
                self.guard.fail();
                return Err(e);
            }
            started += 1;
        }
        Ok(())
    }

    fn stop(&mut self) -> BridgeResult<()> {
        self.guard.stop()?;
        let mut first_err = None;
        for section in self.sections.iter_mut().rev() {
            if let Err(e) = section.stop() {
                first_err.get_or_insert(e);
            }
        }
        match first_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    fn health(&self) -> Health {
        let parts: Vec<Health> = self.sections.iter().map(|s| s.health()).collect();
        Health::worst(parts.iter(), self.guard.state())
    }
}

