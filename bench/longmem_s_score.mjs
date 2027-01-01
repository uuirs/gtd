// Original LongMemEval_S scorer. Uses the upstream rubric templates with a
// blind DeepSeek Flash judge. Official GPT-4o scores are not interchangeable.
import assert from "node:assert/strict";
import {
  readFileSync,
  writeFileSync,
  appendFileSync,
  existsSync,
  statSync,
} from "node:fs";
import { resolve } from "node:path";
import { createHash } from "node:crypto";

const rawScoreArgs = process.argv.slice(2);
const allowPartial = rawScoreArgs.includes("--allow-partial");
const [directory, dataset, judgeSource, mode] = rawScoreArgs.filter(
  (a) => a !== "--allow-partial",
);
const hash = (s) => createHash("sha256").update(s).digest("hex");
const path = (...parts) => resolve(directory, ...parts.map(String));
const read = (...parts) => readFileSync(path(...parts), "utf8");
const lines = (...parts) =>
  existsSync(path(...parts))
    ? read(...parts)
        .trim()
        .split("\n")
        .filter(Boolean)
        .map((l) => JSON.parse(l))
    : [];

const sampleMeta = JSON.parse(read("sample.json"));
const { questions, sha256 } = sampleMeta;
const all = questions.flatMap(({ index }) =>
  lines(index, "usage.jsonl").map((r) => ({ ...r, index })),
);

const TARIFF = {
  "2027-01-01": {
    in: 1,
    cache: 0.02,
    out: 4,
    source:
      "DeepSeek API 2027-01-01 holiday pricing (https://api-docs.deepseek.com/quick_start/pricing)",
  },
};

function cost(r) {
  const day = new Date(Date.parse(r.at) + 8 * 3600000)
    .toISOString()
    .slice(0, 10);
  const t = TARIFF[day];
  assert(
    t,
    `Unknown tariff date ${day}; add verified pricing to TARIFF in longmem_s_score.mjs`,
  );
  assert.equal(r.cacheWrite, 0);
  return (r.input * t.in + r.cacheRead * t.cache + r.output * t.out) / 1e6;
}

const sum = (xs, fn) => xs.reduce((s, x) => s + fn(x), 0);
const reprobe = mode === "--judge-reprobe" || mode === "--judge-handoff";
const arms = reprobe
  ? [mode === "--judge-handoff" ? "handoff" : "gtd"]
  : sampleMeta.arms ?? ["gtd", "handoff", "compact"];

const usage = (rows) => ({
  calls: rows.length,
  input: sum(rows, (r) => r.input),
  cache: sum(rows, (r) => r.cacheRead),
  output: sum(rows, (r) => r.output),
  cny: sum(rows, cost),
  usd: sum(rows, (r) => r.usd ?? 0),
});

if (existsSync(path("early-stop.json")) || mode === "--progress") {
  console.log(usage(all));
  for (const { index } of questions) {
    const counts = lines(index, "gtd/counts.jsonl");
    if (counts.length) console.log(index, counts.length, counts.at(-1).count);
  }
  process.exit(0);
}

const data = readFileSync(dataset);
assert.equal(hash(data), sha256);
const ds = JSON.parse(data);
const source = readFileSync(judgeSource, "utf8");
assert.equal(
  hash(source),
  "ecce9c4c79dc89d99534ac17b383a5cbb5b9f0c69ee98adaf0684742e3d95251",
);
const prompts = Array.from(
  source.matchAll(/^\s*template = (".*")\s*$/gm),
  (m) => JSON.parse(m[1]),
);
assert.equal(prompts.length, 5);
const schema = {
  "single-session-user": 0,
  "single-session-assistant": 0,
  "multi-session": 0,
  "temporal-reasoning": 1,
  "knowledge-update": 2,
  "single-session-preference": 3,
};

const hasAnswer = (index, arm) => {
  const f = path(index, arm, "answers.jsonl");
  return existsSync(f) && readFileSync(f, "utf8").trim().length > 0;
};
const paired = questions.filter(({ index }) =>
  arms.every((arm) => hasAnswer(index, arm)),
);
const excluded = questions
  .filter(({ index }) => !arms.every((arm) => hasAnswer(index, arm)))
  .map((q) => ({
    ...q,
    completedArms: arms.filter((a) => hasAnswer(q.index, a)),
    missingArms: arms.filter((a) => !hasAnswer(q.index, a)),
  }));
