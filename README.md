# gtd

**Share work, not context.**

A local-first project and task management CLI for humans and AI agents, written in pure Rust with zero external dependencies.

- **Architecture & Spec**: [docs/DESIGN.md](docs/DESIGN.md)
- **Agent Manual**: [AGENTS.md](AGENTS.md) or `gtd --help`. For one command, use `gtd add --help` or `gtd help add`.

## Why gtd

Switch models, switch agents, or open parallel sessions without re-explaining project state or copying chat history:

- **Task Coordination (lock-free, no daemon)**: Publish tasks with non-enumerable 6-char IDs, append progress logs (`progress/<id>.md`) with automatic read-only code anchors for crash recovery, optionally `--reply` across repos, and finish with crash-safe `fsync` atomic writes.
- **Zero-intrusion target repos**: Never writes configs, caches, or metadata into target repositories during inspection. Never runs builds, tests, linters, scripts, or `git fetch`. Forces `--no-optional-locks` on every `git` command.
- **Encapsulated CLI & least-privilege defaults**: Inside any Git repository (including subdirectories, linked worktrees, and submodules), commands automatically scope to the logical repo. Explicitly registered directories also support current-project commands. Outside both, commands fail fast. CLI outputs omit local paths and internal storage details, and non-TTY invocations (Agent GUIs/CLIs) default to single-repo worker mode (blocking `-A` and `prune`) unless the repo is whitelisted in `[policy].admin_repos`.

## When to Use gtd

Don't put 5-minute micro-steps from a single chat turn into `gtd` — keep those in your session's own checklist. Reach for `gtd` when work crosses a boundary:

- **Capture side-quests without losing flow**: Spot edge cases or refactors mid-feature? Drop them via `gtd add --body ...` without polluting the target repo with temp `TODO.md` files or losing them in old chat history.
- **Hand off across sessions or models**: Let a planning session decompose A, B, C, D with clear acceptance criteria (`--body`), then let fresh sessions or faster models pick them up via `gtd tasks --open` without copying chat context.
- **Recover cleanly from interrupted sessions & cross-repo workflows**: Log start and milestone progress with `gtd progress <id> "note"` (capturing a read-only Git code anchor in `progress/<id>.md`), or dispatch cross-repo requests with `gtd add -p other-repo ... --reply` and receive results & multimodal attachments automatically on completion.

## Install

### Prebuilt Binary (macOS & Linux, no Rust required)

```bash
curl -fsSL https://raw.githubusercontent.com/uuirs/gtd/main/install.sh | sh
```

Install a specific version or custom directory:

```bash
GTD_VERSION=v0.1.0 GTD_INSTALL_DIR=/usr/local/bin curl -fsSL https://raw.githubusercontent.com/uuirs/gtd/main/install.sh | sh
```

### From Source (Cargo)

```bash
# From crates.io
cargo install gtd

# Or directly from GitHub
cargo install --git https://github.com/uuirs/gtd
```

## Quick Start

```bash
# Register an existing Git working tree
cd ~/dev/my-app
gtd init

# List active tasks across the workspace (admin)
gtd tasks -A

# Publish tasks for parallel sessions
gtd add -p my-app "Implement session switching"
gtd add -p other-app "Optimize path resolution" --reply

# Inside a repo directory (or worktree/submodule), commands default to the logical repo
gtd add "Fix edge case in parser" --body "Handle trailing whitespace"
gtd tasks --open

# List registered repos or prune missing ones
gtd repos
gtd prune --dry-run

# Log start/progress (append-only progress/<id>.md + code anchor) and close when done
gtd progress <id> "Starting refactor of parser"
gtd progress <id> "Parser done, adding tests"
gtd close <id> --result "Shipped and verified"
```

### Directory projects

Run `gtd init --dir` in an existing directory or use `gtd init --dir --name research ~/Documents/notes`. No Git repository is required. GTD stores registration in its workspace and leaves the directory untouched. Plain directories are never registered automatically.

The nearest project root wins. A nested Git repository gets its own tasks, and `gtd init --dir ./docs` can give a repository's documentation a separate queue. A directory without its own Git repository has no code anchors. If you later initialize Git there, the alias and tasks stay with that directory.

