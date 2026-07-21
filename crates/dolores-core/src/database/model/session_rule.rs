use anyhow::bail;
use sqlx::{Row, SqlitePool};

pub(crate) const SESSION_RULE_WILDCARD: &str = "*";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SessionRuleEffect {
    Include,
    Exclude,
}

impl SessionRuleEffect {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Include => "include",
            Self::Exclude => "exclude",
        }
    }

    pub(crate) fn from_database(value: &str) -> anyhow::Result<Self> {
        match value {
            "include" => Ok(Self::Include),
            "exclude" => Ok(Self::Exclude),
            other => bail!("unsupported persisted session rule effect: {other}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SessionMcpServerRuleData {
    pub(crate) session_id: String,
    pub(crate) target_id: String,
    pub(crate) effect: SessionRuleEffect,
}

impl SessionMcpServerRuleData {
    pub(crate) async fn create_schema(pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS session_mcp_server_rules (
                session_id TEXT NOT NULL,
                target_id TEXT NOT NULL CHECK(length(trim(target_id)) > 0),
                effect TEXT NOT NULL CHECK(effect IN ('include', 'exclude')),
                PRIMARY KEY (session_id, target_id),
                FOREIGN KEY (session_id) REFERENCES sessions(id) ON DELETE CASCADE,
                CHECK(target_id <> '*' OR effect = 'include')
            );
            "#,
        )
        .execute(pool)
        .await?;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SessionToolRuleData {
    pub(crate) session_id: String,
    pub(crate) target_id: String,
    pub(crate) effect: SessionRuleEffect,
}

impl SessionToolRuleData {
    pub(crate) async fn create_schema(pool: &SqlitePool) -> anyhow::Result<()> {
        sqlx::query(
            r#"
            CREATE TABLE IF NOT EXISTS session_tool_rules (
                session_id TEXT NOT NULL,
                target_id TEXT NOT NULL CHECK(length(trim(target_id)) > 0),
                effect TEXT NOT NULL CHECK(effect IN ('include', 'exclude')),
                PRIMARY KEY (session_id, target_id),
                FOREIGN KEY (session_id) REFERENCES sessions(id) ON DELETE CASCADE,
                CHECK(target_id <> '*' OR effect = 'include')
            );
            "#,
        )
        .execute(pool)
        .await?;
        Ok(())
    }
}

pub(crate) fn validate_session_rule(
    session_id: &str,
    target_id: &str,
    effect: SessionRuleEffect,
) -> anyhow::Result<()> {
    if session_id.trim().is_empty() {
        bail!("session rule session id cannot be empty");
    }
    let target_id = target_id.trim();
    if target_id.is_empty() {
        bail!("session rule target id cannot be empty");
    }
    if target_id == SESSION_RULE_WILDCARD && effect == SessionRuleEffect::Exclude {
        bail!("the session rule wildcard can only use include");
    }
    Ok(())
}

pub(crate) fn row_to_mcp_server_rule(
    row: sqlx::sqlite::SqliteRow,
) -> anyhow::Result<SessionMcpServerRuleData> {
    Ok(SessionMcpServerRuleData {
        session_id: row.try_get("session_id")?,
        target_id: row.try_get("target_id")?,
        effect: SessionRuleEffect::from_database(&row.try_get::<String, _>("effect")?)?,
    })
}

pub(crate) fn row_to_tool_rule(
    row: sqlx::sqlite::SqliteRow,
) -> anyhow::Result<SessionToolRuleData> {
    Ok(SessionToolRuleData {
        session_id: row.try_get("session_id")?,
        target_id: row.try_get("target_id")?,
        effect: SessionRuleEffect::from_database(&row.try_get::<String, _>("effect")?)?,
    })
}
