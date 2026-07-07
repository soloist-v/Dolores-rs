use super::index::reindex_skills;
use super::util::{fts_query, parse_json_array};
use super::{DEFAULT_SEARCH_LIMIT, MAX_SEARCH_LIMIT, SkillRuntime};
use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use sqlx::{Row, SqlitePool};
use std::collections::{HashMap, HashSet};

pub(super) async fn skill_search(runtime: SkillRuntime, arguments: Value) -> Result<Value> {
    reindex_skills(&runtime).await?;
    let query = arguments
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if query.is_empty() {
        bail!("skill_search query must not be empty");
    }
    let limit = arguments
        .get("limit")
        .and_then(Value::as_i64)
        .unwrap_or(DEFAULT_SEARCH_LIMIT)
        .clamp(1, MAX_SEARCH_LIMIT);
    let mut rows = Vec::new();
    for index in &runtime.indexes {
        if is_list_all_query(query) {
            rows.extend(list_all_pool(&index.pool, limit).await?);
        } else {
            rows.extend(search_pool(&index.pool, query, limit).await?);
        }
    }
    let rows = shadow_and_sort_rows(rows, limit as usize);
    let results = rows
        .into_iter()
        .map(SkillSearchRow::into_json)
        .collect::<Vec<_>>();

    Ok(json!({
        "query": query,
        "count": results.len(),
        "limit": limit,
        "results": results,
        "hint": "Use skill_view with a result name or id to load SKILL.md. Use skill_view(name, file_path) for linked files."
    }))
}

fn is_list_all_query(query: &str) -> bool {
    matches!(query.trim().to_ascii_lowercase().as_str(), "all" | "*")
}

async fn list_all_pool(pool: &SqlitePool, limit: i64) -> Result<Vec<SkillSearchRow>> {
    let rows = sqlx::query(
        r#"
        SELECT id, name, description, category, tags_json, source, root_path, skill_path,
               relative_path, precedence, 0.0 AS score
        FROM skills
        WHERE shadowed_by IS NULL
        ORDER BY precedence ASC, name ASC
        LIMIT ?
        "#,
    )
    .bind(limit)
    .fetch_all(pool)
    .await?;

    rows.into_iter().map(SkillSearchRow::from_row).collect()
}

async fn search_pool(pool: &SqlitePool, query: &str, limit: i64) -> Result<Vec<SkillSearchRow>> {
    let fts_query = fts_query(query);
    let rows = if let Some(fts_query) = fts_query {
        sqlx::query(
            r#"
            SELECT s.id, s.name, s.description, s.category, s.tags_json, s.source,
                   s.root_path, s.skill_path, s.relative_path, s.precedence,
                   bm25(skills_fts) AS score
            FROM skills_fts
            JOIN skills s ON s.id = skills_fts.id
            WHERE skills_fts MATCH ? AND s.shadowed_by IS NULL
            ORDER BY score ASC, s.precedence ASC, s.name ASC
            LIMIT ?
            "#,
        )
        .bind(fts_query)
        .bind(limit)
        .fetch_all(pool)
        .await?
    } else {
        Vec::new()
    };

    let rows = if rows.is_empty() {
        like_search(pool, query, limit).await?
    } else {
        rows
    };

    rows.into_iter().map(SkillSearchRow::from_row).collect()
}

