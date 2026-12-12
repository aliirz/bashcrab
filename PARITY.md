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
| Environments | local, docker, singularity, bwrap, swerex_*, contree | local, docker, singularity, bwrap, remote HTTP | local/docker/singularity/bwrap + remote HTTP |
| SWE-bench batch / single | `mini-extra swebench{,-single}` | **done** (`bashcrab-extra`) | done |
| ProgramBench | `mini-extra programbench` | **done** (`bashcrab-extra programbench`) | done |
| Inspector | Textual TUI | **missing** | Ledger-based TUI |
| Config global `.env` | `mini-extra config` | **missing** | done |
| Interactive modes | human / confirm / yolo | confirm / step / yolo (Ledger) | full |
| Benchmarks vs mini | n/a | **missing** | BENCHMARKS.md |

---

## 1. CLI entry points

| mini | bashcrab | Status | Notes |
|------|----------|--------|-------|
| `mini` / `mini-swe-agent` | `bashcrab` | **partial** | Interactive + flags; missing `--model-class`, `--agent-class`, `--environment-class`; config specs are paths only (no `key=value` overlays) |
| `mini run` (implicit) | `bashcrab run -t` | **done** | Non-interactive |
| `mini-extra` / `mini-e` | `bashcrab-extra` | **partial** | `swebench` / `swebench-single` / `programbench` shipped; config/inspect pending |
| `mini-extra config {setup,set,unset}` | `bashcrab-extra config …` | **missing** | Global `~/.config/bashcrab/.env` (or `BASHCRAB_GLOBAL_CONFIG_DIR`) |
| `mini-extra inspect` / `i` / `inspector` | `bashcrab-extra inspect` | **missing** | Trajectory browser |
| `mini-extra swebench` | `bashcrab-extra swebench` | **done** | Batch |
| `mini-extra swebench-single` | `bashcrab-extra swebench-single` | **done** | Single instance |
| `mini-extra programbench` | `bashcrab-extra programbench` | **done** | Batch ProgramBench (G26) |
| GitHub issue URL → task | `bashcrab-extra github` | **missing** | Intentionally deferred (only intentional gap with `-v`) |
| `hello_world.py` | n/a | **n/a** | Doc/example only in mini |

### `mini` flags ↔ `bashcrab`

| Flag | mini | bashcrab | Status |
|------|------|----------|--------|
| `-t` / `--task` | yes | yes | **done** |
| `-m` / `--model` | yes | yes | **done** |
| `-c` / `--config` (multi, merge) | yes + `key=value` | paths only | **partial** |
| `-o` / `--output` | yes (default last run traj) | yes | **partial** (no default global last-run path) |
| `-y` / `--yolo` | yes | yes | **done** |
| `-l` / `--cost-limit` | yes | yes | **done** |
| `--step-limit` | via config | CLI flag | **done** (bashcrab extra) |
| `--exit-immediately` | yes | yes | **done** |
| `--model-class` | yes | **missing** | |
| `--agent-class` | yes | **missing** | |
| `--environment-class` | yes | **missing** | |
| `--env` / `--image` | via config | yes | **done** (bashcrab convenience) |
| `--no-tui` | n/a (rich CLI) | yes | **n/a** / Ledger-specific |
| `--base-url` | via model kwargs | yes | **done** |
| First-run `config setup` | yes | **missing** | |
| Multiline task prompt | yes | single-line | **partial** |

---

## 2. Agents

| Feature | mini | bashcrab | Status |
|---------|------|----------|--------|
| `DefaultAgent` loop | yes | yes | **done** |
| `InteractiveAgent` (human/confirm/yolo) | yes | Ledger + PlainUi | **partial** — no true `human` mode (user types bash); step mode UI-only |
| Slash commands `/y` `/c` `/u` `/h` | yes | Ledger keys (y/n/e/…) | **partial** — different UX, same jobs except human |
| `whitelist_actions` | yes | config only, unused | **missing** |
| `confirm_exit` | yes | yes | **done** |
| Step / cost / wall-time limits | yes | yes | **done** |
| Limit re-prompt on exceed | yes | Ledger LimitDecision | **partial** |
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
| `GLOBAL_MODEL_STATS` + env limits | **missing** | |
| `set_cache_control: default_end` | **missing** | |
| Multimodal content expansion | **missing** | optional / later |
| Model name from `MSWEA_MODEL_NAME` | `BASHCRAB_MODEL` / `MSWEA_MODEL` | **partial** |

---

## 4. Environments

| mini | bashcrab | Status | CI plan |
|------|----------|--------|---------|
| `LocalEnvironment` | yes | **done** | unit + e2e |
| `DockerEnvironment` | yes | **done** | e2e docker job |
| `SingularityEnvironment` | yes | **done** | skip-if-missing binary |
| `BubblewrapEnvironment` | yes | **done** | skip-if-missing `bwrap` |
| `SwerexDockerEnvironment` | → `RemoteEnvironment` | **done** | SWE-ReX-shaped HTTP; wiremock CI |
| `SwerexModalEnvironment` | → same remote client | **done** | alias to remote |
| `ContreeEnvironment` | — | **missing / blocked-with-evidence** (G30) | Needs Nebius Contree hosted API (`contree-sdk`); see leftovers |

