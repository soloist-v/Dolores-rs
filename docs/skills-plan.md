# Dolores Skills Plan

## Summary

Dolores should adopt a simplified version of Hermes' skill system:

- Keep the system prompt stable and small.
- Store skill metadata in SQLite as the source of truth for discovery.
- Let the model discover relevant skills through tools.
- Load full skill instructions only when needed.
- Keep skill files editable and inspectable in the workspace or Dolores data directory.

The goal is progressive disclosure: the model first sees only the existence of the skill system, then uses SQLite-backed search to find candidates, then uses view to load the exact skill or supporting file it needs.

## Goals

- Avoid placing all skill names, descriptions, and paths in the system prompt.
- Preserve prompt cache stability across sessions and skill updates.
- Support many skills without increasing every request's token cost.
- Make skills first-class local documents, not hidden code.
- Allow skills to include references, scripts, templates, and assets.
- Allow dynamically created or imported skills to become searchable in the same session.
- Keep the first implementation simple enough to build and debug quickly.

## Non-Goals

- No remote skill marketplace in the first version.
- No vector database requirement in the first version.
- No automatic skill creation or curation in the first version.
- No plugin skill namespace in the first version.
- No complex activation policy beyond platform/capability filtering.

## Directory Layout

Recommended local layout:

```text
<dolores-data>/
  skills/
    code-review/
      SKILL.md
      references/
      scripts/
      templates/
      assets/
    browser-automation/
      SKILL.md
```

Workspace-specific skills can be added later:

```text
<workspace>/
  .dolores/
    skills/
      project-release/
        SKILL.md
```

Search order:

1. Workspace skills.
2. User/global Dolores skills.
3. Bundled read-only skills.

Discovery should not scan these directories on every request. The directories are indexed into SQLite, and tool behavior should use the database first.

When names collide, workspace skills win. The index should record shadowed skills so tool results can make collisions visible when useful.

## SKILL.md Format

Use YAML frontmatter plus Markdown body. Dolores uses the `metadata.dolores`
namespace as the only supported metadata namespace:

```markdown
---
name: code-review
description: Review code changes.
version: 1.0.0
author: Dolores
license: MIT
platforms: [windows, linux, macos]
metadata:
  dolores:
    category: engineering
    tags: [code, review, testing]
    related_skills: []
    requires_toolsets: []
    requires_tools: [read_file, shell_command]
    fallback_for_toolsets: []
    fallback_for_tools: []
    config: []
required_environment_variables: []
---

# Code Review Skill

## When to Use

Use this when the user asks for a review or wants risk analysis before merging.

## Procedure

1. Inspect the diff and relevant surrounding code.
2. Prioritize correctness, regressions, security, and missing tests.
3. Report findings first with file and line references.

## Pitfalls

- Do not summarize before findings.
- Do not propose broad refactors unless they directly reduce risk.

## Verification

Confirm which tests were inspected or run.
```

Required fields:

- `name`
- `description`

Optional fields:

- `version`
- `author`
- `license`
- `platforms`
- `metadata.dolores.category`
- `metadata.dolores.tags`
- `metadata.dolores.related_skills`
- `metadata.dolores.requires_toolsets`
- `metadata.dolores.requires_tools`
- `metadata.dolores.fallback_for_toolsets`
- `metadata.dolores.fallback_for_tools`
- `metadata.dolores.config`
- `required_environment_variables`

Tags should be treated as first-class search metadata, not just display labels. Use normalized, stable, domain-oriented tags such as `rust`, `desktop`, `browser`, `review`, `windows`, `multimodal`, or `debugging`.

Keep `description` short. It is used for search and result ranking.

## Storage

Use SQLite for the skill index.

SQLite is the source of truth for skill discovery. Files are the source of truth for skill content. This lets Dolores add, edit, import, or download skills during a session and make them immediately searchable by updating the database.

Suggested table:

```sql
CREATE TABLE skills (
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
    updated_at INTEGER NOT NULL
);
```

Suggested FTS table:

```sql
CREATE VIRTUAL TABLE skills_fts USING fts5(
    name,
    description,
    tags,
    category,
    content='skills',
    content_rowid='rowid'
);
```

The first version can use SQLite FTS5 / BM25 over `name`, `description`, `tags`, and `category`. That is enough for good discovery without embeddings.

Recommended `source` values:

- `workspace`
- `global`
- `bundled`
- `market`
- `generated`

Future marketplace support should download or materialize a skill locally, then index it into the same SQLite tables. There should not be a separate market-only retrieval path in model-facing tools.

## Prompt Design

The system prompt should not contain the skill catalog.

It should not contain skill names, descriptions, paths, tags, or category lists. Those belong in SQLite and are discovered through tools.

It should contain only stable guidance:

```text
Dolores has a local skill system. When a task may benefit from specialized workflow knowledge, use skill_search to find relevant skills, then skill_view to load the selected skill. Do not assume a skill's instructions until you have loaded it.
```

This keeps the prompt stable even when skills are added, deleted, renamed, or edited.

## Tools

### skill_search

Search SQLite-indexed skill metadata.

Input:

```json
{
  "query": "code review rust tests",
  "limit": 5
}
```

Output:

```json
{
  "results": [
    {
      "name": "code-review",
      "description": "Review code changes for bugs, regressions, and missing tests.",
      "category": "engineering",
      "tags": ["code", "review", "testing"],
      "score": -3.21,
      "source": "global"
    }
  ]
}
```

Rules:

