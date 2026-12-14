# Paging long command output

Outputs of at least 10,000 bytes are saved inside the execution environment in a
private `/tmp/bashcrab-output-<uuid>/output.txt` file. The model sees complete
head/tail lines within an 8 KB preview budget, the file path, total line count,
and displayed line ranges. It can request a specific page with `sed -n 'A,Bp'`.
An individual line larger than the preview budget is omitted; it remains in the
file. The trajectory retains the original raw output.

Local files remain pageable until environment cleanup at CLI run completion (success
or error), or until the environment is dropped by a library caller. Cleanup only
removes directories owned by that environment, never other sessions' files. SIGKILL
or a process crash can still leave files for OS temporary-directory cleanup.
Container/remote files follow their environment's teardown lifetime. They have the same sensitivity as command output;
parent directories are private. Container paths refer to the container, not the
host. If writing fails, the observation says no paging file is available and uses
the model's existing observation template. Builtin templates remain unchanged.

Expected scored effect: fewer repeated full-file reads and fewer calls spent
recovering omitted middle sections. Synthetic local and Docker tests verify byte
preservation and reading a middle page; Ali's separate Harbor run will measure
calls/trial and pass rate. No scored improvement is claimed by these tests.

## Screen copies

Interactive plain and Ledger previews may link to a separate full-output copy
when the trajectory does not yet contain it. These private (0600) files live in
`screen-output/` under the Bashcrab global config directory. The first screen
copy in a UI session prunes copies older than seven days; newer links remain
usable after exit. This fixed retention does not affect model paging directories.
Old loose `/tmp/bashcrab-output-*` files from earlier versions are not swept.