if (!allowPartial)
  assert.equal(
    excluded.length,
    0,
    "Incomplete runs present; pass --allow-partial to score completed cases",
  );

const tasks = [];
for (const arm of arms) {
  const hypotheses = [];
  for (const { id, index, type, sessions } of questions) {
    if (allowPartial && !hasAnswer(index, arm)) continue;
    const ref = ds[index];
    assert.equal(ref.question_id, id);
    const rows = all.filter((r) => r.index === index && r.arm === arm);
    assert.equal(
      new Set(rows.filter((r) => r.phase === "write").map((r) => r.round)).size,
      reprobe ? 0 : sessions,
    );
    const a = lines(index, arm, "answers.jsonl");
    assert.equal(a.length, 1);
    assert.equal(a[0].id, id);
    const pred = a[0].pred;
    const hypothesis =
      pred == null
        ? "Insufficient information."
        : typeof pred === "string"
          ? pred
          : JSON.stringify(pred);
    hypotheses.push({ question_id: id, hypothesis });
    const parts = [ref.question, ref.answer, hypothesis];
    const prompt = prompts[id.endsWith("_abs") ? 4 : schema[type]].replace(
      /\{\}/g,
      () => String(parts.shift()),
    );
    assert.equal(parts.length, 0);
    tasks.push({
      key: hash(prompt),
      prompt,
      arm,
      id,
      index,
      type,
      hypothesis,
      paired: arms.every((a) => hasAnswer(index, a)),
    });
  }
  writeFileSync(
    path(arm + ".jsonl"),
    hypotheses.map((x) => JSON.stringify(x)).join("\n") + "\n",
  );
}

const votes = new Map(lines("votes.jsonl").map((r) => [r.key, r]));
const todo = [...new Map(tasks.map((t) => [t.key, t])).values()]
  .filter((t) => !votes.has(t.key))
  .sort((a, b) => a.key.localeCompare(b.key));
if (todo.length) {
  assert(reprobe || mode === "--judge", "Pass --judge for paid scoring");
  const pi = await import(
    process.env.PI_MODULE ||
      "/opt/homebrew/lib/node_modules/@earendil-works/pi-coding-agent/dist/index.js"
  );
  const runtime = await pi.ModelRuntime.create();
  const model = runtime.getModel("deepseek", "deepseek-flash");
  for (const { key, prompt } of todo) {
    const reply = await runtime.completeSimple(
      model,
      { messages: [{ role: "user", content: prompt, timestamp: Date.now() }] },
      { temperature: 0, maxTokens: 10, signal: AbortSignal.timeout(60000) },
    );
    const text = reply.content
      .filter((c) => c.type === "text")
      .map((c) => c.text)
      .join("")
      .trim();
    assert(/^(yes|no)\b/i.test(text), "Invalid judge output");
    const { input, cacheRead, cacheWrite, output } = reply.usage;
    const row = {
      at: new Date().toISOString(),
      key,
      ok: /yes/i.test(text),
      input,
      cacheRead,
      cacheWrite,
      output,
    };
    appendFileSync(path("votes.jsonl"), JSON.stringify(row) + "\n");
    votes.set(key, row);
  }
}

function binom(n, k) {
  let res = 1n;
  for (let i = 1n; i <= BigInt(k); i++) {
    res = (res * BigInt(n - Number(i) + 1)) / i;
  }
  return res;
}
function mcnemarExact(aOnly, bOnly, numComparisons = 3) {
  const n = aOnly + bOnly;
  if (n === 0) return { p: 1, pBonferroni: 1 };
  const k = Math.min(aOnly, bOnly);
  let tail = 0n;
  for (let i = 0; i <= k; i++) tail += binom(n, i);
  const p = Math.min(1, Number(tail * 2n) / 2 ** n);
  return {
    p: Number(p.toPrecision(6)),
    pBonferroni: Number(Math.min(1, p * numComparisons).toPrecision(6)),
  };
}
function pairwiseMcNemar(indexList, okFor) {
  if (arms.length < 2) return undefined;
  const pairs = [];
  for (let i = 0; i < arms.length; i++)
    for (let j = i + 1; j < arms.length; j++) pairs.push([arms[i], arms[j]]);
  return pairs.map(([a, b]) => {
    let both = 0,
      aOnly = 0,
      bOnly = 0,
      neither = 0;
    for (const idx of indexList) {
      const oa = okFor(idx, a);
      const ob = okFor(idx, b);
      if (oa && ob) both++;
      else if (oa) aOnly++;
      else if (ob) bOnly++;
      else neither++;
    }
    return {
      pair: `${a} vs ${b}`,
      both,
      aOnly,
      bOnly,
      neither,
      ...mcnemarExact(aOnly, bOnly, pairs.length),
    };
  });
}

