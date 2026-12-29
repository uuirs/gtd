# gtd

**Share work, not context.** A local CLI for humans and agents to coordinate tasks across projects and sessions. No account, daemon or external Rust crates.

## Install

```sh
cargo install --path . --locked  # from a checkout
gtd --version
```

After v0.1.0 is published, use `cargo install gtd --version 0.1.0 --locked` or run `sh install.sh` from a checkout for a prebuilt macOS or Linux binary. The script verifies SHA-256 and installs to `~/.local/bin` by default. Run `gtd --help` for commands or `gtd update --help` for examples. Append `--json` for machine-readable output.

## Connect an agent

Give the agent access to `gtd` on PATH and run it in the project directory. Sessions need the same workspace (default `~/.gtd`, configurable with `GTD_ROOT`). Add the following to your project instructions, for example AGENTS.md or CLAUDE.md.

> Run `gtd --json` to find active tasks and `gtd show <id>` to review a request. Start authorized work with `gtd update <id> --start`. Append findings with `gtd update <id> "note"`. Keep the current state across sessions. To return work to the open queue, use `gtd update <id> --release --stdin` with the result so far and the next check. Close verified work with `gtd close <id> --result "…"`. Use the CLI for all task access.

## Pick up unfinished work

Run `gtd` in a Git checkout to list open and in-progress tasks. Use `gtd --open` for available work or `gtd --all` to include closed tasks. Read one task's details with `gtd show <id>`.

A short fix can start and finish in one conversation. Create a task when another person or session needs to pick it up. For example, use the ID printed by `ask` in place of `a3f9c2`.

```sh
gtd ask "Fix narrow-screen overflow" --body "Verify the sidebar at 320px and 768px."
gtd update a3f9c2 --start
gtd update a3f9c2 "Reproduced at 320px"
gtd update a3f9c2 --release "Fixed width breaks tablets. Check grid min-width next."
```

The task is open again. A later session can find it even after many unrelated conversations.

```sh
gtd
gtd show a3f9c2
gtd update a3f9c2 --start "Testing the grid fix"
gtd close a3f9c2 --result "Verified both widths."
```

Use `--stdin` for multiline bodies, progress or results. In Git projects, progress records the revision, branch and dirty state when available. `show` reports subsequent commits and changed files. Updates are append-only.

| Command | Effect |
| --- | --- |
| `update <id> "note"` | Append to an open or in-progress task. Preserve status and owner. |
| `update <id> --start` | Start an open task and set its owner. |
| `update <id> --release` | Return an in-progress task to open and clear its owner. |
| `close <id> --result "…"` | Record a verified outcome as done and send requested replies. |

Both flags accept a note. Use one at a time. If the task is already in the requested state, the command only appends a record. `--by` identifies the author. It sets the owner only when starting open work.

Keep unfinished tasks active across sessions. Use `close --blocked` or `close --reject` only when the request ends without completion. All closed tasks are final.

## Projects

Git projects register automatically. Linked worktrees share a queue and submodules default to their outermost superproject. Register an exact directory with `gtd init --dir`, including a subdirectory that needs its own queue. Plain directories need no Git installation.

```sh
gtd init --dir --name notes ~/Documents/notes
gtd repos
gtd ask -p notes "Review the draft" --reply
```

Every task belongs to a registered project. Check aliases with `gtd repos`. If any destination or reply recipient is unregistered, the entire dispatch fails. A reply creates a task in the requesting project on close. Use `gtd forward --help` for forwarding. Non-interactive workers can send tasks outward but read only their current project's tasks.

Registration follows symlinks to their real paths. If a saved root becomes a link elsewhere, restore the original directory. Missing projects stay registered until explicitly removed.

### Ask for clarification

Use `ask --back` only on incoming requests from other projects. Results and clarification questions are both responses. To request more work after receiving a response, use `gtd ask -p <project>` with the full revised requirements.

For local work, keep the same task and record what you learned with `gtd update <id>`. Use `gtd update <id> --release "Next check..."` to hand it off. Local tasks cannot request a reply to their own project.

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

## Troubleshooting `gtd init`

Use `--name` for alias conflicts. For Git detection errors, check PATH, permissions and repository ownership. Use `--dir` for a plain directory. GTD never runs `git init`.

Data lives in `~/.gtd` by default. See [design and storage](docs/DESIGN.md), [agent guidance](AGENTS.md) and [MIT license](LICENSE).
