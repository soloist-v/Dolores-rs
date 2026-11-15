use crate::tools::core::error::ToolError;
use crate::tools::core::handler::{SideEffect, ToolSchema};
use crate::tools::{Invocation, ToolOutput};
use anyhow::{Context, anyhow};
use async_trait::async_trait;
use fff_search::grep::has_regex_metacharacters;
use fff_search::{
    Casing, FFFMode, FilePickerOptions, FuzzySearchOptions, GrepMode, GrepSearchOptions,
    PaginationArgs, QueryParser, SharedFilePicker, SharedFrecency,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Weak};
use std::time::Duration;

pub const NAME: &'static str = "fff-search";

const SCAN_READY_TIMEOUT: Duration = Duration::from_secs(30);
const DEFAULT_MAX_RESULTS: usize = 20;
const MAX_RESULTS: usize = 200;
const MAX_CONTEXT_LINES: usize = 20;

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
    /// File-based continuation offset returned by a previous search. `cursor`
    /// is accepted as an alias and may contain the same offset as a string.
    #[serde(rename = "fileOffset", alias = "cursor")]
    file_offset: Option<Value>,
    /// Output format for `grep`/`multi_grep`: `content` (default), `files_with_matches`, `count`, `usage`.
    #[serde(rename = "outputMode")]
    output_mode: Option<String>,
    #[serde(rename = "caseSensitive")]
    case_sensitive: Option<bool>,
    /// Context lines before/after each match (`grep`/`multi_grep`).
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
// `Weak<SharedFilePicker>`; each handler clones the `SharedFilePicker`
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
            std::path::Component::ParentDir => {
                normalized.pop();
            }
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

/// Publish a fresh picker and start its background scan. FFF performs the
/// filesystem walk, content indexing, and watcher setup asynchronously after
/// `new_with_shared_state` returns.
fn build_picker(base_path: PathBuf) -> anyhow::Result<PickerHandle> {
    let shared_picker = SharedFilePicker::default();
    fff_search::FilePicker::new_with_shared_state(
        shared_picker.clone(),
        SharedFrecency::noop(),
        FilePickerOptions {
            base_path: base_path.to_string_lossy().to_string(),
            enable_mmap_cache: true,
            enable_content_indexing: true,
            watch: true,
            mode: FFFMode::Ai,
            ..Default::default()
        },
    )
    .with_context(|| format!("initializing fff-search for {}", base_path.display()))?;

    Ok(Arc::new(shared_picker))
}

/// Cache-aware picker acquisition. Returns an `Arc<SharedFilePicker>` for the
/// session to hold onto. On hit, no scan is started — the same in-memory
/// picker (and its bigram index, mmap warmup, file watcher) keeps serving.
fn acquire_picker(root: &Path) -> anyhow::Result<PickerHandle> {
    acquire_picker_with(root, build_picker)
}

fn acquire_picker_with(
    root: &Path,
    build: impl FnOnce(PathBuf) -> anyhow::Result<PickerHandle>,
) -> anyhow::Result<PickerHandle> {
    let key = normalize_root(root);
    let mut cache = PICKER_CACHE.lock();
    sweep_cache(&mut cache);
    if let Some(entry) = cache.get(&key)
        && let Some(existing) = entry.picker.upgrade()
    {
        return Ok(existing);
    }

    // Publishing a picker is quick; FFF starts the expensive scan only after
    // publication. Keeping the cache lock here makes initialization single-flight
    // for each root and avoids duplicate scans and watchers.
    let picker = build(key.clone())?;
    cache.insert(
        key,
        CacheEntry {
            picker: Arc::downgrade(&picker),
        },
    );
    Ok(picker)
}

pub fn make(root: impl AsRef<Path>) -> crate::tools::Tool {
    let root = root.as_ref().to_path_buf();
    let resource =
        crate::tools::resource::ResourceHandle::new("workspace-search", SearchIndex { root });
    FFFSearch {
        resource: resource.clone(),
    }
    .into_tool()
    .with_resource(&resource)
}

