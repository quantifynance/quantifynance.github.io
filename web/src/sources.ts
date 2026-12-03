// Market data fetched by the user's own browser straight from the provider:
// the site ships no price data. Each provider's terms bind the user; the
// Data panel asks for consent once before the first request.

export type Currency = "EUR" | "USD";
export type Exchange = "binance" | "coinbase";
export type Fetch = (url: string) => Promise<Response>;
export type Series = Map<string, number>;

export const TERMS = {
  binance: {
    name: "Binance Vision",
    url: "https://github.com/binance/binance-public-data/blob/master/TERMS_AND_CONDITIONS.md",
    note: "CC BY-NC-SA 4.0, non-commercial use",
  },
  coinbase: { name: "Coinbase Exchange", url: "https://www.coinbase.com/legal/market_data", note: "personal use only" },
  ecb: {
    name: "European Central Bank",
    url: "https://www.ecb.europa.eu/services/using-our-site/disclaimer/html/index.en.html",
    note: "free reuse, cite the ECB",
  },
  nyfed: { name: "Federal Reserve Bank of New York", url: "https://www.newyorkfed.org/terms-of-use", note: "cite the source" },
};

const DAY = 86_400_000;
export const iso = (ms: number) => new Date(ms).toISOString().slice(0, 10);

async function get(f: Fetch, url: string, as: "json" | "text" = "json") {
  const r = await f(url);
  if (!r.ok) throw new Error(`${new URL(url).host}: HTTP ${r.status}`);
  return as === "json" ? r.json() : r.text();
}

/** Listed pairs as "exchange:BASE-QUOTE". */
export async function catalog(f: Fetch): Promise<Set<string>> {
  const [b, c] = await Promise.all([
    get(f, "https://data-api.binance.vision/api/v3/exchangeInfo?symbolStatus=TRADING"),
    get(f, "https://api.exchange.coinbase.com/products"),
  ]);
  return new Set([
    ...b.symbols.map((s: { baseAsset: string; quoteAsset: string }) => `binance:${s.baseAsset}-${s.quoteAsset}`),
    ...c
      .filter((p: { status: string }) => p.status === "online")
      .map((p: { base_currency: string; quote_currency: string }) => `coinbase:${p.base_currency}-${p.quote_currency}`),
  ]);
}

export type Pair = { exchange: Exchange; coin: string; quote: string; currency: Currency };

// Heuristic, by usual history length: Coinbase's EUR and USD books go back to
// 2015, Binance's EUR pairs only to 2020 while its USDT pairs reach 2017.
// USDT and USDC count as USD.
const PREFERENCE: Record<Currency, [Exchange, string][]> = {
  EUR: [["coinbase", "EUR"], ["binance", "EUR"]],
  USD: [["coinbase", "USD"], ["binance", "USDT"], ["binance", "USD"], ["coinbase", "USDT"], ["binance", "USDC"], ["coinbase", "USDC"]],
};
const quoteCurrency = (q: string): Currency => (q === "EUR" ? "EUR" : "USD");

/** The pair to fetch for a coin: in the target currency if listed, else (when converting) in the other one. */
export function pickPair(listed: Set<string>, coin: string, currency: Currency, convert: boolean): Pair | null {
  const other: Currency = currency === "EUR" ? "USD" : "EUR";
  const order = [...PREFERENCE[currency], ...(convert ? PREFERENCE[other] : [])];
  const hit = order.find(([ex, q]) => listed.has(`${ex}:${coin}-${q}`));
  return hit ? { exchange: hit[0], coin, quote: hit[1], currency: quoteCurrency(hit[1]) } : null;
}

/** Coins with at least one usable pair, sorted. */
export function coins(listed: Set<string>, currency: Currency, convert: boolean): string[] {
  const all = new Set([...listed].map((k) => k.slice(k.indexOf(":") + 1, k.lastIndexOf("-"))));
  return [...all].filter((c) => pickPair(listed, c, currency, convert)).sort();
}

