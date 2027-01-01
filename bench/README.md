# Reproducing the LongMemEval-S Benchmarks

Self-contained runbook for reproducing the 50-case stratified LongMemEval-S benchmarks (`gtd` vs `HANDOFF.md` vs `compact` vs `HANDOFF.md no-write`) documented in [docs/BENCHMARKS.md](../docs/BENCHMARKS.md).

## 1. Files in this directory

| File | Purpose |
| :--- | :--- |
| `reproduce_longmem_s.sh` | One-command wrapper: preflight checks, pinned dataset download + SHA-256 verification, 50-case 3-arm run, and blind judge scoring. |
| `longmem_s.mjs` | Orchestrator for `pilot-10` and `stratified-50` samples, concurrency control, `--resume`, and `--skip-failed`. |
| `memory_pilot.mjs` | Single-episode runner for `gtd`, `handoff` (default or `--handoff-no-write`), and `compact` (Pi 40k policy window). |
| `longmem_s_score.mjs` | Blind DeepSeek Flash scorer using upstream `evaluate_qa.py` templates; computes paired metrics, per-type breakdown, McNemar + Bonferroni tests, `failuresAsWrong` sensitivity, and `HANDOFF.md` diagnostics. |
| `schedule.mjs`, `schedule.test.mjs` | Session scheduler helper and unit tests. |
| `longmem-s-50-summary.json` | Published 50-case 3-arm report (48 paired completions). |
| `longmem-s-50-handoff-nowrite-summary.json` | Published 50-case `HANDOFF.md (no-write)` ablation report (49 completions). |
| `longmem-s-*-summary.json` | Earlier 10-case pilot and retrieval-cue ablation summaries (`10% -> 80%` on `gtd`, `30% -> 30%` on `HANDOFF.md`). |

Local datasets (`bench/datasets/`) and per-run artifacts (`bench/results/`) are gitignored.

---

## 2. Prerequisites

Verify these before starting:

1. **Node.js 24+**, **ripgrep (`rg`)**, and **curl**:
   ```sh
   node -v   # >= v24
   rg --version
   curl --version
   ```
2. **Pi coding agent (`@earendil-works/pi-coding-agent` 0.85.1)** with a configured `deepseek` provider (`deepseek-flash`):
   - Default path checked by the scripts:
     `/opt/homebrew/lib/node_modules/@earendil-works/pi-coding-agent/dist/index.js`
   - If installed elsewhere, export `PI_MODULE`:
     ```sh
     export PI_MODULE="/absolute/path/to/@earendil-works/pi-coding-agent/dist/index.js"
     ```
3. **`gtd` binary**:
   - `reproduce_longmem_s.sh` automatically runs `cargo build --release` and uses `./target/release/gtd`.
   - To use a prebuilt binary without Cargo, set:
     ```sh
     export GTD_BIN="$(command -v gtd)"
     ```

---

## 3. Dataset Download & Placement

Two upstream files are required under `bench/datasets/`:

| Local path | Pinned URL | Expected SHA-256 |
| :--- | :--- | :--- |
| `bench/datasets/longmemeval_s_cleaned.json` (~265 MB) | `https://huggingface.co/datasets/xiaowu0162/longmemeval-cleaned/resolve/98d7416c24c778c2fee6e6f3006e7a073259d48f/longmemeval_s_cleaned.json` | `d6f21ea9d60a0d56f34a05b609c79c88a451d2ae03597821ea3d5a9678c3a442` |
| `bench/datasets/evaluate_qa.py` (~7 KB) | `https://raw.githubusercontent.com/xiaowu0162/LongMemEval/d6dc8b50a2d9ac0c99485ea28fa5755c62414c34/src/evaluation/evaluate_qa.py` | `ecce9c4c79dc89d99534ac17b383a5cbb5b9f0c69ee98adaf0684742e3d95251` |

### Option A: Automatic download (recommended)

```sh
./bench/reproduce_longmem_s.sh --dry
```

