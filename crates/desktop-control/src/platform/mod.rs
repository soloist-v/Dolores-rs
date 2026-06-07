#[cfg(windows)]
mod windows;

#[cfg(not(windows))]
mod unsupported;

#[cfg(windows)]
pub use self::windows::*;

#[cfg(not(windows))]
pub use unsupported::*;
