//! The versioned trait surface (API v1.0).
//!
//! All traits are synchronous and object-safe: an embedder can hold
//! `Box<dyn ToolProvider>` etc. without an async runtime. Async hosts
//! (the future kernel included) can run these on a blocking pool or
//! wrap them; the contract deliberately does not pick a runtime.

use crate::error::BridgeResult;
use crate::lifecycle::Lifecycle;
use crate::types::*;
use serde::{Deserialize, Serialize};

/// Context available to a tool/agent while it runs. Implemented by the
/// host; tools must report through it instead of writing their own
/// side channels, so monitoring stays unified.
pub trait CallContext {
    fn emit(&mut self, event: KernelEvent);
    fn report(&mut self, event: MonitorEvent);
    /// Correlation id of the current call, when the caller supplied one.
    fn call_id(&self) -> Option<&str> {
        None
    }
}

/// Cap for the reference in-memory sinks below: they keep the newest
/// events and drop the oldest, so a long-running embedding cannot
/// grow them without bound.
pub const MAX_REFERENCE_EVENTS: usize = 1000;

fn push_bounded<T>(vec: &mut Vec<T>, item: T) {
    if vec.len() >= MAX_REFERENCE_EVENTS {
        vec.drain(0..=vec.len() - MAX_REFERENCE_EVENTS);
    }
    vec.push(item);
}

/// A no-op context for tests and simple embeddings. Events are kept in
/// vectors so callers can assert on them (newest
/// [`MAX_REFERENCE_EVENTS`] of each kind).
#[derive(Debug, Default)]
pub struct CollectingContext {
    pub events: Vec<KernelEvent>,
    pub monitor: Vec<MonitorEvent>,
    pub call_id: Option<String>,
}
impl CallContext for CollectingContext {
    fn emit(&mut self, event: KernelEvent) {
        push_bounded(&mut self.events, event);
    }
    fn report(&mut self, event: MonitorEvent) {
        push_bounded(&mut self.monitor, event);
    }
    fn call_id(&self) -> Option<&str> {
        self.call_id.as_deref()
    }
}

pub trait ToolProvider: Send {
    fn descriptor(&self) -> ToolDescriptor;
    fn call(&mut self, call: &ToolCall, ctx: &mut dyn CallContext) -> BridgeResult<ToolResult>;
}

/// A whole section of the product (media, telegram, news, ...) as the
/// kernel sees it: a descriptor, its tools, and a lifecycle.
pub trait SectionProvider: Lifecycle + Send {
    fn descriptor(&self) -> SectionDescriptor;
    fn tools(&self) -> Vec<ToolDescriptor>;
    fn call_tool(
        &mut self,
        call: &ToolCall,
        ctx: &mut dyn CallContext,
    ) -> BridgeResult<ToolResult>;
}

pub trait AgentBackend: Lifecycle + Send {
    fn descriptor(&self) -> AgentDescriptor;
    fn execute(
        &mut self,
        request: &AgentRequest,
        ctx: &mut dyn CallContext,
    ) -> BridgeResult<AgentResponse>;
}

pub trait MemoryStore: Send {
    fn put(&mut self, record: MemoryRecord) -> BridgeResult<()>;
    fn get(&self, namespace: &str, id: &str) -> BridgeResult<Option<MemoryRecord>>;
    fn search(&self, query: &MemoryQuery) -> BridgeResult<Vec<MemoryRecord>>;
    fn delete(&mut self, namespace: &str, id: &str) -> BridgeResult<bool>;
}

pub trait MonitorSink: Send {
    fn record(&mut self, event: MonitorEvent);
}

pub trait EventSink: Send {
    fn publish(&mut self, event: KernelEvent);
}

/// Reference monitor sink that keeps events in memory (tests, small
/// embeddings). Production hosts forward to the unified bug monitor.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct VecMonitorSink {
    pub events: Vec<MonitorEvent>,
}
impl MonitorSink for VecMonitorSink {
    fn record(&mut self, event: MonitorEvent) {
        push_bounded(&mut self.events, event);
    }
}

#[cfg(feature = "memory-inmemory")]
pub mod inmemory {
    use super::*;
    use std::collections::BTreeMap;

    /// Most records the reference store holds; replacing an existing
    /// record stays allowed at the cap, new ones are refused.
    pub const MAX_RECORDS: usize = 10_000;
    /// Most hits one search returns, whatever limit was asked for.
    pub const MAX_SEARCH_LIMIT: usize = 1000;

    fn validate_key(what: &str, value: &str) -> BridgeResult<()> {
        if value.trim().is_empty()
            || value.chars().count() > 128
            || value.chars().any(|c| c.is_control())
        {
            return Err(crate::error::BridgeError::invalid_input(format!(
                "memory {what} must be non-blank, at most 128 chars, no control chars"
            )));
        }
        Ok(())
    }

