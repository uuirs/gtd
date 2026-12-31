# gtd

English · [简体中文](README.zh-CN.md)

**Share work, not context.** A local CLI for humans and agents to coordinate tasks across projects and sessions. No account, daemon or external Rust crates.

Sessions end. Work continues. Keep tasks and handoff notes outside your repository, then pick up unfinished work with its history intact.

## Principles

- **Track one verifiable outcome per task.** Finish small fixes directly. Create a task when someone else or a future session will need it.
- **Keep the request intact.** Append evidence as you work, including failed attempts. A note leaves status and ownership alone. Starting, handing off and closing are explicit decisions.
- **Share only what the recipient needs.** Send a self-contained request and any necessary inputs. Forwarding leaves local progress and Git history with the originating project.
- **Verify before closing.** Check old notes against the current code. People and agents decide what to do next and whether the result meets the request.

## Install

```sh
cargo install --path . --locked  # from a checkout
gtd --version
```

After v0.1.0 is published, use `cargo install gtd --version 0.1.0 --locked` or run `sh install.sh` from a checkout for a prebuilt binary for macOS (Apple silicon) or Linux (x86_64 or ARM64). The script verifies SHA-256 and installs to `~/.local/bin` by default. Run `gtd --help` for commands or `gtd update --help` for examples. Append `--json` for machine-readable output.

## Connect an agent

Give the agent access to `gtd` on PATH and run it in the project directory. Sessions need the same workspace (default `~/.gtd`, configurable with `GTD_ROOT`). Add the following to your project instructions, for example AGENTS.md or CLAUDE.md.

> When resuming tracked work after compaction or in a new session, run `gtd --json` to find active tasks and `gtd show <id>` to review the relevant request. Check the latest evidence before repeating an attempt. Start authorized open work with `gtd update <id> --start`. Append findings with `gtd update <id> "note"`. Keep the current state across sessions. To return work to the open queue, use `gtd update <id> --release --stdin` with the result so far and the next check. Close verified work with `gtd close <id> --result "…"`. Use the CLI for all task access.

## Why use gtd for handoffs?

A handoff can be a single task. Give the next person or agent enough information to continue without replaying the conversation. That might be you in a few weeks.

- **Keep the repository clean.** Handoff notes live in the local gtd workspace. No `HANDOFF.md` to commit or ignore.
- **Find unfinished work.** Run `gtd` to list active tasks in the current project or `gtd --open` to see what is available to pick up.
- **Read one task at a time.** Anyone using the same project and gtd workspace can run `gtd show <id>` to recover the request, earlier attempts and next check.
- **Check what changed.** In Git projects, updates capture the revision, branch and dirty state when available. `show` reports subsequent commits and changed files so you can revisit stale assumptions.
- **Revisit past handoffs.** Each update appends a note. Closing removes the task from the active list while keeping its history and result accessible through `gtd --all` and `gtd show <id>`.

### Leave a handoff

If the work has no task yet, create one with the goal, what you tried and the next check.

```sh
gtd ask "Fix sidebar overflow" --body "Reproduced at 320px. A fixed width breaks the 768px layout. Check the grid minimum width, then verify both sizes."
```

If the task already exists, keep its ID. Use `--release` to return it to the open queue for someone else. Omit the flag to leave a checkpoint while keeping your current status.

```sh
gtd update a3f9c2 --release "A fixed width breaks the 768px layout. Check the grid minimum width next."
```

### Pick it up in another session

Run these commands in the same project, replacing `a3f9c2` with the ID from the list.

```sh
gtd
gtd show a3f9c2
gtd update a3f9c2 --start
```

After fixing the layout and verifying both sizes, record the result.

```sh
gtd close a3f9c2 --result "Set the grid minimum width to zero. Verified no overflow at 320px and 768px."
```

### Task lifecycle

Use `--stdin` for multiline bodies, progress notes or results.

| Command | Effect |
| --- | --- |
| `update <id> "note"` | Append to an open or in-progress task. Preserve status and owner. |
| `update <id> --start` | Start an open task and set its owner. |
| `update <id> --release` | Return an in-progress task to open and clear its owner. |
| `close <id> --result "…"` | Record a verified outcome as done and send requested replies. |

