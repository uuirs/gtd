// Official cleaned S episodes.
// - pilot-10: uniform sample via Python random.Random(42).sample(range(500), 10).
// - stratified-50: stratified by question_type (largest remainder quotas:
//   knowledge-update=8, multi-session=13, single-session-assistant=6,
//   single-session-preference=3, single-session-user=7, temporal-reasoning=13)
//   from the 490 cases excluding pilot-10, via Python random.Random(42).
import { loadRates, requireRate, snapshotRates } from "./tariff.mjs";
import { spawn } from "node:child_process";
import { readFileSync, writeFileSync, appendFileSync, mkdirSync, existsSync } from "node:fs";
import { resolve, join } from "node:path";
import { fileURLToPath } from "node:url";
import { createHash } from "node:crypto";
import assert from "node:assert/strict";

const rawArgs = process.argv.slice(2);
const positional = [];
let sampleName = "pilot-10";
let probeHint = false;
let noEarlyStop = false;
let handoffNoWrite = false;
let handoffWriteHint = false;
let skipFailed = false;
let dry = false;
let resume = false;
let selectedArms = ["compact", "handoff", "gtd"];
let concurrency = Number(process.env.CONCURRENCY || 4);
for (let i = 0; i < rawArgs.length; i++) {
  const a = rawArgs[i];
  if (a === "--dry") dry = true;
  else if (a === "--resume") resume = true;
  else if (a === "--probe-hint") probeHint = true;
  else if (a === "--no-early-stop") noEarlyStop = true;
  else if (a === "--handoff-no-write") handoffNoWrite = true;
  else if (a === "--handoff-write-hint") handoffWriteHint = true;
  else if (a === "--skip-failed") skipFailed = true;
  else if (a === "--arms")
    selectedArms = rawArgs[++i].split(",").filter(Boolean);
  else if (a === "--sample") sampleName = rawArgs[++i];
  else if (a === "--concurrency") concurrency = Number(rawArgs[++i]);
  else if (a.startsWith("-")) throw Error("Unknown flag: " + a);
  else positional.push(a);
}
assert(
  selectedArms.length &&
    selectedArms.every((a) => ["compact", "handoff", "gtd"].includes(a)),
  "Invalid --arms: " + selectedArms.join(","),
);
assert(!(dry && resume), "Cannot combine --dry and --resume");
const [dataset, output] = positional;
assert(dataset && output, "Usage: node bench/longmem_s.mjs <dataset> <output> [--sample <name>] [--probe-hint] [--no-early-stop] [--skip-failed] [--concurrency N] [--dry|--resume]");
assert(Number.isInteger(concurrency) && concurrency >= 1 && concurrency <= 16);

