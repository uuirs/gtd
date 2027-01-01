import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { compare } from "./compare.mjs";
import {
  charge,
  dayOf,
  loadRates,
  requireRate,
  snapshotRates,
} from "./tariff.mjs";

const report = (suffix) =>
  JSON.parse(
    readFileSync(
      new URL("./longmem-s-50" + suffix + "-summary.json", import.meta.url),
    ),
  );
test("published five-arm common sample and pair-specific denominators", () => {
  const result = compare(
    report(""),
    report("-handoff-write-hint"),
    report("-handoff-nowrite"),
  );
  assert.equal(result.n, 48);
  assert.deepEqual(result.excluded, [44, 492]);
  assert.deepEqual(
    result.metrics.map((m) => [m.arm, m.correct, m.cny.toFixed(2)]),
    [
      ["gtd", 38, "15.01"],
      ["write-hint", 38, "39.31"],
      ["no-write", 39, "44.96"],
      ["compact", 30, "20.77"],
      ["handoff", 14, "22.91"],
    ],
  );
  assert.equal(result.tests.length, 10);
  assert.deepEqual(
    result.tests
      .slice(0, 4)
      .map((t) => [t.aOnly, t.bOnly, t.aCheaper, t.priced]),
    [
      [5, 5, 49, 49],
      [4, 5, 49, 49],
      [12, 4, 48, 48],
      [28, 4, 49, 49],
    ],
  );
});

test("published common sample and pair-specific denominators (write-hint)", () => {
  const result = compare(report(""), report("-handoff-write-hint"));
  assert.equal(result.n, 48);
  assert.deepEqual(result.excluded, [44, 492]);
  assert.deepEqual(
    result.metrics.map((m) => [m.arm, m.correct, m.cny.toFixed(2)]),
    [
      ["gtd", 38, "15.01"],
      ["write-hint", 38, "39.31"],
      ["compact", 30, "20.77"],
      ["handoff", 14, "22.91"],
    ],
  );
  assert.deepEqual(
    result.tests
      .slice(0, 3)
      .map((t) => [t.aOnly, t.bOnly, t.aCheaper, t.priced]),
    [
      [5, 5, 49, 49],
      [12, 4, 48, 48],
      [28, 4, 49, 49],
    ],
  );
});

test("published common sample and pair-specific denominators (no-write)", () => {
  const result = compare(report(""), report("-handoff-nowrite"));
  assert.equal(result.n, 48);
  assert.deepEqual(result.excluded, [44, 492]);
  assert.deepEqual(
    result.metrics.map((m) => [m.correct, m.cny.toFixed(2)]),
    [
      [38, "15.01"],
      [39, "44.96"],
      [30, "20.77"],
      [14, "22.91"],
    ],
  );
  assert.deepEqual(
    result.metrics[0].ci95.map((x) => (100 * x).toFixed(1)),
    ["65.7", "88.3"],
  );
  assert.equal(result.tests.length, 6);
  assert.deepEqual(
    result.tests
      .slice(0, 3)
      .map((t) => [t.aOnly, t.bOnly, t.aCheaper, t.priced]),
    [
      [4, 5, 49, 49],
      [12, 4, 48, 48],
      [28, 4, 49, 49],
    ],
  );
  assert.equal(result.tests[1].pBonferroni, 0.460876);
});

test("question identity and uniqueness are enforced regardless of row order", () => {
  const main = report(""),
    other = report("-handoff-nowrite");
  other.results.reverse();
  assert.equal(compare(main, other).n, 48);
  other.results[0].id = "different";
  assert.throws(() => compare(main, other), /Different question sets/);
  main.results.push(main.results[0]);
  assert.throws(() => compare(main, other), /Duplicate/);
});

test("unknown prices do not count as zero or change accuracy", () => {
  const main = report("");
  main.results.find((r) => r.arm === "gtd" && r.paired).cny = null;
  const result = compare(main, report("-handoff-nowrite"));
  assert.equal(result.metrics[0].correct, 38);
  assert.equal(result.metrics[0].perCorrect, null);
  assert.equal(result.metrics[0].cny, null);
  assert.equal(result.tests[0].priced, 48);
});

test("Beijing midnight, missing rates, snapshots and conflicts", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "gtd-rates-"));
  t.after(() => rmSync(dir, { recursive: true }));
  const rates = loadRates(dir, null);
  const row = {
    at: "2027-01-01T15:59:59Z",
    input: 1e6,
    cacheRead: 1e6,
    output: 1e6,
    cacheWrite: 0,
  };
  assert.equal(charge(rates, row), 5.02);
  row.at = "2027-01-01T16:00:00Z";
  const day = dayOf(row.at);
  assert.equal(day, "2027-01-02");
  assert.equal(charge(rates, row), null);
  assert.throws(() => requireRate(rates, day), /No verified/);
  const extra = join(dir, "extra.json");
  const setRate = (value) =>
    writeFileSync(
      extra,
      JSON.stringify({
        [day]: { in: value, out: 1, cache: 0, source: "fixture" },
      }),
    );
  setRate(-1);
  assert.throws(() => loadRates(dir, extra), /Invalid/);
  setRate(2);
  snapshotRates(dir, loadRates(dir, extra));
  assert.equal(charge(loadRates(dir, null), row), 3);
  setRate(3);
  assert.throws(() => loadRates(dir, extra), /Conflicting/);
});
