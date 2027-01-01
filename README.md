# gtd

English · [简体中文](README.zh-CN.md)

**Share work, not context.**

**Compaction forgets. `HANDOFF.md` rots. Tasks survive.**

gtd is a local task manager for people and AI agents. One task per unfinished outcome: the goal, what was tried, why it failed and what to check next. Resume in the same project, or send another project a request and get the result back in your queue.

**Tasks and progress live in Markdown.** No SQL database. The queue lives in `TASKS.md`, with one history per task in `progress/<id>.md`. Edit a checklist or apply a patch through gtd and keep the earlier versions. Project registration and policy use TOML.

## Your agent doesn't need a longer memory

Every agent framework is racing to remember more. We think that's the wrong problem.

**Compaction is a summary written by someone who doesn't know the next question.** It runs when the window fills, not when the work reaches a good stopping point. It compresses everything into one blob, so finished work and open work blur together. And it only lives inside the session that produced it.

**`HANDOFF.md` is a diary, not a work queue.** Three sessions cover a compiler bug, a layout issue and a plugin. The compiler fix is done, the layout needs one more check, the plugin is still open, buried under days of notes. The next reader has to guess which entries still apply—and over long histories, agents trying to keep one mutable file concise end up rewriting it from scratch and silently dropping older facts (in our 50-case LongMemEval-S run, 43 of 49 final files stayed under 50 KB via 442 whole-file rewrites, yet accuracy collapsed to 29.2%).

**Unfinished work already has a shape: a task.** It has an owner, a status, a history and a definition of done. gtd stores exactly that, outside your repo, one task at a time, so the next agent reads the 3 KB it needs instead of the 25 KB you happened to write.

## Receipts

At 8 topics per workspace (160 paired LongMemEval Oracle evaluations), `HANDOFF.md` stays around ~25 KB and matches `gtd` on accuracy (84.4% vs 81.3%, `p = 0.50`), while `gtd` costs **19.9% less** (cheaper in 18 of 20 batches, `p = 0.0004`).

Once histories grow to real multi-session length (**LongMemEval-S**, 39–61 sessions per episode, 50-case stratified sample, **48 paired completions**; same `deepseek-flash` model, same transcripts, symmetric retrieval prompts on `gtd` and `HANDOFF.md`), a single mutable file hits a hard trade-off:

| | `gtd` | `HANDOFF.md` (`no-write`) | `compact` (40k policy window) | `HANDOFF.md` (default) |
| :--- | ---: | ---: | ---: | ---: |
| Blind LLM-judge accuracy | **79.2%** (38/48) | **81.3%** (39/48) | 62.5% (30/48) | 29.2% (14/48) |
| Total cost (48 cases) | **¥15.01** | ¥44.96 (**3.00×**) | ¥20.77 (1.38×) | ¥22.91 (1.53×) |
| Cost per correct answer | **¥0.395** | ¥1.153 | ¥0.692 | ¥1.637 |

- Default `HANDOFF.md` (`read/edit/write/grep`) collapses to **29.2%** through blind whole-file overwrites (McNemar `p = 0.000019`).
- Disabling `write` (`HANDOFF.md no-write`) saves accuracy—matching `gtd` (**81.3% vs 79.2%**, McNemar `p = 1.00`)—but every file bloats past 50 KB (median **110.5 KB**), pushing cost to **3.00× `gtd`** (`gtd` is cheaper in **49 of 49** cases, saving **66.6%**).
- Against `compact`, `gtd` leads by +16.7 pp at lower cost (¥15.01 vs ¥20.77), though the accuracy gap is not statistically significant after multiple-comparison correction (paired `p = 0.077`, Bonferroni `p = 0.23`). `gtd` also provides lifecycle guarantees that a markdown file or session summary cannot: atomic start/release, cross-project replies, Git anchors and an append-only audit trail *(not measured by this benchmark)*.