const SAMPLES = {
  "pilot-10": {
    seed: 42,
    strategy: "uniform-10",
    indices: [327, 57, 12, 379, 140, 125, 114, 71, 377, 52],
  },
  "stratified-50": {
    seed: 42,
    strategy: "stratified-exclude-pilot10",
    indices: [
      382, 250, 454, 5, 122, 44, 217, 6, 308, 146, 20, 282, 94, 79, 399, 403,
      143, 264, 488, 321, 253, 369, 28, 495, 378, 25, 324, 174, 211, 128, 325,
      14, 77, 300, 396, 330, 162, 444, 351, 78, 492, 244, 141, 210, 499, 381,
      232, 385, 129, 291,
    ],
  },
};
assert(SAMPLES[sampleName], "Unknown sample: " + sampleName);
const { seed, strategy, indices } = SAMPLES[sampleName];
function manifest() {
  const data = readFileSync(dataset);
  const sha256 = createHash("sha256").update(data).digest("hex");
  assert.equal(
    sha256,
    "d6f21ea9d60a0d56f34a05b609c79c88a451d2ae03597821ea3d5a9678c3a442",
  );
  const ds = JSON.parse(data);
  assert.equal(ds.length, 500);
  return {
    sha256,
    seed,
    ...(sampleName !== "pilot-10" ? { sample: sampleName, strategy } : {}),
    ...(probeHint ? { probeHint: true } : {}),
    ...(handoffNoWrite ? { handoffNoWrite: true } : {}),
    ...(handoffWriteHint ? { handoffWriteHint: true } : {}),
    ...(selectedArms.length !== 3 ? { arms: selectedArms } : {}),
    questions: indices.map((i) => {
      const c = ds[i];
      assert.equal(c.haystack_sessions.length, c.haystack_dates.length);
      return {
        index: i,
        id: c.question_id,
        type: c.question_type,
        sessions: c.haystack_sessions.length,
      };
    }),
  };
}
const plan = manifest();
console.table(plan.questions);
if (dry) {
  const byType = {};
  for (const q of plan.questions) byType[q.type] = (byType[q.type] || 0) + 1;
  console.log("Summary:", {
    total: plan.questions.length,
    probeHint,
    byType,
    abs: plan.questions.filter((q) => q.id.endsWith("_abs")).length,
  });
  process.exit(0);
}
const root = resolve(output);
const rates = loadRates(root);
requireRate(rates);
if (resume) {
  assert.deepEqual(JSON.parse(readFileSync(join(root, "sample.json"))), plan);
} else {
  assert(!existsSync(root), "Use a fresh directory");
  mkdirSync(root, { recursive: true, mode: 0o700 });
  writeFileSync(
    join(root, "sample.json"),
    JSON.stringify(plan, null, 2) + "\n",
  );
}
snapshotRates(root, rates);
const script = fileURLToPath(new URL("./memory_pilot.mjs", import.meta.url));
function args(index, arm) {
  const dir = join(root, String(index));
  return [
    script,
    "--s-index",
    String(index),
    "--arm",
    arm,
    "--dataset",
    dataset,
    "--out",
    dir,
    ...(probeHint ? ["--probe-hint"] : []),
    ...(noEarlyStop ? ["--no-early-stop"] : []),
    ...(handoffNoWrite ? ["--handoff-no-write"] : []),
    ...(handoffWriteHint ? ["--handoff-write-hint"] : []),
    ...(existsSync(join(dir, arm)) ? ["--resume"] : []),
  ];
}
function stopped(index) {
  const p = join(root, String(index), "early-stop.json");
  if (existsSync(p))
    writeFileSync(join(root, "early-stop.json"), readFileSync(p));
  return existsSync(join(root, "early-stop.json"));
}
function runChild(cmdArgs, label) {
  return new Promise((ok, fail) => {
    const child = spawn(process.execPath, cmdArgs, {
      env: { ...process.env, GTD_TARIFF_FILE: join(root, "tariff.json") },
      stdio: ["ignore", "inherit", "pipe"],
    });
    let stderrTail = "";
    child.stderr.on("data", (chunk) => {
      process.stderr.write(chunk);
      stderrTail = (stderrTail + chunk.toString("utf8")).slice(-1000);
    });
    child.on("error", fail);
    child.on("close", (code) => {
      if (code === 0) return ok();
      const reason = /content_filter/i.test(stderrTail)
        ? "content_filter"
        : "exit_" + code;
      fail(Error(`Failed ${label} (${reason})`));
    });
  });
}
// Check all independent workspaces before the long tails or either baseline.
if (!noEarlyStop && selectedArms.includes("gtd")) {
  const gateQueue = [...indices];
  async function gateWorker() {
    while (gateQueue.length) {
      if (existsSync(join(root, "early-stop.json"))) return;
      const index = gateQueue.shift();
      if (stopped(index)) return;
      const counts = join(root, String(index), "gtd/counts.jsonl");
      if (
        existsSync(counts) &&
        readFileSync(counts, "utf8").trim().split("\n").length >= 5
      )
        continue;
      await runChild([...args(index, "gtd"), "--gate"], "gate " + index);
      if (stopped(index)) return;
    }
  }
  const gateJobs = Array.from({ length: concurrency }, async (_, i) => {
    await new Promise((r) => setTimeout(r, i * 1000));
    await gateWorker();
  });
  for (const result of await Promise.allSettled(gateJobs)) {
    if (result.status === "rejected") {
      console.error(result.reason);
      process.exit(1);
    }
  }
  if (existsSync(join(root, "early-stop.json"))) process.exit(0);
}

const queue = indices.flatMap((index) =>
  selectedArms.map((arm) => ({ index, arm })),
);
const failuresFile = join(root, "failures.jsonl");
const skipContentFilter = new Set();
if (skipFailed && existsSync(failuresFile)) {
  for (const line of readFileSync(failuresFile, "utf8")
    .trim()
    .split("\n")
    .filter(Boolean)) {
    const r = JSON.parse(line);
    if (/content_filter/i.test(String(r.error || ""))) {
      skipContentFilter.add(`${r.index}:${r.arm}`);
    }
  }
}
async function worker() {
  while (queue.length) {
    const { index, arm } = queue.shift();
    const file = join(root, String(index), arm, "answers.jsonl");
    if (existsSync(file) && readFileSync(file, "utf8").trim()) continue;
    if (skipContentFilter.has(`${index}:${arm}`)) {
      console.log(`Skipping prior content_filter failure: ${index} ${arm}`);
      continue;
    }
    try {
      await runChild(args(index, arm), index + " " + arm);
    } catch (err) {
      const rec = {
        at: new Date().toISOString(),
        index,
        arm,
        error: String(err?.message || err),
      };
      appendFileSync(failuresFile, JSON.stringify(rec) + "\n");
      console.error("Task failed (continuing):", rec);
    }
  }
}
const jobs = Array.from({ length: concurrency }, async (_, i) => {
  await new Promise((r) => setTimeout(r, i * 2000));
  await worker();
});
for (const result of await Promise.allSettled(jobs)) {
  if (result.status === "rejected") {
    console.error(result.reason);
    process.exitCode = 1;
  }
}
if (existsSync(failuresFile)) {
  const unresolved = new Map();
  for (const line of readFileSync(failuresFile, "utf8")
    .trim()
    .split("\n")
    .filter(Boolean)) {
    const r = JSON.parse(line);
    const ans = join(root, String(r.index), r.arm, "answers.jsonl");
    if (!existsSync(ans) || !readFileSync(ans, "utf8").trim()) {
      unresolved.set(`${r.index}:${r.arm}`, r);
    }
  }
  if (unresolved.size) {
    console.error(
      `Unresolved failures (${unresolved.size}):`,
      [...unresolved.values()],
    );
    if (!process.exitCode) process.exitCode = 2;
  }
}
