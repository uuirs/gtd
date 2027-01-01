#!/usr/bin/env bash
# Reproduce the LongMemEval-S 50-case stratified three-arm benchmark
# (gtd vs HANDOFF.md vs Pi compaction, with symmetric retrieval prompts on gtd & HANDOFF.md).
#
# Prerequisites:
#   - Node 24+
#   - Pi coding agent (@earendil-works/pi-coding-agent) configured with deepseek/deepseek-flash
#     (set PI_MODULE=/path/to/pi-coding-agent/dist/index.js if outside default Homebrew path)
#   - ripgrep (rg) and curl on PATH
#   - gtd binary (builds the release binary via cargo if GTD_BIN is not set)
#
# Usage (add --handoff-no-write for the separate ablation):
#   ./bench/reproduce_longmem_s.sh --dry                  # Download/verify dataset & inspect 50-case sample (no API calls)
#   ./bench/reproduce_longmem_s.sh --check                # Verify tariff, build and sample without paid calls
#   ./bench/reproduce_longmem_s.sh [out_dir]              # Paid benchmark and blind judge
#   ./bench/reproduce_longmem_s.sh [out_dir] --resume     # Resume an interrupted run (skipping prior content_filter failures) and score
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

DATA_DIR="bench/datasets"
DATASET="$DATA_DIR/longmemeval_s_cleaned.json"
EVAL_PY="$DATA_DIR/evaluate_qa.py"
DATASET_SHA="d6f21ea9d60a0d56f34a05b609c79c88a451d2ae03597821ea3d5a9678c3a442"
EVAL_SHA="ecce9c4c79dc89d99534ac17b383a5cbb5b9f0c69ee98adaf0684742e3d95251"
HF_REV="98d7416c24c778c2fee6e6f3006e7a073259d48f"
GH_REV="d6dc8b50a2d9ac0c99485ea28fa5755c62414c34"

CHECK=0
NO_WRITE=0
WRITE_HINT=0
DRY=0
RESUME=0
OUT=""
CONCURRENCY="${CONCURRENCY:-4}"
PI_MOD="${PI_MODULE:-/opt/homebrew/lib/node_modules/@earendil-works/pi-coding-agent/dist/index.js}"

for arg in "$@"; do
  case "$arg" in
    --handoff-no-write) NO_WRITE=1 ;;
    --handoff-write-hint) WRITE_HINT=1 ;;
    --check) CHECK=1 ;;
    --dry) DRY=1 ;;
    --resume) RESUME=1 ;;
    -h|--help)
      sed -n '2,16p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    -*)
      echo "Unknown flag: $arg" >&2
      exit 1
      ;;
    *)
      if [[ -n "$OUT" ]]; then
        echo "Unexpected positional argument: $arg (output already set to $OUT)" >&2
        exit 1
      fi
      OUT="$arg"
      ;;
  esac
done

if (( DRY + CHECK + RESUME > 1 )); then
  echo "Choose only one of --dry, --check and --resume" >&2
  exit 1
fi

if [[ "$NO_WRITE" -eq 1 && "$WRITE_HINT" -eq 1 ]]; then
  echo "Choose only one of --handoff-no-write and --handoff-write-hint" >&2
  exit 1
fi

if [[ "$NO_WRITE" -eq 1 ]]; then
  OUT="${OUT:-bench/results/longmem-s-50-handoff-nowrite-repro}"
elif [[ "$WRITE_HINT" -eq 1 ]]; then
  OUT="${OUT:-bench/results/longmem-s-50-handoff-write-hint-repro}"
else
  OUT="${OUT:-bench/results/longmem-s-50-repro}"
fi

# Preflight checks
for cmd in node rg curl; do
  command -v "$cmd" >/dev/null 2>&1 || { echo "Missing required command: $cmd" >&2; exit 1; }
done
NODE_MAJOR="$(node -p 'process.versions.node.split(".")[0]')"
if (( NODE_MAJOR < 24 )); then
  echo "Node 24+ required (found $(node -v))" >&2
  exit 1
