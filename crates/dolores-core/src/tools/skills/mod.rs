use crate::config::ConfigTemplateContext;
use crate::database::crud::common::open_sqlite_pool;
use crate::tools::ToolSpec;
use anyhow::Result;
use serde_json::{Value, json};
use sqlx::SqlitePool;
use std::path::PathBuf;

mod index;
mod metadata;
mod query;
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
) -> Result<Vec<ToolSpec>> {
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
        skill_search_tool(runtime.clone()),
        skill_view_tool(runtime),
    ])
}

fn skill_search_tool(runtime: SkillRuntime) -> ToolSpec {
    let mut tool = ToolSpec::new(
        "skill_search",
        SKILL_SEARCH_HELP,
        json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Natural language keywords describing the task or workflow. Use \"all\" or \"*\" to list available skills."
                },
                "limit": {
                    "type": "integer",
                    "description": "Maximum results to return. Defaults to 5 and is capped at 20."
                }
            },
            "required": ["query"]
        }),
        move |arguments: Value| {
            let runtime = runtime.clone();
            async move { query::skill_search(runtime, arguments).await }
        },
    );
    tool.is_readonly = true;
    tool
}

fn skill_view_tool(runtime: SkillRuntime) -> ToolSpec {
    let mut tool = ToolSpec::new(
        "skill_view",
        SKILL_VIEW_HELP,
        json!({
            "type": "object",
            "properties": {
                "name": {
                    "type": "string",
                    "description": "Skill name returned by skill_search."
                },
                "id": {
                    "type": "string",
                    "description": "Optional exact skill id returned by skill_search."
                },
                "file_path": {
                    "type": "string",
                    "description": "Optional file inside the skill directory, such as SKILL.md or references/checklist.md. Defaults to SKILL.md."
                }
            },
            "required": []
        }),
        move |arguments: Value| {
            let runtime = runtime.clone();
            async move { view::skill_view(runtime, arguments).await }
        },
    );
    tool.is_readonly = true;
    tool
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn test_context(root: &Path) -> ConfigTemplateContext {
        ConfigTemplateContext {
            data_home: root.join("data"),
            workspace: root.join("workspace"),
            config_dir: root.join("config"),
            exe_dir: root.join("bin"),
            session_id: "sid".into(),
            session_dir: root.join("data/sessions/sid"),
            private_dir: root.join("data/sessions/sid/private"),
            process_dir: root.join("data/sessions/sid/processes"),
        }
    }

    async fn write_skill(root: &Path, name: &str, body: &str) {
        let dir = root.join(name);
        tokio::fs::create_dir_all(&dir).await.unwrap();
        tokio::fs::write(dir.join(SKILL_FILE_NAME), body)
            .await
            .unwrap();
    }

    async fn create_test_skill_tools(ctx: ConfigTemplateContext) -> Vec<ToolSpec> {
        let global_pool = open_sqlite_pool(&ctx.data_home.join("data.sqlite"))
            .await
            .unwrap();
        create_skill_tools(ctx, global_pool).await.unwrap()
    }

    #[tokio::test]
    async fn skill_search_and_view_load_local_skill() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = test_context(tmp.path());
        let skills_root = ctx.data_home.join("skills");
        write_skill(
            &skills_root,
            "code-review",
            r#"---
name: code-review
description: Review Rust code changes for regressions and missing tests.
version: 1.0.0
author: Dolores
license: MIT
metadata:
  dolores:
    category: engineering
    tags: [rust, review, testing]
---

# Code Review Skill

Inspect diffs and report findings first.
"#,
        )
        .await;

        let tools = create_test_skill_tools(ctx).await;
        let search = tools
            .iter()
            .find(|tool| tool.name == "skill_search")
            .unwrap();
        let result = search
            .run(json!({"query": "rust review", "limit": 3}))
            .await
            .unwrap();
        assert_eq!(result["count"], 1);
        assert_eq!(result["results"][0]["name"], "code-review");

        let view = tools.iter().find(|tool| tool.name == "skill_view").unwrap();
        let loaded = view.run(json!({"name": "code-review"})).await.unwrap();
        assert!(
            loaded["content"]
                .as_str()
                .unwrap()
                .contains("findings first")
        );
        assert_eq!(loaded["tags"], json!(["rust", "review", "testing"]));
    }

    #[tokio::test]
    async fn skill_search_reindexes_new_skill_in_same_session() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = test_context(tmp.path());
        let skills_root = ctx.data_home.join("skills");
        let tools = create_test_skill_tools(ctx).await;
        let search = tools
            .iter()
            .find(|tool| tool.name == "skill_search")
            .unwrap();

        write_skill(
            &skills_root,
            "browser-automation",
            r#"---
name: browser-automation
description: Drive browser workflows and inspect dynamic pages.
version: 1.0.0
author: Dolores
license: MIT
metadata:
  dolores:
    tags: [browser, automation]
---

# Browser Automation Skill
"#,
        )
        .await;

        let result = search.run(json!({"query": "browser"})).await.unwrap();
        assert_eq!(result["count"], 1);
        assert_eq!(result["results"][0]["name"], "browser-automation");
    }

    #[tokio::test]
    async fn skill_search_all_lists_available_skills() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = test_context(tmp.path());
        write_skill(
            &ctx.data_home.join("skills"),
            "code-review",
            r#"---
name: code-review
description: Review code changes.
version: 1.0.0
author: Dolores
license: MIT
metadata:
  dolores:
    tags: [review]
---

# Code Review
"#,
        )
        .await;

        let tools = create_test_skill_tools(ctx).await;
        let search = tools
            .iter()
            .find(|tool| tool.name == "skill_search")
            .unwrap();
        let result = search.run(json!({"query": "all"})).await.unwrap();
        let results = result["results"].as_array().unwrap();
        assert!(results.iter().any(|item| item["name"] == "code-review"));
    }

    #[tokio::test]
    async fn workspace_skill_uses_workspace_index_and_shadows_global_skill() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = test_context(tmp.path());
        let workspace_db = ctx.workspace.join(".dolores").join("skills.sqlite");
        let global_db = ctx.data_home.join("data.sqlite");
        write_skill(
            &ctx.data_home.join("skills"),
            "code-review",
            r#"---
name: code-review
description: Global code review workflow.
version: 1.0.0
author: Dolores
license: MIT
metadata:
  dolores:
    tags: [review]
---

# Global Code Review
"#,
        )
        .await;
        write_skill(
            &ctx.workspace.join(".dolores").join("skills"),
            "code-review",
            r#"---
name: code-review
description: Workspace code review workflow.
version: 1.0.0
author: Dolores
license: MIT
metadata:
  dolores:
    tags: [review]
---

# Workspace Code Review
"#,
        )
        .await;

        let tools = create_test_skill_tools(ctx).await;
        let search = tools
            .iter()
            .find(|tool| tool.name == "skill_search")
            .unwrap();
        let result = search.run(json!({"query": "review"})).await.unwrap();
        assert_eq!(result["count"], 1);
        assert_eq!(result["results"][0]["source"], "workspace");

        let view = tools.iter().find(|tool| tool.name == "skill_view").unwrap();
        let loaded = view.run(json!({"name": "code-review"})).await.unwrap();
        assert!(
            loaded["content"]
                .as_str()
                .unwrap()
                .contains("Workspace Code Review")
        );

        let global_pool = open_sqlite_pool(&global_db).await.unwrap();
        let global_workspace_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM skills WHERE source = 'workspace'")
                .fetch_one(&global_pool)
                .await
                .unwrap();
        assert_eq!(global_workspace_count, 0);

        let workspace_pool = open_sqlite_pool(&workspace_db).await.unwrap();
        let workspace_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM skills WHERE source = 'workspace'")
                .fetch_one(&workspace_pool)
                .await
                .unwrap();
        assert_eq!(workspace_count, 1);
    }

    #[cfg(debug_assertions)]
    #[tokio::test]
    async fn bundled_skill_creator_is_indexed_from_source_tree() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = test_context(tmp.path());
        let tools = create_test_skill_tools(ctx).await;
        let search = tools
            .iter()
            .find(|tool| tool.name == "skill_search")
            .unwrap();

        let result = search
            .run(json!({"query": "all", "limit": 20}))
            .await
            .unwrap();
        let results = result["results"].as_array().unwrap();
        assert!(
            results
                .iter()
                .any(|item| item["name"] == "skill-creator" && item["source"] == "bundled"),
            "{result}"
        );
    }
}
