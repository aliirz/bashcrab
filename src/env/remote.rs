//! SWE-ReX-shaped HTTP remote environment.
//!
//! This is bashcrab's closest Rust equivalent to mini-swe-agent's
//! `SwerexDockerEnvironment` / `SwerexModalEnvironment`. Those mini classes
//! start a local SWE-ReX deployment (Docker or Modal) and then talk to its
//! runtime; here we speak the same HTTP surface that
//! [`swerex.runtime.remote.RemoteRuntime`](https://swe-rex.com/latest/api/runtimes/remote/)
//! uses against an already-running server:
//!
//! - `GET  {base}/is_alive`
//! - `POST {base}/create_session`  (optional bash session)
//! - `POST {base}/execute`         (Command → CommandResponse)
//! - `POST {base}/close`           (cleanup)
//!
//! Point `base_url` / `host` at a mock (wiremock) or a real SWE-ReX server.
//! Alias `remote` resolves here. Prefer `swerex_docker` /
//! [`crate::env::SwerexDockerEnvironment`] (real DockerDeployment) and
//! `swerex_modal` / [`crate::env::SwerexModalEnvironment`] for mini-class parity.

use crate::env::{check_finished, uname_vars, Environment};
use crate::error::{AgentFlowError, BashcrabError, Result};
use crate::model::CommandOutput;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tracing::{debug, info};
use uuid::Uuid;

/// Configuration for [`RemoteEnvironment`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteEnvironmentConfig {
    /// Full base URL (e.g. `http://127.0.0.1:8000`). Preferred over host+port.
    #[serde(default)]
    pub base_url: Option<String>,
    /// Host without scheme (SWE-ReX `RemoteRuntimeConfig.host` shape).
    #[serde(default = "default_host")]
    pub host: String,
    #[serde(default)]
    pub port: Option<u16>,
    /// Optional image metadata (used by batch runners / docs; not sent unless
    /// `send_image_on_start` is true).
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default = "default_cwd")]
    pub cwd: String,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default = "default_timeout")]
    pub timeout: u64,
    #[serde(default = "default_startup_timeout")]
    pub startup_timeout: u64,
    #[serde(default)]
    pub auth_token: Option<String>,
    /// When true, wait for `/is_alive` and `POST /create_session` on construct.
    #[serde(default = "default_true")]
    pub create_session_on_start: bool,
    #[serde(default)]
    pub session: String,
}

fn default_host() -> String {
    "http://127.0.0.1".into()
}
fn default_cwd() -> String {
    "/".into()
}
fn default_timeout() -> u64 {
    120
}
fn default_startup_timeout() -> u64 {
    60
}
fn default_true() -> bool {
    true
}

impl Default for RemoteEnvironmentConfig {
    fn default() -> Self {
        Self {
            base_url: None,
            host: default_host(),
            port: Some(8000),
            image: None,
            cwd: default_cwd(),
            env: HashMap::new(),
            timeout: default_timeout(),
            startup_timeout: default_startup_timeout(),
            auth_token: None,
            create_session_on_start: true,
            session: "default".into(),
        }
    }
}

impl RemoteEnvironmentConfig {
    /// Resolve the API base URL the way SWE-ReX `RemoteRuntime` does.
    pub fn api_url(&self) -> String {
        if let Some(base) = &self.base_url {
            return base.trim_end_matches('/').to_string();
        }
        let mut host = self.host.clone();
        if !host.starts_with("http://") && !host.starts_with("https://") {
            host = format!("http://{host}");
        }
        match self.port {
            Some(p) => format!("{host}:{p}"),
            None => host,
        }
    }
}

/// HTTP client for a SWE-ReX-compatible remote runtime.
pub struct RemoteEnvironment {
    config: RemoteEnvironmentConfig,
    client: reqwest::Client,
    started: AtomicBool,
}