export const pairLabel = (p: Pair) => `${p.coin}-${p.quote}`;
export const pairFile = (p: Pair) => `${p.exchange}_${p.coin}-${p.quote}_1d.csv`;

/** Daily closes from `since` (inclusive) up to yesterday. */
export async function fetchPair(f: Fetch, p: Pair, since: string | null, now = Date.now()): Promise<Series> {
  const out: Series = new Map();
  const today = iso(now);
  if (p.exchange === "binance") {
    for (let start = since ? Date.parse(since) : 0; ; ) {
      const rows: [number, string, string, string, string][] = await get(
        f,
        `https://data-api.binance.vision/api/v3/klines?symbol=${p.coin}${p.quote}&interval=1d&limit=1000&startTime=${start}`,
      );
      for (const k of rows) if (iso(k[0]) < today) out.set(iso(k[0]), Number(k[4]));
      if (rows.length < 1000) return out;
      start = rows[rows.length - 1][0] + DAY;
    }
  }
  // Coinbase returns at most 300 candles, newest first, and nothing before listing.
  const stop = since ? Date.parse(since) : 0;
  for (let end = now; end > stop; end -= 300 * DAY) {
    const rows: number[][] = await get(
      f,
      `https://api.exchange.coinbase.com/products/${p.coin}-${p.quote}/candles?granularity=86400&start=${new Date(Math.max(stop, end - 300 * DAY)).toISOString()}&end=${new Date(end).toISOString()}`,
    );
    if (!rows.length) break;
    for (const [t, , , , close] of rows) if (iso(t * 1000) < today) out.set(iso(t * 1000), close);
  }
  return out;
}

async function ecbCsv(f: Fetch, url: string, since: string | null, scale: number): Promise<Series> {
  const [header, ...lines] = (await get(f, `${url}?format=csvdata${since ? `&startPeriod=${since}` : ""}`, "text")).trim().split("\n");
  const cols = header.split(",");
  const [d, v] = [cols.indexOf("TIME_PERIOD"), cols.indexOf("OBS_VALUE")];
  return new Map(
    lines
      .map((l: string) => l.split(","))
      .filter((c: string[]) => c[v] !== "" && c[v] !== undefined)
      .map((c: string[]) => [c[d], Number((Number(c[v]) * scale).toPrecision(12))]),
  );
}

/** Reference series by file name: ECB EUR/USD (USD per EUR) and the cash rates. */
export const REFERENCE: Record<string, { label: string; fetch: (f: Fetch, since: string | null) => Promise<Series> }> = {
  "ecb_EUR-USD.csv": {
    label: "ECB reference rate EUR/USD",
    fetch: (f, since) => ecbCsv(f, "https://data-api.ecb.europa.eu/service/data/EXR/D.USD.EUR.SP00.A", since, 1),
  },
  "ecb_deposit_rate.csv": {
    label: "ECB deposit facility rate",
    fetch: (f, since) => ecbCsv(f, "https://data-api.ecb.europa.eu/service/data/FM/D.U2.EUR.4F.KR.DFR.LEV", since, 0.01),
  },
  "nyfed_effr.csv": {
    label: "effective federal funds rate (New York Fed)",
    fetch: async (f, since) => {
      const d = await get(f, `https://markets.newyorkfed.org/api/rates/unsecured/effr/search.json?startDate=${since ?? "2000-07-03"}&endDate=${iso(Date.now())}`);
      return new Map(d.refRates.map((r: { effectiveDate: string; percentRate: number }) => [r.effectiveDate, Number((r.percentRate / 100).toPrecision(12))]));
    },
  },
};
export const rateFile = (c: Currency) => (c === "EUR" ? "ecb_deposit_rate.csv" : "nyfed_effr.csv");

export const toCsv = (s: Series) => ["date,value", ...[...s].sort((a, b) => (a[0] < b[0] ? -1 : 1)).map(([d, v]) => `${d},${v}`)].join("\n") + "\n";

