pub mod attachment;
mod view_image;

pub fn create_multimodal_context_tools() -> Vec<crate::tools::Tool> {
    vec![view_image::make()]
}
