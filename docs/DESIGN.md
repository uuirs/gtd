# gtd design

**Share work, not context.** The CLI resolves projects and records task state. Humans and agents decide what to do, how to split it and when to do it. Keep the implementation local, deterministic and Rust std-only.

## Why work survives sessions

A chronological session handoff is a poor index of unfinished work. Three conversations may cover a compiler bug, a layout issue and a plugin. The compiler fix is done. The layout needs another check. The plugin may still be open even if days of unrelated notes have buried it. A daily log forces the next reader to infer which entries still apply. Tracking that separately would duplicate the task lifecycle.

**Starting a conversation creates no obligation to create a task.** Finish a self-contained fix directly. Publish work when coordinating across people or sessions. If that need first becomes clear at the end, create one open task with the current evidence and next step in its body.

For an existing task, record useful checkpoints with `progress`. To stop midway, append a release note describing what changed, what failed and what to verify next. This puts the task back on the open list. After an abrupt exit it remains in progress, visible alongside open tasks. A later reader can inspect the right task by ID regardless of age. Close completed work with its result. Keep lasting design decisions in project documentation.

The default command lists active tasks. There is no separate session lifecycle, daily log, automatic workspace commit or host-specific installer. Old daily files are left untouched. The CLI never imports them as tasks because it cannot tell which entries are still actionable.

## Keep coordination small

- **One verifiable outcome per task.** Cover the edge case, remove the redundant condition and rerun the test in one task. Publish a dependent follow-up after the investigation if its scope is still unknown. Sorting a dependency graph cannot enforce execution order across agents. Enforcement would need rules for pickup, failure, retry and cancellation.
- **Defer tags and stored priorities.** Different agents may call the same source `cr` or `review`. Filtering would need a shared vocabulary and cleanup. Put the source in the body. Choose priorities from current goals.
- **One task per detail operation.** In `progress a0fb46 d10519` the second value is a note. In `forward a0fb46 d10519 backend` it is a destination. In `show a0fb46 --export d10519` it is a directory. Guessing from the ID shape could change existing actions. Multi-ID reads would also need rules for duplicate IDs, export collisions and partial failures. Scan summaries with `tasks`, then compose individual calls in a shell or aggregate JSON in the caller. Revisit if process startup becomes a measured bottleneck.
- **Self-contained help.** Share command definitions across the overview and detailed help. Show only available commands for the caller's access mode.

## Project resolution

The workspace defaults to `~/.gtd`. Precedence is `--root`, then `GTD_ROOT`, then the default. Keep project registration and optional policy in the workspace. The workspace itself is excluded from project discovery.

Git discovery uses read-only `rev-parse`. Submodules resolve through the outermost superproject. Linked worktrees normally share the main repository via the common Git directory. Preserve distinct errors for missing Git, a non-repository, denied access and detection failures. Default initialization validates the target before creating the workspace.

`init --dir` explicitly registers an existing directory. The optional `explicit_dir` marker keeps older Git registrations on Git rules. The deepest explicit ancestor wins over an enclosing checkout. A deeper independent checkout wins over the directory. Fail closed when a nested checkout cannot be resolved. A plain directory can gain its own Git history later without changing identity. Never borrow a parent project's code anchors.

Canonical absolute paths unify shortcuts across platforms without inode tracking. Compare path components. A link leading outside a project confers no access to it. If the saved root redirects, mark it invalid, skip code inspection and keep its alias reserved until explicit removal. Path identity cannot detect ordinary replacement at the same path or track renames.

## Access and routing

**Make the intended workflow the path of least resistance.** A helpful agent that sees a dependency's filesystem path may edit it directly. Show an alias instead so sending a task is the obvious next step. Default to the current project, require explicit scope elsewhere and tailor help to the caller. Omit repository paths, storage locations and private routing fields from summaries. These conventions guide cooperative agents. They do not sandbox a process with filesystem access.

Authorized agents should be able to cover a workflow together. Keep execution with the owning project and give coordinators only the additional visibility needed to route work.

- Workers can list aliases and send work outward, but task reads and updates stay local. Hide thread IDs.
- Coordinators in registered `admin_repos` projects have the ordinary local task lifecycle, including replies. Across projects they can inspect summaries and threads and forward tasks blind. They cannot open, export, update or close external tasks, or forward an external task into their own readable queue. This also applies to a list of destinations. Coordinators may unregister empty projects. They can remove task data only for their own project. Workers cannot remove projects.
- Full mode permits cross-project access. Policy settings control non-interactive restrictions and the optional human environment check.

Every task belongs to a registered project. No alias has special fallback behavior. Validate the full set of destinations and reply recipients under the task lock before dispatch, including inherited recipients on forward and automatic replies on close. Reject a missing project field instead of guessing ownership. Serialize registry changes with task writes so removal cannot invalidate a dispatch.

A disconnected volume is not evidence that a project should be deleted. Require one explicit alias for removal. Refuse if any tasks or reply subscriptions remain unless `--with-tasks` is present. That flag also removes the alias from reply lists so a future project cannot inherit old notifications. Delete only the selected tasks' progress and attachment blobs no other task references. Never remove target files or sweep unrelated workspace data. Write the task index before removing files and registration. An interruption can leave unused files or an empty registration, but cannot leave surviving tasks without an owner.

Forwarding preserves the body, attachment references, thread and reply recipients. Multiple targets receive separate tasks. Closing creates a reply task for each subscriber with the outcome and result attachments. Threads track routing.

## Current implementation contracts

Revisit these decisions with reasons, migration impact and tests.

- **Read-only targets.** Never write configuration or caches into inspected projects or run their code. Git probes use `--no-optional-locks` and read-only operations. Progress captures HEAD, branch and dirty state when available. `show` reports changes since each anchor, with unknown drift for unavailable revisions.
- **Lightweight index.** Only `src/task.rs` accesses `TASKS.md`. Allowed metadata keys are `thread`, `created_at`, `updated_at`, `git`, `reply_to`, `body`, `result`, `attach` and `result_attach`. Keep history out of the index. Listings omit body, result and progress. Titles are limited to 256 characters. Payloads over 4 KB warn on stderr without corrupting JSON.
- **Atomic index writes.** Use an exclusive lockfile with stale-lock recovery, sync the temporary file, rename it and sync the parent. Keep task IDs at six hexadecimal characters.
- **Append-only progress.** Append to `progress/<id>.md` with a file lock and `sync_data`, preserving all prior bytes. The first report moves `[ ]` to `[@]`. Subsequent reports leave the index untouched. Release appends an event and moves `[@]` to `[ ]`. No lease or expiry. Only explicit project deletion with `--with-tasks` removes task logs.
- **Terminal outcomes.** Done `[x]`, rejected `[~]` and blocked `[?]` all close a task. The active list excludes them. Use release for a pause.
