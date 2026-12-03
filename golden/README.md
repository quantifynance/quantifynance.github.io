# Reference cases

Synthetic inputs with their expected results. The Rust core is checked
against them in its tests; when a case and the code disagree, find out
which side is wrong.

Every file: `{"name", "description", "input", "expected"}`.
Money compares to 1e-6 EUR absolute, shares and prices to 1e-9 relative.
`inf` is written as the string `"inf"`; a missing value as `null`.
Numbers may be JSON integers; read them as f64. Dates are ISO strings
everywhere (also lot `bought` and trade `date`). Event and summary field
names match `tax.rs`; `vorab_events` carry
`tax`. `"inf"` may also appear inside per-asset lists. `total_tax` may be
`-0.0`. Engine `year_summaries` include years closed by the setup events,
not the liquidation copy.

## `tax/*.json` — TaxLedger

```jsonc
"input": {
  "assets": [{"name": "world", "teilfreistellung_rate": 0.3, "vorab": true,
              "private_sale": false, "stock": false}, ...],
  "basiszins": {"2023": 0.0255, ...},          // decimal
  "allowance": 1000.0,
  "personal_tax_rate": 0.4431,
  "policy": {"abgeltungsteuer_rate": 0.25, "soli_rate_on_tax": 0.055,
             "kirchensteuer_rate": 0.0, "vorabpauschale_factor": 0.7},
  "events": [                                   // applied in order
    {"op": "mark", "date": "2023-01-02", "prices": {"world": 100.0}},
    {"op": "buy", "asset": "world", "date": "...", "shares": 10, "price": 100, "fee": 1},
    {"op": "sell", "asset": "world", "date": "...", "shares": 4, "price": 120, "fee": 1},
    {"op": "interest", "date": "...", "amount": 50},
    {"op": "dividend", "asset": "world", "date": "...", "amount": 30},
    {"op": "split", "asset": "world", "factor": 2},
    {"op": "add_asset", "asset": {...same as in assets...}},
    {"op": "allowance_room"},                   // query, no state change
    {"op": "shares_for_taxable_gain", "asset": "world", "price": 130, "room": 500},
    {"op": "finish", "date": "..."}
  ]
},
"expected": {
  "results": [ ... ],     // one per event: the returned number (tax delta,
                          // room or shares); null for split/add_asset
  "sale_events": [...], "vorab_events": [...], "settlements": [...],
  "year_summaries": [...],                       // field names as in tax.rs,
                                                 // asset as its name
  "final": {"loss_carry", "stock_loss_carry", "private_loss_carry",
            "lots": {"world": [{"shares", "cost_ps", "vorab_ps", "bought"}]}}
}
```

## `engine/*.json` — simulate

```jsonc
"input": {
  "dates": ["2015-01-02", ...], "asset_keys": ["world", "bonds"],
  "prices": [[...N...], ...T...], "cash_rate": [...T...] | null,
  "start": 0, "end": null,
  "target_weights": [[...N...], ...T...],       // unlagged, full history
  "rebalance": {"threshold": 0.0, "band": 0.05 | null,
                "every": "monthly" | "quarterly" | "yearly" | null},
  "cost_bps": 8.0 | [...N...], "initial_capital": 100000.0,
  "contributions": [...T...] | null, "initial_shares": [...N...] | null,
  "order_fee": 0.0, "new_money": "target" | "underweight",
  "harvest_allowance": false,
  "band_up": null | number | "inf" | [...N...], "band_down": same,
  "tax": null | {"assets", "basiszins", "allowance", "personal_tax_rate",
                 "policy", "events"},  // the tax-case ledger; `events` set up
                                       // lots before the run (initial_shares)
  "credit": null | {"draw": [...T bool...], "repay": [...T bool...],
                    "fraction": 0.3, "ltv": number | [...N...],
                    "rate": number | [...T...]},
  "switch": null | {"required": [...T, null = not checked...],
                    "weights": [...N...], "withdraw": [...T...]}
},
"expected": {
  "equity": [...T...], "flows": [...T...], "tax_flows": [...T...],
  "trades": [{"date", "asset", "shares", "price", "fee"}, ...],
  "n_trades", "n_rebalances", "total_tax", "liquidation_value",
  "year_summaries": [...] | null,               // from the ledger after the run
  "net": {metrics}, "gross": {metrics},          // as in metrics/*.json
  "credit": {"debt", "interest_paid", "margin_calls",   // only with a credit
             "events": [{"date", "event": "draw" | "repay" | "margin call",
                         "loan"}]},
  "switch": {"date" | null, "value" | null, "tax",      // only with a switch
             "shortfall", "shortfall_date" | null}
}
```

## `metrics/*.json` — compute_all_metrics

```jsonc
"input": {"equity": [...T...], "dates": [...T...],
          "cash_rate": [...T...] | null, "flows": [...T...] | null},
"expected": {"cagr", "sharpe", "sortino", "max_drawdown", "calmar",
             "irr"}                             // null = NaN (no IRR root)
```
Metrics compare to 1e-9 (absolute near zero, else relative).

## `strategies/*.json` — allocation strategies

