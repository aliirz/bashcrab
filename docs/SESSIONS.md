# Conversation history

At the interactive prompt, use these commands on a line by themselves.
They make no model requests. Continue by asking a question. The harness
still sends only Bash actions to the environment.

| Command | Effect |
| --- | --- |
| `/tree` | List numbered turns in this conversation with previews and the parent branch, if any. |
| `/fork 2` | Start a branch after turn 2, keeping active model messages through that point, including tool results. Omit the number to branch from the latest turn. |
| `/resume` | List up to 15 recent conversations from this working directory. |
| `/resume parser` | Search saved requests and replies for “parser”, ignoring case. |
| `/resume #0123456789ab` | Restore a saved conversation's text to a new branch. Replace the example ID with one from the list. |
| `/context` | Count characters in the active model history by role. This is a text breakdown, not a provider token estimate. |
| `/compact` | Start a branch with local excerpts of earlier turns and the last question and answer. |
| `/export [path]` | Create a new Markdown file with questions and replies. Defaults to `bashcrab-<id>.md`. Existing files are never replaced. |
| `/copy` | Send the last reply to the local clipboard using pbcopy, clip.exe, wl-copy, xclip or xsel. |

Navigation changes only the conversation. Files, approval mode, model,
spending and limits stay as they are. The current system and project
instructions remain in force. A resumed or compacted branch excludes
tool calls, shell outputs and images. Ask the agent to inspect the current
files before relying on previous findings. A new branch appears in the
archive after an answer. The active trajectory follows the active branch.

## Local storage

Interactive answers in a local working directory update a text archive
under `sessions/` in the global Bashcrab configuration directory. Its
subdirectory is keyed by canonical working directory. On Unix, new
directories are private and archives and exports are readable only by
their owner. Session archives are limited to 8 MiB each.

Requests and answers can contain secrets. These files are plain text and
persist until removed. System instructions, shell commands entered with
`!` or `!!`, raw tool results and provider metadata are excluded. An answer
can still quote a tool result. Set `BASHCRAB_NO_SESSIONS=1` to disable
archive writes and commands requiring saved history. Normal trajectory
saving and input history have independent settings.
