function binom(n, k) {
  let res = 1n;
  for (let i = 1n; i <= BigInt(k); i++) {
    res = (res * BigInt(n - Number(i) + 1)) / i;
  }
  return res;
}
export function mcnemarExact(aOnly, bOnly, numComparisons = 3) {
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

// Wilson score interval for an individual accuracy, not a paired difference.
export function wilson(correct, n) {
  const z = 1.95996398454;
  const p = correct / n;
  const center = p + z ** 2 / (2 * n);
  const radius = z * Math.sqrt((p * (1 - p) + z ** 2 / (4 * n)) / n);
  return [center - radius, center + radius].map((x) =>
    Math.max(0, Math.min(1, x / (1 + z ** 2 / n))),
  );
}
