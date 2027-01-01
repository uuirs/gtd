#!/usr/bin/env node
/**
 * Rigorous scorer for `scripts/gtd_vs_handoff_bench.mjs`:
 *   - Exact match
 *   - Unit-insensitive numeric + token coverage
 *   - Optional blind LongMemEval LLM judge (`--judge`, caches verdicts in `judge_cache.json`)
 *   - Batch-clustered paired bootstrap 95% CI (10,000 resamples)
 *   - Cost per correct answer ($/correct)
 */

import { readFileSync, writeFileSync, readdirSync, existsSync } from "node:fs";
import { resolve } from "node:path";
import assert from "node:assert/strict";

const dir = resolve(process.argv[2] || "bench/results/gtd-vs-handoff-v1");
const useJudge = process.argv.includes("--judge");
const review = process.argv.includes("--review");

const batchDirs = readdirSync(dir)
  .filter((d) => /^batch\d+_r\d+$/.test(d) && existsSync(resolve(dir, d, "run.json")))
  .sort();
assert(batchDirs.length > 0, `No batch*_r*/run.json found in ${dir}`);

function norm(ans) {
  return String(ans ?? "")
    .toLowerCase()
    .replace(/\b(a|an|the|my)\b|[^a-z0-9.]+/g, " ")
    .trim()
    .replace(/ +/g, " ");
}

const NUM_WORDS = {
  zero: "0", one: "1", two: "2", three: "3", four: "4",
  five: "5", six: "6", seven: "7", eight: "8", nine: "9",
  ten: "10", eleven: "11", twelve: "12", thirteen: "13",
  fourteen: "14", fifteen: "15", sixteen: "16", seventeen: "17",
  eighteen: "18", nineteen: "19", twenty: "20",
};

function tokens(ans) {
  return norm(ans)
    .replace(/\bvalentine s day\b/g, "february 14")
    .split(" ")
    .filter(Boolean)
    .map((t) => NUM_WORDS[t] ?? t);
}

function stripParentheticalAlt(gold) {
  const m = String(gold).match(/^(.+?)\s*\((?:or\s+)?([^)]+)\)\s*$/i);
  if (!m) return [String(gold)];
  return [m[1].trim(), m[2].trim()];
}

function matchHeuristic(gold, pred, metric) {
  if (pred === null || pred === undefined || String(pred).trim() === "") return false;
  const alts = stripParentheticalAlt(gold);
  if (metric === "exact") {
    const p = norm(pred);
    return alts.some((g) => norm(g) === p);
  }
  const pt = tokens(pred);
  const got = new Set(pt);
  // Unit-insensitive numeric match: if pred is a pure number and equals the sole number in gold
  if (pt.length === 1 && /^\d+(?:\.\d+)?$/.test(pt[0])) {
    for (const g of alts) {
      const gNums = tokens(g).filter((t) => /^\d+(?:\.\d+)?$/.test(t));
      if (gNums.length === 1 && gNums[0] === pt[0]) return true;
    }
  }
  return alts.some((g) => {
    const gt = tokens(g);
    return gt.length > 0 && gt.every((t) => got.has(t));
  });
}

function pairedBootstrapCI(diffs, iters = 10000) {
  const n = diffs.length;
  if (n === 0) return [0, 0];
  let seed = 42;
  const rand = () => {
    seed = (seed * 1664525 + 1013904223) >>> 0;
    return seed / 4294967296;
  };
  const means = new Float64Array(iters);
  for (let it = 0; it < iters; it++) {
    let sum = 0;
    for (let i = 0; i < n; i++) sum += diffs[Math.floor(rand() * n)];
    means[it] = sum / n;
  }
  means.sort();
  return [means[Math.floor(iters * 0.025)], means[Math.floor(iters * 0.975)]];
}

function sumUsage(usages) {
  const acc = { turns: 0, toolCalls: 0, input: 0, output: 0, cacheRead: 0, totalTokens: 0, costTotal: 0 };
  for (const u of usages) {
    if (!u) continue;
    acc.turns += u.turns ?? 0;
    acc.toolCalls += u.toolCalls ?? 0;
    acc.input += u.input ?? 0;
    acc.output += u.output ?? 0;
    acc.cacheRead += u.cacheRead ?? 0;
    acc.totalTokens += u.totalTokens ?? 0;
    acc.costTotal += u.cost?.total ?? u.costTotal ?? 0;
  }
  return acc;
}

