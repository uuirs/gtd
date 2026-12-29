# GTD — Local-First Repo and Task Management CLI

**Share work, not context.**

## 1. Purpose & Design Principles

`gtd` is a minimal, single-entrypoint Rust CLI (zero external crate dependencies) for humans and AI agents to track local Git repositories and coordinate tasks across independent sessions without sharing chat history.

1. **Local-first & zero daemon**: Plain files in `~/.gtd`, no accounts, no cloud backend, no background daemon, no MCP context injection.
2. **Agent-agnostic**: Works with any CLI-capable agent (Codex, Claude, Gemini, Cursor, Aider) or human directly from `gtd --help`.
3. **Read-only on target repos during inspection**: Target repos only need `.git`. Inspection commands never write configs or caches into target repositories, never run builds/tests/linters/scripts/`git fetch`, and force `--no-optional-locks` on every `git` command. `gtd init` requires an existing Git working tree for registration. Invalid targets fail before workspace creation. Targeting the GTD workspace itself only initializes local storage. Neither operation runs `git init`.
4. **CLI-only encapsulation & repo isolation**: CLI outputs omit local repository paths, internal storage file paths, and internal routing metadata (`reply_to`, `git_head`, `claim_token`). Repo-scoped commands default to the current repo; outside a repo they fail fast instead of silently falling back to all repos or `global`.
5. **Atomic lease-token coordination**: Task IDs are non-enumerable 6-char hex hashes. Multi-session claiming uses an `O_CREAT | O_EXCL` lockfile (`.tasks.lock`, with automatic stale-lock recovery after `10s`) plus atomic temp-file `rename`, default TTL leases (`30m`, minimum `1m`), and rotating `claim_token`s.
6. **No embedded LLM**: Deterministic CLI only; analysis, prioritization, and planning stay with the agent or human.

## 2. Responsibility Boundary

- **Repo management (CLI)** — Initialize, register, resolve, list and prune local projects.
- **Task Coordination (CLI)**: Publishing tasks with optional multi-line `--body`/`--stdin`, multimodal `--attach`, and `--reply`/`--reply-to` auto-reply (`add`), blind/transparent envelope forwarding and fan-out (`forward`), paginated/filtered listing (`tasks`), full detail inspection & attachment export (`show`), lease-token `claim` / renew / `--release` / `--force`, and `[x]it!`-aligned closing (`close [--reject|--blocked]`) with optional `--result` and attachments.
- **Project Management (Agent / Human)**: Interpreting code changes, breaking down work, and deciding priorities.

## 3. Workspace Layout (Internal Storage)

Default workspace path resolution: `--root <dir>` → `$GTD_ROOT` → `~/.gtd`.
Agents interact strictly via CLI commands and do not read or edit these files directly.

```text
~/.gtd/
├── .gitignore                   # Ignores .DS_Store, .tasks.lock, .tasks.tmp.*
├── config.toml                  # Optional settings ([runtime], [policy])
├── projects.toml                # Logical repo registry (name, abs path, optional tags)
├── handoffs/<repo>/YYYY-MM-DD.md  # Daily entries in local time, versioned by workspace Git
├── TASKS.md                     # Authoritative local task queue ([x]it! 5-state: [ ] [@] [x] [~] [?])
└── attachments/                 # Content-addressed multimodal attachment blobs (GC'd by `gtd prune`)
```

## 4. Repo Resolution: Subdirectories, Worktrees & Submodules

For registration, `gtd init` distinguishes Git launch failures (`git_unavailable`), missing repositories (`not_git_repository`) and permission or ownership failures (`git_access_denied`). Git runs with `LC_ALL=C` for consistent diagnostics. Other failures return `git_detection_failed` without suggesting initialization. Successful registrations retain `git_initialized: false` for compatibility.

Using a single read-only `git --no-optional-locks rev-parse --show-toplevel --git-dir --git-common-dir --show-superproject-working-tree` invocation:

- **Subdirectories**: Automatically resolve to their enclosing repository.
- **Git Submodules** (including nested submodules): Always attribute to the outermost superproject so one working tree maps to one logical `gtd` repo and tasks never fragment across parent/submodule boundaries.
- **Git Worktrees**:
  - **Shared task queue**: Linked worktrees resolve via `--git-common-dir` to the logical main repo (never registered as separate projects). Tasks created, listed, claimed, or completed from any worktree share the same `@repo` queue.
- **Outside a Git repo**: `tasks`, `add`, `forward`, `show`, `claim`, `close` fail fast rather than falling back to all repos or `global` (pass `<repo>`, `-p <repo>`, or `-A` explicitly).

## 5. Task & Lease Model

