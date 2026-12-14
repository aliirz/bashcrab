//! Contree environment — Nebius Contree hosted sandbox API (G30).
//!
//! Mini uses [`contree-sdk`](https://github.com/nebius/contree-sdk) /
//! [`contree-client`](https://pypi.org/project/contree-client/) (OpenAPI).
//! bashcrab speaks the same public HTTP surface:
//!
//! - `POST {base}/v1/images/import` — pull/import OCI image (mini `images.oci`)
//! - `GET  {base}/v1/operations/{id}` — poll until terminal
//! - `POST {base}/v1/instances` — spawn command on tip image (mini `session.run`)
//!
//! Auth: `Authorization: Bearer <token>`; optional `Project: <project>` header.
//! Config mirrors mini `ContreeEnvironmentConfig` (`contree_config`, image,
//! image_tag, cwd, cwd_auto_create, env, forward_env, interpreter, timeout,
//! import_username / import_password).
//!
//! Default base URL: `https://api.tokenfactory.nebius.com/sandboxes`
//! (contree-client `DEFAULT_BASE_URL`). Override via `contree_config.url` /
//! `$CONTREE_URL` / `$MSWEA_CONTREE_URL`. Token via `contree_config.token` /
//! `$CONTREE_TOKEN` / `$NEBIUS_API_KEY`.

use crate::env::{check_finished, uname_vars, Environment};
use crate::error::{AgentFlowError, BashcrabError, Result};
use crate::model::{Action, CommandOutput};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use tracing::{debug, info, warn};

/// Default Contree / Nebius sandboxes endpoint (contree-client `DEFAULT_BASE_URL`).
pub const DEFAULT_BASE_URL: &str = "https://api.tokenfactory.nebius.com/sandboxes";

/// Contree connection settings (mini `contree_sdk.config.ContreeConfig` + newer profile).
///
/// Mini ContreeConfig (sdk ≥0.2) uses `base_url` + `token` (values or env-var *names*).
/// Newer SDK profiles also accept `url` / `project` / `auth_type`. We accept all keys.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ContreeConfig {
    /// Mini ContreeConfig field (preferred). API origin without `/v1`.
    #[serde(default)]
    pub base_url: Option<String>,
    /// Alias for [`Self::base_url`] (newer SDK / ConnectionConfig).
    #[serde(default)]
    pub url: Option<String>,
    /// Auth token, or the env-var *name* to load from (mini ContreeConfig behavior).
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default)]
    pub project: Option<String>,
    /// `iam` (default) or `jwt` — recorded for parity; Bearer auth either way.
    #[serde(default)]
    pub auth_type: Option<String>,
    /// Extra JSON passthrough for remaining ContreeConfig knobs (poll intervals, …).
    #[serde(flatten)]
    pub extra: HashMap<String, Value>,
}

/// Configuration for [`ContreeEnvironment`] (mini `ContreeEnvironmentConfig`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContreeEnvironmentConfig {
    pub contree_config: ContreeConfig,
    pub image: String,
    #[serde(default)]
    pub image_tag: Option<String>,
    #[serde(default = "default_cwd")]
    pub cwd: String,
    #[serde(default = "default_true")]
    pub cwd_auto_create: bool,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub forward_env: Vec<String>,
    #[serde(default = "default_interpreter")]
    pub interpreter: Vec<String>,
    #[serde(default = "default_timeout")]
    pub timeout: u64,
    #[serde(default)]
    pub import_username: Option<String>,
    #[serde(default)]
    pub import_password: Option<String>,
    /// Poll interval for operation status (seconds). Tests may lower this.
    #[serde(default = "default_poll_interval")]
    pub poll_interval_secs: f64,
}

fn default_cwd() -> String {
    "/".into()
}
fn default_true() -> bool {
    true
}
fn default_interpreter() -> Vec<String> {
    vec!["bash".into(), "-c".into()]
}
fn default_timeout() -> u64 {
    100
}
fn default_poll_interval() -> f64 {
    0.5
}

