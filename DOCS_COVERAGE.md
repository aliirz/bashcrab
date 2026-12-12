# Docs coverage — D001–D470

Source: exhaustive page-by-page check of https://mini-swe-agent.com/latest/ (50 sitemap pages + v2 release notes).

Baseline (union of open PRs #2–#13, pre-integ): **Covered 326 · Partial 70 · Missing 31 · Unverified 25**.

Integration branch: `cursor/parity-integ-54c8` — single linear line consolidating stacks A (#3/#5) and B (#6–#12) + #13.

## Status on integ (living)

| Bucket | Baseline | Integ estimate | Notes |
|--------|---------:|---------------:|-------|
| Covered | 326 | ~380+ | + history/Esc+Enter, jless, style path, setup strings, Building specs, swebench log/Ctrl-C/shuffle/progress, swerex deploy, podman/apptainer |
| Partial | 70 | ~25 | Remaining: liter-llm price table (#14); Ctrl+R polish optional |
| Missing | 31 | ~5 | Remaining: LITELLM_MODEL_REGISTRY_PATH (#14), raise test action |
| Unverified | 25 | ~8 | Several verified via tests; see below |

### Test oracle (`PORT_MAP.md` § Test oracle — 41 mini modules)

| Status | Count |
|--------|------:|
| Done | **36** |
| Partial | **2** (`test_litellm_*` — **blocked on #14**) |
| Missing | **0** |
| Documented exception | **3** (DeterministicModel/raise, inspector UI, live fire) |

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

### Closed on integ (extras / inspector / prompts)

- **D073 / D432** `interactive_history.txt` FileHistory + Esc-then-Enter multiline toolbar / Ctrl+R / arrows (`src/prompt_user.rs`)
- **D074 / D081 / D084** exact mini setup help + env-keys note + finish string; **D074** `bashcrab-e` alias
- **D111** `Error: Path '…' does not exist`
- **D116–D120** jless on `e` / `E` + brew-install notify; title `Trajectory i/n - name - Step s/n`
- **D125 / D193** `MSWEA_INSPECTOR_STYLE_PATH` (+ default `config/inspector.tcss`)
- **D428** `Building agent config from specs: …`
- **D436** all five `bashcrab-extra` / `bashcrab-e` subcommands (verified)

### Still open (concrete reasons)

| IDs | Why still open |
|-----|----------------|
| D030 | Ctrl+R search UX is basic reverse-i-search (works; polish optional) |
| D187, D281–D282, D380, D385 | liter-llm registry file + cost calculator price table (#14) |
| D413 | DeterministicModel `raise` action skipped in Rust |
| D258 | custom config_class extension N/A in Rust (documented exception candidate) |

### Unverified → checked on this tip

Oracle / code-path checks for previously Unverified IDs (docs inventory text not checked in-repo; verified against mini behaviour used by adjacent D-rows):

| ID | Check |
|----|--------|
| D151 | `preds.json` roundtrip (`swebench::run::tests::preds_roundtrip`) |
| D154 | `exit_statuses_*.yaml` with `instances_by_exit_status` (`BatchProgress` test) |
| D166 | progress cost field `$0.00` / `add_cost` in rich-like overall line |
| D181 | ProgramBench git identity exact (`programbench::tests::git_identity_matches_mini`) |
| D351 | container name prefix `minisweagent-` (D348 closed; docker env naming) |
| D363 | `MSWEA_SINGULARITY_EXECUTABLE` / apptainer alias wiring |
| D368 | Contree interpreter default `bash -c` + token/env resolution tests |

Acceptance rule unchanged: automated test asserting mini’s exact behaviour (binary name may differ; interface strings match mini).
