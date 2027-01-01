# gtd Benchmarks

Dates: 2026-12-30 (LongMemEval Oracle) · 2027-01-01 (LongMemEval-S)  
Model: `deepseek/deepseek-flash` (`thinkingLevel: "off"`) · Versions: `pi` 0.85.1, `gtd` 0.1.0  
Datasets:
- LongMemEval-S (`longmemeval_s_cleaned.json`, SHA-256 `d6f21ea9d60a0d56f34a05b609c79c88a451d2ae03597821ea3d5a9678c3a442`)
- LongMemEval Oracle (`longmemeval_oracle.json`, SHA-256 `821a2034d219ab45846873dd14c14f12cfe7776e73527a483f9dac095d38620c`)

> **Help us debug these benchmarks.** Evaluation harnesses are easy to get subtly wrong. Every runner, prompt, sampling manifest, scoring script and per-question summary lives in [`bench/`](../bench/). If you spot a harness bug, unfair prompt, billing error or better baseline, please open an issue or PR.

---

## 1. Long-History Three-Arm Benchmark: `gtd` vs `HANDOFF.md` vs Compaction (LongMemEval-S, N = 50 Stratified)

At 8 topics per workspace (Section 2 below), `HANDOFF.md` stays around ~25 KB and matches `gtd` on accuracy. To test longer histories (~48 sessions per episode, 39–61 sessions), we ran a 50-case stratified evaluation on `longmemeval_s_cleaned.json` comparing three memory mechanisms on identical transcripts.

### Experimental Controls & Method Notes
- **Unseen stratified sample (N = 50)**: Excluded the 10-case pilot (`seed=42`, uniform) and drew 50 cases from the remaining 490 stratified by `question_type` using largest-remainder quotas (`knowledge-update`: 8, `multi-session`: 13, `single-session-assistant`: 6, `single-session-preference`: 3, `single-session-user`: 7, `temporal-reasoning`: 13; including 3 `_abs` abstention cases).
- **Three arms & system instructions**:
  - **`gtd`**: Fresh context per session/query, sandboxed `gtd` CLI (`tasks`, `ask`, `update`, `show`, `search`; read-only on probe). System instruction (`bench/memory_pilot.mjs`): `"Use the gtd tool. Commands: tasks, ask <title> --body <text>, update <id> <note>, update <id> --content --stdin, update <id> --patch --stdin, show <id> [--content|--all], search <query> [--grep] [--history] [--all]."`
  - **`HANDOFF.md`**: Fresh context per session/query, Pi file tools restricted to `HANDOFF.md` (`read`, `grep`, `edit`, `write`; `read` and `grep` on probe). System instruction (`bench/memory_pilot.mjs`): `"Use HANDOFF.md with the provided file tools."` Note that the `gtd` instruction lists CLI subcommands while the `HANDOFF.md` instruction is shorter (file tool schemas are supplied via tool definitions).
  - **`compact`**: Single in-memory session using Pi's native `shouldCompact` / `prepareCompaction` / `compact` with an **artificial 40,000-token policy window** (16,384 reserved, 8,000 recent tokens kept) and a **custom 1,500-word rewrite-from-scratch summary policy** (not Pi's default settings, and no full-context ~115k-token baseline was run).
