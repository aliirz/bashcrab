# Test oracle — mini-swe-agent → bashcrab (G25)

Maps mini-swe-agent `tests/` modules (v2.4.6 / `main` `04d809c`) to bashcrab
equivalents. Status: **Ported** · **Partial** · **N/A**.

Coverage tracked via CI `coverage` job (`cargo llvm-cov`); this table is the
behavioural oracle, not line %.

## Summary

| Mini module | Files | Ported | Partial | N/A |
|-------------|------:|-------:|--------:|----:|
| `tests/agents` | 4 | 2 | 1 | 1 |
| `tests/config` | 2 | 2 | 0 | 0 |
| `tests/environments` | 4 (+extra) | 2 | 1 | 3 |
| `tests/models` | 14 | 4 | 2 | 8 |
| `tests/run` | 10 | 1 | 2 | 7 |
| `tests/utils` | 1 | 1 | 0 | 0 |
| root (`test_init`, `test_fire`) | 2 | 0 | 0 | 2 |

## agents/

| Mini test | bashcrab | Status | Notes |
|-----------|----------|--------|-------|
| `test_default.py` (completion, limits, timeout, wall time, empty actions, format errors) | `tests/integration_mock.rs`, `tests/toolcall_mock.rs`, `tests/strict_template.rs` | **Ported** | Mock OpenRouter; deterministic fences / toolcalls |
| `test_interactive.py` (human/confirm/whitelist/Ctrl-C) | TUI + `PlainUi` + `AgentConfig.whitelist_actions` | **Partial** | Whitelist regex + modes wired; full Textual UI N/A |
| `test_init.py` | `src/agent` construction via `DefaultAgent::new` | **Ported** | Factory mapping differs (no dynamic import) |
| `test_multimodal.py` | `src/model/multimodal.rs` | **N/A** | G14 still Partial — expand helper only |

## config/

| Mini test | bashcrab | Status | Notes |
|-----------|----------|--------|-------|
| `test_init.py` (builtins, merge, key=value) | `src/config.rs` unit tests + `tests/oracle_config.rs` | **Ported** | `recursive_merge_yaml`, `from_key_value_spec`, layered load |
| `test_swebench_template.py` | `tests/oracle_config.rs` (instance template renders) | **Ported** | Builtin templates; full SWE-bench YAML awaits G20 |

## environments/

| Mini test | bashcrab | Status | Notes |
|-----------|----------|--------|-------|
| `test_local.py` | `src/env/local.rs` + `tests/oracle_local_env.rs` | **Ported** | echo, stdout/stderr interleave, timeout partial, sentinel |
| `test_docker.py` | `tests/e2e_docker.rs` | **Ported** | CI `e2e-docker` job |
| `test_init.py` | `src/main.rs` `build_env` + G01 | **Partial** | unknown class fails; class aliases subset |
| `test_singularity.py` | — | **N/A** | G27 Missing |
| `extra/test_bubblewrap.py` | — | **N/A** | G28 Missing |
| `extra/test_contree.py` | — | **N/A** | G30 Missing (public SDK) |
| `extra/test_swerex_*.py` | — | **N/A** | G29 Missing |

## models/

| Mini test | bashcrab | Status | Notes |
|-----------|----------|--------|-------|
| `test_actions_toolcall.py` | `src/model/toolcall.rs`, `tests/toolcall_mock.rs` | **Ported** | |
| `test_openrouter_textbased_model.py` / parse | `src/model/parse.rs` + oracle | **Ported** | fence parse, DOTALL (G05) |
| `test_format_error_response_persistence.py` | integration mocks | **Partial** | format path covered; full persistence matrix thinner |
| `test_truncation_finish_reason.py` | `parse.rs` length finish_reason | **Ported** | |
| `test_cache_control.py` | `src/model/cache_control.rs` | **Ported** | G13 |
| `test_content_string.py` / multimodal | `multimodal.rs` | **Partial** | G14 |
| `test_litellm_*`, `test_portkey_*`, `test_anthropic_*` | — | **N/A** | OpenRouter-native; other providers G32–G34 |
| `test_test_models.py` (DeterministicModel) | wiremock fixtures | **N/A** | Use HTTP mock instead of in-process deterministic model |
| `test_init.py` | `ActionMode::from_model_class` | **Ported** | subset of class names |

## run/

| Mini test | bashcrab | Status | Notes |
|-----------|----------|--------|-------|
| `test_save.py` / trajectory shape | `tests/oracle_serialize.rs`, `assert_mini_trajectory` | **Ported** | `mini-swe-agent-1.1`, `*_type` keys |
| `test_cli_integration.py` | `assert_cmd` in `p0_correctness` | **Partial** | subset of CLI flags (G16) |
| `test_run_hello_world.py` | `examples/hello_world.rs` | **Partial** | example + docs; live API optional |
| `test_local.py` | `bashcrab run` path | **Partial** | |
| `test_inspector.py` | — | **N/A** | G23 Missing |
| `test_swebench*.py`, `test_programbench.py`, `test_batch_progress.py` | — | **N/A** | G20–G22, G26 Missing |
| `test_extra_config.py` | — | **N/A** | G24 Missing |

## utils/

| Mini test | bashcrab | Status | Notes |
|-----------|----------|--------|-------|
| `test_serialize.py` (`recursive_merge`) | `recursive_merge_yaml` + traj `deep_merge_json` + `oracle_serialize.rs` | **Ported** | JSON deep-merge for traj extras (G37); YAML for config (G08) |

## Root

| Mini test | bashcrab | Status | Notes |
|-----------|----------|--------|-------|
| `test_init.py` / `test_fire.py` | — | **N/A** | Python packaging / Fire CLI |

## How to extend

1. Prefer a failing Rust test that names the mini file in a comment (`// oracle: tests/…`).
2. Mark **N/A** only with a concrete reason (Missing gap ID or intentional difference).
3. Update the summary counts when adding rows.