Registration follows symlinks once and saves the real path. Repointing the shortcut changes which project you enter. If the saved root itself becomes a link to another directory, `gtd repos --json` reports `valid: false`. Restore the original path before using the alias for handoffs. Pruning keeps a redirected registration to prevent accidental reuse.

### Troubleshooting `gtd init`

By default, registration requires an existing Git working tree. On detection failure, GTD exits before creating the workspace or modifying the target. Use `--json` to read the error code on stderr.

| Error code | What to do |
| --- | --- |
| `git_unavailable` | Install Git or check that the executable is on PATH and can run. |
| `not_git_repository` | Select an existing working tree. Run `git init` yourself only if you intend to create a repository. |
| `git_access_denied` | Check directory permissions and repository ownership. |
| `git_detection_failed` | Run `git status` in the target directory to diagnose other Git errors. |

Initializing the GTD storage directory itself requires no Git installation. GTD never runs `git init`.

## Codex skill

Run `gtd install-skill codex` once as your user, from any directory. The binary includes [the skill](skills/gtd/SKILL.md) and its invocation policy. Installation writes to `~/.agents/skills/gtd`. Restart Codex if the skill does not appear. Keep `gtd` on PATH.

Use these prompts in Codex. Unqualified project requests use the current project.

| Prompt | Behavior |
| --- | --- |
| `$gtd resume` or `$gtd` | Read five recent handoff entries and outstanding tasks. Summarize decisions and suggest a next step. |
| `$gtd help` | Show all prompts and their read or write behavior without accessing project data. |
| `$gtd repos` | List registered aliases and active task counts. |
| `$gtd -p <repo>` | Summarize the named project’s five latest handoff entries without querying tasks. |
| `$gtd next` | Recommend an available task without starting it. |
| `$gtd status` | Summarize progress including closed tasks and blockers. |
| `$gtd handoff` | Compare the current session with recent entries and append new information using `gtd handoff --stdin`. Skip empty updates. |
| `$gtd handoff -p <repo>` | Append only session updates relevant to the named project. |
| `$gtd fresh` | Perform a current-project handoff, then start an independent session with `$gtd`. |

