import assert from "node:assert/strict";

// Keep each 8-case block stable as the corpus grows. Order evidence within
// each case by timestamp, never by the oracle's unsorted array position.
export function buildSchedule(cases) {
  const rounds = [];
  assert.equal(new Set(cases.map((c) => c.question_id)).size, cases.length);
  for (let base = 0; base < cases.length; base += 8) {
    const queues = cases.slice(base, base + 8).map((item) => {
      assert(item.haystack_sessions.length > 0);
      assert.equal(item.haystack_dates.length, item.haystack_sessions.length);
      return item.haystack_dates
        .map((date, sIdx) => ({ item, sIdx, date }))
        .sort((a, b) => a.date.localeCompare(b.date));
    });
    for (let i = 0; i < Math.max(...queues.map((q) => q.length)); i++) {
      const entries = queues.map((q) => q[i]).filter(Boolean);
      for (let j = 0; j < entries.length; j += 2)
        rounds.push(entries.slice(j, j + 2));
    }
  }
  const ids = rounds
    .flat()
    .map(({ item, sIdx }) => JSON.stringify([item.question_id, sIdx]));
  assert.equal(
    ids.length,
    cases.reduce((n, c) => n + c.haystack_sessions.length, 0),
  );
  assert.equal(new Set(ids).size, ids.length);
  return rounds;
}
