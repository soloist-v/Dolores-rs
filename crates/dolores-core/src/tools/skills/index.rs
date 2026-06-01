use super::metadata::{IndexedSkill, mark_shadowed, parse_skill_file};
use super::util::should_skip_dir;
use super::{SKILL_FILE_NAME, SkillIndex, SkillRoot, SkillRuntime};
use crate::config::ConfigTemplateContext;
use crate::database::crud::common::ensure_column;
use crate::utils::AsPosixPath;
use anyhow::{Context, Result};
use chrono::Utc;
use sqlx::SqlitePool;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

pub(super) async fn create_schema(pool: &SqlitePool) -> Result<()> {
    sqlx::query(
        r#"
        CREATE TABLE IF NOT EXISTS skills (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            description TEXT NOT NULL,
            version TEXT,
            author TEXT,
            license TEXT,
            category TEXT,
            tags_json TEXT NOT NULL DEFAULT '[]',
            platforms_json TEXT NOT NULL DEFAULT '[]',
            requires_toolsets_json TEXT NOT NULL DEFAULT '[]',
            requires_tools_json TEXT NOT NULL DEFAULT '[]',
            fallback_for_toolsets_json TEXT NOT NULL DEFAULT '[]',
            fallback_for_tools_json TEXT NOT NULL DEFAULT '[]',
            config_json TEXT NOT NULL DEFAULT '[]',
            required_environment_variables_json TEXT NOT NULL DEFAULT '[]',
            related_skills_json TEXT NOT NULL DEFAULT '[]',
            root_path TEXT NOT NULL,
            skill_path TEXT NOT NULL,
            relative_path TEXT NOT NULL,
            source TEXT NOT NULL,
            shadowed_by TEXT,
            content_hash TEXT NOT NULL,
            precedence INTEGER NOT NULL DEFAULT 100,
            updated_at INTEGER NOT NULL
        );
        "#,
    )
    .execute(pool)
    .await?;
    ensure_skill_columns(pool).await?;
    sqlx::query(
        r#"
        CREATE VIRTUAL TABLE IF NOT EXISTS skills_fts USING fts5(
            id UNINDEXED,
            name,
            description,
            tags,
            category
        );
        "#,
    )
    .execute(pool)
    .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_skills_name ON skills(name);")
        .execute(pool)
        .await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_skills_shadowed ON skills(shadowed_by);")
        .execute(pool)
        .await?;
    Ok(())
}

async fn ensure_skill_columns(pool: &SqlitePool) -> Result<()> {
    for (column, definition) in [
        ("version", "TEXT"),
        ("author", "TEXT"),
        ("license", "TEXT"),
        ("requires_toolsets_json", "TEXT NOT NULL DEFAULT '[]'"),
        ("fallback_for_toolsets_json", "TEXT NOT NULL DEFAULT '[]'"),
        ("fallback_for_tools_json", "TEXT NOT NULL DEFAULT '[]'"),
        ("config_json", "TEXT NOT NULL DEFAULT '[]'"),
        (
            "required_environment_variables_json",
            "TEXT NOT NULL DEFAULT '[]'",
        ),
    ] {
        ensure_column(pool, "skills", column, definition).await?;
    }
    Ok(())
}

pub(super) async fn reindex_skills(runtime: &SkillRuntime) -> Result<()> {
    for index in &runtime.indexes {
        reindex_skill_index(index).await?;
    }
    Ok(())
}