impl Default for ContreeEnvironmentConfig {
    fn default() -> Self {
        Self {
            contree_config: ContreeConfig::default(),
            image: String::new(),
            image_tag: None,
            cwd: default_cwd(),
            cwd_auto_create: true,
            env: HashMap::new(),
            forward_env: Vec::new(),
            interpreter: default_interpreter(),
            timeout: default_timeout(),
            import_username: None,
            import_password: None,
            poll_interval_secs: default_poll_interval(),
        }
    }
}

/// Contree sandbox environment (mini `ContreeEnvironment`).
pub struct ContreeEnvironment {
    config: ContreeEnvironmentConfig,
    client: reqwest::Client,
    base_url: String,
    token: String,
    project: Option<String>,
    /// Tip image UUID (updated after each non-disposable run).
    tip_image: Arc<Mutex<String>>,
    started: AtomicBool,
}

impl ContreeEnvironment {
    pub async fn new(config: ContreeEnvironmentConfig) -> Result<Self> {
        if config.image.is_empty() {
            return Err(BashcrabError::Environment(
                "ContreeEnvironment requires `image`".into(),
            ));
        }
        let base_url = resolve_base_url(&config.contree_config);
        let token = resolve_token(&config.contree_config)?;
        let project = config
            .contree_config
            .project
            .clone()
            .filter(|s| !s.is_empty())
            .or_else(|| std::env::var("CONTREE_PROJECT").ok())
            .or_else(|| std::env::var("NEBIUS_PROJECT").ok());

        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(
                config.timeout.saturating_add(60).max(120),
            ))
            .build()
            .map_err(|e| BashcrabError::Environment(format!("contree http client: {e}")))?;

