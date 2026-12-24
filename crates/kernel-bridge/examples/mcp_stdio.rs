//! MCP over stdio lines: reads one JSON-RPC request per line on stdin,
//! writes one response per line on stdout. This is the shape a
//! separate-process Living Kernel would use.
//! Run: `cargo run -p kernel-bridge --example mcp_stdio`
//! Try: {"jsonrpc":"2.0","id":1,"method":"tools/list"}

use kernel_bridge::mcp::{dispatch, JsonRpcRequest};
use kernel_bridge::*;
use serde_json::json;
use std::io::{BufRead, Write};

struct PingSection {
    guard: LifecycleGuard,
}
impl Lifecycle for PingSection {
    fn state(&self) -> LifecycleState {
        self.guard.state()
    }
    fn init(&mut self, _c: &InitConfig) -> BridgeResult<()> {
        self.guard.init()
    }
    fn start(&mut self) -> BridgeResult<()> {
        self.guard.start()
    }
    fn stop(&mut self) -> BridgeResult<()> {
        self.guard.stop()
    }
}
impl SectionProvider for PingSection {
    fn descriptor(&self) -> SectionDescriptor {
        SectionDescriptor {
            id: "core".into(),
            name: "Core".into(),
            description: String::new(),
            capabilities: Default::default(),
        }
    }
    fn tools(&self) -> Vec<ToolDescriptor> {
        vec![ToolDescriptor {
            name: "core.ping".into(),
            section: "core".into(),
            description: "Health ping".into(),
            input_schema: json!({"type": "object", "properties": {}}),
            side_effecting: false,
        }]
    }
    fn call_tool(&mut self, _call: &ToolCall, _ctx: &mut dyn CallContext) -> BridgeResult<ToolResult> {
        Ok(ToolResult::ok(json!({"pong": true})))
    }
}

fn main() -> BridgeResult<()> {
    let mut host = KernelHost::new();
    host.register(Box::new(PingSection { guard: LifecycleGuard::new() }))?;
    host.init(&InitConfig::default())?;
    host.start()?;

    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let line = line.expect("stdin line");
        if line.trim().is_empty() {
            continue;
        }
        let mut ctx = CollectingContext::default();
        match JsonRpcRequest::parse(&line) {
            Ok(request) => {
                if let Some(response) = dispatch(&mut host, &request, &mut ctx) {
                    writeln!(stdout, "{}", response.to_json()).expect("stdout");
                    stdout.flush().expect("stdout flush");
                }
            }
            Err(e) => {
                let response = kernel_bridge::mcp::JsonRpcResponse::err(
                    kernel_bridge::mcp::RequestId::Number(0),
                    e,
                );
                writeln!(stdout, "{}", response.to_json()).expect("stdout");
                stdout.flush().expect("stdout flush");
            }
        }
    }
    host.stop()
}
