import { describe, expect, it } from "vitest";
import { appendArchive, cells, curves, EMPTY_ARCHIVE, KEEP_STRATEGIES, sensitivity, type ArchivePoint, type ShapeRegion } from "../src/regions";

const point = (x: number, y: number, score: number): ArchivePoint => ({
  shape: 0,
  values: [x, y],
  norm: [x, y],
  score,
  dd: -0.1,
  sharpe: 1,
  members: [score, score / 2],
  strategy: { root: { kind: "weights", mix: [] }, rebalance: {} },
});

describe("archive", () => {
  it("appends points and new shapes, replaces robust scores, and keeps strategies only up to the cap", () => {
    const numbers = [{ path: "0:0", name: "a", min: 0, max: 1, int: false }];
    let a = appendArchive(EMPTY_ARCHIVE, { shapes_new: [{ id: 0, numbers }], archive_delta: [point(0.1, 0.1, 1)], robust: [1] });
    a = appendArchive(a, { shapes_new: [], archive_delta: [point(0.2, 0.2, 3)], robust: [2, 2] });
    expect(a.points).toHaveLength(2);
    expect(a.robust).toEqual([2, 2]);
    expect(a.shapes[0]).toEqual(numbers);
    const many = Array.from({ length: KEEP_STRATEGIES + 5 }, () => point(0.5, 0.5, 1));
    const big = appendArchive(a, { shapes_new: [], archive_delta: many, robust: [] });
    expect(big.points.filter((p) => p.strategy).length).toBe(KEEP_STRATEGIES);
    expect(big.points.at(-1)?.score).toBe(1);
  });

  it("bins points into heatmap cells (best or mean) and curves per member", () => {
    const a = appendArchive(EMPTY_ARCHIVE, {
      shapes_new: [{ id: 0, numbers: [{ path: "x", name: "x", min: 0, max: 10, int: true }, { path: "y", name: "y", min: 0, max: 1, int: false }] }],
      archive_delta: [point(0.05, 0.05, 1), point(0.06, 0.07, 3), point(0.95, 0.95, 5)],
      robust: [1, 3, 5],
    });
    const best = cells(a, 0, 0, 1, 2, "best");
    expect(best).toEqual([
      [3, null],
      [null, 5],
    ]);
    expect(cells(a, 0, 0, 1, 2, "mean")[0][0]).toBe(2);
    const c = curves(a, 0, 0, [0, 1], 2);
    expect(c.x).toEqual([2.5, 7.5]);
    expect(c.lines).toEqual([
      [2, 5],
      [1, 2.5],
    ]);
  });
});

describe("sensitivity", () => {
  // x drives the score (rising to a plateau from 0.5), y is noise; member 1 (an era) disagrees above x = 0.75
  const pts: ArchivePoint[] = [];
  for (let i = 0; i < 40; i++)
    for (let j = 0; j < 40; j++) {
      const [x, y] = [(i + 0.5) / 40, (j + 0.5) / 40];
      const score = Math.min(x, 0.5) * 0.2 + ((i * 7 + j * 13) % 5) * 0.0005;
      pts.push({ ...point(x, y, score), members: [score, x > 0.75 ? 0 : score] });
    }
  const archive = { shapes: {}, points: pts, robust: pts.map((p) => p.score) };
  const r: ShapeRegion = {
    shape: 0,
    numbers: [
      { path: "0:0", name: "x", min: 0, max: 1, int: false },
      { path: "1:0", name: "y", min: 0, max: 1, int: false },
    ],
    components: [], trials: pts.length, best_robust: 0.1, tuned: true, stable: true,
    delta: 0.005, radius: 0.1, eras: [1], era_delta: [0.005], era_best: [0.1], every_era: [],
  };
  const [sx, sy] = sensitivity(archive, r, 8);

  it("names the number that drives the score and the one that does not", () => {
    expect(sx.importance).toBeGreaterThan(0.9);
    expect(sy.importance).toBeLessThan(0.02);
  });

  it("finds the flat range, overall and in every era", () => {
    expect(sx.flat).toEqual([0.5, 1]);
    expect(sx.everyEra).toEqual([0.5, 0.75]);
    expect(sy.flat).toEqual([0, 1]);
  });
});
