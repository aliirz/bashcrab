//! YAML configuration loading (mini-swe-agent compatible layout).

use crate::error::{BashcrabError, Result};
use crate::model::{CostTracking, OpenRouterConfig};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Top-level app config: agent + model + environment (+ optional run).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AppConfig {
    #[serde(default)]
    pub agent: AgentSection,
    #[serde(default)]
    pub model: ModelSection,
    #[serde(default)]
    pub environment: EnvironmentSection,
    #[serde(default)]
    pub run: RunSection,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentSection {
    #[serde(default = "default_system_template")]
    pub system_template: String,
    #[serde(default = "default_instance_template")]
    pub instance_template: String,
    /// 0 = no limit (mini convention).
    #[serde(default)]
    pub step_limit: u32,
    #[serde(default = "default_cost_limit")]
    pub cost_limit: f64,
    #[serde(default)]
    pub wall_time_limit_seconds: u64,
    #[serde(default = "default_max_format_errors")]
    pub max_consecutive_format_errors: u32,
    #[serde(default)]
    pub output_path: Option<PathBuf>,
    #[serde(default = "default_mode")]
    pub mode: String,
    #[serde(default)]
    pub whitelist_actions: Vec<String>,
    #[serde(default = "default_true")]
    pub confirm_exit: bool,
    /// Agent class hint (mini `--agent-class`); currently informational / future registry.
    #[serde(default)]
    pub agent_class: Option<String>,
}

fn default_cost_limit() -> f64 {
    3.0
}
fn default_max_format_errors() -> u32 {
    3
}
fn default_mode() -> String {
    "confirm".into()
}
fn default_true() -> bool {
    true
}

impl Default for AgentSection {
    fn default() -> Self {
        Self {
            system_template: default_system_template(),
            instance_template: default_instance_template(),
            step_limit: 0,
            cost_limit: default_cost_limit(),
            wall_time_limit_seconds: 0,
            max_consecutive_format_errors: default_max_format_errors(),
            output_path: None,
            mode: default_mode(),
            whitelist_actions: Vec::new(),
            confirm_exit: true,
            agent_class: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ModelSection {
    #[serde(default)]
    pub model_name: Option<String>,
    #[serde(default)]
    pub model_class: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub model_kwargs: HashMap<String, Value>,
    #[serde(default)]
    pub action_regex: Option<String>,
    #[serde(default)]
    pub format_error_template: Option<String>,
    #[serde(default)]
    pub observation_template: Option<String>,
    #[serde(default)]
    pub cost_tracking: Option<String>,
    #[serde(default)]
    pub max_retries: Option<u32>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EnvironmentSection {
    #[serde(default)]
    pub environment_class: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub timeout: Option<u64>,
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub forward_env: Vec<String>,
    #[serde(default)]
    pub run_args: Option<Vec<String>>,
    #[serde(default)]
    pub executable: Option<String>,
    #[serde(flatten)]
    pub extra: HashMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RunSection {
    #[serde(default)]
    pub task: Option<String>,
}

impl AppConfig {
    /// Load from a YAML file.
    pub fn from_yaml_file(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)?;
        Self::from_yaml_str(&text)
    }

    pub fn from_yaml_str(text: &str) -> Result<Self> {
        serde_yaml::from_str(text).map_err(Into::into)
    }

    /// Builtin default config (textbased / bash-fence style, like mini_textbased.yaml).
    pub fn builtin_default() -> Self {
        Self::from_yaml_str(include_str!("../config/default.yaml"))
            .expect("builtin default.yaml must parse")
    }

    /// Deep-merge another config on top (CLI overrides, extra -c files).
    pub fn merge_with(&mut self, other: AppConfig) {
        // Prefer non-default / Some values from `other`.
        if !other.agent.system_template.is_empty()
            && other.agent.system_template != default_system_template()
        {
            self.agent.system_template = other.agent.system_template;
        }
        if !other.agent.instance_template.is_empty()
            && other.agent.instance_template != default_instance_template()
        {
            self.agent.instance_template = other.agent.instance_template;
        }
        // Always take numeric overrides when explicitly set via layered configs —
        // callers should pass only the fields they mean to override via from_overrides.
        if other.agent.step_limit != 0 {
            self.agent.step_limit = other.agent.step_limit;
        }
        if other.agent.cost_limit != default_cost_limit() {
            self.agent.cost_limit = other.agent.cost_limit;
        }
        if other.agent.wall_time_limit_seconds != 0 {
            self.agent.wall_time_limit_seconds = other.agent.wall_time_limit_seconds;
        }
        if other.agent.mode != default_mode() {
            self.agent.mode = other.agent.mode;
        }
        if let Some(p) = other.agent.output_path {
            self.agent.output_path = Some(p);
        }
        self.agent.confirm_exit = other.agent.confirm_exit;
        if !other.agent.whitelist_actions.is_empty() {
            self.agent.whitelist_actions = other.agent.whitelist_actions;
        }

        if let Some(c) = other.agent.agent_class {
            self.agent.agent_class = Some(c);
        }

        if let Some(m) = other.model.model_name {
            self.model.model_name = Some(m);
        }
        if let Some(c) = other.model.model_class {
            self.model.model_class = Some(c);
        }
        if let Some(u) = other.model.base_url {
            self.model.base_url = Some(u);
        }
        if let Some(k) = other.model.api_key {
            self.model.api_key = Some(k);
        }
        if !other.model.model_kwargs.is_empty() {
            self.model.model_kwargs.extend(other.model.model_kwargs);
        }
        if let Some(r) = other.model.action_regex {
            self.model.action_regex = Some(r);
        }
        if let Some(t) = other.model.format_error_template {
            self.model.format_error_template = Some(t);
        }
        if let Some(t) = other.model.observation_template {
            self.model.observation_template = Some(t);
        }
        if let Some(c) = other.model.cost_tracking {
            self.model.cost_tracking = Some(c);
        }
        if let Some(n) = other.model.max_retries {
            self.model.max_retries = Some(n);
        }
        if let Some(t) = other.model.timeout_secs {
            self.model.timeout_secs = Some(t);
        }

        if let Some(c) = other.environment.environment_class {
            self.environment.environment_class = Some(c);
        }
        if let Some(c) = other.environment.cwd {
            self.environment.cwd = Some(c);
        }
        if !other.environment.env.is_empty() {
            self.environment.env.extend(other.environment.env);
        }
        if let Some(t) = other.environment.timeout {
            self.environment.timeout = Some(t);
        }
        if let Some(i) = other.environment.image {
            self.environment.image = Some(i);
        }
        if let Some(t) = other.run.task {
            self.run.task = Some(t);
        }
    }

    pub fn to_openrouter_config(&self) -> OpenRouterConfig {
        let mut cfg = OpenRouterConfig::default();
        if let Some(name) = &self.model.model_name {
            cfg.model_name = name.clone();
        }
        if let Some(url) = &self.model.base_url {
            cfg.base_url = url.clone();
        }
        cfg.api_key = self.model.api_key.clone();
        cfg.model_kwargs = self.model.model_kwargs.clone();
        if let Some(r) = &self.model.action_regex {
            cfg.action_regex = r.clone();
        }
        if let Some(t) = &self.model.format_error_template {
            cfg.format_error_template = t.clone();
        }
        if let Some(t) = &self.model.observation_template {
            cfg.observation_template = t.clone();
        }
        if let Some(c) = &self.model.cost_tracking {
            cfg.cost_tracking = match c.as_str() {
                "ignore_errors" => CostTracking::IgnoreErrors,
                _ => CostTracking::Default,
            };
        }
        if let Some(n) = self.model.max_retries {
            cfg.max_retries = n;
        }
        if let Some(t) = self.model.timeout_secs {
            cfg.timeout_secs = t;
        }
        cfg
    }

    /// Resolve config path: explicit, else bundled default.
    pub fn load_layered(paths: &[PathBuf]) -> Result<Self> {
        let specs: Vec<String> = paths
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        Self::load_from_specs(&specs)
    }

    /// Load and merge config specs: YAML paths **or** `key=value` overlays (mini parity).
    ///
    /// Examples: `default.yaml`, `model.model_name=openai/gpt-4o`, `agent.mode=yolo`.
    pub fn load_from_specs(specs: &[String]) -> Result<Self> {
        if specs.is_empty() {
            return Ok(Self::builtin_default());
        }
        let mut base = Self::default();
        let mut first = true;
        for spec in specs {
            let cfg = Self::from_spec(spec)?;
            if first {
                base = cfg;
                first = false;
            } else {
                base.merge_with(cfg);
            }
        }
        Ok(base)
    }

    /// Interpret one `-c` argument as a path or dotted `key=value` overlay.
    pub fn from_spec(spec: &str) -> Result<Self> {
        if let Some((key, value)) = spec.split_once('=') {
            // Paths rarely contain `=`; treat as overlay when left side looks like a dotted key.
            if !key.contains('/') && !key.contains('\\') && !key.ends_with(".yaml") {
                return Self::from_key_value_overlay(key, value);
            }
        }
        let path = PathBuf::from(spec);
        if path.as_os_str() == "default.yaml" || path.as_os_str() == "default" || spec == "builtin"
        {
            return Ok(Self::builtin_default());
        }
        if path.exists() {
            return Self::from_yaml_file(&path);
        }
        let alt = PathBuf::from("config").join(&path);
        if alt.exists() {
            return Self::from_yaml_file(&alt);
        }
        Err(BashcrabError::Config(format!("config not found: {spec}")))
    }

    /// Build a partial config from `agent.mode=yolo`-style CLI overlays.
    pub fn from_key_value_overlay(key: &str, value: &str) -> Result<Self> {
        let parsed_value: Value = match serde_json::from_str(value) {
            Ok(v) => v,
            Err(_) => Value::String(value.to_string()),
        };
        let keys: Vec<&str> = key.split('.').collect();
        if keys.is_empty() || keys.iter().any(|k| k.is_empty()) {
            return Err(BashcrabError::Config(format!(
                "invalid config spec `{key}={value}`: empty key segment"
            )));
        }
        let mut nested = parsed_value;
        for k in keys.iter().rev() {
            let mut map = serde_json::Map::new();
            map.insert((*k).to_string(), nested);
            nested = Value::Object(map);
        }
        // Round-trip via JSON → YAML-compatible deserialize into AppConfig.
        // Unknown keys land in flatten maps where defined; others are ignored by serde default.
        let yaml = serde_yaml::to_string(&nested)?;
        Self::from_yaml_str(&yaml)
    }
}

fn default_system_template() -> String {
    r#"You are a helpful assistant that can interact with a computer.

Your response must contain exactly ONE bash code block with ONE command (or commands connected with && or ||).
Include a THOUGHT section before your command where you explain your reasoning process.
Format your response as shown in <format_example>.

<format_example>
Your reasoning and analysis here. Explain why you want to perform the action.

```mswea_bash_command
your_command_here
```
</format_example>

Failure to follow these rules will cause your response to be rejected.
"#
    .into()
}

fn default_instance_template() -> String {
    r#"Please solve this issue: {{task}}

You can execute bash commands and edit files to implement the necessary changes.

## Recommended Workflow

This workflow should be done step-by-step so that you can iterate on your changes and any possible problems.

1. Analyze the codebase by finding and reading relevant files
2. Create a script to reproduce the issue
3. Edit the source code to resolve the issue
4. Verify your fix works by running your script again
5. Test edge cases to ensure your fix is robust
6. Submit your changes and finish your work by issuing the following command: `echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT`.
   Do not combine it with any other command. <important>After this command, you cannot continue working on this task.</important>

## Important Rules

1. Every response must contain exactly one action
2. The action must be enclosed in triple backticks
3. Directory or environment variable changes are not persistent. Every action is executed in a new subshell.
   However, you can prefix any action with `MY_ENV_VAR=MY_VALUE cd /path/to/working/dir && ...` or write/load environment variables from files

<system_information>
{{system}} {{release}} {{version}} {{machine}}
</system_information>

## Formatting your response

Here is an example of a correct response:

<example_response>
THOUGHT: I need to understand the structure of the repository first. Let me check what files are in the current directory to get a better understanding of the codebase.

```mswea_bash_command
ls -la
```
</example_response>

## Useful command examples

### Create a new file:

```mswea_bash_command
cat <<'EOF' > newfile.py
import numpy as np
hello = "world"
print(hello)
EOF
```

### Edit files with sed:

{%- if system == "Darwin" -%}
<important>
You are on MacOS. For all the below examples, you need to use `sed -i ''` instead of `sed -i`.
</important>
{%- endif -%}

```mswea_bash_command
# Replace all occurrences
sed -i 's/old_string/new_string/g' filename.py

# Replace only first occurrence
sed -i 's/old_string/new_string/' filename.py

# Replace first occurrence on line 1
sed -i '1s/old_string/new_string/' filename.py

# Replace all occurrences in lines 1-10
sed -i '1,10s/old_string/new_string/g' filename.py
```

### View file content:

```mswea_bash_command
# View specific lines with numbers
nl -ba filename.py | sed -n '10,20p'
```

### Any other command you want to run

```mswea_bash_command
anything
```
"#
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_builtin_default() {
        let cfg = AppConfig::builtin_default();
        assert!(cfg.agent.system_template.contains("bash"));
        assert!(cfg.agent.instance_template.contains("{{task}}"));
        assert_eq!(cfg.agent.cost_limit, 3.0);
    }

    #[test]
    fn merges_model_name() {
        let mut base = AppConfig::builtin_default();
        let overlay = AppConfig {
            model: ModelSection {
                model_name: Some("openai/gpt-4o".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        base.merge_with(overlay);
        assert_eq!(base.model.model_name.as_deref(), Some("openai/gpt-4o"));
    }

    #[test]
    fn key_value_overlay_sets_nested_fields() {
        let mut cfg = AppConfig::builtin_default();
        let overlay = AppConfig::from_key_value_overlay("agent.mode", "yolo").unwrap();
        cfg.merge_with(overlay);
        assert_eq!(cfg.agent.mode, "yolo");

        let overlay =
            AppConfig::from_key_value_overlay("model.model_name", "openai/gpt-4o").unwrap();
        cfg.merge_with(overlay);
        assert_eq!(cfg.model.model_name.as_deref(), Some("openai/gpt-4o"));

        let overlay =
            AppConfig::from_key_value_overlay("model.model_kwargs.temperature", "0").unwrap();
        cfg.merge_with(overlay);
        assert_eq!(
            cfg.model
                .model_kwargs
                .get("temperature")
                .and_then(|v| v.as_i64()),
            Some(0)
        );
    }

    #[test]
    fn load_from_specs_merges_path_and_overlay() {
        let cfg = AppConfig::load_from_specs(&[
            "builtin".into(),
            "agent.cost_limit=1.5".into(),
            "environment.environment_class=docker".into(),
        ])
        .unwrap();
        assert_eq!(cfg.agent.cost_limit, 1.5);
        assert_eq!(cfg.environment.environment_class.as_deref(), Some("docker"));
    }
}
