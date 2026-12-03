import { describe, expect, it } from "vitest";
import { buildCsv, splitCsv, fetchPair, normalizePrices, parseBoerseFrankfurt, parseKenFrench, pickPair, readPriceFile } from "../src/sources";

const day = (d: string) => Date.parse(`${d}T00:00:00Z`);

describe("pickPair", () => {
  const listed = new Set(["binance:BTC-EUR", "coinbase:BTC-EUR", "binance:SOL-USDT"]);
  it("prefers the target currency and Coinbase's longer books, converts only when allowed", () => {
    expect(pickPair(listed, "BTC", "EUR", true)).toEqual({ exchange: "coinbase", coin: "BTC", quote: "EUR", currency: "EUR" });
    expect(pickPair(listed, "SOL", "EUR", true)).toEqual({ exchange: "binance", coin: "SOL", quote: "USDT", currency: "USD" });
    expect(pickPair(listed, "SOL", "EUR", false)).toBeNull();
  });
});

describe("buildCsv", () => {
  it("converts at the last ECB rate, fills gaps, leaves days before listing empty", () => {
    const btc = { name: "btc", currency: "EUR" as const, label: "BTC-EUR", prices: new Map([["2024-01-05", 100], ["2024-01-06", 110], ["2024-01-08", 120]]) };
    const sol = { name: "sol", currency: "USD" as const, label: "SOL-USDT", prices: new Map([["2024-01-06", 22], ["2024-01-07", 24], ["2024-01-08", 26]]) };
    const fx = new Map([["2024-01-05", 1.1], ["2024-01-08", 1.3]]);
    const rate = new Map([["2023-09-20", 0.04], ["2024-01-08", -0.01]]);
    const { csv, notes } = buildCsv([btc, sol], "EUR", fx, rate, "2024-01-09");
    expect(csv.trim().split("\n")).toEqual([
      "date,btc,sol,cash_rate",
      "2024-01-05,100,,0.04",
      "2024-01-06,110,20,0.04",
      "2024-01-07,110,21.818181818181817,0.04",
      "2024-01-08,120,20,0",
    ]);
    expect(notes.some((n) => n.startsWith("sol: converted from SOL-USDT"))).toBe(true);
    expect(notes.some((n) => n.startsWith("btc: 1 missing days"))).toBe(true);
  });

  it("reads crypto on the exchange days of the others and does not carry an ended series on", () => {
    const etf = { name: "etf", currency: "EUR" as const, label: "ETF", prices: new Map([["2024-01-05", 50], ["2024-01-08", 51], ["2024-01-09", 52], ["2024-01-30", 53]]) };
    const btc = { name: "btc", currency: "EUR" as const, label: "BTC-EUR", prices: new Map([["2024-01-05", 100], ["2024-01-06", 110], ["2024-01-07", 115], ["2024-01-08", 120], ["2024-01-09", 125], ["2024-01-28", 130]]) };
    const old = { name: "old", currency: "EUR" as const, label: "OLD", prices: new Map([["2024-01-05", 10], ["2024-01-08", 11]]) };
    const { csv, notes } = buildCsv([etf, btc, old], "EUR", null, new Map(), "2024-02-01");
    expect(csv.trim().split("\n")).toEqual(["date,etf,btc,old,cash_rate", "2024-01-05,50,100,10,0", "2024-01-08,51,120,11,0", "2024-01-09,52,125,,0", "2024-01-30,53,130,,0"]);
    expect(notes.some((n) => n.startsWith("btc: traded every day"))).toBe(true);
    expect(notes.some((n) => n.startsWith("old: ends on 2024-01-08"))).toBe(true);
  });

  it("drops today's unfinished candle and warns about jumps", () => {
    const x = { name: "x", currency: "USD" as const, label: "X-USD", prices: new Map([["2024-01-01", 1], ["2024-01-02", 2], ["2024-01-03", 3]]) };
    const { csv, notes } = buildCsv([x], "USD", null, new Map(), "2024-01-03");
    expect(csv.trim().split("\n")).toHaveLength(3);
    expect(notes.some((n) => n.includes("more than 50% in a day on 2024-01-02"))).toBe(true);
  });
});

describe("fetchPair", () => {
  it("pages Binance klines from the given day and drops today's candle", async () => {
    const urls: string[] = [];
    const now = day("2020-01-01") + 1004 * 86_400_000 + 3600_000;
    const f = async (url: string) => {
      urls.push(url);
      const start = Number(new URL(url).searchParams.get("startTime"));
      const n = Math.min(1000, Math.floor((now - start) / 86_400_000) + 1);
      return new Response(JSON.stringify(Array.from({ length: n }, (_, i) => [start + i * 86_400_000, "", "", "", String(i)])));
    };
    const s = await fetchPair(f, { exchange: "binance", coin: "BTC", quote: "EUR", currency: "EUR" }, "2020-01-01", now);
    expect(urls).toHaveLength(2);
    expect(s.size).toBe(1004);
    expect([...s.keys()].at(-1)! < new Date(now).toISOString().slice(0, 10)).toBe(true);
  });
});

