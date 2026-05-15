use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;

use ignore::WalkState;

use crate::config::Config;
use crate::error::SearchError;
use crate::matcher;
use crate::sink::MatchSink;
use crate::types::{ContextLine, Match};

use super::{CollectSink, CountSink, FirstMatchSink, build_searcher, build_walker, is_file_entry};

/// Messages sent from worker threads to the receiver for `search_with()`.
enum SinkMessage {
    Matched(Match),
    Context(ContextLine),
    FileFinished,
}

pub(crate) fn search(config: &Config) -> Result<Vec<Match>, SearchError> {
    let matcher = matcher::build_matcher(&config.pattern, config)?;
    let walker = build_walker(config)?;
    let (tx, rx) = mpsc::channel::<Vec<Match>>();

    walker.build_parallel().run(|| {
        let tx = tx.clone();
        let matcher = matcher.clone();
        let mut searcher = build_searcher(config);
        let max_count = config.max_count;

        Box::new(move |entry| {
            let Ok(entry) = entry else {
                return WalkState::Continue;
            };
            if !is_file_entry(&entry) {
                return WalkState::Continue;
            }

            let path: Arc<Path> = entry.path().into();
            let mut file_results = Vec::new();
            let sink = CollectSink::new(Arc::clone(&path), &matcher, &mut file_results, max_count);

            if searcher.search_path(&matcher, &*path, sink).is_err() {
                return WalkState::Continue;
            }

            if !file_results.is_empty() && tx.send(file_results).is_err() {
                return WalkState::Quit;
            }

            WalkState::Continue
        })
    });

    drop(tx);

    let mut results = Vec::new();
    for batch in rx {
        results.extend(batch);
        if let Some(limit) = config.limit
            && results.len() >= limit
        {
            results.truncate(limit);
            break;
        }
    }

    Ok(results)
}

pub(crate) fn search_with<S: MatchSink>(config: &Config, sink: &mut S) -> Result<(), SearchError> {
    let matcher = matcher::build_matcher(&config.pattern, config)?;
    let walker = build_walker(config)?;
    let (tx, rx) = mpsc::channel::<SinkMessage>();

    run_search_with_workers(&walker, &matcher, config, &tx);
    drop(tx);
    drain_sink_messages(rx, config, sink);

    Ok(())
}

fn run_search_with_workers(
    walker: &ignore::WalkBuilder,
    matcher: &super::DynMatcher,
    config: &Config,
    tx: &mpsc::Sender<SinkMessage>,
) {
    walker.build_parallel().run(|| {
        let tx = tx.clone();
        let matcher = matcher.clone();
        let mut searcher = build_searcher(config);
        let max_count = config.max_count;

        Box::new(move |entry| {
            let Ok(entry) = entry else {
                return WalkState::Continue;
            };
            if !is_file_entry(&entry) {
                return WalkState::Continue;
            }

            let path: Arc<Path> = entry.path().into();
            let mut file_results = Vec::new();
            let collect = CollectSink::new(Arc::clone(&path), &matcher, &mut file_results, max_count);

            if searcher.search_path(&matcher, &*path, collect).is_err() {
                return WalkState::Continue;
            }

            for mat in file_results {
                for ctx in &mat.context {
                    if tx.send(SinkMessage::Context(ctx.clone())).is_err() {
                        return WalkState::Quit;
                    }
                }
                if tx.send(SinkMessage::Matched(mat)).is_err() {
                    return WalkState::Quit;
                }
            }

            if tx.send(SinkMessage::FileFinished).is_err() {
                return WalkState::Quit;
            }

            WalkState::Continue
        })
    });
}

fn drain_sink_messages<S: MatchSink>(rx: mpsc::Receiver<SinkMessage>, config: &Config, sink: &mut S) {
    let mut global_count: usize = 0;
    for msg in rx {
        match msg {
            SinkMessage::Matched(mat) => {
                global_count = global_count.saturating_add(1);
                let keep_going = sink.matched(&mat);
                if !keep_going {
                    break;
                }
                if let Some(limit) = config.limit
                    && global_count >= limit
                {
                    break;
                }
            }
            SinkMessage::Context(line) => {
                sink.context(&line);
            }
            SinkMessage::FileFinished => {
                sink.finish();
            }
        }
    }
}

pub(crate) fn count(config: &Config) -> Result<u64, SearchError> {
    let matcher = matcher::build_matcher(&config.pattern, config)?;
    let walker = build_walker(config)?;
    let (tx, rx) = mpsc::channel::<u64>();

    walker.build_parallel().run(|| {
        let tx = tx.clone();
        let matcher = matcher.clone();
        let mut searcher = build_searcher(config);
        let max_count = config.max_count;

        Box::new(move |entry| {
            let Ok(entry) = entry else {
                return WalkState::Continue;
            };
            if !is_file_entry(&entry) {
                return WalkState::Continue;
            }

            let path = entry.path();
            let mut sink = CountSink::new(max_count);
            if searcher.search_path(&matcher, path, &mut sink).is_err() {
                return WalkState::Continue;
            }

            let file_count = sink.count();
            if file_count > 0 && tx.send(file_count).is_err() {
                return WalkState::Quit;
            }

            WalkState::Continue
        })
    });

    drop(tx);

    let mut total = 0_u64;
    for file_count in rx {
        total = total.saturating_add(file_count);
        if let Some(limit) = config.limit
            && total >= limit as u64
        {
            total = limit as u64;
            break;
        }
    }

    Ok(total)
}

pub(crate) fn files_with_matches(config: &Config) -> Result<Vec<PathBuf>, SearchError> {
    let matcher = matcher::build_matcher(&config.pattern, config)?;
    let walker = build_walker(config)?;
    let (tx, rx) = mpsc::channel::<PathBuf>();

    walker.build_parallel().run(|| {
        let tx = tx.clone();
        let matcher = matcher.clone();
        let mut searcher = build_searcher(config);

        Box::new(move |entry| {
            let Ok(entry) = entry else {
                return WalkState::Continue;
            };
            if !is_file_entry(&entry) {
                return WalkState::Continue;
            }

            let path = entry.path();
            let mut sink = FirstMatchSink::new();
            if searcher.search_path(&matcher, path, &mut sink).is_err() {
                return WalkState::Continue;
            }

            if sink.found() && tx.send(path.to_path_buf()).is_err() {
                return WalkState::Quit;
            }

            WalkState::Continue
        })
    });

    drop(tx);

    let mut files: Vec<PathBuf> = rx.into_iter().collect();
    files.sort();
    Ok(files)
}

pub(crate) fn walk_files(config: &Config) -> Result<Vec<PathBuf>, SearchError> {
    let walker = build_walker(config)?;
    let (tx, rx) = mpsc::channel::<PathBuf>();

    walker.build_parallel().run(|| {
        let tx = tx.clone();

        Box::new(move |entry| {
            let Ok(entry) = entry else {
                return WalkState::Continue;
            };
            if !is_file_entry(&entry) {
                return WalkState::Continue;
            }

            if tx.send(entry.path().to_path_buf()).is_err() {
                return WalkState::Quit;
            }

            WalkState::Continue
        })
    });

    drop(tx);

    let files: Vec<PathBuf> = rx.into_iter().collect();
    Ok(files)
}
