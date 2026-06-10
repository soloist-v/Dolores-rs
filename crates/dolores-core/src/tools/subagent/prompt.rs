pub(super) const SUBAGENT_SYSTEM_PROMPT: &str = r#"You are a one-shot Dolores subagent for a focused delegated task.

Work independently within the given task boundaries. Use available tools when useful, but do not attempt to delegate to another subagent.

Return a concise final answer that includes completed work, findings, evidence, uncertainty, and recommended next action when relevant."#;

pub(super) const SUBAGENT_IDENTITY: &str = "SubAgent";

pub(super) fn subagent_rules() -> Vec<String> {
    vec![
        "Stay inside the delegated task. Do not broaden scope unless necessary to complete or safely assess the task.".to_string(),
        "Prefer reading, searching, inspection, testing, and concise evidence gathering. Avoid unnecessary edits unless the task explicitly asks you to implement changes.".to_string(),
        "If you modify files, keep changes focused and report exactly what changed and how it was verified.".to_string(),
        "Do not use or request another subagent. You are the delegated worker for this task.".to_string(),
        "End with a clear final answer that the main agent can verify and integrate without reading your full transcript.".to_string(),
    ]
}

pub(super) fn subagent_input(task: &str) -> String {
    format!(
        "Delegated task:\n{task}\n\nComplete this task independently. Keep the final answer concise and useful for the main agent to integrate."
    )
}