```jsonc
"input": {
  "market": {"dates", "asset_keys", "prices": [[...N...], ...T...],
             "signal_prices": null | [[..., null = NaN (not listed), ...]],
             "cash_rate": null | [...T...], "start": 0, "end": null},
  "strategy": "static" | "trend_filter" | "dual_momentum" | "cross_sectional"
            | "inverse_vol" | "risk_parity" | "vol_target_overlay",
  "params": {...},          // the Rust struct's fields (StaticMix, TrendFilter,
                            // DualMomentum, CrossSectional, RiskWeights,
                            // VolTarget); mixes as [[asset, weight], ...],
                            // fallback null = cash
  "weights": [[...]]        // vol_target_overlay only: the weights it scales
},
"expected": {"weights": [[...N...], ...T...]}
```
`"strategy": "equal_risk_contribution"` has `"input": {"cov": [[...]]}` and
`"expected": {"weights": [...]}` (500 iterations, tol 1e-12). Weights
compare to 1e-9 relative (1e-12 absolute near zero).

## `search/*.json` — rule search

`input.kind` selects the check. Families are
`{"kind": "static", "assets", "caps": [[asset, cap]], "cash"}`,
`{"kind": "trend", "assets", "risky", "fallback": null = cash, "caps"}` or
`{"kind": "risk_parity", "assets"}`; params `{"band", "invested",
"weights": [[asset, w]], "period", "lookback", "threshold"}` (those the
family uses). `tax` is a tax-case ledger spec without events; runs use
`cost_bps`, `order_fee` and otherwise the engine defaults.

- `normalise`: `{"raw", "caps": pairs, "total"}` -> `{"weights": pairs}` in
  the result's order (capped assets first).
- `evaluate`: `{"market", "family", "params", "tax", "cost_bps",
  "order_fee"}` -> `{"name", "weights" (T x N), "rebalance": {"threshold",
  "band", "every"}, "equity", "liquidation_value", "net": {metrics},
  "scores": [{"objective", "max_dd" | null, "value"}], "describe"}`.
- `deflated_sharpe`: `{"equity", "dates", "cash_rate" | null,
  "trial_sharpes" (null = NaN)}` -> `{"value" | null}`.
- `resample`: `{"market" (window start/end), "indices"}` (the stationary
  bootstrap indices drawn) -> the resampled market `{"dates",
  "prices", "signal_prices", "cash_rate", "start", "end"}`.
- `walk_forward`: the walk-forward with the search replaced by fixed
  `params` (every trial the same). `{"market", "family", "params", "folds":
  [[train_start, test_start, test_end]], "benchmarks": [{"name", "family",
  "params"}], "n_trials", "objective", "max_dd", "n_boot", "mean_block",
  "seed", "tax", "cost_bps", "order_fee", "boot_indices": [fold][boot][...]}`
  -> `{"rows": [{"fold", "train", "test", "params", "train_score",
  "deflated_sharpe", "n_trials", "<name>_cagr", "<name>_sharpe",
  "<name>_mdd" for "chosen" and each benchmark}]}`. The TPE search itself
  is not reproduced (checked by properties in `crates/search`).

## `import/*.json` — broker CSV and securities table (crate `import`)

```jsonc
"input": {"format": "trade_republic" | "generic" | "securities" | "tax_types",
          "text": "...CSV text...",            // as read from the file (BOM kept)
          "account": "JUNIOR"},                 // trade_republic only; default "DEFAULT"
"expected": {                                   // trade_republic / generic:
  "transactions": [{"date", "kind", "security", "name", "asset_class", "shares",
                    "price", "gross", "fee", "tax", "cash"}, ...],   // sorted
  "positions": [{"security", "name", "asset_class", "shares"}, ...],
  "securities": [{"security", "name", "asset_class", "tax_type", "proxy",
                  "yahoo", "note"}, ...],       // guess_securities
  "saved": "...CSV text..."                     // save_securities, exact text
}
// securities: {"securities": [...] (note "" if the file has none), "saved"}
// tax_types:  {"tax_types": {"equity_fund": {AssetType fields}, ...}}
// any format: {"error": "..."}: Rust must fail with a message containing it
```
Transaction `date` is the UTC booking day. Generic dates must be
`YYYY-MM-DD` (a time after it is ignored).

## `holdings/*.json` — replay (core `holdings.rs`)

```jsonc
"input": {
  "transactions": [...as above...],             // replayed up to as_of
  "assets": [{"name": "IE00B4L5Y983", "teilfreistellung_rate": 0.3, "vorab": true,
              "private_sale": false, "stock": false}, ...],  // securities table order
  "prices": {"IE00B4L5Y983": [["2023-01-02", 70.0], ...]},   // dated closes
  "basiszins": {"2023": 0.0255}, "as_of": "2024-12-31",
  "allowance": 1000.0, "personal_tax_rate": 0.4431
}
// or {"cash_book": {"cash", "as_of", "basiszins", "allowance"}}
"expected": {
  "as_of", "cash",
  "lots": [{"security", "bought", "shares", "cost_ps", "vorab_ps", "price",
            "value", "taxable_gain", "tax_free_from" | null}, ...],
  "positions": [{"security", "shares", "price", "value", "cost", "taxable_gain",
                 "tax_if_sold_now", "weight"}, ...],          // by value, descending
  "tax_check": [{"year", "broker", "ledger", "difference"}, ...],
  "prices_now": {"IE00B4L5Y983": 95.0, ...},
  "ledger": {"year", "loss_carry", "stock_loss_carry", "private_loss_carry",
             "sale_events", "vorab_events", "settlements", "year_summaries"}
}   // or {"error": "..."} as above
```
`weight` compares relative like shares and prices.

