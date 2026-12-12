//! Roulette / Interleaving meta-models (mini `extra/roulette.py`, G33).

use crate::error::{AgentFlowError, Result};
use crate::model::{Action, CommandOutput, Message, Model};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// Randomly selects one of the configured models on each query.
pub struct RouletteModel {
    models: Vec<Arc<dyn Model>>,
    n_calls: AtomicUsize,
    model_name: String,
}

impl RouletteModel {
    pub fn new(models: Vec<Arc<dyn Model>>) -> Self {
        assert!(
            !models.is_empty(),
            "RouletteModel requires at least one model"
        );
        Self {
            models,
            n_calls: AtomicUsize::new(0),
            model_name: "roulette".into(),
        }
    }

    fn select(&self) -> &Arc<dyn Model> {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let n = self.n_calls.load(Ordering::Relaxed);
        let mut h = DefaultHasher::new();
        n.hash(&mut h);
        let idx = (h.finish() as usize) % self.models.len();
        &self.models[idx]
    }
}

#[async_trait]
impl Model for RouletteModel {
    async fn query(&self, messages: &[Message]) -> std::result::Result<Message, AgentFlowError> {
        let model = self.select().clone();
        self.n_calls.fetch_add(1, Ordering::Relaxed);
        let mut response = model.query(messages).await?;
        response
            .rest
            .insert("model_name".into(), json!(/* best-effort */ "child"));
        // Stamp selected model name when available via template vars.
        if let Some(name) = model.get_template_vars().get("model_name") {
            response.rest.insert("model_name".into(), name.clone());
        }
        Ok(response)
    }

    fn format_observation_messages(
        &self,
        actions: &[Action],
        outputs: &[CommandOutput],
        template_vars: &HashMap<String, Value>,
    ) -> Result<Vec<Message>> {
        self.models[0].format_observation_messages(actions, outputs, template_vars)
    }

    fn format_message(&self, role: &str, content: &str) -> Message {
        self.models[0].format_message(role, content)
    }

    fn get_template_vars(&self) -> HashMap<String, Value> {
        let mut map = HashMap::new();
        map.insert("model_name".into(), json!(self.model_name));
        map
    }

    fn serialize_info(&self) -> Value {
        json!({
            "model": {"model_name": self.model_name, "n_models": self.models.len()},
            "model_type": "minisweagent.models.extra.roulette.RouletteModel",
        })
    }

    fn cost(&self) -> f64 {
        self.models.iter().map(|m| m.cost()).sum()
    }
}

/// Alternates between models in order (or a provided index sequence).
pub struct InterleavingModel {
    models: Vec<Arc<dyn Model>>,
    sequence: Option<Vec<usize>>,
    n_calls: AtomicUsize,
    model_name: String,
}

impl InterleavingModel {
    pub fn new(models: Vec<Arc<dyn Model>>, sequence: Option<Vec<usize>>) -> Self {
        assert!(
            !models.is_empty(),
            "InterleavingModel requires at least one model"
        );
        Self {
            models,
            sequence,
            n_calls: AtomicUsize::new(0),
            model_name: "interleaving".into(),
        }
    }

    fn select(&self) -> &Arc<dyn Model> {
        let n = self.n_calls.load(Ordering::Relaxed);
        let idx = if let Some(seq) = &self.sequence {
            seq[n % seq.len()]
        } else {
            n % self.models.len()
        };
        &self.models[idx % self.models.len()]
    }
}

#[async_trait]
impl Model for InterleavingModel {
    async fn query(&self, messages: &[Message]) -> std::result::Result<Message, AgentFlowError> {
        let model = self.select().clone();
        self.n_calls.fetch_add(1, Ordering::Relaxed);
        let mut response = model.query(messages).await?;
        if let Some(name) = model.get_template_vars().get("model_name") {
            response.rest.insert("model_name".into(), name.clone());
        }
        Ok(response)
    }

    fn format_observation_messages(
        &self,
        actions: &[Action],
        outputs: &[CommandOutput],
        template_vars: &HashMap<String, Value>,
    ) -> Result<Vec<Message>> {
        self.models[0].format_observation_messages(actions, outputs, template_vars)
    }

    fn format_message(&self, role: &str, content: &str) -> Message {
        self.models[0].format_message(role, content)
    }

    fn get_template_vars(&self) -> HashMap<String, Value> {
        let mut map = HashMap::new();
        map.insert("model_name".into(), json!(self.model_name));
        map
    }

    fn serialize_info(&self) -> Value {
        json!({
            "model": {
                "model_name": self.model_name,
                "n_models": self.models.len(),
                "sequence": self.sequence,
            },
            "model_type": "minisweagent.models.extra.roulette.InterleavingModel",
        })
    }

    fn cost(&self) -> f64 {
        self.models.iter().map(|m| m.cost()).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::test_models::DeterministicModel;

    #[tokio::test]
    async fn interleaving_round_robin() {
        let a = Arc::new(DeterministicModel::new(vec![
            json!({"role":"assistant","content":"a","extra":{"actions":[{"command":"echo a"}]}}),
            json!({"role":"assistant","content":"a2","extra":{"actions":[{"command":"echo a2"}]}}),
        ])) as Arc<dyn Model>;
        let b = Arc::new(DeterministicModel::new(vec![json!({
            "role":"assistant","content":"b","extra":{"actions":[{"command":"echo b"}]}
        })])) as Arc<dyn Model>;
        let model = InterleavingModel::new(vec![a, b], None);
        let m0 = model.query(&[]).await.unwrap();
        let m1 = model.query(&[]).await.unwrap();
        assert_eq!(m0.extra.actions.as_ref().unwrap()[0].command, "echo a");
        assert_eq!(m1.extra.actions.as_ref().unwrap()[0].command, "echo b");
    }
}