struct SearchIndex {
    root: PathBuf,
}
#[async_trait]
impl crate::tools::resource::ResourceSpec for SearchIndex {
    type State = PickerHandle;
    async fn start(
        &self,
        _: &crate::tools::resource::StartContext,
    ) -> anyhow::Result<PickerHandle> {
        let root = self.root.clone();
        tokio::task::spawn_blocking(move || acquire_picker(&root)).await?
    }
    async fn close(
        &self,
        state: PickerHandle,
        _: &crate::tools::resource::ShutdownContext,
    ) -> anyhow::Result<()> {
        tokio::task::spawn_blocking(move || drop(state)).await?;
        Ok(())
    }
}

const TOOL_DESCRIPTION: &str = "\
Search indexed workspace source code and file paths. Prefer this tool to execute_script for code/file searches. \
For content questions, start with grep scoped to the known module; use read_file directly for a known file. \
Modes: grep (default, content with automatic regex detection), multi_grep (OR across literal patterns, useful for naming variants), \
and find_files (fuzzy filename/path matching). Put grep file filters in query and multi_grep file filters in constraints. \
Content results include source text, relative paths, 1-based line numbers, and heuristic is_definition hints. \
Lines/context are left-trimmed; col and match_byte_offsets are 0-based byte offsets within returned line_content. \
Set context for surrounding lines; read additional source when required evidence is missing. \
Continue with the returned cursor or next_file_offset only as needed, keeping other search arguments unchanged. \
Only indexed files are searchable; content searches skip binary files and files larger than 10 MiB. \
literal_fallback=true marks a literal retry that may relax inferred file filters.";

fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "mode": {
                "type": "string",
                "enum": ["find_files", "grep", "multi_grep"],
                "description": "Search task: grep (default) for content, multi_grep for any of several literal patterns, or find_files for fuzzy filename/path matching."
            },
            "query": {
                "type": "string",
                "description": "Required for grep/find_files. For grep, combine file filters and a content pattern, e.g. 'src/net/ *.rs timeout|deadline'. Regex syntax is detected automatically; plain text with spaces is one phrase. Invalid regex falls back to literal matching and sets regex_fallback_error. For find_files, give filename/path fragments with optional inline filters, e.g. 'src/ *.rs search'."
            },
            "patterns": {
                "oneOf": [
                    { "type": "string" },
                    { "type": "array", "items": { "type": "string" }, "minItems": 1 }
                ],
                "description": "Required for multi_grep. Literal patterns matched with OR; include naming variants such as ['FooBar', 'foo_bar', 'fooBar']. Do not escape regex characters. Prefer an array of strings; a single string or JSON-encoded array string is also accepted."
            },
            "constraints": {
                "type": "string",
                "description": "File filters for multi_grep only. Scope to a known directory ('src/net/'), filename ('client.rs'), extension ('*.rs'), or glob ('**/*transport*/**'); combine filters such as '*.{ts,tsx} !test/'. Write directory filters with a trailing slash; unrecognized bare words are ignored. For grep/find_files, put filters in query."
            },
            "maxResults": {
                "type": "number",
                "minimum": 1,
                "maximum": MAX_RESULTS,
                "description": "Target page size (default 20, max 200): paths for find_files/files_with_matches, matching lines for content/usage/count. Content searches may exceed this target to finish the current file; per-file caps still apply."
            },
            "fileOffset": {
                "type": "integer",
                "minimum": 0,
                "description": "Continue from the previous result's next_file_offset, keeping all other search arguments unchanged. Omit or use 0 for the first page. Use either fileOffset or cursor."
            },
            "cursor": {
                "type": "string",
                "description": "Continuation string returned by the previous page, equivalent to fileOffset. Use it when has_more is true and more evidence is needed; keep all other search arguments unchanged. Use either cursor or fileOffset."
            },
            "outputMode": {
                "type": "string",
                "enum": ["content", "files_with_matches", "count", "usage"],
                "description": "grep/multi_grep output (default content): content returns matched source lines, up to 10 per file; files_with_matches returns paths; count returns per-file matching-line counts capped at 10; usage returns matched source lines with one context line by default, up to 8 matches per file. Counts reflect collected lines rather than all occurrences; is_definition is a hint, not a filter."
            },
            "caseSensitive": {
                "type": "boolean",
                "description": "grep/multi_grep content matching: true = case-sensitive, false = case-insensitive. Omit for smart case: uppercase in any content pattern makes the entire search case-sensitive."
            },
            "context": {
                "type": "integer",
                "minimum": 0,
                "maximum": MAX_CONTEXT_LINES,
                "description": "Lines before and after each grep/multi_grep match (max 20). Defaults to 1 for usage and 0 otherwise. Set 0 for matching lines only."
            }
        },
        "oneOf": [
            {
                "required": ["query"],
                "properties": { "mode": { "enum": ["grep", "find_files"] } }
            },
            {
                "required": ["mode", "patterns"],
                "properties": { "mode": { "const": "multi_grep" } }
            }
        ]
    })
}

