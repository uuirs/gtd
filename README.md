# gtd

English · [简体中文](README.zh-CN.md)

**Share work, not context.**

**Compaction forgets. `HANDOFF.md` rots. Tasks survive.**

gtd is a local task manager for people and AI agents. One task per unfinished outcome: the goal, what was tried, why it failed and what to check next. Resume in the same project, or send another project a request and get the result back in your queue.

**Tasks and progress live in Markdown.** No SQL database. The queue lives in `TASKS.md`, with one history per task in `progress/<id>.md`. Edit a checklist or apply a patch through gtd and keep the earlier versions. Project registration and policy use TOML.

## Your agent doesn't need a longer memory

Every agent framework is racing to remember more. We think that's the wrong problem.

**Compaction is a summary written by someone who doesn't know the next question.** It runs when the window fills, not when the work reaches a good stopping point. It compresses everything into one blob, so finished work and open work blur together. And it only lives inside the session that produced it.

**`HANDOFF.md` is a diary, not a work queue.** Three sessions cover a compiler bug, a layout issue and a plugin. The compiler fix is done, the layout needs one more check, the plugin is still open, buried under days of notes. The next reader has to guess which entries still apply.

**Unfinished work already has a shape: a task.** It has an owner, a status, a history and a definition of done. gtd stores exactly that, outside your repo, one task at a time, so the next agent reads the 3 KB it needs instead of the 25 KB you happened to write.

## Receipts

![LongMemEval-S benchmark: same accuracy, under 40% the cost](docs/assets/benchmark-en.png)

**gtd had the lowest total cost on the 48 questions completed by all five methods.** We sampled 50 LongMemEval-S factual recall questions by type (39–61 sessions each); 2 hit the provider's `content_filter`, leaving 48 paired cases run on identical transcripts with `deepseek-flash` (blind LLM judging) and symmetric retrieval cues for external memory. Costs use the 2027-01-01/02 holiday rates and exclude judging.

| | `gtd` | `HANDOFF.md` (`write-hint`) | `HANDOFF.md` (`no-write`) | `compact` (40k policy window) | `HANDOFF.md` (default) |
| :--- | ---: | ---: | ---: | ---: | ---: |
| Blind LLM-judge accuracy | **79.2%** (38/48) | **79.2%** (38/48) | **81.3%** (39/48) | 62.5% (30/48) | 29.2% (14/48) |
| Total cost (48 cases) | **¥15.01** | ¥39.31 (**2.62×**) | ¥44.96 (**3.00×**) | ¥20.77 (1.38×) | ¥22.91 (1.53×) |
| Cost per correct answer | **¥0.395** | ¥1.034 | ¥1.153 | ¥0.692 | ¥1.637 |

- `gtd` cost less on every paired question (49/49 against each file variant, 48/48 against `compact`), saving **61.8%** vs `HANDOFF.md (write-hint)` and **66.6%** vs `HANDOFF.md (no-write)` on the 48 common questions.
- Default `HANDOFF.md` issued 442 `write` calls across 49 completed cases and dropped to **29.2%**; reminding the model to choose `edit` or `write` as appropriate (all tools enabled) recovered accuracy to **79.2%** at **2.62×** cost, and disabling `write` reached **81.3%** at **3.00×** cost.
- Against the 40k `compact` policy, `gtd` scored **79.2% vs 62.5%** at lower cost (¥15.01 vs ¥20.77).

Full method, statistical tests, failure analysis, per-type breakdown and summaries: [docs/BENCHMARKS.md](docs/BENCHMARKS.md) · [bench/longmem-s-50-summary.json](bench/longmem-s-50-summary.json) · [bench/longmem-s-50-handoff-write-hint-summary.json](bench/longmem-s-50-handoff-write-hint-summary.json) · [bench/longmem-s-50-handoff-nowrite-summary.json](bench/longmem-s-50-handoff-nowrite-summary.json).

**Offline comparison** (Node.js 24+, no API key)

```sh
node bench/compare.mjs                  # Compare all five methods from the published reports
./bench/reproduce_longmem_s.sh --dry    # Download data if needed, verify hashes and check sampling
```

See the [runbook](bench/README.md) for pricing checks, the two paid runs and offline scoring. We welcome audits and suggestions for stronger baselines.

## Thirty seconds

