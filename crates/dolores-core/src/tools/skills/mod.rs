use crate::config::ConfigTemplateContext;
use crate::database::crud::open_sqlite_pool;
use crate::tools::ToolHandler;
use anyhow::Result;
use sqlx::SqlitePool;
use std::path::PathBuf;

mod index;
mod metadata;
mod query;
mod search;
mod util;
mod view;

pub(super) const DEFAULT_SEARCH_LIMIT: i64 = 5;
pub(super) const MAX_SEARCH_LIMIT: i64 = 20;
pub(super) const MAX_LINKED_FILES: usize = 100;
pub(super) const SKILL_FILE_NAME: &str = "SKILL.md";

const SKILL_SEARCH_HELP: &str = "Search local Dolores skills by metadata. Skills are indexed in SQLite; results include concise metadata only. Use skill_view to load the selected skill instructions or supporting files.";
const SKILL_VIEW_HELP: &str = "Load a Dolores skill's SKILL.md content or one supporting file. Use this after skill_search selects a relevant skill. Relative file paths are resolved inside the skill directory.";

#[derive(Clone)]
pub(super) struct SkillRuntime {
    pub(super) indexes: Vec<SkillIndex>,
}

#[derive(Clone)]
pub(super) struct SkillIndex {
    pub(super) pool: SqlitePool,
    pub(super) roots: Vec<SkillRoot>,
}

#[derive(Debug, Clone)]
pub(super) struct SkillRoot {
    pub(super) source: &'static str,
    pub(super) path: PathBuf,
    pub(super) precedence: i64,
}

pub async fn create_skill_tools(
    config_context: ConfigTemplateContext,
    global_pool: SqlitePool,
) -> Result<Vec<Box<dyn ToolHandler>>> {
    let workspace_pool = open_sqlite_pool(
        &config_context
            .workspace
            .join(".dolores")
            .join("skills.sqlite"),
    )
    .await?;
    index::create_schema(&workspace_pool).await?;
    index::create_schema(&global_pool).await?;
    let runtime = SkillRuntime {
        indexes: vec![
            SkillIndex {
                pool: workspace_pool,
                roots: index::workspace_skill_roots(&config_context),
            },
            SkillIndex {
                pool: global_pool,
                roots: index::global_skill_roots(&config_context),
            },
        ],
    };
    index::reindex_skills(&runtime).await?;
    Ok(vec![
        search::skill_search_tool(runtime.clone()),
        view::skill_view_tool(runtime),
    ])
}
