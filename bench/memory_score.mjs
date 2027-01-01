// Blind the evaluator to the storage method, checkpoint and order. Cache identical votes.
import {
  readFileSync,
  existsSync,
  appendFileSync,
  writeFileSync,
} from "node:fs";
import { resolve, join } from "node:path";
import { createHash } from "node:crypto";
import assert from "node:assert/strict";

const [directory, dataset, mode] = process.argv.slice(2);
const root = resolve(directory);
const read = (f) =>
  readFileSync(join(root, f), "utf8")
    .trim()
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line));
const cfg = JSON.parse(readFileSync(join(root, "config.json")));
const raw = readFileSync(dataset);
const hash = (s) => createHash("sha256").update(s).digest("hex");
assert.equal(
  hash(raw),
  "821a2034d219ab45846873dd14c14f12cfe7776e73527a483f9dac095d38620c",
);
const gold = new Map(JSON.parse(raw).map((c) => [c.question_id, c]));
const arms = ["gtd", "handoff", "compact"];
const sizes = [8, 16, 32, 64, 128].filter((n) => n <= cfg.ids.length);
const ledger = read("usage.jsonl");
const lastCompact = ledger.filter((row) => row.arm === "compact").at(-1);
// A stopped ingestion run has no probe answers. Only admit this specific,
// logged failure condition. Missing files or unrelated errors must fail loudly.
const overflow =
  lastCompact?.phase === "summary" &&
  lastCompact.stop === "length" &&
  ledger.some(
    (row) =>
      row.arm === "compact" &&
      row.round === lastCompact.round &&
      row.phase === "write" &&
      row.totalTokens >= cfg.windowSize,
  );
const unavailable = (arm, n) =>
  arm === "compact" && overflow && n >= lastCompact.topics;
const answers = arms.flatMap((arm) =>
  read(arm + "/answers.jsonl").map((row) => {
    assert.equal(row.arm, arm);
    const { question, answer } = gold.get(row.id);
    const prompt = JSON.stringify({
      question,
      reference: answer,
      prediction: row.pred,
    });
    return {
      ...row,
      prompt,
      key: hash("judge-v1:" + cfg.model + ":" + prompt),
    };
  }),
);
assert.equal(
  answers.length,
  arms.reduce(
    (count, a) => count + sizes.filter((t) => !unavailable(a, t)).length * 8,
    0,
  ),
);
for (const arm of arms)
  for (const topics of sizes) {
    const ids = answers
      .filter((a) => a.arm === arm && a.topics === topics)
      .map((a) => a.id);
    assert.deepEqual(
      ids.sort(),
      unavailable(arm, topics) ? [] : cfg.ids.slice(0, 8).sort(),
    );
  }
const votesFile = join(root, "votes.jsonl");
const votes = new Map(
  (existsSync(votesFile) ? read("votes.jsonl") : []).map((v) => [v.key, v]),
);
const todo = [...new Map(answers.map((a) => [a.key, a])).values()]
  .filter((a) => !votes.has(a.key))
  .sort((a, b) => a.key.localeCompare(b.key));
