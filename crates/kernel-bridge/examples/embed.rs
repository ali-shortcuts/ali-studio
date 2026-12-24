//! Minimal embedding: register a section, negotiate, run lifecycle,
//! call a tool, stop. Run: `cargo run -p kernel-bridge --example embed`

use kernel_bridge::*;
use serde_json::json;

struct EchoSection {
    guard: LifecycleGuard,
}

impl Lifecycle for EchoSection {
    fn state(&self) -> LifecycleState {
        self.guard.state()
    }
    fn init(&mut self, _config: &InitConfig) -> BridgeResult<()> {
        self.guard.init()
    }
    fn start(&mut self) -> BridgeResult<()> {
        self.guard.start()
    }
    fn stop(&mut self) -> BridgeResult<()> {
        self.guard.stop()
    }
}

impl SectionProvider for EchoSection {
    fn descriptor(&self) -> SectionDescriptor {
        SectionDescriptor {
            id: "echo".into(),
            name: "Echo".into(),
            description: "Example section".into(),
            capabilities: [caps::section("echo")].into_iter().collect(),
        }
    }
    fn tools(&self) -> Vec<ToolDescriptor> {
        vec![ToolDescriptor {
            name: "echo.say".into(),
            section: "echo".into(),
            description: "Echo the text back".into(),
            input_schema: json!({"type":"object","properties":{"text":{"type":"string"}},
                                 "required":["text"]}),
            side_effecting: false,
        }]
    }
    fn call_tool(&mut self, call: &ToolCall, ctx: &mut dyn CallContext) -> BridgeResult<ToolResult> {
        self.guard.require_running("echo.say")?;
        let text = call.arguments["text"].as_str().unwrap_or_default();
        ctx.emit(KernelEvent {
            topic: "section.echo.said".into(),
            section: "echo".into(),
            payload: json!({"text": text}),
            at_ms: 0,
        });
        Ok(ToolResult::ok(json!({"echo": text})))
    }
}

fn main() -> BridgeResult<()> {
    let mut host = KernelHost::new();
    host.register(Box::new(EchoSection { guard: LifecycleGuard::new() }))?;

    // The future kernel negotiates before it drives anything.
    let negotiated = negotiate(
        &host.offer(),
        &CapabilityRequest {
            api: API_VERSION,
            required: [caps::tools_call(), caps::section("echo")].into_iter().collect(),
            optional: [caps::memory_search()].into_iter().collect(),
        },
    )?;
    println!("negotiated api {} granted {:?}", negotiated.api, negotiated.granted);
    println!("missing optional (feature stays off): {:?}", negotiated.missing_optional);

    host.init(&InitConfig::default())?;
    host.start()?;
    println!("health: {:?}", host.health().status);

    let mut ctx = CollectingContext::default();
    let result = host.call_tool(
        &ToolCall { name: "echo.say".into(), arguments: json!({"text": "hello kernel"}), call_id: None },
        &mut ctx,
    )?;
    println!("tool result: {}", result.content);
    println!("events emitted: {}", ctx.events.len());

    host.stop()?;
    println!("stopped cleanly, state {:?}", host.state());
    Ok(())
}