Full method, failure analysis, exclusions, per-type breakdown and generated summaries: [docs/BENCHMARKS.md](docs/BENCHMARKS.md) · [bench/longmem-s-50-summary.json](bench/longmem-s-50-summary.json) · [bench/longmem-s-50-handoff-nowrite-summary.json](bench/longmem-s-50-handoff-nowrite-summary.json).

**Reproduce & help us debug:**

```sh
./bench/reproduce_longmem_s.sh --dry                              # Verify dataset & 50-case sample (no API calls)
./bench/reproduce_longmem_s.sh bench/results/longmem-s-50-repro   # Run full 50-case benchmark + blind judge
```

Benchmarks are easy to get subtly wrong. All harnesses, prompts, manifests and per-question summaries live in [`bench/`](bench/)—**we actively welcome debugging, audits, issues and PRs** if you spot a flaw or a fairer baseline.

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

- **Staleness checks.** In Git projects, each update records commit, branch and working tree state. `show` lists the commits and files that changed since, so the next agent re-checks old findings instead of trusting them.
- **Revisions without amnesia.** Rewrite the checklist and the latest version comes first. `show --all` still has the original request, every revision and the evidence behind each one.
- **Search across everything you've ever closed.** `gtd search "login timeout" --all --history` uses BM25 ranking in English and Chinese, or `--grep` for an exact `ERR_TIMEOUT`. `--all` adds closed tasks and `--history` adds superseded revisions. It runs in about 85 ms over 1,000 tasks.
- **Each round ends explicitly.** The frontend requests a fix and a reply from the API project. The API project can return a result or ask the direct sender for clarification. Either action ends the request. A response cannot trigger another clarification. Another round takes a new request.
- **Route work without opening it.** In non-interactive Admin mode, coordinators see summaries and can forward requests. They cannot directly read, edit or close another project's tasks. Role-specific help guides agents toward permitted actions. These CLI rules provide no OS-level file isolation.

## Install

**Recommended for macOS (Apple silicon) and Linux (x86_64 or ARM64)**

```sh
curl -fsSL https://raw.githubusercontent.com/uuirs/gtd/main/install.sh | sh
```

The installer downloads the latest release, verifies its SHA-256 checksum and checks which `gtd` the installer shell and non-interactive Bash and Zsh find, when available. An agent may have a different `PATH`.

It uses `/usr/local/bin` if writable, then the first writable directory on your `PATH` among `~/.local/bin`, `~/bin` and `~/.cargo/bin`. Otherwise it creates or uses `~/.local/bin`. It never runs `sudo` or edits shell configuration. To choose a directory, replace `| sh` with `| GTD_INSTALL_DIR="$HOME/bin" sh`.

For a proxy, export `https_proxy` or `ALL_PROXY` before running the pipeline. Both the initial download and the release downloads use curl and respect `NO_PROXY`. An explicit proxy in `~/.curlrc` can override proxy environment variables.

**Install with Cargo**

```sh
cargo install gtd --version 0.1.0 --locked
```

Prebuilt binaries for macOS on Apple silicon, Linux x86_64 (musl) and Linux ARM64 (GNU) are on [GitHub Releases](https://github.com/uuirs/gtd/releases/tag/v0.1.0). Verify the archive against `SHA256SUMS.txt`, extract it and put `gtd` on your `PATH`.

Single binary, Rust std only. No account, daemon or sync service. Tasks live in `~/.gtd`, or wherever `GTD_ROOT` points, never in your repository.

## Connect an agent

Make sure the agent can run `gtd` in the project directory, then add this to `AGENTS.md` or `CLAUDE.md`:

> Use gtd for work that needs another session or project. Before taking over, check active tasks in the current project and verify recent notes against the code. Keep the existing task ID and record attempts, evidence and the next check. Release a task only when handing it back to the queue. Verify the result before closing. Use the gtd CLI for all task access.

Git projects are discovered automatically and linked worktrees share a queue. Ordinary directories can be registered with `gtd init --dir`. Add `--json` to any command for automation.

[Design](docs/DESIGN.md) · [Benchmarks](docs/BENCHMARKS.md) · [Agent guidance](AGENTS.md) · [MIT license](LICENSE)
