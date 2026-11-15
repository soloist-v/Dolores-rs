//! One-time preference update for documented official Responses endpoints.
//! Custom gateways and explicit choices made after this upgrade are untouched.
use crate::model::{ApiProtocol, ModelTemplate, ProviderTemplate, builtin_provider_templates};
use anyhow::Result;
use serde_json::{Value, json};
use sqlx::{Row, SqlitePool};

const MIGRATION: &str = "prefer_official_responses_2026_10";

fn provider_template(base: &str) -> Option<&'static ProviderTemplate> {
    let url = url::Url::parse(base).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.port().is_some()
    {
        return None;
    }
    let host = url.host_str()?;
    let path = url.path().trim_end_matches('/');
    let id = match (host, path) {
        ("api.openai.com", "/v1") => "openai",
        ("api.deepseek.com", "" | "/v1") => "deepseek",
        ("api.xiaomimimo.com" | "token-plan-cn.xiaomimimo.com", "/v1") => "xiaomi",
        ("open.bigmodel.cn", "/api/v1" | "/api/paas/v4") => "zhipu_glm",
        ("dashscope.aliyuncs.com" | "dashscope-intl.aliyuncs.com", "/compatible-mode/v1") => "qwen",
        (_, "/compatible-mode/v1") if host.ends_with(".maas.aliyuncs.com") => "qwen",
        _ => return None,
    };
    builtin_provider_templates()
        .iter()
        .find(|template| template.id == id)
}

fn responses_model(provider: &ProviderTemplate, name: &str) -> Option<ModelTemplate> {
    provider
        .models
        .iter()
        .find(|model| model.api_model == name && model.api_protocol == ApiProtocol::OpenAiResponses)
        .copied()
}

fn convert_parameters(provider: &str, mut parameters: Value) -> Value {
    let Some(object) = parameters.as_object_mut() else {
        return parameters;
    };
    let thinking = object.remove("thinking");
    let enable_thinking = object
        .remove("enable_thinking")
        .and_then(|value| value.as_bool());
    let enabled = thinking
        .as_ref()
        .and_then(|value| value["type"].as_str())
        .map(|value| value != "disabled")
        .or(enable_thinking);
    let old_effort = object.remove("reasoning_effort");
    let explicit = object
        .get("reasoning")
        .and_then(|value| value["effort"].as_str())
        .is_some();
    if !explicit {
        let effort = if enabled == Some(false) {
            Some("none")
        } else {
            old_effort
                .as_ref()
                .and_then(Value::as_str)
                .or(if enabled == Some(true) {
                    Some("high")
                } else {
                    None
                })
        };
        if let Some(effort) = effort {
            let effort = match (provider, effort) {
                ("xiaomi", "none") => "none",
                ("xiaomi", _) => "high",
                ("deepseek", "minimal") => "low",
                ("deepseek", "medium" | "xhigh") => "high",
                ("zhipu_glm", "none") => "low",
                ("zhipu_glm", "minimal") => "low",
                ("zhipu_glm", "medium") => "high",
                ("zhipu_glm", "xhigh") => "max",
                _ => effort,
            };
            let reasoning = object.entry("reasoning").or_insert_with(|| json!({}));
            if let Some(reasoning) = reasoning.as_object_mut() {
                reasoning.insert("effort".into(), json!(effort));
            }
        }
    }
    parameters
}

fn convert_schema(mut schema: Value, target: ModelTemplate) -> Result<Value> {
    if !schema.is_object() {
        schema = json!({"type":"object","properties":{}});
    }
    schema["type"] = json!("object");
    if !schema["properties"].is_object() {
        schema["properties"] = json!({});
    }
    let properties = schema["properties"].as_object_mut().unwrap();
    for key in ["thinking", "enable_thinking", "reasoning_effort"] {
        properties.remove(key);
    }
    let target: Value = serde_json::from_str(target.additional_params_schema)?;
    if let Some(reasoning) = target["properties"].get("reasoning") {
        let current = properties.entry("reasoning").or_insert_with(|| json!({}));
        *current = crate::model::merge_additional_params(current, reasoning);
    }
    if let Some(required) = schema.get_mut("required").and_then(Value::as_array_mut) {
        required.retain(|value| {
            !matches!(
                value.as_str(),
                Some("thinking" | "enable_thinking" | "reasoning_effort")
            )
        });
    }
    Ok(schema)
}

