# PORT_MAP — mini-swe-agent → bashcrab

bashcrab is a **100% Rust port** of [mini-swe-agent](https://github.com/SWE-agent/mini-swe-agent) **v2.4.6** (`a83fcae`) with follow-ups tracked against **main `04d809c`**.

**UI exception (only):** interactive presentation may use the Ledger TUI, risk line, and typed-`y` destructive gate instead of mini’s rich/prompt_toolkit/textual surfaces. **Behaviour must still match** mini’s `InteractiveAgent` (modes, slash commands, rejection messages, Ctrl+C).

**Default cost limit exception:** bashcrab defaults `cost_limit` to 0 (no limit); mini defaults to 3.0. Explicit limits behave as in mini. See `PARITY.md`.

**Intentionally not ported (mini v2 removed):** GitHub issue run mode; visual `-v` UI.

**Status values:** `Done` | `Partial` | `Missing` | `Documented exception`. CI fails if any row uses another status.

**Inventory source:** AST of `src/minisweagent/**/*.py` + config assets at tag v2.4.6. Symbol rows: **302** (+ D258 `config_class`). Counts (all PORT_MAP status cells incl. deps/tests): Done=105, Partial=182, Missing=44, Documented exception=35.

## Dependencies (`pyproject.toml` → crates)

| Python | Rust | Status | Notes |
|--------|------|--------|-------|
| `litellm` | `liter-llm =3.0.4` → `src/model/litellm.rs` | Done | default `model_class`; cost via liter_llm::cost; MSRV 1.89 OK; `openrouter/<model>` → native OpenRouter |
| `jinja2` | `minijinja` | Done | StrictUndefined |
| `pydantic` | `serde + serde_yaml/json` | Done |  |
| `typer` | `clap` | Partial |  |
| `rich` | `ratatui / plain eprintln (UI exception)` | Documented exception | Ledger TUI + PlainUi replace rich printing; interactive behaviour must match |
| `prompt_toolkit` | `stdin line reader / crossterm` | Documented exception | UI exception; slash/mode behaviour must match |
| `textual` | `ratatui inspector` | Documented exception | inspector UI exception |
| `python-dotenv` | `dotenvy (pending) / custom .env loader` | Partial | global_config.rs today; switch to dotenvy for exactness |
| `platformdirs` | `dirs` | Done |  |
| `requests` | `reqwest` | Done |  |
| `tenacity` | `src/model/retry.rs + liter-llm max_retries` | Partial |  |
| `pyyaml` | `serde_yaml` | Done |  |
| `openai` | `reqwest OpenAI-compat + liter-llm` | Partial | openai SDK used indirectly via litellm; port via HTTP/liter-llm |
| `datasets` | `hf-hub + parquet/arrow (pending)` | Partial | swebench #5 has HF datasets-server fallback |
| `swe-rex (optional)` | `custom HTTP / docker remote env` | Partial | #5 swerex_* |
| `modal (optional)` | `reqwest Modal API client` | Partial | #5 |
| `boto3 (optional modal)` | `aws-sdk-s3 or raw HTTP as needed` | Missing | only if modal path needs S3 |
| `contree-sdk (optional)` | `src/env/contree.rs HTTP client` | Partial | #5 G30 |
| `portkey-ai (dev/full)` | `PortkeyModel via HTTP` | Partial | #11 |

## Modules / classes / functions / assets

| Python | Kind | Symbol | Rust | Status | Notes |
|--------|------|--------|------|--------|-------|
| `minisweagent` | class | `Model` | `src/model/mod.rs::Model` | Done |  |
| `minisweagent` | method | `Model.query` | `src/model/mod.rs::Model::query` | Done |  |
| `minisweagent` | method | `Model.format_message` | `src/model/mod.rs::Model::format_message` | Partial | expanded on models PR #11 |
| `minisweagent` | method | `Model.format_observation_messages` | `src/model/mod.rs / toolcall.rs / response_api.rs` | Partial | toolcall+response on #7/#11 |
| `minisweagent` | method | `Model.get_template_vars` | `src/model/mod.rs` | Partial |  |
| `minisweagent` | method | `Model.serialize` | `src/trajectory.rs / model serialize` | Partial |  |
| `minisweagent` | class | `Environment` | `src/env/mod.rs::Environment` | Done |  |
| `minisweagent` | method | `Environment.execute` | `src/env/mod.rs::Environment::execute` | Partial | Action+cwd+timeout on swebench #5 |
| `minisweagent` | method | `Environment.get_template_vars` | `src/env/*` | Done |  |
| `minisweagent` | method | `Environment.serialize` | `src/env/*` | Partial |  |
| `minisweagent` | class | `Agent` | `src/agent/mod.rs` | Done |  |
| `minisweagent` | method | `Agent.run` | `src/agent/mod.rs::DefaultAgent::run` | Done |  |
| `minisweagent` | method | `Agent.save` | `src/agent/mod.rs::save_trajectory` | Done |  |
| `minisweagent.agents` | function | `get_agent_class` | `src/agent/mod.rs / factory` | Partial | agent-class flag validation on extras #3 |
| `minisweagent.agents` | function | `get_agent` | `src/agent/mod.rs::DefaultAgent::new` | Partial |  |
| `minisweagent.agents.default` | class | `AgentConfig` | `src/agent/mod.rs::AgentConfig` | Done | default `cost_limit` is 0, not 3.0 (see PARITY.md) |
| `minisweagent.agents.default` | class | `DefaultAgent` | `src/agent/mod.rs::DefaultAgent` | Done |  |
| `minisweagent.agents.default` | method | `DefaultAgent.__init__` | `src/agent/mod.rs::DefaultAgent::new` | Done | Runtime `ConfigProvider<AgentConfig>` constructor; see D258 |
| `minisweagent.*.config_class` | kwarg | `config_class=` (agents/models/envs) | `src/config_provider.rs::ConfigProvider` | Done | **D258:** runtime-selected Rust construction, validation, template and serialization hooks; agent constructor and model/environment adapters; `tests/config_provider.rs`, `docs/CONFIG_PROVIDERS.md` |
| `minisweagent.agents.default` | method | `DefaultAgent.get_template_vars` | `src/agent/mod.rs::DefaultAgent::get_template_vars` | Done |  |
| `minisweagent.agents.default` | method | `DefaultAgent.add_messages` | `src/agent/mod.rs::DefaultAgent::add_messages` | Done |  |
| `minisweagent.agents.default` | method | `DefaultAgent.handle_uncaught_exception` | `src/agent/mod.rs::DefaultAgent::handle_uncaught_exception` | Done |  |
| `minisweagent.agents.default` | method | `DefaultAgent.run` | `src/agent/mod.rs::DefaultAgent::run` | Done |  |
| `minisweagent.agents.default` | method | `DefaultAgent.step` | `src/agent/mod.rs::DefaultAgent::step` | Done |  |
| `minisweagent.agents.default` | method | `DefaultAgent.query` | `src/agent/mod.rs::DefaultAgent::query` | Done |  |
| `minisweagent.agents.default` | method | `DefaultAgent.execute_actions` | `src/agent/mod.rs::DefaultAgent::execute_actions` | Done |  |
| `minisweagent.agents.default` | method | `DefaultAgent.serialize` | `src/agent/mod.rs::DefaultAgent::serialize` | Partial |  |
| `minisweagent.agents.default` | method | `DefaultAgent.save` | `src/agent/mod.rs::DefaultAgent::save` | Done |  |
| `minisweagent.agents.interactive` | class | `InteractiveAgentConfig` | `src/agent/interactive.rs + AgentConfig` | Partial | mode/whitelist/confirm_exit; UI via UiSink |
| `minisweagent.agents.interactive` | class | `InteractiveAgent` | `src/agent/interactive.rs + hooks.rs + slash.rs (PlainUi/Ledger)` | Partial | UI Documented exception: Ledger TUI replaces rich; behaviour must match mini |
| `minisweagent.agents.interactive` | method | `InteractiveAgent.__init__` | `src/agent/{mod,hooks,slash}.rs` | Partial | exact slash/confirm/Ctrl+C on extras #3 |
| `minisweagent.agents.interactive` | method | `InteractiveAgent.add_messages` | `src/agent/{mod,hooks,slash}.rs` | Partial | exact slash/confirm/Ctrl+C on extras #3 |
| `minisweagent.agents.interactive` | method | `InteractiveAgent.query` | `src/agent/{mod,hooks,slash}.rs` | Partial | exact slash/confirm/Ctrl+C on extras #3 |
| `minisweagent.agents.interactive` | method | `InteractiveAgent.step` | `src/agent/{mod,hooks,slash}.rs` | Partial | exact slash/confirm/Ctrl+C on extras #3 |
| `minisweagent.agents.interactive` | method | `InteractiveAgent.execute_actions` | `src/agent/{mod,hooks,slash}.rs` | Partial | exact slash/confirm/Ctrl+C on extras #3 |
| `minisweagent.config` | function | `get_config_path` | `src/config.rs` | Partial | extras #3 |
| `minisweagent.config` | function | `get_config_from_spec` | `src/config.rs::AppConfig::from_spec` | Partial | extras #3 |
| `minisweagent.environments` | function | `get_environment_class` | `src/env/mod.rs` | Partial | swebench #5 |
| `minisweagent.environments` | function | `get_environment` | `src/env/mod.rs` | Partial | swebench #5 |
| `minisweagent.environments.docker` | class | `DockerEnvironmentConfig` | `src/env/docker.rs` | Partial | YAML fields on #5 |
| `minisweagent.environments.docker` | class | `DockerEnvironment` | `src/env/docker.rs` | Partial |  |
| `minisweagent.environments.docker` | method | `DockerEnvironment.__init__` | `src/env/docker.rs` | Partial |  |
| `minisweagent.environments.docker` | method | `DockerEnvironment.get_template_vars` | `src/env/docker.rs` | Partial |  |
| `minisweagent.environments.docker` | method | `DockerEnvironment.serialize` | `src/env/docker.rs` | Partial |  |
| `minisweagent.environments.docker` | method | `DockerEnvironment.execute` | `src/env/docker.rs` | Partial |  |
| `minisweagent.environments.docker` | method | `DockerEnvironment.cleanup` | `src/env/docker.rs` | Partial |  |
| `minisweagent.environments.extra.bubblewrap` | class | `BubblewrapEnvironmentConfig` | `src/env/bubblewrap.rs` | Partial | #5 |
| `minisweagent.environments.extra.bubblewrap` | class | `BubblewrapEnvironment` | `src/env/bubblewrap.rs` | Partial | #5 |
| `minisweagent.environments.extra.bubblewrap` | method | `BubblewrapEnvironment.__init__` | `src/env/bubblewrap.rs` | Partial |  |
| `minisweagent.environments.extra.bubblewrap` | method | `BubblewrapEnvironment.execute` | `src/env/bubblewrap.rs` | Partial |  |
| `minisweagent.environments.extra.bubblewrap` | method | `BubblewrapEnvironment.cleanup` | `src/env/bubblewrap.rs` | Partial |  |
| `minisweagent.environments.extra.bubblewrap` | method | `BubblewrapEnvironment.get_template_vars` | `src/env/bubblewrap.rs` | Partial |  |
| `minisweagent.environments.extra.bubblewrap` | method | `BubblewrapEnvironment.serialize` | `src/env/bubblewrap.rs` | Partial |  |
| `minisweagent.environments.extra.contree` | class | `ContreeEnvironmentConfig` | `src/env/contree.rs` | Partial | #5 G30 |
| `minisweagent.environments.extra.contree` | class | `ExecutionResult` | `src/env/contree.rs` | Partial |  |
| `minisweagent.environments.extra.contree` | class | `ContreeEnvironment` | `src/env/contree.rs` | Partial | #5 |
| `minisweagent.environments.extra.contree` | method | `ContreeEnvironment.__init__` | `src/env/contree.rs` | Partial |  |
| `minisweagent.environments.extra.contree` | method | `ContreeEnvironment.execute` | `src/env/contree.rs` | Partial |  |
| `minisweagent.environments.extra.contree` | method | `ContreeEnvironment.get_template_vars` | `src/env/contree.rs` | Partial |  |
| `minisweagent.environments.extra.contree` | method | `ContreeEnvironment.serialize` | `src/env/contree.rs` | Partial |  |
| `minisweagent.environments.extra.swerex_docker` | class | `SwerexDockerEnvironmentConfig` | `src/env/remote.rs / swerex` | Partial | #5 |
| `minisweagent.environments.extra.swerex_docker` | class | `SwerexDockerEnvironment` | `src/env/remote.rs` | Partial |  |
| `minisweagent.environments.extra.swerex_docker` | method | `SwerexDockerEnvironment.__init__` | `src/env/remote.rs` | Partial |  |
| `minisweagent.environments.extra.swerex_docker` | method | `SwerexDockerEnvironment.execute` | `src/env/remote.rs` | Partial |  |
| `minisweagent.environments.extra.swerex_docker` | method | `SwerexDockerEnvironment.get_template_vars` | `src/env/remote.rs` | Partial |  |
| `minisweagent.environments.extra.swerex_docker` | method | `SwerexDockerEnvironment.serialize` | `src/env/remote.rs` | Partial |  |
| `minisweagent.environments.extra.swerex_modal` | class | `SwerexModalEnvironmentConfig` | `src/env/remote.rs` | Partial | #5 |
| `minisweagent.environments.extra.swerex_modal` | class | `SwerexModalEnvironment` | `src/env/remote.rs` | Partial |  |
| `minisweagent.environments.extra.swerex_modal` | method | `SwerexModalEnvironment.__init__` | `src/env/remote.rs` | Partial |  |
| `minisweagent.environments.extra.swerex_modal` | method | `SwerexModalEnvironment.execute` | `src/env/remote.rs` | Partial |  |
| `minisweagent.environments.extra.swerex_modal` | method | `SwerexModalEnvironment.get_template_vars` | `src/env/remote.rs` | Partial |  |
| `minisweagent.environments.extra.swerex_modal` | method | `SwerexModalEnvironment.serialize` | `src/env/remote.rs` | Partial |  |
| `minisweagent.environments.extra.swerex_modal` | method | `SwerexModalEnvironment.stop` | `src/env/remote.rs` | Partial |  |
| `minisweagent.environments.local` | class | `LocalEnvironmentConfig` | `src/env/local.rs` | Done |  |
| `minisweagent.environments.local` | class | `LocalEnvironment` | `src/env/local.rs` | Done |  |
| `minisweagent.environments.local` | method | `LocalEnvironment.__init__` | `src/env/local.rs` | Done |  |
| `minisweagent.environments.local` | method | `LocalEnvironment.execute` | `src/env/local.rs` | Done |  |
| `minisweagent.environments.local` | method | `LocalEnvironment.get_template_vars` | `src/env/local.rs` | Done |  |
| `minisweagent.environments.local` | method | `LocalEnvironment.serialize` | `src/env/local.rs` | Done |  |
| `minisweagent.environments.singularity` | class | `SingularityEnvironmentConfig` | `src/env/singularity.rs` | Partial | swebench #5 |
| `minisweagent.environments.singularity` | class | `SingularityEnvironment` | `src/env/singularity.rs` | Partial |  |
| `minisweagent.environments.singularity` | method | `SingularityEnvironment.__init__` | `src/env/singularity.rs` | Partial |  |
| `minisweagent.environments.singularity` | method | `SingularityEnvironment.get_template_vars` | `src/env/singularity.rs` | Partial |  |
| `minisweagent.environments.singularity` | method | `SingularityEnvironment.serialize` | `src/env/singularity.rs` | Partial |  |
| `minisweagent.environments.singularity` | method | `SingularityEnvironment.execute` | `src/env/singularity.rs` | Partial |  |
| `minisweagent.environments.singularity` | method | `SingularityEnvironment.cleanup` | `src/env/singularity.rs` | Partial |  |
| `minisweagent.exceptions` | class | `InterruptAgentFlow` | `src/error.rs::AgentFlowError` | Partial | P0 #6 / agent |
| `minisweagent.exceptions` | method | `InterruptAgentFlow.__init__` | `src/error.rs` | Partial | |
| `minisweagent.exceptions` | class | `Submitted` | `src/error.rs` / exit_status Submitted | Done | |
| `minisweagent.exceptions` | class | `LimitsExceeded` | `src/error.rs` exit 2 | Done | live #10 |
| `minisweagent.exceptions` | class | `TimeExceeded` | `src/error.rs` exit 5 | Done | |
| `minisweagent.exceptions` | class | `UserInterruption` | `src/error.rs` / agent flow | Done | |
| `minisweagent.exceptions` | class | `FormatError` | `src/error.rs` exit 3 RepeatedFormatError | Done | |
| `minisweagent.models` | class | `GlobalModelStats` | `src/model/global_stats.rs` / stats.rs | Partial | #9/#3 |
| `minisweagent.models` | method | `GlobalModelStats.__init__` | `src/model/global_stats.rs` | Partial | |
| `minisweagent.models` | method | `GlobalModelStats.add` | `src/model/global_stats.rs` | Partial | |
| `minisweagent.models` | method | `GlobalModelStats.cost` | `src/model/global_stats.rs` | Partial | |
| `minisweagent.models` | method | `GlobalModelStats.n_calls` | `src/model/global_stats.rs` | Partial | |
| `minisweagent.models` | const | `GLOBAL_MODEL_STATS` | `src/model/global_stats.rs` | Partial | |
| `minisweagent.models` | function | `get_model` | `src/model/factory.rs::build_model` | Done | #14; litellm→liter-llm; openrouter/ prefix → native |
| `minisweagent.models` | function | `get_model_name` | `src/config.rs::resolve_model_name` | Partial | #3 |
| `minisweagent.models` | function | `get_model_class` | `src/model/factory.rs::ModelClass::parse` | Partial | #11 |
| `minisweagent.models.extra.roulette` | class | `RouletteModelConfig` | `src/model/roulette.rs` | Partial | #11 |
| `minisweagent.models.extra.roulette` | class | `RouletteModel` | `src/model/roulette.rs` | Partial | #11 |
| `minisweagent.models.extra.roulette` | method | `RouletteModel.__init__` | `src/model/roulette.rs::__init__` | Partial | #11; method inherits class status |
| `minisweagent.models.extra.roulette` | method | `RouletteModel.get_template_vars` | `src/model/roulette.rs::get_template_vars` | Partial | #11; method inherits class status |
| `minisweagent.models.extra.roulette` | method | `RouletteModel.select_model` | `src/model/roulette.rs::select_model` | Partial | #11; method inherits class status |
| `minisweagent.models.extra.roulette` | method | `RouletteModel.query` | `src/model/roulette.rs::query` | Partial | #11; method inherits class status |
| `minisweagent.models.extra.roulette` | method | `RouletteModel.serialize` | `src/model/roulette.rs::serialize` | Partial | #11; method inherits class status |
| `minisweagent.models.extra.roulette` | class | `InterleavingModelConfig` | `src/model/roulette.rs` | Partial |  |
| `minisweagent.models.extra.roulette` | class | `InterleavingModel` | `src/model/roulette.rs` | Partial | #11 |
| `minisweagent.models.extra.roulette` | method | `InterleavingModel.__init__` | `src/model/roulette.rs::__init__` | Partial | #11; method inherits class status |
| `minisweagent.models.extra.roulette` | method | `InterleavingModel.select_model` | `src/model/roulette.rs::select_model` | Partial | #11; method inherits class status |
| `minisweagent.models.litellm_model` | class | `LitellmModelConfig` | `src/model/litellm.rs` | Done | liter-llm 3.0.4 LitellmModel |
| `minisweagent.models.litellm_model` | class | `LitellmModel` | `src/model/litellm.rs` | Done | PR #14 rebased onto integ #15 |
| `minisweagent.models.litellm_model` | method | `LitellmModel.__init__` | `src/model/litellm.rs::__init__` | Done | method inherits class status |
| `minisweagent.models.litellm_model` | method | `LitellmModel.query` | `src/model/litellm.rs::query` | Done | method inherits class status |
| `minisweagent.models.litellm_model` | method | `LitellmModel.format_message` | `src/model/litellm.rs::format_message` | Done | method inherits class status |
| `minisweagent.models.litellm_model` | method | `LitellmModel.format_observation_messages` | `src/model/litellm.rs::format_observation_messages` | Done | method inherits class status |
| `minisweagent.models.litellm_model` | method | `LitellmModel.get_template_vars` | `src/model/litellm.rs::get_template_vars` | Done | method inherits class status |
| `minisweagent.models.litellm_model` | method | `LitellmModel.serialize` | `src/model/litellm.rs::serialize` | Done | method inherits class status |
| `minisweagent.models.litellm_response_model` | class | `LitellmResponseModelConfig` | `src/model/litellm.rs` | Done |  |
| `minisweagent.models.litellm_response_model` | class | `LitellmResponseModel` | `src/model/litellm.rs` | Done | Responses via liter-llm + gaps |
| `minisweagent.models.litellm_response_model` | method | `LitellmResponseModel.__init__` | `src/model/litellm.rs::__init__` | Done | method inherits class status |
| `minisweagent.models.litellm_response_model` | method | `LitellmResponseModel.query` | `src/model/litellm.rs::query` | Done | method inherits class status |
| `minisweagent.models.litellm_response_model` | method | `LitellmResponseModel.format_observation_messages` | `src/model/litellm.rs::format_observation_messages` | Done | method inherits class status |
| `minisweagent.models.litellm_textbased_model` | class | `LitellmTextbasedModelConfig` | `src/model/litellm.rs` | Done |  |
| `minisweagent.models.litellm_textbased_model` | class | `LitellmTextbasedModel` | `src/model/litellm.rs` | Done |  |
| `minisweagent.models.litellm_textbased_model` | method | `LitellmTextbasedModel.__init__` | `src/model/litellm.rs::__init__` | Done | method inherits class status |
| `minisweagent.models.litellm_textbased_model` | method | `LitellmTextbasedModel.format_observation_messages` | `src/model/litellm.rs::format_observation_messages` | Done | method inherits class status |
| `minisweagent.models.openrouter_model` | class | `OpenRouterModelConfig` | `src/model/openrouter.rs::OpenRouterConfig` | Done |  |
| `minisweagent.models.openrouter_model` | class | `OpenRouterAPIError` | `src/error.rs` | Partial | #10 |
| `minisweagent.models.openrouter_model` | class | `OpenRouterAuthenticationError` | `src/error.rs` | Partial |  |
| `minisweagent.models.openrouter_model` | class | `OpenRouterRateLimitError` | `src/model/retry.rs` | Partial |  |
| `minisweagent.models.openrouter_model` | class | `OpenRouterModel` | `src/model/openrouter.rs::OpenRouterModel` | Done | keep native client |
| `minisweagent.models.openrouter_model` | method | `OpenRouterModel.__init__` | `src/model/openrouter.rs::OpenRouterModel::__init__` | Done | keep native client; method inherits class status |
| `minisweagent.models.openrouter_model` | method | `OpenRouterModel.query` | `src/model/openrouter.rs::OpenRouterModel::query` | Done | keep native client; method inherits class status |
| `minisweagent.models.openrouter_model` | method | `OpenRouterModel.format_message` | `src/model/openrouter.rs::OpenRouterModel::format_message` | Done | keep native client; method inherits class status |
| `minisweagent.models.openrouter_model` | method | `OpenRouterModel.format_observation_messages` | `src/model/openrouter.rs::OpenRouterModel::format_observation_messages` | Done | keep native client; method inherits class status |
| `minisweagent.models.openrouter_model` | method | `OpenRouterModel.get_template_vars` | `src/model/openrouter.rs::OpenRouterModel::get_template_vars` | Done | keep native client; method inherits class status |
| `minisweagent.models.openrouter_model` | method | `OpenRouterModel.serialize` | `src/model/openrouter.rs::OpenRouterModel::serialize` | Done | keep native client; method inherits class status |
| `minisweagent.models.openrouter_response_model` | class | `OpenRouterResponseModelConfig` | `src/model/response_api.rs` | Partial | #11 |
| `minisweagent.models.openrouter_response_model` | class | `OpenRouterResponseModel` | `src/model/response_api.rs` | Partial | #11 G11 |
| `minisweagent.models.openrouter_response_model` | method | `OpenRouterResponseModel.__init__` | `src/model/response_api.rs::__init__` | Partial | #11 G11; method inherits class status |
| `minisweagent.models.openrouter_response_model` | method | `OpenRouterResponseModel.query` | `src/model/response_api.rs::query` | Partial | #11 G11; method inherits class status |
| `minisweagent.models.openrouter_response_model` | method | `OpenRouterResponseModel.format_message` | `src/model/response_api.rs::format_message` | Partial | #11 G11; method inherits class status |
| `minisweagent.models.openrouter_response_model` | method | `OpenRouterResponseModel.format_observation_messages` | `src/model/response_api.rs::format_observation_messages` | Partial | #11 G11; method inherits class status |
| `minisweagent.models.openrouter_textbased_model` | class | `OpenRouterTextbasedModelConfig` | `src/model/openrouter.rs` | Partial |  |
| `minisweagent.models.openrouter_textbased_model` | class | `OpenRouterTextbasedModel` | `src/model/openrouter.rs ActionMode::TextBased` | Partial | #7/#11 |
| `minisweagent.models.openrouter_textbased_model` | method | `OpenRouterTextbasedModel.__init__` | `src/model/openrouter.rs ActionMode::TextBased::__init__` | Partial | #7/#11; method inherits class status |
| `minisweagent.models.openrouter_textbased_model` | method | `OpenRouterTextbasedModel.format_observation_messages` | `src/model/openrouter.rs ActionMode::TextBased::format_observation_messages` | Partial | #7/#11; method inherits class status |
| `minisweagent.models.portkey_model` | class | `PortkeyModelConfig` | `src/model/factory.rs` | Partial | #11 |
| `minisweagent.models.portkey_model` | class | `PortkeyModel` | `src/model/openrouter.rs ProviderKind::Portkey` | Partial | #11 |
| `minisweagent.models.portkey_model` | method | `PortkeyModel.__init__` | `src/model/openrouter.rs ProviderKind::Portkey::__init__` | Partial | #11; method inherits class status |
| `minisweagent.models.portkey_model` | method | `PortkeyModel.query` | `src/model/openrouter.rs ProviderKind::Portkey::query` | Partial | #11; method inherits class status |
| `minisweagent.models.portkey_model` | method | `PortkeyModel.format_message` | `src/model/openrouter.rs ProviderKind::Portkey::format_message` | Partial | #11; method inherits class status |
| `minisweagent.models.portkey_model` | method | `PortkeyModel.format_observation_messages` | `src/model/openrouter.rs ProviderKind::Portkey::format_observation_messages` | Partial | #11; method inherits class status |
| `minisweagent.models.portkey_model` | method | `PortkeyModel.get_template_vars` | `src/model/openrouter.rs ProviderKind::Portkey::get_template_vars` | Partial | #11; method inherits class status |
| `minisweagent.models.portkey_model` | method | `PortkeyModel.serialize` | `src/model/openrouter.rs ProviderKind::Portkey::serialize` | Partial | #11; method inherits class status |
| `minisweagent.models.portkey_response_model` | class | `PortkeyResponseAPIModelConfig` | `src/model/response_api.rs` | Partial |  |
| `minisweagent.models.portkey_response_model` | class | `PortkeyResponseAPIModel` | `src/model/response_api.rs` | Partial | #11 |
| `minisweagent.models.portkey_response_model` | method | `PortkeyResponseAPIModel.__init__` | `src/model/response_api.rs::__init__` | Partial | #11; method inherits class status |
| `minisweagent.models.portkey_response_model` | method | `PortkeyResponseAPIModel.query` | `src/model/response_api.rs::query` | Partial | #11; method inherits class status |
| `minisweagent.models.portkey_response_model` | method | `PortkeyResponseAPIModel.format_message` | `src/model/response_api.rs::format_message` | Partial | #11; method inherits class status |
| `minisweagent.models.portkey_response_model` | method | `PortkeyResponseAPIModel.format_observation_messages` | `src/model/response_api.rs::format_observation_messages` | Partial | #11; method inherits class status |
| `minisweagent.models.portkey_response_model` | method | `PortkeyResponseAPIModel.get_template_vars` | `src/model/response_api.rs::get_template_vars` | Partial | #11; method inherits class status |
| `minisweagent.models.portkey_response_model` | method | `PortkeyResponseAPIModel.serialize` | `src/model/response_api.rs::serialize` | Partial | #11; method inherits class status |
| `minisweagent.models.requesty_model` | class | `RequestyModelConfig` | `src/model/factory.rs` | Partial |  |
| `minisweagent.models.requesty_model` | class | `RequestyAPIError` | `src/error.rs` | Partial |  |
| `minisweagent.models.requesty_model` | class | `RequestyAuthenticationError` | `src/error.rs` | Partial |  |
| `minisweagent.models.requesty_model` | class | `RequestyRateLimitError` | `src/model/retry.rs` | Partial |  |
| `minisweagent.models.requesty_model` | class | `RequestyModel` | `src/model/openrouter.rs ProviderKind::Requesty` | Partial | #11 |
| `minisweagent.models.requesty_model` | method | `RequestyModel.__init__` | `src/model/openrouter.rs ProviderKind::Requesty::__init__` | Partial | #11; method inherits class status |
| `minisweagent.models.requesty_model` | method | `RequestyModel.query` | `src/model/openrouter.rs ProviderKind::Requesty::query` | Partial | #11; method inherits class status |
| `minisweagent.models.requesty_model` | method | `RequestyModel.format_message` | `src/model/openrouter.rs ProviderKind::Requesty::format_message` | Partial | #11; method inherits class status |
| `minisweagent.models.requesty_model` | method | `RequestyModel.format_observation_messages` | `src/model/openrouter.rs ProviderKind::Requesty::format_observation_messages` | Partial | #11; method inherits class status |
| `minisweagent.models.requesty_model` | method | `RequestyModel.get_template_vars` | `src/model/openrouter.rs ProviderKind::Requesty::get_template_vars` | Partial | #11; method inherits class status |
| `minisweagent.models.requesty_model` | method | `RequestyModel.serialize` | `src/model/openrouter.rs ProviderKind::Requesty::serialize` | Partial | #11; method inherits class status |
| `minisweagent.models.test_models` | function | `make_output` | `src/model/test_models.rs` | Partial |  |
| `minisweagent.models.test_models` | function | `make_toolcall_output` | `src/model/test_models.rs` | Partial |  |
| `minisweagent.models.test_models` | function | `make_response_api_output` | `src/model/test_models.rs` | Partial |  |
| `minisweagent.models.test_models` | class | `DeterministicModelConfig` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.models.test_models` | class | `DeterministicModel` | `src/model/test_models.rs` | Partial | #11 |
| `minisweagent.models.test_models` | method | `DeterministicModel.__init__` | `src/model/test_models.rs::__init__` | Partial | #11; method inherits class status |
| `minisweagent.models.test_models` | method | `DeterministicModel.query` | `src/model/test_models.rs::query` | Partial | #11; method inherits class status |
| `minisweagent.models.test_models` | method | `DeterministicModel.format_message` | `src/model/test_models.rs::format_message` | Partial | #11; method inherits class status |
| `minisweagent.models.test_models` | method | `DeterministicModel.format_observation_messages` | `src/model/test_models.rs::format_observation_messages` | Partial | #11; method inherits class status |
| `minisweagent.models.test_models` | method | `DeterministicModel.get_template_vars` | `src/model/test_models.rs::get_template_vars` | Partial | #11; method inherits class status |
| `minisweagent.models.test_models` | method | `DeterministicModel.serialize` | `src/model/test_models.rs::serialize` | Partial | #11; method inherits class status |
| `minisweagent.models.test_models` | class | `DeterministicToolcallModelConfig` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.models.test_models` | class | `DeterministicToolcallModel` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.models.test_models` | method | `DeterministicToolcallModel.__init__` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.models.test_models` | method | `DeterministicToolcallModel.query` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.models.test_models` | method | `DeterministicToolcallModel.format_message` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.models.test_models` | method | `DeterministicToolcallModel.format_observation_messages` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.models.test_models` | method | `DeterministicToolcallModel.get_template_vars` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.models.test_models` | method | `DeterministicToolcallModel.serialize` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.models.test_models` | class | `DeterministicResponseAPIToolcallModelConfig` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.models.test_models` | class | `DeterministicResponseAPIToolcallModel` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.models.test_models` | method | `DeterministicResponseAPIToolcallModel.__init__` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.models.test_models` | method | `DeterministicResponseAPIToolcallModel.query` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.models.test_models` | method | `DeterministicResponseAPIToolcallModel.format_message` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.models.test_models` | method | `DeterministicResponseAPIToolcallModel.format_observation_messages` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.models.test_models` | method | `DeterministicResponseAPIToolcallModel.get_template_vars` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.models.test_models` | method | `DeterministicResponseAPIToolcallModel.serialize` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.models.utils.actions_text` | function | `parse_regex_actions` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.models.utils.actions_text` | function | `format_observation_messages` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.models.utils.actions_toolcall` | const | `BASH_TOOL` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.models.utils.actions_toolcall` | function | `parse_toolcall_actions` | `src/model/toolcall.rs` | Done | #7 |
| `minisweagent.models.utils.actions_toolcall` | function | `format_toolcall_observation_messages` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.models.utils.actions_toolcall_response` | const | `BASH_TOOL_RESPONSE_API` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.models.utils.actions_toolcall_response` | function | `finish_reason_from_responses_api` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.models.utils.actions_toolcall_response` | function | `parse_toolcall_actions_response` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.models.utils.actions_toolcall_response` | function | `format_toolcall_observation_messages` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.models.utils.cache_control` | function | `set_cache_control` | `src/model/cache_control.rs` | Done | #9 |
| `minisweagent.models.utils.content_string` | function | `get_content_string` | `src/model/* content helpers` | Partial | #11 G12 |
| `minisweagent.models.utils.openai_multimodal` | const | `DEFAULT_MULTIMODAL_REGEX` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.models.utils.openai_multimodal` | function | `expand_multimodal_content` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.models.utils.retry` | function | `retry` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.run.benchmarks.programbench` | const | `DEFAULT_CONFIG_FILE` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.run.benchmarks.programbench` | class | `ProgramBenchAgent` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.run.benchmarks.programbench` | method | `ProgramBenchAgent.serialize` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.run.benchmarks.programbench` | function | `copy_submission` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.run.benchmarks.programbench` | function | `process_instance` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.run.benchmarks.programbench` | function | `main` | `src/programbench/mod.rs` | Partial | #5 G26 |
| `minisweagent.run.benchmarks.swebench` | const | `DEFAULT_CONFIG_FILE` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.run.benchmarks.swebench` | const | `DATASET_MAPPING` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.run.benchmarks.swebench` | function | `get_swebench_docker_image_name` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.run.benchmarks.swebench` | function | `get_sb_environment` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.run.benchmarks.swebench` | function | `update_preds_file` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.run.benchmarks.swebench` | function | `remove_from_preds_file` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.run.benchmarks.swebench` | function | `process_instance` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.run.benchmarks.swebench` | function | `filter_instances` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.run.benchmarks.swebench` | function | `main` | `src/swebench/run.rs / bashcrab-extra swebench` | Partial | #5 |
| `minisweagent.run.benchmarks.swebench_single` | const | `DEFAULT_OUTPUT_FILE` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.run.benchmarks.swebench_single` | const | `DEFAULT_CONFIG_FILE` | `(unmapped — port required)` | Missing | auto-inventory; assign Rust path during port |
| `minisweagent.run.benchmarks.swebench_single` | function | `main` | `src/swebench/*` | Partial | #5 |
| `minisweagent.run.benchmarks.utils.batch_progress` | class | `RunBatchProgressManager` | `src/swebench/progress.rs` | Partial | #5 |
| `minisweagent.run.benchmarks.utils.batch_progress` | method | `RunBatchProgressManager.__init__` | `src/swebench/progress.rs::__init__` | Partial | #5; method inherits class status |
| `minisweagent.run.benchmarks.utils.batch_progress` | method | `RunBatchProgressManager.n_completed` | `src/swebench/progress.rs::n_completed` | Partial | #5; method inherits class status |
| `minisweagent.run.benchmarks.utils.batch_progress` | method | `RunBatchProgressManager.update_exit_status_table` | `src/swebench/progress.rs::update_exit_status_table` | Partial | #5; method inherits class status |
| `minisweagent.run.benchmarks.utils.batch_progress` | method | `RunBatchProgressManager.update_instance_status` | `src/swebench/progress.rs::update_instance_status` | Partial | #5; method inherits class status |
| `minisweagent.run.benchmarks.utils.batch_progress` | method | `RunBatchProgressManager.on_instance_start` | `src/swebench/progress.rs::on_instance_start` | Partial | #5; method inherits class status |
| `minisweagent.run.benchmarks.utils.batch_progress` | method | `RunBatchProgressManager.on_instance_end` | `src/swebench/progress.rs::on_instance_end` | Partial | #5; method inherits class status |
| `minisweagent.run.benchmarks.utils.batch_progress` | method | `RunBatchProgressManager.on_uncaught_exception` | `src/swebench/progress.rs::on_uncaught_exception` | Partial | #5; method inherits class status |
| `minisweagent.run.benchmarks.utils.batch_progress` | method | `RunBatchProgressManager.print_report` | `src/swebench/progress.rs::print_report` | Partial | #5; method inherits class status |
| `minisweagent.run.benchmarks.utils.common` | class | `ProgressTrackingAgent` | `src/swebench/*` | Partial |  |
| `minisweagent.run.benchmarks.utils.common` | method | `ProgressTrackingAgent.__init__` | `src/swebench/*::__init__` | Partial | method inherits class status |
| `minisweagent.run.benchmarks.utils.common` | method | `ProgressTrackingAgent.step` | `src/swebench/*::step` | Partial | method inherits class status |
| `minisweagent.run.hello_world` | function | `main` | `examples/hello_world.rs` | Partial | benchmarks #12 |
| `minisweagent.run.mini` | const | `DEFAULT_CONFIG_FILE` | `src/main.rs / config.rs` | Partial | MSWEA_MINI_CONFIG_PATH → mini.yaml |
| `minisweagent.run.mini` | const | `DEFAULT_OUTPUT_FILE` | `src/main.rs / global_config` | Partial | last_*.traj.json under global config dir |
| `minisweagent.run.mini` | function | `main` | `src/main.rs` | Partial | extras #3 interactive exactness |
| `minisweagent.run.utilities.config` | function | `prompt` | `src/global_config.rs` | Partial |  |
| `minisweagent.run.utilities.config` | function | `configure_if_first_time` | `src/global_config.rs` | Partial | #3 |
| `minisweagent.run.utilities.config` | function | `setup` | `src/global_config.rs` | Partial | #3 |
| `minisweagent.run.utilities.config` | function | `set` | `src/global_config.rs` | Partial | #3 |
| `minisweagent.run.utilities.config` | function | `unset` | `src/global_config.rs` | Partial | #3 |
| `minisweagent.run.utilities.config` | function | `edit` | `src/global_config.rs` | Partial | #3 |
| `minisweagent.run.utilities.inspector` | class | `BindingCommandProvider` | `src/inspector.rs` | Documented exception | UI exception |
| `minisweagent.run.utilities.inspector` | method | `BindingCommandProvider.discover` | `src/inspector.rs::discover` | Documented exception | UI exception; method inherits class status |
| `minisweagent.run.utilities.inspector` | method | `BindingCommandProvider.search` | `src/inspector.rs::search` | Documented exception | UI exception; method inherits class status |
| `minisweagent.run.utilities.inspector` | class | `TrajectoryInspector` | `src/inspector.rs` | Documented exception | UI: ratatui inspector instead of textual; navigation parity required |
| `minisweagent.run.utilities.inspector` | method | `TrajectoryInspector.__init__` | `src/inspector.rs::__init__` | Documented exception | UI: ratatui inspector instead of textual; navigation parity required; method inherits class status |
| `minisweagent.run.utilities.inspector` | method | `TrajectoryInspector.i_step` | `src/inspector.rs::i_step` | Documented exception | UI: ratatui inspector instead of textual; navigation parity required; method inherits class status |
| `minisweagent.run.utilities.inspector` | method | `TrajectoryInspector.i_step` | `src/inspector.rs::i_step` | Documented exception | UI: ratatui inspector instead of textual; navigation parity required; method inherits class status |
| `minisweagent.run.utilities.inspector` | method | `TrajectoryInspector.n_steps` | `src/inspector.rs::n_steps` | Documented exception | UI: ratatui inspector instead of textual; navigation parity required; method inherits class status |
| `minisweagent.run.utilities.inspector` | method | `TrajectoryInspector.i_trajectory` | `src/inspector.rs::i_trajectory` | Documented exception | UI: ratatui inspector instead of textual; navigation parity required; method inherits class status |
| `minisweagent.run.utilities.inspector` | method | `TrajectoryInspector.i_trajectory` | `src/inspector.rs::i_trajectory` | Documented exception | UI: ratatui inspector instead of textual; navigation parity required; method inherits class status |
| `minisweagent.run.utilities.inspector` | method | `TrajectoryInspector.n_trajectories` | `src/inspector.rs::n_trajectories` | Documented exception | UI: ratatui inspector instead of textual; navigation parity required; method inherits class status |
| `minisweagent.run.utilities.inspector` | method | `TrajectoryInspector.current_trajectory_name` | `src/inspector.rs::current_trajectory_name` | Documented exception | UI: ratatui inspector instead of textual; navigation parity required; method inherits class status |
| `minisweagent.run.utilities.inspector` | method | `TrajectoryInspector.compose` | `src/inspector.rs::compose` | Documented exception | UI: ratatui inspector instead of textual; navigation parity required; method inherits class status |
| `minisweagent.run.utilities.inspector` | method | `TrajectoryInspector.on_mount` | `src/inspector.rs::on_mount` | Documented exception | UI: ratatui inspector instead of textual; navigation parity required; method inherits class status |
| `minisweagent.run.utilities.inspector` | method | `TrajectoryInspector.update_content` | `src/inspector.rs::update_content` | Documented exception | UI: ratatui inspector instead of textual; navigation parity required; method inherits class status |
| `minisweagent.run.utilities.inspector` | method | `TrajectoryInspector.action_next_step` | `src/inspector.rs::action_next_step` | Documented exception | UI: ratatui inspector instead of textual; navigation parity required; method inherits class status |
| `minisweagent.run.utilities.inspector` | method | `TrajectoryInspector.action_previous_step` | `src/inspector.rs::action_previous_step` | Documented exception | UI: ratatui inspector instead of textual; navigation parity required; method inherits class status |
| `minisweagent.run.utilities.inspector` | method | `TrajectoryInspector.action_first_step` | `src/inspector.rs::action_first_step` | Documented exception | UI: ratatui inspector instead of textual; navigation parity required; method inherits class status |
| `minisweagent.run.utilities.inspector` | method | `TrajectoryInspector.action_last_step` | `src/inspector.rs::action_last_step` | Documented exception | UI: ratatui inspector instead of textual; navigation parity required; method inherits class status |
| `minisweagent.run.utilities.inspector` | method | `TrajectoryInspector.action_next_trajectory` | `src/inspector.rs::action_next_trajectory` | Documented exception | UI: ratatui inspector instead of textual; navigation parity required; method inherits class status |
| `minisweagent.run.utilities.inspector` | method | `TrajectoryInspector.action_previous_trajectory` | `src/inspector.rs::action_previous_trajectory` | Documented exception | UI: ratatui inspector instead of textual; navigation parity required; method inherits class status |
| `minisweagent.run.utilities.inspector` | method | `TrajectoryInspector.action_scroll_down` | `src/inspector.rs::action_scroll_down` | Documented exception | UI: ratatui inspector instead of textual; navigation parity required; method inherits class status |
| `minisweagent.run.utilities.inspector` | method | `TrajectoryInspector.action_scroll_up` | `src/inspector.rs::action_scroll_up` | Documented exception | UI: ratatui inspector instead of textual; navigation parity required; method inherits class status |
| `minisweagent.run.utilities.inspector` | method | `TrajectoryInspector.action_open_in_jless` | `src/inspector.rs::action_open_in_jless` | Documented exception | UI: ratatui inspector instead of textual; navigation parity required; method inherits class status |
| `minisweagent.run.utilities.inspector` | method | `TrajectoryInspector.action_toggle_reasoning` | `src/inspector.rs::action_toggle_reasoning` | Documented exception | UI: ratatui inspector instead of textual; navigation parity required; method inherits class status |
| `minisweagent.run.utilities.inspector` | method | `TrajectoryInspector.action_reload` | `src/inspector.rs::action_reload` | Documented exception | UI: ratatui inspector instead of textual; navigation parity required; method inherits class status |
| `minisweagent.run.utilities.inspector` | method | `TrajectoryInspector.action_open_in_jless_all` | `src/inspector.rs::action_open_in_jless_all` | Documented exception | UI: ratatui inspector instead of textual; navigation parity required; method inherits class status |
| `minisweagent.run.utilities.inspector` | function | `main` | `bashcrab-extra inspector` | Partial | #3 |
| `minisweagent.run.utilities.mini_extra` | function | `get_docstring` | `src/bin/bashcrab_extra.rs` | Partial |  |
| `minisweagent.run.utilities.mini_extra` | function | `main` | `src/bin/bashcrab_extra.rs` | Partial | extras #3 |
| `minisweagent.utils.log` | function | `add_file_handler` | `tracing-subscriber` | Partial | via tracing |
| `minisweagent.utils.serialize` | const | `UNSET` | `src/config.rs / serialize` | Partial | benchmarks oracle |
| `minisweagent.utils.serialize` | function | `recursive_merge` | `src/config.rs::merge_with` | Partial |  |
| `minisweagent.config/README.md` | asset | `README.md` | `config/README.md or docs` | Partial |  |
| `minisweagent.config/benchmarks/programbench.yaml` | asset | `programbench.yaml` | `config/benchmarks/programbench.yaml` | Partial | verbatim mini template/config; CI should diff |
| `minisweagent.config/benchmarks/swebench.yaml` | asset | `swebench.yaml` | `config/benchmarks/swebench.yaml` | Partial | verbatim mini template/config; CI should diff |
| `minisweagent.config/benchmarks/swebench_backticks.yaml` | asset | `swebench_backticks.yaml` | `config/benchmarks/swebench_backticks.yaml` | Partial | verbatim mini template/config; CI should diff |
| `minisweagent.config/benchmarks/swebench_modal.yaml` | asset | `swebench_modal.yaml` | `config/benchmarks/swebench_modal.yaml` | Partial | verbatim mini template/config; CI should diff |
| `minisweagent.config/benchmarks/swebench_xml.yaml` | asset | `swebench_xml.yaml` | `config/benchmarks/swebench_xml.yaml` | Partial | verbatim mini template/config; CI should diff |
| `minisweagent.config/default.yaml` | asset | `default.yaml` | `config/default.yaml` | Partial | verbatim mini template/config; CI should diff |
| `minisweagent.config/inspector.tcss` | asset | `inspector.tcss` | `src/inspector.rs styles / Documented exception` | Documented exception | textual CSS → ratatui styling |
| `minisweagent.config/mini.yaml` | asset | `mini.yaml` | `config/mini.yaml` | Partial | diverges from mini; `cost_limit` is 0, not 3.0 (see PARITY.md) |
| `minisweagent.config/mini_textbased.yaml` | asset | `mini_textbased.yaml` | `config/mini_textbased.yaml` | Partial | diverges from mini; `cost_limit` is 0, not 3.0 (see PARITY.md) |

## Test oracle (`tests/` → Rust)

Every mini `test_*.py` (41 modules at v2.4.6 / `04d809c`) must have a Rust
equivalent under `tests/` (or `src/**` unit tests) **or** a Documented exception.
`scripts/check_port_map.py` also asserts this section lists all 41 paths.

Status on **integ** (`cursor/parity-integ-54c8`): stacks A+B merged. liter-llm
crate path remains **Partial** until PR **#14** rebases onto integ.

| Mini test | Rust test | Status | Notes |
|-----------|-----------|--------|-------|
| `tests/agents/test_default.py` | `tests/integration_mock.rs`, `tests/toolcall_mock.rs`, `tests/strict_template.rs` | Done | mock OpenRouter; limits/timeout/submit/format |
| `tests/agents/test_init.py` | `tests/oracle_agents.rs` | Done | DefaultAgent + InteractiveMode factory surface |
| `tests/agents/test_interactive.py` | `tests/interactive_parity.rs`, `src/agent/slash.rs`, `tests/oracle_agents.rs` | Done | slash/confirm/human/whitelist on integ |
| `tests/agents/test_multimodal.py` | `tests/oracle_models_extra.rs`, `tests/models_parity.rs` (G14) | Done | expand markers; content list I/O on integ |
| `tests/config/test_init.py` | `tests/oracle_config.rs`, `src/config.rs` | Done | merge, key=value, builtins |
| `tests/config/test_swebench_template.py` | `tests/oracle_config.rs` + swebench YAML assets | Done | |
| `tests/environments/extra/test_bubblewrap.py` | `src/env/bubblewrap.rs` tests, `tests/oracle_env_extra.rs` | Done | skips without `bwrap` binary |
| `tests/environments/extra/test_contree.py` | `src/env/contree.rs` tests, `tests/oracle_env_extra.rs` | Done | HTTP client + config; live Contree optional |
| `tests/environments/extra/test_swerex_docker.py` | `src/env/remote.rs` mock tests, `tests/oracle_env_extra.rs` | Done | HTTP remote; real DockerDeployment still D204/D371 |
| `tests/environments/extra/test_swerex_modal.py` | `src/env/remote.rs` + Modal config path | Done | HTTP remote; real ModalDeployment still D205/D372 |
| `tests/environments/test_docker.py` | `tests/e2e_docker.rs` | Done | CI e2e-docker |
| `tests/environments/test_init.py` | `tests/p0_correctness.rs` (G01) | Done | unknown class fails before exec |
| `tests/environments/test_local.py` | `tests/oracle_local_env.rs`, `src/env/local.rs` | Done | cwd/env/timeout/sentinel; `sh -c` |
| `tests/environments/test_singularity.py` | `src/env/singularity.rs` tests, `tests/oracle_env_extra.rs` | Done | skips without singularity binary |
| `tests/models/test_actions_toolcall.py` | `tests/toolcall_mock.rs`, `src/model/toolcall.rs` | Done | |
| `tests/models/test_anthropic_model_integration.py` | `tests/models_parity.rs` (G32 prefixes) | Done | anthropic/ via litellm-class / OpenRouter path |
| `tests/models/test_anthropic_utils.py` | `tests/oracle_anthropic_utils.rs`, `src/model/anthropic_utils.rs` | Done | thinking/redacted_thinking reorder |
| `tests/models/test_cache_control.py` | `src/model/cache_control.rs` tests | Done | G13 |
| `tests/models/test_content_string.py` | `tests/oracle_models_extra.rs` | Done | |
| `tests/models/test_format_error_response_persistence.py` | `tests/toolcall_mock.rs`, `tests/integration_mock.rs` | Done | |
| `tests/models/test_init.py` | `tests/oracle_models_parse.rs`, `tests/models_parity.rs` | Done | |
| `tests/models/test_litellm_model.py` | `tests/litellm_prefix_mock.rs`, `src/model/litellm.rs` (liter-llm 3.0.4) | Done | default litellm; `openrouter/<model>` → native OpenRouter; size in BENCHMARKS.md |
| `tests/models/test_litellm_textbased_model.py` | `LitellmTextbasedModel` + `ActionMode::TextBased` (#14) | Done | |
| `tests/models/test_openrouter_textbased_model.py` | `src/model/parse.rs`, `tests/integration_mock.rs` | Done | |
| `tests/models/test_portkey_model.py` | `tests/models_parity.rs` (G32), factory | Done | Portkey class + HTTP via OpenAI-compat |
| `tests/models/test_portkey_response_model.py` | `tests/responses_mock.rs` (G11) | Done | Responses API |
| `tests/models/test_test_models.py` | `src/model/test_models.rs`, wiremock | Documented exception | DeterministicModel in-crate + HTTP mock; `raise` → Fatal `TestRaise` (D413) |
| `tests/models/test_truncation_finish_reason.py` | `src/model/parse.rs` + toolcall tests | Done | |
| `tests/run/test_batch_progress.py` | `tests/oracle_batch_progress.rs`, `src/swebench/progress.rs` | Done | BatchProgress YAML + lifecycle |
| `tests/run/test_cli_integration.py` | `tests/oracle_cli.rs`, `tests/interactive_parity.rs` | Done | |
| `tests/run/test_extra_config.py` | `tests/extra_cli.rs`, `src/global_config.rs` | Done | config set/unset/setup via bashcrab-extra |
| `tests/run/test_inspector.py` | `tests/extra_cli.rs`, `src/inspector.rs` | Documented exception | UI exception: textual → ratatui; load/help covered; jless D116–D120 open |
| `tests/run/test_local.py` | `tests/integration_mock.rs`, `tests/oracle_cli.rs` | Done | |
| `tests/run/test_programbench.py` | `src/programbench/mod.rs` tests | Done | package discovery D172 may need pip programbench |
| `tests/run/test_run_hello_world.py` | `examples/hello_world.rs` | Done | G38 |
| `tests/run/test_save.py` | `tests/oracle_serialize.rs` | Done | G37 |
| `tests/run/test_swebench.py` | `tests/swebench_batch_mock.rs` | Done | fixture + wiremock batch |
| `tests/run/test_swebench_single.py` | `src/swebench/run.rs` + batch mock | Done | single runner wired |
| `tests/test_fire.py` | `(none)` | Documented exception | live paid fire; optional `live_smoke` + workflow_dispatch |
| `tests/test_init.py` | `tests/oracle_cli.rs` | Done | VERSION / --help UTF-8 |
| `tests/utils/test_serialize.py` | `tests/oracle_serialize.rs` | Done | G08/G37 |

**Test counts:** 41 mini test modules → Done=38, Partial=0, Missing=0, Documented exception=3.

## CI gate

`scripts/check_port_map.py` (or `scripts/check_port_map.sh`) must fail the build if any `PORT_MAP.md` status cell is not exactly `Done` or `Documented exception`. During the port, the gate may run in warn mode on stacked PRs until the foundation PR enables `--strict`.

## Upstream pins

| Ref | SHA | Role |
|-----|-----|------|
| tag `v2.4.6` | `a83fcae82d2a08f0ee0c688f9d137b3566c097f8` | primary port target |
| `main` | `04d809c` | follow-up delta (programbench.yaml + pre-commit as of inventory) |


## liter-llm extras (PR #14)

| Mini | bashcrab | Status |
|---|---|---|
| `LITELLM_MODEL_REGISTRY_PATH` / `litellm_model_registry` | env + `model.litellm_model_registry` | Done |
| `litellm_model_name_override` | `model.litellm_model_name_override` | Done |
| Auth hints `mini-extra config set …` | user-visible strings | Done |
| Deterministic `raise` | `DeterministicModel` → Fatal `TestRaise` | Done |