export function fromCsv(text: string): Series {
  return new Map(
    text
      .trim()
      .split("\n")
      .slice(1)
      .map((l) => l.split(","))
      .map(([d, v]) => [d, Number(v)]),
  );
}

/** A user CSV (date,<asset>...[,cash_rate][,financing_<asset>...]) split into one series per column; `financing` by asset. */
export function splitCsv(text: string): { columns: Map<string, Series>; rate: Series | null; financing: Map<string, Series> } {
  const [header, ...lines] = text.replace(/^﻿/, "").trim().split(/\r?\n/);
  const names = header.split(",").map((h) => h.trim());
  if (names[0] !== "date") throw new Error('The first column must be "date".');
  const all = new Map(names.slice(1).map((n) => [n, new Map<string, number>()]));
  for (const line of lines) {
    const cells = line.split(",");
    names.slice(1).forEach((n, i) => {
      const v = cells[i + 1]?.trim();
      if (v) all.get(n)!.set(cells[0].trim(), Number(v));
    });
  }
  const rate = all.get("cash_rate") ?? null;
  all.delete("cash_rate");
  const financing = new Map<string, Series>();
  for (const [n, s] of all)
    if (n.startsWith("financing_")) {
      financing.set(n.slice("financing_".length), s);
      all.delete(n);
    }
  return { columns: all, rate, financing };
}

export type Column = { name: string; prices: Series; currency: Currency; label: string };

const weekend = (d: string) => [0, 6].includes(new Date(`${d}T00:00:00Z`).getUTCDay());
/** Traded every day (crypto): more than a tenth of its closes fall on a weekend. */
const everyDay = (s: Series) => [...s.keys()].filter(weekend).length > s.size / 10;

/**
 * CSV in the target currency, empty before a series starts and after it ends, plus data warnings. The days are those of
 * the exchange-traded series; a series traded every day (crypto) is read on those days, its weekend moves counted on
 * Monday, so its weekends do not add flat days to the others. Only crypto: every day.
 */
export function buildCsv(columns: Column[], currency: Currency, fx: Series | null, rate: Series, today: string) {
  const notes: string[] = [];
  const daily = columns.map((c) => everyDay(c.prices));
  const exchange = columns.filter((_, i) => !daily[i]);
  const days = [...new Set((exchange.length ? exchange : columns).flatMap((c) => [...c.prices.keys()]))].filter((d) => d < today).sort();
  // Ended: no price in the last 14 days of the data (a source updated a day later is not an end).
  const cutoff = days.length ? new Date(Date.parse(`${days.at(-1)}T00:00:00Z`) - 14 * 86_400_000).toISOString().slice(0, 10) : "";
  const ends = columns.map((c) => {
    const end = [...c.prices.keys()].reduce((a, b) => (b > a ? b : a), "");
    return end < cutoff ? end : "9999-12-31";
  });
  const closeBy = columns.map((c, i) => (daily[i] ? asOf(c.prices) : null));
  const fxAt = fx && asOf(fx);
  const rateAt = asOf(rate);
  const lines = [["date", ...columns.map((c) => c.name), "cash_rate"].join(",")];
  const last: (number | undefined)[] = columns.map(() => undefined);
  const gaps = columns.map(() => 0);
  for (const d of days) {
    const fxd = fxAt?.(d);
    const cells = columns.map((c, i) => {
      if (d > ends[i]) return "";
      // Crypto between exchange days: its last close by then (a weekend's move lands on Monday).
      let p = daily[i] && exchange.length ? closeBy[i]!(d) : c.prices.get(d);
      if (p === undefined && last[i] !== undefined) {
        gaps[i]++;
        p = last[i];
      }
      if (p === undefined) return "";
      last[i] = p;
      if (c.currency === currency) return String(p);
      if (fxd === undefined) return "";
      return String(currency === "EUR" ? p / fxd : p * fxd);
    });
    if (cells.every((c) => c === "")) continue;
    lines.push([d, ...cells, Math.max(0, rateAt(d) ?? 0)].join(","));
  }
  columns.forEach((c, i) => {
    if (c.currency !== currency) notes.push(`${c.name}: converted from ${c.label} at the ECB reference rate of the day (last rate on weekends).`);
    if (gaps[i]) notes.push(`${c.name}: ${gaps[i]} missing days filled with the previous close.`);
    if (daily[i] && exchange.length) notes.push(`${c.name}: traded every day; read on the exchange days of the others, its weekend moves counted on Monday.`);
    if (ends[i] < "9999") notes.push(`${c.name}: ends on ${ends[i]}; no price after that (it is not carried on flat).`);
  });
  notes.push(...checkPrices(columns.map((c) => c.name), lines));
  return { csv: lines.join("\n") + "\n", notes };
}

