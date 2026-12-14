//! SWE-ReX Modal deployment (mini `SwerexModalEnvironment`).
//!
//! Mini wraps swe-rex `ModalDeployment`. Config defaults and `stop()` (10s
//! timeout) match mini. Start paths:
//! - `base_url` set → talk to that runtime (tests / BYO)
//! - otherwise spawn a Python `ModalDeployment` bridge that writes the tunnel
//!   URL to a temp file for the Rust HTTP client

use crate::env::remote::{RemoteEnvironment, RemoteEnvironmentConfig};
use crate::env::Environment;
use crate::error::{AgentFlowError, BashcrabError, Result};
use crate::model::CommandOutput;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::process::{Child, Command};
use tokio::sync::Mutex;
use tracing::{info, warn};
use uuid::Uuid;

/// Config matching mini `SwerexModalEnvironmentConfig`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwerexModalEnvironmentConfig {
    pub image: String,
    #[serde(default = "default_cwd")]
    pub cwd: String,
    #[serde(default = "default_timeout")]
    pub timeout: u64,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default = "default_startup_timeout")]
    pub startup_timeout: f64,
    #[serde(default = "default_runtime_timeout")]
    pub runtime_timeout: f64,
    #[serde(default = "default_deployment_timeout")]
    pub deployment_timeout: f64,
    #[serde(default = "default_true")]
    pub install_pipx: bool,
    #[serde(default)]
    pub modal_sandbox_kwargs: HashMap<String, Value>,
    /// Optional pre-started runtime URL (tests / bring-your-own).
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub auth_token: Option<String>,
}

fn default_cwd() -> String {
    "/".into()
}
fn default_timeout() -> u64 {
    120
}
fn default_startup_timeout() -> f64 {
    60.0
}
fn default_runtime_timeout() -> f64 {
    3600.0
}
fn default_deployment_timeout() -> f64 {
    3600.0
}
fn default_true() -> bool {
    true
}

impl Default for SwerexModalEnvironmentConfig {
    fn default() -> Self {
        Self {
            image: "python:3.11-slim".into(),
            cwd: default_cwd(),
            timeout: default_timeout(),
            env: HashMap::new(),
            startup_timeout: default_startup_timeout(),
            runtime_timeout: default_runtime_timeout(),
            deployment_timeout: default_deployment_timeout(),
            install_pipx: true,
            modal_sandbox_kwargs: HashMap::new(),
            base_url: None,
            auth_token: None,
        }
    }
}

/// Mini `SwerexModalEnvironment`.
pub struct SwerexModalEnvironment {
    config: SwerexModalEnvironmentConfig,
    runtime: RemoteEnvironment,
    bridge: Arc<Mutex<Option<Child>>>,
    stopped: AtomicBool,
}