async fn reindex_skill_index(index: &SkillIndex) -> Result<()> {
    let roots = index.roots.clone();
    let indexed = tokio::task::spawn_blocking(move || scan_skill_roots(&roots)).await??;
    let indexed = mark_shadowed(indexed);
    sqlx::query("DELETE FROM skills_fts")
        .execute(&index.pool)
        .await?;
    sqlx::query("DELETE FROM skills")
        .execute(&index.pool)
        .await?;
    for skill in indexed {
        sqlx::query(
            r#"
            INSERT INTO skills
                (id, name, description, version, author, license, category,
                 tags_json, platforms_json, requires_toolsets_json, requires_tools_json,
                 fallback_for_toolsets_json, fallback_for_tools_json, config_json,
                 required_environment_variables_json, related_skills_json, root_path,
                 skill_path, relative_path, source, shadowed_by, content_hash,
                 precedence, updated_at)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(&skill.id)
        .bind(&skill.name)
        .bind(&skill.description)
        .bind(skill.version.as_deref().unwrap_or(""))
        .bind(skill.author.as_deref().unwrap_or(""))
        .bind(skill.license.as_deref().unwrap_or(""))
        .bind(skill.category.as_deref().unwrap_or(""))
        .bind(serde_json::to_string(&skill.tags)?)
        .bind(serde_json::to_string(&skill.platforms)?)
        .bind(serde_json::to_string(&skill.requires_toolsets)?)
        .bind(serde_json::to_string(&skill.requires_tools)?)
        .bind(serde_json::to_string(&skill.fallback_for_toolsets)?)
        .bind(serde_json::to_string(&skill.fallback_for_tools)?)
        .bind(serde_json::to_string(&skill.config)?)
        .bind(serde_json::to_string(
            &skill.required_environment_variables,
        )?)
        .bind(serde_json::to_string(&skill.related_skills)?)
        .bind(skill.root_path.as_posix_path())
        .bind(skill.skill_path.as_posix_path())
        .bind(&skill.relative_path)
        .bind(&skill.source)
        .bind(skill.shadowed_by.clone())
        .bind(&skill.content_hash)
        .bind(skill.precedence)
        .bind(Utc::now().timestamp_millis())
        .execute(&index.pool)
        .await?;
        sqlx::query(
            r#"
            INSERT INTO skills_fts (id, name, description, tags, category)
            VALUES (?, ?, ?, ?, ?)
            "#,
        )
        .bind(&skill.id)
        .bind(&skill.name)
        .bind(&skill.description)
        .bind(skill.tags.join(" "))
        .bind(skill.category.as_deref().unwrap_or(""))
        .execute(&index.pool)
        .await?;
    }
    Ok(())
}

pub(super) fn workspace_skill_roots(context: &ConfigTemplateContext) -> Vec<SkillRoot> {
    dedupe_roots(vec![SkillRoot {
        source: "workspace",
        path: context.workspace.join(".dolores").join("skills"),
        precedence: 0,
    }])
}

pub(super) fn global_skill_roots(context: &ConfigTemplateContext) -> Vec<SkillRoot> {
    let mut roots = vec![
        SkillRoot {
            source: "global",
            path: context.data_home.join("skills"),
            precedence: 10,
        },
        SkillRoot {
            source: "bundled",
            path: context.exe_dir.join("skills"),
            precedence: 30,
        },
    ];
    if let Some(path) = source_tree_bundled_skill_root() {
        roots.push(SkillRoot {
            source: "bundled",
            path,
            precedence: 31,
        });
    }
    dedupe_roots(roots)
}

fn source_tree_bundled_skill_root() -> Option<PathBuf> {
    #[cfg(debug_assertions)]
    {
        Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../skills"))
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

fn dedupe_roots(roots: Vec<SkillRoot>) -> Vec<SkillRoot> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for root in roots {
        let key = root.path.as_posix_path();
        if seen.insert(key) {
            out.push(root);
        }
    }
    out
}

fn scan_skill_roots(roots: &[SkillRoot]) -> Result<Vec<IndexedSkill>> {
    let mut out = Vec::new();
    for root in roots {
        if !root.path.is_dir() {
            continue;
        }
        scan_skill_root(root, &root.path, &mut out)?;
    }
    Ok(out)
}

fn scan_skill_root(root: &SkillRoot, dir: &Path, out: &mut Vec<IndexedSkill>) -> Result<()> {
    for entry in fs::read_dir(dir).with_context(|| format!("failed to scan {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if should_skip_dir(&name) {
            continue;
        }
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            let skill_md = path.join(SKILL_FILE_NAME);
            if skill_md.is_file() {
                if let Some(skill) = parse_skill_file(root, &path, &skill_md)? {
                    out.push(skill);
                }
            } else {
                scan_skill_root(root, &path, out)?;
            }
        }
    }
    Ok(())
}