describe("normalizePrices", () => {
  it("reads an exchange export with ; and German decimals as one asset", () => {
    const csv = "Datum;Eröffnung;Schlusskurs;Hoch;Tief;Umsatz\n02.01.2024;1.234,50;1.240,25;1.250,00;1.230,00;1000\n29.12.2023;1.200,00;1.230,10;1.235,00;1.199,00;800\n";
    expect(normalizePrices(csv, "MSCI World.csv")).toBe("date,msci_world\n2023-12-29,1230.1\n2024-01-02,1240.25");
  });
  it("keeps the tool's own wide format and takes the adjusted close of a data-site download", () => {
    expect(normalizePrices("date,world,bonds\n2020-01-02,1,2\n", "x")).toBe("date,world,bonds\n2020-01-02,1,2");
    expect(normalizePrices("Date,Open,High,Low,Close,Adj Close,Volume\n2020-01-02,1,2,1,1.5,1.4,10\n", "SAP.csv")).toBe("date,sap\n2020-01-02,1.4");
  });
});

describe("parseBoerseFrankfurt", () => {
  it("takes the close of a Börse Frankfurt price history (German decimals, extra volume columns)", () => {
    const text = [
      "Datum;Eröffnung;Schlusskurs;Tageshoch;Tagestief;Umsatz in Stück;Umsatz in Euro",
      "13.11.2026;1.012,50;1.020,25;1.025,00;1.010,00;1.234;1.258.000,00",
      "12.11.2026;1.000,00;1.011,75;1.015,00;998,00;2.000;2.020.000,00",
    ].join("\n");
    expect(parseBoerseFrankfurt(text, "IE00B4L5Y983.csv").split("\n")).toEqual(["date,ie00b4l5y983", "2026-11-12,1011.75", "2026-11-13,1020.25"]);
  });

  it("says when the file is not one", () => {
    expect(() => parseBoerseFrankfurt("Date,Close\n2024-01-02,1", "x.csv")).toThrow(/Börse Frankfurt/);
  });
});

describe("parseKenFrench", () => {
  it("turns daily percent returns into a market index (Mkt-RF + RF) and RF into the cash rate", () => {
    const text = [
      "This file was created by CMPT_ME_BEME_RETS_DAILY using the 202609 CRSP database.",
      "The Tbill return is the simple daily rate that, over the number of trading days",
      "",
      ",Mkt-RF,SMB,HML,RF",
      "19260701,    0.10,   -0.25,   -0.27,    0.01",
      "19260702,    0.45,   -0.33,   -0.06,    0.01",
      "",
      "Copyright 2026 Eugene F. Fama and Kenneth R. French",
    ].join("\r\n");
    const lines = parseKenFrench(text).split("\n");
    expect(lines[0]).toBe("date,mkt,cash_rate");
    const [d1, m1, r1] = lines[1].split(",");
    expect(d1).toBe("1926-07-01");
    expect(Number(m1)).toBeCloseTo(100.11, 10);
    expect(Number(r1)).toBeCloseTo(0.0252, 10);
    expect(Number(lines[2].split(",")[1])).toBeCloseTo(100.11 * 1.0046, 10);
    expect(lines).toHaveLength(3);
  });

  it("reads the first table of a monthly portfolio file and skips missing returns", () => {
    const text = [
      "  Average Value Weighted Returns -- Monthly",
      ",Lo 10,Hi 10",
      "192607,   1.00,  -99.99",
      "192608,   2.00,   3.00",
      "",
      "  Annual Returns",
      ",Lo 10,Hi 10",
      "1927,  10.00, 20.00",
    ].join("\n");
    expect(parseKenFrench(text).split("\n")).toEqual(["date,lo_10,hi_10", "1926-07-31,101,", "1926-08-31,103.02,103"]);
  });
});

describe("readPriceFile", () => {
  it("routes each download to its parser", () => {
    expect(readPriceFile(",Mkt-RF,RF\n20240102,1.0,0.02\n", "f.csv").split("\n")[0]).toBe("date,mkt,cash_rate");
    expect(readPriceFile("Datum;Eröffnung;Schlusskurs;Tageshoch\n02.01.2024;1,0;2,0;3,0", "etf.csv")).toBe("date,etf\n2024-01-02,2");
    expect(readPriceFile("date,world\n2024-01-02,100", "x.csv")).toBe("date,world\n2024-01-02,100");
  });
});

describe("splitCsv", () => {
  it("keeps a rate of 0 when normalising (a price of 0 is a gap)", () => {
    expect(readPriceFile("date,w2,cash_rate,financing_w2\n2024-01-02,0,0,0\n2024-01-03,101,0.01,-0.001\n", "f.csv").split("\n")[1]).toBe("2024-01-02,,0,0");
  });
  it("keeps financing_<asset> columns apart from the assets", () => {
    const { columns, rate, financing } = splitCsv("date,w1,w2,cash_rate,financing_w2\n2024-01-02,100,100,0.03,\n2024-01-03,101,102,0.03,-0.001\n");
    expect([...columns.keys()]).toEqual(["w1", "w2"]);
    expect(rate?.get("2024-01-03")).toBe(0.03);
    expect([...financing.get("w2")!]).toEqual([["2024-01-03", -0.001]]);
  });
});