async fn like_search(
    pool: &SqlitePool,
    query: &str,
    limit: i64,
) -> Result<Vec<sqlx::sqlite::SqliteRow>> {
    let pattern = format!("%{}%", query.replace('%', "\\%").replace('_', "\\_"));
    Ok(sqlx::query(
        r#"
        SELECT id, name, description, category, tags_json, source, root_path, skill_path,
               relative_path, precedence, 0.0 AS score
        FROM skills
        WHERE shadowed_by IS NULL
          AND (name LIKE ? ESCAPE '\' OR description LIKE ? ESCAPE '\'
               OR tags_json LIKE ? ESCAPE '\' OR category LIKE ? ESCAPE '\')
        ORDER BY precedence ASC, name ASC
        LIMIT ?
        "#,
    )
    .bind(&pattern)
    .bind(&pattern)
    .bind(&pattern)
    .bind(&pattern)
    .bind(limit)
    .fetch_all(pool)
    .await?)
}

#[derive(Clone)]
struct SkillSearchRow {
    id: String,
    name: String,
    description: String,
    category: Option<String>,
    tags_json: String,
    source: String,
    skill_path: String,
    relative_path: String,
    precedence: i64,
    score: f64,
}

impl SkillSearchRow {
    fn from_row(row: sqlx::sqlite::SqliteRow) -> Result<Self> {
        Ok(Self {
            id: row.get("id"),
            name: row.get("name"),
            description: row.get("description"),
            category: row
                .try_get::<String, _>("category")
                .ok()
                .filter(|s| !s.is_empty()),
            tags_json: row.get("tags_json"),
            source: row.get("source"),
            skill_path: row.get("skill_path"),
            relative_path: row.get("relative_path"),
            precedence: row.try_get("precedence").unwrap_or(100),
            score: row.try_get("score").unwrap_or(0.0),
        })
    }

    fn into_json(self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "description": self.description,
            "category": self.category,
            "tags": parse_json_array(self.tags_json),
            "score": self.score,
            "source": self.source,
            "skill_dir": self.skill_path,
            "relative_path": self.relative_path,
        })
    }
}

fn shadow_and_sort_rows(mut rows: Vec<SkillSearchRow>, limit: usize) -> Vec<SkillSearchRow> {
    let mut shadow_order = rows.clone();
    shadow_order.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then(a.precedence.cmp(&b.precedence))
            .then(a.relative_path.cmp(&b.relative_path))
    });
    let mut winner_by_name = HashMap::new();
    for row in shadow_order {
        winner_by_name
            .entry(row.name.to_lowercase())
            .or_insert(row.id);
    }
    let winner_ids = winner_by_name.into_values().collect::<HashSet<_>>();
    rows.retain(|row| winner_ids.contains(&row.id));
    rows.sort_by(|a, b| {
        a.score
            .total_cmp(&b.score)
            .then(a.precedence.cmp(&b.precedence))
            .then(a.name.cmp(&b.name))
    });
    rows.truncate(limit);
    rows
}

pub(super) struct SkillRecord {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) description: String,
    pub(super) category: String,
    pub(super) tags_json: String,
    pub(super) source: String,
    pub(super) skill_path: String,
}

pub(super) async fn load_skill_record(
    runtime: &SkillRuntime,
    id: Option<&str>,
    name: Option<&str>,
) -> Result<SkillRecord> {
    for index in &runtime.indexes {
        if let Some(record) = load_skill_record_from_pool(&index.pool, id, name).await? {
            return Ok(record);
        }
    }
    Err(anyhow!("skill not found"))
}

async fn load_skill_record_from_pool(
    pool: &SqlitePool,
    id: Option<&str>,
    name: Option<&str>,
) -> Result<Option<SkillRecord>> {
    let row = if let Some(id) = id {
        sqlx::query(
            r#"
            SELECT id, name, description, category, tags_json, source, skill_path
            FROM skills
            WHERE id = ?
            "#,
        )
        .bind(id)
        .fetch_optional(pool)
        .await?
    } else if let Some(name) = name {
        sqlx::query(
            r#"
            SELECT id, name, description, category, tags_json, source, skill_path
            FROM skills
            WHERE name = ? AND shadowed_by IS NULL
            ORDER BY precedence ASC, name ASC
            LIMIT 1
            "#,
        )
        .bind(name)
        .fetch_optional(pool)
        .await?
    } else {
        None
    };
    let Some(row) = row else {
        return Ok(None);
    };
    Ok(Some(SkillRecord {
        id: row.get("id"),
        name: row.get("name"),
        description: row.get("description"),
        category: row.try_get("category").unwrap_or_default(),
        tags_json: row.get("tags_json"),
        source: row.get("source"),
        skill_path: row.get("skill_path"),
    }))
}