fn responses_modalities(raw: &str) -> Result<String> {
    let mut value: Value = if raw.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(raw)?
    };
    let modalities = if value.get("modalities").is_some() {
        &mut value["modalities"]
    } else {
        &mut value
    };
    if let Some(input) = modalities.get_mut("input").and_then(Value::as_array_mut) {
        input.retain(|value| matches!(value.as_str(), Some("text" | "image")));
        if input.is_empty() {
            input.push(json!("text"));
        }
    }
    Ok(serde_json::to_string(&value)?)
}

pub(crate) async fn apply(pool: &SqlitePool) -> Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query("CREATE TABLE IF NOT EXISTS configuration_migrations(name TEXT PRIMARY KEY,applied_at TEXT NOT NULL)").execute(&mut *tx).await?;
    let applied: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM configuration_migrations WHERE name=?)")
            .bind(MIGRATION)
            .fetch_one(&mut *tx)
            .await?;
    if applied {
        return Ok(());
    }
    // Never read or rewrite credentials while changing a protocol preference.
    let providers = sqlx::query("SELECT id,base_url,api_protocol FROM providers")
        .fetch_all(&mut *tx)
        .await?;
    for provider in providers {
        let id: String = provider.get("id");
        let base: String = provider.get("base_url");
        let Some(template) = provider_template(&base) else {
            continue;
        };
        let models=sqlx::query("SELECT id,api_model,api_protocol,modalities_json,additional_params_schema_json,default_additional_params_json FROM models WHERE provider_id=?").bind(&id).fetch_all(&mut *tx).await?;
        // GLM Responses uses another base URL. A mixed legacy configuration
        // cannot move as one provider without breaking its other models.
        let move_glm = template.id == "zhipu_glm"
            && url::Url::parse(&base)?.path().trim_end_matches('/') == "/api/paas/v4";
        if move_glm
            && (provider.get::<&str, _>("api_protocol") == "anthropic_messages"
                || models.iter().any(|model| {
                    responses_model(template, model.get("api_model")).is_none()
                        || model.get::<&str, _>("api_protocol") == "anthropic_messages"
                }))
        {
            continue;
        }
        // GLM Responses does not expose disabling thinking; preserve an existing
        // Chat setup that explicitly depends on that capability.
        if template.id == "zhipu_glm"
            && models.iter().any(|model| {
                serde_json::from_str::<Value>(model.get("default_additional_params_json"))
                    .ok()
                    .is_some_and(|v| {
                        v.pointer("/thinking/type").and_then(Value::as_str) == Some("disabled")
                    })
            })
        {
            continue;
        }
        if template.id == "zhipu_glm" {
            let overrides:Vec<String>=sqlx::query_scalar("SELECT metadata_json FROM sessions WHERE current_model_id IN (SELECT id FROM models WHERE provider_id=?)").bind(&id).fetch_all(&mut *tx).await?;
            if overrides.iter().any(|value| {
                serde_json::from_str::<Value>(value).ok().is_some_and(|v| {
                    v.pointer("/model_additional_params/thinking/type")
                        .and_then(Value::as_str)
                        == Some("disabled")
                })
            }) {
                continue;
            }
        }
        for model in models {
            let Some(target) = responses_model(template, model.get("api_model")) else {
                continue;
            };
            let model_id: String = model.get("id");
            let schema = convert_schema(
                serde_json::from_str(model.get("additional_params_schema_json"))?,
                target,
            )?;
            let defaults = convert_parameters(
                template.id,
                serde_json::from_str(model.get("default_additional_params_json"))?,
            );
            let modalities = responses_modalities(model.get("modalities_json"))?;
            sqlx::query("UPDATE models SET api_protocol='open_ai_responses',additional_params_schema_json=?,default_additional_params_json=?,modalities_json=? WHERE id=?")
                .bind(serde_json::to_string(&schema)?).bind(serde_json::to_string(&defaults)?).bind(modalities).bind(&model_id).execute(&mut *tx).await?;
            let sessions =
                sqlx::query("SELECT id,metadata_json FROM sessions WHERE current_model_id=?")
                    .bind(&model_id)
                    .fetch_all(&mut *tx)
                    .await?;
            for session in sessions {
                let mut metadata: Value = serde_json::from_str(session.get("metadata_json"))?;
                if let Some(params) = metadata.get_mut("model_additional_params") {
                    *params = convert_parameters(template.id, params.take());
                    sqlx::query("UPDATE sessions SET metadata_json=? WHERE id=?")
                        .bind(serde_json::to_string(&metadata)?)
                        .bind(session.get::<&str, _>("id"))
                        .execute(&mut *tx)
                        .await?;
                }
            }
        }
        if provider.get::<&str, _>("api_protocol") != "open_ai_responses" || move_glm {
            sqlx::query(
                "UPDATE providers SET api_protocol='open_ai_responses',base_url=? WHERE id=?",
            )
            .bind(if move_glm {
                "https://open.bigmodel.cn/api/v1"
            } else {
                &base
            })
            .bind(&id)
            .execute(&mut *tx)
            .await?;
        }
    }
    sqlx::query("INSERT INTO configuration_migrations VALUES(?,?)")
        .bind(MIGRATION)
        .bind(chrono::Utc::now().to_rfc3339())
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::model::create_data_home_schema;

    async fn database() -> SqlitePool {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        create_data_home_schema(&pool).await.unwrap();
        sqlx::query("DELETE FROM configuration_migrations WHERE name=?")
            .bind(MIGRATION)
            .execute(&pool)
            .await
            .unwrap();
        pool
    }

    async fn seed(pool: &SqlitePool, id: &str, base: &str, model: &str) {
        sqlx::query("INSERT INTO providers(id,name,base_url,key,api_protocol) VALUES(?,? ,?,'keep-credential','open_ai_chat_completions')").bind(id).bind(id).bind(base).execute(pool).await.unwrap();
        sqlx::query("INSERT INTO models(id,provider_id,api_model,additional_params_schema_json,default_additional_params_json) VALUES(?,?,?, ?, ?)")
            .bind(id).bind(id).bind(model).bind(r#"{"type":"object","properties":{"thinking":{"type":"object"},"reasoning_effort":{"type":"string"},"custom":{"type":"string"}},"required":["thinking"]}"#)
            .bind(r#"{"thinking":{"type":"enabled"},"reasoning_effort":"max","custom":"keep"}"#).execute(pool).await.unwrap();
    }

    #[tokio::test]
    async fn upgrade_is_atomic_scoped_and_preserves_credentials_and_preferences() {
        let pool = database().await;
        seed(
            &pool,
            "ds",
            "https://api.deepseek.com/v1/",
            "deepseek-flash",
        )
        .await;
        seed(&pool, "proxy", "https://proxy.example/v1", "deepseek-flash").await;
        seed(
            &pool,
            "alias",
            "https://api.deepseek.com",
            "deepseek-v4-flash",
        )
        .await;
        seed(
            &pool,
            "coding",
            "https://open.bigmodel.cn/api/coding/paas/v4",
            "glm-5.3",
        )
        .await;
        seed(
            &pool,
            "glm",
            "https://open.bigmodel.cn/api/paas/v4",
            "glm-5.3",
        )
        .await;
        seed(
            &pool,
            "mimo",
            "https://api.xiaomimimo.com/v1",
            "mimo-v2.6-pro",
        )
        .await;
        sqlx::query("UPDATE models SET modalities_json=? WHERE id='mimo'").bind(r#"{"web_search":"local","modalities":{"input":["text","image","audio","video"],"output":["text"]}}"#).execute(&pool).await.unwrap();
        seed(
            &pool,
            "old-mimo",
            "https://api.xiaomimimo.com/v1",
            "mimo-v2.5-pro",
        )
        .await;
        sqlx::query("INSERT INTO sessions(id,agent_kind,status,current_model_id,metadata_json) VALUES('session','main','completed','ds',?)")
            .bind(r#"{"model_additional_params":{"thinking":{"type":"disabled"}},"other":"keep"}"#).execute(&pool).await.unwrap();
        apply(&pool).await.unwrap();
        for id in ["ds", "glm", "mimo"] {
            let protocol: String = sqlx::query_scalar("SELECT api_protocol FROM models WHERE id=?")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(protocol, "open_ai_responses");
        }
        for id in ["proxy", "alias", "coding", "old-mimo"] {
            let protocol: String = sqlx::query_scalar("SELECT api_protocol FROM models WHERE id=?")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(protocol, "open_ai_chat_completions", "{id}");
        }
        let provider =
            sqlx::query("SELECT key,api_protocol,base_url FROM providers WHERE id='glm'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(provider.get::<String, _>("key"), "keep-credential");
        assert_eq!(
            provider.get::<String, _>("api_protocol"),
            "open_ai_responses"
        );
        assert_eq!(
            provider.get::<String, _>("base_url"),
            "https://open.bigmodel.cn/api/v1"
        );
        let schema: String =
            sqlx::query_scalar("SELECT additional_params_schema_json FROM models WHERE id='ds'")
                .fetch_one(&pool)
                .await
                .unwrap();
        let schema: Value = serde_json::from_str(&schema).unwrap();
        assert!(schema["properties"].get("thinking").is_none());
        assert!(schema["properties"].get("custom").is_some());
        assert!(schema["required"].as_array().unwrap().is_empty());
        let defaults: String =
            sqlx::query_scalar("SELECT default_additional_params_json FROM models WHERE id='ds'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&defaults).unwrap(),
            json!({"reasoning":{"effort":"max"},"custom":"keep"})
        );
        let metadata: String =
            sqlx::query_scalar("SELECT metadata_json FROM sessions WHERE id='session'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&metadata).unwrap(),
            json!({"model_additional_params":{"reasoning":{"effort":"none"}},"other":"keep"})
        );
        let modalities: String =
            sqlx::query_scalar("SELECT modalities_json FROM models WHERE id='mimo'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&modalities).unwrap(),
            json!({"web_search":"local","modalities":{"input":["text","image"],"output":["text"]}})
        );
        sqlx::query("UPDATE models SET api_protocol='open_ai_chat_completions' WHERE id='ds'")
            .execute(&pool)
            .await
            .unwrap();
        apply(&pool).await.unwrap();
        let protocol: String = sqlx::query_scalar("SELECT api_protocol FROM models WHERE id='ds'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(
            protocol, "open_ai_chat_completions",
            "a later explicit choice must survive restart"
        );
    }

    #[test]
    fn reasoning_translation_preserves_explicit_responses_values() {
        assert_eq!(
            convert_parameters(
                "deepseek",
                json!({"thinking":{"type":"disabled"},"reasoning_effort":"max"})
            ),
            json!({"reasoning":{"effort":"none"}})
        );
        assert_eq!(
            convert_parameters(
                "deepseek",
                json!({"thinking":{"type":"enabled"},"reasoning_effort":"max","reasoning":{"effort":"low"}})
            ),
            json!({"reasoning":{"effort":"low"}})
        );
        assert_eq!(
            convert_parameters("xiaomi", json!({"thinking":{"type":"enabled"}})),
            json!({"reasoning":{"effort":"high"}})
        );
        assert_eq!(
            convert_parameters("qwen", json!({"enable_thinking":false})),
            json!({"reasoning":{"effort":"none"}})
        );
        assert_eq!(convert_parameters("deepseek", json!({})), json!({}));
    }

    #[tokio::test]
    async fn failed_upgrade_rolls_back_models_and_its_marker() {
        let pool = database().await;
        seed(&pool, "first", "https://api.deepseek.com", "deepseek-flash").await;
        seed(
            &pool,
            "bad",
            "https://api.xiaomimimo.com/v1",
            "mimo-v2.6-pro",
        )
        .await;
        sqlx::query(
            "UPDATE models SET default_additional_params_json='invalid-json' WHERE id='bad'",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert!(apply(&pool).await.is_err());
        let upgraded: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM models WHERE api_protocol='open_ai_responses'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(upgraded, 0);
        let marker: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM configuration_migrations WHERE name=?")
                .bind(MIGRATION)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(marker, 0);
    }

    #[test]
    fn schema_upgrade_preserves_custom_reasoning_controls() {
        let provider = provider_template("https://api.deepseek.com").unwrap();
        let model = responses_model(provider, "deepseek-flash").unwrap();
        let schema = convert_schema(
            json!({"type":"object","properties":{"reasoning":{
                "type":"object","description":"Custom controls","properties":{
                    "summary":{"type":"string","enum":["auto","detailed"]},
                    "effort":{"type":"string","enum":["low"]}
                }
            }}}),
            model,
        )
        .unwrap();
        let parameters = json!({"reasoning":{"effort":"max","summary":"detailed"}});
        assert_eq!(
            crate::model::normalize_additional_params(&schema, &parameters),
            parameters,
            "switching effort vocabularies must retain unrelated custom controls"
        );
        assert_eq!(
            schema["properties"]["reasoning"]["description"],
            "Custom controls"
        );
    }
}
