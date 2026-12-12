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
| Done | 14 (G01–G10, G13 partial→Done path, G18, G35; see table) |
| Partial | G12, G14, G15–G17, G19, G25, G31, G36–G37 |
| Missing / in flight | G11, G20–G24, G26–G29, G32–G34, G38, BENCHMARKS |
| Intentionally different | GitHub issue mode, visual `-v` only |
| G30 Contree | **In progress** — uses public [`contree-sdk`](https://github.com/nebius/contree-sdk) / [contree.dev](https://contree.dev); not proprietary-closed. Implement against SDK protocol (or document blocked only if API unreachable). |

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
| G12 | Full provider message round-trip | **Partial** (`rest` + Anthropic thinking reorder; content still string — list-of-blocks in flight) |
| G13 | Prompt-cache control | **Done** (`set_cache_control` + Claude auto-default) |
| G14 | Multimodal content | **Partial** (expand helper + config wired; Message.content list I/O pending) |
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
| G25 | Port mini tests as oracle | **Partial** (P0 tests added) |

## P2 / P3

| ID | Item | Status |
|----|------|--------|
| G26 | ProgramBench | **Missing** |
| G27 | Singularity | **Missing** |
| G28 | Bubblewrap | **Missing** |
| G29 | SWE-ReX Docker/Modal | **Missing** |
| G30 | ConTree | **Missing** (implementable via public contree-sdk — not intentionally different) |
| G31 | Docker/env config wiring | **Partial** |
| G32–G34 | Extra models / meta / retry | **Missing** (models PR in flight) |
| G35 | StrictUndefined | **Done** |
| G36–G37 | Template vars / traj save merge | **Partial** |
| G38 | Docs/examples | **Partial** (`examples/hello_world.rs`) |

## PR merge order (Ali merges — agents do not merge)

1. **#6** `parity-p0` — G01–G09 — CI green https://github.com/aliirz/bashcrab/actions/runs/48951099655
2. **#7** `parity-toolcall` — G10 — CI green https://github.com/aliirz/bashcrab/actions/runs/48951535816
3. **parity-agent** — G13/G14/G18/G35/G36–G37 (this branch) — stacks on #7
4. **parity-models** — G11–G12 finish, G32–G34 — stacks on toolcall/agent
5. **#5** `parity-swebench` — G20–G22, G21, G26–G31 (incl. Contree) — rebase after #6/#7
6. **#3** `parity-extras` — G15–G19, G23–G24 — rebase after #6/#7
7. **parity-benchmarks** — G25 remainder, G38, BENCHMARKS.md
8. **#2** `parity-audit` — superseded living doc; fold/close when ready

## Benchmarks

See `BENCHMARKS.md` (added when G-benchmarks PR lands).
