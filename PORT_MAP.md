# PORT_MAP — mini-swe-agent → bashcrab

File/behaviour map for the **100% Rust port**. Status: **Done** · **Partial** · **Missing** · **n/a**.

UI may differ (Ledger TUI, risk line, typed-`y` destructive gate) but interactive
semantics must match upstream `InteractiveAgent` / `run/mini.py` / docs.

Upstream pin: mini-swe-agent **v2.4.6**.

## Interactive agent (`agents/interactive.py`)

| Upstream | bashcrab | Status | Verified |
|----------|----------|--------|----------|
| `InteractiveAgentConfig.mode` default `confirm` | `AgentConfig.mode` / YAML `mode: confirm` | **Done** | default mini.yaml + `InteractiveMode::default` |
| Modes `human` / `confirm` / `yolo` | same (+ Ledger `step` extra) | **Done** | `slash` + PlainUi; step is UI-only extra |
| `_MODE_COMMANDS_MAPPING` `/u` `/c` `/y` | `agent::slash::MODE_SLASHES` | **Done** | unit tests |
| `_prompt_and_handle_slash_commands` Already-in-mode / Switched messages | `handle_slash_line` | **Done** | `Already in X mode.` / `Switched to X mode.` |
| `/h` help text | `help_text` | **Done** | matches mini wording |
| `/m` multiline | PlainUi `read_multiline_body` | **Done** | confirm / human / interrupt / finish |
| Human `User command: \n```bash\n…\n```` | `human_command_content` | **Done** | exact string |
| `_should_ask_confirmation` = confirm ∧ ¬whitelist `re.match` | `should_ask_confirmation` + `whitelist_matches` | **Done** | yolo never asks (typed-`y` is UI extra) |
| `_ask_confirmation_or_interrupt` batch once; `""`\|`/y` approve; `/u` human; else reject | batch confirm in `execute_actions`; `SwitchToHuman` / `rejection_message` | **Done** | no double-wrap |
| Reject content exact | `rejection_message` | **Done** | |
| `/u` content exact `Commands not executed. Switching to human mode` | `SWITCH_HUMAN_MESSAGE` | **Done** | |
| Ctrl-C → slash prompt; empty/mode → `Temporary interruption caught.` | `finalize_interrupt_note` + PlainUi interrupt | **Done** | |
| `Interrupted by user: …` | `interrupted_by_user` | **Done** | |
| LimitsExceeded prompt + `New step/cost limit:` | PlainUi `on_limits_exceeded` | **Done** | non-TTY → stop |
| `_check_for_new_task_or_submit` + `/u` → `Switched to human mode.` | PlainUi finish + `SwitchToHuman` | **Done** | |
| Typed-`y` / risk line | Ledger + PlainUi destructive gate | **n/a** (bashcrab extra on top) | Enter does not approve destructive |

## CLI (`run/mini.py` + docs/usage/mini.md)

| Upstream | bashcrab | Status | Verified |
|----------|----------|--------|----------|
| `-t` / `--task` | same | **Done** | `--help` test |
| `-c` / `--config` multi + `key=value`; default `mini.yaml` / `MSWEA_MINI_CONFIG_PATH`; explicit `-c` skips implicit default | `AppConfig::default_for_cli` / `load_from_specs` | **Done** | unit + interactive_parity |
| Bare name e.g. `mini.yaml` | `get_config_path` builtins / `MSWEA_CONFIG_DIR` | **Done** | |
| `-m` / `--model` → `MSWEA_MODEL_NAME` | `resolve_model_name` | **Done** | |
| `-y` / `--yolo` | same; default mode confirm for TUI + `run` | **Done** | |
| Multiline task prompt | `read_multiline_task` | **Done** | |
| Default traj `global_config_dir / last_mini_run.traj.json` | same filename under bashcrab global config dir | **Done** | |
| Startup prints global config path | `Loading global config from '…'` (`MSWEA_SILENT_STARTUP`) | **Done** | |
| `mini.yaml` templates (system/instance/observation/format_error + env + mode + cost_limit 3) | `config/mini.yaml` embed | **Done** | `builtin_mini_matches_upstream_shape` |

## Module map (this PR’s surface)

| Upstream path | Rust path | Status |
|---------------|-----------|--------|
| `minisweagent/agents/interactive.py` | `src/agent/{mod,hooks,slash,interactive}.rs` | **Done** |
| `minisweagent/run/mini.py` | `src/main.rs` | **Done** |
| `minisweagent/config/mini.yaml` | `config/mini.yaml` | **Done** |
| `minisweagent/__init__.py` (global config print/load) | `src/global_config.rs` + startup in `main.rs` | **Done** |

## Residual (out of interactive scope / other PRs)

| Item | Status |
|------|--------|
| Tool-calling default agent path (G10) | **Missing** (separate PR) |
| Model registry / multi-provider | **Missing** / **Partial** |
| SWE-bench batch runners | **Missing** |
| Ledger keybindings vs rich CLI prompts | **n/a** (UI) |
