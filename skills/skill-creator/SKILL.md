---
name: skill-creator
description: Create and maintain Dolores skills.
version: 1.0.0
author: Dolores
license: MIT
platforms: [windows, linux, macos]
metadata:
  dolores:
    category: system
    tags: [skills, authoring, workflow, documentation]
    related_skills: []
    requires_tools: [read_file, write_file, edit_file, list_files, skill_search, skill_view]
---

# Skill Creator

## When to Use

Use this skill when the user wants to create, revise, install, or organize a Dolores skill.
Also use it when a task reveals a reusable workflow that should become local skill knowledge.

## Core Rule

A skill is a local directory containing `SKILL.md`.
The `SKILL.md` file is the source of truth for the skill instructions.
The SQLite index is only a searchable metadata cache.

## Location Choice

Choose the narrowest useful scope:

- Workspace skill: `<workspace>/.dolores/skills/<skill-name>/SKILL.md`
- Global user skill: `<data_home>/skills/<skill-name>/SKILL.md`
- Bundled system skill: `<exe_dir>/skills/<skill-name>/SKILL.md`

Prefer workspace skills for project-specific workflows.
Prefer global skills for reusable personal workflows.
Bundled skills are system-provided and should not be edited unless the user is developing Dolores itself.

Use lowercase kebab-case directory names, such as `code-review` or `release-checklist`.

## Required Format

Every `SKILL.md` should start with YAML frontmatter:

```markdown
---
name: skill-name
description: One short sentence.
version: 1.0.0
author: Your Name
license: MIT
platforms: [windows, linux, macos]
metadata:
  dolores:
    category: engineering
    tags: [tag-one, tag-two]
    related_skills: []
    requires_toolsets: []
    requires_tools: [read_file, shell_command]
    fallback_for_toolsets: []
    fallback_for_tools: []
    config: []
required_environment_variables: []
---

# Skill Name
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

Keep `description` concise because it is used for search ranking.
Use tags that a model might naturally search for, not only human taxonomy labels.

## Writing Guidelines

Write skills as operational instructions, not marketing copy.
A good skill usually contains:

- `When to Use`
- `Inputs to Inspect`
- `Procedure`
- `Output Shape`
- `Verification`
- `Pitfalls`

Keep the body focused on decisions and workflow knowledge that are hard to infer from code alone.
Do not copy large generic documentation into a skill.
Put long references in `references/`, reusable scripts in `scripts/`, templates in `templates/`, and assets in `assets/`.

## Creation Procedure

1. Clarify the intended scope if it is ambiguous.
2. Pick the target directory using the location rules above.
3. Check whether a skill with the same `name` already exists with `skill_search`.
4. Create or edit `<skill-dir>/SKILL.md`.
5. Add supporting files only when they are directly useful.
6. Validate the skill by running `skill_search` with likely search terms.
7. Load it with `skill_view` and confirm the returned content is the intended version.

## Updating Existing Skills

When updating a skill:

- Preserve useful existing instructions.
- Remove stale or contradictory guidance.
- Keep metadata aligned with the new purpose.
- Prefer small, clear edits over broad rewrites.

If the same skill name exists in multiple scopes, remember that workspace skills shadow global or bundled skills.

## Output to User

After creating or updating a skill, report:

- Skill name
- Skill path
- Scope
- Main behavior added or changed
- Validation result

Do not paste the entire skill unless the user asks for it.