- Default `limit` should be small, such as 5.
- Results should include enough metadata for selection.
- Results should not include full `SKILL.md` content.
- Incompatible skills should be hidden by default.
- Results should include `root_path` only if the model needs it for file/script execution; otherwise prefer `skill_dir` or a stable skill id in `skill_view`.
- Search should use normalized tags as a ranked signal, not only free-text description matching.

### skill_view

Load a skill or one supporting file.

Input:

```json
{
  "name": "code-review",
  "file_path": "SKILL.md"
}
```

Output:

```json
{
  "name": "code-review",
  "file_path": "SKILL.md",
  "skill_dir": "D:/.../skills/code-review",
  "content": "...",
  "linked_files": {
    "references": ["references/checklist.md"],
    "scripts": ["scripts/collect-diff.ps1"],
    "templates": ["templates/review.md"]
  }
}
```

Rules:

- Default `file_path` is `SKILL.md`.
- Relative paths are resolved inside the skill directory.
- Path traversal must be rejected.
- Tool output should tell the model to resolve relative paths against `skill_dir`.

### skill_reindex

Optional developer/admin tool for rebuilding the index.

Input:

```json
{
  "scope": "all"
}
```

Output:

```json
{
  "indexed": 18,
  "skipped": 1,
  "errors": []
}
```

The first implementation can also reindex automatically at startup and when a skill directory mtime changes.

When Dolores or an agent creates, edits, imports, or downloads a skill, it should update the SQLite index immediately. The next `skill_search` in the same session should be able to find it.

## Indexing

Indexing steps:

1. Walk configured skill roots.
2. Find every `SKILL.md`.
3. Parse YAML frontmatter.
4. Validate required fields.
5. Compute content hash.
6. Store metadata in SQLite.
7. Update FTS rows.

The database should be updated transactionally. A skill should not appear in search until its metadata row and FTS row agree.

Skip directories:

- `.git`
- `.github`
- `.archive`
- `node_modules`
- `target`
- `.venv`
- `__pycache__`

If YAML parsing fails, keep the skill out of search and report it in `skill_reindex`.

If a skill file is deleted, moved, or shadowed, the index should be updated before returning search results. A lightweight directory manifest or mtime/hash check is enough for the first version.

## Activation Flow

Natural language task:

1. Model receives user request.
2. If specialized knowledge may help, model calls `skill_search`.
3. Model selects one or more relevant skills.
4. Model calls `skill_view` for each selected skill.
5. Model follows loaded skill instructions.
6. If the skill references files, model calls `skill_view(name, file_path)`.

Slash-command style activation can be added later:

```text
/code-review review this diff
```

Internally, this should load the skill and inject it as user-visible task context, not mutate the stable system prompt.

## Model Context Behavior

Loaded skill content is ordinary conversation context for the current session. It should not be inserted into the permanent system prompt.

Recommended behavior:

- `skill_search` results stay small.
- `skill_view` content enters the current turn like any other tool result.
- Long supporting files are loaded only by explicit `file_path`.
- If context reset happens, the recovery prompt can instruct the model to inspect docs and use `skill_search` again if needed.

Because discovery is database-backed, a context reset does not need to preserve a skill catalog in prompt text. The model can always rediscover skills with `skill_search`.

## Capability Filtering

Skill visibility should consider:

- Current OS.
- Enabled tools.
- Model capabilities.

Examples:

- A desktop-control skill can require `computer_use`.
- A multimodal inspection skill can require vision support.
- A Windows-only automation skill can declare `platforms: [windows]`.

The first version can implement this with simple metadata filters. More advanced fallback rules can come later.

## Comparison With Hermes

Hermes:

- Puts a compact skill index in the system prompt.
- Uses `skills_list` and `skill_view` for progressive disclosure.
- Supports slash commands for direct skill loading.
- Uses metadata for platform and toolset gating.

Dolores simplified version:

- Does not put the catalog in the system prompt.
- Uses `skill_search` as the discovery entry point.
- Uses `skill_view` for full content and supporting files.
- Uses SQLite as the authoritative skill discovery layer.
- Stores normalized tags and metadata for BM25 ranking.
- Keeps the system prompt stable for better cache behavior.
- Lets newly created or imported skills become available immediately by updating the index.

## Implementation Phases

### Phase 1: Local Read-Only Skills

- Add skill directory config.
- Add SQLite metadata table and FTS index.
- Implement startup reindex.
- Add `skill_search`.
- Add `skill_view`.
- Add minimal system prompt guidance.

### Phase 2: Workspace Skills

- Add workspace `.dolores/skills` root.
- Define precedence and collision handling.
- Add reindex trigger when workspace changes.

### Phase 3: Skill Management

- Add create/edit/delete/archive operations if needed.
- Add validation command.
- Add UI for browsing installed skills.
- Update SQLite immediately after every skill mutation.

### Phase 4: Optional Advanced Discovery

- Add embedding-based reranking if FTS quality becomes insufficient.
- Add remote import sources.
- Add skill bundles.
- Add usage statistics.
- Add market import by downloading skills locally and indexing them into the same SQLite tables.

## Open Decisions

- Whether workspace skills should be enabled by default.
- Whether bundled skills should be copied to user data or served read-only.
- Whether `skill_search` should be always-enabled or configurable.
- Whether slash-command activation is needed in the first version.
- Whether skill usage should be recorded in conversation history metadata.
- Whether `root_path` should be exposed in `skill_search` results or only in `skill_view`.

## Recommended First Cut

Build only:

- `skills` table.
- FTS metadata search.
- `skill_search`.
- `skill_view`.
- Startup indexing.
- Immediate index update after skill creation/import.
- Stable one-paragraph system prompt rule.

This captures the useful part of Hermes without importing the full lifecycle, marketplace, curation, and slash-command complexity.
