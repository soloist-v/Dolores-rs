use crate::service::event::DataChangedEvent;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ServiceNotification {
    DataChanged(DataChangedEvent),
}

pub type ServiceNotificationSender = tokio::sync::broadcast::Sender<ServiceNotification>;
pub type ServiceNotificationReceiver = tokio::sync::broadcast::Receiver<ServiceNotification>;

static SERVICE_NOTIFICATION: LazyLock<(ServiceNotificationSender, ServiceNotificationReceiver)> =
    LazyLock::new(|| tokio::sync::broadcast::channel(512));

pub fn service_notify(event: ServiceNotification) {
    if let Err(e) = SERVICE_NOTIFICATION.0.send(event) {
        crate::error!("failed to send service notification: {e:#}");
    }
}

pub fn subscribe_service_notify() -> ServiceNotificationReceiver {
    SERVICE_NOTIFICATION.0.subscribe()
}

impl ServiceNotification {
    pub fn session_changed(id: &str) -> ServiceNotification {
        ServiceNotification::DataChanged(DataChangedEvent::Session { id: id.to_string() })
    }

    pub fn conversation_changed(id: i64, session_id: &str) -> ServiceNotification {
        ServiceNotification::DataChanged(DataChangedEvent::Conversation {
            id,
            session_id: session_id.to_string(),
        })
    }

    pub fn conversation_delta_changed(session_id: &str) -> ServiceNotification {
        ServiceNotification::DataChanged(DataChangedEvent::ConversationDelta {
            session_id: session_id.to_string(),
        })
    }

    pub fn stream_finalized(session_id: &str) -> ServiceNotification {
        ServiceNotification::DataChanged(DataChangedEvent::StreamFinalized {
            session_id: session_id.to_string(),
        })
    }
}
