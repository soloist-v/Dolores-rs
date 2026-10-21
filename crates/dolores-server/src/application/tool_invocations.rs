use dolores_infra::database::model::{ConversationData, ToolInvocationData};
use dolores_infra::storage::SessionStore;
use rig_core::message::{Message, ToolResultContent, UserContent};

/// Enrich display copies with actual worker outcomes. Never rewrite protocol history:
/// the model may already have received an outcome-unknown result after cancellation.
pub(super) async fn hydrate_outcomes(
    session: &SessionStore,
    rows: Vec<&mut ConversationData>,
) -> anyhow::Result<()> {
    let ids = rows
        .iter()
        .filter_map(|row| {
            row.ext_data
                .as_ref()?
                .get("invocation_id")?
                .as_str()
                .map(str::to_owned)
        })
        .collect::<Vec<_>>();
    let outcomes = ToolInvocationData::find_many(session.conversation_pool(), &ids).await?;
    for row in rows {
        let Some(record) = row
            .ext_data
            .as_ref()
            .and_then(|metadata| metadata.get("invocation_id"))
            .and_then(serde_json::Value::as_str)
            .and_then(|id| outcomes.get(id))
        else {
            continue;
        };
        let Message::User { content } = &mut row.message else {
            continue;
        };
        for piece in content {
            if let UserContent::ToolResult(result) = piece
                && result.call.wire().as_ref() == record.work.tool_call_id
            {
                result.content = match &record.outcome {
                    Ok(output) => output.result(),
                    Err(error) => vec![ToolResultContent::text(error)],
                };
                result.is_error = record.outcome.is_err();
                let metadata = row.ext_data.get_or_insert_with(|| serde_json::json!({}));
                metadata["tool_execution"]["ok"] = record.outcome.is_ok().into();
                metadata["runtime"] = serde_json::to_value(&record.work)?;
                if let Some(settled_at) = record.work.settled_at {
                    row.ts = settled_at;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use dolores_infra::{
        database::model::Table,
        tools::{ToolOrigin, ToolOutput, runtime::WorkSnapshot},
    };
    use rig_core::message::{ToolCall, ToolFunction, ToolName};
    use serde_json::json;

    #[tokio::test]
    async fn late_outcome_updates_display_without_rewriting_model_history() {
        let temp = tempfile::tempdir().unwrap();
        let session = SessionStore::open("caller".into(), temp.path(), None)
            .await
            .unwrap();
        let call = ToolCall::from_wire(
            "wire-call",
            ToolFunction::new(ToolName::new("slow").unwrap(), json!({})),
        );
        let mut result = call.result(vec![ToolResultContent::text("outcome unknown")]);
        result.is_error = true;
        let mut original = ConversationData::from_message(
            Utc::now(),
            0,
            "run",
            Message::User {
                content: vec![UserContent::ToolResult(result)],
            },
            None,
            false,
            Some(json!({
                "invocation_id":"fixed-invocation", "tool_execution":{"ok":false}
            })),
        );
        original.id = original.upsert(session.conversation_pool()).await.unwrap();
        let record = ToolInvocationData {
            runtime_id: "runtime".into(),
            origin: ToolOrigin::BuiltIn {
                tool_name: "slow".into(),
            },
            work: WorkSnapshot {
                invocation_id: "fixed-invocation".into(),
                request_id: "request".into(),
                scope_id: "caller".into(),
                run_id: "run".into(),
                tool_call_id: "wire-call".into(),
                tool_name: "slow".into(),
                phase: "succeeded".into(),
                resources: vec![],
                admitted_at: Utc::now(),
                started_at: Some(Utc::now()),
                settled_at: Some(Utc::now()),
            },
            outcome: Ok(ToolOutput::Text("actual final result".into())),
        };
        sqlx::query("INSERT INTO tool_invocations VALUES (?, ?, ?, ?)")
            .bind(&record.work.invocation_id)
            .bind(&record.work.request_id)
            .bind(&record.work.tool_call_id)
            .bind(serde_json::to_string(&record).unwrap())
            .execute(session.conversation_pool())
            .await
            .unwrap();
        let mut display = original.clone();
        hydrate_outcomes(&session, vec![&mut display])
            .await
            .unwrap();
        assert_eq!(
            display.ext_data.as_ref().unwrap()["tool_execution"]["ok"],
            true
        );
        let Message::User { content } = display.message else {
            panic!("user result required")
        };
        let UserContent::ToolResult(result) = &content[0] else {
            panic!("tool result required")
        };
        assert!(!result.is_error);
        assert!(
            matches!(&result.content[0], ToolResultContent::Text(text) if text.text == "actual final result")
        );
        let persisted = ConversationData::find_by_id(session.conversation_pool(), &original.id)
            .await
            .unwrap();
        assert_eq!(
            persisted.ext_data.as_ref().unwrap()["tool_execution"]["ok"],
            false
        );
        assert_eq!(
            serde_json::to_value(persisted.message).unwrap(),
            serde_json::to_value(original.message).unwrap()
        );
    }
}
