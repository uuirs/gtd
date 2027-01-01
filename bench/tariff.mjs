import assert from "node:assert/strict";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

export const dayOf = (at = Date.now()) =>
  new Date(new Date(at).getTime() + 8 * 3600000).toISOString().slice(0, 10);

export function loadRates(root, extra = process.env.GTD_TARIFF_FILE) {
  const rates = {};
  const snapshot = join(root, "tariff.json");
  for (const file of [
    new URL("./tariff.json", import.meta.url),
    extra,
    existsSync(snapshot) && snapshot,
  ]) {
    if (!file) continue;
    for (const [day, rate] of Object.entries(
      JSON.parse(readFileSync(file, "utf8")),
    )) {
      assert(
        dayOf(day) === day &&
          ["in", "cache", "out"].every(
            (k) => Number.isFinite(rate?.[k]) && rate[k] >= 0,
          ) &&
          typeof rate.source === "string" &&
          rate.source.trim(),
        "Invalid tariff: " + day,
      );
      if (rates[day])
        assert.deepEqual(rates[day], rate, "Conflicting tariff: " + day);
      rates[day] = rate;
    }
  }
  return rates;
}

export function requireRate(rates, day = dayOf()) {
  assert(
    rates[day],
    "No verified DeepSeek tariff for " +
      day +
      " (UTC+8). Set GTD_TARIFF_FILE to a JSON file like bench/tariff.json before paid calls.",
  );
}

export function snapshotRates(root, rates) {
  writeFileSync(
    join(root, "tariff.json"),
    JSON.stringify(rates, null, 2) + "\n",
  );
}

export function charge(rates, row) {
  const t = rates[dayOf(row.at)];
  if (!t || row.cacheWrite !== 0) return null;
  return (
    (row.input * t.in + row.cacheRead * t.cache + row.output * t.out) / 1e6
  );
}
