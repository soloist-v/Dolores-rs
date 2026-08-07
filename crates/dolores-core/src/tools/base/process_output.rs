use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct ProcessOutput {
    pub ok: bool,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub wall_time_ms: u64,
    pub stdout: OutputExcerpt,
    pub stderr: OutputExcerpt,
}

#[derive(Debug, Serialize)]
pub struct OutputExcerpt {
    pub content: String,
    pub total_bytes: u64,
    pub start_offset: u64,
    pub end_offset: u64,
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

pub struct ExcerptBuffer {
    limit: usize,
    head: Vec<u8>,
    tail: Vec<u8>,
    total: u64,
}

impl ExcerptBuffer {
    pub fn new(limit: usize) -> Self {
        Self {
            limit,
            head: Vec::with_capacity(limit.div_ceil(2)),
            tail: Vec::with_capacity(limit / 2),
            total: 0,
        }
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.total = self.total.saturating_add(bytes.len() as u64);
        if self.limit == 0 {
            return;
        }
        let head_limit = self.limit.div_ceil(2);
        let tail_limit = self.limit - head_limit;
        let head_remaining = head_limit.saturating_sub(self.head.len());
        let head_count = head_remaining.min(bytes.len());
        self.head.extend_from_slice(&bytes[..head_count]);
        if tail_limit == 0 {
            return;
        }
        let remainder = &bytes[head_count..];
        if remainder.len() >= tail_limit {
            self.tail.clear();
            self.tail
                .extend_from_slice(&remainder[remainder.len() - tail_limit..]);
        } else if !remainder.is_empty() {
            let overflow = self
                .tail
                .len()
                .saturating_add(remainder.len())
                .saturating_sub(tail_limit);
            if overflow > 0 {
                self.tail.drain(..overflow);
            }
            self.tail.extend_from_slice(remainder);
        }
    }

    pub fn finish(self, path: String) -> OutputExcerpt {
        let kept = self.head.len() + self.tail.len();
        let truncated = self.total > kept as u64;
        let content = if truncated {
            let omitted = self.total.saturating_sub(kept as u64);
            format!(
                "{}\n... {omitted} bytes omitted ...\n{}",
                String::from_utf8_lossy(&self.head),
                String::from_utf8_lossy(&self.tail),
            )
        } else {
            let mut bytes = self.head;
            bytes.extend_from_slice(&self.tail);
            String::from_utf8_lossy(&bytes).into_owned()
        };
        OutputExcerpt {
            content,
            total_bytes: self.total,
            start_offset: 0,
            end_offset: self.total,
            truncated,
            path: truncated.then_some(path),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excerpt_keeps_head_and_tail_with_byte_accounting() {
        let mut excerpt = ExcerptBuffer::new(8);
        excerpt.push(b"abcd");
        excerpt.push(b"efghijkl");
        let output = excerpt.finish("output.log".to_string());
        assert_eq!(output.total_bytes, 12);
        assert!(output.truncated);
        assert!(output.content.starts_with("abcd"));
        assert!(output.content.ends_with("ijkl"));
        assert_eq!(output.path.as_deref(), Some("output.log"));
    }

    #[test]
    fn complete_excerpt_omits_its_redundant_artifact_path() {
        let mut excerpt = ExcerptBuffer::new(8);
        excerpt.push(b"abcd");

        let output = excerpt.finish("output.log".to_string());
        let serialized = serde_json::to_value(&output).unwrap();

        assert!(!output.truncated);
        assert_eq!(output.path, None);
        assert!(!serialized.as_object().unwrap().contains_key("path"));
    }
}
