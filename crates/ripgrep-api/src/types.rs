use std::path::Path;
use std::sync::Arc;

use bstr::BString;

/// A structured match result.
///
/// The `text` field holds the raw matched line as a [`BString`], which handles
/// arbitrary byte content (including non-UTF-8) without lossy conversion.
/// Call `.to_str()` for a checked UTF-8 view, `.to_str_lossy()` for a lossy
/// one, or `.as_bytes()` when you need the raw `&[u8]`.
///
/// The `path` field is an `Arc<Path>`, shared across all matches from the same
/// file. Cloning it is a cheap atomic increment rather than a heap allocation.
///
/// ```rust
/// use ripgrep_api::SearchBuilder;
///
/// let mut matches = SearchBuilder::new("alpha")
///     .path(".")
///     .max_count(1)
///     .build()?
///     .collect::<Vec<_>>();
///
/// let first = matches.pop().unwrap();
/// println!("{}:{}", first.path.display(), first.line.unwrap_or(0));
/// # Ok::<(), ripgrep_api::SearchError>(())
/// ```
#[derive(Debug, Clone)]
pub struct Match {
    pub path: Arc<Path>,
    pub line: Option<u64>,
    pub column: Option<usize>,
    pub text: BString,
    pub submatches: Vec<SubMatch>,
    pub context: Vec<ContextLine>,
}

#[derive(Debug, Clone)]
pub struct SubMatch {
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone)]
pub struct ContextLine {
    pub path: Arc<Path>,
    pub kind: ContextKind,
    pub line: Option<u64>,
    pub text: BString,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ContextKind {
    Before,
    After,
    Other,
}
