use serde_json::{Value, json};
use std::collections::VecDeque;

const CAPACITY: usize = 1000;
const BYTE_LIMIT: usize = 2 * 1024 * 1024;
const EVENT_LIMIT: usize = 64 * 1024;

#[derive(Default)]
pub(crate) struct EventLog {
    entries: VecDeque<(Value, usize)>,
    bytes: usize,
    dropped: usize,
}

impl EventLog {
    pub fn push(&mut self, mut event: Value) {
        let encoded = event.to_string();
        if encoded.len() > EVENT_LIMIT {
            let end = encoded.floor_char_boundary(EVENT_LIMIT);
            event = json!({
                "method": event["method"],
                "params": {
                    "context": event["params"]["context"],
                    "source": {"context": event["params"]["source"]["context"]},
                    "request": {"request": event["params"]["request"]["request"]}
                },
                "truncated": true,
                "preview": &encoded[..end]
            });
        }
        let bytes = event.to_string().len();
        while !self.entries.is_empty()
            && (self.entries.len() >= CAPACITY || self.bytes + bytes > BYTE_LIMIT)
        {
            self.bytes -= self.entries.pop_front().unwrap().1;
            self.dropped += 1;
        }
        self.bytes += bytes;
        self.entries.push_back((event, bytes));
    }

    pub fn clear(&mut self, context: &str) {
        self.entries.retain(|(event, bytes)| {
            let retain = !matches_context(event, context);
            if !retain {
                self.bytes -= bytes;
            }
            retain
        });
    }

    pub fn read(&self, context: &str, limit: usize) -> Value {
        let mut entries = self
            .entries
            .iter()
            .rev()
            .filter(|(event, _)| matches_context(event, context))
            .take(limit + 1)
            .map(|(event, _)| event.clone())
            .collect::<Vec<_>>();
        let truncated = entries.len() > limit
            || self.dropped > 0
            || entries.iter().any(|event| event["truncated"] == true);
        entries.truncate(limit);
        entries.reverse();
        json!({"entries": entries, "truncated": truncated, "dropped": self.dropped, "capacity": CAPACITY})
    }
}

fn matches_context(event: &Value, context: &str) -> bool {
    event["params"]["context"] == context || event["params"]["source"]["context"] == context
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_memory_and_preserves_context_when_truncating_unicode_logs() {
        let mut logs = EventLog::default();
        for index in 0..1100 {
            logs.push(json!({"method":"log.entryAdded","params":{"source":{"context":"a"},"text":"文".repeat(30000),"index":index}}));
        }
        assert!(logs.bytes <= BYTE_LIMIT);
        let result = logs.read("a", 5);
        assert_eq!(result["entries"].as_array().unwrap().len(), 5);
        assert_eq!(result["truncated"], true);
        assert!(result["dropped"].as_u64().unwrap() > 0);
        logs.push(json!({"params":{"context":"b"}}));
        logs.clear("a");
        assert!(logs.read("a", 5)["entries"].as_array().unwrap().is_empty());
        assert_eq!(logs.read("b", 5)["entries"].as_array().unwrap().len(), 1);
    }
}
