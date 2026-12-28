//! `KernelHost`: the embeddable registry both sides meet at.
//!
//! Ali Studio registers its sections here; the Living Kernel (later)
//! negotiates capabilities against the host's offer and drives tools
//! through it. The host owns lifecycle ordering: sections init/start
//! in registration order and stop in reverse order; a failing section
//! stops the ones already started instead of leaving a half-up host.

use crate::capability::{caps, Capability, CapabilityOffer};
use crate::error::{BridgeError, BridgeResult};
use crate::lifecycle::{Health, HealthStatus, InitConfig, Lifecycle, LifecycleGuard, LifecycleState};
use crate::traits::{CallContext, SectionProvider};
use crate::types::{SectionDescriptor, ToolCall, ToolDescriptor, ToolResult};
use crate::version::API_VERSION;
use std::collections::BTreeSet;

/// A registered section plus the descriptor/tool list captured at
/// registration. The snapshot is what the host advertises and routes
/// by: a provider whose `descriptor()`/`tools()` change after
/// registration cannot rename itself, claim another section's
/// capability, or hijack another section's tool name.
struct RegisteredSection {
    provider: Box<dyn SectionProvider>,
    descriptor: SectionDescriptor,
    tools: Vec<ToolDescriptor>,
}

pub struct KernelHost {
    guard: LifecycleGuard,
    sections: Vec<RegisteredSection>,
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
        if desc.name.trim().is_empty()
            || desc.name.chars().count() > 128
            || desc.name.chars().any(|c| c.is_control())
            || desc.description.chars().count() > 4096
            || desc.description.chars().any(|c| c.is_control() && c != '\n' && c != '\t')
        {
            return Err(BridgeError::invalid_input(format!(
                "section {} has an empty, oversized or control-char name/description",
                desc.id
            )));
        }
        // An invalid capability name in the offer would be granted by
        // negotiation to any peer asking for the same string; reject
        // it at registration instead of advertising it.
        for cap in &desc.capabilities {
            if !Capability::is_valid_name(cap.as_str()) {
                return Err(BridgeError::invalid_input(format!(
                    "section {} declares invalid capability: {}",
                    desc.id, cap
                )));
            }
            // `section.<id>` is identity, not a feature: a section may
            // only declare its own, never spoof another section's.
            if cap.as_str().starts_with("section.")
                && cap.as_str() != format!("section.{}", desc.id)
            {
                return Err(BridgeError::invalid_input(format!(
                    "section {} declares another section's capability: {}",
                    desc.id, cap
                )));
            }
        }
        if self.sections.iter().any(|s| s.descriptor.id == desc.id) {
            return Err(BridgeError::invalid_input(format!("duplicate section: {}", desc.id)));
        }
        // Seed with other sections' tools and insert as we go, so a
        // duplicate *within* this section is rejected too (previously
        // only cross-section duplicates were caught and routing to
        // the shadowed tool was silently ambiguous).
        let mut seen: BTreeSet<String> =
            self.sections.iter().flat_map(|s| s.tools.iter()).map(|t| t.name.clone()).collect();
        let tools = section.tools();
        for tool in &tools {
            if tool.name.trim().is_empty()
                || tool.name.chars().any(|c| c.is_whitespace() || c.is_control())
            {
                return Err(BridgeError::invalid_input(format!(
                    "invalid tool name in section {}: {:?}",
                    desc.id, tool.name
                )));
            }
            if !seen.insert(tool.name.clone()) {
                return Err(BridgeError::invalid_input(format!(
                    "duplicate tool name: {}",
                    tool.name
                )));
            }
            if tool.section != desc.id {
                return Err(BridgeError::invalid_input(format!(
                    "tool {} claims section {} but is registered under {}",
                    tool.name, tool.section, desc.id
                )));
            }
            if tool.input_schema.get("type").and_then(|t| t.as_str()) != Some("object") {
                return Err(BridgeError::invalid_input(format!(
                    "tool {} input_schema must be a JSON Schema object",
                    tool.name
                )));
            }
            // Light schema-shape checks: a `properties` that is not an
            // object or a `required` that is not a string array would
            // be advertised to clients as-is and break their parsing.
            let bad_properties = tool
                .input_schema
                .get("properties")
                .is_some_and(|v| !v.is_object());
            let bad_required = tool.input_schema.get("required").is_some_and(|v| {
                v.as_array().is_none_or(|a| {
                    a.iter().any(|x| x.as_str().is_none_or(|t| t.trim().is_empty()))
                })
            });
            if bad_properties || bad_required {
                return Err(BridgeError::invalid_input(format!(
                    "tool {} input_schema properties/required have the wrong shape",
                    tool.name
                )));
            }
            if tool.description.chars().count() > 4096
                || tool.description.chars().any(|c| c.is_control() && c != '\n' && c != '\t')
            {
                return Err(BridgeError::invalid_input(format!(
                    "tool {} description is oversized or has control chars",
                    tool.name
                )));
            }
        }
        self.sections.push(RegisteredSection { provider: section, descriptor: desc, tools });
        Ok(())
    }

    pub fn sections(&self) -> Vec<SectionDescriptor> {
        self.sections.iter().map(|s| s.descriptor.clone()).collect()
    }

    pub fn tools(&self) -> Vec<ToolDescriptor> {
        let mut tools: Vec<_> =
            self.sections.iter().flat_map(|s| s.tools.iter().cloned()).collect();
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
            capabilities.insert(caps::section(s.descriptor.id.as_str()));
            capabilities.extend(s.descriptor.capabilities.iter().cloned());
        }
        CapabilityOffer { api: API_VERSION, capabilities }
    }

    pub fn call_tool(
        &mut self,
        call: &ToolCall,
        ctx: &mut dyn CallContext,
    ) -> BridgeResult<ToolResult> {
        self.guard.require_running("tools/call")?;
        // Direct callers get the same validation the MCP dispatcher
        // applies: a whitespace/control name, non-object arguments or
        // a control-char correlation id never reach a tool.
        if call.name.trim().is_empty()
            || call.name.chars().any(|c| c.is_whitespace() || c.is_control())
            || (!call.arguments.is_object() && !call.arguments.is_null())
            || call
                .call_id
                .as_deref()
                .is_some_and(|id| id.chars().count() > 128 || id.chars().any(|c| c.is_control()))
        {
            return Err(BridgeError::invalid_input(
                "tool call needs a clean name, object arguments and a clean call_id",
            ));
        }
        for section in &mut self.sections {
            if section.tools.iter().any(|t| t.name == call.name) {
                let mut result = section.provider.call_tool(call, ctx)?;
                // Normalize inconsistent provider results instead of
                // passing a ghost error / blank failure to the caller.
                if result.ok {
                    result.error = None;
                } else if result.error.as_deref().is_none_or(|e| e.trim().is_empty()) {
                    result.error = Some("tool failed".to_string());
                }
                return Ok(result);
            }
        }
        Err(BridgeError::not_found("tool", &call.name))
    }
}

