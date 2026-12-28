//! Opt-in HTTP adapters. No endpoint selection from model data; the only
//! callback carries a local step number and a bounded byte count.
mod config;
mod stream;
mod wire;

pub use config::Config;

use std::time::Duration;

use aries_audit_runtime::{
    CancelToken, Decision, DecisionProvider, ModelError, ModelInfo, ModelRequest,
    TokenUsage as Usage,
};
use reqwest::{Client, header};
use tokio::time::sleep;

/// At most one check request and one conclusion. Enforced independently of
/// the runtime step budget, including if a library caller reuses the provider.
pub const MAX_REQUESTS: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Protocol {
    Responses,
    Chat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Failure {
    Transport,
    Timeout,
    Cancelled,
    Redirect,
    Authentication,
    RateLimited,
    Server,
    Http,
    Malformed,
    Truncated,
    TooLarge,
    Refused,
    InvalidDecision,
    RequestLimit,
    TokenLimit,
}

impl From<Failure> for ModelError {
    fn from(error: Failure) -> Self {
        let code = match error {
            Failure::Transport => "transport",
            Failure::Timeout => "timeout",
            Failure::Cancelled => "cancelled",
            Failure::Redirect => "redirect",
            Failure::Authentication => "authentication",
            Failure::RateLimited => "rate-limited",
            Failure::Server => "server-error",
            Failure::Http => "http-status",
            Failure::Malformed => "malformed-response",
            Failure::Truncated => "truncated",
            Failure::TooLarge => "response-too-large",
            Failure::Refused => "refused",
            Failure::InvalidDecision => "invalid-decision",
            Failure::RequestLimit => "request-limit",
            Failure::TokenLimit => "output-token-limit",
        };
        Self::Provider { code }
    }
}

pub struct ModelProvider {
    config: Config,
    client: Client,
    cancel: CancelToken,
    progress: Box<dyn FnMut(u32, usize)>,
    requests: u32,
    tokens: Usage,
}

impl ModelProvider {
    pub fn new(
        config: Config,
        cancel: CancelToken,
        progress: impl FnMut(u32, usize) + 'static,
    ) -> Result<Self, &'static str> {
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .pool_max_idle_per_host(0)
            .http1_only()
            .build()
            .map_err(|_| "cannot initialize HTTPS client")?;
        Ok(Self {
            config,
            client,
            cancel,
            progress: Box::new(progress),
            requests: 0,
            tokens: Usage::default(),
        })
    }

    fn exchange(&mut self, request: &ModelRequest<'_>) -> Result<(String, Usage), Failure> {
        // This is a synchronous API; block_on cannot nest inside a Tokio task.
        if tokio::runtime::Handle::try_current().is_ok() {
            return Err(Failure::Transport);
        }
        let cfg = &self.config;
        let payload = wire::request(cfg, request);
        let mut post = self
            .client
            .post(cfg.endpoint.clone())
            .header(header::ACCEPT, "text/event-stream")
            .json(&payload);
        if let Some(auth) = &cfg.authorization {
            post = post.header(header::AUTHORIZATION, auth.clone());
        }
        // A short-lived executor bridges the synchronous DecisionProvider API.
        // Drop the in-flight future on either stop (including during connect or
        // between chunks). Do not join a potentially blocked system DNS lookup.
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| Failure::Transport)?;
        let result = rt.block_on(async {
            let mut progress = |bytes| (self.progress)(request.step, bytes);
            tokio::select! {
                biased;
                _ = cancelled(&self.cancel) => Err(Failure::Cancelled),
                _ = sleep(cfg.timeout) => Err(Failure::Timeout),
                result = receive(post, cfg.protocol, &mut progress) => result,
            }
        });
        rt.shutdown_background();
        result
    }
}

async fn cancelled(token: &CancelToken) {
    while !token.is_cancelled() {
        sleep(Duration::from_millis(20)).await;
    }
}

async fn receive(
    post: reqwest::RequestBuilder,
    protocol: Protocol,
    progress: &mut dyn FnMut(usize),
) -> Result<(String, Usage), Failure> {
    let mut response = post.send().await.map_err(|_| Failure::Transport)?;
    match response.status().as_u16() {
        200 => (),
        300..=399 => return Err(Failure::Redirect),
        401 | 403 => return Err(Failure::Authentication),
        429 => return Err(Failure::RateLimited),
        500..=599 => return Err(Failure::Server),
        _ => return Err(Failure::Http),
    }
    let mime = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next());
    if !mime.is_some_and(|v| v.trim().eq_ignore_ascii_case("text/event-stream")) {
        return Err(Failure::Malformed);
    }
    let mut stream = stream::Stream::new(protocol);
    while let Some(bytes) = response.chunk().await.map_err(|_| Failure::Truncated)? {
        stream.feed(&bytes, progress)?;
    }
    stream.finish()
}

fn aggregate(a: Usage, b: Usage) -> Usage {
    fn sum(a: Option<u64>, b: Option<u64>) -> Option<u64> {
        a?.checked_add(b?)
    }
    Usage {
        input_tokens: sum(a.input_tokens, b.input_tokens),
        output_tokens: sum(a.output_tokens, b.output_tokens),
        total_tokens: sum(a.total_tokens, b.total_tokens),
    }
}

impl DecisionProvider for ModelProvider {
    fn info(&self) -> ModelInfo {
        ModelInfo {
            id: self.config.provider,
            source: "http",
            simulated: false,
            script_entries: 0,
        }
    }

    fn usage(&self) -> Option<(u32, Usage)> {
        Some((self.requests, self.tokens))
    }

    fn decide(&mut self, request: &ModelRequest<'_>) -> Result<Decision, ModelError> {
        if self.cancel.is_cancelled() {
            return Err(Failure::Cancelled.into());
        }
        if self.requests >= MAX_REQUESTS {
            return Err(Failure::RequestLimit.into());
        }
        self.requests += 1;
        let response = self.exchange(request);
        // Even a failed request can incur cost; never report partial sums as totals.
        let usage = response
            .as_ref()
            .map(|(_, usage)| *usage)
            .unwrap_or_default();
        self.tokens = if self.requests == 1 {
            usage
        } else {
            aggregate(self.tokens, usage)
        };
        let (text, _) = response?;
        if usage
            .output_tokens
            .is_some_and(|n| n > u64::from(self.config.max_output_tokens))
        {
            return Err(Failure::TokenLimit.into());
        }
        wire::decision(&text).map_err(Into::into)
    }
}

#[cfg(test)]
mod tests;
