use crate::tools::ToolSpec;
use anyhow::{Context, anyhow};
use fff_search::{
    FFFMode, FFFStringStorage, FilePickerOptions, FuzzySearchOptions, GrepMode, GrepSearchOptions,
    PaginationArgs, QueryParser, SharedFilePicker, SharedFrecency, SharedQueryTracker,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Weak};
use std::time::Duration;

pub(crate) const NAME: &'static str = "fff-search";

const SCAN_READY_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SearchMode {
    FindFiles,
    Grep,
    MultiGrep,
}

#[derive(Debug, Deserialize)]
struct SearchArgs {
    mode: Option<SearchMode>,
    /// Single-pattern query. Used by `find_files` and `grep`. Aliased as
    /// `pattern` so agents trained on either name work without complaint.
    #[serde(alias = "pattern")]
    query: Option<String>,
    /// Patterns for `multi_grep` (OR logic). Also accepts a single string.
    patterns: Option<Value>,
    /// File constraints for `multi_grep` (e.g. `*.{ts,tsx} !test/`).
    constraints: Option<String>,
    /// Max results (default 20).
    #[serde(rename = "maxResults")]
    max_results: Option<f64>,
    /// Output format for `grep`/`multi_grep`: `content` (default), `files_with_matches`, `count`, `usage`.
    #[serde(rename = "outputMode")]
    output_mode: Option<String>,
    /// Context lines before/after each match (`multi_grep`).
    context: Option<f64>,
}

#[derive(Debug, Serialize)]
struct MatchOutput {
    file: String,
    line: u64,
    col: usize,
    line_content: String,
    /// Byte offsets within `line_content` for each match span.
    match_byte_offsets: Vec<(u32, u32)>,
    context_before: Vec<String>,
    context_after: Vec<String>,
    is_definition: bool,
}

// =============================================================================
// Picker cache
// =============================================================================
//
// FilePicker is heavy: every `FilePicker::new_with_shared_state` walks the
// filesystem, builds a bigram index, mmaps warmups, spawns a notify watcher.
// Re-creating one per session is wasteful when sessions come and go against
// the same workspace.
//
// The cache is keyed on a canonicalised root path so requests for the same
// workspace share a single picker. The cache entry itself only holds a
// `Weak<SharedFilePicker>`; each ToolSpec clones the `SharedFilePicker`
// (which is itself just `Arc<SharedPickerInner>`) into its closure. When the
// last active session for a root drops its closure, `weak.upgrade()` returns
// `None` and the cache entry is reaped on the next lookup for that root —
// the `FilePicker` Drop impl stops the background thread + watcher.
//
// Note: `SharedFilePicker` does not expose the inner `Weak` directly, so we
// wrap it in our own outer `Arc<SharedFilePicker>` and downgrade *that*.
// Dropping the outer Arc drops the inner `SharedPickerInner` once the last
// remaining `SharedFilePicker` clone (held elsewhere) is also gone — which is
// precisely what happens when all sessions on that root shut down.

type PickerHandle = Arc<SharedFilePicker>;

struct CacheEntry {
    picker: Weak<SharedFilePicker>,
}

static PICKER_CACHE: LazyLock<Mutex<HashMap<PathBuf, CacheEntry>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn normalize_root(raw: &Path) -> PathBuf {
    // canonicalize resolves symlinks + `..` + `.`. If the directory doesn't
    // exist yet (cold startup), fall back to a stripped absolute path so
    // sessions sharing an absent workspace still hit the cache.
    if let Ok(c) = raw.canonicalize() {
        return c;
    }
    let absolute = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(raw))
            .unwrap_or_else(|_| raw.to_path_buf())
    };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            std::path::Component::CurDir => continue,
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

/// Reap dead Weak entries. Cheap O(n) sweep where n = the number of distinct
/// workspaces opened this process. Called only on cache write paths.
fn sweep_cache(cache: &mut HashMap<PathBuf, CacheEntry>) {
    cache.retain(|_, entry| entry.picker.strong_count() > 0);
}

/// Build a fresh picker in a background thread. Returns immediately; the
/// initial scan keeps running in the background and the first tool call will
/// block in `wait_for_scan` if the scan hasn't finished yet.
fn build_picker(base_path: PathBuf) -> anyhow::Result<PickerHandle> {
    let shared_picker = SharedFilePicker::default();
    let shared_frecency = SharedFrecency::noop();
    let shared_query_tracker = SharedQueryTracker::noop();
    let picker_for_init = shared_picker.clone();

    std::thread::Builder::new()
        .name("fff-search-init".into())
        .spawn(move || {
            if let Err(e) = fff_search::FilePicker::new_with_shared_state(
                picker_for_init,
                shared_frecency,
                FilePickerOptions {
                    base_path: base_path.to_string_lossy().to_string(),
                    enable_mmap_cache: true,
                    enable_content_indexing: true,
                    watch: true,
                    mode: FFFMode::Ai,
                    ..Default::default()
                },
            ) {
                tracing::warn!(error = %e, path = %base_path.display(), "fff-search init failed");
            }
            let _ = shared_query_tracker; // drop tracker handle, no-op for `noop()`
        })
        .context("spawning fff-search init thread")?;

    Ok(Arc::new(shared_picker))
}

