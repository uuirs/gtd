# AGENTS.md — Self-Contained Agent Manual

`gtd` is a local-first project and task management CLI for humans and AI agents (**Share work, not context**).
Any agent without external skills can operate it directly from `gtd --help`.

## Separation of Concerns

| Layer | Question | Owner |
| :--- | :--- | :--- |
| **Repo resolution** | Which project owns this working directory? | `gtd` CLI |
| **Task Coordination** | What tasks exist? Who claimed them? What is done? | `gtd` CLI |
| **Project Management** | What should we do next? How to prioritize or decompose? | Agent / Human |

## Core Rules

1. **Target projects are strictly read-only**: The only prerequisite is a `.git` repository. Never write `gtd` configs, caches, or state into target projects. Never run builds, tests, linters, scripts, or `git fetch` during inspection; all `git` invocations inside `gtd` force `--no-optional-locks`.
2. **CLI-only encapsulation & project isolation**: Interact with `gtd` exclusively through CLI commands. CLI outputs omit local repository paths and internal storage details; stay scoped to the current project and do not inspect other projects or global tasks unless explicitly requested.
3. **Repo-first CWD defaults (no silent fallback)**: Inside any target Git repository (including subdirectories, linked worktrees, and submodules), `gtd tasks`, `gtd add`, `gtd forward`, `gtd show`, `gtd claim`, `gtd close` are scoped to the logical repo and auto-register it. Outside a Git repository, they fail fast rather than falling back to all repos or `global` (pass `<repo>`, `-p <repo>`, or `-A` explicitly).
4. **Atomic multi-session task coordination**: Publish tasks via `gtd add` (non-enumerable 6-char hex IDs; supports `--body`/`--stdin` for multi-line details and `--reply`/`--reply-to` to request automatic reply task(s) on close). Transparently forward or fan-out a task envelope (`body` + attachments, preserving `reply_to` and `thread_id`) via `gtd forward <id> <repo>... [--reply]`. Inspect full task details with `gtd show <id>`. Claim atomically with `gtd claim <id> [--ttl <dur>]` — defaults to a `30m` TTL (minimum `1m`) and issues a lease `claim_token` (never shown in `tasks`/`show`). Renew with `gtd claim <id> --token <tok> [--ttl <dur>]` (rotates to a new token); release with `gtd claim <id> --release --token <tok>`; close with `gtd close <id> [--reject|--blocked] --token <tok> [--result <text>|--stdin]` using `[x]it!`-aligned statuses (`[ ]` open, `[@]` claimed, `[x]` done, `[~]` rejected, `[?]` blocked). Expired TTL claims can be taken over automatically without `--force`; use `--force` to take over early.

## Optional Codex skill

Use `$gtd help` for usage without accessing project data, `$gtd repos` for discovery and `$gtd -p <repo>` for the named project’s five latest handoff entries only. Use `$gtd handoff -p <repo>` to append a targeted session update when requested.

Use `$gtd resume` or `$gtd` for recent handoffs and outstanding tasks, `$gtd next` for a recommendation or `$gtd status` for progress. These prompts do not change tasks or append entries. An explicit `$gtd handoff` authorizes an incremental session entry unless a preview is requested. Skip empty updates.

## Fresh session

Only on explicit request (`$gtd fresh`), follow the current-project handoff workflow below. Stop on failure. After success, a duplicate or no material change, open one independent session in this same project and directory with only `$gtd`. Keep the original open and omit chat history. See `gtd --help` for the skill-free prompt and manual fallback.

## Session handoff

All modes support `gtd repos` for discovery. Only when explicitly requested, use `gtd handoff -p <repo>` for a registered alias. For cross-project writes, use the same alias for the comparison read and append. Keep unrelated project context out.

From the current project, read `gtd resume --handoffs-only --limit 5` when earlier work matters. Use `--days N` for a wider window. Verify current code before relying on historical notes. With user authorization, append only new decisions, evidence, corrections and remaining work using `gtd handoff --stdin` or `gtd handoff "text"`. Omit credentials and raw transcripts. No task ID or claim token is required.

Each distinct daily entry commits automatically in the GTD workspace. If `handoff_git_required` is returned, tell the user to initialize Git in their workspace themselves (`git init ~/.gtd` by default). Never initialize or push it on their behalf.

## Build

Zero external crate dependencies (Rust `std` only):

```bash
cargo build --release
```

## Command Reference

Global flags (accepted anywhere):
- `--json`: JSON output (agents should prefer `--json`)
- `-A`, `--all-projects`: Operate across all registered projects even inside a repo
- `--all`: Include closed tasks in `tasks`.
- `--root <dir>`: Override workspace directory

| Command | Purpose |
| :--- | :--- |
| `gtd install-skill codex [--force]` | Install the bundled user skill in `~/.agents/skills/gtd`. Use `--force` to replace differing files. |
| `gtd resume [-p <repo>] [--days N] [--limit N] [--handoffs-only]` | Read five recent entries and outstanding tasks by default. Bare `gtd` is equivalent. |
| `gtd fresh <text>` or `gtd fresh --stdin` | Save a current-project handoff and return manual session steps. Only the host opens sessions. |
| `gtd handoff [-p <repo>] <text>` or `gtd handoff [-p <repo>] --stdin` | Append a local-time entry and commit only that file |
| `gtd init [--name <alias>] [dir]` | Register an existing Git working tree. Use `--name` on name conflict. Report [Git errors](README.md#troubleshooting-gtd-init) by code. Check PATH for `git_unavailable`, permissions and ownership for `git_access_denied`, and Git status for `git_detection_failed`. Only suggest manual `git init` for `not_git_repository` if the user intends to create a repo. |
| `gtd repos` | List registered repos and active task counts |
| `gtd prune [--dry-run]` | Remove missing repos |
| `gtd add [-p <repo>] <title...> [--body <text>\|--stdin] [--attach <file>]... [--reply] [--reply-to <r>]... [--thread <id>]` | Add an open task (title <= 256 chars; put details in `--body`/`--stdin`; optional attachments & auto-reply) |
| `gtd forward <id> <repo>... [--reply] [--reply-to <r>]... [--title <text>] [--token <tok>]` | Forward or fan-out a task envelope (`body` + attachments, preserving `reply_to` and `thread_id`) without exposing contents |
| `gtd show <id> [--export [dir]]` | Show full task details (`body`, `result`, attachments) and optionally export attachments for multimodal agents |
| `gtd tasks [repo\|.] [-A] [--all\|--open] [--thread <id>] [--limit <n>] [--offset <n>]` | List tasks (defaults to CWD repo; `--open` for unclaimed/expired only; `--thread` for admin/human; supports pagination) |
| `gtd claim <id> [--ttl <dur>] [--token <tok>] [--by <label>] [--force\|--release]` | Claim (`[@]`, issues lease token), renew with `--token` (rotates token), take over, or release |
| `gtd close <id> [--reject\|--blocked] [--token <tok>] [--force] [--result <text>\|--stdin] [--attach <file>]...` | Close a task as `done` (`[x]`, default), `rejected` (`[~]`), or `blocked` (`[?]`); requires `--token` if actively claimed |
