# gtd

**Share work, not context.**

A local-first project and task management CLI for humans and AI agents, written in pure Rust with zero external dependencies.

- **Architecture & Spec**: [DESIGN.md](DESIGN.md)
- **Agent Manual**: [AGENTS.md](AGENTS.md) or `gtd --help`

## Why gtd

Switch models, switch agents, or open parallel sessions without re-explaining project state or copying chat history:

- **Task Coordination (atomic, no daemon)**: Publish, atomically claim (default `30m` lease TTL with rotating `claim_token`), release, and complete tasks with non-enumerable 6-char IDs, optional `--reply` auto-replies, and crash-safe `fsync` atomic writes.
- **Zero-intrusion target repos**: Never writes configs, caches, or metadata into target repositories during inspection. Never runs builds, tests, linters, scripts, or `git fetch`. Forces `--no-optional-locks` on every `git` command.
- **Encapsulated CLI & least-privilege defaults**: Inside any Git repository (including subdirectories, linked worktrees, and submodules), commands automatically scope to the logical repo. Outside a Git repo, commands fail fast (no silent global fallback). CLI outputs omit local paths and internal storage details, and non-TTY invocations (Agent GUIs/CLIs) default to single-repo worker mode (blocking `-A`, `repos`, `prune`, and `--force`) unless the repo is whitelisted in `[policy].admin_repos`.

## When to Use gtd

Don't put 5-minute micro-steps from a single chat turn into `gtd` — keep those in your session's own checklist. Reach for `gtd` when work crosses a boundary:

- **Capture side-quests without losing flow**: Spot edge cases or refactors mid-feature? Drop them via `gtd add --body ...` without polluting the target repo with temp `TODO.md` files or losing them in old chat history.
- **Hand off across sessions or models**: Let a planning session decompose A, B, C, D with clear acceptance criteria (`--body`), then let fresh sessions or faster models pick them up via `gtd tasks --open` without copying chat context.
- **Run parallel worktrees & cross-repo workflows**: Open multiple Git worktrees to `claim` and execute tasks concurrently (atomic lock + rotating lease token), or dispatch cross-repo requests with `gtd add -p other-repo ... --reply` and receive results & multimodal attachments automatically on completion.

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

# Parallel agent sessions claim (returns lease token), renew (rotates token), & complete
gtd claim 01 --ttl 30m
gtd claim 01 --token <tok> --ttl 30m
gtd close <id> --token <new_tok> --result "Shipped and verified"
```

### Troubleshooting `gtd init`

Registration requires an existing Git working tree. On detection failure, GTD exits before creating the workspace or modifying the target. Use `--json` to read the error code on stderr.

| Error code | What to do |
| --- | --- |
| `git_unavailable` | Install Git or check that the executable is on PATH and can run. |
| `not_git_repository` | Select an existing working tree. Run `git init` yourself only if you intend to create a repository. |
| `git_access_denied` | Check directory permissions and repository ownership. |
| `git_detection_failed` | Run `git status` in the target directory to diagnose other Git errors. |

Initializing the GTD storage directory itself requires no Git installation. GTD never runs `git init`.

## Commands

Global flags: `--json` (machine-readable output), `-A` / `--all-projects` (operate across all projects even inside a repo), `--all` (include closed tasks), `--root <dir>` (override workspace directory).

- `gtd init [--name <alias>] [dir]` — register an existing Git working tree. If you want to create a new repository, run `git init` in the target directory first.
- `gtd repos` — list registered repos and active task counts
- `gtd prune [--dry-run]` — remove missing repos
- `gtd add [-p <repo>] <title...> [--body <text>|--stdin] [--attach <file>]... [--reply] [--reply-to <repo>]... [--thread <id>]` — add a task (title max 256 chars; put details in `--body`/`--stdin`; optional attachments & auto-reply)
- `gtd forward <id> <repo>... [--reply] [--reply-to <repo>]... [--title <text>] [--token <tok>] [--force]` — forward or fan-out a task envelope (`body` + attachments, preserving `reply_to` and `thread_id`) to target repo(s) without opening contents
- `gtd show <id> [--export [dir]]` — show full task details (`body`, `result`, attachments) and optionally export attachments to a directory
- `gtd tasks [repo|.] [-A] [--all|--open] [--thread <id>] [--limit <n>] [--offset <n>]` — list tasks (defaults to CWD repo; supports `--open`, `--thread` for admin/human, and pagination)
- `gtd claim <id> [--ttl <dur>] [--token <tok>] [--by <label>] [--force|--release]` — claim (`[@]`, default TTL `30m`, min `1m`; issues lease token), renew with `--token` (rotates token), take over, or release
- `gtd close <id> [--reject|--blocked] [--token <tok>] [--force] [--result <text>|--stdin] [--attach <file>]...` — close a task as `done` (`[x]`, default), `rejected` (`[~]`), or `blocked` (`[?]`) (requires `--token` if actively claimed; optional result & attachments)

## Running Tests

```bash
cargo test
```

## License

[MIT](LICENSE)
