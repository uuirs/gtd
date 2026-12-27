# GTD — Local-First Repo and Task Management CLI

**Share work, not context.**

## 1. Purpose & Design Principles

`gtd` is a minimal, single-entrypoint Rust CLI (zero external crate dependencies) for humans and AI agents to track local Git repositories and coordinate tasks across independent sessions without sharing chat history.

1. **Local-first & zero daemon**: Plain files in `~/.gtd`, no accounts, no cloud backend, no background daemon, no MCP context injection.
2. **Agent-agnostic**: Works with any CLI-capable agent (Codex, Claude, Gemini, Cursor, Aider) or human directly from `gtd --help`.
3. **Read-only on target repos during inspection**: Target repos only need `.git`. Inspection commands never write configs or caches into target repositories, never run builds/tests/linters/scripts/`git fetch`, and force `--no-optional-locks` on every `git` command. (Only explicit `gtd init` runs `git init -b main` if invoked on a non-git directory.)
4. **CLI-only encapsulation & repo isolation**: CLI outputs omit local repository paths, internal storage file paths, and internal routing metadata (`reply_to`, `git_head`, `claim_token`). Commands inside a repo stay strictly scoped to that repo; outside a repo they fail fast instead of silently falling back to all repos or `global`.
5. **Atomic lease-token coordination**: Task IDs are non-enumerable 6-char hex hashes. Multi-session claiming uses an `O_CREAT | O_EXCL` lockfile (`.tasks.lock`, with automatic stale-lock recovery after `10s`) plus atomic temp-file `rename`, default TTL leases (`30m`, minimum `1m`), and rotating `claim_token`s.
6. **No embedded LLM**: Deterministic CLI only; analysis, prioritization, and planning stay with the agent or human.
7. **Progressive disclosure**: `gtd check` defaults to outputting only repos where `needs_attention` is `true`, keeping quiet `fresh` repos out of context.

## 2. Responsibility Boundary

- **Repo Awareness (CLI)**: Repo initialization & registration (`init [--name <alias>] [dir]` + CWD auto-registration), read-only listing (`repos`), cleanup (`prune`), Git snapshots & incremental change detection (`check`), and race-free observation anchors (`record --if <snapshot>`).
- **Task Coordination (CLI)**: Publishing tasks with optional multi-line `--body`/`--stdin` and `--reply` auto-reply (`add`), paginated/filtered listing (`tasks`), full detail inspection (`show`), lease-token `claim` / renew / `--release` / `--force`, and completion with optional `--result` (`done`).
- **Project Management (Agent / Human)**: Interpreting code changes, breaking down work, and deciding priorities.

## 3. Workspace Layout (Internal Storage)

Default workspace path resolution: `--root <dir>` → `$GTD_ROOT` → `~/.gtd`.
Agents interact strictly via CLI commands and do not read or edit these files directly.

```text
~/.gtd/
├── .git/                        # Version-controlled by `gtd init`
├── .gitignore                   # Ignores .DS_Store, .tasks.lock, .tasks.tmp.*
├── config.toml                  # Optional settings ([runtime], [scan], [git], [code], [policy])
├── projects.toml                # Logical repo registry (name, abs path, optional tags)
├── TASKS.md                     # Authoritative local task queue (open / claimed / done)
├── attachments/                 # Content-addressed multimodal attachment blobs (GC'd by `gtd prune`)
└── views/
    ├── <repo>.md                # Main worktree observation snapshot
    └── worktrees/
        └── <repo>/<wt>.md       # Per-linked-worktree isolated observation snapshot
```

## 4. Repo Resolution: Subdirectories, Worktrees & Submodules

Using a single read-only `git --no-optional-locks rev-parse --show-toplevel --git-dir --git-common-dir --show-superproject-working-tree` invocation:

- **Subdirectories**: Automatically resolve to their enclosing repository.
- **Git Submodules** (including nested submodules): Always attribute to the outermost superproject so one working tree maps to one logical `gtd` repo and tasks never fragment across parent/submodule boundaries.
- **Git Worktrees**:
  - **Shared task queue**: Linked worktrees resolve via `--git-common-dir` to the logical main repo (never registered as separate projects). Tasks created, listed, claimed, or completed from any worktree share the same `@repo` queue.
  - **Isolated snapshots**: `gtd check` and `gtd record` store per-worktree snapshots under `views/worktrees/<repo>/<wt>.md` so parallel agents on different worktrees do not overwrite each other's freshness state. A newly created linked worktree with no own snapshot yet inherits `fresh` when its `HEAD + dirty_hash` match the main worktree's recorded state.
  - **Cleanup**: `gtd prune` removes both missing repos and orphaned worktree snapshots.
