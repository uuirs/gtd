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
- **Task Coordination (CLI)**: Publishing tasks with optional multi-line `--body`/`--stdin`, multimodal `--attach`, and `--reply`/`--reply-to` auto-reply (`add`), blind/transparent envelope forwarding and fan-out (`forward`), paginated/filtered listing (`tasks`), full detail inspection & attachment export (`show`), lease-token `claim` / renew / `--release` / `--force`, and `[x]it!`-aligned closing (`close [--reject|--blocked]`) with optional `--result` and attachments.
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
├── TASKS.md                     # Authoritative local task queue ([x]it! 5-state: [ ] [@] [x] [~] [?])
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
- **Outside a Git repo**: `check`, `tasks`, `add`, `forward`, `show`, `claim`, `close`, and `record` fail fast rather than falling back to all repos or `global` (pass `<repo>`, `-p <repo>`, or `-A` explicitly).

## 5. Task & Lease Model

- **Non-enumerable IDs & Timestamps**: 6-char SHA-256 hex IDs (e.g. `a3f9c2`), preventing cross-repo ID enumeration, with RFC 3339 UTC `created_at` and `updated_at` timestamps for external orchestrators.
- **Title length limit**: Task titles are capped at 256 characters; longer context belongs in `--body` / `--stdin`.
- **Role-Based Access & Blind Admin Proxy**:
  - `Worker` (non-TTY, or PTY when `[policy].require_human_env = true` without `GTD_HUMAN=1`): strictly scoped to the current repo for `check`, `record`, `tasks`, `show`, `claim`, `close`, and `forward`; may send tasks outward via `add -p <repo>` or `forward <id> <repo>...`; cannot see or filter by `thread_id`.
  - `AdminNonTty` (repos in `[policy].admin_repos`): operates as a **blind transparent proxy** — can inspect the global board (`repos`, `prune`, `check -A`, `tasks -A [--thread <id>]` titles & metadata only), dispatch via `add`, and transparently forward/re-route or fan-out any unclaimed/expired task via `forward` without opening its contents; `show`, `claim`, and `close` are completely disabled (even on its own repo).
  - `Full` (interactive human): unrestricted access across all repos and final reply inspection/closing.
- **`[x]it!`-Aligned States**: `[ ]` (`open`), `[@]` (`claimed`), `[x]` (`done`), `[~]` (`rejected`), `[?]` (`blocked`). All three closed states (`done`, `rejected`, `blocked`) terminate the task, release its lease, hide it from default `tasks` listings (visible with `--all`), and trigger corresponding `[reply ...]`, `[rejected ...]`, or `[blocked ...]` auto-replies.
- **Cross-Repo `thread_id` (Admin & Human Only)**: Root tasks default to `thread = id`; `forward` and `close` auto-replies inherit `thread_id`. Visible only in `Full` and `AdminNonTty` modes (supporting `gtd tasks -A --thread <id>` and `gtd add --thread <id>`), omitted for `Worker`.
- **Transparent Envelope Forwarding (`gtd forward`)**: `gtd forward <id> <repo>... [--reply] [--reply-to <r>]... [--title <text>] [--token <tok>]` moves (single target) or fans out (multiple targets, zero-copy attachment refs) a task's `body`, `attachments`, `thread_id`, and existing `reply_to` subscribers without exposing contents. Passing `--reply` appends the forwarding repo to `reply_to` so closing notifies all subscribed parties.
- **Lease TTL & Rotating Tokens**:
  - `gtd claim <id> [--ttl <dur>]` defaults to a `30m` TTL (minimum `1m`) and returns a one-time 12-char `claim_token` (never exposed in `tasks` or `show`).
  - Renewing (`gtd claim <id> --token <tok> [--ttl <dur>]`) validates the current token, refreshes the TTL, and rotates to a **new** `claim_token` (immediately invalidating the old token).
  - Active (non-expired) claims require `--token <tok>` to `--release`, `forward`, or `close` (unless `--force`).
  - Expired TTL claims appear in `gtd tasks --open` and can be taken over automatically without `--force`.
- **Multi-Recipient Auto-Reply (`--reply` / `--reply-to`)**:
  - `reply_to` is stored internally as a deduplicated list of subscriber repos (never exposed to workers).
  - When a task is closed via `gtd close <id> [--reject|--blocked] [--result <text>|--stdin] [--attach <file>]...`, `gtd` atomically appends an `open` reply task (inheriting `thread_id`, `result`, and `result_attachments`) to every subscriber repo (idempotent on repeated `close`; self-reply is rejected).
- **Concurrency & Crash Recovery**: All mutating task commands acquire `.tasks.lock` (`O_CREAT | O_EXCL`) and write via crash-safe `atomic_write` (temp file + `fsync` + atomic `rename` + parent dir `fsync`). Lockfiles older than `10s` (e.g. after `SIGKILL`) are automatically cleaned up to prevent permanent deadlocks.
- **External Orchestrator JSON Protocol**: All commands support `--json`. On failure under `--json`, `gtd` emits `{"code": "<machine_code>", "error": "<message>"}` to `stderr` with non-zero exit status, using stable codes (`claim_conflict`, `invalid_token`, `already_closed`, `not_found`, `lock_timeout`, `snapshot_mismatch`, `policy_denied`, `invalid_argument`, `error`).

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