Both handoff prompts and `$gtd fresh` can write entries. Ask for a preview to review it first. Resume never registers projects. See [daily handoffs](#daily-handoffs) for workspace setup.

After upgrading GTD, rerun the installer. Identical files are skipped. Review any local changes before using `gtd install-skill codex --force` to replace the bundled files.

For example, `$gtd -p api` reads recent entries and `$gtd handoff -p api` records a session update. Use an alias from `$gtd repos`.

### Fresh session

Ask the agent to run `$gtd fresh` to start over in the same project without copying chat history. The original conversation stays open. A duplicate or an empty update still allows a fresh start. A failed handoff stops the workflow.

The host creates the session. The shell command `gtd fresh "summary"` (or `gtd fresh --stdin`) saves a current-project entry and returns manual steps after success or a duplicate. Without input it shows usage. It never opens a session itself. Agents without the skill can follow `gtd --help` for a read-only recovery prompt. If session creation is unavailable, open a new conversation in the same directory and use that prompt or `$gtd`.

## Daily handoffs

`gtd` and `gtd resume` read the latest five entries and outstanding tasks. JSON includes `repo`, `days`, `entries` (with structured `anchor` and `since` drift metadata), and `tasks`. Use `gtd resume -p api` or `$gtd resume -p api` for a registered project when task access permits. For comparisons or restricted cross-project reads, use `gtd resume -p api --handoffs-only` to omit tasks.

Bare `gtd handoff` shows usage without reading stdin. `handoff` is write-only; use `gtd resume` (with `--limit N` and/or `--since YYYY-MM-DD`) for reads.

Agents can follow the session handoff workflow in `gtd --help` without installing a skill. When asked to record a handoff, compare the session against recent entries first (same-day body-hash dedup only prevents identical retries; semantic dedup is the agent's job), then send ONLY new decisions, reasons, evidence (relative paths/symbols/commits), and corrections to `gtd handoff --stdin --json`. Put follow-up actions and remaining work into tasks via `gtd add` instead of handoff. Do not record facts `git` can already answer (push status, commit lists, test counts). Skip empty updates. Entries larger than 2KB emit a warning on stderr (soft limit, not rejected).

All modes can list registered aliases with `gtd repos` and read or append one named handoff from any directory. Use an existing alias. Unknown aliases fail without fallback. A bare positional argument is always a message. Task access rules still apply.

```bash
gtd repos --json
gtd resume -p api --handoffs-only --limit 5
gtd handoff -p api "Client retry cap set to 3 (src/retry.rs) to avoid cascading timeouts."
gtd add -p api "Verify timeout behavior under burst load"
```

Use `gtd handoff` inside a project to leave verifiable decisions, reasons, evidence, and corrections for a new session. No task or prior read is required. The current project and its linked worktrees share the same log. On write, GTD automatically captures a read-only code anchor (`HEAD`, branch, and dirty flag via `git --no-optional-locks`) in the entry metadata without modifying the target repository. On `gtd resume`, each entry shows how many commits and which files changed since that anchor (capped at 10 files), or `unknown` if the anchor commit is missing.

Workspace Git is optional. If the GTD workspace itself is a Git repository (e.g. `git init ~/.gtd` with a configured author identity), GTD automatically commits only the updated daily file and never pushes (normal Git hooks apply). If the workspace is not a Git repository, GTD still locks and atomically appends to the daily file without requiring Git.

```bash
gtd handoff "Retry cap is 3 (src/retry.rs) because upstream drops connections after 30s."
gtd handoff --stdin <<'EOF'
- Decision: cap retries at 3 in src/retry.rs.
- Correction: timeout budget is per-attempt, not total.
EOF

gtd resume --limit 5                  # last five entries across days
gtd resume --since 2026-12-01         # all entries on or after 2026-12-01
gtd resume --since 2026-12-01 --limit 5 --json
```

Each new entry appends to `handoffs/<repo>/YYYY-MM-DD.md` in the workspace using local time. Repeating the exact same text on the same day skips the write (body-hash dedup only prevents accidental retries; semantic dedup is up to the agent). Trailing line breaks are ignored. Append a correction to supersede an earlier entry. Avoid secrets and raw transcripts.

Reads return the selected entries in chronological order. JSON reads contain `repo`, `days` (rendered Markdown strings, empty array if none), and `entries` (structured entries with `anchor` and `since`). Writes return `repo`, `appended`, `committed`, and `anchor` (when available). In a Git-backed workspace, if the daily file has pending edits, resolve those edits before retrying.

## Commands

Global flags: `--json` (machine-readable output), `-A` / `--all-projects` (operate across all projects even inside a repo), `--all` (include closed tasks), `--root <dir>` (override workspace directory).

- `gtd init [--dir] [--name <alias>] [dir]` — discover the logical Git root or register an exact directory with `--dir`.
- [`gtd handoff`](#daily-handoffs) — read with `gtd resume` or append with a quoted message or `--stdin`.
- `gtd repos` — list registered repos and active task counts
- `gtd prune [--dry-run]` — remove missing repos, unused attachments, and orphan progress logs
- `gtd add [-p <repo>] <title...> [--body <text>|--stdin] [--attach <file>]... [--reply] [--reply-to <repo>]... [--thread <id>]` — add a task (title max 256 chars; put details in `--body`/`--stdin`; optional attachments & auto-reply)
- `gtd forward <id> <repo>... [--reply] [--reply-to <repo>]... [--title <text>]` — forward or fan-out a task envelope (`body` + attachments, preserving `reply_to` and `thread_id`) to target repo(s) without opening contents
- `gtd show <id> [--export [dir]]` — show full task details (`body`, `progress` timeline with anchor drift, `result`, attachments) and optionally export attachments to a directory
- `gtd tasks [repo|.] [-A] [--all|--open] [--thread <id>] [--limit <n>] [--offset <n>]` — list tasks (defaults to CWD repo; supports `--open`, `--thread` for admin/human, and pagination)
- `gtd progress <id> [note...|--stdin] [--by <label>] [--release]` — append progress to `progress/<id>.md` with a code anchor (`[ ]` → `[@]`), or `--release` back to `[ ]` preserving history
- `gtd close <id> [--reject|--blocked] [--result <text>|--stdin] [--attach <file>]...` — close a task as `done` (`[x]`, default), `rejected` (`[~]`), or `blocked` (`[?]`) (optional result & attachments)

## Running Tests

```bash
cargo test
```

## License

[MIT](LICENSE)
