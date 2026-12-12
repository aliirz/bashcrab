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
| Contree (G30) | — | Not intentionally different; public SDK exists — track as Missing until implemented |

## Counts (live)

| Status | Count |
|--------|------:|
| Done | G01–G11, G12–G14, G18, G32–G35 (see table) |
| Partial | G15–G17, G19, G25, G31, G36–G37 |
| Missing / in flight | G20–G24, G26–G29, G30, G38, BENCHMARKS |
| Intentionally different | GitHub issue mode, visual `-v` only |

## P0 — correctness in claimed behaviour

| ID | Item | Status |
|----|------|--------|
| G01 | Unknown `environment_class` must fail before model/host exec | **Done** |
| G02 | Model/API failures abort (no infinite loop); 401/403/404 fatal | **Done** |
| G03 | `handle_uncaught_exception` / fatal template errors | **Done** |
| G04 | Non-TTY confirm refuses; `run` warns as unattended yolo | **Done** |
| G05 | `action_regex` always DOTALL; clear error on unsupported dialect | **Done** |
| G06 | `api_key` never serialised into trajectories | **Done** |
| G07 | Cost tracking default enforces; `MSWEA_COST_TRACKING`; token prices | **Done** |
| G08 | Recursive YAML merge + `key=value` `-c` overlays | **Done** |
| G09 | Interleaved stdout/stderr; timeout partial; `sh -c`; execute overrides | **Done** |

## P1 — core mini parity

| ID | Item | Status |
|----|------|--------|
| G10 | Native tool-calling (v2 **DEFAULT**) | **Done** (`openrouter` / `ActionMode::ToolCalling`; `openrouter_textbased` kept) |
| G11 | Responses API model classes | **Done** (`openrouter_response` / `litellm_response` / `portkey_response`; POST `/responses`, `BASH_TOOL_RESPONSE_API`, `function_call`→actions with `call_id`, observations `function_call_output`, `incomplete`+`max_output_tokens`→`length`, `format_message` `{type:message,role,content:[{type:input_text,text}]}`) |
| G12 | Full provider message round-trip | **Done** (`MessageContent` string|blocks; `to_api_value` strips `extra`; Anthropic thinking reorder before send) |
| G13 | Prompt-cache control | **Done** (`set_cache_control` + Claude auto-default) |
| G14 | Multimodal content | **Done** (`multimodal_regex` → OpenAI content parts; empty disables; wired in `format_message` / prepare / observations) |
| G15 | Config resolution & builtins | **Partial** (key=value + layered) |
| G16 | CLI flag parity | **Partial** |
| G17 | Global config / `.env` / MSWEA_* | **Partial** (`MSWEA_COST_TRACKING`, retry env) |
| G18 | Global model stats | **Done** |
| G19 | Interactive-agent parity (human/whitelist/Ctrl-C) | **Partial** |
| G20 | SWE-bench batch | **Missing** |
| G21 | Dataset loading without Python `datasets` | **Missing** |
| G22 | swebench-single | **Missing** |
| G23 | Trajectory inspector | **Missing** |
| G24 | `mini-extra` dispatcher | **Missing** |
| G25 | Port mini tests as oracle | **Partial** (P0 + models wiremock/unit) |

## P2 / P3

| ID | Item | Status |
|----|------|--------|
| G26 | ProgramBench | **Missing** |
| G27 | Singularity | **Missing** |
| G28 | Bubblewrap | **Missing** |
| G29 | SWE-ReX Docker/Modal | **Missing** |
| G30 | ConTree | **Missing** (implementable via public contree-sdk — not intentionally different) |
| G31 | Docker/env config wiring | **Partial** |
| G32 | Portkey / Requesty / provider-prefix routing | **Done** (`portkey`+`portkey_response`, `requesty`, LiteLLM-style prefixes `anthropic/`/`openai/`/`gemini/`/`deepseek/`/`hosted_vllm/` pass through) |
| G33 | Roulette / Interleaving / Deterministic | **Done** (`model_class` deterministic / roulette / interleaving) |
| G34 | Retry env / exponential backoff | **Done** (`MSWEA_MODEL_RETRY_STOP_AFTER_ATTEMPT` default 10; 4s–60s exponential; abort 400/401/403/404/422; retry only 408/429/5xx+transport — aligned with live #10) |
| G35 | StrictUndefined | **Done** |
| G36–G37 | Template vars / traj save merge | **Partial** |
| G38 | Docs/examples | **Partial** (`examples/hello_world.rs`) |

## PR merge order (Ali merges — agents do not merge)

1. **#6** `parity-p0` — G01–G09 — CI green https://github.com/aliirz/bashcrab/actions/runs/48951099655
2. **#7** `parity-toolcall` — G10 — CI green https://github.com/aliirz/bashcrab/actions/runs/48951535816
3. **#9** `parity-agent` — G13/G14 helpers, G18, G35, G36–G37 — stacks on #7
4. **parity-models** — G11–G12 finish, G14 e2e, G32–G34 — stacks on agent / #9
5. **#5** `parity-swebench` — G20–G22, G21, G26–G31 (incl. Contree) — rebase after #6/#7
6. **#3** `parity-extras` — G15–G19, G23–G24 — rebase after #6/#7
7. **parity-benchmarks** — G25 remainder, G38, BENCHMARKS.md
8. **#2** `parity-audit` — superseded living doc; fold/close when ready

## Benchmarks

See `BENCHMARKS.md` (added when G-benchmarks PR lands).