const rows = [];
const aggUsage = {};
let totalGtdTasks = 0;
let totalHandoffChars = 0;

for (const bd of batchDirs) {
  const run = JSON.parse(readFileSync(resolve(dir, bd, "run.json"), "utf8"));
  for (const [k, u] of Object.entries(run.usage)) aggUsage[k] = sumUsage([aggUsage[k], u]);
  totalGtdTasks += run.artifacts?.gtdTaskCount ?? 0;
  totalHandoffChars += run.artifacts?.handoffChars ?? 0;
  for (let i = 0; i < run.cases.length; i++) {
    const c = run.cases[i];
    rows.push({
      batchDir: bd,
      id: c.id,
      type: c.question_type,
      question: c.question,
      gold: c.answer,
      gtd: run.answers.gtd[i],
      handoff: run.answers.handoff[i],
    });
  }
}

// Optional blind LLM judge (cached on disk)
const judgeMap = new Map();
if (useJudge) {
  const cachePath = resolve(dir, "judge_cache.json");
  const cache = existsSync(cachePath) ? JSON.parse(readFileSync(cachePath, "utf8")) : {};
  const {
    ModelRuntime, createAgentSession, DefaultResourceLoader, SessionManager, SettingsManager,
  } = await import(
    process.env.PI_MODULE || "/opt/homebrew/lib/node_modules/@earendil-works/pi-coding-agent/dist/index.js"
  );
  const runtime = await ModelRuntime.create();
  const model = runtime.getModel("deepseek", "deepseek-flash");
  const loader = new DefaultResourceLoader({
    cwd: dir, agentDir: dir, noExtensions: true, noContextFiles: true,
    noSkills: true, noThemes: true, noPromptTemplates: true,
    systemPromptOverride: () =>
      "You are a strict factual equivalence judge. Output ONLY YES or NO.",
  });
  await loader.reload();

  async function judgeOne(q, gold, pred) {
    if (pred === null || pred === undefined || String(pred).trim() === "") return false;
    const key = `${q}\n||\n${gold}\n||\n${pred}`;
    if (key in cache) return cache[key];
    const { session: s } = await createAgentSession({
      cwd: dir, sessionManager: SessionManager.inMemory(),
      modelRuntime: runtime, model, resourceLoader: loader,
      noTools: "all", thinkingLevel: "off",
      settingsManager: SettingsManager.inMemory({ compaction: { enabled: false } }),
    });
    let txt = "";
    const off = s.subscribe((e) => {
      if (e.type === "message_end" && e.message.role === "assistant") {
        txt = e.message.content.filter((c) => c.type === "text").map((c) => c.text).join("");
      }
    });
    const prompt =
      `Question: ${q}\nGround truth answer: ${gold}\nPredicted answer: ${pred}\n\n` +
      `Does the predicted answer contain the exact same core factual answer as the ground truth (ignoring minor phrasing or omitted obvious units)? Reply ONLY YES or NO.`;
    await s.prompt(prompt);
    await s.waitForIdle();
    off();
    s.dispose();
    const ok = /^\s*yes\b/i.test(txt);
    cache[key] = ok;
    return ok;
  }

  for (const r of rows) {
    const [gOk, hOk] = await Promise.all([
      judgeOne(r.question, r.gold, r.gtd),
      judgeOne(r.question, r.gold, r.handoff),
    ]);
    judgeMap.set(`${r.batchDir}:${r.id}:gtd`, gOk);
    judgeMap.set(`${r.batchDir}:${r.id}:handoff`, hOk);
  }
  writeFileSync(cachePath, JSON.stringify(cache, null, 2));
}

console.log(`Loaded ${batchDirs.length} batch run(s), ${rows.length} paired evaluations from ${dir}`);
console.log(
  `Avg artifacts: gtdTasks=${(totalGtdTasks / batchDirs.length).toFixed(1)}/batch, handoffChars=${Math.round(totalHandoffChars / batchDirs.length)}/batch\n`,
);

const metrics = useJudge ? ["exact", "coverage_num", "llm_judge"] : ["exact", "coverage_num"];
const primaryScores = { gtd: 0, handoff: 0 };