impl RemoteEnvironment {
    pub async fn new(config: RemoteEnvironmentConfig) -> Result<Self> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(
                config.timeout.max(config.startup_timeout) + 5,
            ))
            .build()
            .map_err(|e| BashcrabError::Environment(e.to_string()))?;
        let env = Self {
            config,
            client,
            started: AtomicBool::new(false),
        };
        if env.config.create_session_on_start {
            env.start_session().await?;
        }
        Ok(env)
    }

    pub fn config(&self) -> &RemoteEnvironmentConfig {
        &self.config
    }

    fn headers(&self) -> reqwest::header::HeaderMap {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::CONTENT_TYPE,
            reqwest::header::HeaderValue::from_static("application/json"),
        );
        headers.insert(
            "X-Request-ID",
            reqwest::header::HeaderValue::from_str(&Uuid::new_v4().to_string())
                .unwrap_or_else(|_| reqwest::header::HeaderValue::from_static("bashcrab")),
        );
        if let Some(token) = &self.config.auth_token {
            if let Ok(v) = reqwest::header::HeaderValue::from_str(token) {
                headers.insert("X-API-Key", v);
            }
        }
        headers
    }

    async fn start_session(&self) -> Result<()> {
        let base = self.config.api_url();
        // Best-effort liveness (mock servers may omit /is_alive).
        let alive_url = format!("{base}/is_alive");
        let deadline =
            tokio::time::Instant::now() + Duration::from_secs(self.config.startup_timeout.max(1));
        loop {
            match self
                .client
                .get(&alive_url)
                .headers(self.headers())
                .timeout(Duration::from_secs(5))
                .send()
                .await
            {
                Ok(resp) if resp.status().is_success() => break,
                Ok(_) | Err(_) if tokio::time::Instant::now() >= deadline => {
                    // Proceed anyway — some mocks only implement /execute.
                    break;
                }
                _ => {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }

        let session = if self.config.session.is_empty() {
            "default"
        } else {
            self.config.session.as_str()
        };
        let body = json!({
            "session": session,
            "session_type": "bash",
            "startup_source": [],
            "startup_timeout": 1.0,
        });
        let url = format!("{base}/create_session");
        debug!(%url, "remote create_session");
        let resp = self
            .client
            .post(&url)
            .headers(self.headers())
            .json(&body)
            .send()
            .await
            .map_err(|e| BashcrabError::Environment(format!("create_session failed: {e}")))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            // Tolerate servers that only expose /execute (still mock-friendly).
            if status.as_u16() != 404 {
                return Err(BashcrabError::Environment(format!(
                    "create_session HTTP {status}: {text}"
                )));
            }
        }
        self.started.store(true, Ordering::SeqCst);
        info!(base = %base, "remote environment session ready");
        Ok(())
    }
}

#[async_trait]
impl Environment for RemoteEnvironment {
    async fn execute(
        &self,
        action: &crate::model::Action,
        cwd: Option<&str>,
        timeout: Option<u64>,
    ) -> std::result::Result<CommandOutput, AgentFlowError> {
        let command = action.command.as_str();
        let base = self.config.api_url();
        let url = format!("{base}/execute");
        let workdir = cwd
            .filter(|s| !s.is_empty())
            .unwrap_or(self.config.cwd.as_str());
        let timeout_secs = timeout.unwrap_or(self.config.timeout);
        let body = json!({
            "command": command,
            "shell": true,
            "check": false,
            "cwd": workdir,
            "timeout": timeout_secs as f64,
            "merge_output_streams": true,
            "env": if self.config.env.is_empty() {
                Value::Null
            } else {
                json!(self.config.env)
            },
        });
        debug!(%url, %command, "remote execute");

        let result = tokio::time::timeout(
            Duration::from_secs(timeout_secs + 5),
            self.client
                .post(&url)
                .headers(self.headers())
                .json(&body)
                .send(),
        )
        .await;

        let output = match result {
            Ok(Ok(resp)) => {
                if !resp.status().is_success() {
                    let status = resp.status();
                    let text = resp.text().await.unwrap_or_default();
                    CommandOutput {
                        output: text.clone(),
                        returncode: -1,
                        exception_info: format!(
                            "An error occurred while executing the command: HTTP {status}: {text}"
                        ),
                        extra: HashMap::from([(
                            "exception_type".into(),
                            Value::String("HttpError".into()),
                        )]),
                    }
                } else {
                    match resp.json::<Value>().await {
                        Ok(v) => {
                            let stdout =
                                v.get("stdout").and_then(|x| x.as_str()).unwrap_or_default();
                            let stderr =
                                v.get("stderr").and_then(|x| x.as_str()).unwrap_or_default();
                            // Prefer merged `output` if a mock returns mini-style payload.
                            let mut combined = v
                                .get("output")
                                .and_then(|x| x.as_str())
                                .map(|s| s.to_string())
                                .unwrap_or_else(|| stdout.to_string());
                            if combined.is_empty() && !stderr.is_empty() {
                                combined = stderr.to_string();
                            } else if !stderr.is_empty() && !combined.contains(stderr) {
                                if !combined.is_empty() && !combined.ends_with('\n') {
                                    combined.push('\n');
                                }
                                combined.push_str(stderr);
                            }
                            let returncode = v
                                .get("exit_code")
                                .or_else(|| v.get("returncode"))
                                .and_then(|x| x.as_i64())
                                .unwrap_or(0) as i32;
                            CommandOutput {
                                output: combined,
                                returncode,
                                exception_info: String::new(),
                                extra: HashMap::new(),
                            }
                        }
                        Err(e) => CommandOutput {
                            output: String::new(),
                            returncode: -1,
                            exception_info: format!(
                                "An error occurred while executing the command: {e}"
                            ),
                            extra: HashMap::from([(
                                "exception_type".into(),
                                Value::String("JsonError".into()),
                            )]),
                        },
                    }
                }
            }
            Ok(Err(e)) => CommandOutput {
                output: String::new(),
                returncode: -1,
                exception_info: format!("An error occurred while executing the command: {e}"),
                extra: HashMap::from([(
                    "exception_type".into(),
                    Value::String("HttpError".into()),
                )]),
            },
            Err(_elapsed) => CommandOutput {
                output: String::new(),
                returncode: -1,
                exception_info: format!(
                    "An error occurred while executing the command: TimeoutExpired after {timeout_secs}s"
                ),
                extra: HashMap::from([(
                    "exception_type".into(),
                    Value::String("TimeoutExpired".into()),
                )]),
            },
        };

        check_finished(&output)?;
        Ok(output)
    }

