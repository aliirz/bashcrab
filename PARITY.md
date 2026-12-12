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
| Contree (G30) | **Intentionally different** (pending decision) | Niche; may stay N/A with rationale |

## Counts (live)

| Status | Count |
|--------|------:|
| Done | 10 (G01–G09, G10) |
| Partial | G12, G15–G17, G19, G25, G31 |
| Missing | G11, G13–G14, G18, G20–G24, G26–G29, G32–G38 |
| Intentionally different | GitHub issue, `-v`, G30 (likely N/A) |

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
| G11 | Responses API model classes | **Missing** |
| G12 | Full provider message round-trip | **Partial** (assistant `rest` keeps tool_calls/reasoning; content still string) |
| G13 | Prompt-cache control | **Missing** |
| G14 | Multimodal content | **Missing** |
| G15 | Config resolution & builtins | **Partial** (key=value + layered) |
| G16 | CLI flag parity | **Partial** |
| G17 | Global config / `.env` / MSWEA_* | **Partial** (`MSWEA_COST_TRACKING`, retry env) |
| G18 | Global model stats | **Missing** |
| G19 | Interactive-agent parity (human/whitelist/Ctrl-C) | **Partial** |
| G20 | SWE-bench batch | **Missing** |
| G21 | Dataset loading without Python `datasets` | **Missing** |
| G22 | swebench-single | **Missing** |
| G23 | Trajectory inspector | **Missing** |
| G24 | `mini-extra` dispatcher | **Missing** |
| G25 | Port mini tests as oracle | **Partial** (P0 tests added) |

## P2 / P3

| ID | Item | Status |
|----|------|--------|
| G26 | ProgramBench | **Missing** |
| G27 | Singularity | **Missing** |
| G28 | Bubblewrap | **Missing** |
| G29 | SWE-ReX Docker/Modal | **Missing** |
| G30 | ConTree | **Intentionally different** (likely N/A) |
| G31 | Docker/env config wiring | **Partial** |
| G32–G38 | Extra models, retry, StrictUndefined, traj API, docs | **Missing** / **Partial** |

## PR merge order

1. **parity-p0** (#6) — G01–G09 → `main` first — CI green: https://github.com/aliirz/bashcrab/actions/runs/48951099655
2. **parity-toolcall** — G10 (+ G12 partial) — stacks on p0 / main after #6
3. **parity-envs / swebench** (#5) — G20–G22, G27–G31 — rebase after #6
4. **parity-extras** (#3) — G15–G19, G23–G24 (no GitHub issue) — rebase after #6
5. **parity-audit** (#2) — living PARITY.md (superseded content folded into later PRs)
6. **parity-models / responses** — G11–G14, G32–G34
7. **parity-benchmarks** — BENCHMARKS.md + G25 remainder

## Benchmarks

See `BENCHMARKS.md` (added when G-benchmarks PR lands).
