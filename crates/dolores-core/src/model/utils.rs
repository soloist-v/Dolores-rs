use crate::config::Config;
use crate::database::model::{AgentKind, ModelData, Table};
use anyhow::Context;
use rig_core::providers::openai::responses_api::ReasoningEffort;
use sqlx::SqlitePool;

pub async fn get_model_default(
    pool: &SqlitePool,
    cur_model_id: Option<String>,
    cfg: &Config,
    agent_kind: AgentKind,
) -> crate::Result<ModelData> {
    let default_id = match agent_kind {
        AgentKind::Main => cfg.default.main.clone(),
        AgentKind::Sub => cfg.default.subagent.clone(),
        AgentKind::Recovery => cfg.default.recovery.clone(),
    };
    let model = match cur_model_id {
        None => match default_id {
            None => ModelData::default_model(pool)
                .await?
                .with_context(|| "no any model found")?,
            Some(id) => match ModelData::find_by_id(pool, &id).await {
                Ok(a) => a,
                Err(e) => {
                    crate::error!("the model: {id} not fonund: {}", e);
                    ModelData::default_model(pool)
                        .await?
                        .with_context(|| "no any model found")?
                }
            },
        },
        Some(id) => match ModelData::find_by_id(pool, &id).await {
            Ok(a) => a,
            Err(e) => {
                crate::error!("the model: {id} not fonund: {}", e);
                ModelData::default_model(pool)
                    .await?
                    .with_context(|| "no any model found")?
            }
        },
    };
    Ok(model)
}
