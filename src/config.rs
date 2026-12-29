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
    /// 0 = no limit. Unlike mini (3.0), bashcrab sets no default cost limit.
    #[serde(default = "default_cost_limit")]
    pub cost_limit: f64,
    /// True only for a dollar limit specified by the caller in YAML.
    #[serde(skip)]
    pub explicit_cost_limit: bool,
    #[serde(default)]
    pub wall_time_limit_seconds: u64,
    #[serde(default)]
    pub time_budget_seconds: u64,
    #[serde(default = "default_max_format_errors")]
    pub max_consecutive_format_errors: u32,
    #[serde(default = "default_max_command_timeout")]
    pub max_command_timeout: u64,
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
    0.0
}
fn default_max_command_timeout() -> u64 {
    1800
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
            explicit_cost_limit: false,
            wall_time_limit_seconds: 0,
            time_budget_seconds: 0,
            max_consecutive_format_errors: default_max_format_errors(),
            max_command_timeout: 1800,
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
    /// LiteLLM-compatible cost registry path (`LITELLM_MODEL_REGISTRY_PATH`).
    #[serde(default)]
    pub litellm_model_registry: Option<String>,
    /// Cost-lookup model id override (Portkey / alias mismatch).
    #[serde(default)]
    pub litellm_model_name_override: Option<String>,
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
    /// Docker `sleep` duration / container lifetime (e.g. `"2h"`, `"7h"`).
    #[serde(default)]
    pub container_timeout: Option<String>,
    /// Seconds to wait for `docker run` / image pull.
    #[serde(default)]
    pub pull_timeout: Option<u64>,
    /// Command prefix inside the container (default `["bash", "-lc"]`).
    #[serde(default)]
    pub interpreter: Option<Vec<String>>,
    #[serde(flatten)]
    pub extra: HashMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RunSection {
    #[serde(default)]
    pub task: Option<String>,
    /// Optional Jinja startup command rendered with the SWE-bench instance dict.
    #[serde(default)]
    pub env_startup_command: Option<String>,
}

/// Known top-level YAML keys (reject others — G16).
const KNOWN_TOP_LEVEL: &[&str] = &["agent", "model", "environment", "run"];

impl AppConfig {
    /// Load from a YAML file (always UTF-8, locale-independent).
    pub fn from_yaml_file(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path)?;
        let text = String::from_utf8(bytes).map_err(|e| {
            BashcrabError::Config(format!("config {} is not UTF-8: {e}", path.display()))
        })?;
        Self::from_yaml_str(&text)
    }

    pub fn from_yaml_str(text: &str) -> Result<Self> {
        let value: serde_yaml::Value = serde_yaml::from_str(text)?;
        if let serde_yaml::Value::Mapping(map) = &value {
            for key in map.keys() {
                let Some(name) = key.as_str() else {
                    return Err(BashcrabError::Config(
                        "config top-level keys must be strings".into(),
                    ));
                };
                if !KNOWN_TOP_LEVEL.contains(&name) {
                    return Err(BashcrabError::Config(format!(
                        "unknown config key `{name}` (allowed: {})",
                        KNOWN_TOP_LEVEL.join(", ")
                    )));
                }
            }
        }
        let explicit = value
            .get("agent")
            .and_then(|a| a.get("cost_limit"))
            .is_some();
        let mut cfg: Self = serde_yaml::from_value(value)?;
        cfg.agent.explicit_cost_limit = explicit;
        Ok(cfg)
    }

    /// Builtin default config (textbased / bash-fence style, like mini_textbased.yaml).
    pub fn builtin_default() -> Self {
        Self::from_yaml_str(include_str!("../config/default.yaml"))
            .expect("builtin default.yaml must parse")
    }

    /// Embedded [`mini.yaml`](../config/mini.yaml) — the mini CLI default.
    pub fn builtin_mini() -> Self {
        Self::from_yaml_str(include_str!("../config/mini.yaml"))
            .expect("builtin mini.yaml must parse")
    }

    /// Default config when no `-c` is given: `MSWEA_MINI_CONFIG_PATH` /
    /// `BASHCRAB_MINI_CONFIG_PATH`, else embedded **`mini.yaml`** (mini parity).
    ///
    /// **Important:** when the user passes any explicit `-c`, this default is
    /// **not** auto-loaded (mini parity) — include `-c mini.yaml` /
    /// `-c mini_textbased` yourself if you need the builtin base under overlays.
    pub fn default_for_cli() -> Result<Self> {
        if let Ok(path) = std::env::var("BASHCRAB_MINI_CONFIG_PATH")
            .or_else(|_| std::env::var("MSWEA_MINI_CONFIG_PATH"))
        {
            return Self::from_spec(&path);
        }
        Ok(Self::builtin_mini())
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
        if other.agent.explicit_cost_limit || other.agent.cost_limit != default_cost_limit() {
            self.agent.explicit_cost_limit = other.agent.explicit_cost_limit;
            self.agent.cost_limit = other.agent.cost_limit;
        }
        if other.agent.wall_time_limit_seconds != 0 {
            self.agent.wall_time_limit_seconds = other.agent.wall_time_limit_seconds;
        }
        if other.agent.time_budget_seconds != 0 {
            self.agent.time_budget_seconds = other.agent.time_budget_seconds;
        }
        if other.agent.max_command_timeout != default_max_command_timeout() {
            self.agent.max_command_timeout = other.agent.max_command_timeout;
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
        if let Some(c) = other.run.env_startup_command {
            self.run.env_startup_command = Some(c);
        }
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
            litellm_model_registry: self.model.litellm_model_registry.clone(),
            litellm_model_name_override: self.model.litellm_model_name_override.clone(),
        }
    }

    pub fn to_openrouter_config(&self) -> OpenRouterConfig {
        // Apply model_class (D269/D374) so action_mode / provider / api_style match mini.
        let class =
            ModelClass::parse(self.model.model_class.as_deref()).unwrap_or(ModelClass::Litellm);
        self.to_model_build_opts().to_openrouter_config(class)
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
    /// When `specs` is empty, loads [`Self::default_for_cli`]. When non-empty, the
    /// implicit default is **not** loaded — pass `-c default` (or similar) first.
    pub fn load_from_specs(specs: &[String]) -> Result<Self> {
        if specs.is_empty() {
            return Self::default_for_cli();
        }
        // Deep-merge YAML values so scalar zeros / empty overlays win (mini recursive_merge).
        let mut merged = serde_yaml::Value::Mapping(serde_yaml::Mapping::new());
        let mut any = false;
        for spec in specs {
            let overlay = Self::spec_to_yaml_value(spec)?;
            if !any {
                merged = overlay;
                any = true;
            } else {
                recursive_merge_yaml(&mut merged, overlay);
            }
        }
        let yaml = serde_yaml::to_string(&merged)?;
        Self::from_yaml_str(&yaml)
    }

    /// Interpret one `-c` argument as a path/name **or** dotted `key=value` overlay.
    pub fn from_spec(spec: &str) -> Result<Self> {
        let value = Self::spec_to_yaml_value(spec)?;
        let yaml = serde_yaml::to_string(&value)?;
        Self::from_yaml_str(&yaml)
    }

    fn spec_to_yaml_value(spec: &str) -> Result<serde_yaml::Value> {
        if spec.contains('=') {
            let (key, value) = spec.split_once('=').unwrap();
            let keys: Vec<&str> = key.split('.').collect();
            if keys.is_empty() || keys.iter().any(|k| k.is_empty()) {
                return Err(BashcrabError::Config(format!(
                    "Invalid config spec `{key}={value}`: empty config key"
                )));
            }
            let parsed_value: serde_json::Value = match serde_json::from_str(value) {
                Ok(v) => v,
                Err(_) => serde_json::Value::String(value.to_string()),
            };
            // JSON → YAML via string roundtrip keeps numbers/bools typed.
            let mut nested: serde_yaml::Value = serde_yaml::to_value(parsed_value)
                .map_err(|e| BashcrabError::Config(e.to_string()))?;
            for k in keys.iter().rev() {
                let mut map = serde_yaml::Mapping::new();
                map.insert(serde_yaml::Value::String((*k).to_string()), nested);
                nested = serde_yaml::Value::Mapping(map);
            }
            return Ok(nested);
        }
        let path = get_config_path(spec)?;
        let bytes = std::fs::read(&path)?;
        let text = String::from_utf8(bytes).map_err(|e| {
            BashcrabError::Config(format!("config {} is not UTF-8: {e}", path.display()))
        })?;
        serde_yaml::from_str(&text).map_err(Into::into)
    }

    /// Build a partial config from `agent.mode=yolo`-style CLI overlays.
    pub fn from_key_value_overlay(key: &str, value: &str) -> Result<Self> {
        let keys: Vec<&str> = key.split('.').collect();
        if keys.is_empty() || keys.iter().any(|k| k.is_empty()) {
            return Err(BashcrabError::Config(format!(
                "Invalid config spec `{key}={value}`: empty config key"
            )));
        }
        let parsed_value: Value = match serde_json::from_str(value) {
            Ok(v) => v,
            Err(_) => Value::String(value.to_string()),
        };
        let mut nested = parsed_value;
        for k in keys.iter().rev() {
            let mut map = serde_json::Map::new();
            map.insert((*k).to_string(), nested);
            nested = Value::Object(map);
        }
        let yaml = serde_yaml::to_string(&nested)?;
        // Overlays may introduce unknown nested keys under known sections — allow via serde.
        serde_yaml::from_str(&yaml).map_err(Into::into)
    }

    /// Alias used by the mini test oracle (`from_key_value_spec`).
    pub fn from_key_value_spec(spec: &str) -> Result<Self> {
        let (key, value) = spec.split_once('=').ok_or_else(|| {
            BashcrabError::Config(format!("Invalid config spec `{spec}`: expected key=value"))
        })?;
        Self::from_key_value_overlay(key, value)
    }
}

/// Resolve a config name/path the way mini's `get_config_path` does.
///
/// Search order (auto-appends `.yaml` when missing):
/// 1. as given path
/// 2. `$MSWEA_CONFIG_DIR` / `$BASHCRAB_CONFIG_DIR` (default `.`)
/// 3. embedded builtins next to this crate's `config/` (also `benchmarks/`)
pub fn get_config_path(config_spec: &str) -> Result<PathBuf> {
    let mut spec = PathBuf::from(config_spec);
    if spec.extension().and_then(|e| e.to_str()) != Some("yaml") {
        spec.set_extension("yaml");
    }
    let config_dir = std::env::var("BASHCRAB_CONFIG_DIR")
        .or_else(|_| std::env::var("MSWEA_CONFIG_DIR"))
        .unwrap_or_else(|_| ".".into());

    let mut candidates = vec![
        spec.clone(),
        PathBuf::from(&config_dir).join(&spec),
        PathBuf::from("config").join(&spec),
        PathBuf::from("config/benchmarks").join(
            spec.file_name()
                .map(PathBuf::from)
                .unwrap_or_else(|| spec.clone()),
        ),
    ];

    // Embedded builtins written beside the binary aren't enough for CI — also
    // resolve well-known stems from include-friendly paths under CARGO_MANIFEST_DIR
    // when present (dev), and from the process current directory `config/`.
    if let Ok(manifest) = std::env::var("CARGO_MANIFEST_DIR") {
        let root = PathBuf::from(manifest).join("config");
        candidates.push(root.join(&spec));
        candidates.push(
            root.join("benchmarks").join(
                spec.file_name()
                    .map(PathBuf::from)
                    .unwrap_or_else(|| spec.clone()),
            ),
        );
    }

    // Try stem-only matches against known embedded names via include fallbacks.
    let stem = spec
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(config_spec);
    if let Some(embedded) = embedded_builtin_path(stem) {
        return Ok(embedded);
    }

    let mut tried = Vec::new();
    for candidate in &candidates {
        tried.push(candidate.display().to_string());
        if candidate.exists() {
            return Ok(candidate.clone());
        }
    }
    Err(BashcrabError::Config(format!(
        "Could not find config file for {config_spec} (tried: {tried:?})"
    )))
}

/// Materialize well-known builtins from `include_str!` into a temp-stable path
/// under the process temp dir (so `from_yaml_file` works uniformly).
fn embedded_builtin_path(stem: &str) -> Option<PathBuf> {
    let text: Option<&str> = match stem {
        "default" | "builtin" => Some(include_str!("../config/default.yaml")),
        "mini" | "bashcrab" => Some(include_str!("../config/mini.yaml")),
        "mini_textbased" => Some(include_str!("../config/mini_textbased.yaml")),
        "swebench" => Some(include_str!("../config/benchmarks/swebench.yaml")),
        "swebench_backticks" => Some(include_str!("../config/benchmarks/swebench_backticks.yaml")),
        "swebench_modal" => Some(include_str!("../config/benchmarks/swebench_modal.yaml")),
        "swebench_xml" => Some(include_str!("../config/benchmarks/swebench_xml.yaml")),
        "programbench" => Some(include_str!("../config/benchmarks/programbench.yaml")),
        _ => None,
    };
    let text = text?;
    let dir = std::env::temp_dir().join("bashcrab-builtins");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(format!("{stem}.yaml"));
    // Always rewrite so tests see current embeds.
    let _ = std::fs::write(&path, text);
    Some(path)
}

/// Resolve model name: CLI → config → `MSWEA_MODEL_NAME` / `BASHCRAB_MODEL`.
pub fn resolve_model_name(cli_model: Option<&str>, config: &AppConfig) -> Result<String> {
    if let Some(m) = cli_model {
        if !m.is_empty() {
            return Ok(m.to_string());
        }
    }
    if let Some(m) = &config.model.model_name {
        if !m.is_empty() {
            return Ok(m.clone());
        }
    }
    for key in ["BASHCRAB_MODEL", "MSWEA_MODEL_NAME", "MSWEA_MODEL"] {
        if let Ok(m) = std::env::var(key) {
            if !m.is_empty() {
                return Ok(m);
            }
        }
    }
    Err(BashcrabError::Config(
        "No default model set. Please run `bashcrab-extra config setup` to set one.".into(),
    ))
}

/// Resolve agent class short name or mini import path (D210).
///
/// Returns `"default"` or `"interactive"`.
pub fn resolve_agent_class(spec: &str) -> Option<&'static str> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    match lower.as_str() {
        "default" | "minisweagent.agents.default.defaultagent" => Some("default"),
        "interactive" | "minisweagent.agents.interactive.interactiveagent" => Some("interactive"),
        other => {
            let leaf = other.rsplit(['.', ':']).next().unwrap_or(other);
            match leaf {
                "defaultagent" => Some("default"),
                "interactiveagent" => Some("interactive"),
                _ => None,
            }
        }
    }
}