if (todo.length) {
  assert(
    mode === "--judge",
    "Missing judgments. Pass --judge to enable paid evaluation.",
  );
  const pi = await import(
    process.env.PI_MODULE ||
      "/opt/homebrew/lib/node_modules/@earendil-works/pi-coding-agent/dist/index.js"
  );
  const runtime = await pi.ModelRuntime.create();
  const model = runtime.getModel("deepseek", cfg.model);
  const systemPrompt =
    "Judge factual equivalence. Given JSON data, does the prediction give the same core answer as the reference? Accept equivalent phrasing, formats and implicit units. Reject contradictions, missing key facts, and null. Reply only YES or NO.";
  async function worker() {
    while (todo.length) {
      const { key, prompt, pred } = todo.pop();
      const vote = { key, ok: false, usd: 0 };
      if (pred !== null && String(pred).trim()) {
        const a = await runtime.completeSimple(
          model,
          {
            systemPrompt,
            messages: [
              { role: "user", content: prompt, timestamp: Date.now() },
            ],
          },
          { maxTokens: 32, signal: AbortSignal.timeout(60000) },
        );
        const txt = a.content
          .filter((c) => c.type === "text")
          .map((c) => c.text)
          .join("")
          .trim();
        assert(/^(YES|NO)[.!]?$/i.test(txt), "Judge returned no valid vote");
        vote.ok = /^yes/i.test(txt);
        vote.at = new Date().toISOString();
        const {input,output,cacheRead,cacheWrite}=a.usage;
        Object.assign(vote,{input,output,cacheRead,cacheWrite});
        vote.usd = a.usage.cost.total;
        assert(vote.usd > 0);
      }
      votes.set(key, vote);
      appendFileSync(votesFile, JSON.stringify(vote) + "\n");
    }
  }
  await Promise.all(Array.from({ length: 4 }, worker));
}
const sum = (rows, fn) => rows.reduce((s, x) => s + fn(x), 0);
const usd = (r) => r.usd;
const stats = [];
for (const topics of sizes)
  for (const arm of arms) {
    const matches = answers.filter((a) => a.arm === arm && a.topics === topics);
    const correct = matches.filter((a) => votes.get(a.key).ok).length;
    const rows = ledger.filter((r) => r.arm === arm && r.topics <= topics);
    const writes = rows.filter((r) => r.phase === "write");
    const summaries = rows.filter((r) => r.phase === "summary");
    const probes = rows.filter(
      (r) => r.phase === "probe" && r.topics === topics,
    );
    assert.equal(new Set(probes.map((r) => r.id)).size, matches.length);
    const write = sum(writes, usd),
      summary = sum(summaries, usd),
      probe = sum(probes, usd);
    const input = (r) => r.input + r.cacheRead + r.cacheWrite;
    const cold = (r) =>
      (input(r) * cfg.pricing.input + r.output * cfg.pricing.output) / 1e6;
    stats.push({
      topics,
      arm,
      correct: unavailable(arm, topics) ? null : correct,
      status: unavailable(arm, topics) ? "unavailable" : "complete",
      capped: summaries.filter((r) => r.stop === "length").length,
      n: matches.length,
      write,
      blockRounds: new Set(
        writes.filter((r) => r.topics === topics).map((r) => r.round),
      ).size,
      summary,
      compactions: summaries.filter((s) => s.stop !== "length").length,
      probe,
      inputPerQuery: matches.length
        ? sum(probes, input) / matches.length
        : null,
      probeTools: sum(probes, (r) => r.tools.length),
      total: write + summary + probe,
      perCorrect: correct ? (write + summary + probe) / correct : null,
      coldWrite: sum([...writes, ...summaries], cold),
      coldProbe: sum(probes, cold),
      maxContext: Math.max(...rows.map((r) => r.totalTokens)),
    });
  }
const judge = sum([...votes.values()], usd);
const result = {
  config: cfg,
  stats,
  judge,
  pilotCost: sum(ledger, usd) + judge,
  observations: answers.map(({ arm, topics, id, key, pred }) => ({
    arm,
    topics,
    id,
    correct: votes.get(key).ok,
    abstained: pred === null,
  })),
  usage: ledger.map(
    ({
      arm,
      topics,
      round,
      phase,
      id,
      input,
      cacheRead,
      cacheWrite,
      output,
      usd,
      tools,
      stop,
    }) => ({
      arm,
      topics,
      round,
      phase,
      id,
      input,
      cacheRead,
      cacheWrite,
      output,
      usd,
      toolCount: tools?.length,
      stop,
    }),
  ),
};
writeFileSync(
  join(root, "report.json"),
  JSON.stringify(result, null, 2) + "\n",
);
console.table(stats);
console.log({ judge, pilotCost: result.pilotCost });
if (process.env.REVIEW)
  for (const a of answers)
    console.log(a.topics, a.id, a.arm, a.pred, votes.get(a.key).ok);