        let env = Self {
            config,
            client,
            base_url,
            token,
            project,
            tip_image: Arc::new(Mutex::new(String::new())),
            started: AtomicBool::new(false),
        };
        env.start().await?;
        Ok(env)
    }

    pub fn config(&self) -> &ContreeEnvironmentConfig {
        &self.config
    }

    async fn start(&self) -> Result<()> {
        if self.started.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let tip = self.resolve_image().await?;
        *self.tip_image.lock().await = tip;
        if self.config.cwd_auto_create {
            let mkdir = format!("mkdir -p {}", shlex_quote(&self.config.cwd));
            let out = self.run_shell(&mkdir, "/", Some(self.config.timeout)).await;
            if out.returncode != 0 && !out.exception_info.is_empty() {
                warn!(
                    returncode = out.returncode,
                    info = %out.exception_info,
                    "contree cwd_auto_create mkdir returned error"
                );
            }
        }
        Ok(())
    }

    fn api(&self, path: &str) -> String {
        format!(
            "{}/v1{}",
            self.base_url.trim_end_matches('/'),
            if path.starts_with('/') {
                path.to_string()
            } else {
                format!("/{path}")
            }
        )
    }

    fn auth_headers(&self) -> reqwest::header::HeaderMap {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::AUTHORIZATION,
            format!("Bearer {}", self.token)
                .parse()
                .unwrap_or_else(|_| reqwest::header::HeaderValue::from_static("Bearer")),
        );
        headers.insert(
            reqwest::header::USER_AGENT,
            reqwest::header::HeaderValue::from_static("bashcrab-contree/0.1"),
        );
        if let Some(p) = &self.project {
            if let Ok(v) = p.parse() {
                headers.insert("Project", v);
            }
        }
        headers
    }

    /// Import / resolve OCI image to a tip UUID (mini `images.oci` + session tip).
    async fn resolve_image(&self) -> Result<String> {
        let image = self.config.image.trim();
        if looks_like_uuid(image) {
            return Ok(image.to_string());
        }
        if let Some(tag) = image.strip_prefix("tag:") {
            if !tag.is_empty() {
                return Ok(image.to_string());
            }
        }
        // Prefer tagged reference when image_tag is set and no registry credentials needed.
        if let Some(tag) = &self.config.image_tag {
            if self.config.import_username.is_none() && !tag.is_empty() {
                // Still import so tip is a concrete UUID (matches mini pull path).
            }
        }

        let registry_url = if image.starts_with("docker://")
            || image.starts_with("http://")
            || image.starts_with("https://")
        {
            image.to_string()
        } else {
            format!("docker://{image}")
        };

        let mut registry = json!({ "url": registry_url });
        if let (Some(u), Some(p)) = (&self.config.import_username, &self.config.import_password) {
            registry.as_object_mut().unwrap().insert(
                "credentials".into(),
                json!({ "username": u, "password": p }),
            );
        }

        let mut body = json!({ "registry": registry });
        if let Some(tag) = &self.config.image_tag {
            body.as_object_mut()
                .unwrap()
                .insert("tag".into(), Value::String(tag.clone()));
        }
        body.as_object_mut()
            .unwrap()
            .insert("timeout".into(), json!(300));

        info!(url = %self.api("/images/import"), "contree import image");
        let resp = self
            .client
            .post(self.api("/images/import"))
            .headers(self.auth_headers())
            .json(&body)
            .send()
            .await
            .map_err(|e| BashcrabError::Environment(format!("contree import: {e}")))?;
        let status = resp.status();
        let text = resp
            .text()
            .await
            .map_err(|e| BashcrabError::Environment(format!("contree import body: {e}")))?;
        if !status.is_success() {
            return Err(BashcrabError::Environment(format!(
                "contree import HTTP {status}: {text}"
            )));
        }
        let v: Value = serde_json::from_str(&text)
            .map_err(|e| BashcrabError::Environment(format!("contree import JSON: {e}: {text}")))?;
        let op_id = v
            .get("uuid")
            .and_then(|x| x.as_str())
            .ok_or_else(|| {
                BashcrabError::Environment(format!("contree import missing operation uuid: {text}"))
            })?
            .to_string();

        let op = self.wait_operation(&op_id, 600).await?;
        if !status_is_success(&op) {
            return Err(BashcrabError::Environment(format!(
                "contree import failed: status={} error={:?}",
                op.get("status").and_then(|s| s.as_str()).unwrap_or("?"),
                op.get("error")
            )));
        }
        if let Some(uuid) = op.get("result_image_uuid").and_then(|x| x.as_str()) {
            return Ok(uuid.to_string());
        }
        if let Some(uuid) = op.pointer("/result/image").and_then(|x| x.as_str()) {
            return Ok(uuid.to_string());
        }
        // Fall back to tagged reference if import succeeded without UUID (rare).
        if let Some(tag) = &self.config.image_tag {
            return Ok(format!("tag:{tag}"));
        }
        Err(BashcrabError::Environment(
            "contree import succeeded but no result_image_uuid".into(),
        ))
    }

    async fn wait_operation(&self, op_id: &str, max_wait_secs: u64) -> Result<Value> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(max_wait_secs);
        let interval = Duration::from_secs_f64(self.config.poll_interval_secs.max(0.05));
        loop {
            let resp = self
                .client
                .get(self.api(&format!("/operations/{op_id}")))
                .headers(self.auth_headers())
                .send()
                .await
                .map_err(|e| BashcrabError::Environment(format!("contree get op: {e}")))?;
            let status = resp.status();
            let text = resp
                .text()
                .await
                .map_err(|e| BashcrabError::Environment(format!("contree get op body: {e}")))?;
            if !status.is_success() {
                return Err(BashcrabError::Environment(format!(
                    "contree get operation HTTP {status}: {text}"
                )));
            }
            let v: Value = serde_json::from_str(&text).map_err(|e| {
                BashcrabError::Environment(format!("contree operation JSON: {e}: {text}"))
            })?;
            let st = v
                .get("status")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_ascii_uppercase();
            if matches!(st.as_str(), "SUCCESS" | "FAILED" | "CANCELLED") {
                return Ok(v);
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(BashcrabError::Environment(format!(
                    "contree operation {op_id} timed out (last status={st})"
                )));
            }
            tokio::time::sleep(interval).await;
        }
    }

    fn merged_env(&self) -> HashMap<String, String> {
        let mut env = HashMap::new();
        for key in &self.config.forward_env {
            if let Ok(v) = std::env::var(key) {
                env.insert(key.clone(), v);
            }
        }
        for (k, v) in &self.config.env {
            env.insert(k.clone(), v.clone());
        }
        env
    }

    fn shell_command(&self, command: &str) -> String {
        let shell_cmd = self.config.interpreter.join(" ");
        format!("{shell_cmd} {}", shlex_quote(command))
    }

    async fn run_shell(&self, shell: &str, cwd: &str, timeout: Option<u64>) -> CommandOutput {
        let tip = self.tip_image.lock().await.clone();
        if tip.is_empty() {
            return CommandOutput {
                output: String::new(),
                returncode: -1,
                exception_info: "ContreeEnvironment has no tip image (start failed?)".into(),
                extra: HashMap::from([(
                    "exception_type".into(),
                    Value::String("ContreeError".into()),
                )]),
            };
        }
        let timeout_secs = timeout.unwrap_or(self.config.timeout);
        let env = self.merged_env();
        let mut body = json!({
            "image": tip,
            "command": shell,
            "shell": true,
            "cwd": cwd,
            "timeout": timeout_secs as i64,
            "disposable": false,
        });
        if !env.is_empty() {
            body.as_object_mut()
                .unwrap()
                .insert("env".into(), json!(env));
        }

        debug!(%shell, %cwd, timeout_secs, tip = %tip, "contree spawn instance");
        let resp = match self
            .client
            .post(self.api("/instances"))
            .headers(self.auth_headers())
            .json(&body)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                return CommandOutput {
                    output: String::new(),
                    returncode: -1,
                    exception_info: format!("An error occurred while executing the command: {e}"),
                    extra: HashMap::from([(
                        "exception_type".into(),
                        Value::String("ContreeSpawnError".into()),
                    )]),
                };
            }
        };
        let status = resp.status();
        let text = match resp.text().await {
            Ok(t) => t,
            Err(e) => {
                return CommandOutput {
                    output: String::new(),
                    returncode: -1,
                    exception_info: format!("An error occurred while executing the command: {e}"),
                    extra: HashMap::from([(
                        "exception_type".into(),
                        Value::String("ContreeSpawnError".into()),
                    )]),
                };
            }
        };
        if !status.is_success() {
            return CommandOutput {
                output: text.clone(),
                returncode: -1,
                exception_info: format!("contree spawn HTTP {status}: {text}"),
                extra: HashMap::from([(
                    "exception_type".into(),
                    Value::String("ContreeSpawnError".into()),
                )]),
            };
        }
        let spawn: Value = match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(e) => {
                return CommandOutput {
                    output: text.clone(),
                    returncode: -1,
                    exception_info: format!("contree spawn JSON: {e}: {text}"),
                    extra: HashMap::from([(
                        "exception_type".into(),
                        Value::String("ContreeSpawnError".into()),
                    )]),
                };
            }
        };
        let Some(op_id) = spawn
            .get("uuid")
            .and_then(|x| x.as_str())
            .map(str::to_string)
        else {
            return CommandOutput {
                output: text,
                returncode: -1,
                exception_info: "contree spawn missing uuid".into(),
                extra: HashMap::from([(
                    "exception_type".into(),
                    Value::String("ContreeSpawnError".into()),
                )]),
            };
        };

        // Prefer inline result when the API returns it with the spawn response.
        if let Some(result) = spawn.get("result").filter(|r| r.get("state").is_some()) {
            let out = command_output_from_instance_result(result);
            if let Some(uuid) = spawn
                .get("result_image_uuid")
                .and_then(|x| x.as_str())
                .filter(|s| !s.is_empty())
            {
                *self.tip_image.lock().await = uuid.to_string();
            }
            return out;
        }

        let op = match self
            .wait_operation(&op_id, timeout_secs.saturating_add(30).max(60))
            .await
        {
            Ok(v) => v,
            Err(e) => {
                return CommandOutput {
                    output: String::new(),
                    returncode: -1,
                    exception_info: format!("An error occurred while executing the command: {e}"),
                    extra: HashMap::from([(
                        "exception_type".into(),
                        Value::String("ContreeOperationError".into()),
                    )]),
                };
            }
        };

        if !status_is_success(&op) {
            let err = op
                .get("error")
                .and_then(|e| e.as_str())
                .unwrap_or("operation failed");
            return CommandOutput {
                output: String::new(),
                returncode: -1,
                exception_info: format!("An error occurred while executing the command: {err}"),
                extra: HashMap::from([
                    (
                        "exception_type".into(),
                        Value::String("ContreeOperationError".into()),
                    ),
                    ("exception".into(), Value::String(err.to_string())),
                    ("operation".into(), op.clone()),
                ]),
            };
        }

        if let Some(uuid) = op
            .get("result_image_uuid")
            .and_then(|x| x.as_str())
            .filter(|s| !s.is_empty())
        {
            *self.tip_image.lock().await = uuid.to_string();
        }

        let result = op
            .pointer("/metadata/result")
            .cloned()
            .or_else(|| op.get("result").cloned())
            .unwrap_or(Value::Null);
        command_output_from_instance_result(&result)
    }
}

