// Sensitivity estimates, not confidence intervals. Each panel is one nested
// 128-topic write stream and 8 fixed probes per checkpoint per arm.
import { readFileSync } from "node:fs";
import assert from "node:assert/strict";
const { stats, judge } = JSON.parse(readFileSync(process.argv[2]));
const sum = (items, fn) => items.reduce((n, x) => n + fn(x), 0);
assert.equal(stats.length, 6, "Expected an 8/16 pilot");
const runs = Number(process.argv[3] || 20);
assert(Number.isInteger(runs) && runs > 0);
const sizes = [8, 16, 32, 64, 128];
for (const scenario of ["observed", "growing", "cold"]) {
  const prices = {};
  for (const arm of ["gtd", "handoff", "compact"]) {
    const [a, b] = stats
      .filter((r) => r.arm === arm)
      .sort((x, y) => x.topics - y.topics);
    assert(a.topics === 8 && b.topics === 16);
    const cold = scenario === "cold";
    const ingest = (s) => (cold ? s.coldWrite : s.write + s.summary);
    const query = (s) => (cold ? s.coldProbe : s.probe);
    // If the compression arm failed during ingestion, extrapolate the late
    // write rate per round and the last successful probe price separately.
    const failed = b.status === "unavailable";
    const marginal =
      (ingest(b) - ingest(a)) * (failed ? a.blockRounds / b.blockRounds : 1);
    const laterQuery = query(failed ? a : b);
    if (failed && scenario === "observed")
      console.warn(
        "Conditional cost only: compaction did not reach the second checkpoint.",
      );
    // Growing scenario: after 16 topics, marginal work rises 25% on
    // each doubling. Cold isolates price risk at fixed observed token volume.
    const factor = (k) =>
      scenario === "growing" ? 1.25 ** Math.max(0, k - 1) : 1;
    let total = ingest(a) + marginal + query(a) + laterQuery;
    for (let k = 2; k < sizes.length; k++) {
      total +=
        factor(k) * ((marginal * (sizes[k] - sizes[k - 1])) / 8 + laterQuery);
    }
    prices[arm] = total;
  }
  const evaluation = (judge * 120) / sum(stats, (r) => r.n);
  const perRun = sum(Object.values(prices), (x) => x) + evaluation;
  console.log(scenario, {
    ...prices,
    evaluation,
    perRun,
    runs,
    total: perRun * runs,
  });
}
