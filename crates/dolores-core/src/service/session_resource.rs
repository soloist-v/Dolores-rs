use crate::database::model::{
    SessionMcpServerRuleData, SessionRuleEffect as DatabaseRuleEffect, SessionToolRuleData,
};
use anyhow::Result;
use sqlx::SqlitePool;
use std::collections::HashSet;

pub const SESSION_RESOURCE_WILDCARD: &str = "*";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionResourceKind {
    McpServer,
    Tool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionRuleEffect {
    Include,
    Exclude,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionResourceRule {
    pub target_id: String,
    pub effect: SessionRuleEffect,
}

#[derive(Clone, Debug, Default)]
pub struct SessionResourcePolicy {
    include_all: bool,
    includes: HashSet<String>,
    excludes: HashSet<String>,
}

impl SessionResourcePolicy {
    pub fn from_rules(rules: &[SessionResourceRule]) -> Self {
        let mut policy = Self::default();
        for rule in rules {
            match (rule.target_id.as_str(), rule.effect) {
                (SESSION_RESOURCE_WILDCARD, SessionRuleEffect::Include) => {
                    policy.include_all = true;
                }
                (_, SessionRuleEffect::Include) => {
                    policy.includes.insert(rule.target_id.clone());
                }
                (_, SessionRuleEffect::Exclude) => {
                    policy.excludes.insert(rule.target_id.clone());
                }
            }
        }
        policy
    }

    pub fn allows(&self, target_id: &str) -> bool {
        (self.include_all || self.includes.contains(target_id))
            && !self.excludes.contains(target_id)
    }
}

pub(crate) async fn list_rules(
    pool: &SqlitePool,
    session_id: &str,
    kind: SessionResourceKind,
) -> Result<Vec<SessionResourceRule>> {
    let rules = match kind {
        SessionResourceKind::McpServer => {
            SessionMcpServerRuleData::all_by_session(pool, session_id)
                .await?
                .into_iter()
                .map(|rule| SessionResourceRule {
                    target_id: rule.target_id,
                    effect: from_database_effect(rule.effect),
                })
                .collect()
        }
        SessionResourceKind::Tool => SessionToolRuleData::all_by_session(pool, session_id)
            .await?
            .into_iter()
            .map(|rule| SessionResourceRule {
                target_id: rule.target_id,
                effect: from_database_effect(rule.effect),
            })
            .collect(),
    };
    Ok(rules)
}

pub(crate) async fn load_policy(
    pool: &SqlitePool,
    session_id: &str,
    kind: SessionResourceKind,
) -> Result<SessionResourcePolicy> {
    Ok(SessionResourcePolicy::from_rules(
        list_rules(pool, session_id, kind).await?.as_slice(),
    ))
}

pub(crate) async fn upsert_rule(
    pool: &SqlitePool,
    session_id: &str,
    kind: SessionResourceKind,
    target_id: &str,
    effect: SessionRuleEffect,
) -> Result<()> {
    match kind {
        SessionResourceKind::McpServer => {
            SessionMcpServerRuleData {
                session_id: session_id.to_string(),
                target_id: target_id.to_string(),
                effect: to_database_effect(effect),
            }
            .upsert(pool)
            .await
        }
        SessionResourceKind::Tool => {
            SessionToolRuleData {
                session_id: session_id.to_string(),
                target_id: target_id.to_string(),
                effect: to_database_effect(effect),
            }
            .upsert(pool)
            .await
        }
    }
}

pub(crate) async fn delete_rule(
    pool: &SqlitePool,
    session_id: &str,
    kind: SessionResourceKind,
    target_id: &str,
) -> Result<()> {
    match kind {
        SessionResourceKind::McpServer => {
            SessionMcpServerRuleData::find_by_target(pool, session_id, target_id)
                .await?
                .delete(pool)
                .await
        }
        SessionResourceKind::Tool => {
            SessionToolRuleData::find_by_target(pool, session_id, target_id)
                .await?
                .delete(pool)
                .await
        }
    }
}

fn from_database_effect(effect: DatabaseRuleEffect) -> SessionRuleEffect {
    match effect {
        DatabaseRuleEffect::Include => SessionRuleEffect::Include,
        DatabaseRuleEffect::Exclude => SessionRuleEffect::Exclude,
    }
}

fn to_database_effect(effect: SessionRuleEffect) -> DatabaseRuleEffect {
    match effect {
        SessionRuleEffect::Include => DatabaseRuleEffect::Include,
        SessionRuleEffect::Exclude => DatabaseRuleEffect::Exclude,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(target_id: &str, effect: SessionRuleEffect) -> SessionResourceRule {
        SessionResourceRule {
            target_id: target_id.to_string(),
            effect,
        }
    }

    #[test]
    fn wildcard_include_with_exclusions_is_a_blacklist_policy() {
        let policy = SessionResourcePolicy::from_rules(&[
            rule("*", SessionRuleEffect::Include),
            rule("blocked", SessionRuleEffect::Exclude),
        ]);
        assert!(policy.allows("allowed"));
        assert!(!policy.allows("blocked"));
    }

    #[test]
    fn concrete_includes_without_wildcard_are_a_whitelist_policy() {
        let policy = SessionResourcePolicy::from_rules(&[
            rule("allowed", SessionRuleEffect::Include),
            rule("blocked", SessionRuleEffect::Exclude),
        ]);
        assert!(policy.allows("allowed"));
        assert!(!policy.allows("blocked"));
        assert!(!policy.allows("unlisted"));
    }

    #[test]
    fn empty_rules_deny_every_resource() {
        let policy = SessionResourcePolicy::default();
        assert!(!policy.allows("anything"));
    }
}
