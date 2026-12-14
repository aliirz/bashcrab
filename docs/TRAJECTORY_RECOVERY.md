# Trajectory checkpoints

During a run, completed steps append compact records to a sibling `.jsonl`
file (`run.traj.json` becomes `run.traj.jsonl`). Each record contains current
metadata and only the new messages. The normal pretty JSON trajectory is
written on completion, fatal error, final Ctrl+C, or SIGTERM.

After a process crash or SIGKILL, recover complete checkpoints with:

```sh
python3 scripts/recover_trajectory.py run.traj.jsonl recovered.traj.json
```

The recovery script ignores an incomplete final line, but rejects corrupt
complete records. The unfinished step may be absent. A new run using the same
output path replaces its journal when its first checkpoint is saved. Once the
final JSON trajectory is written successfully, the sibling `.jsonl` journal is
removed automatically; if the final save fails or the process dies before it,
the `.jsonl` remains for recovery (and contains the same sensitive task/output
data as the final trajectory). Checkpoints protect against process crashes, not
guaranteed storage durability through a machine power failure.

The default filename is `last_run.traj.json` under the global Bashcrab config directory, with `last_run.traj.jsonl` for unfinished checkpoints. Existing `last_mini_run.traj.json` files are left untouched; explicit `-o` paths keep their names. Screen `full output:` pointers always refer to separate private text copies under `screen-output/`, retained for seven days, not to either trajectory file.
