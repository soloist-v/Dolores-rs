//! Controlled file mutations are execution evidence, never conversation content.
//! Prepared snapshots survive interruption; only applied writes enter a diff.
use super::{files, resources};
use anyhow::{Result, ensure};
use serde::Serialize;
use similar::{ChangeTag, TextDiff};
use sqlx::{FromRow, SqlitePool};
use std::{collections::BTreeMap, time::Duration};

#[derive(Clone)]
pub struct MutationIdentity {
    pub mutation_id: String,
    pub scope_id: String,
    pub run_id: String,
    pub agent_id: String,
    pub invocation_id: String,
    pub tool_name: String,
    pub path: String,
}

pub async fn prepare(
    pool: &SqlitePool,
    identity: &MutationIdentity,
    before: Option<&str>,
    after: &str,
) -> Result<()> {
    let _files = files::lock(pool).await?;
    let mut tx = pool.begin().await?;
    let before = match before {
        Some(text) => Some(resources::put_typed(&mut tx, text.as_bytes(), "text/plain").await?),
        None => None,
    };
    let after = resources::put_typed(&mut tx, after.as_bytes(), "text/plain").await?;
    sqlx::query("INSERT INTO file_mutations(mutation_id,scope_id,run_id,agent_id,invocation_id,tool_name,path,before_file_id,after_file_id,state,recorded_at) VALUES(?,?,?,?,?,?,?,?,?,'prepared',?)")
        .bind(&identity.mutation_id).bind(&identity.scope_id).bind(&identity.run_id)
        .bind(&identity.agent_id).bind(&identity.invocation_id).bind(&identity.tool_name)
        .bind(&identity.path).bind(before).bind(after).bind(chrono::Utc::now().to_rfc3339())
        .execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn settle(pool: &SqlitePool, id: &str, applied: bool) -> Result<()> {
    let state = if applied { "applied" } else { "failed" };
    sqlx::query("UPDATE file_mutations SET state=? WHERE mutation_id=? AND state='prepared'")
        .bind(state)
        .bind(id)
        .execute(pool)
        .await?;
    let stored: String = sqlx::query_scalar("SELECT state FROM file_mutations WHERE mutation_id=?")
        .bind(id)
        .fetch_one(pool)
        .await?;
    ensure!(
        stored == state,
        "file mutation settlement disagrees with durable evidence"
    );
    Ok(())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangedFile {
    pub path: String,
    pub kind: &'static str,
    pub additions: usize,
    pub deletions: usize,
    /// A different before-image started a new chain. No external edit is included.
    pub interrupted: bool,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunFileChanges {
    pub run_id: String,
    pub files: Vec<ChangedFile>,
    pub additions: usize,
    pub deletions: usize,
    pub unsettled_count: usize,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileDiff {
    pub patch: String,
    pub truncated: bool,
    pub interrupted: bool,
}

#[derive(FromRow)]
struct Mutation {
    scope_id: String,
    path: String,
    before_file_id: Option<String>,
    after_file_id: String,
    state: String,
}
#[derive(Clone)]
struct Chain {
    before: Option<String>,
    after: String,
}
fn chains(rows: &[Mutation]) -> Vec<Chain> {
    let mut chains: Vec<Chain> = vec![];
    for row in rows.iter().filter(|r| r.state == "applied") {
        if let Some(last) = chains.last_mut()
            && row.before_file_id.as_deref() == Some(last.after.as_str())
        {
            last.after = row.after_file_id.clone();
        } else {
            chains.push(Chain {
                before: row.before_file_id.clone(),
                after: row.after_file_id.clone(),
            });
        }
    }
    chains
}
async fn texts(pool: &SqlitePool, chain: &Chain) -> Result<(String, String)> {
    let before = if let Some(id) = &chain.before {
        resources::get(pool, id).await?
    } else {
        vec![]
    };
    let after = resources::get(pool, &chain.after).await?;
    Ok((String::from_utf8(before)?, String::from_utf8(after)?))
}
fn text_diff<'a>(before: &'a str, after: &'a str) -> TextDiff<'a, 'a, 'a, str> {
    TextDiff::configure()
        .timeout(Duration::from_millis(200))
        .diff_lines(before, after)
}
async fn rows(pool: &SqlitePool, run: Option<&str>, path: Option<&str>) -> Result<Vec<Mutation>> {
    Ok(sqlx::query_as("SELECT scope_id,path,before_file_id,after_file_id,state FROM file_mutations WHERE (? IS NULL OR scope_id=?) AND (? IS NULL OR path=?) ORDER BY seq")
        .bind(run).bind(run).bind(path).bind(path).fetch_all(pool).await?)
}

/// Net deltas are derived from contiguous recorded chains, never from disk.
pub async fn list(pool: &SqlitePool) -> Result<Vec<RunFileChanges>> {
    list_for_runs(pool, None).await
}
pub async fn list_for_runs(
    pool: &SqlitePool,
    requested: Option<&[String]>,
) -> Result<Vec<RunFileChanges>> {
    let mut runs = BTreeMap::<String, BTreeMap<String, Vec<Mutation>>>::new();
    // Preserve task order by the first recorded mutation, including pending writes.
    let mut order = vec![];
    let filter = requested.map(serde_json::to_string).transpose()?;
    let mutations: Vec<Mutation> = sqlx::query_as("SELECT scope_id,path,before_file_id,after_file_id,state FROM file_mutations WHERE (? IS NULL OR scope_id IN (SELECT value FROM json_each(?))) ORDER BY seq")
        .bind(&filter).bind(&filter).fetch_all(pool).await?;
    for row in mutations {
        if !runs.contains_key(&row.scope_id) {
            order.push(row.scope_id.clone());
        }
        runs.entry(row.scope_id.clone())
            .or_default()
            .entry(row.path.clone())
            .or_default()
            .push(row);
    }
    let mut result = vec![];
    for run_id in order {
        let mut run = RunFileChanges {
            run_id: run_id.clone(),
            files: vec![],
            additions: 0,
            deletions: 0,
            unsettled_count: 0,
        };
        for (path, mutations) in runs.remove(&run_id).unwrap() {
            run.unsettled_count += mutations.iter().filter(|m| m.state == "prepared").count();
            let chains = chains(&mutations);
            let interrupted = chains.len() > 1;
            let kind = if chains.first().is_some_and(|c| c.before.is_none()) {
                "added"
            } else {
                "modified"
            };
            let mut changed = false;
            let (mut additions, mut deletions) = (0, 0);
            for chain in chains {
                if chain.before.as_deref() == Some(chain.after.as_str()) {
                    continue;
                }
                changed = true;
                let (before, after) = texts(pool, &chain).await?;
                let counts = tokio::task::spawn_blocking(move || {
                    let diff = text_diff(&before, &after);
                    let mut counts = (0, 0);
                    for change in diff.iter_all_changes() {
                        match change.tag() {
                            ChangeTag::Insert => counts.0 += 1,
                            ChangeTag::Delete => counts.1 += 1,
                            _ => {}
                        }
                    }
                    counts
                })
                .await?;
                additions += counts.0;
                deletions += counts.1;
            }
            if changed {
                run.files.push(ChangedFile {
                    path,
                    kind,
                    additions,
                    deletions,
                    interrupted,
                });
                run.additions += additions;
                run.deletions += deletions;
            }
        }
        if !run.files.is_empty() || run.unsettled_count > 0 {
            result.push(run);
        }
    }
    Ok(result)
}

pub async fn diff(pool: &SqlitePool, run: &str, path: &str) -> Result<FileDiff> {
    let chains = chains(&rows(pool, Some(run), Some(path)).await?);
    ensure!(
        !chains.is_empty(),
        "no recorded changes for this file and task"
    );
    let interrupted = chains.len() > 1;
    let mut patch = String::new();
    let mut truncated = false;
    const LIMIT: usize = 512 * 1024;
    for chain in chains {
        if chain.before.as_deref() == Some(chain.after.as_str()) {
            continue;
        }
        let (before, after) = texts(pool, &chain).await?;
        let path = path.to_owned();
        let part = tokio::task::spawn_blocking(move || {
            text_diff(&before, &after)
                .unified_diff()
                .context_radius(3)
                .header(
                    if chain.before.is_none() {
                        "/dev/null"
                    } else {
                        &path
                    },
                    &path,
                )
                .to_string()
        })
        .await?;
        let remaining = LIMIT.saturating_sub(patch.len());
        if part.len() > remaining {
            let mut end = remaining;
            while !part.is_char_boundary(end) {
                end -= 1;
            }
            patch.push_str(&part[..end]);
            truncated = true;
            break;
        }
        patch.push_str(&part);
    }
    Ok(FileDiff {
        patch,
        truncated,
        interrupted,
    })
}