/** Value on or before `d` in a series sampled on fewer days (FX, rates); call with ascending dates. */
export function asOf(s: Series) {
  const keys = [...s.keys()].sort();
  let k = 0;
  let last: number | undefined;
  return (d: string) => {
    while (k < keys.length && keys[k] <= d) last = s.get(keys[k++]);
    return last;
  };
}

/** Warnings worth a look before trusting a backtest: jumps, short histories. */
export function checkPrices(names: string[], lines: string[]): string[] {
  const out: string[] = [];
  if (lines.length < 2) return out;
  const lastDay = lines.at(-1)!.slice(0, 10);
  names.forEach((name, i) => {
    let prev: number | null = null;
    let first: string | null = null;
    const jumps: string[] = [];
    for (const line of lines.slice(1)) {
      const cells = line.split(",");
      const p = cells[i + 1] === "" ? null : Number(cells[i + 1]);
      if (p === null) continue;
      first ??= cells[0];
      if (prev !== null && Math.abs(p / prev - 1) > 0.5) jumps.push(cells[0]);
      prev = p;
    }
    if (jumps.length)
      out.push(`${name}: moves of more than 50% in a day on ${jumps.slice(0, 5).join(", ")}${jumps.length > 5 ? ` and ${jumps.length - 5} more` : ""}. Check these against another source.`);
    if (first && Date.parse(lastDay) - Date.parse(first) < 3 * 365 * DAY) out.push(`${name}: less than 3 years of history (from ${first}); results say little.`);
  });
  return out;
}

const CLOSE = ["adj close", "adj_close", "adjusted close", "close", "schlusskurs", "schluss", "letzter", "last", "price", "kurs", "value"];
const OHLC = new Set([...CLOSE, "open", "high", "low", "volume", "eröffnung", "erster", "hoch", "tief", "umsatz", "stücke", "volumen", "change", "change %", "vol."]);

function isoDate(s: string): string | null {
  const t = s.trim().replace(/^"|"$/g, "");
  let m = /^(\d{4})-(\d{2})-(\d{2})/.exec(t);
  if (m) return `${m[1]}-${m[2]}-${m[3]}`;
  m = /^(\d{1,2})\.(\d{1,2})\.(\d{4})$/.exec(t);
  if (m) return `${m[3]}-${m[2].padStart(2, "0")}-${m[1].padStart(2, "0")}`;
  m = /^(\d{1,2})\/(\d{1,2})\/(\d{4})$/.exec(t);
  if (m) return `${m[3]}-${m[1].padStart(2, "0")}-${m[2].padStart(2, "0")}`;
  m = /^(\d{4})(\d{2})(\d{2})$/.exec(t);
  if (m) return `${m[1]}-${m[2]}-${m[3]}`;
  return null;
}

