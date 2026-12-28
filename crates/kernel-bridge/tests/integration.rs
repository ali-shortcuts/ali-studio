//! End-to-end: host lifecycle, routing, duplicate rejection, rollback,
//! and the MCP dispatcher over the same host.

use kernel_bridge::mcp::{dispatch, JsonRpcRequest};
use kernel_bridge::*;
use serde_json::json;
use std::sync::{Arc, Mutex};

struct TestSection {
    id: &'static str,
    tool: &'static str,
    fail_start: bool,
    fail_init: Option<Arc<Mutex<bool>>>,
    fail_stop: Option<Arc<Mutex<bool>>>,
    extra_tools: Vec<&'static str>,
    capabilities: Vec<&'static str>,
    guard: LifecycleGuard,
    log: Arc<Mutex<Vec<String>>>,
}

impl TestSection {
    fn new(id: &'static str, tool: &'static str, log: Arc<Mutex<Vec<String>>>) -> Self {
        Self { id, tool, fail_start: false, fail_init: None, fail_stop: None, extra_tools: Vec::new(), capabilities: Vec::new(), guard: LifecycleGuard::new(), log }
    }
}

impl Lifecycle for TestSection {
    fn state(&self) -> LifecycleState {
        self.guard.state()
    }
    fn init(&mut self, _c: &InitConfig) -> BridgeResult<()> {
        self.guard.init()?;
        if self.fail_init.as_ref().is_some_and(|f| *f.lock().unwrap()) {
            return Err(BridgeError::new("TEST_INIT_FAILED", "boom"));
        }
        self.log.lock().unwrap().push(format!("init:{}", self.id));
        Ok(())
    }
    fn start(&mut self) -> BridgeResult<()> {
        self.guard.start()?;
        if self.fail_start {
            return Err(BridgeError::new("TEST_START_FAILED", "boom"));
        }
        self.log.lock().unwrap().push(format!("start:{}", self.id));
        Ok(())
    }
    fn stop(&mut self) -> BridgeResult<()> {
        if self.fail_stop.as_ref().is_some_and(|f| *f.lock().unwrap()) {
            return Err(BridgeError::new("TEST_STOP_FAILED", "boom"));
        }
        self.guard.stop()?;
        self.log.lock().unwrap().push(format!("stop:{}", self.id));
        Ok(())
    }
}

impl SectionProvider for TestSection {
    fn descriptor(&self) -> SectionDescriptor {
        SectionDescriptor {
            id: self.id.into(),
            name: self.id.into(),
            description: String::new(),
            capabilities: self.capabilities.iter().map(|c| Capability(c.to_string())).collect(),
        }
    }
    fn tools(&self) -> Vec<ToolDescriptor> {
        std::iter::once(self.tool).chain(self.extra_tools.iter().copied()).map(|name| ToolDescriptor {
            name: name.into(),
            section: self.id.into(),
            description: "test tool".into(),
            input_schema: json!({"type": "object", "properties": {}}),
            side_effecting: false,
        }).collect()
    }
    fn call_tool(&mut self, call: &ToolCall, _ctx: &mut dyn CallContext) -> BridgeResult<ToolResult> {
        Ok(ToolResult::ok(json!({"tool": call.name, "section": self.id})))
    }
}

fn host_with_two() -> (KernelHost, Arc<Mutex<Vec<String>>>) {
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut host = KernelHost::new();
    host.register(Box::new(TestSection::new("media", "media.probe", log.clone()))).unwrap();
    host.register(Box::new(TestSection::new("news", "news.fetch", log.clone()))).unwrap();
    (host, log)
}

#[test]
fn lifecycle_routing_and_reverse_stop() {
    let (mut host, log) = host_with_two();
    let mut ctx = CollectingContext::default();
    // Fail closed before start.
    let call = ToolCall { name: "media.probe".into(), arguments: json!({}), call_id: None };
    assert_eq!(host.call_tool(&call, &mut ctx).unwrap_err().code,
               "KERNEL_INVALID_LIFECYCLE_STATE");

    host.init(&InitConfig::default()).unwrap();
    host.start().unwrap();
    assert_eq!(host.health().status, HealthStatus::Healthy);
    let result = host.call_tool(&call, &mut ctx).unwrap();
    assert_eq!(result.content["section"], "media");
    let missing = ToolCall { name: "nope".into(), arguments: json!({}), call_id: None };
    assert_eq!(host.call_tool(&missing, &mut ctx).unwrap_err().code, "KERNEL_NOT_FOUND");

    host.stop().unwrap();
    assert_eq!(
        log.lock().unwrap().as_slice(),
        ["init:media", "init:news", "start:media", "start:news", "stop:news", "stop:media"]
    );
}

#[test]
fn duplicate_section_and_tool_rejected() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut host = KernelHost::new();
    host.register(Box::new(TestSection::new("media", "media.probe", log.clone()))).unwrap();
    assert!(host
        .register(Box::new(TestSection::new("media", "media.other", log.clone())))
        .is_err());
    assert!(host
        .register(Box::new(TestSection::new("news", "media.probe", log)))
        .is_err());
}

