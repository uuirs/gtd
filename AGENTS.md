# Working with gtd

Use `gtd --help` and `gtd <command> --help` for the installed interface. Prefer `--json` for automation. Use the CLI exclusively for real project data. Never read or edit its storage directly.

## Scope

Stay in the current project unless explicitly asked to work elsewhere. Never default to all projects. Use registered aliases for destinations and reply recipients. Git working trees resolve automatically. Register an ordinary directory only on request with `gtd init --dir`. Do not initialize Git on the user's behalf. Only use `remove --with-tasks` when deletion of task history is explicitly requested.

## When to record work

A new session needs no task. Finish small, self-contained work directly. Publish an independently verifiable outcome when coordinating with someone else or leaving unfinished work for later.

- Read `gtd` for active tasks and `gtd show <id>` for details. Verify old notes against current evidence. A request for status or advice does not authorize task changes.
- When authorized to continue, use `gtd progress <id>` to start. Append useful findings and failed approaches as needed.
- If stopping mid-task, use `gtd progress <id> --release --stdin`. Include what's done, what remains and the next concrete check. For untracked work, put that context in a new open task's body instead.
- Close completed work with the result. Keep lasting decisions in project docs. Omit credentials and transcripts.

## Developing gtd

Maintain [design contracts](docs/DESIGN.md#current-implementation-contracts). Use Rust std only. Run `cargo test` and `cargo build --release` when developing this CLI.

Target inspection is read-only. Never write state into a target, run its scripts, builds, tests or linters, or fetch Git data. Use `git --no-optional-locks`. Exercise mutations in isolated test workspaces.