/**
 * A price file as downloaded (an exchange's or a data site's export, or the
 * tool's own format) in the tool's format `date,<asset>...`: separator `,`,
 * `;` or tab; German decimals with `;`; dates as YYYY-MM-DD, DD.MM.YYYY,
 * MM/DD/YYYY or YYYYMMDD; rows in any order. A file with open/high/low/close
 * columns becomes one asset named `name`, from its (adjusted) close.
 */
export function normalizePrices(text: string, name: string): string {
  const rows = text.replace(/^﻿/, "").trim().split(/\r?\n/).filter((l) => l.trim());
  if (rows.length < 2) throw new Error("The file has no price rows.");
  const head = rows[0];
  const sep = head.includes("\t") ? "\t" : (head.match(/;/g)?.length ?? 0) > (head.match(/,/g)?.length ?? 0) ? ";" : ",";
  const cells = (l: string) => l.split(sep).map((c) => c.trim().replace(/^"|"$/g, ""));
  const names = cells(head);
  const lower = names.map((n) => n.toLowerCase());
  const di = Math.max(0, lower.findIndex((n) => ["date", "datum", "time", "timestamp", "day"].includes(n)));
  const num = (v: string) => {
    if (!v) return NaN;
    const x = sep === ";" ? v.replace(/\./g, "").replace(",", ".") : v.replace(/,/g, "");
    return Number(x.replace(/[^0-9.eE+-]/g, ""));
  };
  const rest = names.map((_, i) => i).filter((i) => i !== di);
  const ohlc = rest.some((i) => CLOSE.includes(lower[i])) && rest.every((i) => OHLC.has(lower[i]) || !lower[i]);
  const close = ohlc ? CLOSE.map((c) => lower.indexOf(c)).find((i) => i >= 0)! : -1;
  const asset = name.replace(/\.[a-z]+$/i, "").toLowerCase().replace(/[^a-z0-9]+/g, "_").replace(/^_|_$/g, "") || "asset";
  const cols = ohlc ? [close] : rest;
  const label = ohlc ? [asset] : cols.map((i) => (lower[i] === "cash_rate" ? "cash_rate" : names[i].toLowerCase().replace(/[^a-z0-9_]+/g, "_")));
  const isRate = label.map((l) => l === "cash_rate" || l.startsWith("financing_"));
  const out = new Map<string, string[]>();
  let bad = 0;
  for (const r of rows.slice(1)) {
    const c = cells(r);
    const d = isoDate(c[di] ?? "");
    if (!d) {
      bad++;
      continue;
    }
    out.set(d, cols.map((i, k) => {
      const v = num(c[i] ?? "");
      // A price of 0 is a gap; a rate of 0 is a rate.
      return Number.isFinite(v) && (v !== 0 || isRate[k]) ? String(v) : "";
    }));
  }
  if (rows.length - 1 - bad > out.size * 1.5)
    throw new Error("This file has several rows per day (hourly or minute bars). Only daily closes can be tested so far: export daily prices.");
  if (!out.size) throw new Error(`No dates found in the column "${names[di]}" (expected e.g. 2024-01-31 or 31.01.2024).`);
  if (bad > rows.length / 2) throw new Error(`Most rows have no date I can read in the column "${names[di]}".`);
  return [["date", ...label].join(","), ...[...out].sort((a, b) => (a[0] < b[0] ? -1 : 1)).map(([d, v]) => [d, ...v].join(","))].join("\n");
}

/** Börse Frankfurt's price history download (`;`, German decimals, Datum and Schlusskurs among volume columns): its close as one asset named after the file. */
export function parseBoerseFrankfurt(text: string, name: string): string {
  const rows = text.replace(/^﻿/, "").trim().split(/\r?\n/);
  const head = rows[0].split(";").map((c) => c.trim().replace(/^"|"$/g, "").toLowerCase());
  const d = head.indexOf("datum");
  const c = head.findIndex((h) => ["schlusskurs", "schluss", "schlusspreis", "letzter"].includes(h));
  if (d < 0 || c < 0) throw new Error("Not a Börse Frankfurt price history: expected the columns Datum and Schlusskurs, separated by ;.");
  return normalizePrices(["Datum;Schlusskurs", ...rows.slice(1).map((r) => { const x = r.split(";"); return `${x[d] ?? ""};${x[c] ?? ""}`; })].join("\n"), name);
}

