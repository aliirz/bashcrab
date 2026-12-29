# bashcrab ↔ mini-swe-agent feature parity

Audit against [mini-swe-agent](https://github.com/SWE-agent/mini-swe-agent) **v2.4.6**
(`main` `04d809c`) and docs at [mini-swe-agent.com/latest](https://mini-swe-agent.com/latest/).

Status: **Done** · **Partial** · **Missing** · **Intentionally different**

Gap IDs **G01–G38** match Ali’s static parity analysis. This document is updated as PRs land.

## Intentionally different (mini v2 removals)

| Item | Status | Notes |
|------|--------|-------|
| GitHub issue run script | **Intentionally different** | Removed in mini v2 — do not implement |
| Visual UI (`-v`) | **Intentionally different** | Removed in mini v2 — Ledger TUI is the interactive surface |
| Default cost limit | **Intentionally different** | mini defaults `cost_limit` to 3.0. bashcrab defaults to 0 (no limit) in `src/config.rs`, `mini.yaml` and `mini_textbased.yaml`. An explicit limit behaves as in mini. `scripts/cli_parity_probe.py` checks both defaults, then compares full trajectories with the same explicit limit. Benchmark configs keep their limits. |
| Contree (G30) | — | Not intentionally different; public SDK exists — track as Missing until implemented |

## Counts (live)

| Status | Count |
|--------|------:|
| Done | G01–G14, G18, G25 (oracle table), G32–G38 + BENCHMARKS (union of models+#12) + liter-llm |
| Partial | G15–G17, G19, G31 (extras #3 has Done claims — pending integ verify) |
| Missing / in flight | G20–G24, G26–G30 (swebench #5 — pending integ); docs D001–D470 gaps |
| Intentionally different | GitHub issue mode, visual `-v`, default cost limit |
| Integration | **`cursor/parity-integ-54c8`** — single linear line for stacks A+B |

## P0 — correctness in claimed behaviour

| ID | Item | Status |
|----|------|--------|
| G01 | Unknown `environment_class` must fail before model/host exec | **Done** |
| G02 | Model/API failures abort (no infinite loop); 401/403/404 fatal | **Done** |
| G03 | `handle_uncaught_exception` / fatal template errors | **Done** |
| G04 | Non-TTY confirm refuses; `run` warns as unattended yolo | **Done** |
| G05 | `action_regex` always DOTALL; clear error on unsupported dialect | **Done** |
| G06 | `api_key` never serialised into trajectories | **Done** |
| G07 | Cost tracking default enforces; `MSWEA_COST_TRACKING`; token prices | **Done for tested chat paths** — `scripts/cli_parity_probe.py` compares full trajectories against mini on a custom `openai/gpt-4o` endpoint, with both token-only usage and an explicit provider `usage.cost`. |
| G08 | Recursive YAML merge + `key=value` `-c` overlays | **Done** |
| G09 | Interleaved stdout/stderr; timeout partial; `sh -c`; execute overrides | **Done** |

## P1 — core mini parity

| ID | Item | Status |
|----|------|--------|
| G10 | Native tool-calling (v2 **DEFAULT**) | **Done** (default `litellm` / `ActionMode::ToolCalling`; `litellm_textbased` / `openrouter_textbased` kept) |
| G11 | Responses API model classes | **Done** (`openrouter_response` / `litellm_response` via liter-llm / `portkey_response`; POST `/responses`, `BASH_TOOL_RESPONSE_API`, `function_call`→actions with `call_id`, observations `function_call_output`, `incomplete`+`max_output_tokens`→`length`, `format_message` `{type:message,role,content:[{type:input_text,text}]}`) |
| G12 | Full provider message round-trip | **Done** (`MessageContent` string|blocks; `to_api_value` strips `extra`; Anthropic thinking reorder before send) |
| G13 | Prompt-cache control | **Done** (`set_cache_control` + Claude auto-default) |
| G14 | Multimodal content | **Done** (`multimodal_regex` → OpenAI content parts; empty disables; wired in `format_message` / prepare / observations) |
| G15 | Config resolution & builtins | **Partial** (key=value + layered) |
| G16 | CLI flag parity | **Partial** |
| G17 | Global config / `.env` / MSWEA_* | **Partial** (`MSWEA_COST_TRACKING`, retry env) |
| G18 | Global model stats | **Done** |
| G19 | Interactive-agent parity (human/whitelist/Ctrl-C) | **Partial** (whitelist + modes wired; human REPL thinner) |
| G20 | SWE-bench batch | **Missing** |
| G21 | Dataset loading without Python `datasets` | **Missing** |
| G22 | swebench-single | **Missing** |
| G23 | Trajectory inspector | **Missing** |
| G24 | `mini-extra` dispatcher | **Missing** |
| G25 | Port mini tests as oracle | **Done** — [`TEST_ORACLE.md`](TEST_ORACLE.md) + `tests/oracle_*.rs` (expand Partials→Done on integ) |

## P2 / P3

| ID | Item | Status |
|----|------|--------|
| G26 | ProgramBench | **Missing** |
| G27 | Singularity | **Missing** |
| G28 | Bubblewrap | **Missing** |
| G29 | SWE-ReX Docker/Modal | **Missing** |
| G30 | ConTree | **Missing** (implementable via public contree-sdk — not intentionally different) |
| G31 | Docker/env config wiring | **Partial** |
| G32 | Portkey / Requesty / provider-prefix routing | **Done** (`portkey`+`portkey_response`, `requesty`; default **`litellm`** via liter-llm 3.0.4; prefixes `anthropic/`/`openai/`/`gemini/`/`deepseek/` routed by liter-llm; `openrouter/<model>` → native OpenRouter; `LITELLM_MODEL_REGISTRY_PATH` / `litellm_model_name_override`) |
| G33 | Roulette / Interleaving / Deterministic | **Done** (`model_class` deterministic / roulette / interleaving) |
| G34 | Retry env / exponential backoff | **Done** (`MSWEA_MODEL_RETRY_STOP_AFTER_ATTEMPT` default 10; 4s–60s exponential; 400 retried, 401/404/context-window abort; OpenAI liter-llm uses the SDK's inner `max_retries=2` for 429/5xx, while native OpenRouter and other providers keep outer retries only; retry warning matches tenacity's `before_sleep_log` text) |
| G35 | StrictUndefined | **Done** |
| G36 | Extra template vars; mode / whitelist / confirm_exit; macOS uname | **Done** |
| G37 | Trajectory save deep-merge; exception_str/traceback; save on early error | **Done** |
| G38 | Docs/examples | **Done** — `examples/hello_world.rs`, `docs/cookbook.md` |

### Trajectory `info.config.*_type` naming (G37)

Mini writes `agent_type` / `model_type` / `environment_type` under `info.config`.
bashcrab matches (`bashcrab::agent::DefaultAgent`,
`bashcrab::model::OpenRouterModel` | `OpenRouterTextbasedModel`,
`bashcrab::env::LocalEnvironment` | `DockerEnvironment`). `api_key` never
serialised (G06).

## PR merge order (Ali merges — agents do not merge)

**Preferred (single line):** merge **`cursor/parity-integ-54c8`** only (absorbs below). Do not merge diverging stack tips separately once integ is green.

Historical stack (for reference / cherry-picks):
1. **#13** `parity-portmap` — PORT_MAP + CI gate
2. **#6** `parity-p0` — G01–G09
3. **#10** `parity-live` — live OpenRouter fixes (on #6)
4. **#7** `parity-toolcall` — G10
5. **#9** `parity-agent` — G13/G14/G18/G35–G37
6. **#11** `parity-models` — G11–G12/G32–G34
6b. **#14** `parity-liter` — liter-llm 3.0.4 Litellm* (rebased onto integ #15)
7. **#12** `parity-benchmarks` — G25/G38/BENCHMARKS
8. **#3** `parity-extras` — G15–G19/G23–G24 (resolve `sh -c`, not `bash -lc`)
9. **#5** `parity-swebench` — G20–G22/G26–G31
10. **#2** `parity-audit` — fold/close when ready

## Benchmarks

See [`BENCHMARKS.md`](BENCHMARKS.md). Headline (measurement VM): bashcrab `--help`
**~2 ms** median vs mini **~252 ms**; mock per-step **~1.55 ms**; release binary
**~7.56 MiB** before liter-llm; **~22.4 MiB** after liter-llm 3.0.4 (~+15.5 MiB).

## liter-llm (litellm* rows)

| Mini | Status |
|------|--------|
| Default `model_class` = litellm | **Done** (empty → `LitellmModel`; `openrouter/<model>` → native OpenRouter) |
| `LitellmModel` / textbased / response | **Done** (`src/model/litellm.rs`, liter-llm 3.0.4) |
| Cost via cost_calculator | **Done** (`usage_cost` / `completion_cost`; registered price table overrides the catalog; no fallback map; `cost <= 0` errors) |
| `LITELLM_MODEL_REGISTRY_PATH` / `litellm_model_registry` | **Done** |
| `litellm_model_name_override` | **Done** |
| Auth hints `mini-extra config set …` | **Done** (user-visible strings) |
| Deterministic `raise` test action | **Done** |
| hello_world uses LitellmModel | **Done** |

## CI checks

| Check | Required? |
|-------|-----------|
| `cargo fmt --check` | **Yes** |
| `cargo clippy --all-targets -- -D warnings` | **Yes** |
| Unit / mock / fixture tests | **Yes** |
| Docker e2e | **Yes** (workflow) |
| Live OpenRouter smoke | **Optional** |
| Coverage artifact | **Optional** |
| Regenerate BENCHMARKS.md | **Optional** / docs |
