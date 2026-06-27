use crate::service::event::DataChangedEvent;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ServiceNotification {
    DataChanged(DataChangedEvent),
}