impl KernelHost {
    /// Stop every section that is actually up (Running/Initialized),
    /// in reverse order, skipping ones already stopped. Returns the
    /// first error, if any. Used by stop() and by init/start rollback
    /// so a partial failure never leaves sections running behind a
    /// host that claims to be down (or dead).
    fn stop_up_sections(&mut self) -> Option<BridgeError> {
        let mut first_err = None;
        for section in self.sections.iter_mut().rev() {
            if matches!(
                section.provider.state(),
                LifecycleState::Running | LifecycleState::Initialized
            ) {
                match section.provider.stop() {
                    Ok(()) if section.provider.state() == LifecycleState::Stopped => {}
                    Ok(()) => {
                        // Ok but still up: claiming Stopped would let
                        // the host re-init over a running section.
                        first_err.get_or_insert_with(|| {
                            BridgeError::invalid_state(format!(
                                "section {} stop returned Ok but state is {:?}",
                                section.descriptor.id,
                                section.provider.state()
                            ))
                        });
                    }
                    Err(e) => {
                        first_err.get_or_insert(e);
                    }
                }
            }
        }
        first_err
    }
}

impl Lifecycle for KernelHost {
    fn state(&self) -> LifecycleState {
        self.guard.state()
    }

    fn init(&mut self, config: &InitConfig) -> BridgeResult<()> {
        self.guard.init()?;
        for i in 0..self.sections.len() {
            let init_result = match self.sections[i].provider.init(config) {
                Ok(()) if self.sections[i].provider.state() == LifecycleState::Initialized => {
                    Ok(())
                }
                Ok(()) => Err(BridgeError::invalid_state(format!(
                    "section {} init returned Ok but state is {:?}",
                    self.sections[i].descriptor.id,
                    self.sections[i].provider.state()
                ))),
                Err(e) => Err(e),
            };
            if let Err(e) = init_result {
                // Roll back the sections that did init (and the
                // failing one if it got that far): previously they
                // stayed Initialized behind a Failed host that could
                // neither stop nor re-init. Clean rollback lands in
                // Stopped so the caller can fix config and retry; a
                // rollback that itself fails lands in Failed, from
                // which stop() can be retried.
                match self.stop_up_sections() {
                    None => self.guard.force_state(LifecycleState::Stopped),
                    Some(_) => self.guard.fail(),
                }
                return Err(e);
            }
        }
        Ok(())
    }

