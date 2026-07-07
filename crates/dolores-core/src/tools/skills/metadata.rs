use super::util::{extract_frontmatter, fnv1a64, normalize_meta_text, split_list_text};
use super::SkillRoot;
use crate::utils::AsPosixPath;
use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub(super) struct IndexedSkill {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) description: String,
    pub(super) version: Option<String>,
    pub(super) author: Option<String>,
    pub(super) license: Option<String>,
    pub(super) category: Option<String>,
    pub(super) tags: Vec<String>,
    pub(super) platforms: Vec<String>,
    pub(super) requires_toolsets: Vec<String>,
    pub(super) requires_tools: Vec<String>,
    pub(super) fallback_for_toolsets: Vec<String>,
    pub(super) fallback_for_tools: Vec<String>,
    pub(super) config: Vec<Value>,
    pub(super) required_environment_variables: Vec<Value>,
    pub(super) related_skills: Vec<String>,
    pub(super) root_path: PathBuf,
    pub(super) skill_path: PathBuf,
    pub(super) relative_path: String,
    pub(super) source: String,
    pub(super) content_hash: String,
    pub(super) precedence: i64,
    pub(super) shadowed_by: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct SkillFrontmatter {
    name: Option<String>,
    description: Option<String>,
    version: Option<String>,
    author: Option<String>,
    license: Option<String>,
    #[serde(default)]
    platforms: StringList,
    #[serde(default)]
    metadata: Option<SkillMetadata>,
    #[serde(default)]
    required_environment_variables: Vec<Value>,
}

#[derive(Debug, Deserialize, Default)]
struct SkillMetadata {
    #[serde(default)]
    dolores: Option<SkillDoloresMetadata>,
}

#[derive(Debug, Deserialize, Default)]
struct SkillDoloresMetadata {
    #[serde(default)]
    tags: StringList,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    requires_toolsets: StringList,
    #[serde(default)]
    requires_tools: StringList,
    #[serde(default)]
    fallback_for_toolsets: StringList,
    #[serde(default)]
    fallback_for_tools: StringList,
    #[serde(default)]
    config: Vec<Value>,
    #[serde(default)]
    related_skills: StringList,
}

#[derive(Debug, Clone, Default)]
struct StringList(Vec<String>);

impl<'de> Deserialize<'de> for StringList {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        Ok(Self(match value {
            Value::Null => Vec::new(),
            Value::String(text) => split_list_text(&text),
            Value::Array(items) => items
                .into_iter()
                .filter_map(|item| item.as_str().map(normalize_meta_text))
                .filter(|text| !text.is_empty())
                .collect(),
            other => other.as_str().map(split_list_text).unwrap_or_else(Vec::new),
        }))
    }
}

pub(super) fn parse_skill_file(
    root: &SkillRoot,
    skill_dir: &Path,
    skill_md: &Path,
) -> Result<Option<IndexedSkill>> {
    let content = fs::read_to_string(skill_md)
        .with_context(|| format!("failed to read skill {}", skill_md.display()))?;
    let Some(frontmatter_text) = extract_frontmatter(&content) else {
        return Ok(None);
    };
    let frontmatter: SkillFrontmatter = serde_yaml::from_str(frontmatter_text)
        .with_context(|| format!("failed to parse skill frontmatter {}", skill_md.display()))?;
    let name = frontmatter
        .name
        .as_deref()
        .map(normalize_meta_text)
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| {
            skill_dir
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string()
        });
    let Some(description) = frontmatter
        .description
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
    else {
        return Ok(None);
    };
    let dolores = frontmatter
        .metadata
        .as_ref()
        .and_then(|m| m.dolores.as_ref());
    let category = dolores
        .and_then(|m| m.category.as_deref())
        .map(normalize_meta_text)
        .filter(|text| !text.is_empty());
    let tags = dolores.map(|m| m.tags.0.clone()).unwrap_or_default();
    let requires_toolsets = dolores
        .map(|m| m.requires_toolsets.0.clone())
        .unwrap_or_default();
    let requires_tools = dolores
        .map(|m| m.requires_tools.0.clone())
        .unwrap_or_default();
    let fallback_for_toolsets = dolores
        .map(|m| m.fallback_for_toolsets.0.clone())
        .unwrap_or_default();
    let fallback_for_tools = dolores
        .map(|m| m.fallback_for_tools.0.clone())
        .unwrap_or_default();
    let config = dolores.map(|m| m.config.clone()).unwrap_or_default();
    let related_skills = dolores
        .map(|m| m.related_skills.0.clone())
        .unwrap_or_default();
    let relative_path = skill_dir
        .strip_prefix(&root.path)
        .unwrap_or(skill_dir)
        .as_posix_path();
    let root_path = root.path.clone();
    let skill_path = skill_dir.to_path_buf();
    let content_hash = fnv1a64(content.as_bytes());
    let id = fnv1a64(
        format!(
            "{}:{}:{}",
            root.source,
            root_path.as_posix_path(),
            relative_path
        )
        .as_bytes(),
    );
    Ok(Some(IndexedSkill {
        id,
        name,
        description,
        version: normalize_optional(frontmatter.version),
        author: normalize_optional(frontmatter.author),
        license: normalize_optional(frontmatter.license),
        category,
        tags,
        platforms: frontmatter.platforms.0,
        requires_toolsets,
        requires_tools,
        fallback_for_toolsets,
        fallback_for_tools,
        config,
        required_environment_variables: frontmatter.required_environment_variables,
        related_skills,
        root_path,
        skill_path,
        relative_path,
        source: root.source.to_string(),
        content_hash,
        precedence: root.precedence,
        shadowed_by: None,
    }))
}

pub(super) fn mark_shadowed(mut skills: Vec<IndexedSkill>) -> Vec<IndexedSkill> {
    skills.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then(a.precedence.cmp(&b.precedence))
            .then(a.relative_path.cmp(&b.relative_path))
    });
    let mut winner_by_name: HashMap<String, String> = HashMap::new();
    for skill in &mut skills {
        let key = skill.name.to_lowercase();
        if let Some(winner) = winner_by_name.get(&key) {
            skill.shadowed_by = Some(winner.clone());
        } else {
            winner_by_name.insert(key, skill.id.clone());
        }
    }
    skills
}

fn normalize_optional(value: Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(normalize_meta_text)
        .filter(|text| !text.is_empty())
}
