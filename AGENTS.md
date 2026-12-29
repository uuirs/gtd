# AGENTS.md — Self-Contained Agent Manual

`gtd` is a local-first project and task management CLI for humans and AI agents (**Share work, not context**).
Any agent without external skills can operate it directly from `gtd --help`.
When modifying `gtd` itself, preserve the storage and read-only contracts in [the current design contracts](docs/DESIGN.md#current-implementation-contracts).

## Separation of Concerns

| Layer | Question | Owner |
| :--- | :--- | :--- |
| **Repo resolution** | Which project owns this working directory? | `gtd` CLI |
| **Task Coordination** | What tasks exist? What is in progress? What is done? | `gtd` CLI |
| **Project Management** | What should we do next? How to prioritize or decompose? | Agent / Human |

## Core Rules

1. **Target projects are strictly read-only**: Git projects are discovered automatically. Use `gtd init --dir [dir]` for explicit directory projects. Never write `gtd` configs, caches, or state into target projects. Never run builds, tests, linters, scripts, or `git fetch` during inspection; all `git` invocations inside `gtd` force `--no-optional-locks`.
2. **CLI-only encapsulation & project isolation**: Interact with `gtd` exclusively through CLI commands. CLI outputs omit local repository paths and internal storage details; stay scoped to the current project and do not inspect other projects or global tasks unless explicitly requested.
3. **Repo-first CWD defaults (no silent fallback)**: Inside any target Git repository (including subdirectories, linked worktrees, and submodules), `gtd tasks`, `gtd add`, `gtd forward`, `gtd show`, `gtd progress`, `gtd close` are scoped to the logical repo and auto-register it. The closest explicit directory or logical Git root wins after resolving symlinks. Outside both, commands fail fast (pass `<repo>`, `-p <repo>`, or `-A` explicitly).
4. **Lock-free task coordination & append-only progress**: Publish tasks via `gtd add` (non-enumerable 6-char hex IDs; supports `--body`/`--stdin` for multi-line details and `--reply`/`--reply-to` to request automatic reply task(s) on close). Transparently forward or fan-out a task envelope (`body` + attachments, preserving `reply_to` and `thread_id`) via `gtd forward <id> <repo>... [--reply]`. Inspect full task details and progress history with `gtd show <id>`. Log start or incremental progress via `gtd progress <id> [note...|--stdin] [--by <label>]` — appends to `progress/<id>.md` with a read-only code anchor (`HEAD`/branch/dirty) and transitions `[ ]` → `[@]` on first report (subsequent reports append only without rewriting `TASKS.md`). Release back to `[ ]` via `gtd progress <id> --release [note...|--stdin]` (preserving `progress/<id>.md` history). Close directly via `gtd close <id> [--reject|--blocked] [--result <text>|--stdin]` using `[x]it!`-aligned statuses (`[ ]` open, `[@]` in progress, `[x]` done, `[~]` rejected, `[?]` blocked). No lease TTL or claim token is required.

## Optional Codex skill

Use `$gtd help` for usage without accessing project data, `$gtd repos` for discovery and `$gtd -p <repo>` for the named project’s five latest handoff entries only. Use `$gtd handoff -p <repo>` to append a targeted session update when requested.

Use `$gtd resume` or `$gtd` for recent handoffs and outstanding tasks, `$gtd next` for a recommendation or `$gtd status` for progress. These prompts do not change tasks or append entries. An explicit `$gtd handoff` authorizes an incremental session entry unless a preview is requested. Skip empty updates.

## Fresh session

Only on explicit request (`$gtd fresh`), follow the current-project handoff workflow below. Stop on failure. After success, a duplicate or no material change, open one independent session in this same project and directory with only `$gtd`. Keep the original open and omit chat history. See `gtd --help` for the skill-free prompt and manual fallback.

## Session handoff

All modes support `gtd repos` for discovery. Only when explicitly requested, use `gtd handoff -p <repo>` for a registered alias. For cross-project writes, use the same alias for the comparison read and append. Keep unrelated project context out.

From the current project, read `gtd resume --handoffs-only --limit 5` when earlier work matters. Use `--since YYYY-MM-DD` for a date window. Verify current code before relying on historical notes; `resume` reports commits and changed files since each entry's automatic code anchor (or `unknown` if missing). With user authorization, compare against recent entries first (same-day body-hash dedup only prevents identical retries; semantic dedup is the agent's job), then append ONLY new decisions, reasons, evidence, and corrections using `gtd handoff --stdin` or `gtd handoff "text"`. Put follow-up actions into tasks with `gtd add` instead of handoff. Do not record facts git can already answer (push status, commit lists, test counts). Keep entries concise (<= 2KB soft limit; larger entries warn on stderr). Omit credentials and raw transcripts. No task ID is required.

Workspace Git is optional: if the GTD workspace is a Git repository, each distinct daily entry commits automatically; otherwise GTD appends atomically with a file lock. Never initialize or push the workspace Git repository on the user's behalf.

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
| `gtd resume [-p <repo>] [--limit N] [--since YYYY-MM-DD] [--handoffs-only]` | Read five recent entries (with code-anchor drift) and outstanding tasks by default. Bare `gtd` is equivalent. |
| `gtd fresh <text>` or `gtd fresh --stdin` | Save a current-project handoff and return manual session steps. Only the host opens sessions. |
| `gtd handoff [-p <repo>] <text>` or `gtd handoff [-p <repo>] --stdin` | Append a local-time entry with an automatic code anchor (auto-commits if workspace is Git) |
| `gtd init [--dir] [--name <alias>] [dir]` | Register an existing Git working tree or use `--dir` for the exact directory without requiring Git. Use `--name` on name conflict. Report [Git errors](README.md#troubleshooting-gtd-init) by code. Check PATH for `git_unavailable`, permissions and ownership for `git_access_denied`, and Git status for `git_detection_failed`. Only suggest manual `git init` for `not_git_repository` if the user intends to create a repo. |
| `gtd repos` | List registered repos and active task counts |
| `gtd prune [--dry-run]` | Remove missing repos, unused attachments, and orphan progress logs |
| `gtd add [-p <repo>] <title...> [--body <text>\|--stdin] [--attach <file>]... [--reply] [--reply-to <r>]... [--thread <id>]` | Add an open task (title <= 256 chars; put details in `--body`/`--stdin`; optional attachments & auto-reply) |
| `gtd forward <id> <repo>... [--reply] [--reply-to <r>]... [--title <text>]` | Forward or fan-out a task envelope (`body` + attachments, preserving `reply_to` and `thread_id`) without exposing contents |
| `gtd show <id> [--export [dir]]` | Show full task details (`body`, `progress` timeline with anchor drift, `result`, attachments) and optionally export attachments |
| `gtd tasks [repo\|.] [-A] [--all\|--open] [--thread <id>] [--limit <n>] [--offset <n>]` | List tasks (defaults to CWD repo; `--open` for `[ ]` only; `--thread` for admin/human; supports pagination) |
| `gtd progress <id> [note...\|--stdin] [--by <label>] [--release]` | Append progress to `progress/<id>.md` with a code anchor (`[ ]` → `[@]`), or `--release` back to `[ ]` preserving history |
| `gtd close <id> [--reject\|--blocked] [--result <text>\|--stdin] [--attach <file>]...` | Close a task as `done` (`[x]`, default), `rejected` (`[~]`), or `blocked` (`[?]`) |
