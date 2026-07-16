use crate::session::Session;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone)]
pub struct SessionManager {
    inner: Arc<Inner>,
}
pub struct Inner {
    sessions: parking_lot::Mutex<HashMap<String, Session>>,
}

impl SessionManager {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Inner {
                sessions: Default::default(),
            }),
        }
    }
}

impl SessionManager {
    pub fn insert(&self, id: String, sess: Session) -> Option<Session> {
        self.inner.sessions.lock().insert(id, sess)
    }

    pub fn get(&self, id: &str) -> Option<Session> {
        self.inner.sessions.lock().get(id).cloned()
    }

    pub fn remove(&self, id: &str) -> Option<Session> {
        self.inner.sessions.lock().remove(id)
    }
}
