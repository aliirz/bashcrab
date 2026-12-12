//! YAML configuration loading (mini-swe-agent compatible layout).

use crate::error::{BashcrabError, Result};
use crate::model::{ModelBuildOpts, ModelClass, OpenRouterConfig};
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
    #[serde(default)]
    pub set_cache_control: Option<String>,
    #[serde(default)]
    pub multimodal_regex: Option<String>,
    /// Portkey provider hint (G32).
    #[serde(default)]
    pub provider: Option<String>,
    /// Deterministic model canned outputs (G33).
    #[serde(default)]
    pub outputs: Option<Vec<serde_json::Value>>,
    /// Roulette / interleaving nested model configs (G33).
    #[serde(default)]
    pub model_kwargs_list: Option<Vec<std::collections::HashMap<String, serde_json::Value>>>,
    #[serde(default)]
    pub sequence: Option<Vec<usize>>,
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

    /// Deep-merge another config on top via YAML Value recursion (G08).
    pub fn merge_with(&mut self, other: AppConfig) {
        let mut base = serde_yaml::to_value(&*self).unwrap_or(serde_yaml::Value::Null);
        let overlay = serde_yaml::to_value(other).unwrap_or(serde_yaml::Value::Null);
        recursive_merge_yaml(&mut base, overlay);
        if let Ok(cfg) = serde_yaml::from_value::<AppConfig>(base) {
            *self = cfg;
        }
    }

    /// Parse a `key.path=value` overlay (G08 / G15).
    pub fn from_key_value_spec(spec: &str) -> Result<Self> {
        let (key, raw) = spec.split_once('=').ok_or_else(|| {
            BashcrabError::Config(format!("expected key=value config spec, got: {spec}"))
        })?;
        if key.is_empty() || key.split('.').any(|s| s.is_empty()) {
            return Err(BashcrabError::Config(format!(
                "empty key segment in config spec: {spec}"
            )));
        }
        let leaf: serde_yaml::Value = serde_json::from_str::<serde_json::Value>(raw)
            .ok()
            .and_then(|v| serde_yaml::to_value(v).ok())
            .unwrap_or_else(|| serde_yaml::Value::String(raw.to_string()));
        let mut root = serde_yaml::Value::Mapping(serde_yaml::Mapping::new());
        let parts: Vec<&str> = key.split('.').collect();
        let mut cursor = &mut root;
        for (i, part) in parts.iter().enumerate() {
            let k = serde_yaml::Value::String((*part).into());
            if i + 1 == parts.len() {
                if let serde_yaml::Value::Mapping(map) = cursor {
                    map.insert(k, leaf);
                }
                break;
            } else if let serde_yaml::Value::Mapping(map) = cursor {
                if !map.contains_key(&k) {
                    map.insert(
                        k.clone(),
                        serde_yaml::Value::Mapping(serde_yaml::Mapping::new()),
                    );
                }
                cursor = map.get_mut(&k).unwrap();
            }
        }
        serde_yaml::from_value(root).map_err(Into::into)
    }

    pub fn to_model_build_opts(&self) -> ModelBuildOpts {
        ModelBuildOpts {
            model_name: self.model.model_name.clone(),
            model_class: self.model.model_class.clone(),
            base_url: self.model.base_url.clone(),
            api_key: self.model.api_key.clone(),
            model_kwargs: self.model.model_kwargs.clone(),
            action_regex: self.model.action_regex.clone(),
            format_error_template: self.model.format_error_template.clone(),
            observation_template: self.model.observation_template.clone(),
            cost_tracking: self.model.cost_tracking.clone(),
            max_retries: self.model.max_retries,
            timeout_secs: self.model.timeout_secs,
            set_cache_control: self.model.set_cache_control.clone(),
            multimodal_regex: self.model.multimodal_regex.clone(),
            portkey_provider: self.model.provider.clone(),
            outputs: self.model.outputs.clone(),
            nested_models: self.model.model_kwargs_list.clone(),
            interleaving_sequence: self.model.sequence.clone(),
        }
    }

    pub fn to_openrouter_config(&self) -> OpenRouterConfig {
        let class =
            ModelClass::parse(self.model.model_class.as_deref()).unwrap_or(ModelClass::OpenRouter);
        self.to_model_build_opts().to_openrouter_config(class)
    }

    /// Resolve config path: explicit, else bundled default.
    /// Specs may be file paths, builtin names, or `key=value` overlays (G08/G15).
    pub fn load_layered(paths: &[PathBuf]) -> Result<Self> {
        if paths.is_empty() {
            return Ok(Self::builtin_default());
        }
        let mut base_val = serde_yaml::Value::Null;
        let mut first = true;
        for path in paths {
            let spec = path.to_string_lossy();
            let overlay = if spec.contains('=') {
                serde_yaml::to_value(Self::from_key_value_spec(&spec)?)?
            } else if spec == "default.yaml" || spec == "default" || spec == "builtin" {
                serde_yaml::to_value(Self::builtin_default())?
            } else if matches!(
                spec.as_ref(),
                "mini" | "mini.yaml" | "mini_textbased" | "mini_textbased.yaml"
            ) {
                let text = match spec.as_ref() {
                    "mini" | "mini.yaml" => include_str!("../config/mini.yaml"),
                    _ => include_str!("../config/mini_textbased.yaml"),
                };
                serde_yaml::from_str::<serde_yaml::Value>(text)?
            } else if path.exists() {
                let text = std::fs::read_to_string(path)?;
                serde_yaml::from_str(&text)?
            } else {
                let alt = PathBuf::from("config").join(path);
                if alt.exists() {
                    let text = std::fs::read_to_string(&alt)?;
                    serde_yaml::from_str(&text)?
                } else {
                    return Err(BashcrabError::Config(format!(
                        "config not found: {}",
                        path.display()
                    )));
                }
            };
            if first {
                base_val = overlay;
                first = false;
            } else {
                recursive_merge_yaml(&mut base_val, overlay);
            }
        }
        serde_yaml::from_value(base_val).map_err(Into::into)
    }
}

/// Recursively merge YAML values; `overlay` wins on scalars, maps merge (G08).
pub fn recursive_merge_yaml(base: &mut serde_yaml::Value, overlay: serde_yaml::Value) {
    match (base, overlay) {
        (serde_yaml::Value::Mapping(base_map), serde_yaml::Value::Mapping(over_map)) => {
            for (k, v) in over_map {
                match base_map.get_mut(&k) {
                    Some(existing) => recursive_merge_yaml(existing, v),
                    None => {
                        base_map.insert(k, v);
                    }
                }
            }
        }
        (base_slot, over) => {
            *base_slot = over;
        }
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
    fn g08_step_limit_zero_overrides() {
        let a = AppConfig::from_yaml_str("agent:\n  step_limit: 5\n").unwrap();
        let b = AppConfig::from_yaml_str("agent:\n  step_limit: 0\n").unwrap();
        let mut merged = a;
        merged.merge_with(b);
        assert_eq!(merged.agent.step_limit, 0);
    }

    #[test]
    fn g08_key_value_spec() {
        let cfg = AppConfig::from_key_value_spec("agent.step_limit=7").unwrap();
        assert_eq!(cfg.agent.step_limit, 7);
        let err = AppConfig::from_key_value_spec("agent..=1").unwrap_err();
        assert!(err.to_string().contains("empty key"));
    }
}