pub struct FFFSearch {
    resource: crate::tools::resource::ResourceHandle<SearchIndex>,
}

impl FFFSearch {
    pub(crate) fn into_tool(self) -> crate::tools::Tool {
        let schema = {
            ToolSchema {
                name: NAME.to_string(),
                description: TOOL_DESCRIPTION.to_string(),
                parameters: schema(),
                strict: None,
            }
        };
        let mut metadata = crate::tools::ToolMetadata::new(schema, "base");
        metadata.aliases = &["fff_search"];
        metadata.policy.parallel_safe = true;
        metadata.policy.side_effect = SideEffect::Read;
        metadata.policy.idempotent = true;
        metadata.policy.timeout = Some(SCAN_READY_TIMEOUT);
        metadata.emoji = "🔍";
        crate::tools::Tool::client(metadata, self)
    }
}

#[async_trait]
impl crate::tools::ToolExecutor for FFFSearch {
    async fn execute(&self, args: Value, ctx: &Invocation) -> Result<ToolOutput, ToolError> {
        let picker = ctx.resource(&self.resource)?.clone();
        Ok(ToolOutput::Json(search_impl(picker, args).await?))
    }
}

async fn search_impl(picker: Arc<SharedFilePicker>, args: Value) -> anyhow::Result<Value> {
    let parsed: SearchArgs = serde_json::from_value(args).context(
        "invalid arguments for fff-search; expected object with `mode`/`query`/`patterns`",
    )?;

    tokio::task::spawn_blocking(move || run_search(&picker, parsed))
        .await
        .context("fff-search worker panicked")?
}

fn run_search(picker: &SharedFilePicker, args: SearchArgs) -> anyhow::Result<Value> {
    // `wait_for_scan` treats an unpublished picker as ready, so verify the
    // invariant explicitly even though normal construction publishes it first.
    if picker
        .read()
        .map_err(|e| anyhow!("fff-search picker unavailable: {e}"))?
        .is_none()
    {
        return Err(anyhow!("fff-search picker not initialized"));
    }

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
        Some(v) => (v.round() as usize).clamp(1, MAX_RESULTS),
    }
}

fn parse_file_offset(raw: Option<&Value>) -> anyhow::Result<usize> {
    let Some(raw) = raw else {
        return Ok(0);
    };
    match raw {
        Value::Number(value) => {
            let value = value.as_u64().or_else(|| {
                value.as_f64().and_then(|value| {
                    (value.is_finite() && value >= 0.0 && value.fract() == 0.0)
                        .then_some(value as u64)
                })
            });
            value
                .and_then(|value| usize::try_from(value).ok())
                .ok_or_else(|| anyhow!("`fileOffset` must be a non-negative integer"))
        }
        Value::String(value) => value
            .parse::<usize>()
            .map_err(|_| anyhow!("`cursor` must contain a non-negative integer offset")),
        _ => Err(anyhow!(
            "`fileOffset`/`cursor` must be a non-negative integer"
        )),
    }
}

fn parse_context(raw: Option<f64>, default: usize) -> anyhow::Result<usize> {
    match raw {
        None => Ok(default),
        Some(value) if value.is_finite() && value >= 0.0 => {
            Ok((value.round() as usize).min(MAX_CONTEXT_LINES))
        }
        Some(_) => Err(anyhow!("`context` must be a non-negative finite number")),
    }
}

fn require_query<'a>(args: &'a SearchArgs, mode: &str) -> anyhow::Result<&'a str> {
    let query = args
        .query
        .as_deref()
        .ok_or_else(|| anyhow!("`{mode}` mode requires `query`"))?;
    if query.trim().is_empty() {
        return Err(anyhow!("`query` must not be empty"));
    }
    Ok(query)
}

