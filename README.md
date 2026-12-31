# gtd

English · [简体中文](README.zh-CN.md)

**Share work, not context.**

**Compaction forgets. `HANDOFF.md` rots. Tasks survive.**

gtd is a local task manager for people and AI agents. One task per unfinished outcome: the goal, what was tried, why it failed and what to check next. Any session or project can pick it up without replaying the conversation.

## Your agent doesn't need a longer memory

Every agent framework is racing to remember more. We think that's the wrong problem.

**Compaction is a summary written by someone who doesn't know the next question.** It runs when the window fills, not when the work reaches a good stopping point. It compresses everything into one blob, so finished work and open work blur together. And it only lives inside the session that produced it.

**`HANDOFF.md` is a diary, not a work queue.** Three sessions cover a compiler bug, a layout issue and a plugin. The compiler fix is done, the layout needs one more check, the plugin is still open, buried under days of notes. The next reader has to guess which entries still apply. In our benchmark the file reached 25 KB after just 8 topics. Agent `read` tools commonly truncate at around 50 KB.

**Unfinished work already has a shape: a task.** It has an owner, a status, a history and a definition of done. gtd stores exactly that, outside your repo, one task at a time, so the next agent reads the 3 KB it needs instead of the 25 KB you happened to write.

## Receipts

We tried to prove `HANDOFF.md` wrong. On accuracy, we couldn't. On cost, we could.

160 paired, unseen LongMemEval evaluations. Same model, same transcripts, sandboxed tools on both sides:

| | gtd | `HANDOFF.md` (read/edit/write/grep) |
| :--- | ---: | ---: |
| LLM-judge accuracy | 81.3% | 84.4% (difference not significant, p = 0.50) |
| Total cost | **−19.9%** | baseline |
| Cheaper batches | **18 of 20** (sign test p = 0.0004) | |
| Stored per topic | ~3.5 KB per task, read on demand | one file, 25.2 KB per 8 topics |

Earlier ablations found that recording notes *before* compaction beats writing them afterwards. Resuming one topic from a gtd task took about 1k tokens of prompt. Resuming it from the full compacted history took about 17.5k.

Accuracy is a wash at this scale, and we say so. What you get is cheaper recall and real lifecycle guarantees: atomic start and release, cross-project replies, Git anchors and an append-only audit trail. A markdown file can't give you those. Full method, limits and reproduction steps: [docs/BENCHMARKS.md](docs/BENCHMARKS.md).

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
- **Cross-project requests with replies.** The frontend asks the API project for a fix. The API project gets its own task and keeps its notes private. When it closes the task, the result lands back in the frontend's queue. Missing details? It can send the request back as blocked, with a question.
- **Coordinators that route without snooping.** A coordinator sees cross-project summaries and forwards work. Task details, edits and closure stay with the project that owns them.

## Install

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
