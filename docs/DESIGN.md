# gtd design

**Share work, not context.** The CLI resolves projects and records task state. Humans and agents decide what to do, how to split it and when to do it. Keep the implementation local, deterministic and Rust std-only.

## Design for attention and autonomy

**Attention is a resource.** Guide agents through what they see. A requester’s identity can invite guesses about intent, searches for another project’s code or unnecessary follow-up. Even a denied lookup costs attention. Show each role the information it needs to make its next decision. Keep access checks independent of these choices.

**A task should be executable without knowing who requested it.** Include the deliverable, inputs, constraints and a way to verify the result. Keep local notes, code anchors and exploratory work in the executing project. If a prerequisite is missing, reporting the blocker is a valid outcome. The requester can revise the task and dispatch it again.

**Requests are self-contained. Responses carry their request.** Each request and response should make sense in a fresh session. The requester needs the original requirements to interpret a question and decide what to change. The executor should be able to handle a revised request on its own. Start a fresh task without a previous-task link or automatic replay of earlier attempts. The requester carries the intent across rounds.

**Within a project, continue the work. Across projects, exchange deliverables.** Local sessions share a queue and a task history. Record findings with `update` and hand off unfinished work with `update --release` so the next session can use the same ID, notes and code anchors. Across projects, each request can end with a response. A new decision starts a new request.

**Each project owns its deliverable.** A project that supplies an interface specification has completed its assignment even if the implementation that depends on it remains blocked. Related tasks can have different outcomes. A shared thread alone says nothing about overall completion.

**Give coordinators a broader view of collaboration.** A coordinator may need to know who sent a request to decide where a question belongs. An executor can deliver a result without seeing the subscriber list. Keep coordination grounded in explicitly delivered requests, questions, results and permitted summaries. External code, private progress and local paths stay outside that view.

A coordinator can ask each newly discovered project for a short description of its responsibilities, exclusions and required inputs. It can maintain that knowledge in its own project and use it to route future work. The CLI handles delivery while the coordinator interprets the request.

## Why work survives sessions

A chronological session handoff is a poor index of unfinished work. Three conversations may cover a compiler bug, a layout issue and a plugin. The compiler fix is done. The layout needs another check. The plugin may still be open even if days of unrelated notes have buried it. A daily log forces the next reader to infer which entries still apply. Tracking that separately would duplicate the task lifecycle.

**Starting a conversation creates no obligation to create a task.** Finish a self-contained fix directly. Publish work when coordinating across people or sessions. If that need first becomes clear at the end, create one open task with the current evidence and next step in its body.

For an existing task, append checkpoints with `update`. A session can end while work remains in progress. Record what changed, what failed and what to verify next. Only use `update --release` when making work available for another worker. Close when the requested outcome is verified. A separate follow-up can remain open if it is independent of that outcome.

The default command lists active tasks. There is no separate session lifecycle, daily log, automatic workspace commit or host-specific installer. Old daily files are left untouched. The CLI never imports them as tasks because it cannot tell which entries are still actionable.

## Keep coordination small

- **One verifiable outcome per task.** Cover the edge case, remove the redundant condition and rerun the test in one task. Publish a dependent follow-up after the investigation if its scope is still unknown. Sorting a dependency graph cannot enforce execution order across agents. Enforcement would need rules for pickup, failure, retry and cancellation.
- **Defer tags and stored priorities.** Different agents may call the same source `cr` or `review`. Filtering would need a shared vocabulary and cleanup. Put the source in the body. Choose priorities from current goals.
- **One task per detail operation.** In `update a0fb46 d10519` the second value is a note. In `forward a0fb46 d10519 backend` it is a destination. In `show a0fb46 --export d10519` it is a directory. Guessing from the ID shape could change existing actions. Multi-ID reads would also need rules for duplicate IDs, export collisions and partial failures. Scan summaries with `tasks`, then compose individual calls in a shell or aggregate JSON in the caller. Revisit if process startup becomes a measured bottleneck.
- **Self-contained help.** Share command definitions across the overview and detailed help. Show the version and active mode (`Worker` or `Admin`) on the first line of global and command help. Worker help and usage hints omit `--root`, `init --dir/--name`, `repos --rename`, `ask --reply-to`, `forward --no-inherit-reply/--reply-to` and `update --by`. Workers can still pass these flags explicitly. Both roles see `--grant-admin` and `--revoke-admin` in `repos --help`, each with an explicit user authorization reminder. Keep execution checks independent of help visibility.

