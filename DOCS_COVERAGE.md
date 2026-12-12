# Docs coverage — D001–D470

Source: exhaustive page-by-page check of https://mini-swe-agent.com/latest/ (50 sitemap pages + v2 release notes).

Baseline (union of open PRs #2–#13, pre-integ): **Covered 326 · Partial 70 · Missing 31 · Unverified 25**.

Integration branch: `cursor/parity-integ-54c8` — single linear line consolidating stacks A (#3/#5) and B (#6–#12) + #13.

## Status on integ (living)

| Bucket | Baseline | Integ estimate | Notes |
|--------|---------:|---------------:|-------|
| Covered | 326 | ~400+ | + D436/D278/D210/D443/D444 + owned Unverified |
| Partial | 70 | **0** required leftovers | D030/D385 closed as Done (see below); D258 remains Documented exception |
| Missing | 31 | **0** | **D258** → Documented exception (no Rust `config_class`) |
| Unverified | 25 | ~0 owned | Owned Unverified closed via `tests/docs_owned_parity.rs` |

### Test oracle (`PORT_MAP.md` § Test oracle — 41 mini modules)

| Status | Count |
|--------|------:|
| Done | **39** |
| Partial | **0** |
| Missing | **0** |
| Documented exception | **2** (inspector UI, live fire) |

### Closed / improved on this integ head

- **D269** default `model_class` → litellm (OpenRouter still via class / `openrouter/<model>`)
- **D074 / D106 / D435** `bashcrab-extra` + `bashcrab-e`; all five subcommands
- **D024** `last_mini_run.traj.json`
- **D095 / D096** trajectory `*_type` / `mini_version` = mini paths / `2.4.6`
- **D177** ProgramBench git identity mini-swe-agent / mini-swe-agent@proton.me
- **D333** local `sh -c` (not bash -lc)
- **D348** container `minisweagent-<8hex>`
- **D051** Waiting for the LM spinner line
- **D055 / D060 / D061 / D062 / D064 / D065** finish/confirm prompt texts + slash at finish
- **D285 / D387 / D396 / D402 / D409** auth hints with `mini-extra config set …`
- **D325 / D326** message headers `mini-swe-agent (step N, $X)` / capitalized roles
- **D208 / D375** unknown env/model `(resolved to …)`
- **D399 / D287** OpenRouter / cost ignore_errors wording
- **D408** Requesty/OpenRouter HTTP-Referer / X-Title = mini-swe-agent
- **D243** uncaught exception → save traj + re-raise
- **D383 / D462 / G12** FormatError keeps assistant + full response
- Exit codes 0/2/3/4/5 mapped from exit_status
- **D147** swebench/programbench write `minisweagent.log` + `Logging to '…'`
- **D150** batch Ctrl-C: `Cancelling all pending jobs. Press ^C again to exit immediately.`
- **D165** rich-like progress: Overall Progress ($cost) MofN eta + exit-status table
- **D137** shuffle = CPython `random.seed(42); random.shuffle` (MT19937 oracle tests)
- **D131** empty `-c` → builtin `benchmarks/swebench.yaml`
- **D004** `podman` → DockerEnvironment(executable=podman); `apptainer` → SingularityEnvironment(executable=apptainer)
- **D172** programbench discovery via `pip install programbench` / `load_all_instances` → cache JSON
- **D369** contree import credentials from config or `$DOCKER_USERNAME`/`$DOCKER_PASSWORD` / `$CONTREE_IMPORT_*`
- **D204 / D370 / D371** real `SwerexDockerEnvironment` (DockerDeployment-shaped `docker run` + swerex-remote + kill 10s)
- **D205 / D307 / D372 / D373** real `SwerexModalEnvironment` (ModalDeployment config defaults, Python bridge or `base_url`, **stop 10s**)
- **D413** DeterministicModel `{"raise":"FormatError"}` → `AgentFlowError::Format` (`src/model/test_models.rs`)
- **D187 / D281 / D282 / D380** `LITELLM_MODEL_REGISTRY_PATH` + `model.litellm_model_registry` register if file exists (`src/model/cost_registry.rs` / liter-llm)

### Closed on integ (extras / inspector / prompts)

- **D073 / D432** `interactive_history.txt` FileHistory + Esc-then-Enter multiline toolbar / Ctrl+R / arrows (`src/prompt_user.rs`)
- **D074 / D081 / D084** exact mini setup help + env-keys note + finish string; **D074** `bashcrab-e` alias
- **D111** `Error: Path '…' does not exist`
- **D116–D120** jless on `e` / `E` + brew-install notify; title `Trajectory i/n - name - Step s/n`
- **D125 / D193** `MSWEA_INSPECTOR_STYLE_PATH` (+ default `config/inspector.tcss`)
- **D428** `Building agent config from specs: …`
- **D436** all five `bashcrab-extra` / `bashcrab-e` subcommands; **unknown top-level prints docstring list** (mini-extra)
- **D210** `agent_class` short names + mini import paths (`resolve_agent_class`)
- **D254 / D265 / D278** LitellmModel construction; default litellm; `model_kwargs.api_base` / `custom_llm_provider` as routing (not body)
- **D393 / D420 / D465** responses finish_reason mapping; global call-limit predicate; format_error templates expose `actions`
- **D059** `execute_actions` finally retains completed outputs; tool-call formatters pad unexecuted actions, text formatters omit them
- **D072** `Switched to {mode} mode.` on slash mode change
- **D075** bare `bashcrab-extra config` prints help (`no_args_is_help`)
- **D122** inspector loads list or `{messages:…}` traj
- **D123** load error → `Error loading {name}: …`, keep running
- **D183** env vars beat `.env` (`load_global_dotenv` no override)
- **D326 / D330** capitalized roles + `Rule()` before each step
- **D331** rejection `interrupt_type` = `UserRejection`
- **D426** human commands → observation role `user`
- **D433** `-c` help: *If you set this option, the default config file will not be used.*

### Closed this tip (were leftovers)

| IDs | Resolution |
|-----|------------|
| D030 | **Done** — Ctrl+R/Ctrl+S incremental search matches prompt_toolkit emacs bindings behind mini `PromptSession` (`src/minisweagent/agents/utils/prompt_user.py`): live preview, repeat commits the hit, Enter/Esc accept without submitting, Ctrl+G/Ctrl+C abort. Prompts are `I-search backward:` / `I-search:` (`src/prompt_user.rs`) |
| D385 | **Done** — cost order matches mini `LitellmModel._calculate_cost` (`litellm.cost_calculator.completion_cost` + `cost <= 0` error): explicit token prices, then registered litellm price-table JSON overriding the built-in catalog (`register_model`), then `liter_llm::cost`. No invented fallback prices (`src/model/litellm.rs`, `src/model/cost_registry.rs`) |

### Documented exceptions

| IDs | Reason |
|-----|--------|
| D258 | Python `config_class=` injectable subclass on agent/model/env `__init__` — **no Rust equivalent**; typed `*Config` structs + YAML/JSON/`-c` overlays. See `PORT_MAP.md` row `minisweagent.*.config_class`. |

### Unverified → checked on this tip

Oracle / code-path checks for previously Unverified IDs (docs inventory text not checked in-repo; verified against mini behaviour used by adjacent D-rows):

| ID | Check |
|----|--------|
| D059 | tool-call placeholders / text omission for unexecuted actions (`docs_owned_parity`, `cli_review_probe.py`) |
| D072 | `Switched to yolo/human mode.` (`docs_owned_parity`) |
| D075 | bare `config` help (`docs_owned_parity`) |
| D122 / D123 | list/dict traj load + `Error loading …` (`docs_owned_parity`) |
| D151 | `preds.json` roundtrip (`swebench::run::tests::preds_roundtrip`) |
| D154 | `exit_statuses_*.yaml` with `instances_by_exit_status` (`BatchProgress` test) |
| D166 | progress cost field `$0.00` / `add_cost` in rich-like overall line |
| D181 | ProgramBench git identity exact (`programbench::tests::git_identity_matches_mini`) |
| D183 | env vars beat `.env` (`docs_owned_parity`) |
| D326 / D330 / D331 / D426 / D433 | roles/Rule/UserRejection/human user/`-c` help (`docs_owned_parity`) |
| D351 | container name prefix `minisweagent-` (D348 closed; docker env naming) |
| D363 | `MSWEA_SINGULARITY_EXECUTABLE` / apptainer alias wiring |
| D368 | Contree interpreter default `bash -c` + token/env resolution tests |
| D210 / D278 / D393 / D420 / D436 / D465 | agent import paths; api_base kwargs; finish_reason; call limit; unknown extra cmd list; actions in templates (`docs_owned_parity`) |
| D443 / D444 | hello_world LitellmModel + model prompt `"What model do you want to use?"` + default.yaml agent section |

Acceptance rule unchanged: automated test asserting mini’s exact behaviour (binary name may differ; interface strings match mini).


## December CLI parity follow-up (Ali's audit)

This follow-up compares against `04d809ceab9df28f9adaed044884180159172930`.
Earlier “Done” counts above are historical; the follow-up tests and CI evidence
must be consulted before treating the remaining partials as closed.

- D258: runtime Rust `ConfigProvider<C>` now supplies construction/defaults,
  validation, template fields and serialization overrides. Agent constructors
  and model/environment adapters use the same contract. See
  [config-provider examples](docs/CONFIG_PROVIDERS.md) and `tests/config_provider.rs`.
  Python class loading is not supported; runtime-selected Rust implementations are.
- D428/D433: the import-time banner precedes help. Mini does **not** build an agent
  config when showing `--help`; the building-config line belongs to actual runs.
- D166: `Step {n:3d} (${cost:.2f})` is benchmark progress, not the interactive header.
- D396/D398/D409 and the model-side D287/D376 strings are owned by the model PR.
  No `src/model` files are changed by the CLI follow-up.

### Model review checklist (mini `04d809c`, liter-llm `3.0.4`)

| Behavior | Evidence |
|---|---|
| OpenAI-prefixed 400/401/403/422: request model, attempt count, exception class, message, trajectory and process exit | Local comparison of both real CLIs against the same localhost provider; Rust regression in `tests/litellm_prefix_mock.rs`. `stop_after_attempt(2)` means two requests, not three. |
| D398 cost failure and token charging | The same probe compares the complete unmapped-model RuntimeError and known-model cost; `d385_token_only_cost_matches_catalog_prices` also checks the legacy direct DeepSeek price. |
| D287 native OpenRouter missing usage | `openrouter_missing_usage_cost_message_matches_mini` asserts the full error, including `Usage {}`. |
| Model-side installed-command hints (D376/D396/D409) | `tests/model_review_regressions.rs` covers three LiteLLM classes, three OpenRouter classes, Requesty, and both Portkey constructors. The no-default-model hint is a separate CLI error. |
| Null/empty content, no choices and submit | The model probe compares all saved messages, including the rejected provider reply and per-turn costs. Only timestamps, traceback bodies and the installed command name are normalized. |
| Interrupt during provider request; model-raised interrupt | Model probe: SIGINT saves only system/user and exits 130 for DefaultAgent. `d037_repeated_interruptions_resume_and_preserve_prior_outputs` injects model exceptions for InteractiveAgent. |
| Non-TTY warning and completion | `tests/completion_cli.rs` checks the non-TTY warning and Bash install. A local comparison against mini checked all five show variants and Bash/Zsh/Fish installs in temporary homes; PowerShell profile writes were not exercised. |

These are fixture-scoped results, not blanket provider certification. `tests/litellm_prefix_mock.rs` exercises custom routes; those mocks do not certify every native provider endpoint. Live-provider smoke and the post-merge integration run are separate gates.