A plain update requires a nonempty note. Use `--start` or `--release` individually, with or without a note. If the task is already in the requested state, gtd reports the previous update time. A retry with no note leaves the history and timestamp untouched. A retry with a note appends it once.

Use that time to decide whether to resume work. It cannot tell you whether another agent is still active. The optional `--by` label records authorship and sets the owner on start. It grants no exclusive rights.

Keep unfinished tasks active across sessions. Use `close --blocked` or `close --reject` only when the request ends without completion. All closed tasks are final.

## Projects

Git projects register automatically. Linked worktrees share a queue and submodules default to their outermost superproject. Register an exact directory with `gtd init --dir`, including a subdirectory that needs its own queue. Plain directories need no Git installation.

```sh
gtd init --dir --name notes ~/Documents/notes
gtd repos
gtd ask -p notes "Review the draft" --reply
```

Use `gtd repos --rename notes drafts` to change an alias. GTD updates task ownership, sender and reply addresses, and coordinator grants. Task text stays unchanged. Old aliases remain reserved until removal. After an interruption, the next workspace command finishes the rename automatically. Agents need explicit user authorization to rename projects or change coordinator access. If you used the experimental repo ID format, start with a fresh `GTD_ROOT`.

Every task belongs to a registered project. Check aliases with `gtd repos`. If any destination or reply recipient is unregistered, the entire dispatch fails. A reply creates a task in the requesting project on close. Use `gtd forward --help` for forwarding. Non-interactive workers can send work outward. Task details and updates stay local to the receiving project.

Registration follows symlinks to their real paths. If a saved root becomes a link elsewhere, restore the original directory. Missing projects stay registered until explicitly removed.

### Track requests you sent

```sh
gtd --sent          # open and in progress
gtd --sent --open   # currently open, including released tasks
gtd --sent --all    # include closed requests
```

The receiving project owns the task. Use `--sent` to see the destination, ID, title, creation time and current status of each request this project sent directly with `ask -p` or `forward`. If you send to API and API forwards to Web, you see only the request to API. To receive the result, request `--reply` when sending.

This view excludes local work, responses and the recipient's private history. It supports `--json`, `--limit` and `--offset`. It always uses the current project as sender.

### Ask for clarification

Use `ask --back` only on incoming requests from other projects. Results and clarification questions are both responses. To request more work after receiving a response, use `gtd ask -p <project>` with the full revised requirements.

For local work, keep the same task and record what you learned with `gtd update <id> "note"`. Use `gtd update <id> --release "Next check..."` to hand it off. Local tasks cannot request a reply to their own project.

For a request from another project, send a question back to the direct sender when you need a decision.

```sh
gtd ask --back a3f9c2 "Should the sidebar collapse at 320px?"
```

This closes your task as blocked and opens a separate clarification task for the sender. Only the sender receives the question, along with the original title, body and input attachments. This includes coordinators who forwarded the request blind. If there is no external sender, the command returns `no_external_requester` and leaves the task unchanged. The sender can issue a revised request when ready.

### Forward a request

```sh
gtd forward a3f9c2 web ios
gtd forward a3f9c2 android --no-inherit-reply --reply
```

Each destination gets a new ID and the original request and input attachments. Your task stays in place with its history. You can add destinations after work starts. Questions come back to the forwarding project. Results go to inherited subscribers unless you clear them with `--no-inherit-reply`. The second example requests Android’s result here only.

### Remove a project

In an interactive terminal, `gtd remove notes` unregisters one alias without touching the project directory. Tasks (including closed ones) and return or reply routes block removal by default. Use `gtd remove notes --with-tasks` to delete those tasks, progress logs and unshared attachments, and clear return and reply routes to that alias. Other projects keep their tasks. A later command in a Git checkout can register it again.

Full users and coordinators can preview unreferenced files across the workspace with `gtd remove --orphan-attachments --dry-run`. With explicit user authorization, omit `--dry-run` to remove them. The command preserves all input and result attachments referenced by active or closed tasks.

## Troubleshooting `gtd init`

Use `--name` for alias conflicts. For Git detection errors, check PATH, permissions and repository ownership. Use `--dir` for a plain directory. GTD never runs `git init`.

Data lives in `~/.gtd` by default. See [design and storage](docs/DESIGN.md), [agent guidance](AGENTS.md) and [MIT license](LICENSE).