This downloads both files to `bench/datasets/` (using `.tmp` atomic writes), verifies exact SHA-256 checksums, and prints the 50-case stratified sample table with **zero API calls**. If you need a proxy, `export https_proxy=...` beforehand.

### Option B: Manual placement (offline / mirror)

Place both files at the exact paths in the table above, then verify:

```sh
shasum -a 256 bench/datasets/longmemeval_s_cleaned.json bench/datasets/evaluate_qa.py
```

---

## 4. Step-by-Step Runbook

Run all commands from the repository root.

### Step 1: Zero-cost sanity check

```sh
node --test bench/schedule.test.mjs
./bench/reproduce_longmem_s.sh --dry
```

### Step 2: Run the 50-case 3-arm benchmark (`gtd`, `HANDOFF.md`, `compact`)

- Default concurrency: `4` (override via `CONCURRENCY=2` if rate-limited or CPU-constrained).
- Typical runtime: ~1.5 hours at concurrency 4.
- Measured spend on `2027-01-01` DeepSeek Flash holiday tariff: ~¥60.70 (Pi USD ledger: `$18.20`).

```sh
CONCURRENCY=4 ./bench/reproduce_longmem_s.sh bench/results/longmem-s-50-repro
```

To resume after an interruption (reuses per-round checkpoints and skips prior `content_filter` failures):

```sh
CONCURRENCY=4 ./bench/reproduce_longmem_s.sh bench/results/longmem-s-50-repro --resume
```

### Step 3: Run the 50-case `HANDOFF.md (no-write)` ablation (optional)

Runs only the `handoff` arm with the `write` tool disabled (`read`/`grep`/`edit` only) on the exact same 50-case sample (~50 min at concurrency 4, ~¥46):

```sh
node bench/longmem_s.mjs \
  bench/datasets/longmemeval_s_cleaned.json \
  bench/results/longmem-s-50-handoff-nowrite-repro \
  --sample stratified-50 \
  --arms handoff \
  --probe-hint \
  --handoff-no-write \
  --no-early-stop \
  --concurrency 4

node bench/longmem_s_score.mjs \
  bench/results/longmem-s-50-handoff-nowrite-repro \
  bench/datasets/longmemeval_s_cleaned.json \
  bench/datasets/evaluate_qa.py \
  --judge --allow-partial
```

### Step 4: Re-score an existing output directory (zero extra API cost)

Judge votes are cached by prompt hash in `<out>/votes.jsonl`. Re-running without `--judge` recomputes all tables and rewrites `<out>/report.json` with no API calls:

```sh
node bench/longmem_s_score.mjs \
  bench/results/longmem-s-50-repro \
  bench/datasets/longmemeval_s_cleaned.json \
  bench/datasets/evaluate_qa.py \
  --allow-partial
```

---

## 5. Things to Watch Out For Later

1. **Tariff date check in `longmem_s_score.mjs`**:
   `longmem_s_score.mjs` looks up CNY per-million-token rates in its `TARIFF` table by Beijing date (`UTC+8`) and intentionally fails on unknown dates so stale holiday rates are not silently applied. When running on a new date, add that date's verified DeepSeek pricing entry to `TARIFF` in `bench/longmem_s_score.mjs`. Raw Pi USD totals (`totalUsdAll`) are always recorded alongside CNY.
2. **Provider `content_filter` exits (exit code `2`)**:
   On DeepSeek, `#44` (`001be529`, distractor session 34) and `#492` (`16c90bf4`, `compact` summarization) trigger `Provider finish_reason: content_filter`. `longmem_s.mjs` logs these to `<out>/failures.jsonl`, continues running all other cases, and exits with status `2`. `reproduce_longmem_s.sh` treats exit code `2` as expected partial completion and scores with `--allow-partial` (reporting both paired metrics and `failuresAsWrong` sensitivity).
3. **Never reuse an output directory across different flags**:
   `memory_pilot.mjs` asserts `config.json` equality on `--resume` to prevent mixing incompatible runs. Use a fresh output directory when changing flags.
