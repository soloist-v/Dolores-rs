pub(crate) mod attachment;
mod reveal_image;
mod view_image;

use crate::tools::ToolSpec;

pub(crate) fn create_multimodal_context_tools() -> Vec<ToolSpec> {
    vec![
        view_image::make(), /*reveal_image::reveal_image_tool()*/
    ]
}