const results = tasks.map((t) => {
  const rows = all.filter((r) => r.index === t.index && r.arm === t.arm);
  const ok = votes.get(t.key).ok;
  if (process.env.REVIEW) console.log(t.index, t.arm, ok, t.hypothesis);
  const handoffPath = path(t.index, "HANDOFF.md");
  const handoffBytes =
    t.arm === "handoff" && existsSync(handoffPath)
      ? statSync(handoffPath).size
      : undefined;
  const wholeFileWrites =
    t.arm === "handoff"
      ? rows.reduce(
          (s, r) => s + (r.tools?.filter((x) => x === "write").length ?? 0),
          0,
        )
      : undefined;
  return {
    arm: t.arm,
    index: t.index,
    id: t.id,
    type: t.type,
    paired: t.paired,
    ok,
    hypothesis: t.hypothesis,
    probeTools: rows
      .filter((r) => r.phase === "probe")
      .flatMap((r) => r.tools ?? []),
    ...(t.arm === "gtd"
      ? { tasks: lines(t.index, "gtd", "counts.jsonl").at(-1)?.count ?? null }
      : {}),
    ...(t.arm === "handoff" ? { handoffBytes, wholeFileWrites } : {}),
    ...usage(rows),
  };
});

function summarize(filterFn) {
  const sub = results.filter(filterFn);
  return arms.map((arm) => {
    const armRes = sub.filter((r) => r.arm === arm);
    const idSet = new Set(armRes.map((r) => r.index));
    const rows = all.filter((r) => r.arm === arm && idSet.has(r.index));
    const correct = armRes.filter((r) => r.ok).length;
    const probed = armRes.filter((r) => r.probeTools.length > 0).length;
    const byPhase = Object.fromEntries(
      ["write", "summary", "probe"].map((p) => [
        p,
        sum(
          rows.filter((r) => r.phase === p),
          cost,
        ),
      ]),
    );
    const cny = sum(rows, cost);
    return {
      arm,
      n: armRes.length,
      correct,
      acc: armRes.length
        ? Number(((correct / armRes.length) * 100).toFixed(1))
        : 0,
      probeToolRate: arm === "compact" ? null : `${probed}/${armRes.length}`,
      ...usage(rows),
      ...byPhase,
      tools: sum(rows, (r) => r.tools?.length ?? 0),
      cnyPerQ: armRes.length ? Number((cny / armRes.length).toFixed(4)) : null,
      cnyPerCorrect: correct ? Number((cny / correct).toFixed(4)) : null,
    };
  });
}

const pairedMetrics = summarize((r) => (allowPartial ? r.paired : true));
const allCompletedMetrics = summarize(() => true);
const scoreSet = allowPartial ? paired : questions;
const types = [...new Set(scoreSet.map((q) => q.type))].sort();
const byTypePaired = types.map((type) => {
  const n = scoreSet.filter((q) => q.type === type).length;
  const row = { type, n };
  for (const arm of arms) {
    const ok = results.filter(
      (t) =>
        (!allowPartial || t.paired) && t.arm === arm && t.type === type && t.ok,
    ).length;
    row[arm] = `${ok}/${n} (${Math.round((ok * 100) / n)}%)`;
  }
  return row;
});

const resultMap = new Map(results.map((r) => [`${r.index}:${r.arm}`, r]));
const mcnemarPaired = pairwiseMcNemar(
  scoreSet.map((q) => q.index),
  (idx, arm) => Boolean(resultMap.get(`${idx}:${arm}`)?.ok),
);

