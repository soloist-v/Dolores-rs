//! Browser control contracts shared by native hosts and WebAssembly extensions.
//! No network, process, browser API or application dependencies.
mod document;
mod dom;
mod locator;
mod protocol;
mod snapshot;
mod tools;

pub use dom::*;
pub use locator::LOCATOR_DESCRIPTION;
pub use protocol::*;
pub use snapshot::*;
pub use tools::*;

/// Browser API port shared by extension, BiDi and embedded WebView drivers.
pub const DOM_PORT_SCRIPT: &str = include_str!("dom-port.js");

/// Bounds for images returned by the embedded browser, before base64 encoding.
pub const SCREENSHOT_MAX_BYTES: usize = 8 * 1024 * 1024;
pub const SCREENSHOT_MAX_PIXELS: u64 = 16_000_000;