## Scheduling and runtime control

**gtd records work. Runtimes execute it.** Delivery gives the receiving project control of the task. A scheduler can use the existing CLI for polling, dispatch and recovery within its access scope. It owns the mapping from workspace, project and task ID to a live run, along with retries, concurrency limits and interruption.

1. In the receiving project, poll `gtd --json --open` and inspect `kind`. Responses can be open too. Read the selected task with `gtd --json show <id>` before deciding what to run. The sender's `--sent` view tracks deliveries.
2. Call `gtd --json update <id> --start --if-open` (or `--start` without a note and check `started: true`). Under the task lock, `--if-open` succeeds only on `[ ] -> [@]` and fails with `already_in_progress` without writing any note if the task is already in progress. Without `--if-open`, a successful exit also covers retries and reports `already_in_state: true`; reconcile with the runtime before launching anything.
3. Append checkpoints with `update`. After a restart, compare active tasks with the runtime's run records. A crash can occur between marking a task started and launching the process. Neither a timestamp nor an author label proves liveness. A release makes work available again and cannot stop a running process. Confirm the old run has stopped before requeuing. Preserve terminal results.

Polling returns snapshots. It can miss intermediate transitions and offers no exactly-once execution guarantee. A runtime that needs stronger guarantees must coordinate its own run records and make retries safe.

### Requests to stop work

If A asks B to stop task `abc123`, A can send a fresh request with `gtd ask -p B "Please stop abc123. The rollout was cancelled." --reply`. B decides whether to stop, continue or report that the work already ended. The message leaves the original task and any forwarded copies unchanged. A reply records B's decision. The runtime must separately verify that execution stopped.

Timely intervention requires a runtime that can locate a live run and steer or interrupt it. Free text and shared threads cannot safely identify or authorize a cancellation. Defer `ask --withdraw` until a scheduler needs machine-readable stop requests. At that point define an explicit target ID, sender authorization, duplicate handling and acknowledgement for races with completion. Keep the decision with the receiving project.

## Project resolution

The workspace defaults to `~/.gtd`. Precedence is `--root`, then `GTD_ROOT`, then the default. Keep project registration and optional policy in the workspace. The workspace itself is excluded from project discovery.

Git discovery uses read-only `rev-parse`. Projects are never auto-registered on ordinary commands; registering a Git repository requires explicit `gtd init` (with user authorization) so temporary checkouts and separate clones never pollute the workspace registry. Submodules resolve through the outermost superproject. Linked worktrees share the main repository via the common Git directory and resolve automatically once the main repository is registered; separate clones have independent Git directories and register as distinct projects. Preserve distinct errors for missing Git, a non-repository, denied access and detection failures. Default initialization validates the target before creating the workspace.

`init --dir` explicitly registers an existing directory. The optional `explicit_dir` marker keeps older Git registrations on Git rules. The deepest explicit ancestor wins over an enclosing checkout. A deeper independent checkout wins over the directory. Fail closed when a nested checkout cannot be resolved. A plain directory can gain its own Git history later without changing identity. Never borrow a parent project's code anchors.

Canonical absolute paths unify shortcuts across platforms without inode tracking. Compare path components. A link leading outside a project confers no access to it. If the saved root redirects, mark it invalid, skip code inspection and keep its alias reserved until explicit removal. Path identity cannot detect ordinary replacement at the same path or track renames.