impl SwerexModalEnvironment {
    pub async fn new(config: SwerexModalEnvironmentConfig) -> Result<Self> {
        if let Some(base) = config.base_url.clone().filter(|s| !s.is_empty()) {
            let remote_cfg = RemoteEnvironmentConfig {
                base_url: Some(base),
                host: "http://127.0.0.1".into(),
                port: None,
                image: Some(config.image.clone()),
                cwd: config.cwd.clone(),
                env: config.env.clone(),
                timeout: config.timeout,
                startup_timeout: config.startup_timeout.ceil() as u64,
                auth_token: config.auth_token.clone(),
                create_session_on_start: true,
                session: "default".into(),
            };
            let runtime = RemoteEnvironment::new(remote_cfg).await?;
            return Ok(Self {
                config,
                runtime,
                bridge: Arc::new(Mutex::new(None)),
                stopped: AtomicBool::new(false),
            });
        }

        let endpoint_path = std::env::temp_dir().join(format!(
            "bashcrab-swerex-modal-{}.json",
            &Uuid::new_v4().to_string()[..8]
        ));
        let script = modal_bridge_script(&config, &endpoint_path);
        info!(image=%config.image, "Starting SWE-ReX ModalDeployment bridge");
        let mut child = Command::new("python3")
            .arg("-c")
            .arg(&script)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                BashcrabError::Environment(format!(
                    "failed to spawn ModalDeployment bridge (need python3 + swe-rex + modal): {e}"
                ))
            })?;

        let deadline =
            tokio::time::Instant::now() + Duration::from_secs_f64(config.startup_timeout.max(1.0));
        let (url, token) = loop {
            if tokio::time::Instant::now() > deadline {
                let _ = child.kill().await;
                return Err(BashcrabError::Environment(format!(
                    "ModalDeployment did not write endpoint within {}s (set environment.extra.base_url for BYO runtime, or configure Modal credentials)",
                    config.startup_timeout
                )));
            }
            if let Ok(text) = std::fs::read_to_string(&endpoint_path) {
                if let Ok(v) = serde_json::from_str::<Value>(&text) {
                    if let (Some(url), Some(token)) = (
                        v.get("url").and_then(|x| x.as_str()),
                        v.get("auth_token").and_then(|x| x.as_str()),
                    ) {
                        break (url.to_string(), token.to_string());
                    }
                }
            }
            // Fail fast if the bridge already exited.
            let mut status = None;
            {
                // try_wait is sync on std; use tokio try_wait
            }
            match child.try_wait() {
                Ok(Some(s)) => status = Some(s),
                Ok(None) => {}
                Err(_) => {}
            }
            if let Some(s) = status {
                return Err(BashcrabError::Environment(format!(
                    "ModalDeployment bridge exited early ({s}); install swe-rex/modal or set base_url"
                )));
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        };

        let remote_cfg = RemoteEnvironmentConfig {
            base_url: Some(url),
            host: "http://127.0.0.1".into(),
            port: None,
            image: Some(config.image.clone()),
            cwd: config.cwd.clone(),
            env: config.env.clone(),
            timeout: config.timeout,
            startup_timeout: config.startup_timeout.ceil() as u64,
            auth_token: Some(token),
            create_session_on_start: true,
            session: "default".into(),
        };
        let runtime = match RemoteEnvironment::new(remote_cfg).await {
            Ok(rt) => rt,
            Err(e) => {
                let _ = child.kill().await;
                return Err(BashcrabError::Environment(format!(
                    "ModalDeployment runtime did not become ready: {e}"
                )));
            }
        };

        Ok(Self {
            config,
            runtime,
            bridge: Arc::new(Mutex::new(Some(child))),
            stopped: AtomicBool::new(false),
        })
    }

    pub fn config(&self) -> &SwerexModalEnvironmentConfig {
        &self.config
    }

    /// Mini `stop()` — wait up to 10s for deployment shutdown.
    pub async fn stop(&self) {
        if self
            .stopped
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let stop_fut = async {
            let _ = self.runtime.cleanup().await;
            let mut g = self.bridge.lock().await;
            if let Some(mut child) = g.take() {
                let _ = child.kill().await;
                let _ = child.wait().await;
            }
        };
        if tokio::time::timeout(Duration::from_secs(10), stop_fut)
            .await
            .is_err()
        {
            warn!("SwerexModalEnvironment.stop timed out after 10s");
        }
    }
}

#[async_trait]
impl Environment for SwerexModalEnvironment {
    async fn execute(
        &self,
        action: &crate::model::Action,
        cwd: Option<&str>,
        timeout: Option<u64>,
    ) -> std::result::Result<CommandOutput, AgentFlowError> {
        self.runtime.execute(action, cwd, timeout).await
    }

