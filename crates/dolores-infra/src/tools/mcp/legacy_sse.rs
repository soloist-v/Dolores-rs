//! The 2024-11-05 transport: one SSE connection plus an advertised POST endpoint.

use std::collections::HashMap;
use std::io;
use std::time::Duration;

use anyhow::{Context, bail};
use futures_util::{StreamExt, stream::BoxStream};
use http::{HeaderMap, HeaderName, HeaderValue, header};
use reqwest::{Client, redirect::Policy};
use rmcp::RoleClient;
use rmcp::model::{ClientJsonRpcMessage, ServerJsonRpcMessage};
use rmcp::transport::Transport;
use sse_stream::{Sse, SseStream};
use tokio_util::sync::CancellationToken;
use url::Url;

type EventStream = BoxStream<'static, Result<Sse, sse_stream::Error>>;
const MAX_EVENT_BYTES: usize = 16 * 1024 * 1024;

pub(super) struct LegacySseTransport {
    client: Client,
    endpoint: Url,
    events: EventStream,
    request_timeout: Duration,
    shutdown: CancellationToken,
}

impl LegacySseTransport {
    pub(super) async fn connect(
        url: Url,
        headers: HashMap<HeaderName, HeaderValue>,
        bearer_token: Option<String>,
        request_timeout: Duration,
    ) -> anyhow::Result<Self> {
        let mut headers: HeaderMap = headers.into_iter().collect();
        if let Some(token) = bearer_token {
            let mut value = HeaderValue::from_str(&format!("Bearer {token}"))
                .context("invalid MCP bearer token")?;
            value.set_sensitive(true);
            headers.insert(header::AUTHORIZATION, value);
        }
        // Custom headers can contain credentials, so redirects must retain the origin.
        let origin = url.origin();
        let client = Client::builder()
            .default_headers(headers)
            .redirect(Policy::custom(move |attempt| {
                if attempt.previous().len() >= 10 {
                    attempt.error("too many MCP SSE redirects")
                } else if attempt.url().origin() == origin {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }))
            .build()?;
        let response = client
            .get(url)
            .header(header::ACCEPT, "text/event-stream")
            .send()
            .await
            .context("failed to open MCP SSE connection")?
            .error_for_status()
            .context("MCP SSE endpoint returned an HTTP error")?;
        if !response.status().is_success() {
            bail!("MCP SSE endpoint returned an unsupported redirect");
        }
        let content_type = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        if !content_type
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .eq_ignore_ascii_case("text/event-stream")
        {
            bail!("MCP SSE endpoint must return text/event-stream");
        }
        let base_url = response.url().clone();
        let mut size = EventSize::default();
        let bytes = response.bytes_stream().map(move |chunk| {
            let chunk = chunk.map_err(io::Error::other)?;
            size.observe(&chunk)?;
            Ok::<_, io::Error>(chunk)
        });
        let mut events = SseStream::from_bytes_stream(bytes).boxed();
        let endpoint = loop {
            let event = events
                .next()
                .await
                .context("MCP SSE connection closed before the endpoint event")?
                .context("invalid MCP SSE event")?;
            match event.event.as_deref() {
                Some("endpoint") => {
                    let value = event.data.as_deref().unwrap_or_default().trim();
                    if value.is_empty() {
                        bail!("MCP SSE endpoint event is empty");
                    }
                    break message_endpoint(&base_url, value)?;
                }
                Some("message") | None if event.data.is_some() => {
                    bail!("MCP SSE server sent a message before the endpoint event");
                }
                _ => {} // Comments, keepalives and extension events are allowed.
            }
        };
        Ok(Self {
            client,
            endpoint,
            events,
            request_timeout,
            shutdown: CancellationToken::new(),
        })
    }
}

impl Transport<RoleClient> for LegacySseTransport {
    type Error = io::Error;

    fn send(
        &mut self,
        message: ClientJsonRpcMessage,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send + 'static {
        let request = self
            .client
            .post(self.endpoint.clone())
            .header(header::CONTENT_TYPE, "application/json")
            .json(&message)
            .timeout(self.request_timeout);
        let shutdown = self.shutdown.clone();
        async move {
            tokio::select! {
                biased;
                _ = shutdown.cancelled() => Err(io::Error::new(io::ErrorKind::ConnectionAborted, "MCP SSE connection closed")),
                response = request.send() => {
                    let response = response.map_err(io::Error::other)?.error_for_status().map_err(io::Error::other)?;
                    if !response.status().is_success() {
                        return Err(io::Error::other("MCP SSE message endpoint returned an unsupported redirect"));
                    }
                    // Legacy servers acknowledge POSTs; JSON-RPC replies arrive over SSE.
                    Ok(())
                }
            }
        }
    }

    async fn receive(&mut self) -> Option<ServerJsonRpcMessage> {
        loop {
            let event = tokio::select! {
                biased;
                _ = self.shutdown.cancelled() => return None,
                event = self.events.next() => event,
            };
            let result = match event {
                Some(Ok(event)) => {
                    if !matches!(event.event.as_deref(), None | Some("") | Some("message")) {
                        continue;
                    }
                    let Some(data) = event.data else { continue };
                    serde_json::from_str(&data).map_err(io::Error::other)
                }
                Some(Err(error)) => Err(io::Error::other(error)),
                None => {
                    self.shutdown.cancel();
                    return None;
                }
            };
            match result {
                Ok(message) => return Some(message),
                Err(error) => {
                    tracing::warn!(%error, "MCP SSE receive failed");
                    self.shutdown.cancel();
                    return None;
                }
            }
        }
    }

    async fn close(&mut self) -> Result<(), Self::Error> {
        self.shutdown.cancel();
        self.events = futures_util::stream::empty().boxed();
        Ok(())
    }
}

impl Drop for LegacySseTransport {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

fn message_endpoint(base: &Url, value: &str) -> anyhow::Result<Url> {
    let endpoint = base
        .join(value)
        .context("invalid MCP SSE message endpoint")?;
    if !matches!(endpoint.scheme(), "http" | "https") || endpoint.origin() != base.origin() {
        bail!("MCP SSE message endpoint must use the same HTTP origin as the SSE connection");
    }
    Ok(endpoint)
}

/// Bound raw events before the parser buffers incomplete lines or multiline data.
#[derive(Default)]
struct EventSize {
    bytes: usize,
    line_bytes: usize,
    previous_cr: bool,
}

impl EventSize {
    fn observe(&mut self, chunk: &[u8]) -> io::Result<()> {
        for &byte in chunk {
            if self.previous_cr {
                self.previous_cr = false;
                if byte == b'\n' {
                    continue;
                }
            }
            if matches!(byte, b'\r' | b'\n') {
                if self.line_bytes == 0 {
                    self.bytes = 0;
                }
                self.line_bytes = 0;
                self.previous_cr = byte == b'\r';
            } else {
                self.line_bytes += 1;
            }
            self.bytes += 1;
            if self.bytes > MAX_EVENT_BYTES {
                return Err(io::Error::other("MCP SSE event exceeds 16 MiB"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