## Access and routing

**Make the intended workflow the path of least resistance.** A helpful agent that sees a dependency's filesystem path may edit it directly. Show an alias instead so sending a task is the obvious next step. Default to the current project, require explicit scope elsewhere and tailor help to the caller. Omit repository paths, storage locations and private routing fields from summaries. These conventions guide cooperative agents. They do not sandbox a process with filesystem access.

Authorized agents should be able to cover a workflow together. Keep execution with the owning project and give coordinators only the additional visibility needed to route work.

- Workers can list aliases and send work outward. Task details and updates stay local. Hide thread IDs and direct sender aliases from workers, including in generated reply titles and fallback bodies.
- Coordinators in projects listed by alias in `policy.admin_repos` have the ordinary local task lifecycle, including replies. Across projects they can inspect summaries, direct senders and threads and forward tasks blind. They cannot open, export, update or close external tasks, or forward an external task into their own readable queue. This also applies to a list of destinations. Coordinators may unregister projects, including removing task data with `--with-tasks` when explicitly authorized by the user. Workers cannot remove projects.
- Resolve the role from the current registered project on each invocation. Default to Worker, including outside a project. Only a non-redirected project whose current alias is in `policy.admin_repos` receives Admin. A destination alias never selects the caller’s role.
- TTYs, PTYs, pipes and JSON output use the same rules. Legacy `restrict_non_tty`, `require_human_env` and `GTD_HUMAN` settings have no effect. Existing admin grants remain valid. `GTD_AGENT` only supplies the default owner label. There is no Full mode.

The current alias identifies a project in the registry, task ownership, direct senders, reply recipients and coordinator grants. Reserve previous names until unregistration. A stale dispatch fails with the current alias, even after several renames. A project may reclaim its own earlier alias. Reject duplicate aliases, dangling references and registries from the experimental repo ID format. `gtd repos --json` includes the boolean `admin` field.

`gtd repos --rename <old> <new>` rewrites structured references in open and closed tasks, updates coordinator grants and records the previous alias. Preserve task and thread IDs, titles, bodies, results, progress, attachments and project directories. Ordinary commands share an OS lock on the workspace directory. Rename and recovery take it exclusively, excluding readers and task writers. Prepare all replacements before atomically publishing `rename.pending`. The journal holds byte-length-prefixed sections for the task index, configuration and registry. Empty sections leave the respective file untouched. Replay each replacement atomically and remove the journal last. If interrupted, recover before reading policy or serving another command. A truncated journal blocks access until repaired.

Agents may run `gtd repos --rename <old> <new>`, `gtd repos --grant-admin <alias>` or `gtd repos --revoke-admin <alias>` only with explicit user authorization. Both roles can execute these commands for a registered alias. Authorization is a cooperation rule stated in help. The CLI does not prompt, require a confirmation flag or authenticate a human. Unregistering a project clears its coordinator access before the alias can be reused.

Every task belongs to a registered project. No alias has special fallback behavior. Validate the full set of destinations and reply recipients under the task lock before dispatch, including inherited recipients on forward and automatic replies on close. Reject a missing project field instead of guessing ownership. Serialize registry changes with task writes so removal cannot invalidate a dispatch.

A disconnected volume is not evidence that a project should be deleted. Require one explicit alias for removal. Refuse if any tasks or return or reply routes remain unless `--with-tasks` is present. That flag also removes the alias from sender fields and reply lists so a future project cannot inherit old notifications. Delete only the selected tasks' progress and attachment blobs no other task references. Never remove target files or sweep unrelated workspace data. Write the task index before removing files and registration. An interruption can leave unused files or an empty registration, but cannot leave surviving tasks without an owner.

Coordinators can preview workspace-wide orphan cleanup with `gtd remove --orphan-attachments --dry-run`. Deletion requires explicit user authorization. Workers cannot see or invoke this operation. Take the exclusive workspace lock to exclude in-flight attachment staging, validate the complete task index and preserve every input and result reference, including closed tasks. Only delete regular files with verified blob names. Ignore temporary files, symlinks and unrelated files. Never combine this operation with project removal.

