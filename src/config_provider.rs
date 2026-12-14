#![doc = include_str!("../docs/CONFIG_PROVIDERS.md")]
//! Runtime configuration extension points, corresponding to mini's `config_class`.
//!
//! Providers construct typed runtime settings (including custom defaults and
//! validation), and control the fields exposed to templates and trajectories.
use crate::env::Environment;
use crate::error::{AgentFlowError, Result};
use crate::model::{Action, CommandOutput, Message, Model};
use async_trait::async_trait;
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::sync::Arc;

pub trait ConfigProvider<C: Serialize>: Send + Sync {
    /// Parse runtime inputs, apply custom defaults, and construct the base config.
    fn configure(&self, input: Value) -> Result<C>;
    /// Reject invalid combinations before constructing an agent/model/environment.
    fn validate(&self, _config: &C) -> Result<()> {
        Ok(())
    }
    /// Equivalent to a subclass's model_dump override, including added fields.
    fn serialize(&self, config: &C) -> Value {
        serde_json::to_value(config).expect("config must serialize")
    }
    fn template_vars(&self, config: &C) -> Map<String, Value> {
        self.serialize(config)
            .as_object()
            .cloned()
            .unwrap_or_default()
    }
}

/// Adapt any existing model or environment without changing its implementation.
/// The same validated config is passed to its constructor and retained here.
pub struct Configured<T, C: Serialize> {
    inner: T,
    config: C,
    provider: Arc<dyn ConfigProvider<C>>,
}

impl<T, C: Clone + Serialize> Configured<T, C> {
    pub fn new(
        provider: Arc<dyn ConfigProvider<C>>,
        input: Value,
        build: impl FnOnce(C) -> Result<T>,
    ) -> Result<Self> {
        let config = provider.configure(input)?;
        provider.validate(&config)?;
        let inner = build(config.clone())?;
        Ok(Self {
            inner,
            config,
            provider,
        })
    }
}

impl<T, C: Serialize> Configured<T, C> {
    fn vars(&self, mut vars: HashMap<String, Value>) -> HashMap<String, Value> {
        if let Ok(Value::Object(base)) = serde_json::to_value(&self.config) {
            for key in base.keys() {
                vars.remove(key);
            }
        }
        vars.extend(self.provider.template_vars(&self.config));
        vars
    }
    fn info(&self, mut info: Value, key: &str) -> Value {
        info[key] = self.provider.serialize(&self.config);
        info
    }
}

#[async_trait]
impl<T: Model, C: Serialize + Send + Sync> Model for Configured<T, C> {
    async fn query(&self, messages: &[Message]) -> std::result::Result<Message, AgentFlowError> {
        self.inner.query(messages).await
    }
    fn format_observation_messages(
        &self,
        actions: &[Action],
        outputs: &[CommandOutput],
        vars: &HashMap<String, Value>,
    ) -> Result<Vec<Message>> {
        self.inner
            .format_observation_messages(actions, outputs, vars)
    }
    fn format_message(&self, role: &str, content: &str) -> Message {
        self.inner.format_message(role, content)
    }
    fn get_template_vars(&self) -> HashMap<String, Value> {
        self.vars(self.inner.get_template_vars())
    }
    fn serialize_info(&self) -> Value {
        self.info(self.inner.serialize_info(), "model")
    }
    fn cost(&self) -> f64 {
        self.inner.cost()
    }
}

#[async_trait]
impl<T: Environment, C: Serialize + Send + Sync> Environment for Configured<T, C> {
    async fn execute(
        &self,
        action: &Action,
        cwd: Option<&str>,
        timeout: Option<u64>,
    ) -> std::result::Result<CommandOutput, AgentFlowError> {
        self.inner.execute(action, cwd, timeout).await
    }
    async fn save_output(&self, output: &str) -> Result<String> {
        self.inner.save_output(output).await
    }
    fn cwd(&self) -> Option<std::path::PathBuf> {
        self.inner.cwd()
    }
    fn get_template_vars(&self) -> HashMap<String, Value> {
        self.vars(self.inner.get_template_vars())
    }
    fn serialize_info(&self) -> Value {
        self.info(self.inner.serialize_info(), "environment")
    }
    async fn cleanup(&self) -> Result<()> {
        self.inner.cleanup().await
    }
}
