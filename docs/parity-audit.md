# Parity audit — issue #29

Read-only source audit plus **synthetic, loopback-only runtime probes** against
mini-swe-agent v2.4.6 (`main` @ `04d809c`). No real provider keys, local secrets,
or paid API calls were used. Oracle sources/tests were inspected from the
corresponding mini-swe-agent v2.4.6 checkout.

Status meanings:

- **Verified** — runtime test in this repo exercises the behaviour.
- **Verified (synthetic)** — runtime test exercises the bashcrab path against a
  loopback mock/PTY. Some rows also have a separate loopback probe of the pinned
  mini source/SDK; no real service is contacted.
- **Unresolved** — no certification; an issue-ready repro is included below.

## Bullet map

| Issue #29 bullet | Status | Evidence / exact gap |
|---|---|---|
| OpenRouter / Requesty / Portkey classes: 401 wording, provider cost, `openrouter_textbased`, `portkey_response` | **Verified (synthetic)** | `tests/model_review_regressions.rs::auth_hints_follow_model_class_for_chat_text_and_responses` covers OpenRouter chat/textbased/response 401 wording. `requesty_failure_class_message_and_attempt_count_match_mini` covers Requesty 401/429/400/missing-cost. `openrouter_textbased_runtime_uses_provider_cost_and_omits_tools` covers fenced parsing, provider `usage.cost`, and no `tools`. `portkey_chat_and_responses_runtime_headers_and_cost` covers Portkey/Portkey-Response headers, actions, and `usage.cost`. `portkey_http_errors_match_sdk_classes_messages_and_retries` now pins the real `portkey_ai` status classes/messages and attempt counts for both `/chat/completions` and `/responses` (400/401/403/404/409/418/422/429/500), and `portkey_cli_saves_sdk_authentication_failure_in_trajectory` verifies the saved CLI trajectory uses the SDK class/message. The mini side was probed on loopback with mini v2.4.6 `04d809c` and `portkey-ai 2.3.4` (installed into a temporary `--target` directory because the pinned mini venv did not include it). |
| `model_kwargs.custom_llm_provider` | **Verified (synthetic), partial** | `tests/litellm_api_base_env.rs::d20_generic_custom_provider_override_gets_no_builtin_credentials` runs a loopback request with `custom_llm_provider=custom` and `api_base`, proving no model-prefix credential is forwarded. `tests/docs_owned_parity.rs::d278_model_kwargs_api_base_not_in_body` proves routing knobs are not JSON body fields. The concrete no-base #34 cases are now covered: `d34_openrouter_provider_without_base_uses_env_base_and_openrouter_key`, `d34_openrouter_override_with_different_model_prefix_stays_on_openrouter`, and `d34_openrouter_override_explicit_key_wins_over_env_key` assert exact loopback URL/path, OpenRouter-only auth, model id, explicit-key precedence, and no unexpected host (unlisted hosts are forced through a closed loopback proxy). `d34_custom_provider_without_base_fails_before_network` matches the pre-network `APIConnectionError`; `d34_unsupported_override_without_base_fails_before_network` verifies other standalone overrides fail closed instead of using the model prefix's built-in host. Serialized config remains the original (`custom_provider_override_preserves_serialized_config`). Residual scope: only OpenRouter is synthesized; bashcrab does not implement litellm's full `custom_llm_provider`/`*_API_BASE` table, and `openrouter/auto`-style native ids inherited from the existing D274 route keep that route's model-prefix behavior. |
| First-run setup wizard on a real TTY without `MSWEA_CONFIGURED` | **Verified** | `tests/setup_secrets.rs::first_run_setup_completes_on_a_real_tty_and_then_runs` spawns the real `bashcrab` binary on a PTY, answers both setup prompts, verifies `MSWEA_CONFIGURED='true'`, then verifies the same process runs a deterministic task to `Submitted`. Piped setup remains covered by `piped_setup_stores_a_secret_without_printing_it` and EOF by `d029_setup_eof_is_an_error_and_does_not_mark_configured`. |
| Batch tools end to end: `swebench`, `swebench-single`, `programbench` | **Verified (synthetic), partial** | `tests/swebench_batch_mock.rs::swebench_batch_cli_end_to_end_with_progress` runs `bashcrab-extra swebench` against a loopback model and asserts `preds.json`, per-instance trajectories, `Overall Progress`, and the `Step N ($x)` progress text. `swebench_single_cli_end_to_end` runs the single-instance binary and checks stdout/trajectory. `tests/extra_cli.rs::programbench_cli_local_synthetic_instance_end_to_end` runs the ProgramBench binary with a local synthetic instance, progress, and trajectory. `tests/extra_cli.rs::programbench_local_preserves_repo_git_identity` verifies the local environment leaves an isolated temp repo's sentinel git identity (`.git/config`) untouched while using per-process author/committer env vars. Gap: real SWE-bench datasets/images and ProgramBench's Docker image/tag were not run; that is covered by the non-local environment item below. |
| Non-local environments | **Docker differential; others unverified** | Both CLIs ran `python:3.12-slim` without network, returned `stdout-alpha` and code 7, then submitted the same answer in two mock calls. This also exposed a Bashcrab container-cleanup bug. Podman, Apptainer/Singularity, Bubblewrap, ConTree and SWE-ReX need provisioned runtimes ([#33](https://github.com/aliirz/bashcrab/issues/33)); unit/alias coverage does not certify them. |
| Inspector (`bashcrab-extra inspect`) | **Verified** | `tests/extra_cli.rs::pty_inspector::inspect_runs_on_a_real_tty_and_quits_cleanly` runs the real inspector on a PTY, checks title/content, and quits cleanly. `inspect_empty_trajectory_uses_mini_no_data_title` reproduces mini's `Trajectory Inspector - No Data` title for an empty step list (the audit found and fixed the prior dash/case mismatch). Existing library coverage remains `tests/docs_owned_parity.rs` and `src/inspector.rs` unit tests. |
| EOF at a prompt → mini `EOFError` exit status | **Verified** | `tests/interactive_parity.rs::eof_at_confirm_prompt_saves_eoferror_and_exits_one` feeds empty stdin to a real `bashcrab` confirm-mode run: exit code `1`, stderr `Aborted.`, saved trajectory `info.exit_status=EOFError`, and final `exit` message `extra.exit_status/traceback=EOFError`. |
| Global config location vs mini platformdirs | **Intentional — Verified** | `src/global_config.rs::global_config_dir` uses `dirs::config_dir()/bashcrab`, i.e. the same platformdirs convention as mini but the bashcrab product name rather than `mini-swe-agent`. `MSWEA_GLOBAL_CONFIG_DIR` remains an exact override (mini parity). `tests/extra_cli.rs::default_global_config_path_is_bashcrab_not_mini_slug` verifies the default path is under HOME and uses `bashcrab`, not the mini slug. |

## Commands run for the evidence above

From the repository root, with loopback mocks/PTYs only:

```sh
cargo test --test model_review_regressions
cargo test --test litellm_api_base_env
cargo test --test extra_cli
cargo test --test setup_secrets
cargo test --test interactive_parity
cargo test --test swebench_batch_mock
```

The Portkey failure rows were checked against mini v2.4.6 (`04d809c`) by
redirecting the real `portkey_ai` client with `PORTKEY_PROXY=http://127.0.0.1:<port>/v1`,
a synthetic `PORTKEY_API_KEY`, and a loopback server returning 400/401/429/500.
A `portkey-ai 2.3.4` wheel was installed to a temporary `uv pip --target`
directory to keep the pinned venv unchanged. No provider endpoint or real
credential was used. Observed mini behaviour, before the fix:

| Status | Class | Message | HTTP attempts at tenacity stop=2 |
|---|---|---|---|
| 400 | `BadRequestError` | `Error code: 400 - {'error': {'message': 'fixture invalid'}}` | 2 |
| 401 | `AuthenticationError` | same form | 2 |
| 429 | `RateLimitError` | same form | 2 |
| 500 | `InternalServerError` | same form | 4 (SDK inner 5xx retry once per attempt) |

The same statuses/classes/messages now pass for bashcrab `/chat/completions` and
`/responses` in `portkey_http_errors_match_sdk_classes_messages_and_retries`.
Residual Portkey gap: multi-key JSON error bodies rely on `serde_json` map order
for the Python-style repr; the probed one-key body is byte-for-byte identical.

The focused failure that drove the inspector fix was:

```sh
cargo test --test extra_cli pty_inspector::inspect_empty_trajectory_uses_mini_no_data_title
```

It failed because an existing trajectory file with an empty `messages` list showed
`Trajectory 1/1 - empty.traj.json - Step 0/0`; mini shows
`Trajectory Inspector - No Data` whenever the loaded step list is empty. The title
logic in `src/inspector.rs` was corrected and the PTY test now passes.

## Follow-ups

Optional environments and real benchmark images: [#33](https://github.com/aliirz/bashcrab/issues/33). Portkey SDK failures and standalone custom provider selection: [#34](https://github.com/aliirz/bashcrab/issues/34); the OpenRouter/custom no-base route is resolved below, while general custom-provider/gateway mapping remains a documented limit.

### 1. Non-local environment differential runtime

**Title:** Certify docker/podman/singularity/bubblewrap/contree/swerex against mini on a loopback model

**Repro:** For each class, start a loopback OpenAI-compatible mock and run the same
deterministic command/submission through mini and bashcrab, e.g.
`bashcrab --environment-class docker -m test/mock --base-url http://127.0.0.1:<port> ...`
(and `podman`, `singularity`/`apptainer`, `bubblewrap`, `contree`,
`swerex_docker`, `swerex_modal` with their required image/token fixtures).
Compare command execution, timeout output, cleanup, and exit statuses. The two-call Docker result above is not evidence for the other backends.

### 2. Portkey HTTP error/401 parity — resolved

The loopback comparison above is now covered by
`tests/model_review_regressions.rs::portkey_http_errors_match_sdk_classes_messages_and_retries`
and `portkey_cli_saves_sdk_authentication_failure_in_trajectory`. The remaining
ordering caveat for multi-key error bodies is noted with the test.

### 3. `custom_llm_provider` without `api_base` — resolved for the scoped #34 route

**Title:** Decide routing parity for `model_kwargs.custom_llm_provider` used alone

**Verified oracle:** with `model_class: litellm`, `model_name: openai/gpt-4o`,
`model_kwargs.custom_llm_provider: openrouter`, and no `api_base`, mini (using
`OPENROUTER_API_BASE=http://127.0.0.1:<port>/v1` and a synthetic
`OPENROUTER_API_KEY`) sent `POST /v1/chat/completions` to the loopback server
with `Authorization: Bearer synthetic-openrouter-key`. With
`custom_llm_provider: custom` and no `api_base`, mini raises
`APIConnectionError` (`api_base not set...`) before making any request.

**Scoped fix:** bashcrab's LiteLLM path now resolves a standalone
`custom_llm_provider=openrouter` with no explicit base to
`OPENROUTER_API_BASE` (trimmed) or the native
`https://openrouter.ai/api/v1` fallback. It uses liter-llm's generic
OpenAI-compatible base route without a model hint, so `openai/…` and
`anthropic/…` model ids stay on the OpenRouter host instead of selecting their
built-in endpoints, and it loads only `OPENROUTER_API_KEY` when the user did not
supply an explicit `api_key`/`model_kwargs.api_key`. The resolved base and
credential live only in the liter-llm client; the original model name,
`model_kwargs.custom_llm_provider`, and config remain unchanged for trajectory
serialization. Explicit configured bases still win. `custom_llm_provider=custom`
without a base fails before client construction/network with
`APIConnectionError`; other overrides without a base keep a genuinely native
same-provider route (including `openrouter/…` via D274) or fail closed with a
clear `BadRequestError` rather than reaching the model prefix's unrelated host.

**Residual limits:** this is not general litellm gateway support. Provider
`*_API_BASE` env names other than OpenRouter, full `custom_llm_provider`
provider dispatch, and native OpenRouter id preservation on the pre-existing
D274 `openrouter/…` route are not implemented/certified here. `OPENROUTER_API_BASE`
is now also honored by that D274 route. Tests use synthetic keys, isolated child
processes, a loopback wiremock, and a closed loopback proxy for every host not
listed in `NO_PROXY`; no real provider or remote state is contacted.