let failuresAsWrong;
if (allowPartial && !reprobe) {
  const allIdx = questions.map((q) => q.index);
  failuresAsWrong = {
    n: allIdx.length,
    arms: arms.map((arm) => {
      const correct = allIdx.filter((idx) =>
        Boolean(resultMap.get(`${idx}:${arm}`)?.ok),
      ).length;
      return {
        arm,
        correct,
        n: allIdx.length,
        acc: Number(((correct / allIdx.length) * 100).toFixed(1)),
      };
    }),
    mcnemar: pairwiseMcNemar(allIdx, (idx, arm) =>
      Boolean(resultMap.get(`${idx}:${arm}`)?.ok),
    ),
  };
}

let handoffDiagnostics;
const handoffRes = results.filter(
  (r) => r.arm === "handoff" && typeof r.handoffBytes === "number",
);
if (handoffRes.length) {
  const bytesSorted = handoffRes
    .map((r) => r.handoffBytes)
    .sort((a, b) => a - b);
  const mid = Math.floor(bytesSorted.length / 2);
  const medianBytes =
    bytesSorted.length % 2
      ? bytesSorted[mid]
      : Math.round((bytesSorted[mid - 1] + bytesSorted[mid]) / 2);
  const gt50 = handoffRes.filter((r) => r.handoffBytes > 50000);
  const le50 = handoffRes.filter((r) => r.handoffBytes <= 50000);
  handoffDiagnostics = {
    n: handoffRes.length,
    minBytes: bytesSorted[0],
    medianBytes,
    maxBytes: bytesSorted.at(-1),
    countGt50KB: gt50.length,
    countLe50KB: le50.length,
    totalWholeFileWrites: sum(handoffRes, (r) => r.wholeFileWrites ?? 0),
    accuracyGt50KB: `${gt50.filter((r) => r.ok).length}/${gt50.length}`,
    accuracyLe50KB: `${le50.filter((r) => r.ok).length}/${le50.length}`,
  };
}

let versions;
for (const { index } of questions) {
  const cf = path(index, "config.json");
  if (existsSync(cf)) {
    const c = JSON.parse(readFileSync(cf, "utf8"));
    versions = { pi: c.pi, gtd: c.gtd, model: c.model };
    break;
  }
}

const judge = usage([...votes.values()]);
const totalSpentAll = sum(all, cost) + judge.cny;
const totalUsdAll = sum(all, (r) => r.usd ?? 0);
const pairedCost = sum(pairedMetrics, (m) => m.cny);
const projected500FromPaired = scoreSet.length
  ? ((pairedCost + judge.cny) * 500) / scoreSet.length
  : null;

const report = {
  ...(sampleMeta.sample ? { sample: sampleMeta.sample } : {}),
  ...(sampleMeta.probeHint ? { probeHint: true } : {}),
  ...(versions ? { versions } : {}),
  tariff: TARIFF,
  ...(reprobe ? { scope: arms[0] + " read-only probe and judge only" } : {}),
  pairedCount: scoreSet.length,
  ...(allowPartial ? { excluded } : {}),
  pairedMetrics,
  ...(allowPartial ? { allCompletedMetrics } : {}),
  byTypePaired,
  ...(mcnemarPaired ? { mcnemarPaired } : {}),
  ...(failuresAsWrong ? { failuresAsWrong } : {}),
  ...(handoffDiagnostics ? { handoffDiagnostics } : {}),
  judge,
  totalSpentAll,
  totalUsdAll,
  projected500FromPaired,
  results,
};

console.table(
  pairedMetrics.map(
    ({
      arm,
      n,
      correct,
      acc,
      probeToolRate,
      cny,
      write,
      summary,
      probe,
      cnyPerQ,
      cnyPerCorrect,
    }) => ({
      arm,
      n,
      correct,
      acc: acc + "%",
      probeToolRate,
      cny: +cny.toFixed(3),
      write: +write.toFixed(3),
      summary: +summary.toFixed(3),
      probe: +probe.toFixed(3),
      cnyPerQ,
      cnyPerCorrect,
    }),
  ),
);
console.table(byTypePaired);
if (mcnemarPaired) console.table(mcnemarPaired);
if (failuresAsWrong) {
  console.log("Failures-as-wrong sensitivity (n=" + failuresAsWrong.n + "):");
  console.table(failuresAsWrong.arms);
  console.table(failuresAsWrong.mcnemar);
}
if (handoffDiagnostics) console.log("HANDOFF diagnostics:", handoffDiagnostics);
console.log({ judge, totalSpentAll, totalUsdAll, projected500FromPaired });
writeFileSync(path("report.json"), JSON.stringify(report, null, 2) + "\n");
