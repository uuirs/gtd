// Offline only. No runtime, model credentials, dataset or workspaces required.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { mcnemarExact, wilson } from "./stats.mjs";

const available = (x) => Number.isFinite(x) && x >= 0;
const sum = (values) =>
  values.every(available) ? values.reduce((a, b) => a + b, 0) : null;

export function compare(main, ...ablations) {
  assert(
    ablations.length >= 1,
    "Expected at least one handoff ablation report",
  );
  assert(
    main.sample === "stratified-50" && main.probeHint && !main.handoffNoWrite,
  );
  const ablationSpecs = ablations.map((ablation) => {
    for (const key of ["sample", "probeHint", "versions"])
      assert.deepEqual(main[key], ablation[key], "Mismatched " + key);
    if (main.datasetSha256 && ablation.datasetSha256)
      assert.equal(
        main.datasetSha256,
        ablation.datasetSha256,
        "Mismatched datasetSha256",
      );
    const isWriteHint = Boolean(ablation.handoffWriteHint);
    // The original published no-write report predates the explicit ablation flag.
    assert(
      isWriteHint ||
        (ablation.handoffNoWrite !== false &&
          ablation.handoffDiagnostics?.totalWholeFileWrites === 0),
      "Expected a handoff ablation (write-hint or no-write)",
    );
    return {
      report: ablation,
      isWriteHint,
      name: isWriteHint ? "write-hint" : "no-write",
    };
  });
  const ablationNames = ablationSpecs.map((s) => s.name);
  assert.equal(
    new Set(ablationNames).size,
    ablationNames.length,
    "Duplicate ablation arm",
  );
  const names = ["gtd", ...ablationNames, "compact", "handoff"];
  const groups = Object.fromEntries(names.map((name) => [name, new Map()]));
  function collect(report, spec) {
    const ids = new Map();
    for (const r of [...report.results, ...report.excluded]) {
      assert(Number.isInteger(r.index) && r.id && r.type);
      const key = [r.id, r.type];
      if (ids.has(r.index))
        assert.deepEqual(ids.get(r.index), key, "Conflicting question");
      ids.set(r.index, key);
    }
    assert(
      ids.size === 50 &&
        new Set([...ids.values()].map(([id]) => id)).size === 50,
      "Expected 50 distinct questions including exclusions",
    );
    for (const r of report.results) {
      assert(
        spec
          ? r.arm === "handoff" &&
              (spec.isWriteHint || r.wholeFileWrites === 0)
          : ["gtd", "handoff", "compact"].includes(r.arm),
        "Unexpected arm",
      );
      const group = groups[spec ? spec.name : r.arm];
      assert(!group.has(r.index), "Duplicate result");
      assert(typeof r.ok === "boolean" && (r.cny === null || available(r.cny)));
      group.set(r.index, r);
    }
    return ids;
  }
  const questions = collect(main, null);
  for (const spec of ablationSpecs) {
    assert.deepEqual(
      questions,
      collect(spec.report, spec),
      "Different question sets",
    );
  }
  const indices = [...questions.keys()].sort((a, b) => a - b);
  const common = indices.filter((i) =>
    names.every((name) => groups[name].has(i)),
  );
  assert(common.length, "No common completions");
  const metrics = names.map((arm) => {
    const rows = common.map((i) => groups[arm].get(i));
    const correct = rows.filter((r) => r.ok).length;
    const cny = sum(rows.map((r) => r.cny));
    return {
      arm,
      correct,
      accuracy: correct / rows.length,
      ci95: wilson(correct, rows.length),
      cny,
      perCorrect: correct && cny != null ? cny / correct : null,
      calls: sum(rows.map((r) => r.calls)),
    };
  });
  const pairs = names.flatMap((a, j) => names.slice(j + 1).map((b) => [a, b]));
  const tests = pairs.map(([a, b]) => {
    const left = groups[a],
      right = groups[b];
    const only = (x, y) =>
      common.filter((i) => x.get(i).ok && !y.get(i).ok).length;
    const aOnly = only(left, right),
      bOnly = only(right, left);
    const priced = indices.filter(
      (i) => available(left.get(i)?.cny) && available(right.get(i)?.cny),
    );
    const cheaper = (x, y) =>
      priced.filter((i) => x.get(i).cny < y.get(i).cny).length;
    return {
      a,
      b,
      aOnly,
      bOnly,
      ...mcnemarExact(aOnly, bOnly, pairs.length),
      priced: priced.length,
      aCheaper: cheaper(left, right),
      bCheaper: cheaper(right, left),
    };
  });
  return {
    n: common.length,
    excluded: indices.filter((i) => !common.includes(i)),
    metrics,
    tests,
  };
}

function markdown({ n, excluded, metrics, tests }) {
  const pct = (x) => (100 * x).toFixed(1) + "%";
  const money = (x, d) => (x == null ? "—" : "¥" + x.toFixed(d));
  console.log(
    (metrics.length === 5 ? "Five-way" : "Four-way") +
      " intersection: " +
      n +
      "/50. Excluded indices: " +
      (excluded.join(", ") || "none") +
      ".\n",
  );
  console.log(
    "| Arm | Correct | Accuracy | 95% Wilson CI | CNY | Per correct | Calls |",
  );
  console.log("|---|---:|---:|---:|---:|---:|---:|");
  for (const m of metrics)
    console.log(
      [
        "",
        m.arm,
        m.correct + "/" + n,
        pct(m.accuracy),
        m.ci95.map(pct).join("–"),
        money(m.cny, 2),
        money(m.perCorrect, 3),
        m.calls,
        "",
      ]
        .join(" | ")
        .trim(),
    );
  console.log(
    "\nExact two-sided McNemar on the intersection. Cost wins use all priced pairs.\n",
  );
  console.log(
    "| A | B | A only | B only | p | Bonferroni ×" +
      tests.length +
      " | A cheaper | B cheaper |",
  );
  console.log("|---|---|---:|---:|---:|---:|---:|---:|");
  for (const t of tests)
    console.log(
      [
        "",
        t.a,
        t.b,
        t.aOnly,
        t.bOnly,
        t.p,
        t.pBonferroni,
        ...[t.aCheaper, t.bCheaper].map((x) =>
          t.priced ? x + "/" + t.priced : "—",
        ),
        "",
      ]
        .join(" | ")
        .trim(),
    );
}

if (import.meta.main) {
  const args = process.argv.slice(2);
  const paths = args.filter((a) => a !== "--json");
  assert(
    paths.length === 0 || paths.length === 2 || paths.length === 3,
    "Usage: node bench/compare.mjs [--json] [main.json ablation1.json [ablation2.json]]",
  );
  if (!paths.length)
    paths.push(
      ...[
        "longmem-s-50-summary.json",
        "longmem-s-50-handoff-write-hint-summary.json",
        "longmem-s-50-handoff-nowrite-summary.json",
      ].map((f) => new URL(f, import.meta.url)),
    );
  const result = compare(
    ...paths.map((p) => JSON.parse(readFileSync(p, "utf8"))),
  );
  if (args.includes("--json")) console.log(JSON.stringify(result, null, 2));
  else markdown(result);
}