/// Cache-aware picker acquisition. Returns an `Arc<SharedFilePicker>` for the
/// session to hold onto. On hit, no scan is started — the same in-memory
/// picker (and its bigram index, mmap warmup, file watcher) keeps serving.
fn acquire_picker(root: &Path) -> anyhow::Result<PickerHandle> {
    let key = normalize_root(root);

    // Fast path: hit, no sweep needed.
    {
        let cache = PICKER_CACHE.lock();
        if let Some(entry) = cache.get(&key)
            && let Some(existing) = entry.picker.upgrade()
        {
            return Ok(existing);
        }
    }

    // Slow path: reaper + spawn. The reaper is cheap (one refcount read per
    // entry); we don't care about the timing of dead-entry cleanup beyond
    // "not now, not later than the next request".
    let picker = build_picker(key.clone())?;
    let weak = Arc::downgrade(&picker);

    let mut cache = PICKER_CACHE.lock();
    sweep_cache(&mut cache);

    if let Some(entry) = cache.get(&key)
        && let Some(existing) = entry.picker.upgrade()
    {
        // Another thread won the race while we were spawning — they get to
        // keep their picker. Drop ours so its background thread can tear down
        // when `new_with_shared_state` finishes (or it never started — we
        // never block on it). The watcher will go silent on its own.
        return Ok(existing);
    }
    cache.insert(key, CacheEntry { picker: weak });
    Ok(picker)
}

pub(crate) fn make(root: impl AsRef<Path>) -> ToolSpec {
    let root = root.as_ref().to_path_buf();
    let picker = match acquire_picker(&root) {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(error = %e, "fff-search picker unavailable; using empty placeholder");
            Arc::new(SharedFilePicker::default())
        }
    };

    let mut tool = ToolSpec::new(NAME, TOOL_DESCRIPTION, schema(), move |args: Value| {
        let picker = Arc::clone(&picker);
        async move { search_impl(picker, args).await }
    });
    tool.is_readonly = true;
    tool
}

const TOOL_DESCRIPTION: &str = "FFF — a fast, indexed file/code searcher. Use this tool INSTEAD of shell_command for searching. Three modes: 'grep' (default; single pattern, file content), 'multi_grep' (OR across multiple identifiers — use this when you have name variants like ['FooBar', 'foo_bar']), 'find_files' (file NAMES only, not contents). Plain text outperforms regex here. For grep, prefix file filters to the query (e.g. '*.rs run_async').";

fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "mode": {
                "type": "string",
                "enum": ["find_files", "grep", "multi_grep"],
                "description": "Search flavor. Default: 'grep'."
            },
            "query": {
                "type": "string",
                "description": "Single-pattern query for `find_files` or `grep`. Bare identifiers like 'ActorAuth' work best; multi-word queries narrow results."
            },
            "patterns": {
                "description": "Patterns for `multi_grep` (OR logic). Array of strings, single string, or JSON-encoded array string. Provide all naming variants of the identifier at once."
            },
            "constraints": {
                "type": "string",
                "description": "File constraints for `multi_grep` (e.g. '*.{ts,tsx} !test/'). Bare constraints (extension, dir/, filename) filter; bare words do not."
            },
            "maxResults": {
                "type": "number",
                "description": "Max results (default 20). 0 or negative falls back to default."
            },
            "outputMode": {
                "type": "string",
                "enum": ["content", "files_with_matches", "count", "usage"],
                "description": "Output format (default 'content'). `files_with_matches` for path-only listings, `count` for hit counts, `usage` for definition-style expanded output."
            },
            "context": {
                "type": "number",
                "description": "Context lines before/after each match (multi_grep only)."
            }
        }
    })
}

async fn search_impl(picker: Arc<SharedFilePicker>, args: Value) -> anyhow::Result<Value> {
    let parsed: SearchArgs = serde_json::from_value(args).context(
        "invalid arguments for fff-search; expected object with `mode`/`query`/`patterns`",
    )?;

    // Run the blocking picker call on the blocking pool so we never tie up a
    // tokio worker while fff-search does its background IO + rayon search.
    tokio::task::block_in_place(|| run_search(&picker, parsed))
}

