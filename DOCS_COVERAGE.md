# Docs coverage — D001–D470

Source: exhaustive page-by-page check of https://mini-swe-agent.com/latest/ (50 sitemap pages + v2 release notes).

Baseline (union of open PRs #2–#13, pre-integ): **Covered 326 · Partial 70 · Missing 31 · Unverified 25**.

Integration branch: `cursor/parity-integ-54c8` — single linear line consolidating stacks A (#3/#5) and B (#6–#12) + #13.

## Status on integ (living)

| Bucket | Baseline | Integ estimate | Notes |
|--------|---------:|---------------:|-------|
| Covered | 326 | ~365+ | + history/Esc+Enter, jless, style path, setup strings, Building agent config specs |
| Partial | 70 | ~40 | Remaining: swerex deploy, liter-llm price table, rich swebench progress, shuffle LCG vs Python |
| Missing | 31 | ~10 | Remaining: LITELLM_MODEL_REGISTRY_PATH, Modal deployment start/stop, raise test action |
| Unverified | 25 | ~12 | Several verified via tests (D072, D183, D243, D383/D462, D452 path); rest need explicit oracle cases |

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
- **D177** ProgramBench git identity mini-swe-agent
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

### Closed on integ (extras / inspector / prompts — this push)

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
| D147, D150, D165 | swebench per-run `minisweagent.log`, Ctrl-C cancel text, rich ETA table |
| D187, D281–D282, D380, D385 | liter-llm registry file + cost calculator price table |
| D205, D307, D371–D373, D204, D370 | real DockerDeployment / ModalDeployment (not HTTP-only remote) |
| D413 | DeterministicModel `raise` action skipped in Rust |
| D137 | shuffle uses LCG not Python `random` — order differs |
| D258 | custom config_class extension N/A in Rust (documented exception candidate) |
| D172 | programbench package discovery needs pip programbench / JSONL fallback |

Acceptance rule unchanged: automated test asserting mini’s exact behaviour (binary name may differ; interface strings match mini).
