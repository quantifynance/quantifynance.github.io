# Quantifynance

Test your own investment strategies after tax, in your browser, alone or with your own AI agent.

**Open it: https://quantifynance.github.io** · [What it is and is not](https://quantifynance.github.io/about.html)

- **Your prices, your rule.** Load daily prices as CSV (or let your agent fetch them), build a rule
  from building blocks (trend, momentum, risk parity, fixed mixes, …) or let a search fill parts of
  it, and see what it would have done: before and after tax, against buy and hold, on held-out
  years, on resampled histories.
- **Tax.** German private-investor tax (Abgeltungsteuer, Teilfreistellung, Vorabpauschale, loss
  pots, allowance) by default, or no tax, or a flat rate.
- **Plans.** Savings, withdrawals, a pension and phases into the future, as a fan of outcomes.
- **Your agent.** Claude Code, Codex or any agent that can run `curl` drives the app through a small
  relay on your own computer (`web/public/bridge.py`, Python standard library, 127.0.0.1 only).
  It lays out its findings on a canvas; the contract is in [`web/public/canvas.md`](web/public/canvas.md).
- **Your data stays in your browser.** No account, no server of ours, no tracking. Quantifynance
  ships no market data; only the synthetic demo is built in. Provider fetches are opt-in and go
  straight from your browser to the provider.

Not investment or tax advice. It never recommends a security or a strategy; every result is a model
of the inputs you gave it.

## Build and run locally

Needs Rust (with the `wasm32-unknown-unknown` target), wasm-pack
and Node 24.

```sh
cd web
npm ci
npm run wasm      # compiles the Rust core to web/src/wasm
npm run dev       # http://localhost:5173
```

Checks: `cargo test`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check` at the root;
`npx tsc --noEmit`, `npx vitest run`, `npx playwright test` in `web/`.

## Layout

- `crates/core`: tax ledger, simulation engine (credit line, income phase), metrics, strategies,
  bootstrap, holdings replay and forward plans (Rust, no I/O)
- `crates/import`: broker CSV import (Trade Republic, generic) and the securities table
- `crates/search`: TPE sampler, rule search with walk-forward, mix optimiser
- `crates/wasm`: the browser API over the crates
- `golden/`: reference cases (synthetic inputs) the Rust core is checked against
- `web/`: React app, Web Workers running the wasm core, the agent relay and the canvas

## Licence

AGPL-3.0-only, see [LICENSE](LICENSE). © Quantifynance contributors.
