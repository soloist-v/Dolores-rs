use dioxus::prelude::*;
use dolores_core::runtime::{AgentRuntime, AgentRuntimeOptions, RuntimeHandle};
use dolores_core::storage::ChatItemRecord;
use std::sync::Arc;

const STYLE: &str = r#"
html, body, #main {
  margin: 0;
  width: 100%;
  height: 100%;
  font-family: Inter, Segoe UI, Arial, sans-serif;
  color: #23272f;
  background: #f7f7f4;
}
.shell {
  display: grid;
  grid-template-columns: 280px 1fr;
  height: 100vh;
}
.sidebar {
  border-right: 1px solid #deded8;
  background: #ffffff;
  display: flex;
  flex-direction: column;
  min-width: 0;
}
.sidebar-header {
  padding: 18px 16px 6px;
  font-weight: 700;
  font-size: 16px;
}
.runtime-status {
  padding: 0 16px 10px;
  color: #777970;
  font-size: 12px;
}
.session-list {
  overflow: auto;
  padding: 6px;
}
.session {
  width: 100%;
  border: 0;
  background: transparent;
  text-align: left;
  padding: 10px;
  border-radius: 8px;
  cursor: pointer;
  color: inherit;
}
.session:hover, .session.active {
  background: #ecece7;
}
.session-title {
  font-size: 14px;
  font-weight: 600;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.session-meta {
  margin-top: 4px;
  color: #777970;
  font-size: 12px;
}
.main {
  min-width: 0;
  height: 100vh;
  display: flex;
  flex-direction: column;
}
.timeline {
  flex: 1;
  overflow: auto;
  padding: 24px min(7vw, 72px);
}
.empty {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 24px;
}
.empty-inner {
  width: min(720px, 100%);
}
.empty-title {
  font-size: 28px;
  font-weight: 700;
  margin-bottom: 18px;
}
.composer-wrap {
  padding: 14px min(7vw, 72px) 20px;
  border-top: 1px solid #deded8;
  background: rgba(247, 247, 244, 0.96);
}
.composer {
  display: grid;
  grid-template-columns: 1fr auto;
  gap: 10px;
  width: 100%;
}
.composer textarea {
  resize: vertical;
  min-height: 52px;
  max-height: 180px;
  border: 1px solid #cbc9bf;
  border-radius: 8px;
  padding: 12px;
  font: inherit;
  background: white;
}
.composer button {
  align-self: end;
  border: 0;
  border-radius: 8px;
  padding: 0 18px;
  height: 48px;
  background: #276ef1;
  color: white;
  font-weight: 700;
  cursor: pointer;
}
.item {
  margin: 0 auto 14px;
  max-width: 840px;
}
.bubble {
  border: 1px solid #deded8;
  border-radius: 8px;
  background: white;
  padding: 12px 14px;
  white-space: pre-wrap;
}
.user .bubble {
  background: #e9f0ff;
  border-color: #c9d8ff;
}
.assistant .bubble {
  background: #ffffff;
}
.thinking summary, .tool summary {
  cursor: pointer;
  color: #62645c;
  font-size: 13px;
  margin-bottom: 6px;
}
.thinking .bubble {
  color: #5f6259;
  background: #fbfbf8;
}
.tool .bubble {
  font-family: ui-monospace, SFMono-Regular, Consolas, monospace;
  font-size: 12px;
  overflow-x: auto;
}
.status {
  font-size: 12px;
  color: #777970;
  margin-left: 6px;
}
"#;

#[derive(Clone, PartialEq)]
struct SessionRow {
    id: String,
    title: String,
    status: String,
}

fn main() {
    dioxus::launch(App);
}

#[component]
fn App() -> Element {
    let input = use_signal(String::new);
    let selected_session = use_signal(|| Option::<String>::None);
    let sessions = use_signal(seed_sessions);
    let timeline = use_signal(Vec::<ChatItemRecord>::new);
    let has_messages = !timeline().is_empty();

    rsx! {
        style { "{STYLE}" }
        div { class: "shell",
            aside { class: "sidebar",
                div { class: "sidebar-header", "Dolores" }
                div { class: "session-list",
                    for session in sessions().iter() {
                        button {
                            class: if selected_session().as_deref() == Some(session.id.as_str()) { "session active" } else { "session" },
                            onclick: {
                                let id = session.id.clone();
                                let mut selected_session = selected_session;
                                move |_| selected_session.set(Some(id.clone()))
                            },
                            div { class: "session-title", "{session.title}" }
                            div { class: "session-meta", "{session.status}" }
                        }
                    }
                }
            }
            main { class: "main",
                if has_messages {
                    Timeline { items: timeline() }
                    div { class: "composer-wrap",
                        Composer {
                            input,
                            on_submit: move |text: String| {
                                append_local_user_message(timeline, text);
                            }
                        }
                    }
                } else {
                    div { class: "empty",
                        div { class: "empty-inner",
                            div { class: "empty-title", "What should Dolores work on?" }
                            Composer {
                                input,
                                on_submit: move |text: String| {
                                    append_local_user_message(timeline, text);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn Timeline(items: Vec<ChatItemRecord>) -> Element {
    let latest_thinking_id = items
        .iter()
        .rev()
        .find(|item| item.kind == "thinking")
        .map(|item| item.id);

    rsx! {
        div { class: "timeline",
            for item in items.iter() {
                ChatItemView {
                    item: item.clone(),
                    expand_thinking: latest_thinking_id == Some(item.id),
                }
            }
        }
    }
}

#[component]
fn ChatItemView(item: ChatItemRecord, expand_thinking: bool) -> Element {
    let class_name = match item.kind.as_str() {
        "thinking" => "item thinking",
        "tool" => "item tool",
        _ if item.role.as_deref() == Some("user") => "item user",
        _ => "item assistant",
    };
    rsx! {
        div { class: "{class_name}",
            match item.kind.as_str() {
                "thinking" => rsx! {
                    details { open: expand_thinking,
                        summary { "Thinking" span { class: "status", "{item.status}" } }
                        div { class: "bubble", "{item.content}" }
                    }
                },
                "tool" => rsx! {
                    details {
                        summary { "Tool: {item.content}" span { class: "status", "{item.status}" } }
                        div { class: "bubble", "{pretty_json(&item.metadata)}" }
                    }
                },
                _ => rsx! {
                    div { class: "bubble", "{item.content}" }
                },
            }
        }
    }
}

#[component]
fn Composer(input: Signal<String>, on_submit: EventHandler<String>) -> Element {
    rsx! {
        div { class: "composer",
            textarea {
                value: "{input()}",
                placeholder: "Message Dolores",
                oninput: move |event| input.set(event.value()),
                onkeydown: move |event| {
                    if event.key() == Key::Enter && !event.modifiers().shift() {
                        let text = input().trim().to_string();
                        if !text.is_empty() {
                            input.set(String::new());
                            on_submit.call(text);
                        }
                    }
                },
            }
            button {
                onclick: move |_| {
                    let text = input().trim().to_string();
                    if !text.is_empty() {
                        input.set(String::new());
                        on_submit.call(text);
                    }
                },
                "Send"
            }
        }
    }
}

fn append_local_user_message(mut timeline: Signal<Vec<ChatItemRecord>>, text: String) {
    let seq = timeline().last().map(|item| item.seq + 1).unwrap_or(1);
    let item = ChatItemRecord {
        id: seq,
        session_id: "local-preview".into(),
        seq,
        ts: chrono::Utc::now().to_rfc3339(),
        kind: "message".into(),
        role: Some("user".into()),
        turn: None,
        generation_id: 0,
        reboot_depth: 0,
        phase: "main".into(),
        content: text,
        status: "complete".into(),
        tool_call_id: None,
        stream_kind: None,
        metadata: serde_json::json!({}),
    };
    timeline.write().push(item);
}

fn seed_sessions() -> Vec<SessionRow> {
    vec![SessionRow {
        id: "local-preview".into(),
        title: "New session".into(),
        status: "ready".into(),
    }]
}

fn pretty_json(value: &serde_json::Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".into())
}