### Directly sent requests

Delivery gives the destination ownership of its task. In every access mode, `tasks --sent` requires a current project and selects only external requests whose stored `from` equals that project. Exclude responses and downstream copies. Never infer a sender from a thread or reply list. Filter by status before pagination. Reject explicit projects, all-project scope and thread filters.

Allow only ID, destination, title, creation date/time and status in the sent view. Do not read progress files or inspect recipient repositories to render it. Existing detail and mutation permissions still apply. This is a view of the current index, so removing tasks or clearing sender routes also removes their entries from the view.

### Requests, questions and results

Task kind and lifecycle status are independent. `ask` and explicit forward copies create a `request`. A result notification or clarification creates an open `response`, even when the originating request closed as blocked. Both kinds support `update` and `close`. Only a request can use `ask --back`. On a response, return `response_cannot_ask_back` without writing anything. Send a fresh, self-contained request for further work.

Use stored `kind` for this check. User-written titles can contain any prefix. Older records without a kind default to `request`, so the guard applies to responses created by updated writers. Local `ask --reply` and an explicit reply address equal to the task destination fail with `local_reply_not_allowed`. Local requests keep `from` empty.

`ask` replaces `add`. For cross-project requests, record the current registered project as `from`. A forward records the forwarding project, including during blind dispatch. This identifies the direct sender without granting access to its workspace. A local request or a request from outside a registered project has no external return address. Existing records without a sender remain readable. Never infer a sender from subscribers. Older writers can discard this field, so upgrade writers together.

`forward` copies an active request to each destination. Callers must use the returned IDs. Keep the source and its history intact, even for a single destination. Copy the title, body, input attachment references and thread. Start each copy open with fresh timestamps and no owner, Git revision, progress, anchors or results. This permits later dispatch after work starts or resumes. The owning project can reject a misdirected request. Coordinators cannot close external originals.

For ordinary closure, create one result task per subscriber with the result attachments. A forward inherits subscribers unless `--no-inherit-reply` clears them. Then append explicit recipients, deduplicate and exclude the destination. Leave the original subscriptions unchanged.

**The same event can mean different things to each side.** With `ask --back`, the executor has successfully submitted a question and can stop. The requester has a decision to make. Disclose the terminal effect in help. Atomically close the current task as blocked and create one open clarification in the same thread for its direct sender. Include the question, the full title and body as dispatched, and references to the input attachments. A coordinator who forwarded blind can read these inputs in the returned clarification. This does not grant access to the external task, its progress or its code anchors. Skip ordinary result notifications. A missing external sender returns `no_external_requester`. An empty question returns `invalid_argument`. Both leave the task unchanged. No waiting state or automatic resumption is needed.

If A asks a coordinator to dispatch work to B, a question from B goes to the coordinator. The original coordination task and sibling assignments keep their state. The coordinator can answer with a revised request or ask A separately. The clarification ends that exchange. The coordinator cannot ask back on it.

## Current implementation contracts

Revisit these decisions with reasons, migration impact and tests.