#[async_trait]
impl Environment for ContreeEnvironment {
    async fn execute(
        &self,
        action: &Action,
        cwd: Option<&str>,
        timeout: Option<u64>,
    ) -> std::result::Result<CommandOutput, AgentFlowError> {
        let cwd = cwd
            .filter(|s| !s.is_empty())
            .unwrap_or(self.config.cwd.as_str());
        let shell = self.shell_command(&action.command);
        let output = self.run_shell(&shell, cwd, timeout).await;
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
        map
    }

    fn serialize_info(&self) -> Value {
        // Redact token from serialized trajectory config.
        let mut cfg = serde_json::to_value(&self.config).unwrap_or(json!({}));
        if let Some(obj) = cfg
            .get_mut("contree_config")
            .and_then(|c| c.as_object_mut())
        {
            if obj.contains_key("token") {
                obj.insert("token".into(), Value::String("***".into()));
            }
        }
        json!({
            "environment": cfg,
            "environment_type": "minisweagent.environments.extra.contree.ContreeEnvironment",
        })
    }

    async fn cleanup(&self) -> Result<()> {
        // Contree sessions are tip-image based; no long-lived VM to tear down
        // beyond cancelling in-flight ops (not tracked here).
        Ok(())
    }
}

/// Build [`ContreeEnvironmentConfig`] from YAML [`crate::config::EnvironmentSection`].
pub fn config_from_section(
    section: &crate::config::EnvironmentSection,
) -> Result<ContreeEnvironmentConfig> {
    let defaults = ContreeEnvironmentConfig::default();
    let contree_config = section
        .extra
        .get("contree_config")
        .cloned()
        .map(serde_json::from_value::<ContreeConfig>)
        .transpose()
        .map_err(|e| BashcrabError::Config(format!("contree_config: {e}")))?
        .unwrap_or_default();

    let image = section
        .image
        .clone()
        .or_else(|| {
            section
                .extra
                .get("image")
                .and_then(|v| v.as_str().map(str::to_string))
        })
        .ok_or_else(|| BashcrabError::Config("contree environment requires image".into()))?;

    Ok(ContreeEnvironmentConfig {
        contree_config,
        image,
        image_tag: section
            .extra
            .get("image_tag")
            .and_then(|v| v.as_str().map(str::to_string)),
        cwd: section.cwd.clone().unwrap_or(defaults.cwd),
        cwd_auto_create: section
            .extra
            .get("cwd_auto_create")
            .and_then(|v| v.as_bool())
            .unwrap_or(true),
        env: section.env.clone(),
        forward_env: section.forward_env.clone(),
        interpreter: section.interpreter.clone().unwrap_or(defaults.interpreter),
        timeout: section.timeout.unwrap_or(defaults.timeout),
        // D369: registry import credentials from config or env (DOCKER_* / CONTREE_IMPORT_*).
        import_username: section
            .extra
            .get("import_username")
            .and_then(|v| v.as_str().map(str::to_string))
            .or_else(|| std::env::var("CONTREE_IMPORT_USERNAME").ok())
            .or_else(|| std::env::var("DOCKER_USERNAME").ok())
            .or_else(|| std::env::var("MSWEA_CONTREE_IMPORT_USERNAME").ok()),
        import_password: section
            .extra
            .get("import_password")
            .and_then(|v| v.as_str().map(str::to_string))
            .or_else(|| std::env::var("CONTREE_IMPORT_PASSWORD").ok())
            .or_else(|| std::env::var("DOCKER_PASSWORD").ok())
            .or_else(|| std::env::var("MSWEA_CONTREE_IMPORT_PASSWORD").ok()),
        poll_interval_secs: section
            .extra
            .get("poll_interval_secs")
            .and_then(|v| v.as_f64())
            .unwrap_or(defaults.poll_interval_secs),
    })
}

