use crate::{BrowserError, Operation, RefRegistry};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawDocument {
    pub document_id: String,
    pub url: String,
    pub title: String,
    pub nodes: Vec<RawNode>,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub selection: Option<Vec<String>>,
    #[serde(default)]
    pub raw_value: Option<Value>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawNode {
    pub id: String,
    pub tag: String,
    pub depth: usize,
    pub text: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub attributes: BTreeMap<String, String>,
    pub visible: bool,
    pub disabled: bool,
    pub value: Option<String>,
    pub checked: Option<bool>,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub parts: Vec<RawPart>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RawPart {
    Text(String),
    Child(String),
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Actionability {
    pub connected: bool,
    pub visible: bool,
    pub enabled: bool,
    pub hit: bool,
    #[serde(default)]
    pub covering: String,
    pub x: f64,
    pub y: f64,
}

pub fn check_actionability(state: Actionability) -> Result<Value, BrowserError> {
    let error = if !state.connected {
        Some(("detached", "Element is no longer attached".to_owned()))
    } else if !state.visible {
        Some((
            "not_visible",
            "Element is hidden or outside the viewport after scrolling".to_owned(),
        ))
    } else if !state.enabled {
        Some(("disabled", "Element is disabled".to_owned()))
    } else if !state.hit {
        Some((
            "obscured",
            format!("Element is covered by {}", state.covering),
        ))
    } else {
        None
    };
    if let Some((code, message)) = error {
        return Err(BrowserError::new(code, message));
    }
    Ok(serde_json::json!({"x":state.x,"y":state.y}))
}

#[derive(Default)]
pub struct DomEngine {
    pub(crate) refs: RefRegistry,
    pub(crate) snapshots: BTreeMap<String, crate::document::SnapshotBaseline>,
}

impl DomEngine {
    pub fn prepare(&mut self, document: &str, operation: Operation) -> Result<Value, BrowserError> {
        operation.validate()?;
        self.refs.begin_document(document);
        let mut value = serde_json::to_value(operation).expect("operation serializes");
        for field in ["locator", "scope", "source", "destination"] {
            if let Some(locator) = value.get(field).and_then(Value::as_str) {
                value[field] = match crate::locator::parse(locator)? {
                    crate::locator::Locator::Reference(reference) => {
                        Value::String(format!("node:{}", self.refs.resolve(document, reference)?))
                    }
                    crate::locator::Locator::Css(selector) => Value::String(selector.into()),
                    crate::locator::Locator::Text { text, exact } => {
                        serde_json::json!({"by":"text","text":text,"exact":exact,"caseSensitive":exact})
                    }
                };
            }
        }
        Ok(value)
    }
}

pub(crate) fn role(node: &RawNode) -> String {
    if let Some(role) = node.attributes.get("role").filter(|role| !role.is_empty()) {
        return role.split_whitespace().next().unwrap().into();
    }
    match node.tag.as_str() {
        "a" if node.attributes.contains_key("href") => "link",
        "button" | "summary" => "button",
        "textarea" => "textbox",
        "select" if node.attributes.contains_key("multiple") => "listbox",
        "select" => "combobox",
        "option" => "option",
        "input" => match node
            .attributes
            .get("type")
            .map(String::as_str)
            .unwrap_or("text")
        {
            "button" | "submit" | "reset" | "image" => "button",
            "checkbox" => "checkbox",
            "radio" => "radio",
            "range" => "slider",
            "number" => "spinbutton",
            "file" => "fileinput",
            "search" => "searchbox",
            _ => "textbox",
        },
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => "heading",
        "img" => "img",
        "nav" => "navigation",
        "main" => "main",
        "aside" => "complementary",
        "form" => "form",
        "table" => "table",
        "tr" => "row",
        "th" if node
            .attributes
            .get("scope")
            .is_some_and(|s| matches!(s.as_str(), "row" | "rowgroup")) =>
        {
            "rowheader"
        }
        "th" => "columnheader",
        "td" => "cell",
        "ul" | "ol" => "list",
        "li" => "listitem",
        "iframe" => "iframe",
        "dialog" => "dialog",
        "progress" => "progressbar",
        "p" => "paragraph",
        "article" => "article",
        "section" => "region",
        "pre" | "code" => "code",
        _ => "generic",
    }
    .into()
}

pub(crate) fn name(node: &RawNode) -> String {
    node.attributes
        .get("aria-label")
        .filter(|name| !name.trim().is_empty())
        .or_else(|| (!node.label.trim().is_empty()).then_some(&node.label))
        .or_else(|| node.attributes.get("alt"))
        .or_else(|| node.attributes.get("title"))
        .or_else(|| node.attributes.get("placeholder"))
        .unwrap_or(&node.text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(500)
        .collect()
}

pub(crate) fn is_interactive(node: &RawNode, role: &str) -> bool {
    matches!(
        role,
        "button"
            | "link"
            | "textbox"
            | "searchbox"
            | "checkbox"
            | "radio"
            | "combobox"
            | "listbox"
            | "slider"
            | "spinbutton"
            | "fileinput"
            | "menuitem"
            | "tab"
            | "switch"
            | "treeitem"
    ) || node.attributes.contains_key("contenteditable")
        || node
            .attributes
            .get("tabindex")
            .is_some_and(|value| value != "-1")
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyChord {
    pub key: String,
    pub code: String,
    pub modifiers: u8,
    pub windows_virtual_key_code: u32,
}

pub fn parse_key(chord: &str) -> Result<KeyChord, BrowserError> {
    let mut parts = chord.split('+').collect::<Vec<_>>();
    let key = parts
        .pop()
        .filter(|key| !key.is_empty())
        .ok_or_else(|| BrowserError::invalid("A key is required"))?;
    let mut modifiers = 0;
    for modifier in parts {
        modifiers |= match modifier.to_ascii_lowercase().as_str() {
            "alt" => 1,
            "control" | "ctrl" => 2,
            "meta" | "command" | "cmd" => 4,
            "shift" => 8,
            _ => {
                return Err(BrowserError::invalid(format!(
                    "Unknown key modifier {modifier}"
                )));
            }
        };
    }
    let (key, code, number) = match key {
        "Enter" => ("Enter".into(), "Enter".into(), 13),
        "Tab" => ("Tab".into(), "Tab".into(), 9),
        "Escape" | "Esc" => ("Escape".into(), "Escape".into(), 27),
        "Backspace" => ("Backspace".into(), "Backspace".into(), 8),
        "Delete" => ("Delete".into(), "Delete".into(), 46),
        "Space" => (" ".into(), "Space".into(), 32),
        "ArrowLeft" => (key.into(), key.into(), 37),
        "ArrowUp" => (key.into(), key.into(), 38),
        "ArrowRight" => (key.into(), key.into(), 39),
        "ArrowDown" => (key.into(), key.into(), 40),
        "Home" => (key.into(), key.into(), 36),
        "End" => (key.into(), key.into(), 35),
        "PageUp" => (key.into(), key.into(), 33),
        "PageDown" => (key.into(), key.into(), 34),
        key if key.chars().count() == 1 => {
            let ch = key.chars().next().unwrap();
            (
                key.into(),
                if ch.is_ascii_alphabetic() {
                    format!("Key{}", ch.to_ascii_uppercase())
                } else if ch.is_ascii_digit() {
                    format!("Digit{ch}")
                } else {
                    String::new()
                },
                ch.to_ascii_uppercase() as u32,
            )
        }
        _ => {
            return Err(BrowserError::invalid(
                "Unsupported key; use a character, navigation key, Enter, Tab, Escape, Backspace or Delete",
            ));
        }
    };
    Ok(KeyChord {
        key,
        code,
        modifiers,
        windows_virtual_key_code: number,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keyboard_chords_and_actionability_have_explicit_errors() {
        assert_eq!(parse_key("Control+Shift+a").unwrap().modifiers, 10);
        assert!(parse_key("SuperDuper+a").is_err());
        assert_eq!(
            check_actionability(Actionability {
                connected: true,
                visible: true,
                enabled: true,
                hit: false,
                covering: "div.modal".into(),
                x: 0.0,
                y: 1.0
            })
            .unwrap_err()
            .code,
            "obscured"
        );
    }
    #[test]
    fn new_wasm_instances_cannot_reuse_old_document_references() {
        fn snapshot(engine: &mut DomEngine, raw: RawDocument) -> String {
            engine
                .observe(
                    raw,
                    serde_json::from_value(
                        serde_json::json!({"action":"snapshot","interactive":true,"format":"json"}),
                    )
                    .unwrap(),
                )
                .unwrap()["nodes"][0]["reference"]
                .as_str()
                .unwrap()
                .into()
        }
        let make = |doc: &str| RawDocument {
            document_id: doc.into(),
            url: "https://example.com".into(),
            title: "test".into(),
            nodes: vec![RawNode {
                id: "1".into(),
                tag: "button".into(),
                depth: 0,
                text: "Save".into(),
                label: String::new(),
                attributes: BTreeMap::new(),
                visible: true,
                disabled: false,
                value: None,
                checked: None,
                parent: None,
                parts: vec![],
            }],
            truncated: false,
            scope: None,
            selection: None,
            raw_value: None,
        };
        let first = snapshot(&mut DomEngine::default(), make("first"));
        let mut new_engine = DomEngine::default();
        let second = snapshot(&mut new_engine, make("second"));
        assert_ne!(first, second);
        assert!(
            new_engine
                .prepare("second", Operation::Focus { locator: first })
                .is_err()
        );
    }
}
