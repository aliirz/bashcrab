mod common;
use bashcrab::agent::PlainUi;
use bashcrab::env::{LocalEnvironment, LocalEnvironmentConfig};
use bashcrab::error::{BashcrabError, Result};
use bashcrab::model::{DeterministicModel, OpenRouterConfig, OpenRouterModel};
use bashcrab::{AgentConfig, ConfigProvider, Configured, DefaultAgent, Environment, Model};
use serde_json::{json, Value};
use std::sync::Arc;

struct ProjectConfig;
impl ConfigProvider<AgentConfig> for ProjectConfig {
    fn configure(&self, input: Value) -> Result<AgentConfig> {
        let mut config = common::agent_config(None);
        config.cost_limit = input["budget"].as_f64().unwrap_or(12.5);
        config.system_template = "Project {{project}}; budget {{cost_limit}}".into();
        Ok(config)
    }
    fn validate(&self, config: &AgentConfig) -> Result<()> {
        if config.cost_limit < 0.0 {
            return Err(BashcrabError::Config("budget must be nonnegative".into()));
        }
        Ok(())
    }
    fn serialize(&self, config: &AgentConfig) -> Value {
        let mut value = serde_json::to_value(config).unwrap();
        value["project"] = json!("example");
        value.as_object_mut().unwrap().remove("whitelist_actions");
        value
    }
}

#[tokio::test]
async fn runtime_provider_defaults_validation_template_fields_and_dump_override() {
    let provider: Arc<dyn ConfigProvider<AgentConfig>> = Arc::new(ProjectConfig);
    let make = |input| {
        DefaultAgent::with_config_provider(
            Arc::new(DeterministicModel::new(vec![
                json!({"role":"assistant","extra":{"actions":[{"command":"echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo done"}]}}),
            ])),
            Arc::new(LocalEnvironment::new(Default::default())),
            provider.clone(),
            input,
            Box::new(PlainUi::yolo()),
        )
    };
    assert!(make(json!({"budget":-1})).is_err());
    let mut agent = make(json!({})).unwrap();
    assert!(!agent.get_template_vars().contains_key("whitelist_actions"));
    agent.config.confirm_exit = false;
    agent.run("task").await.unwrap();
    assert_eq!(
        agent.messages[0].content_str(),
        "Project example; budget 12.5"
    );
    assert_eq!(
        agent.trajectory().info.config["agent"]["project"],
        "example"
    );
    assert!(agent.trajectory().info.config["agent"]
        .get("whitelist_actions")
        .is_none());
    agent.config.cost_limit = 20.0;
    assert_eq!(agent.trajectory().info.config["agent"]["cost_limit"], 20.0);
    assert_eq!(make(json!({"budget":7})).unwrap().config.cost_limit, 7.0);
}

struct EnvConfig;
impl ConfigProvider<LocalEnvironmentConfig> for EnvConfig {
    fn configure(&self, _: Value) -> Result<LocalEnvironmentConfig> {
        Ok(LocalEnvironmentConfig {
            env: [("PROJECT_VAR".into(), "custom".into())].into(),
            ..Default::default()
        })
    }
    fn serialize(&self, config: &LocalEnvironmentConfig) -> Value {
        let mut v = serde_json::to_value(config).unwrap();
        v["extra_field"] = json!("environment");
        v
    }
}
struct ModelConfig;
impl ConfigProvider<OpenRouterConfig> for ModelConfig {
    fn configure(&self, _: Value) -> Result<OpenRouterConfig> {
        Ok(OpenRouterConfig {
            model_name: "custom/model".into(),
            api_key: Some("synthetic".into()),
            ..Default::default()
        })
    }
    fn serialize(&self, _: &OpenRouterConfig) -> Value {
        json!({"model_name":"custom/model", "extra_field":"model"})
    }
}
#[tokio::test]
async fn same_provider_contract_extends_model_and_environment_without_core_changes() {
    let env = Configured::new(Arc::new(EnvConfig), json!({}), |cfg| {
        Ok(LocalEnvironment::new(cfg))
    })
    .unwrap();
    assert_eq!(
        env.execute_command("printf %s \"$PROJECT_VAR\"")
            .await
            .unwrap()
            .output,
        "custom"
    );
    let output_path = env.save_output("page through adapter").await.unwrap();
    assert_eq!(
        std::fs::read_to_string(&output_path).unwrap(),
        "page through adapter"
    );
    env.cleanup().await.unwrap();
    assert!(!std::path::Path::new(&output_path)
        .parent()
        .unwrap()
        .exists());
    assert_eq!(env.get_template_vars()["extra_field"], "environment");
    assert_eq!(
        env.serialize_info()["environment"]["extra_field"],
        "environment"
    );
    let model = Configured::new(Arc::new(ModelConfig), json!({}), OpenRouterModel::new).unwrap();
    assert_eq!(model.get_template_vars()["extra_field"], "model");
    assert_eq!(
        model.serialize_info()["model"]["model_name"],
        "custom/model"
    );
    assert!(!model.serialize_info().to_string().contains("synthetic"));
}

#[test]
fn python_diagnostic_quoting() {
    assert_eq!(bashcrab::utils::python_repr("x"), "'x'");
    assert_eq!(bashcrab::utils::python_repr("it's"), "\"it's\"");
    assert_eq!(bashcrab::utils::python_repr("a\nb"), "'a\\nb'");
}
