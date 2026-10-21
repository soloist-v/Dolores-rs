use super::index::reindex_skills;
use super::query::load_skill_record;
use super::util::{empty_string_to_null, parse_json_array};
use super::{MAX_LINKED_FILES, SKILL_FILE_NAME, SKILL_VIEW_HELP, SkillRuntime};
use crate::tools::core::error::ToolError;
use crate::tools::{Invocation, SideEffect, ToolOutput, ToolSchema};
use crate::utils::AsPosixPath;
use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

pub(super) fn skill_view_tool(runtime: SkillRuntime) -> crate::tools::Tool {
    (SkillView { runtime }).into_tool()
}

struct SkillView {
    runtime: SkillRuntime,
}

impl SkillView {
    pub(crate) fn into_tool(self) -> crate::tools::Tool {
        let name = ({ "skill_view" }).to_string();
        let schema = {
            ToolSchema {
                name: name.as_str().to_string(),
                description: SKILL_VIEW_HELP.to_string(),
                parameters: json!({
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
                strict: None,
            }
        };
        let mut metadata = crate::tools::ToolMetadata::new(schema, "skills");
        metadata.policy.parallel_safe = true;
        metadata.policy.side_effect = SideEffect::Read;
        metadata.policy.idempotent = true;
        crate::tools::Tool::client(metadata, self)
    }
}

#[async_trait]
impl crate::tools::ToolExecutor for SkillView {
    async fn execute(&self, args: Value, _ctx: &Invocation) -> Result<ToolOutput, ToolError> {
        Ok(ToolOutput::Json(
            skill_view(self.runtime.clone(), args).await?,
        ))
    }
}

async fn skill_view(runtime: SkillRuntime, arguments: Value) -> Result<Value> {
    reindex_skills(&runtime).await?;
    let id = arguments
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let name = arguments
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if id.is_none() && name.is_none() {
        bail!("skill_view requires either id or name");
    }
    let file_path = arguments
        .get("file_path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(SKILL_FILE_NAME);
    let skill = load_skill_record(&runtime, id, name).await?;
    let skill_dir = PathBuf::from(&skill.skill_path);
    let target = resolve_skill_file(&skill_dir, file_path)?;
    let content = tokio::fs::read_to_string(&target).await.with_context(|| {
        format!(
            "failed to read skill file {} for skill {}",
            target.display(),
            skill.name
        )
    })?;
    let linked_files = linked_files(&skill_dir)?;

    Ok(json!({
        "id": skill.id,
        "name": skill.name,
        "description": skill.description,
        "category": empty_string_to_null(skill.category),
        "tags": parse_json_array(skill.tags_json),
        "source": skill.source,
        "file_path": file_path,
        "skill_dir": skill_dir.as_posix_path(),
        "content": content,
        "linked_files": linked_files,
        "usage_hint": "Resolve relative paths in this skill against skill_dir. To inspect a linked file, call skill_view with the same name or id and file_path."
    }))
}

fn resolve_skill_file(skill_dir: &Path, file_path: &str) -> Result<PathBuf> {
    let relative = PathBuf::from(file_path);
    if relative.is_absolute() {
        bail!("skill_view file_path must be relative to the skill directory");
    }
    if relative
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        bail!("skill_view file_path must not contain '..'");
    }
    let target = skill_dir.join(relative);
    let skill_root = fs::canonicalize(skill_dir)
        .with_context(|| format!("skill directory does not exist: {}", skill_dir.display()))?;
    let resolved = fs::canonicalize(&target)
        .with_context(|| format!("skill file does not exist: {}", target.display()))?;
    if !resolved.starts_with(&skill_root) {
        bail!("skill_view file_path escapes the skill directory");
    }
    if !resolved.is_file() {
        bail!("skill_view target is not a file: {}", resolved.display());
    }
    Ok(resolved)
}

fn linked_files(skill_dir: &Path) -> Result<Value> {
    let mut map = serde_json::Map::new();
    for dirname in ["references", "scripts", "templates", "assets"] {
        let dir = skill_dir.join(dirname);
        if !dir.is_dir() {
            continue;
        }
        let mut files = Vec::new();
        collect_relative_files(skill_dir, &dir, &mut files)?;
        files.sort();
        if files.len() > MAX_LINKED_FILES {
            files.truncate(MAX_LINKED_FILES);
        }
        if !files.is_empty() {
            map.insert(dirname.to_string(), json!(files));
        }
    }
    Ok(Value::Object(map))
}

fn collect_relative_files(root: &Path, dir: &Path, files: &mut Vec<String>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            collect_relative_files(root, &path, files)?;
        } else if file_type.is_file() {
            files.push(path.strip_prefix(root).unwrap_or(&path).as_posix_path());
        }
    }
    Ok(())
}
