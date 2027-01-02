# Working with gtd

Use `gtd --help` and `gtd <command> --help` for the installed interface. Prefer `--json` for automation. Use the CLI exclusively for real project data. Never read or edit its storage directly.

## Scope

Stay in the current project unless explicitly asked to work elsewhere. Never default to all projects. Use registered aliases for destinations and reply recipients. Use `gtd --sent` to check requests dispatched directly from this project. The recipient owns each dispatched task. Register a Git project only with explicit user authorization via `gtd init` (or an ordinary directory with `gtd init --dir`). Linked Git worktrees of a registered project resolve automatically; separate clones register as distinct projects. Do not initialize Git on the user's behalf. Only use `remove --with-tasks` when deletion of task history is explicitly requested.

## When to record work

A new session needs no task. Finish small, self-contained work directly. Publish an independently verifiable outcome when coordinating with someone else or leaving unfinished work for later.

- Read `gtd` for active tasks and `gtd show <id>` for details. Verify old notes against current evidence. A request for status or advice does not authorize task changes.
- Start authorized work on an open task with `gtd update <id> --start` (add `--if-open` when concurrent agents may compete for the same open task). For a requested progress update, use `gtd update <id> "note"` or `--stdin`. This appends evidence without changing status or owner. Never start or release a task just to record a note. If work has already started, check the last update and current evidence before resuming. A timestamp alone cannot establish that another agent has stopped.
- When pausing, record useful findings, failed approaches and the next concrete check. Keep the current state across sessions. Use `gtd update <id> --release --stdin` only when handing work back to the open queue. For untracked work that needs follow-up, put that context in a new open task's body.
- Close when the requested outcome is delivered and verified. Use `gtd close <id> --result "…"` with the outcome and supporting evidence. If the original outcome is still pending, keep the task active. Use `--reject` or `--blocked` only for a final refusal or blocker that ends this request. All three outcomes are terminal and may send requested replies.
- Keep lasting decisions in project docs. Omit credentials and transcripts.

## Developing gtd

Maintain [design contracts](docs/DESIGN.md#current-implementation-contracts). Use Rust std only. Run `cargo test` and `cargo build --release` when developing this CLI.

Target inspection is read-only. Never write state into a target, run its scripts, builds, tests or linters, or fetch Git data. Use `git --no-optional-locks`. Exercise mutations in isolated test workspaces.
