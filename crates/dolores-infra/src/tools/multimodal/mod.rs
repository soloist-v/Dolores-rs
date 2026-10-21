pub mod attachment;
mod reveal_image;
mod view_image;

pub fn create_multimodal_context_tools() -> Vec<crate::tools::Tool> {
    vec![view_image::make(), reveal_image::reveal_image_tool()]
}