/// Resolve Contree API base URL the way mini ContreeConfig does:
/// config value may itself be an env-var *name* (e.g. `"CONTREE_BASE_URL"`).
fn resolve_base_url(cfg: &ContreeConfig) -> String {
    let raw = cfg
        .base_url
        .clone()
        .filter(|s| !s.is_empty())
        .or_else(|| cfg.url.clone().filter(|s| !s.is_empty()))
        .or_else(|| std::env::var("CONTREE_BASE_URL").ok())
        .or_else(|| std::env::var("CONTREE_URL").ok())
        .or_else(|| std::env::var("MSWEA_CONTREE_URL").ok())
        .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
    let resolved = if looks_like_env_name(&raw) {
        std::env::var(&raw).unwrap_or(raw)
    } else {
        raw
    };
    resolved.trim_end_matches('/').to_string()
}

fn resolve_token(cfg: &ContreeConfig) -> Result<String> {
    let raw = cfg
        .token
        .clone()
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("CONTREE_TOKEN").ok())
        .or_else(|| std::env::var("NEBIUS_API_KEY").ok())
        .or_else(|| std::env::var("MSWEA_CONTREE_TOKEN").ok());
    let Some(raw) = raw else {
        return Err(BashcrabError::Environment(
            "Contree token missing: set contree_config.token or $CONTREE_TOKEN / $NEBIUS_API_KEY"
                .into(),
        ));
    };
    // Mini ContreeConfig: if the field value is an env-var name, load from env.
    if looks_like_env_name(&raw) {
        if let Ok(v) = std::env::var(&raw) {
            if !v.is_empty() {
                return Ok(v);
            }
        }
    }
    if raw.is_empty() || looks_like_env_name(&raw) {
        return Err(BashcrabError::Environment(
            "Contree token missing: set contree_config.token or $CONTREE_TOKEN / $NEBIUS_API_KEY"
                .into(),
        ));
    }
    Ok(raw)
}

