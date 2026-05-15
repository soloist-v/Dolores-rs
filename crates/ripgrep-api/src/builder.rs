use std::io::Read;
use std::path::{Path, PathBuf};

use crate::{
    config::CaseMode,
    config::Config,
    config::RegexEngine,
    engine,
    error::SearchError,
    search::Search,
    sink::MatchSink,
    types::{ContextLine, Match},
};
use grep_searcher::MmapChoice;
use ignore::{overrides::Override, types::Types};

/// Fluent builder for rg-style search configuration.
///
/// ```rust
/// use ripgrep_api::SearchBuilder;
///
/// let matches: Vec<_> = SearchBuilder::new("todo")
///     .path(".")
///     .glob("**/*.rs")
///     .smart_case()
///     .build()?
///     .collect();
/// # Ok::<(), ripgrep_api::SearchError>(())
/// ```
pub struct SearchBuilder {
    config: Config,
}

impl SearchBuilder {
    pub fn new(pattern: impl Into<String>) -> Self {
        Self { config: Config::new(pattern.into()) }
    }

    #[must_use]
    pub fn path(mut self, path: impl AsRef<Path>) -> Self {
        self.config.paths = vec![path.as_ref().to_path_buf()];
        self
    }

    #[must_use]
    pub fn paths<I, P>(mut self, paths: I) -> Self
    where
        I: IntoIterator<Item = P>,
        P: AsRef<Path>,
    {
        let collected: Vec<PathBuf> = paths.into_iter().map(|p| p.as_ref().to_path_buf()).collect();
        if !collected.is_empty() {
            self.config.paths = collected;
        }
        self
    }

    /// # Errors
    ///
    /// Returns an error if the pattern is invalid.
    pub fn build(self) -> Result<Search, SearchError> {
        Search::from_config(&self.config)
    }

    /// # Errors
    ///
    /// Returns an error if the pattern is invalid, a path cannot be walked, or an I/O error occurs.
    pub fn search_with<S: MatchSink>(self, sink: &mut S) -> Result<(), SearchError> {
        engine::search_with(&self.config, sink)
    }

    /// # Errors
    ///
    /// Returns an error if the pattern is invalid, a path cannot be walked, or an I/O error occurs.
    pub fn for_each<F>(self, on_match: F) -> Result<(), SearchError>
    where
        F: FnMut(&Match) -> bool,
    {
        struct MatchOnly<F>(F);

        impl<F> MatchSink for MatchOnly<F>
        where
            F: FnMut(&Match) -> bool,
        {
            fn matched(&mut self, mat: &Match) -> bool {
                (self.0)(mat)
            }
        }

        let mut sink = MatchOnly(on_match);
        engine::search_with(&self.config, &mut sink)
    }

    /// # Errors
    ///
    /// Returns an error if the pattern is invalid, a path cannot be walked, or an I/O error occurs.
    pub fn for_each_with_context<F, C>(self, on_match: F, on_context: C) -> Result<(), SearchError>
    where
        F: FnMut(&Match) -> bool,
        C: FnMut(&ContextLine) -> bool,
    {
        struct MatchAndContext<F, C> {
            on_match: F,
            on_context: C,
        }

        impl<F, C> MatchSink for MatchAndContext<F, C>
        where
            F: FnMut(&Match) -> bool,
            C: FnMut(&ContextLine) -> bool,
        {
            fn matched(&mut self, mat: &Match) -> bool {
                (self.on_match)(mat)
            }

            fn context(&mut self, line: &ContextLine) -> bool {
                (self.on_context)(line)
            }
        }

        let mut sink = MatchAndContext { on_match, on_context };
        engine::search_with(&self.config, &mut sink)
    }

    /// # Errors
    ///
    /// Returns an error if the pattern is invalid or an I/O error occurs while reading.
    pub fn search_reader<R: Read>(self, reader: R) -> Result<Vec<Match>, SearchError> {
        engine::search_reader(&self.config, reader, Path::new("<reader>"))
    }

    /// # Errors
    ///
    /// Returns an error if the pattern is invalid or an I/O error occurs while reading.
    pub fn search_reader_named<R, P>(self, source: P, reader: R) -> Result<Vec<Match>, SearchError>
    where
        R: Read,
        P: AsRef<Path>,
    {
        engine::search_reader(&self.config, reader, source.as_ref())
    }

