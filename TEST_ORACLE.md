# Test oracle — mini-swe-agent → bashcrab (G25)

**Canonical inventory:** [`PORT_MAP.md`](./PORT_MAP.md) § **Test oracle**.

Every mini `tests/**/test_*.py` module (41 at v2.4.6 / `04d809c`) maps to a Rust
oracle under `tests/` / `src/**` unit tests, or a **Documented exception**.

CI gate: `python3 scripts/check_port_map.py --allow-partial` (strict mode =
Done | Documented exception only — end state of the port).

## Quick counts (Test oracle section)

See the live `**Test counts:**` line in `PORT_MAP.md` after running the checker.
Statuses: `Done` | `Partial` | `Missing` | `Documented exception`.

## Pointers

| Area | Primary Rust tests |
|------|--------------------|
| agents | `tests/integration_mock.rs`, `tests/toolcall_mock.rs`, `tests/oracle_agents.rs` |
| config | `tests/oracle_config.rs`, `src/config.rs` |
| environments | `tests/oracle_local_env.rs`, `tests/e2e_docker.rs`, `tests/p0_correctness.rs` |
| models | `tests/oracle_models_parse.rs`, `tests/oracle_models_extra.rs`, `src/model/*` |
| run / CLI | `tests/oracle_cli.rs`, `examples/hello_world.rs`, `tests/oracle_serialize.rs` |
| utils | `tests/oracle_serialize.rs` |

Historical detail tables below this line were superseded by `PORT_MAP.md`; keep
this file as a short index only.
