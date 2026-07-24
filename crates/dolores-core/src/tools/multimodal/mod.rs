pub mod attachment;
mod reveal_image;
mod view_image;

use crate::context::AgentContext;
use crate::tools::ToolHandler;
use parking_lot::Mutex;
use std::sync::Arc;

pub fn create_multimodal_context_tools(
    context: Arc<Mutex<AgentContext>>,
) -> Vec<Box<dyn ToolHandler>> {
    vec![view_image::make(), reveal_image::reveal_image_tool(context)]
}
