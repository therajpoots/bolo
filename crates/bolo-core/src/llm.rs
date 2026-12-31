//! Clients for the local language model: llama.cpp's server and Ollama.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::catalog::{Cleanup, ModelSpec};
use crate::net::{self, Interrupt, Reach};
use crate::prompt::{self, Destination, Message};
use crate::vocabulary::Vocabulary;

/// Some small models go on with empty lines until they are stopped. In JSON a new
/// line is written like this.
const EMPTY_LINES: &str = "\\n\\n\\n\\n";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    Ollama {
        url: String,
        model: String,
    },
    /// llama.cpp's `llama-server` or another OpenAI-compatible local server.
    LlamaCpp {
        url: String,
        api_key: Option<String>,
    },
}

impl Endpoint {
    fn base(&self) -> &str {
        match self {
            Self::Ollama { url, .. } | Self::LlamaCpp { url, .. } => url.trim_end_matches('/'),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LlmError {
    #[error("{0}")]
    Blocked(String),
    #[error("no language model is running at {0}")]
    Unreachable(String),
    #[error("the language model stopped, probably because memory ran out")]
    Stopped,
    #[error("the language model took longer than {0} seconds")]
    TimedOut(u64),
    #[error("Ollama does not have the model \"{0}\". Install it with: ollama pull {0}")]
    ModelMissing(String),
    #[error("choose an Ollama model in Settings first")]
    NoModelChosen,
    #[error("the language model is still loading")]
    Loading,
    #[error("the language model reported an error: {0}")]
    Server(String),
    #[error("the language model sent an unreadable reply")]
    BadReply,
    /// Nobody wanted the answer any more.
    #[error("it was stopped")]
    Interrupted,
    /// The model in use was trained for nothing else.
    #[error("{0} only cleans up dictation. Choose a model such as Qwen3.5 2B in Models for this")]
    OnlyCleansUp(String),
}

/// Which of the server's parallel slots a request uses. Keeping dictation in a
/// slot of its own means long meeting notes never evict its cached prompt or
/// make it wait in line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lane {
    Dictation,
    Background,
}

#[derive(Debug, Clone)]
pub struct Completion {
    pub text: String,
    pub elapsed: Duration,
    /// The reply hit the token limit and is incomplete.
    pub truncated: bool,
    /// How fast the reply was written, if the server says so and the reply was
    /// long enough to tell.
    pub tokens_per_second: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Health {
    pub models: Vec<String>,
}

pub struct LlmClient {
    endpoint: Endpoint,
    reach: Reach,
    interrupt: Interrupt,
    /// The model Bolo runs behind the endpoint, when it is Bolo's own server.
    model: Option<&'static ModelSpec>,
}

#[derive(Deserialize)]
struct ChatReply {
    choices: Vec<ChatChoice>,
    /// Only llama.cpp sends this.
    #[serde(default)]
    timings: Timings,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Timings {
    predicted_n: u32,
    predicted_per_second: f64,
}

impl Timings {
    fn speed(&self) -> Option<u32> {
        (self.predicted_n >= 5).then_some(self.predicted_per_second as u32)
    }
}

#[derive(Deserialize)]
struct ChatChoice {
    message: ReplyMessage,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct ReplyMessage {
    #[serde(default)]
    content: Option<String>,
}

#[derive(Deserialize)]
struct OllamaReply {
    message: ReplyMessage,
    #[serde(default)]
    done_reason: Option<String>,
}

impl LlmClient {
    pub fn new(endpoint: Endpoint, reach: Reach) -> Self {
        Self {
            endpoint,
            reach,
            interrupt: Interrupt::never(),
            model: None,
        }
    }

    /// The server runs this model from the catalog.
    pub fn running(mut self, model: &'static ModelSpec) -> Self {
        self.model = Some(model);
        self
    }

    /// The model and how it must be asked, when it does nothing but clean up
    /// dictation.
    pub fn cleanup_model(&self) -> Option<(&'static ModelSpec, Cleanup)> {
        self.model
            .and_then(|model| model.cleanup.map(|cleanup| (model, cleanup)))
    }

    /// An error for work that a model which only cleans up cannot do.
    pub fn general_needed(&self) -> Result<(), LlmError> {
        match self.cleanup_model() {
            Some((model, _)) => Err(LlmError::OnlyCleansUp(model.name.to_owned())),
            None => Ok(()),
        }
    }

    /// Give up on a request as soon as this says so. The server then stops writing,
    /// instead of making the next request wait for an answer that nobody wants.
    pub fn until(mut self, interrupt: Interrupt) -> Self {
        self.interrupt = interrupt;
        self
    }

    /// Quick check that the server is up and the chosen model is available.
    pub fn health(&self) -> Result<Health, LlmError> {
        let timeout = Duration::from_secs(3);
        match &self.endpoint {
            Endpoint::Ollama { model, .. } => {
                let reply = self.get("/api/tags", timeout)?;
                let models = names(&reply["models"], "name");
                if model.is_empty() {
                    return Err(LlmError::NoModelChosen);
                }
                if !models.iter().any(|name| ollama_name_matches(name, model)) {
                    return Err(LlmError::ModelMissing(model.clone()));
                }
                Ok(Health { models })
            }
            Endpoint::LlamaCpp { .. } => {
                // `/health` is llama.cpp's own; `/v1/models` exists everywhere.
                match self.get("/health", timeout) {
                    Ok(_) => {}
                    Err(LlmError::Server(_)) => {}
                    Err(error) => return Err(error),
                }
                let reply = self.get("/v1/models", timeout)?;
                Ok(Health {
                    models: names(&reply["data"], "id"),
                })
            }
        }
    }

    /// Models an Ollama server has installed, for the picker in Settings.
    pub fn list_models(&self) -> Result<Vec<String>, LlmError> {
        let timeout = Duration::from_secs(3);
        match &self.endpoint {
            Endpoint::Ollama { .. } => Ok(names(&self.get("/api/tags", timeout)?["models"], "name")),
            Endpoint::LlamaCpp { .. } => Ok(names(&self.get("/v1/models", timeout)?["data"], "id")),
        }
    }

    pub fn complete(
        &self,
        messages: &[Message],
        max_tokens: u32,
        lane: Lane,
        timeout: Duration,
    ) -> Result<Completion, LlmError> {
        self.completion(messages, max_tokens, lane, timeout, None)
    }

    /// Constrain an assistant proposal on the server; the caller still validates it.
    pub fn complete_json(
        &self,
        messages: &[Message],
        max_tokens: u32,
        lane: Lane,
        timeout: Duration,
        schema: &Value,
    ) -> Result<Completion, LlmError> {
        self.completion(messages, max_tokens, lane, timeout, Some(schema))
    }

    fn completion(
        &self,
        messages: &[Message],
        max_tokens: u32,
        lane: Lane,
        timeout: Duration,
        schema: Option<&Value>,
    ) -> Result<Completion, LlmError> {
        let started = Instant::now();
        let (text, stop_reason, tokens_per_second) = match &self.endpoint {
            Endpoint::Ollama { model, .. } => {
                if model.is_empty() {
                    return Err(LlmError::NoModelChosen);
                }
                let mut body = json!({
                    "model": model,
                    "messages": messages,
                    "stream": false,
                    "think": false,
                    "keep_alive": "20m",
                    "options": { "temperature": 0, "num_predict": max_tokens, "num_ctx": 8192 },
                });
                if let Some(schema) = schema {
                    body["format"] = schema.clone();
                    body["options"]["stop"] = json!([EMPTY_LINES]);
                }
                let reply: OllamaReply = self.post("/api/chat", &body, timeout)?;
                (reply.message.content, reply.done_reason, None)
            }
            Endpoint::LlamaCpp { .. } => {
                let mut body = json!({
                    "messages": messages,
                    "stream": false,
                    "temperature": 0,
                    "max_tokens": max_tokens,
                    "cache_prompt": true,
                    // A model that only cleans up has a single slot.
                    "id_slot": match lane {
                        Lane::Background if self.cleanup_model().is_none() => 1,
                        _ => 0,
                    },
                    "chat_template_kwargs": { "enable_thinking": false },
                });
                if let Some(schema) = schema {
                    body["stop"] = json!([EMPTY_LINES]);
                    body["response_format"] = json!({
                        "type": "json_schema", "json_schema": { "name": "bolo_action", "strict": true, "schema": schema }
                    });
                }
                let reply: ChatReply = self.post("/v1/chat/completions", &body, timeout)?;
                let speed = reply.timings.speed();
                let choice = reply.choices.into_iter().next().ok_or(LlmError::BadReply)?;
                (choice.message.content, choice.finish_reason, speed)
            }
        };
        Ok(Completion {
            text: text.ok_or(LlmError::BadReply)?,
            elapsed: started.elapsed(),
            truncated: stop_reason.as_deref() == Some("length"),
            tokens_per_second,
        })
    }

    /// Have the server read a prompt prefix ahead of time, so the first
    /// dictation in a mode is as fast as the next ones. It also has to write a
    /// few words: a graphics card prepares separate programs for that.
    pub fn warm_up(&self, prefix: &[Message]) -> Result<Completion, LlmError> {
        let messages = match self.cleanup_model() {
            // Its own prompt is short and the same for every mode.
            Some((_, style)) => prompt::cleanup(
                style,
                Destination::General,
                &Vocabulary::default(),
                "so um i will be there by friday no wait thursday",
            ),
            None => {
                let mut messages = prefix.to_vec();
                messages.push(Message::new(
                    "user",
                    "<speech>\nji bilkul main kal subah das baje tak aa jaoon ga\n</speech>",
                ));
                messages
            }
        };
        self.complete(&messages, 10, Lane::Dictation, Duration::from_secs(90))
    }

    fn get(&self, path: &str, timeout: Duration) -> Result<Value, LlmError> {
        let mut request =
            net::client(self.reach, Some(timeout)).get(format!("{}{path}", self.endpoint.base()));
        if let Some(authorization) = self.authorization() {
            request = request.header("Authorization", authorization);
        }
        let response = request.call().map_err(|error| self.explain(error, timeout))?;
        self.read(response, timeout)
    }

    fn post<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        body: &Value,
        timeout: Duration,
    ) -> Result<T, LlmError> {
        let mut request = net::interruptible_client(self.reach, Some(timeout), self.interrupt.clone())
            .post(format!("{}{path}", self.endpoint.base()));
        if let Some(authorization) = self.authorization() {
            request = request.header("Authorization", authorization);
        }
        let response = request
            .send_json(body)
            .map_err(|error| self.explain(error, timeout))?;
        self.read(response, timeout)
    }

    fn authorization(&self) -> Option<String> {
        match &self.endpoint {
            Endpoint::LlamaCpp {
                api_key: Some(key), ..
            } => Some(format!("Bearer {key}")),
            _ => None,
        }
    }

    fn read<T: serde::de::DeserializeOwned>(
        &self,
        mut response: ureq::http::Response<ureq::Body>,
        timeout: Duration,
    ) -> Result<T, LlmError> {
        let status = response.status().as_u16();
        if (200..300).contains(&status) {
            return response.body_mut().read_json().map_err(|error| match error {
                _ if self.interrupt.is_over() => LlmError::Interrupted,
                ureq::Error::Timeout(_) => LlmError::TimedOut(timeout.as_secs()),
                _ => LlmError::BadReply,
            });
        }
        if status == 503 {
            return Err(LlmError::Loading);
        }
        let body = response.body_mut().read_to_string().unwrap_or_default();
        let message = serde_json::from_str::<Value>(&body)
            .ok()
            .and_then(|value| {
                value["error"]["message"]
                    .as_str()
                    .or_else(|| value["error"].as_str())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| format!("status {status}"));
        if let Endpoint::Ollama { model, .. } = &self.endpoint {
            if status == 404 && message.contains("not found") {
                return Err(LlmError::ModelMissing(model.clone()));
            }
        }
        Err(LlmError::Server(message))
    }

    fn explain(&self, error: ureq::Error, timeout: Duration) -> LlmError {
        if let Some(blocked) = net::blocked_reason(&error) {
            return LlmError::Blocked(blocked.to_string());
        }
        match error {
            _ if self.interrupt.is_over() => LlmError::Interrupted,
            // Nothing accepts the connection: the server is not running.
            ureq::Error::Timeout(ureq::Timeout::Connect) => {
                LlmError::Unreachable(self.endpoint.base().to_owned())
            }
            ureq::Error::Timeout(_) => LlmError::TimedOut(timeout.as_secs().max(1)),
            // Only Bolo's own server has a key, and it was running just now.
            _ if self.authorization().is_some() => LlmError::Stopped,
            _ => LlmError::Unreachable(self.endpoint.base().to_owned()),
        }
    }
}

fn names(list: &Value, key: &str) -> Vec<String> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item[key].as_str().map(str::to_owned))
        .collect()
}

/// `qwen3.5` means `qwen3.5:latest`.
fn ollama_name_matches(installed: &str, wanted: &str) -> bool {
    installed == wanted || (!wanted.contains(':') && installed == format!("{wanted}:latest"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::serve;
    use std::net::TcpListener;

    fn llama(url: String) -> LlmClient {
        LlmClient::new(Endpoint::LlamaCpp { url, api_key: None }, Reach::Loopback)
    }

    fn ollama(url: String, model: &str) -> LlmClient {
        let model = model.to_owned();
        LlmClient::new(Endpoint::Ollama { url, model }, Reach::Loopback)
    }

    fn ask(client: &LlmClient, timeout_ms: u64) -> Result<Completion, LlmError> {
        client.complete(
            &[Message::new("user", "salam")],
            16,
            Lane::Dictation,
            Duration::from_millis(timeout_ms),
        )
    }

    /// An address nothing listens on: bind a port, then let it go.
    fn unused_address() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", listener.local_addr().unwrap())
    }

    #[test]
    fn a_stopped_server_is_reported_as_unreachable() {
        for client in [llama(unused_address()), ollama(unused_address(), "qwen3.5:2b")] {
            assert!(matches!(ask(&client, 4_000), Err(LlmError::Unreachable(_))));
            assert!(matches!(client.health(), Err(LlmError::Unreachable(_))));
        }
    }

    #[test]
    fn a_slow_server_times_out() {
        let url = serve("200 OK", "{}", Duration::from_millis(1_500));
        let started = Instant::now();
        assert!(matches!(ask(&llama(url), 300), Err(LlmError::TimedOut(_))));
        assert!(
            started.elapsed() < Duration::from_millis(1_200),
            "gave up in time"
        );
    }

    #[test]
    fn replies_are_read_from_both_servers() {
        let url = serve(
            "200 OK",
            r#"{"choices":[{"message":{"content":"Salam."},"finish_reason":"stop"}],
                "timings":{"predicted_n":12,"predicted_per_second":58.7}}"#,
            Duration::ZERO,
        );
        let reply = ask(&llama(url), 4_000).unwrap();
        assert_eq!((reply.text.as_str(), reply.truncated), ("Salam.", false));
        assert_eq!(reply.tokens_per_second, Some(58));

        let url = serve(
            "200 OK",
            r#"{"message":{"role":"assistant","content":"Salam."},"done_reason":"length"}"#,
            Duration::ZERO,
        );
        let reply = ask(&ollama(url, "m"), 4_000).unwrap();
        assert_eq!((reply.text.as_str(), reply.truncated), ("Salam.", true));
    }

    #[test]
    fn a_missing_ollama_model_says_how_to_install_it() {
        let url = serve("200 OK", r#"{"models":[{"name":"llama3:8b"}]}"#, Duration::ZERO);
        let error = ollama(url, "qwen3.5:2b").health().unwrap_err();
        assert!(error.to_string().contains("ollama pull qwen3.5:2b"), "{error}");
    }

    #[test]
    fn server_errors_and_loading_are_told_apart() {
        let url = serve("503 Service Unavailable", "{}", Duration::ZERO);
        assert_eq!(ask(&llama(url), 4_000).unwrap_err(), LlmError::Loading);
        let url = serve(
            "500 Internal Server Error",
            r#"{"error":{"message":"out of memory"}}"#,
            Duration::ZERO,
        );
        assert_eq!(
            ask(&llama(url), 4_000).unwrap_err(),
            LlmError::Server("out of memory".into())
        );
    }

    #[test]
    fn a_cloud_endpoint_is_blocked() {
        let client = llama("https://api.openai.com".into());
        assert!(matches!(ask(&client, 4_000), Err(LlmError::Blocked(_))));
    }
}
