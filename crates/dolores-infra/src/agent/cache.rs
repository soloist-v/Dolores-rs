use crate::Result;
use rig_core::message::Text;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use tokio::sync::{Mutex, Notify, futures::Notified};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum StreamContent {
    Text(Text),
    ReasoningDelta {
        id: Option<String>,
        reasoning: String,
    },
}

pub struct StreamCache {
    notify: Notify,
    capacity: usize,
    state: Mutex<StreamCacheState>,
}

struct StreamCacheState {
    next_seq: u64,
    cache: VecDeque<StreamContent>,
}

pub struct Subscription<'a> {
    cache: &'a StreamCache,
    pub cursor: u64,
    pub data: Vec<StreamContent>,
    notified: Notified<'a>,
}

impl<'a> Subscription<'a> {
    pub async fn next(self) -> Result<Subscription<'a>> {
        self.notified.await;
        self.cache.subscribe(Some(self.cursor)).await
    }
}

impl StreamCache {
    pub(super) fn new(capacity: usize) -> Self {
        Self {
            notify: Notify::new(),
            capacity,
            state: Mutex::new(StreamCacheState {
                next_seq: 0,
                cache: VecDeque::with_capacity(capacity),
            }),
        }
    }
    pub(super) async fn clear(&self) {
        let mut state = self.state.lock().await;
        state.cache.clear();
        drop(state);
        self.notify.notify_waiters();
    }

    pub(super) async fn push(&self, message: StreamContent) {
        let mut state = self.state.lock().await;
        state.next_seq = state
            .next_seq
            .checked_add(1)
            .expect("stream cache sequence overflow");
        if self.capacity > 0 {
            if state.cache.len() == self.capacity {
                state.cache.pop_front();
            }
            state.cache.push_back(message);
        }
        drop(state);
        self.notify.notify_waiters();
    }

    pub async fn subscribe(&self, cursor: Option<u64>) -> Result<Subscription<'_>> {
        let notified = self.notify.notified();
        let (cursor, data) = self.get_data(cursor).await?;
        Ok(Subscription {
            cache: self,
            cursor,
            data,
            notified,
        })
    }

    pub async fn get_data(&self, cursor: Option<u64>) -> Result<(u64, Vec<StreamContent>)> {
        // The sequence and deque must be observed under the same lock. Reading
        // one before locking the other can assign an old chunk a new sequence
        // number while a push is between its sequence increment and enqueue.
        let state = self.state.lock().await;
        let current = state.next_seq;
        let first_seq = current.saturating_sub(state.cache.len() as u64);
        let begin = cursor.unwrap_or(first_seq).clamp(first_seq, current);
        let skip = begin.saturating_sub(first_seq) as usize;
        let data = state.cache.iter().skip(skip).cloned().collect();
        Ok((current, data))
    }
}

#[cfg(test)]
mod tests {
    use super::{StreamCache, StreamContent};
    use rig_core::message::Text;
    use std::sync::Arc;

    fn text(value: &str) -> StreamContent {
        StreamContent::Text(Text::new(value.to_string()))
    }

    fn text_values(chunks: Vec<StreamContent>) -> Vec<String> {
        chunks
            .into_iter()
            .map(|chunk| match chunk {
                StreamContent::Text(value) => value.text,
                StreamContent::ReasoningDelta { .. } => panic!("expected text chunk"),
            })
            .collect()
    }

    #[tokio::test]
    async fn cursor_is_the_exclusive_start_of_the_next_page() {
        let cache = StreamCache::new(8);
        cache.push(text("one")).await;

        let (cursor, chunks) = cache.get_data(None).await.unwrap();
        assert_eq!(cursor, 1);
        assert_eq!(text_values(chunks), ["one"]);

        cache.push(text("two")).await;
        let (cursor, chunks) = cache.get_data(Some(cursor)).await.unwrap();
        assert_eq!(cursor, 2);
        assert_eq!(text_values(chunks), ["two"]);

        let (same_cursor, chunks) = cache.get_data(Some(cursor)).await.unwrap();
        assert_eq!(same_cursor, cursor);
        assert!(chunks.is_empty());
    }

    #[tokio::test]
    async fn clear_preserves_the_monotonic_cursor_without_replaying_old_chunks() {
        let cache = StreamCache::new(8);
        cache.push(text("old")).await;
        let (cursor, _) = cache.get_data(None).await.unwrap();

        cache.clear().await;
        cache.push(text("new")).await;

        let (next_cursor, chunks) = cache.get_data(Some(cursor)).await.unwrap();
        assert_eq!(next_cursor, 2);
        assert_eq!(text_values(chunks), ["new"]);
    }

    #[tokio::test]
    async fn concurrent_reads_do_not_replay_consumed_chunks() {
        const CHUNK_COUNT: usize = 100;
        let cache = Arc::new(StreamCache::new(CHUNK_COUNT));
        let producer = {
            let cache = Arc::clone(&cache);
            tokio::spawn(async move {
                for index in 0..CHUNK_COUNT {
                    cache.push(text(&index.to_string())).await;
                    tokio::task::yield_now().await;
                }
            })
        };

        let mut cursor = 0;
        let mut received = Vec::new();
        while cursor < CHUNK_COUNT as u64 {
            let (next_cursor, chunks) = cache.get_data(Some(cursor)).await.unwrap();
            cursor = next_cursor;
            received.extend(text_values(chunks));
            tokio::task::yield_now().await;
        }
        producer.await.unwrap();

        let expected: Vec<String> = (0..CHUNK_COUNT).map(|index| index.to_string()).collect();
        assert_eq!(received, expected);
    }
}
