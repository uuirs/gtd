# Reproducing the LongMemEval-S Benchmarks

Self-contained runbook for reproducing the 50-case stratified LongMemEval-S benchmarks (`gtd` vs `HANDOFF.md` vs `compact` vs `HANDOFF.md write-hint` / `no-write`) documented in [docs/BENCHMARKS.md](../docs/BENCHMARKS.md).

## 1. Files in this directory

| File | Purpose |
| :--- | :--- |
| `compare.mjs`, `stats.mjs` | Offline four-way comparison and exact paired tests. |
| `tariff.json`, `tariff.mjs` | Historical rates, preflight checks and cost accounting. |
| `reproduce_longmem_s.sh` | One-command wrapper: preflight checks, pinned dataset download + SHA-256 verification, three-arm or `handoff` ablation run, and blind judge scoring. |
| `longmem_s.mjs` | Orchestrator for `pilot-10` and `stratified-50` samples, concurrency control, `--resume`, and `--skip-failed`. |
| `memory_pilot.mjs` | Single-episode runner for `gtd`, `handoff` (default, `--handoff-write-hint`, or `--handoff-no-write`), and `compact` (Pi 40k policy window). |
| `longmem_s_score.mjs` | Blind DeepSeek Flash scorer using upstream `evaluate_qa.py` templates; computes paired metrics, per-type breakdown, McNemar + Bonferroni tests, `failuresAsWrong` sensitivity, and `HANDOFF.md` diagnostics. |
| `schedule.mjs`, `schedule.test.mjs` | Session scheduler helper and unit tests. |
| `longmem-s-50-summary.json` | Published 50-case 3-arm report (48 paired completions). |
| `longmem-s-50-handoff-write-hint-summary.json` | Published 50-case `HANDOFF.md (write-hint)` report (all standard tools enabled + neutral `edit`/`write` choice reminder; 49 completions). |
| `longmem-s-50-handoff-nowrite-summary.json` | Archived 50-case `HANDOFF.md (no-write)` ablation report (49 completions). |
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
   - `reproduce_longmem_s.sh` reads the executable path from Cargo’s release build JSON, including custom target directories.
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
node bench/compare.mjs
node bench/compare.mjs --json
node --test bench/*.test.mjs
./bench/reproduce_longmem_s.sh --dry
```

Only Node.js 24+ and the two published reports are needed for comparison. The dry run may download pinned files. It skips the tariff, Pi and build checks.

### Preflight before either paid run

```sh
./bench/reproduce_longmem_s.sh --check
```

This checks the Beijing calendar date (UTC+8), Pi module path, binary version, data and sample without contacting the model. It does not test credentials. The [bundled rates](tariff.json) cover 2027-01-01 only. For other dates export `GTD_TARIFF_FILE=/absolute/path/to/rates.json` using the same date-keyed format. Supply verified CNY per million uncached input, cache read and output tokens (`in`, `cache`, `out`) and a `source` for each date, including the next day if crossing midnight.

Paid runs save rates in `<out>/tariff.json`. Conflicting rates for a date are rejected. The runner and judge check the date before requests. If a date is missing, add verified rates and resume. With cached votes, offline scoring preserves accuracy and token counts and prints `null` for affected CNY totals if rates are unavailable or cache writes are unpriced.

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

### Step 3: Run the 50-case `HANDOFF.md (write-hint)` follow-up (optional)

Runs only the `handoff` arm with all standard file tools (`read`/`grep`/`edit`/`write`) enabled and a neutral write-time reminder to choose `edit` or `write` as appropriate (~40 min at concurrency 4–5, ~¥41):

```sh
./bench/reproduce_longmem_s.sh --handoff-write-hint bench/results/longmem-s-50-handoff-write-hint-repro
```

(Pass `--handoff-no-write` instead to reproduce the archived `write`-disabled ablation.)

Compare your two reports offline with the main run first. Add `--json` for machine-readable output.

```sh
node bench/compare.mjs bench/results/longmem-s-50-repro/report.json \
  bench/results/longmem-s-50-handoff-write-hint-repro/report.json
```

Accuracy, per-arm Wilson 95% intervals, costs and all six exact two-sided McNemar tests use the four-way intersection. Bonferroni adjusts across six tests. Cost wins count all paired questions with known costs, excluding ties from both win counts. The comparison checks question identities, versions and sample settings. Review tariff dates when comparing runs made on different days.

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

1. **Provider `content_filter` exits (exit code `2`)**:
   On DeepSeek, `#44` (`001be529`, distractor session 34) and `#492` (`16c90bf4`, `compact` summarization) trigger `Provider finish_reason: content_filter`. `longmem_s.mjs` logs these to `<out>/failures.jsonl`, continues running all other cases, and exits with status `2`. `reproduce_longmem_s.sh` treats exit code `2` as expected partial completion and scores with `--allow-partial` (reporting both paired metrics and `failuresAsWrong` sensitivity).
2. **Never reuse an output directory across different flags**:
   `memory_pilot.mjs` asserts `config.json` equality on `--resume` to prevent mixing incompatible runs. Use a fresh output directory when changing flags.
