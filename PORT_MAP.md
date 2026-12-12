# bashcrab ↔ mini-swe-agent v2.4.6 port map

Module-level port tracker for the **100% Rust port**. Status: **Done** · **Partial** · **Todo**.

Scope of PR `cursor/parity-swebench-54c8` (envs + SWE-bench + ProgramBench + Contree).
Other areas (models, toolcall, extras, interactive) live on sibling PRs.

Convention: config **keys**, **defaults**, and user-facing **strings** must match mini.
Rust crate paths in `environment_type` use `bashcrab::env::*` (language-native); class names match mini.

| mini module | bashcrab | Status | Verified |
|-------------|----------|--------|----------|
| `environments/local.py` | `src/env/local.rs` | **Done** | defaults: `cwd=""`, `timeout=30`; `execute(action, cwd, timeout)` |
| `environments/docker.py` | `src/env/docker.rs` | **Done** | `cwd="/"`, `timeout=30`, `run_args=["--rm"]`, `container_timeout="2h"`, `pull_timeout=120`, `interpreter=["bash","-lc"]`, `$MSWEA_DOCKER_EXECUTABLE` |
| `environments/singularity.py` | `src/env/singularity.rs` | **Done** | `sandbox_build_retries=3`, `global_args=["--quiet"]`, `exec_args=["--contain","--cleanenv","--fakeroot"]`, `$MSWEA_SINGULARITY_EXECUTABLE` |
| `environments/extra/bubblewrap.py` | `src/env/bubblewrap.rs` | **Done** | wrapper_args identical to mini; `$MSWEA_BUBBLEWRAP_EXECUTABLE` |
| `environments/extra/swerex_docker.py` | `src/env/remote.rs` (`swerex_docker` alias) | **Done** | SWE-ReX HTTP surface; aliases `remote` / `swerex_docker` / `swerex_modal` |
| `environments/extra/swerex_modal.py` | `src/env/remote.rs` (`swerex_modal` alias) | **Done** | same remote client (no Modal deployer in-process) |
| `environments/extra/contree.py` | `src/env/contree.rs` | **Done** | Contree OpenAPI HTTP; config keys match mini ContreeEnvironmentConfig + ContreeConfig (`base_url`/`token`/`url`/`project`); wiremock CI |
| `run/benchmarks/swebench.py` | `src/swebench/run.rs` + `bashcrab-extra swebench` | **Done** | flags, preds.json, traj, resume, progress YAML |
| `run/benchmarks/swebench_single.py` | `src/swebench/run.rs` + `bashcrab-extra swebench-single` | **Done** | `-i` / `--model-class` / `--agent-class` |
| dataset load (`datasets.load_dataset`) | `src/swebench/dataset.rs` | **Done** | `DATASET_MAPPING` identical; HF datasets-server + hub parquet/arrow (Rust stand-in for pyproject `datasets`); local dir/jsonl/parquet + offline cache |
| `run/benchmarks/programbench.py` | `src/programbench/mod.rs` + `bashcrab-extra programbench` | **Done** | `_IMAGE_TAG=task_cleanroom_v6`, wall 21600, `--network none`, `submission.tar.gz`, strip `raw_output`, git identity strings match mini, eval layout |
| `config/benchmarks/programbench.yaml` | `config/benchmarks/programbench.yaml` | **Done** | copied from mini v2.4.6 |
| `config/benchmarks/swebench.yaml` | (via layered `-c`) | **Done** | uses mini-compatible env/agent keys |

## Contree (G30) config keys

| Key | mini default | bashcrab |
|-----|--------------|----------|
| `contree_config` | `ContreeConfig` | `ContreeConfig` (`base_url`/`url`, `token`, `project`, …) |
| `image` | required | required |
| `image_tag` | `None` | `Option` |
| `cwd` | `"/"` | `"/"` |
| `cwd_auto_create` | `True` | `true` |
| `env` | `{}` | `{}` |
| `forward_env` | `[]` | `[]` |
| `interpreter` | `["bash","-c"]` | `["bash","-c"]` |
| `timeout` | `100` | `100` |
| `import_username` / `import_password` | `None` | `Option` |

## ProgramBench (G26) strings

| String | Value |
|--------|-------|
| image tag | `task_cleanroom_v6` |
| git user.name | `mini-swe-agent` |
| git user.email | `mini-swe-agent@proton.me` |
| submission path | `<out>/<id>/submission.tar.gz` |
| wall_time_limit_seconds | `21600` |

## Intentionally different (Ali)

| Item | Note |
|------|------|
| GitHub issue mode | not a first-class mini-extra subcommand; deferred |
| `-v` / version UX | Ledger / clap versioning |

Upstream pin: [mini-swe-agent v2.4.6](https://github.com/SWE-agent/mini-swe-agent/tree/v2.4.6).
