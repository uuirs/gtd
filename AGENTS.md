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
2. **CLI-only encapsulation & project isolation**: Interact with `gtd` exclusively through CLI commands. CLI outputs omit local repository paths and internal storage details; stay scoped to the current project and do not inspect other projects or global tasks unless explicitly requested.
3. **Repo-first CWD defaults (no silent fallback)**: Inside any target Git repository (including subdirectories, linked worktrees, and submodules), `gtd check`, `gtd tasks`, `gtd add`, `gtd forward`, `gtd show`, `gtd claim`, `gtd close`, and `gtd record` are scoped to the logical repo and auto-register it. Outside a Git repository, they fail fast rather than falling back to all repos or `global` (pass `<repo>`, `-p <repo>`, or `-A` explicitly).
4. **Avoid redundant code reads (`needs_code_read` vs `needs_attention`)**: `gtd check` defaults to outputting **only** repos where `needs_attention` is `true` (local Git state changed/unobserved, active open/claimed tasks, or error). Pass `--all` to include quiet `fresh` repos.
   - `fresh` (`needs_code_read: false`): Local Git state (`HEAD` + staged index + working tree) matches your last `record`. You may **skip re-reading the codebase**.
   - `stale` (`needs_code_read: true`): Local Git state changed (`stale_reason`: `head_changed`, `dirty_changed`, or `both`). Inspect the `changes` and `git.dirty_files` fields returned by `gtd check --json` and read only what changed.
   - `unobserved` (`needs_code_read: true`): First time seeing this repo. Inspect its structure and run `gtd record <repo> --if <snapshot_id>`.
5. **Prevent check → record races**: Pass `--if <snapshot_id>` (from `gtd check --json`) to `gtd record`. If the repo changed while you were reading, `record` fails without marking it `fresh`.
6. **Atomic multi-session task coordination**: Publish tasks via `gtd add` (non-enumerable 6-char hex IDs; supports `--body`/`--stdin` for multi-line details and `--reply`/`--reply-to` to request automatic reply task(s) on close). Transparently forward or fan-out a task envelope (`body` + attachments, preserving `reply_to` and `thread_id`) via `gtd forward <id> <repo>... [--reply]`. Inspect full task details with `gtd show <id>`. Claim atomically with `gtd claim <id> [--ttl <dur>]` — defaults to a `30m` TTL (minimum `1m`) and issues a lease `claim_token` (never shown in `tasks`/`show`). Renew with `gtd claim <id> --token <tok> [--ttl <dur>]` (rotates to a new token); release with `gtd claim <id> --release --token <tok>`; close with `gtd close <id> [--reject|--blocked] --token <tok> [--result <text>|--stdin]` using `[x]it!`-aligned statuses (`[ ]` open, `[@]` claimed, `[x]` done, `[~]` rejected, `[?]` blocked). Expired TTL claims can be taken over automatically without `--force`; use `--force` to take over early.

## Build

Zero external crate dependencies (Rust `std` only):

```bash
cargo build --release
```

## Command Reference

Global flags (accepted anywhere):
- `--json`: JSON output (agents should prefer `--json`)
- `-A`, `--all-projects`: Operate across all registered projects even inside a repo
- `--all`: Include quiet `fresh` projects (`check`) or closed tasks (`tasks`)
- `--root <dir>`: Override workspace directory

| Command | Purpose |
| :--- | :--- |
| `gtd init [--name <alias>] [dir]` | Initialize workspace & register repo (runs `git init` if not yet a git repo; requires `--name` on name conflict) |
| `gtd repos` | List registered repos and active task counts |
| `gtd prune [--dry-run]` | Remove missing repos and orphaned worktree snapshots |
| `gtd check [repo\|.] [-A] [--all]` | Check repos & active tasks (defaults to CWD repo inside a repo) |
| `gtd record [repo] [--if <snapshot>]` | Mark current repo state (`HEAD` + dirty fingerprint) as observed |
| `gtd add [-p <repo>] <title...> [--body <text>\|--stdin] [--attach <file>]... [--reply] [--reply-to <r>]... [--thread <id>]` | Add an open task (title <= 256 chars; put details in `--body`/`--stdin`; optional attachments & auto-reply) |
| `gtd forward <id> <repo>... [--reply] [--reply-to <r>]... [--title <text>] [--token <tok>]` | Forward or fan-out a task envelope (`body` + attachments, preserving `reply_to` and `thread_id`) without exposing contents |
| `gtd show <id> [--export [dir]]` | Show full task details (`body`, `result`, attachments) and optionally export attachments for multimodal agents |
| `gtd tasks [repo\|.] [-A] [--all\|--open] [--thread <id>] [--limit <n>] [--offset <n>]` | List tasks (defaults to CWD repo; `--open` for unclaimed/expired only; `--thread` for admin/human; supports pagination) |
| `gtd claim <id> [--ttl <dur>] [--token <tok>] [--by <label>] [--force\|--release]` | Claim (`[@]`, issues lease token), renew with `--token` (rotates token), take over, or release |
| `gtd close <id> [--reject\|--blocked] [--token <tok>] [--force] [--result <text>\|--stdin] [--attach <file>]...` | Close a task as `done` (`[x]`, default), `rejected` (`[~]`), or `blocked` (`[?]`); requires `--token` if actively claimed |