    /// Reference in-memory store: substring + tag search, newest first.
    /// A real kernel memory (vector/episodic) implements the same trait.
    #[derive(Debug, Default)]
    pub struct InMemoryStore {
        records: BTreeMap<(String, String), MemoryRecord>,
    }

    impl MemoryStore for InMemoryStore {
        fn put(&mut self, record: MemoryRecord) -> BridgeResult<()> {
            validate_key("namespace", &record.namespace)?;
            validate_key("id", &record.id)?;
            if record.tags.len() > 32
                || record.tags.iter().any(|t| {
                    t.trim().is_empty() || t.chars().count() > 64 || t.chars().any(|c| c.is_control())
                })
            {
                return Err(crate::error::BridgeError::invalid_input(
                    "memory tags must be at most 32 non-blank tags of at most 64 chars",
                ));
            }
            let key = (record.namespace.clone(), record.id.clone());
            if !self.records.contains_key(&key) && self.records.len() >= MAX_RECORDS {
                return Err(crate::error::BridgeError::invalid_input(
                    "in-memory store is full; use a real MemoryStore for more records",
                ));
            }
            self.records.insert(key, record);
            Ok(())
        }
        fn get(&self, namespace: &str, id: &str) -> BridgeResult<Option<MemoryRecord>> {
            validate_key("namespace", namespace)?;
            validate_key("id", id)?;
            Ok(self.records.get(&(namespace.to_string(), id.to_string())).cloned())
        }
        fn search(&self, query: &MemoryQuery) -> BridgeResult<Vec<MemoryRecord>> {
            validate_key("namespace", &query.namespace)?;
            let needle = query.text.to_lowercase();
            let mut hits: Vec<_> = self
                .records
                .values()
                .filter(|r| r.namespace == query.namespace)
                .filter(|r| needle.is_empty() || r.text.to_lowercase().contains(&needle))
                .filter(|r| query.tags.iter().all(|t| r.tags.contains(t)))
                .cloned()
                .collect();
            hits.sort_by(|a, b| b.created_ms.cmp(&a.created_ms).then(a.id.cmp(&b.id)));
            hits.truncate(query.limit.min(MAX_SEARCH_LIMIT));
            Ok(hits)
        }
        fn delete(&mut self, namespace: &str, id: &str) -> BridgeResult<bool> {
            validate_key("namespace", namespace)?;
            validate_key("id", id)?;
            Ok(self.records.remove(&(namespace.to_string(), id.to_string())).is_some())
        }
    }

    /// Minimal synchronous event bus. `published` keeps only the
    /// newest [`super::MAX_REFERENCE_EVENTS`] events.
    #[derive(Default)]
    pub struct EventBus {
        subscribers: Vec<Box<dyn FnMut(&KernelEvent) + Send>>,
        pub published: Vec<KernelEvent>,
    }
    impl EventBus {
        pub fn subscribe(&mut self, f: impl FnMut(&KernelEvent) + Send + 'static) {
            self.subscribers.push(Box::new(f));
        }
    }
    impl EventSink for EventBus {
        fn publish(&mut self, event: KernelEvent) {
            for sub in &mut self.subscribers {
                sub(&event);
            }
            super::push_bounded(&mut self.published, event);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn rec(id: &str, text: &str, at: u128) -> MemoryRecord {
            MemoryRecord {
                id: id.into(),
                namespace: "agent".into(),
                text: text.into(),
                tags: ["note".to_string()].into_iter().collect(),
                created_ms: at,
                metadata: serde_json::Value::Null,
            }
        }

        #[test]
        fn memory_round_trip_and_search() {
            let mut store = InMemoryStore::default();
            store.put(rec("1", "Fuel station prices", 10)).unwrap();
            store.put(rec("2", "Gold shop ledger", 20)).unwrap();
            assert!(store.put(rec("", "x", 0)).is_err());
            let q = MemoryQuery {
                namespace: "agent".into(),
                text: "gold".into(),
                tags: Default::default(),
                limit: 10,
            };
            let hits = store.search(&q).unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].id, "2");
            assert!(store.delete("agent", "2").unwrap());
            assert!(store.get("agent", "2").unwrap().is_none());
        }

        #[test]
        fn event_bus_delivers() {
            use std::sync::{Arc, Mutex};
            let seen = Arc::new(Mutex::new(Vec::new()));
            let mut bus = EventBus::default();
            let sink = seen.clone();
            bus.subscribe(move |e| sink.lock().unwrap().push(e.topic.clone()));
            bus.publish(KernelEvent {
                topic: "section.media.job-done".into(),
                section: "media".into(),
                payload: serde_json::Value::Null,
                at_ms: 0,
            });
            assert_eq!(seen.lock().unwrap().as_slice(), ["section.media.job-done"]);
            assert_eq!(bus.published.len(), 1);
        }
    }
}