fn looks_like_env_name(s: &str) -> bool {
    !s.is_empty()
        && !s.contains("://")
        && s.chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

fn looks_like_uuid(s: &str) -> bool {
    let parts: Vec<_> = s.split('-').collect();
    parts.len() == 5
        && parts[0].len() == 8
        && parts[1].len() == 4
        && parts[2].len() == 4
        && parts[3].len() == 4
        && parts[4].len() == 12
        && s.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

fn status_is_success(op: &Value) -> bool {
    op.get("status")
        .and_then(|s| s.as_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("SUCCESS"))
}

fn shlex_quote(s: &str) -> String {
    if s.is_empty() {
        return "''".into();
    }
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "@%+=:,./-_".contains(c))
    {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

fn decode_stream(stream: &Value) -> String {
    let Some(obj) = stream.as_object() else {
        return stream.as_str().unwrap_or("").to_string();
    };
    let value = obj.get("value").and_then(|v| v.as_str()).unwrap_or("");
    let encoding = obj
        .get("encoding")
        .and_then(|v| v.as_str())
        .unwrap_or("ascii");
    if encoding.eq_ignore_ascii_case("base64") {
        match decode_base64(value) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(e) => {
                warn!("contree stdout/stderr base64 decode failed: {e}");
                value.to_string()
            }
        }
    } else {
        value.to_string()
    }
}

fn decode_base64(input: &str) -> std::result::Result<Vec<u8>, String> {
    // Minimal base64 decoder (std alphabet, ignore whitespace). Avoids extra dep.
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut buf = Vec::new();
    let mut bits: u32 = 0;
    let mut nbits: u32 = 0;
    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            break;
        }
        let val = TABLE
            .iter()
            .position(|&c| c == b)
            .ok_or_else(|| format!("invalid base64 byte {b}"))? as u32;
        bits = (bits << 6) | val;
        nbits += 6;
        if nbits >= 8 {
            nbits -= 8;
            buf.push((bits >> nbits) as u8);
            bits &= (1 << nbits) - 1;
        }
    }
    Ok(buf)
}