- **Symmetric retrieval prompts**: Pilot ablations showed `gtd` failed to invoke tools on 9/10 probes without a retrieval cue (10% → 80% with cue), while `HANDOFF.md` already read on 10/10 probes (30% → 30% with cue). Official runs therefore give symmetric probe cues to both external-memory arms (`Consult the gtd records before answering.` / `Consult HANDOFF.md before answering.`) and none to `compact`.
- **Scoring, tariff & exclusions**:
  - Blind judge uses upstream LongMemEval [`evaluate_qa.py`](https://github.com/xiaowu0162/LongMemEval/blob/d6dc8b50a2d9ac0c99485ea28fa5755c62414c34/src/evaluation/evaluate_qa.py) templates (SHA-256 `ecce9c4c79dc89d99534ac17b383a5cbb5b9f0c69ee98adaf0684742e3d95251`) on **`deepseek-flash` (the same model being evaluated, with no human audit yet)**; scores are not interchangeable with official GPT-4o leaderboard numbers.
  - CNY spend uses the DeepSeek API `2027-01-01` holiday tariff table (`¥1/M` input, `¥0.02/M` cache read, `¥4/M` output; source: `https://api-docs.deepseek.com/quick_start/pricing`). Raw Pi USD ledger totals are also recorded in the summary JSON (`$18.20` total across all runs).
  - **48 cases completed all three arms** (case `#369` initially hit an `assert(prep)` harness bug on round 10 after a 78k-char session; after fixing `memory_pilot.mjs` to skip compaction when `prepareCompaction` returns `undefined`, `#369` completed cleanly with 1 logged skip and is included in the 48 paired cases). **2 cases were excluded** from paired scoring due to provider `content_filter`:
    - `#44` (`001be529`): `gtd` and `HANDOFF.md` hit `content_filter` on session 34; `compact` reached round 40 and hit `content_filter` during summarization.
    - `#492` (`16c90bf4`): `compact` hit `content_filter` during summarization (`gtd` and `HANDOFF.md` completed).

### Paired Results (N = 48 Completed Across All Four Arms)

Full generated reports: [bench/longmem-s-50-summary.json](../bench/longmem-s-50-summary.json) · [bench/longmem-s-50-handoff-nowrite-summary.json](../bench/longmem-s-50-handoff-nowrite-summary.json)

| Arm | Blind Judge Accuracy | Probe Tool Rate | Total Cost (CNY) | Write / Summary / Probe (CNY) | CNY / Question | **CNY / Correct** |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| **`gtd`** | **38/48 (79.2%)** | 47/48 (97.9%) | **¥15.01** | ¥14.85 / ¥0 / ¥0.16 | **¥0.313** | **¥0.395** |
| **`HANDOFF.md` (`no-write`)** | **39/48 (81.3%)** | 48/48 (100%) | ¥44.96 | ¥43.98 / ¥0 / ¥0.98 | ¥0.937 | ¥1.153 |
| **`compact`** | 30/48 (62.5%) | — | ¥20.77 | ¥9.73 / ¥10.92 / ¥0.12 | ¥0.433 | ¥0.692 |
| **`HANDOFF.md` (default)** | 14/48 (29.2%) | 48/48 (100%) | ¥22.91 | ¥22.64 / ¥0 / ¥0.27 | ¥0.477 | ¥1.637 |

- **All completed per arm (unpaired)**: `gtd` **39/49 (79.6%)** (¥15.37), `HANDOFF.md (no-write)` **40/49 (81.6%)** (¥46.06), `compact` 30/48 (62.5%) (¥20.77), `HANDOFF.md` (default) 14/49 (28.6%) (¥23.41).
- **Exact two-sided McNemar tests (paired N = 48)**:
  - `gtd` vs `HANDOFF.md (no-write)`: 4–5 (**`p = 1.00`** — statistically indistinguishable accuracy, also 4–5 `p = 1.00` on N = 49)
  - `gtd` vs `HANDOFF.md` (default): 28–4 (**`p = 0.000019`**, Bonferroni across original 3-arm comparisons `p = 0.000058`)
  - `HANDOFF.md (no-write)` vs `HANDOFF.md` (default): 29–4 (**`p = 0.000011`**)
  - `compact` vs `HANDOFF.md` (default): 18–2 (**`p = 0.00040`**, Bonferroni `p = 0.0012`)
  - `gtd` vs `compact`: 12–4 (+16.7 pp, `p = 0.077`, Bonferroni `p = 0.23` — **not significant after correction**)
  - Failures-as-wrong sensitivity (N = 50, counting excluded arms as incorrect: `gtd` 39/50 = 78.0%, `HANDOFF.md (no-write)` 40/50 = 80.0%, `compact` 30/50 = 60.0%, `HANDOFF.md` default 14/50 = 28.0%): `gtd` vs `compact` is 13–4 (`p = 0.049`, Bonferroni `p = 0.147` — **not significant after correction**).
- **Cost**: At matched ~80% accuracy, `gtd` spent **66.6% less** than `HANDOFF.md (no-write)` (¥15.01 vs ¥44.96, **3.00× cheaper**, cheaper in **49 of 49** paired cases), **27.7% less** than `compact` (¥15.01 vs ¥20.77; `compact` summarization alone cost ¥10.92, exceeding its ¥9.73 write cost), and **34.5% less** than default `HANDOFF.md` (¥15.01 vs ¥22.91). Original 3-arm run spend including partial/failed episodes and 146 judge calls (¥0.030): **¥60.70** (Pi USD ledger: `$18.20`); follow-up 49-case `HANDOFF.md (no-write)` run + 49 judge calls (¥0.011): **¥46.07** (`$13.82`).

#### Breakdown by Question Type (Paired N = 48; note small per-type n = 3–13)

| Question Type | N | `gtd` | `HANDOFF.md (no-write)` | `compact` | `HANDOFF.md` (default) |
| :--- | ---: | ---: | ---: | ---: | ---: |
| `knowledge-update` | 8 | **7/8 (88%)** | **7/8 (88%)** | **7/8 (88%)** | 3/8 (38%) |
| `multi-session` | 13 | **8/13 (62%)** | 7/13 (54%) | **8/13 (62%)** | 5/13 (38%) |
| `single-session-assistant` | 5 | 4/5 (80%) | **5/5 (100%)** | 3/5 (60%) | 2/5 (40%) |
| `single-session-preference` | 3 | **3/3 (100%)** | **3/3 (100%)** | 2/3 (67%) | 0/3 (0%) |
| `single-session-user` | 6 | **6/6 (100%)** | 5/6 (83%) | 5/6 (83%) | 3/6 (50%) |
| `temporal-reasoning` | 13 | 10/13 (77%) | **12/13 (92%)** | 5/13 (38%) | 1/13 (8%) |

#### HANDOFF Failure Analysis & `no-write` Ablation

Inspecting all 49 completed default `HANDOFF.md` workspaces shows that default `HANDOFF.md` failed mainly through **lossy whole-file rewrites**, not read-tool truncation:
- **Default `HANDOFF.md` (`read/grep/edit/write`)**: final file size min `844 B`, median `13,261 B` (~13 KB), max `149,461 B` (~146 KB); **43 of 49 final files stayed at or under 50 KB**; the model issued **442 whole-file `write` calls** (274 after round 1 without reading the file first, affecting all 49 cases). Episodes with files **> 50 KB scored 4/6 (67%)**, whereas **≤ 50 KB scored 10/43 (23%)**.
- **`HANDOFF.md (no-write)` (`read/grep/edit`, disabling `write` with the exact same prompts)**: removing `write` eliminated blind overwrites (0 whole-file writes) and raised accuracy from **29.2% → 81.3%** (matching `gtd`'s 79.2%, `p = 1.00`), **but exposed the opposite single-file failure mode**: all **49 of 49** files grew past 50 KB (min `79.0 KB`, median `110.5 KB`, max `186.1 KB`), forcing repeated paginated reads and pushing cost to **3.00× `gtd`** (¥44.96 vs ¥15.01; probe cost alone jumped 6.1× from ¥0.16 to ¥0.98).

#### Reproduce LongMemEval-S

```bash
# 1. Dry-run: download/verify pinned dataset & evaluate_qa.py SHA-256 and inspect the 50-case sample (no API calls)
./bench/reproduce_longmem_s.sh --dry

# 2. Run the full 50-case three-arm benchmark + blind judge (~¥60 on DeepSeek Flash, default 4 concurrency)
./bench/reproduce_longmem_s.sh bench/results/longmem-s-50-repro

# 3. Resume an interrupted run (automatically skips prior content_filter failures)
./bench/reproduce_longmem_s.sh bench/results/longmem-s-50-repro --resume

# 4. Run the HANDOFF.md (no-write) ablation arm on the same 50-case sample (~¥46)
node bench/longmem_s.mjs bench/datasets/longmemeval_s_cleaned.json bench/results/longmem-s-50-handoff-nowrite \
  --sample stratified-50 --arms handoff --probe-hint --handoff-no-write --no-early-stop --concurrency 4
node bench/longmem_s_score.mjs bench/results/longmem-s-50-handoff-nowrite \
  bench/datasets/longmemeval_s_cleaned.json bench/datasets/evaluate_qa.py --judge --allow-partial
```

---

## 2. Controlled Head-to-Head at Small Scale: `gtd` vs `HANDOFF.md` (LongMemEval Oracle, N = 160 Unseen Evaluations)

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

## 3. Local Search Latency (`gtd search`, Pure Rust std)

End-to-end wall-clock latency of the release binary (including process spawn, reading `TASKS.md` and `progress/<id>.md`, scoring/matching, and formatting output; mean of 5 runs on macOS ARM64):

| Corpus Size | `gtd search` (BM25 EN) | `gtd search` (BM25 ZH) | `gtd search --grep` |
| :--- | ---: | ---: | ---: |
| **200 tasks** (~0.4 MB logs) | **32.4 ms** | **26.8 ms** | **20.9 ms** |
| **1,000 tasks** (~2.0 MB logs) | **84.9 ms** | **60.9 ms** | **35.5 ms** |

---

## 4. Summary of Earlier Design Ablations

Before the controlled head-to-head above, earlier ablations established three architectural properties that guided `gtd`'s `show --content`/`--all`, `update --content`/`--patch`, and `search` features:

1. **Write timing**: Recording `gtd update` before context compaction outperforms retroactive post-compaction notes (`late`) and stale one-shot checkpoints (`once`).
2. **Topic decomposition**: Splitting independent topics into separate `gtd` tasks outperformed stuffing all topics into one shared task (+12.5% coverage on a 48-case held-out split) and kept single-topic fresh-session recovery prompts compact (~1k tokens vs ~17.5k tokens for full compacted history).
3. **Append-only log + projected view**: Keeping `progress/<id>.md` append-only while projecting the latest `--content`/`--patch` revision in default `show` (and preserving full history in `show --all`) resolved state-override confusion (`knowledge-update` rose to 95.0% LLM Judge accuracy) without losing auditability.

---

## 5. Scope & Limitations

- **Accuracy parity**: At 8 topics per workspace (`HANDOFF.md` ~25 KB, below typical 51.2 KB `read` truncation limits), `gtd` and `HANDOFF.md + edit/grep` achieve **statistically indistinguishable factual accuracy** (`p = 0.50` on LLM Judge). The primary measured advantage at this scale is cost efficiency (-19.9% total, -16.8% `$/correct`) alongside task lifecycle guarantees (atomic `--start`/`--release`, cross-project dispatch/replies, Git anchors, append-only audit).
- **Task domain**: LongMemEval measures personal-chat trivia recall on a single model (`deepseek-flash`, `thinkingLevel: "off"`). It does not directly measure multi-agent concurrency, cross-project routing, or larger 30–100+ task workspaces where single-file handoffs exceed read truncation limits.

---

## 6. Reproducing LongMemEval Oracle (Section 2)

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