```sh
# End of session: leave the work, not the transcript
gtd ask "Fix sidebar overflow" --body "Reproduces at 320px. Fixed width breaks 768px. Next: min-width: 0 on the grid item, verify both sizes."

# Next morning, fresh session
gtd                      # active tasks in this project
gtd show <id>            # request, attempts, and commits since the last note
gtd update <id> --start
gtd update <id> "min-width: 0 fixes 320px; 768px still clean"
gtd close <id> --result "Fixed by min-width: 0 on .grid-item. Verified at 320px and 768px."
```

In practice you won't type these commands. You tell your agent "leave the sidebar issue in gtd for next time" and it handles the rest.

## What a task gives you that a note can't

- **Atomic claims and file locks.** Concurrent agents in the same project or across linked worktrees serialize through OS file locks and atomic file writes. If multiple sessions run `gtd update <id> --start --if-open` on the same task, only one claims it and the rest get a conflict error; a crashed process releases its lock automatically.
- **Staleness checks.** In Git projects, each update records commit, branch and working tree state. `show` lists the commits and files that changed since, so the next agent re-checks old findings instead of trusting them.
- **Revisions without amnesia.** Rewrite the checklist and the latest version comes first. `show --all` still has the original request, every revision and the evidence behind each one.
- **Search across everything you've ever closed.** `gtd search "login timeout" --all --history` uses BM25 ranking in English and Chinese, or `--grep` for an exact `ERR_TIMEOUT`. `--all` adds closed tasks and `--history` adds superseded revisions. It runs in about 85 ms over 1,000 tasks.
- **Each round ends explicitly.** The frontend requests a fix and a reply from the API project. The API project can return a result or ask the direct sender for clarification. Either action ends the request. A response cannot trigger another clarification. Another round takes a new request.
- **Project roles stay the same in terminals and scripts.** Every project starts as a Worker. Workers see their own tasks without sender aliases or thread IDs. Admin projects can inspect cross-project summaries and forward requests. Details, updates and closing stay with the owning project.

Both roles can run `gtd repos --grant-admin <alias>` and `gtd repos --revoke-admin <alias>` with explicit user authorization. The CLI states this rule in `gtd repos --help` and runs without a confirmation prompt. `gtd --help` shows the current role and only lists the commands and options for that role. These conventions guide cooperating agents and provide no OS-level isolation.

## Install

**Recommended for macOS (Apple silicon) and Linux (x86_64 or ARM64)**

```sh
curl -fsSL https://raw.githubusercontent.com/uuirs/gtd/main/install.sh | sh
```

The installer downloads the latest release, verifies its SHA-256 checksum and checks which `gtd` the installer shell and non-interactive Bash and Zsh find, when available. An agent may have a different `PATH`.

It installs to `~/.local/bin` by default and never runs `sudo` or edits shell configuration. If `~/.local/bin` is not on `PATH` (or not visible to non-interactive Bash/Zsh), add it to `PATH` (e.g. `~/.zshenv` for Zsh) or install system-wide into `/usr/local/bin` with `sudo`: replace `| sh` with `| sudo GTD_INSTALL_DIR=/usr/local/bin sh` (or `| GTD_INSTALL_DIR="$HOME/bin" sh` for another directory).

For a proxy, export `https_proxy` or `ALL_PROXY` before running the pipeline. Both the initial download and the release downloads use curl and respect `NO_PROXY`. An explicit proxy in `~/.curlrc` can override proxy environment variables.

**Install with Cargo**

```sh
cargo install gtd --version 0.2.1 --locked
```

Prebuilt binaries for macOS on Apple silicon, Linux x86_64 (musl) and Linux ARM64 (GNU) are on [GitHub Releases](https://github.com/uuirs/gtd/releases/tag/v0.2.1). Verify the archive against `SHA256SUMS.txt`, extract it and put `gtd` on your `PATH`.

Single binary, Rust std only. No account, daemon or sync service. Tasks live in `~/.gtd`, or wherever `GTD_ROOT` points, never in your repository.

## Connect an agent

Make sure the agent can run `gtd` in the project directory, then add this to `AGENTS.md` or `CLAUDE.md`:

> Use gtd for work that needs another session or project. Before taking over, check active tasks in the current project and verify recent notes against the code. Keep the existing task ID and record attempts, evidence and the next check. Release a task only when handing it back to the queue. Verify the result before closing. Use the gtd CLI for all task access.

Register a Git project once with `gtd init` (linked worktrees share its queue automatically; separate clones are distinct projects). Ordinary directories can be registered with `gtd init --dir`. Add `--json` to any command for automation.

[Design](docs/DESIGN.md) · [Benchmarks](docs/BENCHMARKS.md) · [Agent guidance](AGENTS.md) · [MIT license](LICENSE)
