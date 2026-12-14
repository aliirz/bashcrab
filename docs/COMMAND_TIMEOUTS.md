# Command timeouts

Commands default to 120 seconds. Set `environment.timeout` to change the default
(for example, 30 for older scripts). A tool-calling model can request more time:

```json
{"command": "cargo test", "timeout": 300}
```

For text models, put an annotation first inside the bash fence:

````text
```bash
# timeout: 300
cargo test
```
````

Requests are clamped to at least one second and at most
`agent.max_command_timeout` (default 1800 seconds), also bounded by the remaining
agent wall-time budget when configured. This cap also applies to environment
defaults. Local timeouts kill the command process group, retain partial output,
and report the timeout used with a hint to request more time.

Container and remote backends receive the same timeout override; cancellation
and partial-output behavior depend on those backends. In particular, the current
Docker CLI backend discards partial output on a host-side timeout and cannot
guarantee remote child termination by killing its exec client.