    /// # Errors
    ///
    /// Returns an error if the pattern is invalid.
    pub fn search_slice(self, slice: &[u8]) -> Result<Vec<Match>, SearchError> {
        engine::search_slice(&self.config, slice, Path::new("<memory>"))
    }

    /// # Errors
    ///
    /// Returns an error if the pattern is invalid.
    pub fn search_slice_named<P>(self, source: P, slice: &[u8]) -> Result<Vec<Match>, SearchError>
    where
        P: AsRef<Path>,
    {
        engine::search_slice(&self.config, slice, source.as_ref())
    }

    /// # Errors
    ///
    /// Returns an error if the pattern is invalid or an I/O error occurs while reading.
    pub fn search_reader_with<R, S>(self, reader: R, sink: &mut S) -> Result<(), SearchError>
    where
        R: Read,
        S: MatchSink,
    {
        engine::search_reader_with(&self.config, reader, Path::new("<reader>"), sink)
    }

    /// # Errors
    ///
    /// Returns an error if the pattern is invalid or an I/O error occurs while reading.
    pub fn search_reader_with_named<R, P, S>(self, source: P, reader: R, sink: &mut S) -> Result<(), SearchError>
    where
        R: Read,
        P: AsRef<Path>,
        S: MatchSink,
    {
        engine::search_reader_with(&self.config, reader, source.as_ref(), sink)
    }

    /// # Errors
    ///
    /// Returns an error if the pattern is invalid.
    pub fn search_slice_with<S>(self, slice: &[u8], sink: &mut S) -> Result<(), SearchError>
    where
        S: MatchSink,
    {
        engine::search_slice_with(&self.config, slice, Path::new("<memory>"), sink)
    }

    /// # Errors
    ///
    /// Returns an error if the pattern is invalid.
    pub fn search_slice_with_named<P, S>(self, source: P, slice: &[u8], sink: &mut S) -> Result<(), SearchError>
    where
        P: AsRef<Path>,
        S: MatchSink,
    {
        engine::search_slice_with(&self.config, slice, source.as_ref(), sink)
    }

    #[must_use]
    pub fn glob(mut self, pattern: impl Into<String>) -> Self {
        self.config.globs.push(pattern.into());
        self
    }

    #[must_use]
    pub fn type_(mut self, name: impl Into<String>) -> Self {
        self.config.types.push(name.into());
        self
    }

    #[must_use]
    pub fn type_not(mut self, name: impl Into<String>) -> Self {
        self.config.type_not.push(name.into());
        self
    }

    #[must_use]
    pub fn type_add(mut self, name: impl Into<String>, glob: impl Into<String>) -> Self {
        self.config.type_defs.push((name.into(), glob.into()));
        self
    }

    #[must_use]
    pub fn types(mut self, types: Types) -> Self {
        self.config.types_override = Some(types);
        self.config.types.clear();
        self.config.type_not.clear();
        self.config.type_defs.clear();
        self
    }

    #[must_use]
    pub fn overrides(mut self, overrides: Override) -> Self {
        self.config.overrides = Some(overrides);
        self.config.globs.clear();
        self
    }

    #[must_use]
    pub fn max_depth(mut self, depth: usize) -> Self {
        self.config.max_depth = Some(depth);
        self
    }

    #[must_use]
    pub fn max_filesize(mut self, bytes: u64) -> Self {
        self.config.max_filesize = Some(bytes);
        self
    }

    #[must_use]
    pub fn hidden(mut self) -> Self {
        self.config.search_hidden = true;
        self
    }

    #[must_use]
    pub fn follow(mut self) -> Self {
        self.config.follow_links = true;
        self
    }

    #[must_use]
    pub fn ignore(mut self, yes: bool) -> Self {
        self.config.ignore_files = yes;
        self.config.ignore_parent = yes;
        self.config.ignore_vcs = yes;
        self
    }

    #[must_use]
    pub fn ignore_parent(mut self, yes: bool) -> Self {
        self.config.ignore_parent = yes;
        self
    }