/**
 * A Kenneth French data library file (percent returns per day YYYYMMDD or
 * month YYYYMM, text around the tables): the first table as price indices
 * from 100 (-99.99 = missing). A factor file gives the market as Mkt-RF + RF
 * and RF as the cash rate (simple annual: x 252 a day, x 12 a month); its
 * long-short factors are not investable and are left out.
 */
export function parseKenFrench(text: string): string {
  const lines = text.replace(/^﻿/, "").split(/\r?\n/);
  const row = /^\s*(\d{8}|\d{6})\s*,/;
  const h = lines.findIndex((l, i) => /^\s*,/.test(l) && row.test(lines[i + 1] ?? ""));
  if (h < 0) throw new Error("Not a Ken French data file: no table of YYYYMMDD or YYYYMM rows found.");
  const names = lines[h].split(",").slice(1).map((n) => n.trim());
  const body: string[][] = [];
  for (const l of lines.slice(h + 1)) {
    if (!row.test(l)) break;
    body.push(l.split(",").map((c) => c.trim()));
  }
  const daily = body[0][0].length === 8;
  const iso = (k: string) => {
    if (daily) return `${k.slice(0, 4)}-${k.slice(4, 6)}-${k.slice(6)}`;
    const end = new Date(Date.UTC(Number(k.slice(0, 4)), Number(k.slice(4)), 0));
    return end.toISOString().slice(0, 10);
  };
  const ret = (v: string | undefined) => (v === undefined || v === "" || Number(v) <= -99.99 ? null : Number(v) / 100);
  const mkt = names.indexOf("Mkt-RF");
  const rf = names.indexOf("RF");
  const factors = mkt >= 0 && rf >= 0;
  const cols: { name: string; r: (c: string[]) => number | null }[] = factors
    ? [{ name: "mkt", r: (c) => { const [a, b] = [ret(c[mkt + 1]), ret(c[rf + 1])]; return a === null || b === null ? null : a + b; } }]
    : names.map((n, i) => ({ name: n.toLowerCase().replace(/[^a-z0-9]+/g, "_").replace(/^_|_$/g, ""), r: (c) => ret(c[i + 1]) }));
  const level: (number | null)[] = cols.map(() => null);
  const out = [["date", ...cols.map((c) => c.name), ...(factors ? ["cash_rate"] : [])].join(",")];
  const round = (x: number) => String(Number(x.toPrecision(12)));
  for (const c of body) {
    const cells = cols.map((col, j) => {
      const r = col.r(c);
      if (r === null) return "";
      level[j] = (level[j] ?? 100) * (1 + r);
      return round(level[j]!);
    });
    const rate = factors ? [ret(c[rf + 1]) === null ? "" : round(ret(c[rf + 1])! * (daily ? 252 : 12))] : [];
    out.push([iso(c[0]), ...cells, ...rate].join(","));
  }
  return out.join("\n");
}

/** Any price file the Data panel takes: a Ken French table, a Börse Frankfurt history, or what `normalizePrices` reads. */
export function readPriceFile(text: string, name: string): string {
  if (/^\s*,.*\r?\n\s*\d{6}(\d{2})?\s*,/m.test(text)) return parseKenFrench(text);
  const head = text.replace(/^﻿/, "").split(/\r?\n/, 1)[0].toLowerCase();
  if (head.includes(";") && /(^|;)"?datum"?;/.test(head) && /;"?(schlusskurs|schluss|schlusspreis|letzter)"?(;|$)/.test(head) && /tageshoch|umsatz/.test(head))
    return parseBoerseFrankfurt(text, name);
  return normalizePrices(text, name);
}
