# Market data sources

Quantifynance ships no market data. After one consent, the user's browser
fetches prices straight from the provider and keeps them as files (a folder
the user picks, or browser storage); anything else the user brings as a CSV.
Pair choice: Coinbase first (EUR/USD books from 2015), then Binance; USDT
and USDC count as USD. Researched on 2026-11-13; not legal advice. Terms change: re-check a
source before adding it or when its terms page changes.

Why: almost no source allows redistribution. Others who ship data
(Portfolio Visualizer: Morningstar, Commodity Systems Inc., EOD Historical
Data) pay for licences. Portfolio Performance (open source) ships none:
the user sets up a quote source per security and the program fetches it
locally. Quantifynance follows that model.

## Fetched by the browser (CORS open, keyless)

| Source | Data | Terms (binding the user) |
|---|---|---|
| Binance (`data-api.binance.vision`) | all spot pairs, daily klines; EUR pairs from 2020-01-03, USDT from 2017-08 | [Vision Dataset Terms](https://github.com/binance/binance-public-data/blob/master/TERMS_AND_CONDITIONS.md): CC BY-NC-SA 4.0, non-commercial (§4.1), attribution "Binance Vision" (§4.5), no implied endorsement (§8.2) |
| Coinbase Exchange | all products, daily candles; BTC-EUR from 2015-04, BTC-USD from 2015-07 | [Market data terms](https://www.coinbase.com/legal/market_data): personal or research use; showing it to third parties needs written consent |
| ECB Data Portal | EUR/USD reference rate since 1999, deposit facility rate | [Reuse](https://www.ecb.europa.eu/services/using-our-site/disclaimer/html/index.en.html): free, cite the ECB, state changes |
| New York Fed | effective federal funds rate since 2000-07 (USD cash rate) | [Terms of use](https://www.newyorkfed.org/terms-of-use) |

Also open but not wired up: Kraken (API gives only the last 720 days),
Bundesbank SDMX API, Alpha Vantage with the user's own key (personal-use
licence, `.DEX` for Xetra, 25 calls/day; the full daily history may need a
paid plan; unchecked).

## Not fetchable by the browser

- Ken French data library (Developed/Europe/EM/US market returns): no CORS
  and no licence text, only a copyright line. The user downloads the ZIP;
  later the agent link or a local helper.
- Börse Frankfurt price history (any ISIN): free for private use
  (live.deutsche-boerse.com/disclaimer, "Download Price History"); the user
  downloads it.
- Yahoo: terms 2(d)(ix) forbid "access or collect data … using any automated
  means", whoever triggers it. Quantifynance does not offer it; a user's own
  agent or tool is the user's choice.

## Ruled out for shipping or fetching

MSCI, S&P DJI, STOXX, FTSE Russell (no redistribution), Stooq (5.3), FRED
for third-party series, LBMA gold (removed at IBA's request, 2025), the free
tiers of Twelve Data, FMP (forbids use in public tools even with the user's
key), EODHD (no CORS), Finnhub, Massive/Polygon, Tiingo (US only); justETF,
onvista, ariva, finanzen.net (no automated access); Tradegate, L&S, gettex
(no reuse without consent); CoinGecko and CoinMarketCap free plans (no
storing or standalone redistribution, about 1 year of history), CoinDesk
Data (free tier ended 2026-05-21).

## Possible later

- Tradegate BSX delayed data: Deutsche Börse MDDA price list 16_1 (from
  2026-08-01) lists the distribution licence at "no charge until further
  notice", onward dissemination within open user groups. Needs a contract.
- MiFIR Art. 13 / ESMA Q&A: venues may not restrict free redistribution of
  data delayed by 15 minutes; historic data excluded.