---

## 5. Run scripts / batch

### SWE-bench (`mini-extra swebench`)

| Feature | Status |
|---------|--------|
| Datasets: lite / verified / full / multimodal / multilingual / smith / rebench / `_test` / path | **done** (G21: `DATASET_MAPPING` + HF datasets-server / hub parquet fallback + offline cache; local dir/jsonl/parquet; no Python `datasets`) |
| Custom JSON/JSONL/parquet/dir instances | **done** |
| `--slice` / `--filter` / `--shuffle` | **done** |
| `-w` workers (tokio) | **done** |
| Per-instance Docker image `swebench/sweb.eval…` naming | **done** |
| `preds.json` mini format | **done** (G20) |
| Per-instance `.traj.json` | **done** (G20) |
| Resume / skip-existing (`--redo-existing`) | **done** (G20) |
| Live progress display | **done** (stderr + `exit_statuses_*.yaml`) |
| `swebench-single` (`-i` instance) | **done** (G22; `--model-class` / `--agent-class` flags) |
| CI proof with mock model + tiny fixture set | **done** |

### ProgramBench (`bashcrab-extra programbench`, G26)

| Feature | Status |
|---------|--------|
| Batch runner + `config/benchmarks/programbench.yaml` | **done** |
| Image `{image_name}:task_cleanroom_v6`, `--network none`, wall_time 21600 | **done** |
| `submission.tar.gz` + traj with `raw_output` stripped | **done** |
| Instance discovery (no Python `programbench` pkg) | **done** — `--instances` / `$BASHCRAB_PROGRAMBENCH_INSTANCES` / cache JSON; documented in `src/programbench/mod.rs` |
| Eval layout compatible with `programbench eval` | **done** (`<out>/<id>/submission.tar.gz` + traj) |

### Environment execute API / Docker YAML (G31)

| Feature | Status |
|---------|--------|
| `Environment::execute(&Action, cwd, timeout)` | **done** |
| YAML → docker: `container_timeout`, `pull_timeout`, `interpreter`, `executable`, `run_args`, `forward_env`, `cwd`, `env`, `timeout` | **done** |

---

## 6. Config / utilities

| Feature | mini | bashcrab | Status |
|---------|------|----------|--------|
| Builtin YAML configs | `mini.yaml`, `mini_textbased.yaml`, `default.yaml`, benchmarks/* | `config/default.yaml` (textbased) | **partial** |
| Recursive merge + `key=value` overlays | yes | path merge only | **partial** |
| Global `.env` + setup | yes | **missing** | |
| Trajectory format `mini-swe-agent-1.1` | yes | **done** | |
| Inspector TUI | Textual | **missing** | |
| Serialize / UNSET merge semantics | yes | partial | **partial** |

---

## 7. Interactive / Ledger TUI

| mini interactive | Ledger / bashcrab | Status |
|------------------|-------------------|--------|
| Mode confirm / yolo / human | confirm / yolo / step | **partial** (add human) |
| Cost & step limit prompts | LimitDecision | **partial** |
| Exit confirm | yes | **done** |
| Risk classification (bashcrab extra) | Ledger risk | **done** (beyond mini) |
| Cockpit view | planned stub | **missing** / optional |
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
6. **parity-extras** — inspector, config setup/set/unset, github issue mode, programbench
7. **parity-interactive** — human mode, class flags, key=value `-c`, whitelist_actions, multiline task
8. **parity-benchmarks** — harness vs mini, `BENCHMARKS.md`, README; optimise if needed

Each PR must keep CI green (fmt, clippy `-D warnings`, MSRV 1.89, existing tests unweakened).

## Leftovers / deferred (document if still open after PRs)

| Item | Reason |
|------|--------|
| Contree environment (G30) | **Missing / blocked-with-evidence** — mini `environments/extra/contree.py` imports `contree_sdk.ContreeSync` + `ContreeConfig` and talks to the Nebius Contree hosted sandbox API (`https://contree.dev`, client OpenAPI package `contree-client` on PyPI, docs at `docs.tokenfactory.nebius.com/sandboxes`). There is no local Contree daemon analogous to Docker; a Rust client would still require Contree cloud credentials and that proprietary service. Not “intentionally different” — only GitHub issue mode and `-v` are intentional gaps. Use docker / singularity / bwrap / remote instead. |
| OpenAI Responses API model variant | Overlap with chat tool-calling; add if users need `/v1/responses` |
| Roulette model | Research novelty, not core harness |
| Full multimodal image inputs | Requires broader message content model; track separately |
| Exact Textual inspector chrome | Ledger/ratatui equivalent is the intentional UX |
