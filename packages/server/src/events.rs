use serde_json::{Value, json};
use tokio::sync::broadcast;

const EVENT_BUFFER: usize = 4096;

/// Fan-out bus for the `/event` SSE stream.
#[derive(Clone)]
pub struct EventBus {
    sender: broadcast::Sender<Value>,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl EventBus {
    pub fn new() -> Self {
        let (sender, _receiver) = broadcast::channel(EVENT_BUFFER);
        Self { sender }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.sender.subscribe()
    }

    pub fn publish(&self, event_type: &str, properties: Value) {
        self.publish_value(json!({ "type": event_type, "properties": properties }));
    }

    pub fn publish_value(&self, event: Value) {
        // No subscribers yet is a normal condition (server just started).
        let _ = self.sender.send(event);
    }
}