    #[must_use]
    pub fn ignore_files(mut self, yes: bool) -> Self {
        self.config.ignore_files = yes;
        self
    }

    #[must_use]
    pub fn ignore_vcs(mut self, yes: bool) -> Self {
        self.config.ignore_vcs = yes;
        self
    }

    #[must_use]
    pub fn smart_case(mut self) -> Self {
        self.config.case_mode = CaseMode::Smart;
        self
    }

    #[must_use]
    pub fn ignore_case(mut self) -> Self {
        self.config.case_mode = CaseMode::Insensitive;
        self
    }

    #[must_use]
    pub fn case_sensitive(mut self) -> Self {
        self.config.case_mode = CaseMode::Sensitive;
        self
    }

    #[must_use]
    pub fn fixed_strings(mut self) -> Self {
        self.config.fixed_strings = true;
        self
    }

    #[must_use]
    pub fn word(mut self) -> Self {
        self.config.word = true;
        self
    }

    #[must_use]
    pub fn line_regexp(mut self) -> Self {
        self.config.line_regexp = true;
        self
    }

    #[must_use]
    pub fn before_context(mut self, lines: usize) -> Self {
        self.config.before_context = lines;
        self
    }

    #[must_use]
    pub fn after_context(mut self, lines: usize) -> Self {
        self.config.after_context = lines;
        self
    }

    #[must_use]
    pub fn context(mut self, lines: usize) -> Self {
        self.config.before_context = lines;
        self.config.after_context = lines;
        self
    }

    #[must_use]
    pub fn max_count(mut self, count: usize) -> Self {
        self.config.max_count = Some(count);
        self
    }

    /// Cap the total number of results returned across all files.
    ///
    /// Unlike [`max_count`](Self::max_count), which limits matches *per file*,
    /// `limit` caps the **global** result count — equivalent to piping
    /// `rg | head -n` on the command line but with the added benefit of
    /// short-circuiting the search once the limit is reached.
    ///
    /// ```rust
    /// use ripgrep_api::SearchBuilder;
    ///
    /// let first_five: Vec<_> = SearchBuilder::new("TODO")
    ///     .path(".")
    ///     .glob("**/*.rs")
    ///     .limit(5)
    ///     .build()?
    ///     .collect();
    /// assert!(first_five.len() <= 5);
    /// # Ok::<(), ripgrep_api::SearchError>(())
    /// ```
    #[must_use]
    pub fn limit(mut self, n: usize) -> Self {
        self.config.limit = Some(n);
        self
    }

    #[must_use]
    pub fn binary_detection(mut self, yes: bool) -> Self {
        self.config.binary_detection = yes;
        self
    }

    #[must_use]
    pub fn threads(mut self, threads: usize) -> Self {
        self.config.threads = Some(threads);
        self
    }

    #[must_use]
    pub fn memory_map(mut self, choice: MmapChoice) -> Self {
        self.config.memory_map = Some(choice);
        self
    }

    #[must_use]
    pub fn heap_limit(mut self, bytes: usize) -> Self {
        self.config.heap_limit = Some(bytes);
        self
    }

    #[must_use]
    pub fn no_heap_limit(mut self) -> Self {
        self.config.heap_limit = None;
        self
    }

    #[must_use]
    pub fn engine_default(mut self) -> Self {
        self.config.engine = RegexEngine::Default;
        self
    }

    #[cfg(feature = "pcre2")]
    #[must_use]
    pub fn pcre2(mut self) -> Self {
        self.config.engine = RegexEngine::Pcre2;
        self
    }

    /// # Errors
    ///
    /// Returns an error if the pattern is invalid, a path cannot be walked, or an I/O error occurs.
    pub fn count(self) -> Result<u64, SearchError> {
        engine::count(&self.config)
    }

    /// # Errors
    ///
    /// Returns an error if the pattern is invalid, a path cannot be walked, or an I/O error occurs.
    pub fn files_with_matches(self) -> Result<Vec<PathBuf>, SearchError> {
        engine::files_with_matches(&self.config)
    }

    /// # Errors
    ///
    /// Returns an error if a path cannot be walked or an I/O error occurs.
    pub fn walk_files(self) -> Result<Vec<PathBuf>, SearchError> {
        engine::walk_files(&self.config)
    }
}
