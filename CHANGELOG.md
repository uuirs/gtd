# Changelog

## 0.2.1

- Removed implicit Git auto-registration on ordinary commands so temporary checkouts and separate clones never pollute the workspace registry. Unregistered Git repositories now fail with `not_found` and instruct callers to obtain explicit user authorization before running `gtd init`. Linked Git worktrees of an already registered repository continue to resolve automatically, while separate clones register as distinct projects.
- Added `gtd update <id> --start --if-open` for atomic compare-and-swap claims under the task lock. If the task is already in progress (regardless of owner), it fails with `already_in_progress` without modifying the index or appending any note. Using `--if-open` without `--start` fails with `invalid_argument`.
- Documented explicit registration, linked worktree vs. separate clone behavior, and `--start --if-open` in `gtd init --help`, `gtd update --help`, `AGENTS.md`, `docs/DESIGN.md`, and both READMEs.

## 0.2.0

- Project roles now apply equally in terminals, PTYs and pipelines. The default is Worker. Existing Admin grants remain in effect. Full mode was removed, and legacy `restrict_non_tty`, `require_human_env` and `GTD_HUMAN` settings are ignored. Run task detail and update commands in the owning project.
- Both roles can see the grant and revoke options in `gtd repos --help`. They require explicit user authorization by convention and remain non-interactive.
- Admin projects can now run `gtd remove <project> --with-tasks` for any registered project with explicit user authorization (stated in `gtd remove --help`).
- `install.sh` now defaults to `~/.local/bin`, checks non-interactive `bash` and `zsh` PATH resolution in a clean environment, and prints explicit PATH / system-wide install hints when needed.
- Added the `HANDOFF.md (write-hint)` 50-case LongMemEval-S evaluation (all standard file tools enabled with a neutral `edit`/`write` choice reminder) and expanded `bench/compare.mjs` to a five-arm offline comparison.

## 0.1.0

First release of gtd, a task manager that helps people and AI agents hand off work across sessions and projects.

### Resume unfinished work

- Tasks retain the original request, progress notes, revisions, attachments and final result. A handoff can return work to the queue while preserving the investigation.
- Git snapshots record the commit, branch and working tree state when available. Returning users can review subsequent commits and changed files.
- Checklists support targeted edits and full revisions. The latest version appears first, with the complete history available for review.

### Find a previous solution

- English and Chinese search supports BM25 relevance ranking and literal substring matching across titles, content, results and attachment names.
- Searches can include closed tasks and superseded revisions independently.

### Work across projects

- Projects can send requests with attachments, track direct requests, forward work, ask for clarification and receive results in their own queue.
- Non-interactive coordinators can review cross-project summaries and route requests while the receiving project controls task details and updates.
- Git projects register automatically and linked worktrees share a queue. Ordinary directories can have independent queues. Alias changes preserve task IDs, reply routes and coordinator grants.
- Automation can read JSON output. Workspace maintenance includes a preview of unreferenced attachments before deletion.

### Distribution

Prebuilt binaries cover macOS ARM64, Linux x86_64 (musl) and Linux ARM64 (GNU). Each archive has a SHA-256 checksum.

Users of the experimental repo ID format need a fresh workspace. Set `GTD_ROOT` to a new directory to preserve the previous data.