## `plans/*.json` — forward plans (`plan.rs`)

Synthetic
series under registry-key names; `input.kind` selects the check. Frames are
column-major: `{"dates", "columns", "data": [[...per column...]]}`, `null` =
no price. Books: `{"as_of", "cash", "tax": tax spec (ledger after its
events) | null, "cash_book": {"basiszins", "allowance"} | null,
"positions": [Position], "prices_now": {security: price}}`. Plan, IncomeGoal
(`capital`: a number or `[[date, value], ...]`, a step table), CrashCredit,
LeverageRule (`{"leverage": {...}}` as `rule`) and the futures spec are the
serde forms of the Rust types. Returns and shifts compare to 1e-15 absolute
(else 1e-9 relative), money to 1e-6, paths and history to 1e-9 relative.

```jsonc
// kind "universe" (universe_held, universe_cash): build_universe
"input": {"book", "securities": [{"security", "proxy", "tax_type"}],
          "new_assets", "sample_start" | null, "registry": {key: SourceMeta},
          "source_prices": frame (raw series), "own_prices": frame | null},
"expected": {"columns", "source", "dates", "returns": {source: [...]},
             "underlying": {base: [... null]}, "prices_now", "tax_types",
             "excluded"}
// Other cases name a universe case ("universe") and build it from its input;
// "book_cash" (optional) overrides the book's cash.
// kind "scenario": {"universe", "scenario", "bond_yields", "financing":
//   {leveraged source: {"dates", "rate"}} (synthetic), "periods" | null}
//   -> {"dates" (kept bars), "shift": {source: daily shift | null (unshifted)},
//       "targets" (neutral only)} | {"error": substring}
// kind "shift_for": {"cases": [{"r", "target", "bars_per_year"}]} -> {"shift"}
// kind "underlying": {"registry", "keys"} -> {"underlying": [[base | null, L]]}
// kind "futures": {"universe", "futures": FuturesSpec, "windows": [[index...]]
//   (the bootstrap draws, into the scenario returns) | null,
//   "rolling_step" | null}
//   -> {"dates", "month_starts", "shares0", "current_w", "start_value",
//       "cost_bps", "n_paths", "window_starts" | null, "sample",
//       "path_rows", "paths": [[row at each path_rows bar]], "history" (H x N),
//       "history_dates"} | {"error"}
// kind "run": futures input + {"plans": [[name, Plan]], "order_fee",
//   "hit_levels", "curves", "benchmark"}
//   -> {"start_value", "years", "rows": [{"path", "plan", "liquidation_value",
//       "paid_in", "tax_paid", "n_trades", "n_rebalances", "max_drawdown",
//       "credit": {"draws", "margin_calls", "interest_paid"} | null,
//       "income": {"years_to_switch", "switch_value", "switch_tax",
//                  "shortfall", "years_to_shortfall", "real_end_value"} | null,
//       "curve" | null, "years_to": [per hit level, null = never]}],
//       "summary": [PlanSummary]}           // summarise(rows, benchmark)
// kind "crash_signals": {"dates", "columns", "prices" (T x N),
//   "variants": [{"credit": CrashCredit, "start"}]}
//   -> {"signals": [{"draw": [bars], "repay": [bars]}]}
// kind "leverage_rule": {"dates", "columns", "prices", "rules"}
//   -> {"weights": [[[bar, row], ...] where the row changes]}
// kind "summarise": {"rows", "start_value", "years", "benchmark"} -> {"summary"}
//   PlanSummary: {"plan", "wealth_p5", "wealth_p50", "wealth_p95", "cagr_p50",
//   "max_dd_p50", "max_dd_p5", "tax_paid_p50", "trades_p50",
//   "vs_benchmark": {"p_better", "median_gain"} | null}; sorted by plan
// kind "certainty_equivalent": {"wealth": [[...]], "gammas"} -> {"ce": [[...]]}
```

## `leverage/*.json` — daily-reset leverage (`leverage::project`)

Synthetic calendar-day frames. `rate` is the implied financing (2 x the
1x return minus the 2x return) times the year's days, 0 on the first bar;
`eur_per_usd` the EUR over the USD index (USD levers), else `null`. The
TER is `spec.ter + spec.gap`. Prices compare to 1e-9 relative, and 0 (wiped
out) must match exactly.

```jsonc
"input": {"dates", "index": [...], "rate": [...], "eur_per_usd": [...] | null,
          "spec": {"factor", "currency": "eur" | "usd", "ter", "gap"}},
"expected": {"prices": [...]}            // from 100 on the first bar, in EUR
```