    fn get_template_vars(&self) -> HashMap<String, Value> {
        let mut map: HashMap<String, Value> = uname_vars().into_iter().collect();
        if let Ok(Value::Object(obj)) = serde_json::to_value(&self.config) {
            for (k, v) in obj {
                map.insert(k, v);
            }
        }
        map.insert("api_url".into(), Value::String(self.config.api_url()));
        map
    }

    fn serialize_info(&self) -> Value {
        json!({
            "config": {
                "environment": self.config,
                "environment_type": "minisweagent.environments.extra.swerex_docker.SwerexDockerEnvironment",
            },
            "note": "SWE-ReX RemoteRuntime HTTP client (BYO server / deployment already started)",
        })
    }

    async fn cleanup(&self) -> Result<()> {
        let base = self.config.api_url();
        let url = format!("{base}/close");
        let _ = self.client.post(&url).headers(self.headers()).send().await;
        self.started.store(false, Ordering::SeqCst);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn api_url_from_base_and_host_port() {
        let with_base = RemoteEnvironmentConfig {
            base_url: Some("http://example:9/".into()),
            ..Default::default()
        };
        assert_eq!(with_base.api_url(), "http://example:9");
        let with_host = RemoteEnvironmentConfig {
            base_url: None,
            host: "127.0.0.1".into(),
            port: Some(9000),
            ..Default::default()
        };
        assert_eq!(with_host.api_url(), "http://127.0.0.1:9000");
    }

    #[tokio::test]
    async fn mock_http_execute_and_session() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/is_alive"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"is_alive": true})))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/create_session"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "output": "",
                "session_type": "bash"
            })))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/execute"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "stdout": "hello-remote\n",
                "stderr": "",
                "exit_code": 0
            })))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/close"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .mount(&server)
            .await;

        let env = RemoteEnvironment::new(RemoteEnvironmentConfig {
            base_url: Some(server.uri()),
            create_session_on_start: true,
            timeout: 10,
            startup_timeout: 5,
            ..Default::default()
        })
        .await
        .unwrap();

        let out = env.execute_command("echo hi").await.unwrap();
        assert_eq!(out.returncode, 0);
        assert!(out.output.contains("hello-remote"));
        env.cleanup().await.unwrap();
    }

    #[tokio::test]
    async fn mock_submission_sentinel() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/execute"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "stdout": "COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\npatch\n",
                "stderr": "",
                "exit_code": 0
            })))
            .mount(&server)
            .await;

        let env = RemoteEnvironment::new(RemoteEnvironmentConfig {
            base_url: Some(server.uri()),
            create_session_on_start: false,
            ..Default::default()
        })
        .await
        .unwrap();
        let err = env.execute_command("submit").await.unwrap_err();
        assert!(matches!(err, AgentFlowError::Submitted { .. }));
    }
}
