# AGENTS.md — Self-Contained Agent Manual

`gtd` is a local-first project and task management CLI for humans and AI agents (**Share work, not context**).
Any agent without external skills can operate it directly from `gtd --help`.

## Separation of Concerns

| Layer | Question | Owner |
| :--- | :--- | :--- |
| **Project Awareness** | Which repos changed? What changed? | `gtd` CLI |
| **Task Coordination** | What tasks exist? Who claimed them? What is done? | `gtd` CLI |
| **Project Management** | What should we do next? How to prioritize or decompose? | Agent / Human |

## Core Rules

1. **Target projects are strictly read-only**: The only prerequisite is a `.git` repository. Never write `gtd` configs, caches, or state into target projects. Never run builds, tests, linters, scripts, or `git fetch` during inspection; all `git` invocations inside `gtd` force `--no-optional-locks`.
2. **Auto-discovery from CWD**: Inside any target Git repository, `<project>` may be omitted on `gtd record` and `gtd add` (or pass `.` to `gtd check .` and `gtd tasks .`). Unregistered repos are auto-registered in `projects.toml`.
3. **Avoid redundant code reads (`needs_code_read` vs `needs_attention`)**: `gtd check` defaults to outputting **only** projects where `needs_attention` is `true` (local Git state changed/unobserved, active open/claimed tasks, or error). Pass `--all` to include quiet `fresh` projects.
   - `fresh` (`needs_code_read: false`): Local Git state (`HEAD` + staged index + working tree) matches your last `record`. You may **skip re-reading the codebase** and rely on `views/<project>.md` for code context.
   - `stale` (`needs_code_read: true`): Local Git state changed (`stale_reason`: `head_changed`, `dirty_changed`, or `both`). Inspect the `changes` and `git.dirty_files` fields returned by `gtd check --json` and read only what changed.
   - `unobserved` (`needs_code_read: true`): First time seeing this project. Inspect its structure, summarize it in `views/<project>.md`, and run `gtd record <project> --if <snapshot_id>`.
4. **Prevent check → record races**: Pass `--if <snapshot_id>` (from `gtd check --json`) to `gtd record`. If the repo changed while you were reading, `record` fails without marking it `fresh`.
5. **Atomic multi-session task coordination**: Publish tasks in `TASKS.md` via `gtd add`. Claim atomically with `gtd claim <id> [--by <owner>]` before starting work; release with `gtd claim <id> --release`; take over after a crash with `gtd claim <id> --force`; mark complete with `gtd done <id>`.

## Build

Zero external crate dependencies (Rust `std` only):

```bash
cargo build --release
```

## Command Reference

Global flags (accepted anywhere):
- `--json`: JSON output (agents should prefer `--json`)
- `--root <dir>`: GTD workspace directory (defaults to `$GTD_ROOT` or `~/.gtd`)

| Command | Purpose |
| :--- | :--- |
| `gtd init` | Initialize `~/.gtd` with Git and default `config.toml` (idempotent) |
| `gtd scan <dir...>` | Discover and register Git repos (single repo or parent dir; respects `[scan]` in `config.toml`) |
| `gtd check [project\|.] [--all]` | Check repos & active tasks (defaults to `needs_attention: true`; includes `git`, `changes`, `snapshot_id`) |
| `gtd record [project] [--if <snapshot>]` | Stamp `observed_at`, `HEAD`, and dirty fingerprint into `views/<project>.md` |
| `gtd add [-p <project>] <title...>` | Add an open task (auto-detects/registers CWD repo if `-p` omitted; else `global`) |
| `gtd tasks [project\|.] [--all]` | List tasks (default: `open` + `claimed`; `--all` includes `done`) |
| `gtd claim <id> [--by <who>] [--force\|--release]` | Atomically claim, force take over, or release a task |
| `gtd done <id>` | Mark a task as `done` (`[x]`) |

## View Document Contract

The block between `<!-- gtd:auto:start -->` and `<!-- gtd:auto:end -->` in `views/<project>.md` is managed exclusively by `gtd record`. Do not edit it manually. Everything outside those markers belongs to the agent and is always preserved verbatim.
