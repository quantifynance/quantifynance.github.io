// Synthetic demo series (not market data): three assets with bull and bear
// regimes, 2000-2025, deterministic, so the app works without any download.

export const DEMO_TAX: Record<string, string> = { world: "equity_fund", bonds: "bond_fund", gold: "gold_etc" };

function rng(seed: number) {
  let s = seed >>> 0;
  return () => {
    s = (s + 0x6d2b79f5) >>> 0;
    let t = s;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function normal(u: () => number) {
  return Math.sqrt(-2 * Math.log(1 - u())) * Math.cos(2 * Math.PI * u());
}

export function demoCsv(): string {
  const u = rng(42);
  const lines = ["date,world,bonds,gold,cash_rate"];
  const p = [100, 100, 100];
  let regime = 1;
  let rate = 0.03;
  const d = new Date(Date.UTC(2000, 0, 3));
  const end = Date.UTC(2025, 11, 31);
  for (; d.getTime() <= end; d.setUTCDate(d.getUTCDate() + 1)) {
    const wd = d.getUTCDay();
    if (wd === 0 || wd === 6) continue;
    if (u() < 1 / 500) regime = -regime;
    rate = Math.min(0.05, Math.max(0, rate + 0.0002 * normal(u)));
    const shock = normal(u);
    const world = regime > 0 ? 0.0005 + 0.009 * shock : -0.0007 + 0.018 * shock;
    const bonds = 0.00012 - 0.15 * world * 0.1 + 0.003 * normal(u);
    const gold = 0.0002 - 0.1 * world + 0.01 * normal(u);
    p[0] *= 1 + world;
    p[1] *= 1 + bonds;
    p[2] *= 1 + gold;
    lines.push(`${d.toISOString().slice(0, 10)},${p.map((x) => x.toFixed(4)).join(",")},${rate.toFixed(5)}`);
  }
  return lines.join("\n") + "\n";
}
