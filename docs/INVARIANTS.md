# gtd Architecture Invariants

Short, non-binary contract spec for humans, AI agents, and future formal verification (e.g. Kani / Verus). Keep this file concise and check it before changing task storage or CLI commands.

## 1. `TASKS.md` stays a lightweight index
- **Allowed keys only**: `thread`, `created_at`, `updated_at`, `git`, `reply_to`, `body`, `result`, `attach`, `result_attach`. Never add progress logs, lease tokens, or history fields into `TASKS.md`.
- **Single-module ownership**: Only `src/task.rs` may read or write `TASKS.md` (`tasks_path` stays private).
- **No rewrite on incremental progress**: When a task is already `[@]` (`in_progress`), `gtd progress <id> ...` (without `--release`) MUST NOT touch or rewrite `TASKS.md`.
- **Lightweight summary view**: `gtd tasks --json` returns metadata/counts only — never inline `body`, `result`, or `progress`.
- **Soft payload cap**: `body` / `result` > 4KB warn on `stderr` to prefer `--attach` (never fail, never pollute `--json` stdout).

## 2. `progress/<id>.md` and `handoffs/<repo>/YYYY-MM-DD.md` are append-only
- **Task progress (`progress/<id>.md`)**: Every `gtd progress` call appends via `O_APPEND` + file lock + `sync_data`, preserving all prior bytes as an exact prefix. `--release` moves `[@]` → `[ ]` by appending a `release` entry and never clears or truncates the log. `gtd prune` removes orphan logs whose task ID no longer exists in `TASKS.md`.
- **Session handoffs (`handoffs/<repo>/YYYY-MM-DD.md`)**: `gtd handoff` only appends new timestamped entries (with read-only code anchors) and never edits or deletes prior entries; corrections supersede earlier notes by appending a new entry. Same-day identical body hashes are skipped (dedup), entries > 2KB warn on `stderr`, and workspace Git commits (when present) are path-scoped (`--only`) and never pushed or initialized by `gtd`.

## 3. Target repositories are strictly read-only
- Never write configs, caches, or state into target repositories.
- Every `git` invocation against a target repo MUST pass `--no-optional-locks` and stay read-only (`rev-parse`, `rev-list`, `diff`, `status --porcelain`).
