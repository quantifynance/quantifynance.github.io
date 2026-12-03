# Roadmap: every case someone would want to compute

Goal: a private saver, a retiree, a financial planner, a fund manager and a
day trader can each compute their case. Status:
**web** = usable in the browser, **core** = in Rust but not exposed via
wasm/web, **missing** = neither.

## Capabilities

| Area | Capability | Status |
|---|---|---|
| Engine | Daily bars, multi-asset, bands/calendar rebalancing, order fees, cost bps | web |
| Engine | Savings plan (DCA), withdrawals, changes over time | core (`SimConfig.contributions`, `Plan.monthly_savings`, `savings_changes`) |
| Engine | Credit line, margin call, crash credit, leverage rule | core |
| Engine | Leverage above 1 as weights, short selling | missing (weights must be 0..1; leverage only via credit) |
| Engine | Intraday bars (minutes/hours), limit/stop orders, slippage model | missing (`Date` has no time) |
| Engine | Several currencies in one portfolio (FX per asset, tax in EUR) | missing (one currency per series; USD mode treats amounts as EUR for tax) |
| Engine | Derivatives: options, futures, certificates/knock-outs | missing |
| Strategies | Static, trend, dual momentum, cross-sectional, inverse vol, risk parity, vol target, trees, GP | web (trees, GP), core (families, TPE) |
| Strategies | Mean-variance, Black-Litterman, minimum variance, max diversification | missing |
| Planning | Monte Carlo plans: accumulation, switch to withdrawal, income goal with inflation, scenarios (bootstrap, rolling) | web (Plan tab; historical, neutral, rolling; target scenarios via the agent) |
| Planning | Statutory pension from an age with Rentenanpassung; from Entgeltpunkte (Abschlag, KV/PV, Besteuerungsanteil, Grundtarif) or its known net amount | web (`Profile.pension`, `core/src/pension.rs`; golden `run_pension` for the old form) |
| Planning | Highest sustainable withdrawal at a confidence | web (`sustainable_withdrawal`, golden) |
| Planning | Survival probability to age X, median depletion age | web (`plan::survival`, golden in `run_pension`) |
| Planning | Notgroschen, salary until a month then spending less pension, a home (wealth, sale), spending inflated from today | web (`Plan.reserve`, `Profile.salary`, `Profile.home`) |
| Planning | Life plan: phases on a timeline (date, capital or event), each a mix, today's weights or a saved strategy, at once / gradual / via new money | web (Plan tab, `Plan.phases`, engine stages, strategy library) |
| Planning | Goals (earliest income or amount, wealth at a quantile, highest withdrawal) and a search over open plan numbers, checked on fresh futures | web (`plan_search.rs`, TPE, `search_plan`) |
| Planning | Parametric scenarios (μ, σ), a historical crash at a bad moment, historical windows with wraparound | web (Plan tab: `Scenario::Parametric`, `crisis` in the plan spec); wraparound windows in core (`synthetic.rs`, test bench) |
| Planning | Depot → plan comparison (keep + harvest, switch now, gradual, via contributions), `optimize_mix` | core |
| Tax DE | Abgeltungsteuer, Soli, loss pots, Teilfreistellung, Vorabpauschale, § 23 private sales, FIFO lots, allowance | web (fixed defaults) |
| Tax DE | Church tax with § 32d | core (golden `church_tax_9`); not in web |
| Tax DE | Settings in the web: church tax, personal rate, joint allowance, harvesting | missing |
| Tax DE | Günstigerprüfung, real-estate funds (60/80 %), health insurance on capital income for voluntarily insured retirees | missing |
| Tax | No-tax mode and flat custom rate | web |
| Tax | Other countries (AT, CH), corporate (KSt + GewSt) | missing |
| Analysis | CAGR, Sharpe, Sortino, MaxDD, Calmar, IRR, deflated Sharpe | web |
| Analysis | Volatility, worst/best 12 months, calendar-year returns, rolling N-year returns, drawdown, time in market, vs buy-and-hold, fan of bootstrapped futures (P10..P90) | web (rolling volatility too) |
| Analysis | Benchmark-relative: beta, alpha, tracking error, information ratio; VaR/CVaR; factor exposure | web (factor exposure missing) |
| Robustness | Test bench for every rule: automatic holdout, walk-forward periods, every start date, bootstrap, crises from the data, synthetic (Student-t, regimes, stagnation, wraparound), sensitivity (±10 %, one bar late, costs x2), deflated Sharpe; search over a training set with a chosen aggregate; PBO (CSCV), Hansen SPA; combinatorial purged cross-validation of the search ("Test the search itself"); searches per holdout counted in the deflated Sharpe | web |
| Robustness | Price noise, trade-order reshuffle | missing (overlap with the bootstrap; left out on purpose) |
| Data | Crypto (Binance, Coinbase), ECB/NY Fed rates, user CSV | web |
| Data | ETFs/stocks by ISIN (Börse Frankfurt download), Ken French | web: parsers for the downloads; the user's agent may fetch and call `load_series`; Börse Frankfurt format unverified |
| Data | Derived assets: leverage from a 1x index + financing rate (1.5–3x, EUR/USD levered, gap fitted on the real ETF, spliced) | web |
| Data | Leverage: inverse (−1x, −2x), monthly reset, certificates/knock-outs; bond total return from yields | missing |
| Depot | TR and generic import, lots, tax if sold, tax check | web |
| Workflow | Save/load strategies, runs, layouts; compare runs | missing |
| Workflow | Agent link (bridge, Connect Agent, jobs for long calls, `see_page`, depot switch) | web (Firefox by hand against the deploy untried) |

## What each user needs

- **Private saver:** savings plan in the backtest, plans in the web, tax
  settings, ISIN data. Almost all in core.
- **Retiree:** withdrawal plans, pension, highest sustainable withdrawal,
  survival to age X, Günstigerprüfung, health insurance on capital income.
- **Financial planner / family:** joint allowance, several depots
  (spouses, children), goals over time, plan comparison, saved scenarios.
- **Fund manager:** shorting and gross leverage, portfolio optimisation
  methods, benchmark-relative and risk metrics, multi-currency, no-tax or
  corporate tax mode, rolling-window robustness.
- **Day trader:** intraday bars and engine, order types, slippage, short
  selling, per-trade fees; tax on Termingeschäfte.
- **Crypto trader:** § 23 holding periods (present), staking income
  (§ 22 Nr. 3), per-wallet FIFO.

## Next

1. Save/load work, parametric and wraparound scenarios in the Plan tab,
   income before retirement besides the pension, tax extras (Günstigerprüfung,
   joint allowance, health insurance on capital income).
2. Fund manager: shorting and gross leverage, optimisation methods,
   multi-currency, corporate tax.
3. Day trader: intraday engine (time in `Date`, order types, slippage).
4. Derivatives and other countries' tax, if there is demand.
