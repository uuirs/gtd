# gtd Benchmarks

Date: 2027-01-01 / 2027-01-02  
Model: `deepseek/deepseek-flash` (`thinkingLevel: "off"`) · Versions: `pi` 0.85.1, `gtd` 0.1.0  
Dataset: LongMemEval-S (`longmemeval_s_cleaned.json`, SHA-256 `d6f21ea9d60a0d56f34a05b609c79c88a451d2ae03597821ea3d5a9678c3a442`)

> **Help us debug these benchmarks.** Evaluation harnesses are easy to get subtly wrong. Every runner, prompt, sampling manifest, scoring script and per-question summary lives in [`bench/`](../bench/). If you spot a harness bug, unfair prompt, billing error or better baseline, please open an issue or PR.

---

## 1. Long-History Five-Arm Benchmark: `gtd` vs `HANDOFF.md` vs Compaction (LongMemEval-S, N = 50 Stratified)

To test persistent memory across long multi-session histories (~48 sessions per episode, 39–61 sessions), we ran a 50-case stratified evaluation on `longmemeval_s_cleaned.json` comparing five memory setups on identical transcripts.

### Experimental Controls & Method Notes
- **Unseen stratified sample (N = 50)**: Excluded the 10-case pilot (`seed=42`, uniform) and drew 50 cases from the remaining 490 stratified by `question_type` using largest-remainder quotas (`knowledge-update`: 8, `multi-session`: 13, `single-session-assistant`: 6, `single-session-preference`: 3, `single-session-user`: 7, `temporal-reasoning`: 13; including 3 `_abs` abstention cases).
- **Five methods across three runs**:
  - **`gtd`**: Fresh context per session/query, sandboxed `gtd` CLI (`tasks`, `ask`, `update`, `show`, `search`; read-only on probe). System instruction (`bench/memory_pilot.mjs`): `"Use the gtd tool. Commands: tasks, ask <title> --body <text>, update <id> <note>, update <id> --content --stdin, update <id> --patch --stdin, show <id> [--content|--all], search <query> [--grep] [--history] [--all]."`
  - **`HANDOFF.md` (default)**: Fresh context per session/query, Pi file tools restricted to `HANDOFF.md` (`read`, `grep`, `edit`, `write`; `read` and `grep` on probe). System instruction (`bench/memory_pilot.mjs`): `"Use HANDOFF.md with the provided file tools."` Note that the `gtd` instruction lists CLI subcommands while the `HANDOFF.md` instruction is shorter (file tool schemas are supplied via tool definitions).
  - **`HANDOFF.md (write-hint)`**: A follow-up run kept all four standard file tools (`read`, `grep`, `edit`, `write`) enabled and replaced the per-round write cue with a neutral reminder to choose between `edit` and `write`: `"Update HANDOFF.md concisely; choose edit (to append/update) or write (to overwrite) as appropriate."`
  - **`HANDOFF.md (no-write)`**: A follow-up ablation used the same prompts as default `HANDOFF.md` with only `read`, `grep` and `edit` (`write` disabled). It skipped `#44` after the original content filter failure.
  - **`compact`**: Single in-memory session using Pi's native `shouldCompact` / `prepareCompaction` / `compact` with an **artificial 40,000-token policy window** (16,384 reserved, 8,000 recent tokens kept) and a **custom 1,500-word rewrite-from-scratch summary policy** (not Pi's default settings, and no full-context ~115k-token baseline was run).
