# GTD — Local-First Repo and Task Management CLI

**Share work, not context.**

## 1. Purpose & Design Principles

`gtd` is a minimal, single-entrypoint Rust CLI (zero external crate dependencies) for humans and AI agents to track local Git repositories and coordinate tasks across independent sessions without sharing chat history.

1. **Local-first & zero daemon**: Plain files in `~/.gtd`, no accounts, no cloud backend, no background daemon, no MCP context injection.
2. **Agent-agnostic**: Works with any CLI-capable agent (Codex, Claude, Gemini, Cursor, Aider) or human directly from `gtd --help`.
3. **Read-only on target repos during inspection**: Target repos only need `.git`. Inspection commands never write configs or caches into target repositories, never run builds/tests/linters/scripts/`git fetch`, and force `--no-optional-locks` on every `git` command. `gtd init` requires an existing Git working tree for registration. Invalid targets fail before workspace creation. Targeting the GTD workspace itself only initializes local storage. Neither operation runs `git init`.
4. **CLI-only encapsulation & repo isolation**: CLI outputs omit local repository paths, internal storage file paths, and internal routing metadata (`reply_to`, `git_head`). Repo-scoped commands default to the current repo; outside a repo they fail fast instead of silently falling back to all repos or `global`.
5. **Lock-free append-only progress & atomic task writes**: Task IDs are non-enumerable 6-char hex hashes. `TASKS.md` mutations use an `O_CREAT | O_EXCL` lockfile (`.tasks.lock`, with automatic stale-lock recovery after `10s`) plus atomic temp-file `rename`. Incremental progress appends to `progress/<id>.md` with automatic read-only Git code anchors, without requiring lease tokens or TTL renewal.
6. **No embedded LLM**: Deterministic CLI only; analysis, prioritization, and planning stay with the agent or human.

## 2. Responsibility Boundary

- **Repo management (CLI)** — Initialize, register, resolve, list and prune local projects.
- **Task Coordination (CLI)**: Publishing tasks with optional multi-line `--body`/`--stdin`, multimodal `--attach`, and `--reply`/`--reply-to` auto-reply (`add`), blind/transparent envelope forwarding and fan-out (`forward`), paginated/filtered listing (`tasks`), full detail inspection & attachment export (`show`), append-only progress and release (`progress [--release]`), and `[x]it!`-aligned closing (`close [--reject|--blocked]`) with optional `--result` and attachments.
- **Project Management (Agent / Human)**: Interpreting code changes, breaking down work, and deciding priorities.

## 3. Workspace Layout (Internal Storage)

Default workspace path resolution: `--root <dir>` → `$GTD_ROOT` → `~/.gtd`.
Agents interact strictly via CLI commands and do not read or edit these files directly.

```text
~/.gtd/
├── .gitignore                   # Ignores .DS_Store, .tasks.lock, .tasks.tmp.*, .handoff.lock
├── config.toml                  # Optional settings ([runtime], [policy])
├── projects.toml                # Logical repo registry (name, abs path, optional tags)
├── handoffs/<repo>/YYYY-MM-DD.md  # Daily entries in local time with code anchors (optionally Git-versioned)
├── TASKS.md                     # Authoritative local task queue ([x]it! 5-state: [ ] [@] [x] [~] [?])
└── attachments/                 # Content-addressed multimodal attachment blobs (GC'd by `gtd prune`)
```

## 4. Repo Resolution: Subdirectories, Worktrees & Submodules

For registration, `gtd init` distinguishes Git launch failures (`git_unavailable`), missing repositories (`not_git_repository`) and permission or ownership failures (`git_access_denied`). Git runs with `LC_ALL=C` for consistent diagnostics. Other failures return `git_detection_failed` without suggesting initialization. Successful registrations retain `git_initialized: false` for compatibility.

Using a single read-only `git --no-optional-locks rev-parse --show-toplevel --git-dir --git-common-dir --show-superproject-working-tree` invocation:

