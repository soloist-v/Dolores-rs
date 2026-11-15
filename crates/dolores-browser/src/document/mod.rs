//! Deterministic page observations. All drivers supply the same bounded DOM facts;
//! references, queries, rendering and version-bound pagination live here.
mod pagination;
mod query;
mod read;
mod render;
mod snapshot;
mod text;
use crate::dom::{is_interactive, name, role};
use crate::{
    BrowserError, DomEngine, Operation, PageQuery, RawDocument, RawPart, ReadFormat, RefRegistry,
    SnapshotFormat, TextMatch,
};
use pagination::{finish, page_items, page_start};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

fn hash(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        write!(&mut output, "{byte:02x}").expect("String writes cannot fail");
    }
    output
}
fn normalize(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn clip(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}
fn is_table(role: &str) -> bool {
    matches!(role, "table" | "grid" | "treegrid")
}
fn invalid(message: &str) -> BrowserError {
    BrowserError::invalid(message)
}

struct Document {
    raw: RawDocument,
    index: BTreeMap<String, usize>,
    revision: String,
    ends: Vec<usize>,
    row_counts: Vec<usize>,
}
pub(crate) struct SnapshotBaseline {
    revision: String,
    nodes: Vec<Value>,
}
impl Document {
    fn new(raw: RawDocument) -> Result<Self, BrowserError> {
        let index: BTreeMap<_, _> = raw
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id.clone(), i))
            .collect();
        let malformed = |message| BrowserError::new("invalid_dom", message);
        if raw.document_id.is_empty()
            || raw.document_id.len() > 256
            || raw.nodes.len() > 20000
            || index.len() != raw.nodes.len()
        {
            return Err(malformed(
                "DOM facts require a bounded document and unique node identities",
            ));
        }
        for (i, node) in raw.nodes.iter().enumerate() {
            let mut children = BTreeSet::new();
            for part in &node.parts {
                if let RawPart::Child(id) = part {
                    if !children.insert(id) {
                        return Err(malformed("DOM facts contain a repeated child"));
                    }
                    if let Some(child) = index.get(id) {
                        if *child <= i
                            || raw.nodes[*child].parent.as_deref() != Some(node.id.as_str())
                            || raw.nodes[*child].depth != node.depth.saturating_add(1)
                        {
                            return Err(malformed(
                                "DOM facts contain a cycle or inconsistent parent relationship",
                            ));
                        }
                    }
                }
            }
        }
        if raw
            .scope
            .as_ref()
            .is_some_and(|id| !raw.nodes.is_empty() && !index.contains_key(id))
        {
            return Err(malformed(
                "Observation scope does not belong to its DOM facts",
            ));
        }
        let revision = hash(&serde_json::to_vec(&raw).expect("DOM facts serialize"));
        let mut ends = vec![raw.nodes.len(); raw.nodes.len()];
        let mut stack: Vec<usize> = vec![];
        for (i, node) in raw.nodes.iter().enumerate() {
            while stack
                .last()
                .is_some_and(|j| raw.nodes[*j].depth >= node.depth)
            {
                ends[stack.pop().unwrap()] = i;
            }
            stack.push(i);
        }
        let mut row_counts = vec![0usize; raw.nodes.len()];
        let mut owners = vec![None; raw.nodes.len()];
        for (i, node) in raw.nodes.iter().enumerate() {
            let parent = node
                .parent
                .as_ref()
                .and_then(|p| index.get(p))
                .copied()
                .filter(|p| *p < i);
            owners[i] = if is_table(&role(node)) {
                Some(i)
            } else {
                parent.and_then(|p| owners[p])
            };
            if node.visible && role(node) == "row" {
                if let Some(owner) = owners[i] {
                    row_counts[owner] += 1;
                }
            }
        }
        Ok(Self {
            raw,
            index,
            revision,
            ends,
            row_counts,
        })
    }
    fn parent(&self, i: usize) -> Option<usize> {
        self.raw.nodes[i]
            .parent
            .as_ref()
            .and_then(|id| self.index.get(id))
            .copied()
    }
    fn ancestors(&self, mut at: usize) -> Vec<usize> {
        let mut out = Vec::new();
        // DOM facts are in preorder. Requiring parents to precede children also
        // rejects cycles without a quadratic visited-vector scan.
        while let Some(parent) = self.parent(at) {
            if parent >= at {
                break;
            }
            out.push(parent);
            at = parent;
        }
        out
    }
    fn children(&self, i: usize) -> Vec<usize> {
        self.raw.nodes[i]
            .parts
            .iter()
            .filter_map(|p| match p {
                RawPart::Child(id) => self.index.get(id).copied(),
                _ => None,
            })
            .collect()
    }
    fn node(&self, i: usize, refs: &mut RefRegistry) -> Value {
        let n = &self.raw.nodes[i];
        let r = role(n);
        let mut value =
            json!({"reference":refs.register(&n.id),"role":r,"name":self.label(i),"depth":n.depth});
        let o = value.as_object_mut().unwrap();
        for (attr, key) in [
            ("href", "href"),
            ("aria-expanded", "expanded"),
            ("aria-selected", "selected"),
            ("aria-required", "required"),
        ] {
            if let Some(v) = n.attributes.get(attr) {
                o.insert(
                    key.into(),
                    if matches!(v.as_str(), "true" | "false") {
                        json!(v == "true")
                    } else {
                        json!(v)
                    },
                );
            }
        }
        if n.disabled {
            o.insert("disabled".into(), json!(true));
        }
        if let Some(checked) = n.checked.or_else(|| {
            n.attributes
                .get("aria-checked")
                .and_then(|v| match v.as_str() {
                    "true" => Some(true),
                    "false" => Some(false),
                    _ => None,
                })
        }) {
            o.insert("checked".into(), json!(checked));
        }
        if n.attributes.contains_key("required") {
            o.insert("required".into(), json!(true));
        }
        if let Some(v) = &n.value {
            if n.attributes.get("type").is_none_or(|t| t != "password") {
                o.insert("value".into(), json!(clip(v, 200)));
                if v.chars().count() > 200 {
                    o.insert("valueTruncated".into(), json!(true));
                }
            }
        }
        let level = n
            .attributes
            .get("aria-level")
            .and_then(|s| s.parse::<usize>().ok())
            .or_else(|| {
                n.tag
                    .strip_prefix('h')
                    .and_then(|s| s.parse::<usize>().ok())
            });
        if let Some(level) = level {
            o.insert("level".into(), json!(level));
        }
        if is_table(&r) {
            o.insert("rows".into(), json!(self.row_counts[i]));
            for (attr, key) in [
                ("aria-rowcount", "declaredRows"),
                ("aria-colcount", "declaredColumns"),
            ] {
                if let Some(count) = n.attributes.get(attr).and_then(|s| s.parse::<i64>().ok()) {
                    o.insert(key.into(), json!(count));
                }
            }
        }
        if r == "list" {
            o.insert("items".into(), json!(self.children(i).len()));
        }
        value
    }
    fn descendants(&self, root: usize) -> Vec<usize> {
        (root..self.ends[root]).collect()
    }
    fn root(&self) -> Result<usize, BrowserError> {
        self.raw
            .scope
            .as_ref()
            .and_then(|id| self.index.get(id))
            .copied()
            .or_else(|| (!self.raw.nodes.is_empty()).then_some(0))
            .ok_or_else(|| {
                BrowserError::new(
                    "empty_document",
                    "The requested region contains no readable DOM facts",
                )
            })
    }
    fn meta(&self, refs: &mut RefRegistry) -> Value {
        json!({"documentId":self.raw.document_id,"revision":self.revision,"url":self.raw.url,"title":self.raw.title,"source":"semantic_dom","scope":self.root().ok().map(|i|refs.register(&self.raw.nodes[i].id)),"sourceTruncated":self.raw.truncated})
    }
}

impl DomEngine {
    pub fn observe(
        &mut self,
        raw: RawDocument,
        operation: Operation,
    ) -> Result<Value, BrowserError> {
        operation.validate()?;
        let document = Document::new(raw)?;
        self.refs.begin_document(&document.raw.document_id);
        if document.raw.scope.is_none() && !document.raw.truncated {
            self.refs
                .retain(&document.raw.nodes.iter().map(|n| n.id.clone()).collect());
        }
        match operation {
            Operation::Snapshot { .. } => {
                snapshot::project(&document, &mut self.refs, &mut self.snapshots, operation)
            }
            Operation::Query { .. } => query::project(&document, &mut self.refs, operation),
            Operation::Read { .. } => read::project(&document, &mut self.refs, operation),
            _ => Err(invalid("Expected snapshot, query or read")),
        }
    }
}
#[cfg(test)]
mod tests;
