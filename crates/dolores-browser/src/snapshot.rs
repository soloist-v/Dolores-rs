use crate::BrowserError;
use std::collections::{BTreeMap, BTreeSet};

/// References survive snapshots only within the same live document and node.
#[derive(Debug, Default)]
pub struct RefRegistry {
    document: String,
    next: u64,
    by_node: BTreeMap<String, String>,
    by_ref: BTreeMap<String, String>,
}

impl RefRegistry {
    pub fn begin_document(&mut self, document: &str) {
        if self.document != document || document.is_empty() {
            self.document = document.to_owned();
            self.by_node.clear();
            self.by_ref.clear();
        }
    }
    pub fn register(&mut self, node: &str) -> String {
        if let Some(reference) = self.by_node.get(node) {
            return reference.clone();
        }
        self.next += 1;
        let reference = format!("@e{}_{}", self.document, self.next);
        self.by_node.insert(node.into(), reference.clone());
        self.by_ref.insert(reference.clone(), node.into());
        reference
    }
    pub fn resolve(&self, document: &str, reference: &str) -> Result<&str, BrowserError> {
        if document.is_empty() || document != self.document {
            return Err(BrowserError::new(
                "stale_ref",
                "The document changed; take a fresh snapshot",
            ));
        }
        self.by_ref
            .get(reference)
            .map(String::as_str)
            .ok_or_else(|| {
                BrowserError::new(
                    "stale_ref",
                    "The referenced node is no longer available; take a fresh snapshot",
                )
            })
    }
    pub fn retain(&mut self, live: &BTreeSet<String>) {
        self.by_node.retain(|node, reference| {
            if live.contains(node) {
                true
            } else {
                self.by_ref.remove(reference);
                false
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn references_never_alias_after_navigation_or_replacement() {
        let mut refs = RefRegistry::default();
        refs.begin_document("frame-a:document-1");
        let first = refs.register("node-1");
        assert_eq!(refs.register("node-1"), first);
        refs.begin_document("frame-a:document-2");
        let second = refs.register("node-1");
        assert_ne!(first, second);
        assert_eq!(
            refs.resolve("frame-a:document-2", &first).unwrap_err().code,
            "stale_ref"
        );
        assert!(refs.resolve("frame-b:document-2", &second).is_err());
        refs.retain(&BTreeSet::new());
        assert!(refs.resolve("frame-a:document-2", &second).is_err());
    }
}
