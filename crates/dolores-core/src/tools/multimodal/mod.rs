pub(crate) mod attachment;
mod reveal_image;
mod view_image;

use crate::context::AgentContext;
use crate::tools::ToolSpec;
use parking_lot::Mutex;
use std::sync::Arc;

pub(crate) fn create_multimodal_context_tools(context: Arc<Mutex<AgentContext>>) -> Vec<ToolSpec> {
    vec![view_image::make(), reveal_image::reveal_image_tool(context)]
}
