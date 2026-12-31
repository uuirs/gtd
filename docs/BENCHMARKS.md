# gtd Benchmarks

Date: 2026-12-30  
Model: `deepseek/deepseek-flash` (`thinkingLevel: "off"`, real provider billing via `usage.cost.total`)  
Dataset: LongMemEval (`longmemeval_oracle.json`, SHA-256 `821a2034d219ab45846873dd14c14f12cfe7776e73527a483f9dac095d38620c`)

---

## 1. Controlled Head-to-Head: `gtd` vs `HANDOFF.md` (N = 160 Unseen Evaluations)

### Experimental Controls
- **Unseen split**: 10 frozen batches × 8 cases = **80 unseen cases** ([bench/manifest.json](../bench/manifest.json)), each run twice (**160 paired evaluations**). All 192 cases touched in earlier dev/ablation runs and known mislabeled `id=386` are excluded.
- **No synthetic IDs**: Neither transcripts nor questions include synthetic `Case <id>` tags. Both arms must organize topics and retrieve answers semantically.
- **Strictly sandboxed, symmetric tools**:
  - **`gtd` arm**: Built-in tools disabled (`noTools: "builtin"`); exposes ONLY a dedicated `gtd` tool invoking the `gtd` CLI directly (no shell, no `date`, no filesystem access outside `gtd`).
  - **`handoff` arm**: Native `read`, `edit`, `write`, and `grep` on `HANDOFF.md` in an isolated workspace.
- **Symmetric protocol**: Identical per-round transcripts, symmetric write prompts, and per-question fresh-session probes. Full artifacts (`HANDOFF.md`, `gtd_tasks.json`, `gtd_all.txt`, `tool_log.json`, `run.json`) are saved for every run.
- **Scoring**: Exact match, unit-insensitive numeric/token coverage, and a blind LongMemEval-style LLM Judge, with exact two-sided McNemar tests and paired bootstrap 95% CIs (10,000 resamples).

### Accuracy (N = 160 Paired Evaluations)

| Metric | `gtd` (sandboxed tool) | `HANDOFF.md` (`read/edit/write/grep`) | Delta | Paired (`gtd` only / `handoff` only) | McNemar `p` | 95% Bootstrap CI |
| :--- | ---: | ---: | ---: | :---: | ---: | :---: |
| **Exact** | **76/160 (47.5%)** | 74/160 (46.3%) | +1.3% | 26 / 24 | 0.8877 | `[-7.5%, +10.0%]` |
| **Coverage (unit-insensitive)** | 101/160 (63.1%) | 107/160 (66.9%) | -3.8% | 18 / 24 | 0.4408 | `[-11.9%, +4.4%]` |
| **Blind LLM Judge** | **130/160 (81.3%)** | **135/160 (84.4%)** | **-3.1%** | **15 / 20** | **0.4996** | **`[-10.0%, +3.8%]`** |

#### Breakdown by Question Type (Blind LLM Judge)

| Question Type | N | `gtd` | `HANDOFF.md` | Delta |
| :--- | ---: | ---: | ---: | ---: |
| `knowledge-update` | 40 | 38/40 (95.0%) | 40/40 (100.0%) | -5.0% |
| `multi-session` | 40 | **23/40 (57.5%)** | 22/40 (55.0%) | +2.5% |
| `temporal-reasoning` | 40 | 32/40 (80.0%) | 35/40 (87.5%) | -7.5% |
| `single-session-user` | 32 | 30/32 (93.8%) | 32/32 (100.0%) | -6.3% |
| `single-session-assistant` | 8 | **7/8 (87.5%)** | 6/8 (75.0%) | +12.5% |

### Token Consumption, Cost & Cost per Correct Answer

| Arm | Turns | Tool Calls | Uncached Input | Cache Read | Output | Total Cost | Judge Correct | **USD / Correct** |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **`gtd` (sandboxed tool)** | 1,485 | 1,471 | **2,143,454** | 6,875,136 | **185,378** | **\$0.90674** | 130 | **\$0.00697** |
| `HANDOFF.md` (`read/edit/write/grep`) | 1,060 | 778 | 2,747,626 | 6,385,536 | 224,216 | \$1.13166 | 135 | \$0.00838 |