- **Symmetric retrieval prompts**: Pilot ablations showed `gtd` failed to invoke tools on 9/10 probes without a retrieval cue (10% → 80% with cue), while `HANDOFF.md` already read on 10/10 probes (30% → 30% with cue). Official runs therefore give symmetric probe cues to both external-memory arms (`Consult the gtd records before answering.` / `Consult HANDOFF.md before answering.`) and none to `compact`.
- **Scoring, tariff & exclusions**:
  - Blind judge uses upstream LongMemEval [`evaluate_qa.py`](https://github.com/xiaowu0162/LongMemEval/blob/d6dc8b50a2d9ac0c99485ea28fa5755c62414c34/src/evaluation/evaluate_qa.py) templates (SHA-256 `ecce9c4c79dc89d99534ac17b383a5cbb5b9f0c69ee98adaf0684742e3d95251`) on **`deepseek-flash` (the same model being evaluated, with no human audit yet)**; scores are not interchangeable with official GPT-4o leaderboard numbers.
  - CNY spend uses the DeepSeek API `2027-01-01` holiday tariff table (`¥1/M` input, `¥0.02/M` cache read, `¥4/M` output; source: `https://api-docs.deepseek.com/quick_start/pricing`). Raw Pi USD ledger totals are also recorded in the summary JSON (`$18.20` original three-arm run).
  - **48 cases completed all three arms** (case `#369` initially hit an `assert(prep)` harness bug on round 10 after a 78k-char session; after fixing `memory_pilot.mjs` to skip compaction when `prepareCompaction` returns `undefined`, `#369` completed cleanly with 1 logged skip and is included in the 48 paired cases). **2 cases were excluded** from paired scoring due to provider `content_filter`:
    - `#44` (`001be529`): `gtd` and `HANDOFF.md` hit `content_filter` on session 34; `compact` reached round 40 and hit `content_filter` during summarization.
    - `#492` (`16c90bf4`): `compact` hit `content_filter` during summarization (`gtd` and `HANDOFF.md` completed).

### Paired Results (N = 48 Completed Across All Five Arms)

Full generated reports: [bench/longmem-s-50-summary.json](../bench/longmem-s-50-summary.json) · [bench/longmem-s-50-handoff-write-hint-summary.json](../bench/longmem-s-50-handoff-write-hint-summary.json) · [bench/longmem-s-50-handoff-nowrite-summary.json](../bench/longmem-s-50-handoff-nowrite-summary.json)

| Arm | Blind Judge Accuracy | Probe Tool Rate | Total Cost (CNY) | Write / Summary / Probe (CNY) | CNY / Question | **CNY / Correct** |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| **`gtd`** | **38/48 (79.2%)** | 47/48 (97.9%) | **¥15.01** | ¥14.85 / ¥0 / ¥0.16 | **¥0.313** | **¥0.395** |
| **`HANDOFF.md` (`write-hint`)** | **38/48 (79.2%)** | 48/48 (100%) | ¥39.31 | ¥38.41 / ¥0 / ¥0.90 | ¥0.819 | ¥1.034 |
| **`HANDOFF.md` (`no-write`)** | **39/48 (81.3%)** | 48/48 (100%) | ¥44.96 | ¥43.98 / ¥0 / ¥0.98 | ¥0.937 | ¥1.153 |
| **`compact`** | 30/48 (62.5%) | — | ¥20.77 | ¥9.73 / ¥10.92 / ¥0.12 | ¥0.433 | ¥0.692 |
| **`HANDOFF.md` (default)** | 14/48 (29.2%) | 48/48 (100%) | ¥22.91 | ¥22.64 / ¥0 / ¥0.27 | ¥0.477 | ¥1.637 |

- **All completed per arm (unpaired)**: `gtd` **39/49 (79.6%)** (¥15.37), `HANDOFF.md (write-hint)` **39/49 (79.6%)** (¥40.53), `HANDOFF.md (no-write)` **40/49 (81.6%)** (¥46.06), `compact` 30/48 (62.5%) (¥20.77), `HANDOFF.md` (default) 14/49 (28.6%) (¥23.41).
The [offline comparison](../bench/compare.mjs) uses the 48 common questions for accuracy, spending, costs per correct answer and paired tests. Costs exclude judge calls. The 95% Wilson intervals for individual accuracies are 65.7–88.3% for `gtd`, 65.7–88.3% for `write-hint`, 68.1–89.8% for `no-write`, 48.4–74.8% for `compact` and 18.2–43.2% for default HANDOFF. These intervals describe each arm separately.

| A vs B | Only A correct | Only B correct | Exact two-sided McNemar p | Bonferroni (10 tests) |
|---|---:|---:|---:|---:|
| gtd vs write-hint | 5 | 5 | 1 | 1 |
| gtd vs no-write | 4 | 5 | 1 | 1 |
| gtd vs compact | 12 | 4 | 0.076813 | 0.768127 |
| gtd vs default HANDOFF | 28 | 4 | 0.0000193 | 0.000193 |
| write-hint vs no-write | 3 | 4 | 1 | 1 |
| write-hint vs compact | 10 | 2 | 0.038574 | 0.385742 |
| write-hint vs default HANDOFF | 26 | 2 | 0.00000303 | 0.0000303 |
| no-write vs compact | 12 | 3 | 0.035156 | 0.351563 |
| no-write vs default HANDOFF | 29 | 4 | 0.0000109 | 0.000109 |
| compact vs default HANDOFF | 18 | 2 | 0.000402 | 0.004025 |

The original three-arm JSON adjusts for three comparisons (`gtd` vs `compact` adjusted p ≈ 0.23). The combined five-arm analysis adjusts for ten. Counting missing answers as wrong on all 50 questions gives 39, 39, 40, 30 and 14 correct respectively in the order of the accuracy table. The original three-arm sensitivity analysis gives 13–4 for `gtd` vs `compact` (raw p ≈ 0.049, adjusted p ≈ 0.147).

On the 48 common questions, `gtd` cost 61.8% less than `write-hint`, 66.6% less than `no-write`, 27.7% less than `compact` and 34.5% less than default HANDOFF. Using all available priced pairs, `gtd` was cheaper in 49/49 against each file variant and 48/48 against `compact`.

Original 3-arm run spend including partial/failed episodes and 146 judge calls (¥0.030): **¥60.70** (Pi USD ledger: `$18.20`); follow-up 49-case `HANDOFF.md (write-hint)` run + 49 judge calls (¥0.011): **¥40.99** (`$12.29`); follow-up 49-case `HANDOFF.md (no-write)` run + 49 judge calls (¥0.011): **¥46.07** (`$13.82`).

#### Breakdown by Question Type (Paired N = 48; note small per-type n = 3–13)

| Question Type | N | `gtd` | `HANDOFF.md (write-hint)` | `HANDOFF.md (no-write)` | `compact` | `HANDOFF.md` (default) |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| `knowledge-update` | 8 | 7/8 (88%) | **8/8 (100%)** | 7/8 (88%) | 7/8 (88%) | 3/8 (38%) |
| `multi-session` | 13 | **8/13 (62%)** | 6/13 (46%) | 7/13 (54%) | **8/13 (62%)** | 5/13 (38%) |
| `single-session-assistant` | 5 | 4/5 (80%) | 4/5 (80%) | **5/5 (100%)** | 3/5 (60%) | 2/5 (40%) |
| `single-session-preference` | 3 | **3/3 (100%)** | **3/3 (100%)** | **3/3 (100%)** | 2/3 (67%) | 0/3 (0%) |
| `single-session-user` | 6 | **6/6 (100%)** | **6/6 (100%)** | 5/6 (83%) | 5/6 (83%) | 3/6 (50%) |
| `temporal-reasoning` | 13 | 10/13 (77%) | 11/13 (85%) | **12/13 (92%)** | 5/13 (38%) | 1/13 (8%) |

#### HANDOFF Failure Analysis & Ablations (`write-hint` & `no-write`)

Across 49 completed default HANDOFF episodes, the model issued **442 whole-file write calls**. The tool error logs include four failed write calls in those episodes. The count measures attempts. Final files ranged from 844 to 149,461 bytes (median 13,261). Accuracy was 10/43 for files ≤50,000 bytes and 4/6 for larger files.

With all four file tools kept enabled and a neutral write-time reminder (`--handoff-write-hint`), whole-file writes dropped from 442 to **105** across 49 completed episodes, 45/49 files exceeded 50,000 bytes (median 115,761, max 157,932), and accuracy on the common 48 rose from 14/48 to **38/48 (79.2%)**—matching `gtd` at **2.62×** the cost (¥39.31 vs ¥15.01).

For reference, an earlier `no-write` ablation (disabling `write` completely; [summary](../bench/longmem-s-50-handoff-nowrite-summary.json)) produced 49/49 files >50,000 bytes (median 110,518), **39/48 (81.3%)** accuracy, and **¥44.96** (3.00× `gtd`). Both ablations point to the same tradeoff: preserving history in a single `HANDOFF.md` recovers accuracy, but repeated reads/edits on a ~115 KB file incur 2.6–3.0× the token cost of task-scoped `gtd` records.

#### Reproduce LongMemEval-S

```sh
node bench/compare.mjs                  # Offline, published summaries only
node bench/compare.mjs --json           # Same results as structured data
./bench/reproduce_longmem_s.sh --dry    # Pinned data and sample, no model calls
./bench/reproduce_longmem_s.sh --check  # Also check tariff, Pi path and binary
```

The [runbook](../bench/README.md) covers the two paid commands, resuming and offline scoring. The bundled tariff covers 2027-01-01 (UTC+8). New dates require verified rates before paid requests. Each run saves its tariff snapshot. When cached votes suffice, missing rates leave affected CNY figures null while preserving accuracy and token counts.

---

## 2. Local Search Latency (`gtd search`, Pure Rust std)

End-to-end wall-clock latency of the release binary (including process spawn, reading `TASKS.md` and `progress/<id>.md`, scoring/matching, and formatting output; mean of 5 runs on macOS ARM64):

| Corpus Size | `gtd search` (BM25 EN) | `gtd search` (BM25 ZH) | `gtd search --grep` |
| :--- | ---: | ---: | ---: |
| **200 tasks** (~0.4 MB logs) | **32.4 ms** | **26.8 ms** | **20.9 ms** |
| **1,000 tasks** (~2.0 MB logs) | **84.9 ms** | **60.9 ms** | **35.5 ms** |

---

## 3. Scope & Limitations

- **Statistical scope**. Matching accuracy between `write-hint` and `gtd` (38/48 vs 38/48) does not establish formal equivalence on a 48-question sample. The 16.7 percentage point difference between `gtd` and the custom 40k compaction policy is inconclusive. These results cover one model, one sample and one pricing schedule.
- **Task domain & model scope**: LongMemEval-S measures personal-chat factual recall on a single model (`deepseek-flash`, `thinkingLevel: "off"`) using a same-model blind judge without human audit. It does not directly measure multi-agent concurrency, cross-project dispatch/replies, Git staleness checks, or append-only auditability.
