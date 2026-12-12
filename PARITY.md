# bashcrab ↔ mini-swe-agent feature parity

Audit against [mini-swe-agent](https://github.com/SWE-agent/mini-swe-agent) **v2.4.6**
and docs at [mini-swe-agent.com/latest](https://mini-swe-agent.com/latest/).
Status values: **done** · **partial** · **missing** · **n/a** (intentionally different).

> Updated as parity work lands. Merge order for implementation PRs is at the bottom.

## Summary

| Area | mini | bashcrab (start of parity work) | Target |
|------|------|----------------------------------|--------|
| Core agent loop (bash, linear history, sentinel) | yes | **done** | done |
| Textbased fences | yes (`mini_textbased`) | **done** | done |
| Tool-calling (default v2) | yes | **missing** | done |
| Models / providers | litellm + openrouter + portkey + requesty + test | OpenRouter/OpenAI-compat only | full |
| Environments | local, docker, singularity, bwrap, swerex_*, contree | local, docker | local/docker/singularity/bwrap + remote HTTP |
| SWE-bench batch / single | `mini-extra swebench{,-single}` | stub `batch.rs` | done |
| ProgramBench | `mini-extra programbench` | **partial** (JSONL stub) | done |
| Inspector | Textual TUI | **done** (`bashcrab-extra inspect`) | ratatui TUI |
| Config global `.env` | `mini-extra config` | **done** | done |
| Interactive modes | human / confirm / yolo | confirm / step / yolo / human | full |
| GlobalModelStats | yes | **done** | done |
| Benchmarks vs mini | n/a | **missing** | BENCHMARKS.md |

---

## 1. CLI entry points

| mini | bashcrab | Status | Notes |
|------|----------|--------|-------|
| `mini` / `mini-swe-agent` | `bashcrab` | **partial** | Class flags + `-c` resolution (G15/G16); model registry still on toolcall/models PRs |
| `mini run` (implicit) | `bashcrab run -t` | **done** | Non-interactive |
| `mini-extra` / `mini-e` | `bashcrab-extra` | **done** | Subcommand dispatcher (G24) |
| `mini-extra config {setup,set,unset,edit}` | `bashcrab[-extra] config …` | **done** | Global `.env` + `bashcrab config` alias (G17) |
| `mini-extra inspect` / `i` / `inspector` | `bashcrab-extra inspect` | **done** | Trajectory browser (ratatui) (G23) |
| `mini-extra swebench` | `bashcrab-extra swebench` | **missing** | Batch |
| `mini-extra swebench-single` | `bashcrab-extra swebench-single` | **missing** | Single instance |
| `mini-extra programbench` | `bashcrab-extra programbench` | **partial** | JSONL dry-run / `--execute` stub |
| GitHub issue URL → task | — | **n/a** | mini v2 removed `github_issue`; intentionally not re-added |
| `hello_world.py` | n/a | **n/a** | Doc/example only in mini |

### `mini` flags ↔ `bashcrab`

| Flag | mini | bashcrab | Status |
|------|------|----------|--------|
| `-t` / `--task` | yes | yes | **done** |
| `-m` / `--model` | yes | yes | **done** |
| `-c` / `--config` (multi, merge) | yes + `key=value`; default `mini.yaml` / `MSWEA_MINI_CONFIG_PATH`; explicit `-c` skips implicit default | yes + path/`MSWEA_CONFIG_DIR`/builtins + `key=value` JSON; default **mini.yaml** | **done** (G15) |
| `-o` / `--output` | yes (default `last_mini_run.traj.json` under global config dir) | yes (same default path under bashcrab global config dir) | **done** |
| `-y` / `--yolo` | yes | yes | **done** |
| `-l` / `--cost-limit` | yes | yes | **done** |
| `--step-limit` | via config | CLI flag | **done** (bashcrab extra) |
| `--exit-immediately` | yes | yes | **done** |
| `--model-class` | yes | **done** (validated; full registry on models PR) | G16 |
| `--agent-class` | yes | **done** (`default` \| `interactive`) | G16 |
| `--environment-class` | yes | **done** (validated) | G16 |
| `--env` / `--image` | via config | yes | **done** (bashcrab convenience) |
| `--no-tui` | n/a (rich CLI) | yes | **n/a** / Ledger-specific |
| `--base-url` | via model kwargs | yes | **done** |
| First-run `config setup` | yes | **done** | |
| Multiline task prompt | yes | blank-line terminated | **done** |

---

## 2. Agents

| Feature | mini | bashcrab | Status |
|---------|------|----------|--------|
| `DefaultAgent` loop | yes | yes | **done** |
| `InteractiveAgent` (human/confirm/yolo) | yes | Ledger + PlainUi | **done** — human mode in PlainUi + Ledger |
| Slash commands `/y` `/c` `/u` `/h` `/m` | yes | PlainUi: Already-in-mode re-prompt, `/y` approve+switch, `/u`→human exact msg, `/h` mini help; Ledger keys | **done** (G19) |
| Confirm Enter approve / reject text / `/u` | yes | Exact mini reject + SwitchToHuman (no double-wrap); destructive typed-`y` on top | **done** (G19) |
| `whitelist_actions` | yes | `re.match` start-anchored in confirm path | **done** (G19) |
| Ctrl-C interrupt → slash handler + Temporary interruption | yes | PlainUi slash/mode → `Temporary interruption caught.` / `Interrupted by user: …` | **done** (G19) |
| Global config dir print + last traj there | yes (`last_mini_run.traj.json`) | `Loading global config from '…'`; saves `last_mini_run.traj.json` under global config dir | **done** (G15/G19) |
| Default mode confirm (TUI + run) | yes | confirm unless `-y`; `run` no longer forces yolo | **done** (G19) |
| `confirm_exit` | yes | yes | **done** |
| Step / cost / wall-time limits | yes | yes | **done** |
| Limit re-prompt on exceed | yes | PlainUi exact mini prompts; Ledger LimitDecision | **done** (PlainUi) / Ledger UI **n/a** |
| Format-error retry budget | yes | yes | **done** |
| Trajectory save each step | yes | yes | **done** |
| ProgressTrackingAgent (batch) | yes | **missing** | |
| Tool-call observations (`tool` role / tool_call_id) | yes (v2 default) | text observation only | **missing** |

---

## 3. Models

| mini class / feature | bashcrab | Status |
|----------------------|----------|--------|
| Model registry `get_model` / aliases | none | **missing** |
| `LitellmModel` (tool-call default) | — | **missing** → implement as OpenAI-compat + Anthropic/Gemini natives |
| `LitellmTextbasedModel` | OpenRouter textbased | **partial** |
| `LitellmResponseModel` (Responses API) | **missing** | lower priority; document if deferred |
| `OpenRouterModel` (toolcall) | **missing** | |
| `OpenRouterTextbasedModel` | **done** (current default) | |
| `OpenRouterResponseModel` | **missing** | |
| `PortkeyModel` / `PortkeyResponseAPIModel` | **missing** | |
| `RequestyModel` | **missing** | |
| Native Anthropic Messages + `set_cache_control` | via litellm + utils | **missing** → native HTTP |
| Native Gemini | via litellm | **missing** → native HTTP |
| OpenAI-compatible generic | via litellm / openrouter | **partial** (OpenRouter client) |
| `DeterministicModel` / toolcall test models | **missing** | |
| `RouletteModel` (extra) | **missing** | optional |
| Cost tracking `default` / `ignore_errors` | ignore_errors default | **partial** |
| `GLOBAL_MODEL_STATS` + env limits | **done** (`MSWEA_GLOBAL_*_LIMIT`, exact error string) | G18 |
| `set_cache_control: default_end` | **missing** | |
| Multimodal content expansion | **missing** | optional / later |
| Model name from `MSWEA_MODEL_NAME` | **done** (+ `No default model set…` error) | G17 |

---

## 4. Environments

| mini | bashcrab | Status | CI plan |
|------|----------|--------|---------|
| `LocalEnvironment` | yes | **done** | unit + e2e |
| `DockerEnvironment` | yes | **done** | e2e docker job |
| `SingularityEnvironment` | **missing** | | mock + skip-if-missing binary |
| `BubblewrapEnvironment` | **missing** | | Linux CI if `bwrap` present, else mock |
| `SwerexDockerEnvironment` | **missing** | → `RemoteEnvironment` HTTP API (SWE-ReX-shaped) | mock server in CI |
| `SwerexModalEnvironment` | **missing** | → same remote client + docs | mock |
| `ContreeEnvironment` | **missing** | deferred (niche); note in leftovers | — |

---

## 5. Run scripts / batch

### SWE-bench (`mini-extra swebench`)

| Feature | Status |
|---------|--------|
| Datasets: lite / verified / full / multimodal / multilingual / smith / rebench / `_test` / path | **missing** |
| Custom JSON/JSONL instances | **missing** |
| `--slice` / `--filter` / `--shuffle` | **missing** |
| `-w` workers (tokio) | **missing** |
| Per-instance Docker image `swebench/sweb.eval…` naming | **missing** |
| `preds.json` mini format | **missing** |
| Per-instance `.traj.json` | **missing** |
| Resume / skip-existing (`--redo-existing`) | **missing** |
| Live progress display | **missing** |
| `swebench-single` (`-i` instance) | **missing** |
| CI proof with mock model + tiny fixture set | **missing** |

### ProgramBench

| Feature | Status |
|---------|--------|
| Batch runner + config | **partial** (`bashcrab-extra programbench` JSONL stub) |

---

## 6. Config / utilities

| Feature | mini | bashcrab | Status |
|---------|------|----------|--------|
| Builtin YAML configs | `mini.yaml`, `mini_textbased.yaml`, `default.yaml`, benchmarks/* | embedded + `config/` (same stems) | **done** (G15) |
| Recursive merge + `key=value` overlays | yes | JSON-decoded; empty key rejected; UTF-8 | **done** (G15) |
| Global `.env` + setup (no override real env on load) | yes | **done** | G17 |
| Trajectory format `mini-swe-agent-1.1` | yes | **done** | |
| Inspector TUI | Textual | **done** (ratatui) | G23 |
| Serialize / UNSET merge semantics | yes | partial | **partial** |

### Gap IDs (this PR)

| ID | Item | Status |
|----|------|--------|
| G15 | Config resolution (`-c` path / `MSWEA_CONFIG_DIR` / builtins / overlays); default **mini.yaml** / `MSWEA_MINI_CONFIG_PATH`; explicit `-c` skips implicit mini; traj under global config dir | **done** |
| G16 | Class flags + multiline task + unknown YAML reject | **done** |
| G17 | Global config dir / `.env` / `bashcrab config` / first-run / no-default-model text; startup prints global config dir | **done** |
| G18 | `GlobalModelStats` + exact limit error + concurrent test | **done** |
| G19 | Human `User command:` format; slash `/y`/`/c`/`/u`/`/h`/`/m` + Already-in-mode; confirm Enter/reject/`/u`; whitelist `re.match`; Ctrl-C Temporary interruption; default confirm for TUI+run; destructive typed-`y` kept | **done** |
| G23 | Inspector | **done** |
| G24 | `bashcrab-extra` | **done** |

---

## 7. Interactive / Ledger TUI

| mini interactive | Ledger / bashcrab | Status |
|------------------|-------------------|--------|
| Mode confirm / yolo / human | confirm / yolo / step / human | **done** |
| Cost & step limit prompts | PlainUi mini-exact + Ledger LimitDecision | **done** |
| Exit confirm | yes | **done** |
| Risk classification (bashcrab extra) | Ledger risk | **done** (beyond mini) |
| Visual UI (`-v` / Cockpit) | mini v2 removed | **n/a** | Intentionally different — Ledger only; no visual/`-v` UI |
| Pause | UI flag only | **partial** |

---

## 8. Performance / benchmarks

| Item | Status |
|------|--------|
| Reproducible suite vs mini (same mock server) | **missing** |
| Startup time, per-step overhead, peak RSS, batch throughput, binary size | **missing** |
| `BENCHMARKS.md` + README numbers | **missing** |
| Hot-path optimisations if not clearly faster | TBD after measure |

---

## Implementation PR merge order

1. **parity-audit** — this document (`PARITY.md`)
2. **parity-models** — registry, OpenAI-compat, Anthropic, Gemini, Portkey, Requesty, deterministic; cost + cache_control; `mini.yaml` / `mini_textbased.yaml`
3. **parity-toolcall** — native tool-calling agent path (v2 default) selectable by config; keep textbased
4. **parity-envs** — singularity, bubblewrap, remote (SWE-ReX-shaped HTTP); tests/mocks
5. **parity-swebench** — `bashcrab-extra swebench` / `swebench-single`, preds.json, progress, CI mock fixture
6. **parity-extras** — G15–G19 + G23/G24 (no github / no `-v` — n/a)
7. **parity-interactive** — folded into extras (G19); remaining polish only if any
8. **parity-benchmarks** — harness vs mini, `BENCHMARKS.md`, README; optimise if needed

Each PR must keep CI green (fmt, clippy `-D warnings`, MSRV 1.89, existing tests unweakened).

## Leftovers / deferred (document if still open after PRs)

| Item | Reason |
|------|--------|
| Contree environment | Niche optional dep; low demand vs singularity/bwrap/remote |
| OpenAI Responses API model variant | Overlap with chat tool-calling; add if users need `/v1/responses` |
| Roulette model | Research novelty, not core harness |
| Full multimodal image inputs | Requires broader message content model; track separately |
| Exact Textual inspector chrome | Ledger/ratatui equivalent is the intentional UX |
| GitHub issue run script | Removed in mini v2; do not reintroduce |
| Visual UI (`-v`) | Removed in mini v2; Ledger-only is intentional |