    fn get_template_vars(&self) -> HashMap<String, Value> {
        let mut vars = HashMap::new();
        vars.insert("image".into(), json!(self.config.image));
        vars.insert("cwd".into(), json!(self.config.cwd));
        vars.insert("timeout".into(), json!(self.config.timeout));
        vars.insert("env".into(), json!(self.config.env));
        vars.insert("startup_timeout".into(), json!(self.config.startup_timeout));
        vars.insert("runtime_timeout".into(), json!(self.config.runtime_timeout));
        vars.insert(
            "deployment_timeout".into(),
            json!(self.config.deployment_timeout),
        );
        vars.insert("install_pipx".into(), json!(self.config.install_pipx));
        vars.insert(
            "modal_sandbox_kwargs".into(),
            json!(self.config.modal_sandbox_kwargs),
        );
        vars
    }

    fn serialize_info(&self) -> Value {
        json!({
            "config": {
                "environment": {
                    "image": self.config.image,
                    "cwd": self.config.cwd,
                    "timeout": self.config.timeout,
                    "env": self.config.env,
                    "startup_timeout": self.config.startup_timeout,
                    "runtime_timeout": self.config.runtime_timeout,
                    "deployment_timeout": self.config.deployment_timeout,
                    "install_pipx": self.config.install_pipx,
                    "modal_sandbox_kwargs": self.config.modal_sandbox_kwargs,
                },
                "environment_type":
                    "minisweagent.environments.extra.swerex_modal.SwerexModalEnvironment",
            }
        })
    }

    async fn cleanup(&self) -> Result<()> {
        self.stop().await;
        Ok(())
    }
}

fn modal_bridge_script(
    config: &SwerexModalEnvironmentConfig,
    endpoint_path: &std::path::Path,
) -> String {
    let path = endpoint_path.display().to_string();
    format!(
        r#"
import asyncio, json, sys
from pathlib import Path
try:
    from swerex.deployment.modal import ModalDeployment
except Exception as e:
    print("swerex ModalDeployment import failed:", e, file=sys.stderr)
    sys.exit(2)

async def main():
    dep = ModalDeployment(
        image={image:?},
        startup_timeout={startup_timeout},
        runtime_timeout={runtime_timeout},
        deployment_timeout={deployment_timeout},
        install_pipx={install_pipx},
    )
    await dep.start()
    rt = dep.runtime
    # RemoteRuntime stores host + auth_token on config
    host = getattr(getattr(rt, "_config", None), "host", None) or getattr(rt, "host", None)
    token = getattr(getattr(rt, "_config", None), "auth_token", None) or ""
    Path({path:?}).write_text(json.dumps({{"url": host, "auth_token": token}}))
    print("READY", flush=True)
    while True:
        await asyncio.sleep(3600)

asyncio.run(main())
"#,
        image = config.image,
        startup_timeout = config.startup_timeout,
        runtime_timeout = config.runtime_timeout,
        deployment_timeout = config.deployment_timeout,
        install_pipx = if config.install_pipx { "True" } else { "False" },
        path = path,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_defaults_match_mini() {
        let c = SwerexModalEnvironmentConfig {
            image: "python:3.11-slim".into(),
            ..Default::default()
        };
        assert_eq!(c.cwd, "/");
        assert_eq!(c.timeout, 30);
        assert_eq!(c.startup_timeout, 60.0);
        assert_eq!(c.runtime_timeout, 3600.0);
        assert_eq!(c.deployment_timeout, 3600.0);
        assert!(c.install_pipx);
    }

    #[tokio::test]
    async fn stop_timeout_is_ten_seconds_contract() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/is_alive"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
            .mount(&server)
            .await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/create_session"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(json!({})))
            .mount(&server)
            .await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/close"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(json!({})))
            .mount(&server)
            .await;

        let cfg = SwerexModalEnvironmentConfig {
            image: "python:3.11-slim".into(),
            base_url: Some(server.uri()),
            startup_timeout: 5.0,
            ..Default::default()
        };
        let env = SwerexModalEnvironment::new(cfg).await.unwrap();
        let started = std::time::Instant::now();
        env.stop().await;
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(
            env.serialize_info()["config"]["environment_type"],
            "minisweagent.environments.extra.swerex_modal.SwerexModalEnvironment"
        );
    }
}
