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
output path replaces its journal when its first checkpoint is saved. Journals
remain after completion and contain the same sensitive task/output data as the
final trajectory; manage both together. Checkpoints protect against process
crashes, not guaranteed storage durability through a machine power failure.