#[test]
fn failed_start_rolls_back_started_sections() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut host = KernelHost::new();
    host.register(Box::new(TestSection::new("media", "media.probe", log.clone()))).unwrap();
    let mut bad = TestSection::new("news", "news.fetch", log.clone());
    bad.fail_start = true;
    host.register(Box::new(bad)).unwrap();
    host.init(&InitConfig::default()).unwrap();
    assert!(host.start().is_err());
    assert_eq!(host.state(), LifecycleState::Stopped);
    assert_eq!(log.lock().unwrap().as_slice(),
               ["init:media", "init:news", "start:media", "stop:news", "stop:media"]);
    // Rolled back cleanly: the host can be initialised again instead
    // of being a dead Failed husk with sections left Running.
    host.init(&InitConfig::default()).unwrap();
    host.stop().unwrap();
}

#[test]
fn mcp_dispatch_round_trip() {
    let (mut host, _log) = host_with_two();
    host.init(&InitConfig::default()).unwrap();
    host.start().unwrap();
    let mut ctx = CollectingContext::default();

    let req = JsonRpcRequest::parse(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "protocolVersion":"2025-03-26","capabilities":{},
            "clientInfo":{"name":"living-kernel","version":"0.1"},
            "requiredCapabilities":["tools.call","section.media"]}}"#,
    )
    .unwrap();
    let resp = dispatch(&mut host, &req, &mut ctx).unwrap();
    let result = resp.result.unwrap();
    assert_eq!(result["bridgeApi"], "v1.0");
    assert!(result["grantedCapabilities"].as_array().unwrap().len() == 2);

    let req = JsonRpcRequest::parse(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#).unwrap();
    let resp = dispatch(&mut host, &req, &mut ctx).unwrap();
    assert_eq!(resp.result.unwrap()["tools"].as_array().unwrap().len(), 2);

    let req = JsonRpcRequest::parse(
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call",
            "params":{"name":"news.fetch","arguments":{}}}"#,
    )
    .unwrap();
    let resp = dispatch(&mut host, &req, &mut ctx).unwrap();
    let result = resp.result.unwrap();
    assert_eq!(result["isError"], false);
    assert_eq!(result["structuredContent"]["section"], "news");

    // Unknown method is a JSON-RPC error; unknown tool is a tool result.
    let req = JsonRpcRequest::parse(r#"{"jsonrpc":"2.0","id":4,"method":"nope"}"#).unwrap();
    assert_eq!(dispatch(&mut host, &req, &mut ctx).unwrap().error.unwrap().code, -32601);
    let req = JsonRpcRequest::parse(
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"ghost"}}"#,
    )
    .unwrap();
    let result = dispatch(&mut host, &req, &mut ctx).unwrap().result.unwrap();
    assert_eq!(result["isError"], true);
    assert_eq!(result["code"], "KERNEL_NOT_FOUND");

    // Notification: no response.
    let req = JsonRpcRequest::parse(
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    )
    .unwrap();
    assert!(dispatch(&mut host, &req, &mut ctx).is_none());
    host.stop().unwrap();
}

#[test]
fn duplicate_tool_within_one_section_and_invalid_descriptor_rejected() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut host = KernelHost::new();
    let mut dup = TestSection::new("media", "media.probe", log.clone());
    dup.extra_tools = vec!["media.probe"];
    assert!(host.register(Box::new(dup)).is_err(), "intra-section duplicate tool accepted");

    let mut host = KernelHost::new();
    let empty = TestSection::new("media", "", log.clone());
    assert!(host.register(Box::new(empty)).is_err(), "empty tool name accepted");

    let mut host = KernelHost::new();
    let mut bad_cap = TestSection::new("media", "media.probe", log);
    bad_cap.capabilities = vec!["Not A Capability!"];
    assert!(host.register(Box::new(bad_cap)).is_err(), "invalid capability accepted");
}

#[test]
fn failed_init_rolls_back_and_host_can_retry() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let fail = Arc::new(Mutex::new(true));
    let mut host = KernelHost::new();
    host.register(Box::new(TestSection::new("media", "media.probe", log.clone()))).unwrap();
    let mut bad = TestSection::new("news", "news.fetch", log.clone());
    bad.fail_init = Some(fail.clone());
    host.register(Box::new(bad)).unwrap();
    assert!(host.init(&InitConfig::default()).is_err());
    assert_eq!(host.state(), LifecycleState::Stopped);
    assert_eq!(log.lock().unwrap().as_slice(), ["init:media", "stop:news", "stop:media"]);
    *fail.lock().unwrap() = false;
    host.init(&InitConfig::default()).unwrap();
    host.start().unwrap();
    host.stop().unwrap();
}

#[test]
fn failed_stop_is_not_reported_stopped_and_can_retry() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let fail = Arc::new(Mutex::new(true));
    let mut host = KernelHost::new();
    let mut sec = TestSection::new("media", "media.probe", log);
    sec.fail_stop = Some(fail.clone());
    host.register(Box::new(sec)).unwrap();
    host.init(&InitConfig::default()).unwrap();
    host.start().unwrap();
    assert!(host.stop().is_err());
    assert_eq!(host.state(), LifecycleState::Failed, "host claimed Stopped while section still running");
    assert_eq!(host.health().status, HealthStatus::Unhealthy);
    // Re-init must stay blocked until the section really stops.
    assert!(host.init(&InitConfig::default()).is_err());
    *fail.lock().unwrap() = false;
    host.stop().unwrap();
    assert_eq!(host.state(), LifecycleState::Stopped);
}

#[test]
fn health_of_empty_unstarted_host_is_not_healthy() {
    let host = KernelHost::new();
    assert_eq!(host.health().status, HealthStatus::Degraded);
}