    fn start(&mut self) -> BridgeResult<()> {
        self.guard.start()?;
        for i in 0..self.sections.len() {
            let start_result = match self.sections[i].provider.start() {
                Ok(()) if self.sections[i].provider.state() == LifecycleState::Running => Ok(()),
                Ok(()) => Err(BridgeError::invalid_state(format!(
                    "section {} start returned Ok but state is {:?}",
                    self.sections[i].descriptor.id,
                    self.sections[i].provider.state()
                ))),
                Err(e) => Err(e),
            };
            if let Err(e) = start_result {
                // Stop everything that is up: started sections, the
                // failing section if it reached Running before
                // erroring (it was previously left Running), and the
                // still-Initialized remainder.
                match self.stop_up_sections() {
                    None => self.guard.force_state(LifecycleState::Stopped),
                    Some(_) => self.guard.fail(),
                }
                return Err(e);
            }
        }
        Ok(())
    }

    fn stop(&mut self) -> BridgeResult<()> {
        // Failed is retryable: a previous stop/init/start rollback
        // may have left a section up, and stop() is the only way
        // down. Already-stopped sections are skipped by state.
        match self.guard.state() {
            LifecycleState::Running | LifecycleState::Initialized | LifecycleState::Failed => {}
            _ => return self.guard.stop(),
        }
        match self.stop_up_sections() {
            // Only claim Stopped once every section really stopped;
            // previously the guard transitioned first, so a failing
            // section left the host claiming Stopped (and free to
            // re-init) while it was still Running.
            None => {
                self.guard.force_state(LifecycleState::Stopped);
                Ok(())
            }
            Some(e) => {
                self.guard.fail();
                Err(e)
            }
        }
    }

    fn health(&self) -> Health {
        // Include the host's own state: worst-of-sections alone
        // reported Healthy for an unstarted/failed host with no (or
        // only healthy) sections.
        let own_status = match self.guard.state() {
            LifecycleState::Running | LifecycleState::Initialized => HealthStatus::Healthy,
            LifecycleState::Uninitialized | LifecycleState::Stopped => HealthStatus::Degraded,
            LifecycleState::Failed => HealthStatus::Unhealthy,
        };
        let own = Health { status: own_status, state: self.guard.state(), detail: String::new() };
        let parts: Vec<Health> = self.sections.iter().map(|s| s.provider.health()).collect();
        Health::worst(std::iter::once(&own).chain(parts.iter()), self.guard.state())
    }
}
