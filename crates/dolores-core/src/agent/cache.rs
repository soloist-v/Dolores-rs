use crate::Result;
use rig_core::agent::Text;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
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
    next_seq: AtomicU64,
    notify: Notify,
    capacity: usize,
    cache: Mutex<VecDeque<StreamContent>>,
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
            next_seq: AtomicU64::new(0),
            notify: Notify::new(),
            capacity,
            cache: Mutex::new(VecDeque::with_capacity(capacity)),
        }
    }
    pub(super) async fn clear(&self) {
        let mut cache = self.cache.lock().await;
        cache.clear();
        self.notify.notify_waiters();
    }

    pub(super) async fn push(&self, message: StreamContent) {
        self.next_seq.fetch_add(1, Ordering::AcqRel);
        if self.capacity > 0 {
            let mut cache = self.cache.lock().await;
            if cache.len() == self.capacity {
                cache.pop_front();
            }
            cache.push_back(message);
        }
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
        let current = self.next_seq.load(Ordering::Acquire);
        let cache = self.cache.lock().await;
        let first_seq = current.saturating_sub(cache.len() as u64);
        let begin = cursor.unwrap_or(first_seq).clamp(first_seq, current);
        let skip = begin.saturating_sub(first_seq) as usize;
        let data = cache.iter().skip(skip).cloned().collect();
        Ok((current, data))
    }
}