/// Validate `--model-class` / `--agent-class` / `--environment-class` (G16).
pub fn validate_class_flags(
    model_class: Option<&str>,
    agent_class: Option<&str>,
    environment_class: Option<&str>,
) -> Result<()> {
    if let Some(c) = model_class {
        // Mini `get_model_class`: shortcut, full import path, or the exact
        // `Unknown model class: …` ValueError for anything else.
        ModelClass::parse(Some(c)).map_err(BashcrabError::Config)?;
    }
    if let Some(c) = agent_class {
        // D210: accept short names and mini import paths.
        if resolve_agent_class(c).is_none() {
            return Err(BashcrabError::Config(format!(
                "unknown --agent-class `{c}` (Unknown agent type: {c}, available: default, interactive)"
            )));
        }
    }
    if let Some(c) = environment_class {
        match c.to_ascii_lowercase().as_str() {
            "local" | "docker" | "podman" | "singularity" | "apptainer" | "bubblewrap"
            | "bwrap" | "remote" | "swerex_docker" | "swerex_modal" | "contree" => {}
            _ if crate::env::environment_aliases()
                .iter()
                .any(|(_, path)| *path == c) => {}
            _ => {
                return Err(BashcrabError::Config(
                    crate::env::unknown_environment_message(c),
                ));
            }
        }
    }
    Ok(())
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
6. Before submitting, restate the task's explicit acceptance criteria (exact file paths, thresholds, and tool flags) and verify each one using the exact method the task specifies — never a proxy or different flags. Only then submit.
7. Submit your changes and finish your work by issuing the following command: `echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT`.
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

/// Default terminal assistant; benchmark templates remain separate and unchanged.
pub const INTERACTIVE_SYSTEM_TEMPLATE: &str = r#"You are bashcrab, a coding assistant running in the user's terminal. Help the user inspect files, run commands, and change code in their working directory.

- You have one tool: bash. Each command runs in a fresh subshell, so cd and exported variables do not persist; chain commands with && or use absolute paths.
- Be concise. Show file paths clearly. Say what you are about to do in a sentence, then do it.
- Prefer rg for searching; skip node_modules, .git, .pnpm-store, target and other ignored directories.
- Ask when the request is ambiguous; otherwise proceed. When done, reply in plain text with what changed and what to check.
- Ask before destructive or irreversible actions, including rm -rf, force-pushing, publishing and deployments.
<system_information>{{system}} {{release}} {{machine}}</system_information>
<cwd>{{cwd}}</cwd>"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_builtin_default() {
        let cfg = AppConfig::builtin_default();
        assert!(cfg.agent.system_template.contains("bash"));
        assert!(cfg.agent.instance_template.contains("{{task}}"));
        assert_eq!(cfg.agent.cost_limit, 0.0);
    }

    #[test]
    fn builtin_mini_matches_upstream_shape() {
        let cfg = AppConfig::builtin_mini();
        assert_eq!(cfg.agent.mode, "confirm");
        // Intentional divergence from mini: no default cost limit (see PARITY.md).
        assert_eq!(cfg.agent.cost_limit, 0.0);
        assert!(cfg.agent.system_template.contains("helpful assistant"));
        assert!(cfg.agent.instance_template.contains("{{task}}"));
        assert!(cfg
            .model
            .observation_template
            .as_deref()
            .unwrap_or("")
            .contains("returncode"));
        assert!(cfg
            .model
            .format_error_template
            .as_deref()
            .unwrap_or("")
            .contains("Tool call error"));
        assert_eq!(
            cfg.environment.env.get("PAGER").map(String::as_str),
            Some("cat")
        );
        assert_eq!(
            cfg.environment.env.get("TQDM_DISABLE").map(String::as_str),
            Some("1")
        );
    }

    #[test]
    fn default_for_cli_mini_yaml_and_mswea_mini_config_path() {
        // Single test so env mutations stay serialized within this function.
        std::env::remove_var("MSWEA_MINI_CONFIG_PATH");
        std::env::remove_var("BASHCRAB_MINI_CONFIG_PATH");
        let cfg = AppConfig::default_for_cli().unwrap();
        assert_eq!(cfg.agent.mode, "confirm");
        assert_eq!(cfg.agent.cost_limit, 0.0);
        assert_eq!(cfg.agent.step_limit, 0);
        assert!(cfg.agent.system_template.contains("helpful assistant"));
        // mini.yaml is toolcall-oriented, not mswea_bash_command fences.
        assert!(!cfg.agent.system_template.contains("mswea_bash_command"));

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custom.yaml");
        std::fs::write(
            &path,
            "agent:\n  mode: yolo\n  cost_limit: 9\n  system_template: CUSTOM\n  instance_template: '{{task}}'\n",
        )
        .unwrap();
        std::env::set_var("MSWEA_MINI_CONFIG_PATH", &path);
        let cfg = AppConfig::default_for_cli().unwrap();
        std::env::remove_var("MSWEA_MINI_CONFIG_PATH");
        assert_eq!(cfg.agent.mode, "yolo");
        assert!((cfg.agent.cost_limit - 9.0).abs() < f64::EPSILON);
        assert_eq!(cfg.agent.system_template.trim(), "CUSTOM");
    }

    #[test]
    fn explicit_c_skips_implicit_mini_default() {
        // Overlay-only first spec must NOT merge mini.yaml underneath.
        let cfg = AppConfig::load_from_specs(&["agent.mode=human".into()]).unwrap();
        assert_eq!(cfg.agent.mode, "human");
        // Starts from AppConfig::default() (textbased fences), not embedded mini.yaml
        // (toolcall-oriented, no mswea_bash_command fence).
        assert!(
            cfg.agent.system_template.contains("mswea_bash_command"),
            "overlay-only must not auto-load mini.yaml"
        );
        assert!(cfg.model.observation_template.is_none());
    }

    #[test]
    fn bare_mini_yaml_stem_resolves() {
        let cfg = AppConfig::load_from_specs(&["mini.yaml".into()]).unwrap();
        assert_eq!(cfg.agent.mode, "confirm");
        // Intentional divergence from mini: no default cost limit (see PARITY.md).
        assert_eq!(cfg.agent.cost_limit, 0.0);
        let cfg2 = AppConfig::load_from_specs(&["mini".into()]).unwrap();
        assert_eq!(cfg2.agent.mode, "confirm");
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
            "default".into(),
            "agent.cost_limit=1.5".into(),
            "environment.environment_class=docker".into(),
        ])
        .unwrap();
        assert_eq!(cfg.agent.cost_limit, 1.5);
        assert_eq!(cfg.environment.environment_class.as_deref(), Some("docker"));
    }

    #[test]
    fn key_value_json_types_and_empty_key() {
        let v = AppConfig::from_key_value_overlay("agent.cost_limit", "1.25").unwrap();
        assert!((v.agent.cost_limit - 1.25).abs() < f64::EPSILON);
        let err = AppConfig::from_key_value_overlay("model..name", "x").unwrap_err();
        assert!(err.to_string().contains("empty config key"));
    }

    #[test]
    fn resolves_builtin_stems() {
        for stem in [
            "default",
            "mini",
            "mini_textbased",
            "swebench",
            "programbench",
            "swebench_xml",
        ] {
            let p = get_config_path(stem).unwrap();
            assert!(p.exists(), "{stem} -> {}", p.display());
            AppConfig::from_yaml_file(&p).unwrap_or_else(|e| panic!("parse {stem}: {e}"));
        }
    }

    #[test]
    fn rejects_unknown_top_level_yaml_key() {
        let err = AppConfig::from_yaml_str("foo: 1\nagent:\n  mode: yolo\n").unwrap_err();
        assert!(err.to_string().contains("unknown config key `foo`"));
    }

    #[test]
    fn resolve_model_name_cli_wins() {
        let cfg = AppConfig::default();
        assert_eq!(
            resolve_model_name(Some("cli-model"), &cfg).unwrap(),
            "cli-model"
        );
    }

    #[test]
    fn validate_class_flags_rejects_bad_agent() {
        let err = validate_class_flags(None, Some("wizard"), None).unwrap_err();
        assert!(err.to_string().contains("agent-class"));
        validate_class_flags(Some("openrouter"), Some("interactive"), Some("local")).unwrap();
    }

    #[test]
    fn overlay_only_first_spec_skips_implicit_default() {
        let cfg = AppConfig::load_from_specs(&["agent.mode=yolo".into()]).unwrap();
        assert_eq!(cfg.agent.mode, "yolo");
    }
}