fi
if [[ "$DRY" -eq 0 ]]; then
  node --input-type=module -e 'import {loadRates, requireRate} from "./bench/tariff.mjs";
    requireRate(loadRates(process.argv[1]))' "$OUT"
  [[ -f "$PI_MOD" ]] || { echo "PI_MODULE not found: $PI_MOD (set PI_MODULE to Pi dist/index.js)" >&2; exit 1; }
  if [[ -z "${GTD_BIN:-}" ]]; then
    command -v cargo >/dev/null 2>&1 || { echo "Missing cargo (or set GTD_BIN to a prebuilt gtd binary)" >&2; exit 1; }
  fi
fi

mkdir -p "$DATA_DIR"

download_pinned() {
  local url="$1" dest="$2"
  echo "Downloading $(basename "$dest")..."
  curl -fL "$url" -o "$dest.tmp"
  mv "$dest.tmp" "$dest"
}

if [[ ! -f "$DATASET" ]]; then
  download_pinned "https://huggingface.co/datasets/xiaowu0162/longmemeval-cleaned/resolve/${HF_REV}/longmemeval_s_cleaned.json" "$DATASET"
fi
if [[ ! -f "$EVAL_PY" ]]; then
  download_pinned "https://raw.githubusercontent.com/xiaowu0162/LongMemEval/${GH_REV}/src/evaluation/evaluate_qa.py" "$EVAL_PY"
fi

sha256_of() {
  if command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{print $1}'
  else
    sha256sum "$1" | awk '{print $1}'
  fi
}

if [[ "$(sha256_of "$DATASET")" != "$DATASET_SHA" ]]; then
  echo "SHA-256 mismatch on $DATASET; delete $DATASET and retry" >&2
  exit 1
fi
if [[ "$(sha256_of "$EVAL_PY")" != "$EVAL_SHA" ]]; then
  echo "SHA-256 mismatch on $EVAL_PY; delete $EVAL_PY and retry" >&2
  exit 1
fi

if [[ "$DRY" -eq 0 ]]; then
  if [[ -z "${GTD_BIN:-}" ]]; then
    echo "Building release gtd binary..."
    GTD_BIN="$(cargo build --release --locked --bin gtd --message-format=json-render-diagnostics |
      node -e 'const lines = require("node:fs").readFileSync(0, "utf8").trim().split("\n");
        const bin = lines.map(line => JSON.parse(line)).find(m =>
          m.reason === "compiler-artifact" && m.target.name === "gtd" && m.executable);
        if (!bin) throw Error("Cargo did not report a gtd executable");
        console.log(bin.executable)')"
  fi
  GTD_BIN="$(command -v "$GTD_BIN")" || { echo "Cannot locate GTD_BIN" >&2; exit 1; }
  export GTD_BIN
  "$GTD_BIN" --version
fi

RUN_ARGS=(
  "$DATASET" "$OUT"
  --sample stratified-50
  --probe-hint
  --no-early-stop
  --concurrency "$CONCURRENCY"
)
if [[ "$NO_WRITE" -eq 1 ]]; then
  RUN_ARGS+=(--arms handoff --handoff-no-write)
elif [[ "$WRITE_HINT" -eq 1 ]]; then
  RUN_ARGS+=(--arms handoff --handoff-write-hint)
fi
if [[ "$RESUME" -eq 1 ]]; then
  RUN_ARGS+=(--resume --skip-failed)
fi

if (( DRY || CHECK )); then
  node bench/longmem_s.mjs "${RUN_ARGS[@]}" --dry
  exit 0
fi

echo "Running 50-case stratified LongMemEval-S benchmark -> $OUT (concurrency=$CONCURRENCY)"
RUN_EXIT=0
node bench/longmem_s.mjs "${RUN_ARGS[@]}" || RUN_EXIT=$?
if [[ "$RUN_EXIT" -ne 0 && "$RUN_EXIT" -ne 2 ]]; then
  echo "Runner exited with unexpected status $RUN_EXIT" >&2
  exit "$RUN_EXIT"
fi

if [[ -f "$OUT/failures.jsonl" ]]; then
  FAIL_COUNT="$(wc -l < "$OUT/failures.jsonl" | tr -d ' ')"
  echo "Logged failure entries in $OUT/failures.jsonl: $FAIL_COUNT"
else
  echo "Logged failure entries: 0"
fi

echo "Scoring completed cases with blind DeepSeek Flash judge..."
node bench/longmem_s_score.mjs "$OUT" "$DATASET" "$EVAL_PY" --judge --allow-partial
echo "Done. Report written to $OUT/report.json"
