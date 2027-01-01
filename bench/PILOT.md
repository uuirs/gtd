# LongMemEval Oracle scaling pilot

This is a custom memory workload built from the public [LongMemEval Oracle](https://huggingface.co/datasets/xiaowu0162/longmemeval-cleaned) evidence sessions. It measures factual recall in combined histories. It does not measure completion of engineering tasks or reproduce the official LongMemEval leaderboard.

## Reproduce

Use Node 24, Pi coding agent 0.85.1 with a configured DeepSeek provider, a working ripgrep and a gtd 0.1.0 binary. Set `PI_MODULE` to the absolute path of Pi's `dist/index.js` if outside the default Homebrew prefix. Set `GTD_BIN` to the binary path for a particular build. The runner checks the exact dataset SHA-256. Use a fresh output directory. The last three commands make model calls or process their results. The judge is opt-in and reuses votes on identical inputs.

```sh
mkdir -p bench/datasets
data=bench/datasets/longmemeval_oracle.json
curl -fL https://huggingface.co/datasets/xiaowu0162/longmemeval-cleaned/resolve/main/longmemeval_oracle.json -o "$data"
out=bench/results/pilot-01
node --test bench/schedule.test.mjs
node bench/memory_pilot.mjs --dataset "$data" --blocks 2 --dry
node bench/memory_pilot.mjs --dataset "$data" --blocks 2 --out "$out"
node bench/memory_score.mjs "$out" "$data" --judge
node bench/memory_budget.mjs "$out/report.json" 20
```

## Protocol

- The first two blocks in `manifest.json` supply 16 distinct cases. The first eight questions are fixed probes. All cases are from a previous benchmark, so this pilot is exploratory. Case count is the horizontal axis. The agent chooses the number of notes or tasks.
- Each eight-case block is interleaved in rounds of up to two sessions, ordered within each case by date. The scheduler checks each session occurs once. Later blocks extend the same history. No case identifiers, reference answers or evidence flags go into write prompts. All methods receive the same transcript and factual retention objective. There is no additional guidance arm.
- gtd and HANDOFF.md use a fresh context per write and question. gtd exposes its CLI, including search. Pi file tools operate on a single Markdown file. Queries are read-only. Only the compaction arm maintains an in-memory conversation. Each question gets an independent clone of the checkpoint. Its answers never enter the next checkpoint.
- Pi's native `shouldCompact`, `prepareCompaction` and `compact` run after an ingestion round. A 40,000-token policy window with 16,384 reserved triggers compression above 23,616 tokens. Recent-history target is 8,000 tokens. This is a controlled threshold, not the model's maximum context or Pi's default settings. The compact arm can answer directly from the retained tail plus summary. Store calls and queries allow up to 16 model turns each.
- Scores use a separate blind call to the same model for factual equivalence with the reference. Missing answers count as wrong. Review disagreements manually. A repeated question at another checkpoint is a paired observation. One panel cannot establish significance.
- All prices are USD estimated from Pi usage counters, including cache reads. No provider invoices are accessed. Checkpoint costs count all writing and summarization up to that point plus only the current probes. Pilot spend counts every actual call once, including both probe sets and the judge. Probe input sums all calls, including cached input. Cold replay reprices those same calls with no cache discount.
- For a larger run supply `--blocks 16 --manifest <path>` with 16 explicit arrays of eight dataset indices under `batches`. The v1 manifest contains only ten blocks. Freeze independent target panels, check conflicts between unrelated conversations and rotate distractors before collecting evidence. Do not treat reused cases or repeated runs as independent. Avoid comparing the corrected schedule directly to v1.

## Pilot observations

One panel, two checkpoints, eight repeated questions. Same-model blind judgments are shown alongside a manual check. The only disagreement was a gtd answer at 16 topics that explicitly counted two store items and added a sweater borrowed by a relative. The judge accepted it for a reference of three store items. Preserve both scores. See [aggregate data and per-question outcomes](pilot-summary.json).

| Topics | Method | Blind | Reviewed | Input tokens/query | Write USD | Summary USD | Eight probes USD | Total USD | Cold total USD |
| ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 8 | gtd | 5/8 | 5/8 | 5,314 | .03310 | 0 | .00604 | .03914 | .13461 |
| 8 | HANDOFF.md | 6/8 | 6/8 | 8,511 | .03971 | 0 | .01794 | .05765 | .11959 |
| 8 | Compaction (retry) | 5/8 | 5/8 | 21,167 | .02185 | .01662 | .00159 | .04006 | .13399 |
| 16 | gtd | 6/8 | 5/8 | 4,653 | .07029 | 0 | .00625 | .07654 | .24513 |
| 16 | HANDOFF.md | 5/8 | 5/8 | 25,494 | .09584 | 0 | .02431 | .12015 | .29118 |
| 16 | Compaction (retry) | unavailable | unavailable | — | .04733 | .11091 | — | .15824 spent | .25613 spent |

At 16 topics gtd used 81.8% less query input than HANDOFF.md, with 32 tool calls versus 17. The file reached 54,350 bytes. The agent used 14 reads and 3 greps. At 8 topics repricing without cache discounts reverses the total cost ordering between gtd and HANDOFF.md. Results depend on both access patterns and caching.

The first compaction attempt stopped on an incomplete summary in round 17. Its 8-topic answers scored 4/8 by manual review. The retry logged each generation before Pi validated it, discarded truncated summaries and retained the last valid context. It hit the generation cap in rounds 13–15. The ingestion context reached 45,338 tokens in round 15, beyond the configured 40,000-token policy. The runner stopped after compression failed again. This is a failure of this configuration. DeepSeek's actual context window is larger. A retry can also benefit from a warmed provider cache.

The scored run cost $0.38134 including $0.000849 for judgments. The first compaction attempt added $0.21145 in recorded usage plus one failed summary without counters. The combined recorded subtotal is $0.59279. A comparable capped call cost about $0.02. This gives a rough total of $0.61.

## Budget sensitivity

Run `node bench/memory_budget.mjs bench/pilot-summary.json 20` for the projection. Each of 10 panels runs twice. Each run ingests 128 cases once per method and asks the same eight questions at 8, 16, 32, 64 and 128 cases. That gives 2,400 planned answers. Panels need distinct target cases. Repeats and overlapping distractors are correlated.

| Assumption | One run | 20 runs |
| --- | ---: | ---: |
| Continue the measured second-block cost per round | $4.36 | $87.25 |
| Raise marginal costs by 25% per doubling after 16 | $7.25 | $145.03 |
| Same token volume as the first scenario, no workload cache discount | $8.43 | $168.56 |

Compaction has no 16-topic query measurement. Its estimate uses the last complete query set and the cost per ingestion round during the partial second block, including failed generations. These are conditional spending scenarios, not completion guarantees or price ceilings. Validate the compression policy with a separate 32-case run before scaling. Freeze a tested policy and apply it to all official panels.