fn run_find_files(picker: &fff_search::FilePicker, args: &SearchArgs) -> anyhow::Result<Value> {
    let query_text = require_query(args, "find_files")?;

    let max_results = normalize_max_results(args.max_results, DEFAULT_MAX_RESULTS);
    let file_offset = parse_file_offset(args.file_offset.as_ref())?;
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
            offset: file_offset,
            limit: max_results,
        },
    };

    let result = picker.fuzzy_search(&parsed, None, options);

    let items: Vec<Value> = result
        .items
        .iter()
        .zip(result.scores.iter())
        .map(|(item, score)| {
            json!({
                "path": item.relative_path(picker),
                "exact": score.exact_match,
                "score": score.total,
            })
        })
        .collect();

    let returned = items.len();
    let next_file_offset = file_offset.saturating_add(returned);
    let has_more = next_file_offset < result.total_matched;
    Ok(json!({
        "mode": "find_files",
        "query": query_text,
        "total_files": result.total_files,
        "total_matched": result.total_matched,
        "returned": returned,
        "has_more": has_more,
        "next_file_offset": has_more.then_some(next_file_offset).unwrap_or(0),
        "cursor": has_more.then(|| next_file_offset.to_string()),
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
    fn parse(raw: Option<&str>) -> anyhow::Result<Self> {
        match raw.unwrap_or("content") {
            "content" => Ok(Self::Content),
            "files_with_matches" => Ok(Self::FilesWithMatches),
            "count" => Ok(Self::Count),
            "usage" => Ok(Self::Usage),
            value => Err(anyhow!("unsupported `outputMode`: {value}")),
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

    fn as_str(self) -> &'static str {
        match self {
            Self::Content => "content",
            Self::FilesWithMatches => "files_with_matches",
            Self::Count => "count",
            Self::Usage => "usage",
        }
    }
}

fn build_grep_options(
    mode: OutputMode,
    file_offset: usize,
    page_limit: usize,
    context_lines: usize,
    case_sensitive: Option<bool>,
) -> GrepSearchOptions {
    GrepSearchOptions {
        max_file_size: 10 * 1024 * 1024,
        max_matches_per_file: mode.matches_per_file(),
        casing: Some(match case_sensitive {
            Some(true) => Casing::Sensitive,
            Some(false) => Casing::Insensitive,
            None => Casing::Smart,
        }),
        file_offset,
        page_limit,
        mode: GrepMode::PlainText,
        before_context: context_lines,
        after_context: context_lines,
        classify_definitions: true,
        trim_whitespace: true,
        ..Default::default()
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

#[derive(Debug, Serialize)]
struct CountOutput {
    file: String,
    count: usize,
}

fn add_grep_output(
    payload: &mut Value,
    picker: &fff_search::FilePicker,
    result: &fff_search::GrepResult<'_>,
    output_mode: OutputMode,
) -> usize {
    match output_mode {
        OutputMode::Content | OutputMode::Usage => {
            let matches: Vec<MatchOutput> = result
                .matches
                .iter()
                .map(|m| {
                    let file_path = result.files[m.file_index].relative_path(picker);
                    format_match(&file_path, m)
                })
                .collect();
            let returned = matches.len();
            payload["matches"] = serde_json::to_value(matches).unwrap_or(Value::Array(vec![]));
            returned
        }
        OutputMode::FilesWithMatches => {
            let files: Vec<String> = result
                .files
                .iter()
                .map(|file| file.relative_path(picker))
                .collect();
            let returned = files.len();
            payload["files"] = serde_json::to_value(files).unwrap_or(Value::Array(vec![]));
            returned
        }
        OutputMode::Count => {
            let mut counts = vec![0usize; result.files.len()];
            for matched in &result.matches {
                if let Some(count) = counts.get_mut(matched.file_index) {
                    *count += 1;
                }
            }
            let counts: Vec<CountOutput> = result
                .files
                .iter()
                .zip(counts)
                .map(|(file, count)| CountOutput {
                    file: file.relative_path(picker),
                    count,
                })
                .collect();
            let returned = counts.len();
            payload["counts"] = serde_json::to_value(counts).unwrap_or(Value::Array(vec![]));
            returned
        }
    }
}

fn add_page_metadata(payload: &mut Value, result: &fff_search::GrepResult<'_>, returned: usize) {
    let has_more = result.next_file_offset != 0;
    payload["page_matches"] = json!(result.matches.len());
    payload["files_with_matches"] = json!(result.files_with_matches);
    payload["literal_fallback"] = json!(result.literal_fallback);
    payload["returned"] = json!(returned);
    payload["has_more"] = json!(has_more);
    payload["next_file_offset"] = json!(result.next_file_offset);
    payload["cursor"] = if has_more {
        Value::String(result.next_file_offset.to_string())
    } else {
        Value::Null
    };
}

fn run_grep(picker: &fff_search::FilePicker, args: &SearchArgs) -> anyhow::Result<Value> {
    let query_text = require_query(args, "grep")?;

    let max_results = normalize_max_results(args.max_results, DEFAULT_MAX_RESULTS);
    let file_offset = parse_file_offset(args.file_offset.as_ref())?;
    let output_mode = OutputMode::parse(args.output_mode.as_deref())?;
    let context_lines = parse_context(args.context, output_mode.context_lines())?;

    let parser = QueryParser::new(fff_search::AiGrepConfig);
    let parsed = parser.parse(query_text);
    let grep_text = parsed.grep_text();

    // Stick with PlainText unless the user really means regex. fff-search's
    // own heuristic (`has_regex_metacharacters`) handles the auto-promotion.
    let regex_mode = has_regex_metacharacters(&grep_text);
    let mut options = build_grep_options(
        output_mode,
        file_offset,
        max_results,
        context_lines,
        args.case_sensitive,
    );
    options.mode = if regex_mode {
        GrepMode::Regex
    } else {
        GrepMode::PlainText
    };

    let result = picker.grep(&parsed, &options);

    let mut payload = json!({
        "mode": "grep",
        "query": query_text,
        "output_mode": output_mode.as_str(),
        "total_files": result.total_files,
        "filtered_file_count": result.filtered_file_count,
        "total_files_searched": result.total_files_searched,
    });
    let returned = add_grep_output(&mut payload, picker, &result, output_mode);
    add_page_metadata(&mut payload, &result, returned);
    if let Some(err) = &result.regex_fallback_error {
        payload["regex_fallback_error"] = Value::String(err.clone());
    }
    Ok(payload)
}

fn run_multi_grep(picker: &fff_search::FilePicker, args: &SearchArgs) -> anyhow::Result<Value> {
    let patterns_value = args
        .patterns
        .clone()
        .ok_or_else(|| anyhow!("`multi_grep` mode requires `patterns`"))?;
    let patterns = patterns_from_value(patterns_value)?;
    if patterns.is_empty() || patterns.iter().any(|pattern| pattern.trim().is_empty()) {
        return Err(anyhow!(
            "`patterns` must contain at least one non-empty entry and no empty entries"
        ));
    }

    let max_results = normalize_max_results(args.max_results, DEFAULT_MAX_RESULTS);
    let file_offset = parse_file_offset(args.file_offset.as_ref())?;
    let output_mode = OutputMode::parse(args.output_mode.as_deref())?;
    let context_lines = parse_context(args.context, output_mode.context_lines())?;

    let constraints_text = args.constraints.as_deref().unwrap_or("");
    let constraints =
        QueryParser::new(fff_search::AiGrepConfig).parse_constraints(constraints_text);

    let options = build_grep_options(
        output_mode,
        file_offset,
        max_results,
        context_lines,
        args.case_sensitive,
    );

    let patterns_refs: Vec<&str> = patterns.iter().map(String::as_str).collect();
    let result = picker.multi_grep(&patterns_refs, &constraints, &options);

    let mut payload = json!({
        "mode": "multi_grep",
        "patterns": patterns,
        "constraints": constraints_text,
        "output_mode": output_mode.as_str(),
        "total_files": result.total_files,
        "filtered_file_count": result.filtered_file_count,
        "total_files_searched": result.total_files_searched,
    });
    let returned = add_grep_output(&mut payload, picker, &result, output_mode);
    add_page_metadata(&mut payload, &result, returned);
    Ok(payload)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier};

    fn args(value: Value) -> SearchArgs {
        serde_json::from_value(value).expect("valid search arguments")
    }

    fn test_picker(files: &[(&str, &str)]) -> (tempfile::TempDir, fff_search::FilePicker) {
        let dir = tempfile::tempdir().expect("tempdir");
        for (relative_path, content) in files {
            let path = dir.path().join(relative_path);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("create parent directory");
            }
            std::fs::write(path, content).expect("write fixture");
        }

        let mut picker = fff_search::FilePicker::new(FilePickerOptions {
            base_path: dir.path().to_string_lossy().into_owned(),
            enable_mmap_cache: false,
            enable_content_indexing: false,
            watch: false,
            mode: FFFMode::Ai,
            ..Default::default()
        })
        .expect("create picker");
        picker.collect_files().expect("scan fixtures");
        (dir, picker)
    }

    #[test]
    fn build_picker_publishes_before_returning() {
        let dir = tempfile::tempdir().expect("tempdir");
        let picker = build_picker(dir.path().to_path_buf()).expect("initialize picker");
        assert!(picker.read().expect("picker lock").is_some());
        assert!(picker.wait_for_scan(Duration::from_secs(5)));
    }

    #[test]
    fn cache_initialization_is_single_flight() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = Arc::new(dir.path().to_path_buf());
        let builds = Arc::new(AtomicUsize::new(0));
        let barrier = Arc::new(Barrier::new(8));
        let mut threads = Vec::new();

        for _ in 0..8 {
            let root = Arc::clone(&root);
            let builds = Arc::clone(&builds);
            let barrier = Arc::clone(&barrier);
            threads.push(std::thread::spawn(move || {
                barrier.wait();
                acquire_picker_with(&root, |_| {
                    builds.fetch_add(1, Ordering::SeqCst);
                    Ok(Arc::new(SharedFilePicker::default()))
                })
                .expect("acquire picker")
            }));
        }

        let pickers: Vec<_> = threads
            .into_iter()
            .map(|thread| thread.join().expect("join cache test thread"))
            .collect();
        assert_eq!(builds.load(Ordering::SeqCst), 1);
        assert!(
            pickers
                .iter()
                .skip(1)
                .all(|picker| Arc::ptr_eq(&pickers[0], picker))
        );
    }

    #[test]
    fn failed_initialization_is_not_cached() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("missing");
        let builds = AtomicUsize::new(0);

        for _ in 0..2 {
            let result = acquire_picker_with(&root, |_| {
                builds.fetch_add(1, Ordering::SeqCst);
                Err(anyhow!("expected failure"))
            });
            assert!(result.is_err());
        }
        assert_eq!(builds.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn output_modes_have_distinct_payloads() {
        let (_dir, picker) = test_picker(&[
            ("a.rs", "fn needle() {}\nneedle();\nafter\n"),
            ("b.rs", "needle();\n"),
        ]);

        let content = run_grep(
            &picker,
            &args(json!({ "query": "needle", "outputMode": "content" })),
        )
        .expect("content search");
        assert!(content.get("matches").is_some());
        assert!(content.get("files").is_none());
        assert!(content.get("counts").is_none());
        assert_eq!(content["matches"][0]["context_after"], json!([]));

        let usage = run_grep(
            &picker,
            &args(json!({ "query": "needle", "outputMode": "usage" })),
        )
        .expect("usage search");
        assert!(usage["matches"].as_array().is_some_and(|items| {
            items.iter().any(|item| {
                !item["context_before"].as_array().unwrap().is_empty()
                    || !item["context_after"].as_array().unwrap().is_empty()
            })
        }));

        let files = run_grep(
            &picker,
            &args(json!({
                "query": "needle",
                "outputMode": "files_with_matches"
            })),
        )
        .expect("files search");
        assert!(files.get("files").is_some());
        assert!(files.get("matches").is_none());

        let counts = run_grep(
            &picker,
            &args(json!({ "query": "needle", "outputMode": "count" })),
        )
        .expect("count search");
        assert!(counts.get("counts").is_some());
        assert!(counts.get("matches").is_none());
        assert_eq!(
            counts["counts"]
                .as_array()
                .unwrap()
                .iter()
                .map(|item| item["count"].as_u64().unwrap())
                .sum::<u64>(),
            3
        );
    }

    #[test]
    fn grep_pages_continue_without_overlap() {
        let fixtures: Vec<(String, String)> = (0..25)
            .map(|index| (format!("file-{index:02}.txt"), "needle\n".to_string()))
            .collect();
        let fixture_refs: Vec<(&str, &str)> = fixtures
            .iter()
            .map(|(path, content)| (path.as_str(), content.as_str()))
            .collect();
        let (_dir, picker) = test_picker(&fixture_refs);

        let first = run_grep(
            &picker,
            &args(json!({
                "query": "needle",
                "outputMode": "files_with_matches",
                "maxResults": 5
            })),
        )
        .expect("first page");
        assert_eq!(first["has_more"], true);
        let next = first["next_file_offset"].as_u64().unwrap();
        assert!(next > 0);

        let second = run_grep(
            &picker,
            &args(json!({
                "query": "needle",
                "outputMode": "files_with_matches",
                "maxResults": 5,
                "fileOffset": next
            })),
        )
        .expect("second page");
        let first_files: HashSet<_> = first["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|path| path.as_str().unwrap())
            .collect();
        let second_files: HashSet<_> = second["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|path| path.as_str().unwrap())
            .collect();
        assert!(first_files.is_disjoint(&second_files));
    }

    #[test]
    fn cursor_alias_and_find_files_pagination_work() {
        let fixtures: Vec<(String, String)> = (0..12)
            .map(|index| (format!("search-target-{index:02}.txt"), String::new()))
            .collect();
        let fixture_refs: Vec<(&str, &str)> = fixtures
            .iter()
            .map(|(path, content)| (path.as_str(), content.as_str()))
            .collect();
        let (_dir, picker) = test_picker(&fixture_refs);

        let first = run_find_files(
            &picker,
            &args(json!({
                "mode": "find_files",
                "query": "search-target",
                "maxResults": 4
            })),
        )
        .expect("first file page");
        assert_eq!(first["has_more"], true);

        let second = run_find_files(
            &picker,
            &args(json!({
                "mode": "find_files",
                "query": "search-target",
                "maxResults": 4,
                "cursor": first["cursor"].as_str().unwrap()
            })),
        )
        .expect("second file page");
        let first_paths: HashSet<_> = first["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["path"].as_str().unwrap())
            .collect();
        let second_paths: HashSet<_> = second["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["path"].as_str().unwrap())
            .collect();
        assert!(first_paths.is_disjoint(&second_paths));
    }

    #[test]
    fn multi_grep_uses_requested_output_and_context() {
        let (_dir, picker) = test_picker(&[("a.rs", "alpha\nafter\n"), ("b.rs", "beta\nafter\n")]);
        let result = run_multi_grep(
            &picker,
            &args(json!({
                "mode": "multi_grep",
                "patterns": ["alpha", "beta"],
                "outputMode": "content",
                "context": 1
            })),
        )
        .expect("multi grep");

        assert_eq!(result["page_matches"], 2);
        assert!(result["matches"].as_array().unwrap().iter().all(|item| {
            !item["context_before"].as_array().unwrap().is_empty()
                || !item["context_after"].as_array().unwrap().is_empty()
        }));
    }

    #[test]
    fn multi_grep_preserves_standalone_file_constraints() {
        let (_dir, picker) = test_picker(&[
            ("scope-a/one.rs", "needle\n"),
            ("scope-a/two.rs", "needle\n"),
            ("scope-b/one.rs", "needle\n"),
            ("scope-b/three.txt", "needle\n"),
        ]);

        for (constraints, expected) in [
            ("scope-a/", vec!["scope-a/one.rs", "scope-a/two.rs"]),
            ("scope-a/one.rs", vec!["scope-a/one.rs"]),
            ("one.rs", vec!["scope-a/one.rs", "scope-b/one.rs"]),
            ("scope-a/ scope-a/one.rs", vec!["scope-a/one.rs"]),
            ("*.rs !scope-b/", vec!["scope-a/one.rs", "scope-a/two.rs"]),
        ] {
            let result = run_multi_grep(
                &picker,
                &args(json!({
                    "patterns": ["needle"],
                    "constraints": constraints,
                    "outputMode": "files_with_matches"
                })),
            )
            .expect("scoped multi grep");
            let mut files: Vec<_> = result["files"]
                .as_array()
                .unwrap()
                .iter()
                .map(|file| file.as_str().unwrap())
                .collect();
            files.sort_unstable();
            assert_eq!(files, expected, "constraints: {constraints}");
        }
    }

    #[test]
    fn grep_and_multi_grep_support_explicit_casing() {
        let (_dir, picker) =
            test_picker(&[("cases.txt", "alpha\nAlpha\nALPHA\nbeta\nBeta\nBETA\n")]);

        for (search, smart_count, sensitive_count, insensitive_count) in [
            (json!({ "query": "alpha" }), 3, 1, 3),
            (json!({ "query": "Alpha" }), 1, 1, 3),
            (json!({ "query": "Alpha|Beta" }), 2, 2, 6),
            (json!({ "patterns": ["Alpha", "Beta"] }), 2, 2, 6),
        ] {
            for (case_sensitive, expected) in [
                (None, smart_count),
                (Some(true), sensitive_count),
                (Some(false), insensitive_count),
            ] {
                let mut search_args = search.clone();
                if let Some(case_sensitive) = case_sensitive {
                    search_args["caseSensitive"] = json!(case_sensitive);
                }
                let result = if search_args.get("patterns").is_some() {
                    run_multi_grep(&picker, &args(search_args.clone()))
                } else {
                    run_grep(&picker, &args(search_args.clone()))
                }
                .expect("case-controlled search");
                assert_eq!(result["returned"], expected, "{search_args}");
            }
        }
    }

    #[test]
    fn grep_honors_context_and_reports_literal_fallback() {
        let (_dir, picker) = test_picker(&[("literal.txt", "before\n*needle* target\nafter\n")]);
        let result = run_grep(
            &picker,
            &args(json!({ "query": "*needle* target", "context": 1 })),
        )
        .expect("literal fallback search");

        assert_eq!(result["literal_fallback"], true);
        assert_eq!(result["returned"], 1);
        assert_eq!(result["matches"][0]["context_before"], json!(["before"]));
        assert_eq!(result["matches"][0]["context_after"], json!(["after"]));

        assert!(run_grep(&picker, &args(json!({ "query": "target", "context": -1 })),).is_err());
    }

    #[test]
    fn search_returns_paths_for_files_added_after_the_scan() {
        let (dir, mut picker) = test_picker(&[("src/seed.rs", "seed\n")]);
        let relative_path = "generated/deep/new-target.rs";
        let path = dir.path().join(relative_path);
        std::fs::create_dir_all(path.parent().unwrap()).expect("create new directory");
        std::fs::write(&path, "needle\n").expect("write new file");
        assert!(picker.add_new_file(&path).is_some());

        let files = run_find_files(&picker, &args(json!({ "query": "new-target" })))
            .expect("find new file");
        assert_eq!(files["items"][0]["path"], relative_path);

        for multi in [false, true] {
            for (output_mode, field, path_key) in [
                ("content", "matches", Some("file")),
                ("files_with_matches", "files", None),
                ("count", "counts", Some("file")),
            ] {
                let mut search_args = json!({ "outputMode": output_mode });
                let result = if multi {
                    search_args["patterns"] = json!(["needle"]);
                    run_multi_grep(&picker, &args(search_args))
                } else {
                    search_args["query"] = json!("needle");
                    run_grep(&picker, &args(search_args))
                }
                .expect("search new file");
                let first = &result[field][0];
                let actual_path = path_key.map_or(first, |key| &first[key]);
                assert_eq!(actual_path, relative_path);
            }
        }
    }

    #[test]
    fn rejects_invalid_search_arguments() {
        assert!(OutputMode::parse(Some("unknown")).is_err());
        assert!(parse_file_offset(Some(&json!(-1))).is_err());
        assert_eq!(parse_file_offset(Some(&json!(2.0))).unwrap(), 2);
        assert!(parse_context(Some(-1.0), 0).is_err());

        let (_dir, picker) = test_picker(&[]);
        assert!(run_grep(&picker, &args(json!({ "query": "  " }))).is_err());
        assert!(
            run_multi_grep(
                &picker,
                &args(json!({ "mode": "multi_grep", "patterns": [""] })),
            )
            .is_err()
        );
    }
}
