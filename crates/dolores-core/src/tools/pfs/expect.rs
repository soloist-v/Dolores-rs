use super::runtime::PfsToolRuntime;
use super::utils::{pid_stdout_path, wait_ms_arg};
use anyhow::{anyhow, bail, Context};
use pfs_common::types::{Pid, ProcessInfo, ProcessState};
use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::time::timeout;

const EXPECT_POLL_MS: u64 = 50;

#[derive(Debug)]
struct ExpectPattern {
    regex: Regex,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
struct ExpectMatch {
    text: String,
    start: u64,
    end: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
struct ExpectResult {
    start_offset: u64,
    match_count: usize,
    first_match: Option<ExpectMatch>,
    last_match: Option<ExpectMatch>,
}

struct OutputWaitResult {
    expect_result: Option<ExpectResult>,
    timed_out: bool,
    process_info: Option<ProcessInfo>,
}

fn parse_expect(
    expect: Option<&Value>,
    expect_regex: Option<&Value>,
) -> anyhow::Result<Option<ExpectPattern>> {
    match (expect, expect_regex) {
        (Some(_), Some(_)) => bail!("expect and expect_regex are mutually exclusive"),
        (Some(value), None) => {
            let text = value
                .as_str()
                .ok_or_else(|| anyhow!("expect must be a string"))?;
            if text.is_empty() {
                return Ok(None);
            }
            build_literal_expect(text).map(Some)
        }
        (None, Some(value)) => {
            let pattern = value
                .as_str()
                .ok_or_else(|| anyhow!("expect_regex must be a string"))?;
            build_regex_expect(pattern).map(Some)
        }
        (None, None) => Ok(None),
    }
}

fn build_literal_expect(text: &str) -> anyhow::Result<ExpectPattern> {
    validate_expect_pattern(text)?;
    compile_expect_regex(&regex::escape(text))
}

fn build_regex_expect(pattern: &str) -> anyhow::Result<ExpectPattern> {
    validate_expect_pattern(pattern)?;
    compile_expect_regex(pattern)
}

fn compile_expect_regex(pattern: &str) -> anyhow::Result<ExpectPattern> {
    let regex = Regex::new(pattern).with_context(|| "invalid expect_regex")?;
    Ok(ExpectPattern { regex })
}

fn validate_expect_pattern(pattern: &str) -> anyhow::Result<()> {
    if pattern.is_empty() {
        bail!("expect pattern must not be empty");
    }
    if pattern.chars().count() > crate::tools::pfs::MAX_EXPECT_PATTERN_CHARS {
        bail!(
            "expect pattern is too long; max {} chars",
            crate::tools::pfs::MAX_EXPECT_PATTERN_CHARS
        );
    }
    Ok(())
}

async fn wait_for_output(
    runtime: &PfsToolRuntime,
    pid: Pid,
    args: &Value,
    expect: Option<&ExpectPattern>,
    expect_start_offset: u64,
) -> anyhow::Result<OutputWaitResult> {
    let wait_ms = wait_ms_arg(&runtime.config, args);
    let deadline = tokio::time::Instant::now() + Duration::from_millis(wait_ms);
    loop {
        let expect_result = if let Some(expect) = expect {
            Some(scan_pid_expect(&runtime.process_dir, pid, expect_start_offset, expect).await?)
        } else {
            None
        };
        let process_info = runtime.manager.get_status(&runtime.proc_base, pid).await;
        let process_ended = process_info
            .as_ref()
            .is_some_and(|info| info.state != ProcessState::Running);
        let matched = expect_result
            .as_ref()
            .is_some_and(|result| result.match_count > 0);
        let now = tokio::time::Instant::now();
        if matched || process_ended || wait_ms == 0 || now >= deadline {
            return Ok(OutputWaitResult {
                expect_result,
                timed_out: expect.is_some() && !matched && !process_ended && wait_ms > 0,
                process_info,
            });
        }
        let remaining = deadline.saturating_duration_since(now);
        tokio::time::sleep(remaining.min(Duration::from_millis(EXPECT_POLL_MS))).await;
    }
}

async fn scan_pid_expect(
    process_dir: &Path,
    pid: Pid,
    start_offset: u64,
    expect: &ExpectPattern,
) -> anyhow::Result<ExpectResult> {
    let path = pid_stdout_path(process_dir, pid).await?;
    match scan_expect(&path, start_offset, expect).await {
        Ok(result) => Ok(result),
        Err(first_error) => {
            let retry_path = pid_stdout_path(process_dir, pid).await?;
            if retry_path == path {
                Err(first_error)
            } else {
                scan_expect(&retry_path, start_offset, expect).await
            }
        }
    }
}

async fn scan_expect(
    path: &Path,
    start_offset: u64,
    expect: &ExpectPattern,
) -> anyhow::Result<ExpectResult> {
    let content = read_stdout_from_offset(path, start_offset).await?;
    let result = scan_expect_text(&content, start_offset, expect, None);
    if result.match_count > 0 {
        return Ok(result);
    }
    let (plain, mapping) = strip_terminal_controls(&content);
    if plain.len() != content.len() {
        return Ok(scan_expect_text(
            &plain,
            start_offset,
            expect,
            Some(&mapping),
        ));
    }
    Ok(result)
}

fn scan_expect_text(
    content: &str,
    start_offset: u64,
    expect: &ExpectPattern,
    raw_mapping: Option<&[usize]>,
) -> ExpectResult {
    let mut match_count = 0usize;
    let mut first_match = None;
    let mut last_match = None;
    for mat in expect.regex.find_iter(&content) {
        let (start, end) = match raw_mapping {
            Some(mapping) => mapped_match_offsets(mapping, mat.start(), mat.end(), start_offset),
            None => (
                start_offset + mat.start() as u64,
                start_offset + mat.end() as u64,
            ),
        };
        let item = ExpectMatch {
            text: truncate_match_text(mat.as_str()),
            start,
            end,
        };
        if first_match.is_none() {
            first_match = Some(item.clone());
        }
        last_match = Some(item);
        match_count += 1;
    }
    ExpectResult {
        start_offset,
        match_count,
        first_match,
        last_match,
    }
}

fn mapped_match_offsets(
    mapping: &[usize],
    start: usize,
    end: usize,
    start_offset: u64,
) -> (u64, u64) {
    if mapping.is_empty() {
        return (start_offset, start_offset);
    }
    let mapped_start = mapping
        .get(start)
        .copied()
        .unwrap_or_else(|| *mapping.last().unwrap());
    let mapped_end = if end == 0 {
        mapped_start
    } else {
        mapping
            .get(end.saturating_sub(1))
            .copied()
            .map(|value| value + 1)
            .unwrap_or_else(|| mapping.last().copied().unwrap() + 1)
    };
    (
        start_offset + mapped_start as u64,
        start_offset + mapped_end as u64,
    )
}

fn strip_terminal_controls(input: &str) -> (String, Vec<usize>) {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut mapping = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == 0x1b {
            index = skip_escape_sequence(bytes, index);
            continue;
        }
        if bytes[index] == 0x07 {
            index += 1;
            continue;
        }
        out.push(bytes[index]);
        mapping.push(index);
        index += 1;
    }
    (String::from_utf8_lossy(&out).to_string(), mapping)
}

fn skip_escape_sequence(bytes: &[u8], index: usize) -> usize {
    let Some(next) = bytes.get(index + 1).copied() else {
        return index + 1;
    };
    match next {
        b'[' => {
            let mut pos = index + 2;
            while pos < bytes.len() {
                if (0x40..=0x7e).contains(&bytes[pos]) {
                    return pos + 1;
                }
                pos += 1;
            }
            bytes.len()
        }
        b']' => {
            let mut pos = index + 2;
            while pos < bytes.len() {
                if bytes[pos] == 0x07 {
                    return pos + 1;
                }
                if bytes[pos] == 0x1b && bytes.get(pos + 1) == Some(&b'\\') {
                    return pos + 2;
                }
                pos += 1;
            }
            bytes.len()
        }
        b'(' | b')' | b'*' | b'+' | b'-' | b'.' | b'/' => (index + 3).min(bytes.len()),
        _ => (index + 2).min(bytes.len()),
    }
}

async fn read_stdout_from_offset(path: &Path, start_offset: u64) -> anyhow::Result<String> {
    let mut file = match tokio::fs::File::open(path).await {
        Ok(file) => file,
        Err(_) => return Ok(String::new()),
    };
    let len = file.metadata().await?.len();
    let start = start_offset.min(len);
    file.seek(std::io::SeekFrom::Start(start)).await?;
    let mut buf = Vec::with_capacity((len - start).min(64 * 1024) as usize);
    timeout(Duration::from_secs(5), file.read_to_end(&mut buf)).await??;
    Ok(String::from_utf8_lossy(&buf).to_string())
}

fn truncate_match_text(text: &str) -> String {
    const MAX_MATCH_TEXT_CHARS: usize = 256;
    let mut out = text.chars().take(MAX_MATCH_TEXT_CHARS).collect::<String>();
    if text.chars().count() > MAX_MATCH_TEXT_CHARS {
        out.push('…');
    }
    out
}
