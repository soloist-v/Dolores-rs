//! Read model exports for the per-session conversation log.
pub use crate::storage::conversation::records::{ConversationData, MessageType};
pub use crate::storage::conversation::schema::messages_schema_sql;
pub const MESSAGES_TABLE_NAME: &str = "messages";