fn command_output_from_instance_result(result: &Value) -> CommandOutput {
    let stdout = result.get("stdout").map(decode_stream).unwrap_or_default();
    let stderr = result.get("stderr").map(decode_stream).unwrap_or_default();
    let exit_code = result
        .pointer("/state/exit_code")
        .and_then(|v| v.as_i64())
        .unwrap_or(0) as i32;
    let mut output = stdout;
    if !stderr.is_empty() {
        if !output.is_empty() && !output.ends_with('\n') {
            output.push('\n');
        }
        output.push_str(&stderr);
    }
    CommandOutput {
        output,
        returncode: exit_code,
        exception_info: String::new(),
        extra: HashMap::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::EnvironmentSection;
    use serde_json::Map;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const IMAGE_UUID: &str = "12345678-9abc-baba-deda-0123456789ab";
    const IMPORT_OP: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    const RUN_OP: &str = "87654321-9abc-baba-deda-0123456789ab";

    fn import_success() -> Value {
        json!({
            "uuid": IMPORT_OP,
            "kind": "image_import",
            "status": "SUCCESS",
            "error": null,
            "result_image_uuid": IMAGE_UUID,
            "result": { "image": IMAGE_UUID, "tag": null },
        })
    }

    fn run_success(stdout_b64: &str, exit_code: i32) -> Value {
        json!({
            "uuid": RUN_OP,
            "kind": "instance",
            "status": "SUCCESS",
            "error": null,
            "result_image_uuid": IMAGE_UUID,
            "metadata": {
                "command": "echo hi",
                "image": IMAGE_UUID,
                "shell": true,
                "result": {
                    "resources": { "elapsed_time": 0.1 },
                    "state": { "exit_code": exit_code, "pid": 1 },
                    "stdout": { "value": stdout_b64, "encoding": "base64", "truncated": false },
                    "stderr": { "value": "", "encoding": "ascii" },
                }
            },
            "result": { "image": IMAGE_UUID, "tag": null },
        })
    }

    async fn mock_contree_server() -> MockServer {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/v1/images/import"))
            .and(header("Authorization", "Bearer test-token"))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "uuid": IMPORT_OP })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path(format!("/v1/operations/{IMPORT_OP}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(import_success()))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/v1/instances"))
            .and(header("Authorization", "Bearer test-token"))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "uuid": RUN_OP })))
            .mount(&server)
            .await;

        // "hi\n" base64 = aGkK
        Mock::given(method("GET"))
            .and(path(format!("/v1/operations/{RUN_OP}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(run_success("aGkK", 0)))
            .mount(&server)
            .await;

        server
    }

    fn test_config(base: &str) -> ContreeEnvironmentConfig {
        ContreeEnvironmentConfig {
            contree_config: ContreeConfig {
                url: Some(base.to_string()),
                token: Some("test-token".into()),
                project: Some("proj".into()),
                ..Default::default()
            },
            image: "docker.io/library/busybox:latest".into(),
            image_tag: Some("busybox:latest".into()),
            cwd: "/workspace".into(),
            cwd_auto_create: true,
            poll_interval_secs: 0.05,
            timeout: 30,
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn contree_executes_via_mock_http() {
        let server = mock_contree_server().await;
        let env = ContreeEnvironment::new(test_config(&server.uri()))
            .await
            .expect("start contree");
        let out = env
            .execute(
                &Action {
                    command: "echo hi".into(),
                    tool_call_id: None,
                    timeout: None,
                },
                None,
                None,
            )
            .await
            .expect("execute");
        assert_eq!(out.returncode, 0);
        assert!(out.output.contains("hi"), "got {:?}", out.output);
        let info = env.serialize_info();
        assert_eq!(
            info["environment_type"],
            "minisweagent.environments.extra.contree.ContreeEnvironment"
        );
        assert_eq!(info["environment"]["contree_config"]["token"], "***");
    }

    #[tokio::test]
    async fn contree_submission_sentinel() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/images/import"))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "uuid": IMPORT_OP })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!("/v1/operations/{IMPORT_OP}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(import_success()))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/instances"))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "uuid": RUN_OP })))
            .mount(&server)
            .await;
        // COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\npatch\n  as ascii stream
        let body = run_success("", 0);
        // override stdout with ascii
        let mut body = body;
        body["metadata"]["result"]["stdout"] = json!({
            "value": "COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT\npatch\n",
            "encoding": "ascii",
            "truncated": false
        });
        Mock::given(method("GET"))
            .and(path(format!("/v1/operations/{RUN_OP}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;

        let env = ContreeEnvironment::new(test_config(&server.uri()))
            .await
            .unwrap();
        let err = env
            .execute(
                &Action {
                    command: "submit".into(),
                    tool_call_id: None,
                    timeout: None,
                },
                Some("/"),
                Some(10),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AgentFlowError::Submitted { .. }));
    }

    #[test]
    fn config_from_section_reads_mini_fields() {
        let mut extra = Map::new();
        extra.insert(
            "contree_config".into(),
            json!({ "url": "http://localhost:9", "token": "t", "project": "p" }),
        );
        extra.insert("image_tag".into(), json!("busybox:latest"));
        extra.insert("cwd_auto_create".into(), json!(false));
        extra.insert("import_username".into(), json!("u"));
        extra.insert("import_password".into(), json!("pw"));
        let section = EnvironmentSection {
            environment_class: Some("contree".into()),
            image: Some("busybox".into()),
            cwd: Some("/w".into()),
            timeout: Some(42),
            interpreter: Some(vec!["bash".into(), "-lc".into()]),
            forward_env: vec!["HOME".into()],
            env: HashMap::from([("A".into(), "1".into())]),
            extra: extra.into_iter().collect(),
            ..Default::default()
        };
        let cfg = config_from_section(&section).unwrap();
        assert_eq!(cfg.image, "busybox");
        assert_eq!(cfg.image_tag.as_deref(), Some("busybox:latest"));
        assert!(!cfg.cwd_auto_create);
        assert_eq!(cfg.timeout, 42);
        assert_eq!(cfg.contree_config.token.as_deref(), Some("t"));
        assert_eq!(cfg.import_username.as_deref(), Some("u"));
        assert_eq!(cfg.interpreter, vec!["bash", "-lc"]);
    }

    #[test]
    fn import_credentials_fall_back_to_docker_env() {
        // D369
        std::env::set_var("DOCKER_USERNAME", "reg-user");
        std::env::set_var("DOCKER_PASSWORD", "reg-pass");
        let mut extra = Map::new();
        extra.insert(
            "contree_config".into(),
            json!({ "url": "http://localhost:9", "token": "t", "project": "p" }),
        );
        let section = EnvironmentSection {
            environment_class: Some("contree".into()),
            image: Some("busybox".into()),
            extra: extra.into_iter().collect(),
            ..Default::default()
        };
        let cfg = config_from_section(&section).unwrap();
        assert_eq!(cfg.import_username.as_deref(), Some("reg-user"));
        assert_eq!(cfg.import_password.as_deref(), Some("reg-pass"));
        std::env::remove_var("DOCKER_USERNAME");
        std::env::remove_var("DOCKER_PASSWORD");
    }

    #[test]
    fn shlex_and_base64_helpers() {
        assert_eq!(shlex_quote("ok"), "ok");
        assert_eq!(shlex_quote("a b"), "'a b'");
        assert_eq!(
            String::from_utf8(decode_base64("aGkK").unwrap()).unwrap(),
            "hi\n"
        );
        assert!(looks_like_uuid(IMAGE_UUID));
        assert!(!looks_like_uuid("busybox:latest"));
    }

    #[test]
    fn missing_token_errors() {
        let err = resolve_token(&ContreeConfig::default()).unwrap_err();
        assert!(err.to_string().contains("token"), "{err}");
    }

    #[test]
    fn contree_config_accepts_mini_base_url_key() {
        let cfg: ContreeConfig = serde_json::from_value(json!({
            "base_url": "http://127.0.0.1:9",
            "token": "tok",
            "project": "p"
        }))
        .unwrap();
        assert_eq!(cfg.base_url.as_deref(), Some("http://127.0.0.1:9"));
        assert_eq!(resolve_base_url(&cfg), "http://127.0.0.1:9");
        assert_eq!(resolve_token(&cfg).unwrap(), "tok");
    }
}
