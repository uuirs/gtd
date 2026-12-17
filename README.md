# gtd

**Share work, not context.**

A local-first project and task management CLI for humans and AI agents, written in pure Rust with zero external dependencies.

- **Architecture & Spec**: [DESIGN.md](DESIGN.md)
- **Agent Manual**: [AGENTS.md](AGENTS.md) or `gtd --help`

## Why gtd

Switch models, switch agents, or open parallel sessions without re-explaining project state or copying chat history:

- **Project Awareness (read-only)**: Detects which local Git repositories actually changed (`HEAD` + staged index + working tree) so agents skip redundant codebase reads.
- **Task Coordination (atomic, no daemon)**: Publish, atomically claim, release, and complete tasks in human-readable `TASKS.md` across parallel sessions with lockfile conflict protection.
- **Zero-intrusion target repos**: Never writes configs, caches, or metadata into target repositories. Never runs builds, tests, linters, scripts, or `git fetch`. Forces `--no-optional-locks` on every `git` command.
- **Auto-discovery from CWD**: Inside any Git repository, omit `<project>` on `gtd record` or `gtd add` (or pass `.` to `gtd check .` / `gtd tasks .`)—`gtd` detects and auto-registers the repo automatically.
- **Race-free observation**: `gtd check` emits a `snapshot_id`; `gtd record --if <snapshot>` refuses to mark a project `fresh` if anything changed while reading.

## Install

```bash
# From crates.io
cargo install gtd

# Or directly from GitHub
cargo install --git https://github.com/uuirs/gtd
```

## Quick Start

```bash
# Initialize ~/.gtd (idempotent, sets up git and default config.toml)
gtd init

# Discover and register local Git repositories (single repo or parent folder)
gtd scan ~/dev

# Morning review: check changed projects and active tasks
gtd check --json
gtd tasks

# Publish tasks for parallel sessions
gtd add -p my-app "Implement session switching"
gtd add -p other-app "Optimize path resolution"

# Inside a repo directory, <project> is optional (auto-discovered & auto-registered)
cd ~/dev/my-app
gtd add "Fix edge case in parser"
gtd check .
gtd record --if <snapshot_id>

# Parallel agent sessions claim & complete tasks atomically
gtd claim 01 --by codex
gtd done 01
```

## Commands

Global flags: `--json` (machine-readable output), `--root <dir>` (default `$GTD_ROOT` or `~/.gtd`).

- `gtd init` — initialize `~/.gtd`
- `gtd scan <dir...>` — discover and register Git repos
- `gtd check [project|.] [--all]` — check repo changes & active tasks
- `gtd record [project] [--if <snapshot>]` — mark current repo state observed
- `gtd add [-p <project>] <title...>` — add a task
- `gtd tasks [project|.] [--all]` — list tasks
- `gtd claim <id> [--by <who>] [--force|--release]` — claim, take over, or release a task
- `gtd done <id>` — mark a task done

## Running Tests

```bash
cargo test
```

## License

[MIT](LICENSE)
