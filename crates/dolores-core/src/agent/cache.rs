use crate::Result;
use rig_core::message::Message;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::{Mutex, Notify, futures::Notified};

pub struct StreamCache {
    next_seq: AtomicU64,
    notify: Notify,
    capacity: usize,
    cache: Mutex<VecDeque<Message>>,
}

pub struct Subscription<'a> {
    cache: &'a StreamCache,
    pub cursor: u64,
    pub data: Vec<Message>,
    notified: Notified<'a>,
}

impl<'a> Subscription<'a> {
    pub async fn next(self) -> Result<Subscription<'a>> {
        self.notified.await;
        self.cache.subscribe(Some(self.cursor)).await
    }
}

impl StreamCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            next_seq: AtomicU64::new(0),
            notify: Notify::new(),
            capacity,
            cache: Mutex::new(VecDeque::with_capacity(capacity)),
        }
    }

    pub async fn push(&self, message: Message) -> Result<()> {
        self.next_seq.fetch_add(1, Ordering::AcqRel);

        if self.capacity > 0 {
            let mut cache = self.cache.lock().await;
            if cache.len() == self.capacity {
                cache.pop_front();
            }
            cache.push_back(message);
        }

        self.notify.notify_waiters();

        Ok(())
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

    pub async fn get_data(&self, cursor: Option<u64>) -> Result<(u64, Vec<Message>)> {
        let current = self.next_seq.load(Ordering::Acquire);
        let cache = self.cache.lock().await;
        let first_seq = current.saturating_sub(cache.len() as u64);
        let begin = cursor.unwrap_or(first_seq).clamp(first_seq, current);
        let skip = begin.saturating_sub(first_seq) as usize;
        let data = cache.iter().skip(skip).cloned().collect();

        Ok((current, data))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rig_core::OneOrMany;
    use rig_core::message::UserContent;

    fn user_message(text: &str) -> Message {
        Message::User {
            content: OneOrMany::one(UserContent::text(text.to_string())),
        }
    }

    #[tokio::test]
    async fn keeps_only_latest_messages_within_capacity() {
        let cache = StreamCache::new(2);
        cache.push(user_message("one")).await.unwrap();
        cache.push(user_message("two")).await.unwrap();
        cache.push(user_message("three")).await.unwrap();

        let (_, data) = cache.get_data(None).await.unwrap();
        assert_eq!(data.len(), 2);
        assert_eq!(data, vec![user_message("two"), user_message("three")]);
    }

    #[tokio::test]
    async fn cursor_reads_incremental_messages() {
        let cache = StreamCache::new(8);
        cache.push(user_message("one")).await.unwrap();
        let sub = cache.subscribe(None).await.unwrap();
        assert_eq!(sub.cursor, 1);
        assert_eq!(sub.data, vec![user_message("one")]);

        cache.push(user_message("two")).await.unwrap();
        let sub = sub.next().await.unwrap();
        assert_eq!(sub.cursor, 2);
        assert_eq!(sub.data, vec![user_message("two")]);
    }

    #[tokio::test]
    async fn zero_capacity_notifies_without_replay() {
        let cache = StreamCache::new(0);
        cache.push(user_message("one")).await.unwrap();

        let (_, data) = cache.get_data(None).await.unwrap();
        assert!(data.is_empty());
    }
}