- **Outside a Git repo**: `check`, `tasks`, `add`, `show`, `claim`, `done`, and `record` fail fast rather than falling back to all repos or `global` (pass `<repo>`, `-p <repo>`, or `-A` explicitly).

## 5. Task & Lease Model

- **Non-enumerable IDs**: 6-char SHA-256 hex IDs (e.g. `a3f9c2`), preventing cross-repo ID enumeration.
- **Title length limit**: Task titles are capped at 256 characters; longer context belongs in `--body` / `--stdin`.
- **Repo-scoped access & titles-only listing**: `gtd tasks --json` returns compact summaries (title + metadata, omitting `body`/`result`). Inside a repo (without `-A`), `show`, `claim`, and `done` only access tasks belonging to the current repo. Non-TTY sessions (and PTY sessions when `[policy].require_human_env = true` without `GTD_HUMAN=1`) default to `Worker` mode; repos listed in `[policy].admin_repos` run in `AdminNonTty` mode, which can list titles across repos (`tasks -A`) and inspect repo status (`check -A`, `repos`) without accessing other repos' task contents (`show`/`claim`/`done` with `-A`).
- **States**: `[ ]` (`open`), `[~]` (`claimed`), `[x]` (`done`).
- **Lease TTL & Rotating Tokens**:
  - `gtd claim <id> [--ttl <dur>]` defaults to a `30m` TTL (minimum `1m`) and returns a one-time 12-char `claim_token` (never exposed in `tasks` or `show`).
  - Renewing (`gtd claim <id> --token <tok> [--ttl <dur>]`) validates the current token, refreshes the TTL, and rotates to a **new** `claim_token` (immediately invalidating the old token).
  - Active (non-expired) claims require `--token <tok>` to `--release` or `done` (unless `--force`).
  - Expired TTL claims appear in `gtd tasks --open` and can be taken over automatically without `--force`.
- **Optional Auto-Reply (`--reply` / `--reply-to`)**:
  - When repo A dispatches a cross-repo task to repo B with `--reply`, `reply_to` is stored internally (never exposed to B).
  - When B runs `gtd done <id> [--result <text>|--stdin]`, `gtd` atomically appends an `open` reply task to `@A` containing B's result summary (idempotent on repeated `done`; self-reply is rejected).
- **Concurrency & Crash Recovery**: All mutating task commands acquire `.tasks.lock` (`O_CREAT | O_EXCL`) and write via temp file + atomic `rename`. Lockfiles older than `10s` (e.g. after `SIGKILL`) are automatically cleaned up to prevent permanent deadlocks.

## 6. Freshness & Snapshot Model

1. **`missing`**: Target path does not exist, is not a valid Git work tree, or Git inspection failed.
2. **`unobserved`**: No view exists for this repo/worktree (or no `observed_head` recorded, and no matching main-worktree `fresh` state to inherit).
3. **Current snapshot fingerprint (read-only)**:
   - `current_head`: `git --no-optional-locks rev-parse HEAD` (`EMPTY` if no commits).
   - `current_dirty_hash`: From `git --no-optional-locks status --porcelain=v1 -uall -z`. `"clean"` when clean; otherwise SHA-256 over staged/conflicted index entries (`git --no-optional-locks ls-files --stage -z`), sorted dirty entries, and working-tree file contents (files > `max_hash_file_bytes` fall back to `size + mtime`).
   - `snapshot_id`: 16-char SHA-256 prefix over `(current_head, current_dirty_hash)`, verified by `gtd record --if <snapshot>` to prevent check → record races.
4. **Result**:
   - `current_head == observed_head && current_dirty_hash == observed_dirty_hash` → **`fresh`** (`needs_code_read: false`: local Git state is unchanged, so code re-reading can be skipped).
   - Otherwise → **`stale`** (`needs_code_read: true`) with `stale_reason` (`head_changed` | `dirty_changed` | `both`).
   - **`needs_attention`**: `needs_code_read || open_tasks > 0 || claimed_tasks > 0 || error.is_some()`.

## 7. Read-Only Safety Guarantees (Target Repos)

- **Git**: Every inspection invocation injects `--no-optional-locks` and uses read-only commands only (`rev-parse`, `symbolic-ref`, `status`, `log`, `diff`, `rev-list`, `merge-base`, `stash list`, `ls-files`). Failures in `git status` or `ls-files --stage` propagate as errors rather than falling back to `clean`.
- **Code scan**: Reads only Git-tracked files via `git ls-files -z` with read-only `File::open` (sniffing the first `binary_sniff_bytes`, default `8000`, for NUL bytes), automatically respecting `.gitignore` and never executing project compilers, test runners, or scripts.
