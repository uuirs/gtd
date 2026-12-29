# gtd

**Share work, not context.** A local CLI for humans and agents to coordinate tasks across projects and sessions. No account, daemon or external Rust crates.

## Install

```sh
cargo install --path .           # from a checkout
cargo install gtd                # published release
```

For a prebuilt macOS or Linux binary, see [install.sh](install.sh). Run `gtd --help` for commands or `gtd progress --help` for examples. Append `--json` for machine-readable output.

## Pick up unfinished work

Run `gtd` in a Git checkout to list open and in-progress tasks. Use `gtd --open` for available work or `gtd --all` to include closed tasks. Read one task's details with `gtd show <id>`.

A short fix can start and finish in one conversation. Create a task when another person or session needs to pick it up. For example, use the ID printed by `add` in place of `a3f9c2`.

```sh
gtd add "Fix narrow-screen overflow" --body "Verify the sidebar at 320px and 768px."
gtd progress a3f9c2 "Reproduced at 320px"
gtd progress a3f9c2 --release "Fixed width breaks tablets. Check grid min-width next."
```

The task is open again. A later session can find it even after many unrelated conversations.

```sh
gtd
gtd show a3f9c2
gtd progress a3f9c2 "Testing the grid fix"
gtd close a3f9c2 --result "Verified both widths."
```

Use `--stdin` for multiline bodies, progress or results. In Git projects, progress records the revision, branch and dirty state when available. `show` reports subsequent commits and changed files. Use `--release` for unfinished work. Both `close --blocked` and `close --reject` are terminal.

## Projects

Git projects register automatically. Linked worktrees share a queue and submodules default to their outermost superproject. Register an exact directory with `gtd init --dir`, including a subdirectory that needs its own queue. Plain directories need no Git installation.

```sh
gtd init --dir --name notes ~/Documents/notes
gtd repos
gtd add -p notes "Review the draft" --reply
```

Every task belongs to a registered project. Check aliases with `gtd repos`. If any destination or reply recipient is unregistered, the entire dispatch fails. A reply creates a task in the requesting project on close. Use `gtd forward --help` for forwarding. Non-interactive workers can send tasks outward but read only their current project's tasks.

Registration follows symlinks to their real paths. If a saved root becomes a link elsewhere, restore the original directory. Missing projects stay registered until explicitly removed.

### Remove a project

`gtd remove notes` unregisters one alias without touching the project directory. Tasks (including closed ones) and reply subscriptions block removal by default. Use `gtd remove notes --with-tasks` to delete those tasks, progress logs and unshared attachments, and cancel replies to that alias. Other projects keep their tasks. A later command in a Git checkout can register it again.

## Troubleshooting `gtd init`

Use `--name` for alias conflicts. For Git detection errors, check PATH, permissions and repository ownership. Use `--dir` for a plain directory. GTD never runs `git init`.

Data lives in `~/.gtd` by default. See [design and storage](docs/DESIGN.md), [agent guidance](AGENTS.md) and [MIT license](LICENSE).