- **Total cost**: `gtd` is **-19.9% cheaper** (-22.0% uncached input, -17.3% output) and cheaper in **18 of 20 independent batch runs** (sign test `p = 0.0004`).
- **Cost per correct answer**: `gtd` is **-16.8% cheaper** (\$0.00697 vs \$0.00838).
- **Average stored size**: `HANDOFF.md` grew to **25.2 KB/batch** across just 8 topics; `gtd` split into **7.0 tasks/batch** (~3.5 KB/task) read on demand.

### Observed Tool & Command Distribution (Unguided)
- **`gtd` write-side (810 calls)**: `tasks` (183), `update` append (**154**, 79.0% of updates), `ask` (141), `show` (114), `show --all` (104), `show --content` (73), `update --content` (30, 15.4%), `update --patch` (11, 5.6%; 10/11 applied cleanly).
- **`gtd` probe-side (661 calls across 160 queries)**: `tasks` (176), `show --all` (273, 60.5% of reads), `show --content` (118, 26.2%), `show` default (60, 13.3%).
- **CLI error rate**: 19 errors across 1,471 calls (1.3%).
- **`HANDOFF.md` (778 calls)**: write `read` (255), `edit` (231), `grep` (38), `write` (23); probe `read` (142), `grep` (89).

---

## 2. Local Search Latency (`gtd search`, Pure Rust std)

End-to-end wall-clock latency of the release binary (including process spawn, reading `TASKS.md` and `progress/<id>.md`, scoring/matching, and formatting output; mean of 5 runs on macOS ARM64):

| Corpus Size | `gtd search` (BM25 EN) | `gtd search` (BM25 ZH) | `gtd search --grep` |
| :--- | ---: | ---: | ---: |
| **200 tasks** (~0.4 MB logs) | **32.4 ms** | **26.8 ms** | **20.9 ms** |
| **1,000 tasks** (~2.0 MB logs) | **84.9 ms** | **60.9 ms** | **35.5 ms** |

---

## 3. Summary of Earlier Design Ablations

Before the controlled head-to-head above, earlier ablations established three architectural properties that guided `gtd`'s `show --content`/`--all`, `update --content`/`--patch`, and `search` features:

1. **Write timing**: Recording `gtd update` before context compaction outperforms retroactive post-compaction notes (`late`) and stale one-shot checkpoints (`once`).
2. **Topic decomposition**: Splitting independent topics into separate `gtd` tasks outperformed stuffing all topics into one shared task (+12.5% coverage on a 48-case held-out split) and kept single-topic fresh-session recovery prompts compact (~1k tokens vs ~17.5k tokens for full compacted history).
3. **Append-only log + projected view**: Keeping `progress/<id>.md` append-only while projecting the latest `--content`/`--patch` revision in default `show` (and preserving full history in `show --all`) resolved state-override confusion (`knowledge-update` rose to 95.0% LLM Judge accuracy) without losing auditability.

---

## 4. Scope & Limitations

- **Accuracy parity**: At 8 topics per workspace (`HANDOFF.md` ~25 KB, below typical 51.2 KB `read` truncation limits), `gtd` and `HANDOFF.md + edit/grep` achieve **statistically indistinguishable factual accuracy** (`p = 0.50` on LLM Judge). The primary measured advantage at this scale is cost efficiency (-19.9% total, -16.8% `$/correct`) alongside task lifecycle guarantees (atomic `--start`/`--release`, cross-project dispatch/replies, Git anchors, append-only audit).
- **Task domain**: LongMemEval measures personal-chat trivia recall on a single model (`deepseek-flash`, `thinkingLevel: "off"`). It does not directly measure multi-agent concurrency, cross-project routing, or larger 30–100+ task workspaces where single-file handoffs exceed read truncation limits.

---

## 5. Reproducing

```bash
# 1. Build release binary
cargo build --release

# 2. Place longmemeval_oracle.json (SHA-256 verified by the runner) at bench/datasets/longmemeval_oracle.json
# 3. Run a batch from the frozen manifest (bench/manifest.json)
GTD_BIN=./target/release/gtd node bench/gtd_vs_handoff_bench.mjs \
  --batch 0 --run 0 \
  --dataset bench/datasets/longmemeval_oracle.json \
  --out bench/results/repro

# 4. Score with Exact, unit-insensitive Coverage, blind LLM Judge, McNemar p-value & bootstrap CI
node bench/gtd_vs_handoff_score.mjs bench/results/repro --judge
```