for (const metric of metrics) {
  const evalRow = (r, arm) =>
    metric === "llm_judge"
      ? judgeMap.get(`${r.batchDir}:${r.id}:${arm}`)
      : matchHeuristic(r.gold, r[arm], metric);

  console.log(`=== ${metric.toUpperCase()} ===`);
  const types = ["ALL", ...new Set(rows.map((r) => r.type))];
  console.table(
    types.map((t) => {
      const sub = t === "ALL" ? rows : rows.filter((r) => r.type === t);
      const gh = sub.filter((r) => evalRow(r, "gtd")).length;
      const hh = sub.filter((r) => evalRow(r, "handoff")).length;
      return {
        subset: t,
        N: sub.length,
        gtd: `${gh}/${sub.length} (${((100 * gh) / sub.length).toFixed(1)}%)`,
        handoff: `${hh}/${sub.length} (${((100 * hh) / sub.length).toFixed(1)}%)`,
        delta: `${(((gh - hh) / sub.length) * 100).toFixed(1)}%`,
      };
    }),
  );

  let gOnly = 0, hOnly = 0;
  const diffs = rows.map((r) => {
    const g = Number(evalRow(r, "gtd"));
    const h = Number(evalRow(r, "handoff"));
    if (g > h) gOnly++;
    if (h > g) hOnly++;
    return g - h;
  });
  // All probes in a workspace share notes. Keep repeated runs of the
  // same batch together and give each independent batch equal weight.
  const batches = new Map();
  rows.forEach((row, i) => {
    const key = row.batchDir.replace(/_r\d+$/, "");
    if (!batches.has(key)) batches.set(key, []);
    batches.get(key).push(diffs[i]);
  });
  const means = [...batches.values()].map(xs => xs.reduce((a,b) => a+b,0) / xs.length);
  console.log(`Paired: gtdOnly=${gOnly}, handoffOnly=${hOnly}, batches=${means.length}`);
  if (means.length >= 2) {
    const [lo, hi] = pairedBootstrapCI(means);
    console.log(`Batch-weighted mean delta=${(100 * means.reduce((a,b) => a+b,0) / means.length).toFixed(1)} pp, cluster bootstrap 95% CI=[${(lo*100).toFixed(1)}, ${(hi*100).toFixed(1)}] pp`);
  }
  if (metric === (useJudge ? "llm_judge" : "coverage_num")) {
    primaryScores.gtd = rows.filter((r) => evalRow(r, "gtd")).length;
    primaryScores.handoff = rows.filter((r) => evalRow(r, "handoff")).length;
  }
}

const gtdU = sumUsage([aggUsage.write_gtd, aggUsage.probe_gtd]);
const handoffU = sumUsage([aggUsage.write_handoff, aggUsage.probe_handoff]);
console.log("=== TOKEN, COST & $/CORRECT ===");
console.table([
  {
    arm: "gtd (sandboxed tool)",
    turns: gtdU.turns,
    toolCalls: gtdU.toolCalls,
    uncachedInput: gtdU.input,
    cacheRead: gtdU.cacheRead,
    output: gtdU.output,
    costUSD: Number(gtdU.costTotal.toFixed(5)),
    correct: primaryScores.gtd,
    usdPerCorrect: primaryScores.gtd ? Number((gtdU.costTotal / primaryScores.gtd).toFixed(5)) : null,
  },
  {
    arm: "handoff (read/edit/write/grep)",
    turns: handoffU.turns,
    toolCalls: handoffU.toolCalls,
    uncachedInput: handoffU.input,
    cacheRead: handoffU.cacheRead,
    output: handoffU.output,
    costUSD: Number(handoffU.costTotal.toFixed(5)),
    correct: primaryScores.handoff,
    usdPerCorrect: primaryScores.handoff ? Number((handoffU.costTotal / primaryScores.handoff).toFixed(5)) : null,
  },
]);

if (review) {
  console.log("\n=== DISAGREEMENTS / MISSES ===");
  for (const r of rows) {
    const g = useJudge ? judgeMap.get(`${r.batchDir}:${r.id}:gtd`) : matchHeuristic(r.gold, r.gtd, "coverage_num");
    const h = useJudge ? judgeMap.get(`${r.batchDir}:${r.id}:handoff`) : matchHeuristic(r.gold, r.handoff, "coverage_num");
    if (!g || !h) {
      console.log(`${r.batchDir} id=${r.id} [${r.type}] gold=${JSON.stringify(r.gold)} | gtd(${g ? "OK" : "X"})=${JSON.stringify(r.gtd)} | handoff(${h ? "OK" : "X"})=${JSON.stringify(r.handoff)}`);
    }
  }
}