- **Non-enumerable IDs & Timestamps**: 6-char SHA-256 hex IDs (e.g. `a3f9c2`), preventing cross-repo ID enumeration, with RFC 3339 UTC `created_at` and `updated_at` timestamps for external orchestrators.
- **Title length limit**: Task titles are capped at 256 characters; longer context belongs in `--body` / `--stdin`.
- **Role-Based Access & Blind Admin Proxy**:
  - All modes allow `repos` discovery and explicit single-project handoff reads and writes. Default scoping limits unrelated context. Task permissions remain independent.
  - `Worker` (non-TTY, or PTY when `[policy].require_human_env = true` without `GTD_HUMAN=1`): strictly scoped to the current repo for `tasks`, `show`, `claim`, `close`, and `forward`; may send tasks outward via `add -p <repo>` or `forward <id> <repo>...`; cannot see or filter by `thread_id`.
  - `AdminNonTty` (repos in `[policy].admin_repos`): operates as a **blind transparent proxy** — can inspect the global board (`repos`, `prune`, `tasks -A [--thread <id>]` titles & metadata only), dispatch via `add`, and transparently forward/re-route or fan-out any unclaimed/expired task via `forward` without opening its contents; `show`, `claim`, and `close` are completely disabled (even on its own repo).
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
- **External Orchestrator JSON Protocol**: All commands support `--json`. On failure under `--json`, `gtd` emits `{"code": "<machine_code>", "error": "<message>"}` to `stderr` with non-zero exit status, using stable codes (`claim_conflict`, `invalid_token`, `already_closed`, `not_found`, `lock_timeout`, `policy_denied`, `git_unavailable`, `not_git_repository`, `git_access_denied`, `git_detection_failed`, `invalid_argument`, `error`).

## 6. Daily handoff log

`gtd resume` (also bare `gtd`) reads five recent entries and outstanding tasks without registration or lock creation. `--handoffs-only` skips task access. Legacy flagged reads retain their old output and warn on stderr. `gtd handoff` requires explicit input for writes and uses the logical repo resolved from the current directory, including worktrees and submodules. An explicit `-p <repo>` resolves one registered alias independently of the current directory for reads and appends. Unknown aliases fail without fallback. No task ID or lease token is required. Read and write operations require the workspace itself to be a Git working tree root. A missing workspace repository returns `handoff_git_required`. GTD never initializes or pushes it.

- **Write** — Append a timestamped Markdown entry to the local calendar day. An HTML comment holds the SHA-256 digest of the body without trailing line breaks. An identical digest on the same day skips the write. Corrections are new entries. No automatic summary or carry-over occurs at midnight.
- **Read** — Select the latest nonempty day by default. `--days N` selects the latest N recorded dates. `--limit N` takes the last N entries within the selection, across all dates if used alone. Display oldest first.
- **Concurrency** — A workspace Git directory file lock serializes GTD handoff operations, including across projects, with a ten-second wait limit. GTD refuses pending changes to the daily path and writes via atomic replacement. A path-limited Git commit keeps unrelated staged changes out. On ordinary commit failure GTD restores the previous file or removes the new one. If a hook or external process changes it, inspect the workspace before retrying. An interrupted process may leave pending edits that also require inspection.

### Optional Codex integration

`gtd install-skill codex` installs embedded instructions and explicit-invocation metadata in the user skill directory independently of project resolution. Codex handles `$gtd help` without project access and maps `$gtd repos` to registry discovery. `$gtd -p <repo>` reads only the named handoff log. `$gtd handoff -p <repo>` targets the same alias for comparison and append. Default context recovery, task recommendations and status remain local. It selects session deltas and recommends work. Rust owns repository scope, task state, deduplication and commits. The integration has no background capture or session hooks.

`gtd fresh` returns manual recovery steps only after an append or duplicate. An explicit `$gtd fresh` sequences current-project handoff and host session creation. A confirmed duplicate or no material change also permits recovery. Failures stop the transition. The new session starts with `$gtd` in the same directory and reconstructs context from GTD without inheriting chat history. CLI help provides equivalent instructions for agents without the skill. Rust has no host dependency.

## 7. Proposal: Opt-in knowledge handoff between sessions

A user can start a fresh session and ask about past work without reopening the old conversation. The daily log supports manual capture and chronological retrieval. Automated lifecycle hooks and topic-based recall remain proposals.

### Capture at session end

1. **Consent.** Saving is off by default. The host asks the user to authorize this session or future sessions in this repo. Check the grant again at write time. Revocation stops future writes. Let the user inspect and delete existing entries separately.
2. **Incremental capture.** On an explicit session end or task handoff, the host asks the agent for only new or corrected decisions, findings, failed approaches and open questions. Prefer the final task response while context is available. Skip empty updates. An idle timer alone never starts paid summarization. Abrupt termination may leave no handoff.
3. **Local documents.** Store short, individually addressable entries in the local repo-scoped GTD store. Include the claim, rationale, relevant evidence (task ID, commit, repo-relative paths or symbols), verification time and conditions for rechecking. Exclude secrets, raw transcripts and bulk tool output. A correction supersedes the old entry. Retrying the same handoff must not duplicate entries.
4. **Evidence.** Capture the relevant commit and paths when available. Flag uncommitted evidence for revalidation.

### Recall from a new session

- Query only the current repo by topic, task or file. Return a bounded list of matching titles, IDs, evidence references and verification dates first. Load a full entry or its supporting files only when needed. The host chooses what to include in the model request.
- Verify relevant paths, symbols and external dependencies on demand. If evidence is unavailable, report unknown validity. Preserve historical decisions even when their implementation changes.
- Example: a new session asks why a retry was capped. Retrieve the decision and its test reference. If the retry code changed, verify the current cap before quoting it. The original rationale remains discoverable.

The host owns lifecycle hooks and consent UI. The agent selects and interprets knowledge. The CLI already stores daily entries. Topic indexing remains a proposed extension. No background daemon, automatic history injection or target-repo writes are required.