- **Subdirectories**: Automatically resolve to their enclosing repository.
- **Git Submodules** (including nested submodules): Always attribute to the outermost superproject so one working tree maps to one logical `gtd` repo and tasks never fragment across parent/submodule boundaries.
- **Git Worktrees**:
  - **Shared task queue**: Linked worktrees resolve via `--git-common-dir` to the logical main repo (never registered as separate projects). Tasks created, listed, updated via `progress`, or completed from any worktree share the same `@repo` queue.
- **Outside a Git repo**: `tasks`, `add`, `forward`, `show`, `progress`, `close` fail fast rather than falling back to all repos or `global` (pass `<repo>`, `-p <repo>`, or `-A` explicitly).

## 5. Task & Progress Model

- **Non-enumerable IDs & Timestamps**: 6-char SHA-256 hex IDs (e.g. `a3f9c2`), preventing cross-repo ID enumeration, with RFC 3339 UTC `created_at` and `updated_at` timestamps for external orchestrators.
- **Title length limit**: Task titles are capped at 256 characters; longer context belongs in `--body` / `--stdin`.
- **Role-Based Access & Blind Admin Proxy**:
  - All modes allow `repos` discovery and explicit single-project handoff reads and writes. Default scoping limits unrelated context. Task permissions remain independent.
  - `Worker` (non-TTY, or PTY when `[policy].require_human_env = true` without `GTD_HUMAN=1`): strictly scoped to the current repo for `tasks`, `show`, `progress`, `close`, and `forward`; may send tasks outward via `add -p <repo>` or `forward <id> <repo>...`; cannot see or filter by `thread_id`.
  - `AdminNonTty` (repos in `[policy].admin_repos`): operates as a **blind transparent proxy** — can inspect the global board (`repos`, `prune`, `tasks -A [--thread <id>]` titles & metadata only), dispatch via `add`, and transparently forward/re-route or fan-out any active task via `forward` without opening its contents; `show`, `progress`, and `close` are completely disabled (even on its own repo).
  - `Full` (interactive human): unrestricted access across all repos and final reply inspection/closing.
- **`[x]it!`-Aligned States**: `[ ]` (`open`), `[@]` (`in_progress`), `[x]` (`done`), `[~]` (`rejected`), `[?]` (`blocked`). All three closed states (`done`, `rejected`, `blocked`) terminate the task, hide it from default `tasks` listings (visible with `--all`), and trigger corresponding `[reply ...]`, `[rejected ...]`, or `[blocked ...]` auto-replies.
- **Cross-Repo `thread_id` (Admin & Human Only)**: Root tasks default to `thread = id`; `forward` and `close` auto-replies inherit `thread_id`. Visible only in `Full` and `AdminNonTty` modes (supporting `gtd tasks -A --thread <id>` and `gtd add --thread <id>`), omitted for `Worker`.
- **Transparent Envelope Forwarding (`gtd forward`)**: `gtd forward <id> <repo>... [--reply] [--reply-to <r>]... [--title <text>]` moves (single target) or fans out (multiple targets, zero-copy attachment refs) a task's `body`, `attachments`, `thread_id`, and existing `reply_to` subscribers without exposing contents. Passing `--reply` appends the forwarding repo to `reply_to` so closing notifies all subscribed parties.
- **Append-Only Progress Logs (`gtd progress`)**:
  - No lock tokens, lease TTLs, or expiration — recovery from abrupt session exit is handled by append-only progress logs in `progress/<id>.md` paired with automatic read-only Git code anchors (`HEAD`, branch, dirty).
  - `gtd progress <id> [note...|--stdin] [--by <label>]` appends a timestamped entry to `progress/<id>.md` and transitions `[ ]` → `[@]` in `TASKS.md` on the first report; subsequent reports on `[@]` append only to `progress/<id>.md` without rewriting `TASKS.md`.
  - `gtd progress <id> --release [note...|--stdin]` appends a `release` entry to `progress/<id>.md` (preserving all prior progress) and transitions `[@]` → `[ ]`.
  - `gtd resume` and `gtd show <id>` evaluate the stored code anchors against the target repo and report commits/changed files since the last checkpoint. `gtd prune` removes orphan `progress/<id>.md` files.
