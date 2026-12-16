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
and report the timeout used. Bashcrab suggests a longer timeout only if
it fits the remaining budget and the command limit. Otherwise it suggests
resuming from partial results or reducing the work.

For local commands, Bashcrab collects output from the shell and background
jobs in the same process group. Once that group exits, Bashcrab gives buffered
output up to 250 ms to drain, then returns the shell's exit status even if
a detached service still holds the pipe open. Redirect a service's output
to a file to keep its later logs.

On a local timeout Bashcrab sends the command group SIGTERM, gives it two
seconds to clean up, then sends SIGKILL. A service that moved to a different
session may keep running. Its inherited output pipe cannot stall the agent.

Docker runs GNU `timeout` inside the container, retaining partial output and
killing the command group on expiry. Images must include coreutils (`timeout`);
a missing watchdog fails visibly rather than running an unbounded command.
Other remote backends receive the same override; their cancellation behavior
remains backend-specific.

If an apt or dpkg command times out, Bashcrab adds recovery advice to that
command’s result. A submission in the same batch is deferred so the model
can read that advice before it submits again. An installer may still be
running in its own terminal.
Wait for it to release the lock and leave lock files in place. Check
`dpkg --audit`. If a package needs configuration and you have permission
to repair it, run `dpkg --configure -a` and check the audit again.
Bashcrab leaves that decision to the user or agent running the command.

## Task deadline

Use `-c agent.time_budget_seconds=900` or set `BASHCRAB_TIME_BUDGET_SECONDS=900`
to give the agent 15 minutes. If you configure a separate
`agent.wall_time_limit_seconds`, that sets the hard limit. For limits above
60 seconds, Bashcrab reserves 5% of the time (between 5 and 30 seconds) for
shutdown. When the cutoff arrives during a model request or retry, Bashcrab
cancels the wait and records `TimeExceeded` in the final trajectory. A late
reply cannot start another Bash command. Bashcrab also checks the deadline
before each command in a batch. A tool call that has not started by the
cutoff is marked as unexecuted. Earlier output stays in the trajectory.
The cleanup period for a command already running can extend past the cutoff.
