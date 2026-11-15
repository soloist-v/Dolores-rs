//! Prove that the actual browser tool image survives the runner, request
//! projection, provider codecs and conversation storage as an image.
use super::*;
use crate::{
    model::ModelModality,
    tools::browser::{self, BrowserError, BrowserHost, BrowserRequest, BrowserSession},
};
use rig_core::message::{DocumentSourceKind, ImageMediaType, ToolResultContent};
use std::path::PathBuf;
use tokio_util::sync::CancellationToken;

const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a6XkAAAAASUVORK5CYII=";
struct Capture;
#[async_trait::async_trait]
impl BrowserHost for Capture {
    async fn open(
        &self,
        _: PathBuf,
        _: CancellationToken,
        _: Arc<dyn Fn() + Send + Sync>,
    ) -> std::result::Result<Arc<dyn BrowserSession>, BrowserError> {
        Ok(Arc::new(Capture))
    }
}
#[async_trait::async_trait]
impl BrowserSession for Capture {
    fn is_open(&self) -> bool {
        true
    }
    fn page_count(&self) -> usize {
        1
    }
    async fn show(&self) -> std::result::Result<(), BrowserError> {
        Ok(())
    }
    async fn close_window(&self) -> std::result::Result<(), BrowserError> {
        Ok(())
    }
    async fn execute(
        &self,
        request: BrowserRequest,
        _: CancellationToken,
    ) -> std::result::Result<Value, BrowserError> {
        assert!(matches!(
            request.operation,
            dolores_browser::Operation::Screenshot { full_page: false }
        ));
        Ok(
            json!({"tabId":"fixture","data":PNG,"mimeType":"image/png","width":1,"height":1,"fullPage":false,"url":"https://fixture.invalid/"}),
        )
    }
    async fn close(&self, _: Instant) -> std::result::Result<(), BrowserError> {
        Ok(())
    }
}

#[tokio::test]
async fn browser_screenshot_reaches_all_model_protocols_as_image_and_roundtrips_in_the_session() {
    for protocol in [
        ApiProtocol::OpenAiResponses,
        ApiProtocol::OpenAiChatCompletions,
        ApiProtocol::AnthropicMessages,
    ] {
        let args = json!({"tabId":"fixture","operation":{"action":"screenshot"}});
        let mut replies = match protocol {
            ApiProtocol::OpenAiResponses => vec![
                responses(
                    vec![
                        json!({"type":"function_call","id":"fc_capture","call_id":"call_capture","name":"browser","arguments":args.to_string(),"status":"completed"}),
                    ],
                    "completed",
                ),
                responses(vec![answer("Observed")], "completed"),
            ],
            ApiProtocol::AnthropicMessages => vec![
                anthropic(
                    vec![
                        json!({"type":"tool_use","id":"call_capture","name":"browser","input":args}),
                    ],
                    "tool_use",
                ),
                anthropic(vec![json!({"type":"text","text":"Observed"})], "end_turn"),
            ],
            ApiProtocol::OpenAiChatCompletions => {
                let chunk = |delta: Value, finish: Value| json!({"id":"chat_capture","object":"chat.completion.chunk","created":0,"model":"fixture-model","choices":[{"index":0,"delta":delta,"finish_reason":finish}]});
                vec![
                    vec![
                        chunk(
                            json!({"role":"assistant","tool_calls":[{"index":0,"id":"call_capture","type":"function","function":{"name":"browser","arguments":args.to_string()}}]}),
                            Value::Null,
                        ),
                        chunk(json!({}), json!("tool_calls")),
                    ],
                    vec![
                        chunk(
                            json!({"role":"assistant","content":"Observed"}),
                            Value::Null,
                        ),
                        chunk(json!({}), json!("stop")),
                    ],
                ]
            }
        };
        replies.push(replies.last().unwrap().clone());
        let provider = Provider::start(replies).await;
        let profile_dir = tempfile::tempdir().unwrap();
        let tool = Arc::new(browser::make(
            Some(Arc::new(Capture)),
            profile_dir.path().into(),
        ));
        let (_temp, agent, owner) = agent_with_capabilities(
            protocol,
            &provider,
            vec![tool],
            ModelCapabilities::with_input_modality(ModelModality::Image),
        )
        .await;
        let outcome = agent
            .run_with_stop(
                vec![UserContent::text("Inspect the browser screenshot")],
                3,
                None,
                "capture",
            )
            .await
            .unwrap();
        assert_eq!(outcome.final_answer, "Observed");
        let again = agent
            .run_with_stop(
                vec![UserContent::text("Inspect it again from history")],
                3,
                None,
                "again",
            )
            .await
            .unwrap();
        assert_eq!(again.final_answer, "Observed");
        let requests = provider.script.requests.lock();
        assert_eq!(requests.len(), 3);
        for request in requests.iter().skip(1) {
            let json = request.to_string();
            assert!(
                json.contains(PNG),
                "all current-context images must remain in every subsequent request"
            );
            assert!(!json.contains("file://"));
        }
        match protocol {
            ApiProtocol::OpenAiResponses => {
                let result = requests[1]["input"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|p| p["type"] == "function_call_output")
                    .unwrap();
                assert_eq!(result["output"][1]["type"], "input_image");
                assert_eq!(
                    result["output"][1]["image_url"],
                    format!("data:image/png;base64,{PNG}")
                );
            }
            ApiProtocol::AnthropicMessages => {
                let result = requests[1]["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .flat_map(|m| m["content"].as_array().into_iter().flatten())
                    .find(|p| p["type"] == "tool_result")
                    .unwrap();
                assert_eq!(result["content"][1]["type"], "image");
                assert_eq!(result["content"][1]["source"]["data"], PNG);
                assert_eq!(result["content"][1]["source"]["media_type"], "image/png");
            }
            ApiProtocol::OpenAiChatCompletions => {
                let image = requests[1]["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .flat_map(|m| m["content"].as_array().into_iter().flatten())
                    .find(|p| p["type"] == "image_url")
                    .expect("Chat must include actual image content");
                assert_eq!(
                    image["image_url"]["url"],
                    format!("data:image/png;base64,{PNG}")
                );
            }
        }
        drop(requests);
        let store = agent.scope().session().unwrap();
        let rows = ConversationData::query_latest(store.read_pool(), 100)
            .await
            .unwrap();
        let result = rows
            .items
            .iter()
            .find_map(|row| match &row.message {
                Message::User { content } => content.iter().find_map(|part| match part {
                    UserContent::ToolResult(result) => Some(result),
                    _ => None,
                }),
                _ => None,
            })
            .unwrap();
        assert!(
            matches!(&result.content[1],ToolResultContent::Image(image) if matches!(&image.data,DocumentSourceKind::Url(url) if url.starts_with("file://"))&&image.media_type==Some(ImageMediaType::PNG))
        );
        assert!(
            result.content[0]
                .as_json()
                .is_some_and(|v| v.get("data").is_none())
        );
        let stored: Vec<String> = sqlx::query_scalar("SELECT content_json FROM messages")
            .fetch_all(store.read_pool())
            .await
            .unwrap();
        assert!(stored.iter().any(|s| s.contains("$file")));
        assert!(
            !stored.iter().any(|s| s.contains(PNG)),
            "binary screenshot belongs in managed files, not inline log JSON"
        );
        finish(&owner).await;
    }
}