fn run_search(picker: &SharedFilePicker, args: SearchArgs) -> anyhow::Result<Value> {
    if !picker.wait_for_scan(SCAN_READY_TIMEOUT) {
        return Err(anyhow!(
            "fff-search index is still building ({}s timeout); retry shortly",
            SCAN_READY_TIMEOUT.as_secs()
        ));
    }

    let mode = args.mode.unwrap_or(SearchMode::Grep);

    let guard = picker
        .read()
        .map_err(|e| anyhow!("fff-search picker unavailable: {e}"))?;
    let picker_ref = guard
        .as_ref()
        .ok_or_else(|| anyhow!("fff-search picker not initialized"))?;

    match mode {
        SearchMode::FindFiles => run_find_files(picker_ref, &args),
        SearchMode::Grep => run_grep(picker_ref, &args),
        SearchMode::MultiGrep => run_multi_grep(picker_ref, &args),
    }
}

fn normalize_max_results(raw: Option<f64>, default: usize) -> usize {
    match raw {
        None => default,
        Some(v) if v <= 0.0 || !v.is_finite() => default,
        Some(v) => (v.round() as usize).max(1),
    }
}

fn run_find_files(picker: &fff_search::FilePicker, args: &SearchArgs) -> anyhow::Result<Value> {
    let query_text = args
        .query
        .as_deref()
        .ok_or_else(|| anyhow!("`find_files` mode requires `query`"))?;

    let max_results = normalize_max_results(args.max_results, 20);
    let parser = QueryParser::default();
    let parsed = parser.parse(query_text);

    let base_path = picker.base_path();
    let options = FuzzySearchOptions {
        max_threads: 0,
        current_file: None,
        project_path: Some(base_path),
        combo_boost_score_multiplier: 100,
        min_combo_count: 3,
        pagination: PaginationArgs {
            offset: 0,
            limit: max_results,
        },
    };

    let result = picker.fuzzy_search(&parsed, None, options);

    let arena = picker.base_arena();
    let items: Vec<Value> = result
        .items
        .iter()
        .zip(result.scores.iter())
        .map(|(item, score)| {
            json!({
                "path": item.relative_path(arena),
                "exact": score.exact_match,
                "score": score.total,
            })
        })
        .collect();

    Ok(json!({
        "mode": "find_files",
        "query": query_text,
        "total_files": result.total_files,
        "total_matched": result.total_matched,
        "returned": items.len(),
        "items": items,
    }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutputMode {
    Content,
    FilesWithMatches,
    Count,
    Usage,
}

impl OutputMode {
    fn parse(raw: Option<&str>) -> Self {
        match raw.unwrap_or("content") {
            "files_with_matches" => Self::FilesWithMatches,
            "count" => Self::Count,
            "usage" => Self::Usage,
            _ => Self::Content,
        }
    }

    fn matches_per_file(self) -> usize {
        match self {
            Self::FilesWithMatches => 1,
            Self::Usage => 8,
            Self::Count | Self::Content => 10,
        }
    }

    fn context_lines(self) -> usize {
        match self {
            Self::Usage => 1,
            _ => 0,
        }
    }

    fn auto_expand(self) -> bool {
        self.context_lines() == 0
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Content => "content",
            Self::FilesWithMatches => "files_with_matches",
            Self::Count => "count",
            Self::Usage => "usage",
        }
    }
}

fn build_grep_options(mode: OutputMode, time_budget_ms: u64) -> GrepSearchOptions {
    GrepSearchOptions {
        max_file_size: 10 * 1024 * 1024,
        max_matches_per_file: mode.matches_per_file(),
        smart_case: true,
        file_offset: 0,
        page_limit: 50,
        mode: GrepMode::PlainText,
        time_budget_ms,
        before_context: mode.context_lines(),
        after_context: if mode.auto_expand() {
            8
        } else {
            mode.context_lines()
        },
        classify_definitions: true,
        trim_whitespace: true,
        abort_signal: None,
    }
}

fn format_match(file_path: &str, m: &fff_search::GrepMatch) -> MatchOutput {
    MatchOutput {
        file: file_path.to_string(),
        line: m.line_number,
        col: m.col,
        line_content: m.line_content.clone(),
        match_byte_offsets: m.match_byte_offsets.iter().copied().collect(),
        context_before: m.context_before.clone(),
        context_after: m.context_after.clone(),
        is_definition: m.is_definition,
    }
}

fn run_grep(picker: &fff_search::FilePicker, args: &SearchArgs) -> anyhow::Result<Value> {
    let query_text = args
        .query
        .as_deref()
        .ok_or_else(|| anyhow!("`grep` mode requires `query`"))?;

    let max_results = normalize_max_results(args.max_results, 20);
    let output_mode = OutputMode::parse(args.output_mode.as_deref());

    let parser = QueryParser::new(fff_search::AiGrepConfig);
    let parsed = parser.parse(query_text);
    let grep_text = parsed.grep_text();

    // Stick with PlainText unless the user really means regex. fff-search's
    // own heuristic (`has_regex_metacharacters`) handles the auto-promotion.
    let regex_mode = has_regex_metacharacters(&grep_text);
    let mut options = build_grep_options(output_mode, 0);
    options.mode = if regex_mode {
        GrepMode::Regex
    } else {
        GrepMode::PlainText
    };

    let arena = picker.base_arena();
    let result = picker.grep(&parsed, &options);

    let matches: Vec<Value> = result
        .matches
        .iter()
        .take(max_results)
        .map(|m| {
            let file_path = result.files[m.file_index].relative_path(arena);
            let mo = format_match(&file_path, m);
            serde_json::to_value(&mo).unwrap_or(Value::Null)
        })
        .collect();

    let total_matched = result.matches.len();
    let total_files_searched = result.total_files_searched;
    let filtered = result.filtered_file_count;
    let total = result.total_files;
    let returned = matches.len();
    let regex_fallback = result.regex_fallback_error;
    let has_more = total_matched > returned;

    let mut payload = json!({
        "mode": "grep",
        "query": query_text,
        "output_mode": output_mode.as_str(),
        "total_files": total,
        "filtered_file_count": filtered,
        "total_files_searched": total_files_searched,
        "total_matched": total_matched,
        "returned": returned,
        "has_more": has_more,
        "next_file_offset": result.next_file_offset,
        "matches": matches,
    });
    if let Some(err) = regex_fallback {
        payload["regex_fallback_error"] = Value::String(err);
    }
    Ok(payload)
}

fn run_multi_grep(picker: &fff_search::FilePicker, args: &SearchArgs) -> anyhow::Result<Value> {
    let patterns_value = args
        .patterns
        .clone()
        .ok_or_else(|| anyhow!("`multi_grep` mode requires `patterns`"))?;
    let patterns = patterns_from_value(patterns_value)?;
    if patterns.is_empty() {
        return Err(anyhow!("`patterns` must contain at least one entry"));
    }

    let max_results = normalize_max_results(args.max_results, 20);
    let output_mode = OutputMode::parse(args.output_mode.as_deref());
    let context_lines = args
        .context
        .map(|v| v.round().max(0.0) as usize)
        .unwrap_or_else(|| output_mode.context_lines());

    let constraints_text = args.constraints.as_deref().unwrap_or("");
    let parser = fff_search::AiGrepConfig;
    let parsed = QueryParser::new(parser).parse(constraints_text);
    let constraints: Vec<fff_search::Constraint<'_>> = parsed.constraints.into_iter().collect();

    let mut options = build_grep_options(output_mode, 0);
    options.before_context = context_lines;
    options.after_context = context_lines;
    options.mode = GrepMode::PlainText;

    let patterns_refs: Vec<&str> = patterns.iter().map(String::as_str).collect();
    let arena = picker.base_arena();
    let result = picker.multi_grep(&patterns_refs, &constraints, &options);

    let matches: Vec<Value> = result
        .matches
        .iter()
        .take(max_results)
        .map(|m| {
            let file_path = result.files[m.file_index].relative_path(arena);
            let mo = format_match(&file_path, m);
            serde_json::to_value(&mo).unwrap_or(Value::Null)
        })
        .collect();

    let total_matched = result.matches.len();
    let returned = matches.len();
    let has_more = total_matched > returned;

    Ok(json!({
        "mode": "multi_grep",
        "patterns": patterns,
        "constraints": constraints_text,
        "output_mode": output_mode.as_str(),
        "total_files": result.total_files,
        "total_matched": total_matched,
        "returned": returned,
        "has_more": has_more,
        "next_file_offset": result.next_file_offset,
        "matches": matches,
    }))
}

/// Mirrors `fff_search::grep::has_regex_metacharacters`. Duplicated locally so
/// we don't have to depend on a `pub(crate)` symbol.
fn has_regex_metacharacters(text: &str) -> bool {
    const META: &[u8] = b".+*?[](){}|^$\\";
    text.bytes().any(|b| META.contains(&b))
}

fn patterns_from_value(value: Value) -> anyhow::Result<Vec<String>> {
    match value {
        Value::String(s) => {
            if s.starts_with('[') {
                if let Ok(parsed) = serde_json::from_str::<Vec<String>>(&s) {
                    return Ok(parsed);
                }
            }
            Ok(vec![s])
        }
        Value::Array(items) => items
            .into_iter()
            .map(|item| match item {
                Value::String(s) => Ok(s),
                _ => Err(anyhow!("patterns array entries must be strings")),
            })
            .collect(),
        _ => Err(anyhow!("patterns must be a string or array of strings")),
    }
}
