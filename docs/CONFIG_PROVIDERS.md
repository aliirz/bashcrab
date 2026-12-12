# Runtime config providers

Mini's `config_class` accepts a Python class that constructs configuration,
validates it, adds fields, and overrides `model_dump`. Rust callers can select an
`Arc<dyn ConfigProvider<C>>` at runtime for the same operations. This executes
Rust implementations; it does not load Python classes.

```no_run
use std::sync::Arc;
use bashcrab::{AgentConfig, ConfigProvider, DefaultAgent};
use bashcrab::config::AppConfig;
use bashcrab::error::{BashcrabError, Result};
use serde_json::{json, Value};

struct ProjectConfig { project: String }
impl ConfigProvider<AgentConfig> for ProjectConfig {
    fn configure(&self, input: Value) -> Result<AgentConfig> {
        let mut cfg = AgentConfig::from(&AppConfig::builtin_default().agent);
        cfg.cost_limit = input["budget"].as_f64().unwrap_or(10.0);
        cfg.system_template = "Work on {{ project }}".into();
        Ok(cfg)
    }
    fn validate(&self, cfg: &AgentConfig) -> Result<()> {
        if cfg.cost_limit < 0.0 {
            return Err(BashcrabError::Config("budget must be nonnegative".into()));
        }
        Ok(())
    }
    fn serialize(&self, cfg: &AgentConfig) -> Value {
        let mut value = serde_json::to_value(cfg).unwrap();
        value["project"] = json!(self.project);
        value
    }
}
# fn build(model: Arc<dyn bashcrab::model::Model>, environment: Arc<dyn bashcrab::env::Environment>, ui: Box<dyn bashcrab::agent::UiSink>) -> Result<()> {
let provider = Arc::new(ProjectConfig { project: "demo".into() });
let agent = DefaultAgent::with_config_provider(
    model, environment, provider, json!({"budget": 5.0}), ui)?;
# Ok(())
# }
```

`configure` and `validate` run before constructing the agent. `serialize` receives
its current config, including limits changed during a run. `template_vars`
defaults to the serialized fields and can be overridden separately. Environment
and model fields take precedence over agent fields, as in mini; explicit task
variables take precedence over all three.

For a model or environment, use `Configured::new(provider, input, constructor)`.
For example, a `ConfigProvider<LocalEnvironmentConfig>` can wrap
`|cfg| Ok(LocalEnvironment::new(cfg))`; a `ConfigProvider<OpenRouterConfig>` can
wrap `OpenRouterModel::new`. The adapter passes the validated typed config to the
constructor, delegates execution, and uses the provider for template/config dump
fields. The provider must omit credentials from custom serialization, just as a
custom Python `model_dump` must. See `tests/config_provider.rs` for executable
examples covering both adapters, rejected configs, extra fields, overridden
defaults, and serialization after an agent limit changes.