- **Multi-Recipient Auto-Reply (`--reply` / `--reply-to`)**:
  - `reply_to` is stored internally as a deduplicated list of subscriber repos (never exposed to workers).
  - When a task is closed via `gtd close <id> [--reject|--blocked] [--result <text>|--stdin] [--attach <file>]...`, `gtd` atomically appends an `open` reply task (inheriting `thread_id`, `result`, and `result_attachments`) to every subscriber repo (idempotent on repeated `close`; self-reply is rejected).
- **Concurrency & Crash Recovery**: Mutating `TASKS.md` commands acquire `.tasks.lock` (`O_CREAT | O_EXCL`) and write via crash-safe `atomic_write` (temp file + `fsync` + atomic `rename` + parent dir `fsync`). Lockfiles older than `10s` (e.g. after `SIGKILL`) are automatically cleaned up to prevent permanent deadlocks. Progress appends lock `progress/<id>.md` and flush with `sync_data`.
- **External Orchestrator JSON Protocol**: All commands support `--json`. On failure under `--json`, `gtd` emits `{"code": "<machine_code>", "error": "<message>"}` to `stderr` with non-zero exit status, using stable codes (`already_closed`, `not_found`, `lock_timeout`, `policy_denied`, `git_unavailable`, `not_git_repository`, `git_access_denied`, `git_detection_failed`, `invalid_argument`, `error`).

## 6. Daily handoff log

`gtd resume` (also bare `gtd`) reads five recent entries and outstanding tasks without registration or lock creation. `--handoffs-only` skips task access. `gtd handoff` is strictly write-only, requires explicit input (`<text>` or `--stdin`), and uses the logical repo resolved from the current directory, including worktrees and submodules. An explicit `-p <repo>` resolves one registered alias independently of the current directory for reads and appends. Unknown aliases fail without fallback. No task ID is required. Workspace Git is optional: when the workspace root is a Git repository, GTD commits each new daily entry automatically; otherwise GTD appends atomically under a workspace lock without requiring Git. GTD never initializes or pushes the workspace repository.

- **Scope & Content** — Handoff records only decisions, reasons, evidence (relative paths, symbols, commits), and corrections. Follow-up actions belong in the task queue (`gtd add`). Facts derivable from `git` (push status, commit lists, test counts) should not be duplicated in handoff text. Entries exceeding 2KB emit a soft warning on `stderr` without rejecting the write.
- **Code Anchor** — On write, GTD runs read-only `git --no-optional-locks` commands (`rev-parse`, `status --porcelain`) against the target repository (never writing to it) and stores `head`, `branch`, and `dirty` in the entry's HTML comment marker. On `resume`, GTD evaluates each entry's anchor against the target repository and reports commits since the anchor plus a capped list of changed files (up to 10 files, with overflow count), or `unknown` if the anchor commit is missing.
- **Write & Dedup** — Append a timestamped Markdown entry to the local calendar day. An HTML comment holds the SHA-256 digest of the body (without trailing line breaks) alongside the code anchor metadata. An identical digest on the same day skips the write; this body-hash check only prevents accidental retries, while semantic deduplication is performed by the agent comparing against recent entries before writing. Corrections are new entries. No automatic summary or carry-over occurs at midnight.
- **Read** — Default to the latest five entries when neither `--limit` nor `--since` is provided. `--since YYYY-MM-DD` filters to daily files on or after that date. `--limit N` takes the last N entries within the selection. Display oldest first. JSON output includes `repo`, `days` (rendered Markdown pages), `entries` (structured entries with `anchor` and `since`), and (unless `--handoffs-only`) `tasks`.
- **Concurrency** — A workspace file lock (`.git/gtd-handoff.lock` when Git-backed, `.handoff.lock` otherwise) serializes GTD handoff operations across projects with a ten-second wait limit. Writes use atomic replacement (`atomic_write`). In Git-backed workspaces, GTD refuses pending changes to the daily path and uses a path-limited commit (`git commit --only`) to keep unrelated staged changes out; on ordinary commit failure GTD restores the previous file or removes the new one. If a hook or external process changes it, inspect the workspace before retrying.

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