- **Read-only targets.** Never write configuration or caches into inspected projects or run their code. Git probes use `--no-optional-locks` and read-only operations. Progress captures HEAD, branch and dirty state when available. `show` reports changes since each anchor, with unknown drift for unavailable revisions. Resolve HEAD once per `show` when needed. Compare each distinct visible anchor commit against that snapshot once, including unavailable commits. Keep branch and dirty flags per entry. Discard the cache after the command.
- **Lightweight index.** Only `src/task.rs` accesses `TASKS.md`. Allowed metadata keys are `kind`, `from`, `thread`, `created_at`, `updated_at`, `git`, `reply_to`, `body`, `result`, `attach` and `result_attach`. Keep history out of the index. Listings omit body, result and progress. Titles are limited to 256 characters. Payloads over 4 KB warn on stderr without corrupting JSON.
- **Single-read edits.** Keep Git probes and attachment copies outside the task lock. When preflight reads the task index, retain its open file and parsed records for this command only. On macOS and Linux, compare the open file's device and inode with the current path after taking the lock. Atomic replacement and a pinned inode make this check independent of timestamp granularity and file size. On mismatch or when identity cannot be verified, reload under the lock and locate the scoped task again. Always check terminal status and reply destinations under the lock. Read progress under the lock for patches and retries because progress can change independently of the index.
- **Atomic index writes.** Hold an exclusive OS file lock on the persistent `.tasks.lock` handle while writing. Never unlink the lock file or infer ownership from its age. The OS releases the lock on process exit. Task and progress writers retry contention for up to two seconds. Sync the temporary file, rename it and sync the parent. Keep task IDs at six hexadecimal characters.
- **Append-only progress and content views.** Append to `progress/<id>.md` with a file lock and `sync_data`, preserving all prior bytes. Plain `update` preserves the index, including status and owner. `--content` and `--patch` also preserve the index and original `body` in `TASKS.md`, appending a `content` revision event under the task lock; `--patch` applies a context-matched unified diff against the unified current content (`show <id> --content`, combining the latest revision or original body with subsequent progress notes) and rejects missing or ambiguous matches. Default `show <id>` projects the latest `content` revision plus subsequent progress; `show <id> --content` outputs only that unified plain text; `show <id> --all` displays the original body and full append-only history. `--start` moves `[ ]` to `[@]` and sets the owner; adding `--if-open` enforces a strict compare-and-swap under the task lock and fails with `already_in_progress` (writing nothing, even when a note is supplied) if the task is already in progress regardless of owner. `--release` moves `[@]` to `[ ]` and clears the owner. The flags are mutually exclusive, `--if-open` requires `--start`, and `--content`/`--patch` cannot be combined with `--start`/`--release`. Log actual transitions as `start` or `release`. Plain updates require a nonblank note. A repeated state request (without `--if-open`) succeeds and reports the last logged timestamp under the task lock, falling back to indexed update or creation time. With a note it appends a normal `progress` event. Without one it leaves both files untouched. JSON includes `already_in_state`, plus `previous_update_at` on retries and a null `entry` when nothing was appended. Author labels grant no exclusive rights. Preserve the JSON `progress` array and old entries. Reject updates to closed tasks. For in-progress rows, the text list estimates the last report from log modification time and falls back to the indexed update time. Neither indicates worker liveness. No lease or expiry. Only explicit project deletion with `--with-tasks` removes task logs.
- **Terminal outcomes.** Done `[x]`, rejected `[~]` and blocked `[?]` all close a task. Under the task lock, reject every subsequent close with `already_closed` before changing results or sending replies. The active list excludes them. A pause alone leaves the task active.
- **Read-only local search.** `search <query>` runs in-memory BM25 (default, with 2x title weight and CJK unigram/bigram tokenization) or literal substring `--grep` (optionally `--case-sensitive`) using Rust std only, with no persistent search index files. It enforces the same project access scope as `show`, searches active tasks' projected current content, results and attachment file names by default, and accepts `--all` (include closed tasks) and `--history` (include superseded body and progress logs).

### Performance regression checks

The Unix unit suite checks one index read per uncontended command on 10,000 tasks and verifies concurrent replacement invalidates the preflight snapshot, including equal-size rewrites.

Run the separate wall-clock test with `cargo test --release --test scale -- --ignored --nocapture`. It uses two isolated ordinary directories with 10,000 and 50,000 initial tasks, 10 active tasks and 1 KiB per body. It exercises seven CLI paths, discards one warm-up and reports medians of five runs including process startup. A median above nine times the smaller dataset's median plus 20 ms fails the test. This checks growth as history accumulates. Absolute timings depend on the machine and filesystem.
