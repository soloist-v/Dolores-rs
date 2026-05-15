use std::collections::BTreeSet;
use std::convert::TryFrom;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::config::Config;
use crate::error::SearchError;
use crate::matcher;
use crate::sink::MatchSink;
use crate::types::Match;

use super::{
    CallbackSink, CollectSink, CountSink, FirstMatchSink, build_searcher, build_walker, effective_max_count,
    is_file_entry, remaining_limit,
};

pub(crate) fn search(config: &Config) -> Result<Vec<Match>, SearchError> {
    let matcher = matcher::build_matcher(&config.pattern, config)?;
    let mut searcher = build_searcher(config);
    let mut results = Vec::new();

    for entry in build_walker(config)?.build() {
        let entry = entry?;
        if !is_file_entry(&entry) {
            continue;
        }

        let remaining = remaining_limit(config.limit, results.len());
        if remaining == Some(0) {
            break;
        }

        let path: Arc<Path> = entry.path().into();
        let effective_max = effective_max_count(config.max_count, remaining);
        let sink = CollectSink::new(Arc::clone(&path), &matcher, &mut results, effective_max);
        searcher.search_path(&matcher, &*path, sink)?;
    }

    if let Some(limit) = config.limit {
        results.truncate(limit);
    }

    Ok(results)
}

pub(crate) fn search_with<S: MatchSink>(config: &Config, sink: &mut S) -> Result<(), SearchError> {
    let matcher = matcher::build_matcher(&config.pattern, config)?;
    let mut searcher = build_searcher(config);
    let mut global_count: usize = 0;

    for entry in build_walker(config)?.build() {
        let entry = entry?;
        if !is_file_entry(&entry) {
            continue;
        }

        let remaining = remaining_limit(config.limit, global_count);
        if remaining == Some(0) {
            break;
        }

        let path: Arc<Path> = entry.path().into();
        let effective_max = effective_max_count(config.max_count, remaining);
        let mut callback = CallbackSink::new(Arc::clone(&path), &matcher, sink, effective_max);
        searcher.search_path(&matcher, &*path, &mut callback)?;
        global_count = global_count.saturating_add(callback.match_count);
    }

    Ok(())
}

pub(crate) fn search_reader<R: io::Read>(config: &Config, reader: R, source: &Path) -> Result<Vec<Match>, SearchError> {
    let matcher = matcher::build_matcher(&config.pattern, config)?;
    let mut searcher = build_searcher(config);
    let mut results = Vec::new();
    let effective_max = effective_max_count(config.max_count, config.limit);
    let path: Arc<Path> = source.into();
    let sink = CollectSink::new(path, &matcher, &mut results, effective_max);
    searcher.search_reader(&matcher, reader, sink)?;
    Ok(results)
}

pub(crate) fn search_reader_with<R: io::Read, S: MatchSink>(
    config: &Config,
    reader: R,
    source: &Path,
    sink: &mut S,
) -> Result<(), SearchError> {
    let matcher = matcher::build_matcher(&config.pattern, config)?;
    let mut searcher = build_searcher(config);
    let effective_max = effective_max_count(config.max_count, config.limit);
    let path: Arc<Path> = source.into();
    let mut callback = CallbackSink::new(path, &matcher, sink, effective_max);
    searcher.search_reader(&matcher, reader, &mut callback)?;
    Ok(())
}

pub(crate) fn search_slice(config: &Config, slice: &[u8], source: &Path) -> Result<Vec<Match>, SearchError> {
    let matcher = matcher::build_matcher(&config.pattern, config)?;
    let mut searcher = build_searcher(config);
    let mut results = Vec::new();
    let effective_max = effective_max_count(config.max_count, config.limit);
    let path: Arc<Path> = source.into();
    let sink = CollectSink::new(path, &matcher, &mut results, effective_max);
    searcher.search_slice(&matcher, slice, sink)?;
    Ok(results)
}

pub(crate) fn search_slice_with<S: MatchSink>(
    config: &Config,
    slice: &[u8],
    source: &Path,
    sink: &mut S,
) -> Result<(), SearchError> {
    let matcher = matcher::build_matcher(&config.pattern, config)?;
    let mut searcher = build_searcher(config);
    let effective_max = effective_max_count(config.max_count, config.limit);
    let path: Arc<Path> = source.into();
    let mut callback = CallbackSink::new(path, &matcher, sink, effective_max);
    searcher.search_slice(&matcher, slice, &mut callback)?;
    Ok(())
}

pub(crate) fn count(config: &Config) -> Result<u64, SearchError> {
    let matcher = matcher::build_matcher(&config.pattern, config)?;
    let mut searcher = build_searcher(config);
    let mut total = 0_u64;

    for entry in build_walker(config)?.build() {
        let entry = entry?;
        if !is_file_entry(&entry) {
            continue;
        }

        if let Some(limit) = config.limit
            && total >= limit as u64
        {
            break;
        }

        let path = entry.path().to_path_buf();
        let remaining = config.limit.map(|l| {
            let total = usize::try_from(total).unwrap_or(usize::MAX);
            l.saturating_sub(total)
        });
        let effective_max = effective_max_count(config.max_count, remaining);
        let mut sink = CountSink::new(effective_max);
        searcher.search_path(&matcher, &path, &mut sink)?;
        total = total.saturating_add(sink.count());
    }

    if let Some(limit) = config.limit {
        total = total.min(limit as u64);
    }

    Ok(total)
}

pub(crate) fn files_with_matches(config: &Config) -> Result<Vec<PathBuf>, SearchError> {
    let matcher = matcher::build_matcher(&config.pattern, config)?;
    let mut searcher = build_searcher(config);
    let mut files = BTreeSet::new();

    for entry in build_walker(config)?.build() {
        let entry = entry?;
        if !is_file_entry(&entry) {
            continue;
        }

        let path = entry.path().to_path_buf();
        let mut sink = FirstMatchSink::new();
        searcher.search_path(&matcher, &path, &mut sink)?;
        if sink.found() {
            files.insert(path);
        }
    }

    Ok(files.into_iter().collect())
}

pub(crate) fn walk_files(config: &Config) -> Result<Vec<PathBuf>, SearchError> {
    let mut files = Vec::new();

    for entry in build_walker(config)?.build() {
        let entry = entry?;
        if !is_file_entry(&entry) {
            continue;
        }
        files.push(entry.path().to_path_buf());
    }

    Ok(files)
}
