import { test } from "node:test";
import assert from "node:assert/strict";
import { buildSchedule } from "./schedule.mjs";

const pool = Array.from({ length: 128 }, (_, i) => ({
  question_id: "q" + i,
  haystack_sessions: [["later"], ["first"], ["same date"]],
  haystack_dates: [
    "2023/12/24 (Sun) 01:00",
    "2023/05/05 (Fri) 01:00",
    "2023/12/24 (Sun) 01:00",
  ],
}));
for (const n of [1, 7, 8, 16, 32, 64, 128])
  test("nested schedule " + n, () => {
    const cases = pool.slice(0, n);
    const rounds = buildSchedule(cases);
    const flat = rounds.flat();
    assert.equal(flat.length, 3 * n);
    assert(rounds.every((r) => r.length > 0 && r.length <= 2));
    for (const c of cases)
      assert.deepEqual(
        flat.filter((x) => x.item === c).map((x) => x.sIdx),
        [1, 0, 2],
      );
    if (n >= 16) {
      const prev = buildSchedule(cases.slice(0, n / 2));
      assert.deepEqual(prev, rounds.slice(0, prev.length));
    }
  });
test("reject duplicate topics or missing evidence", () => {
  assert.throws(() => buildSchedule([pool[0], pool[0]]));
  assert.throws(() => buildSchedule([{ ...pool[0], haystack_sessions: [] }]));
  assert.throws(() => buildSchedule([{ ...pool[0], haystack_dates: [] }]));
});
