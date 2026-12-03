//! WebAssembly exports for the web app: thin shells over `api` (JSON
//! strings in and out, errors as JS exceptions). One `Data` per worker; the
//! tab holds the `Gp` state and splits `pending()` across workers.

pub mod api;

use std::ops::Range;

use wasm_bindgen::prelude::*;

use quantifynance_core::engine::Market;
use quantifynance_import::series::parse_series;
use quantifynance_search::gp::GpState;
use quantifynance_search::plan_search::PlanSearch as SearchState;

fn js(e: String) -> JsError {
    JsError::new(&e)
}

/// Price series loaded from the series CSV, and the GP evaluation context
/// of the run last seen (rebuilt when the spec changes).
#[wasm_bindgen]
pub struct Data {
    market: Market,
    gp: Option<(String, api::GpEval)>,
    plan: Option<(String, api::PlanSetup)>,
}

#[wasm_bindgen]
impl Data {
    #[wasm_bindgen(constructor)]
    pub fn new(csv: &str) -> Result<Data, JsError> {
        Ok(Data {
            market: parse_series(csv).map_err(js)?,
            gp: None,
            plan: None,
        })
    }

    pub fn set_signals(&mut self, map: &str) -> Result<(), JsError> {
        self.gp = None;
        api::set_signals(&mut self.market, map).map_err(js)
    }

    pub fn info(&self) -> String {
        api::info(&self.market)
    }

    pub fn check(&self, strategy: &str) -> Result<(), JsError> {
        api::check(&self.market, strategy).map_err(js)
    }

    pub fn backtest(&self, strategy: &str, run: &str) -> Result<String, JsError> {
        api::backtest(&self.market, strategy, run).map_err(js)
    }

    pub fn evaluate(&self, strategy: &str, run: &str, spec: &str) -> Result<String, JsError> {
        api::evaluate(&self.market, strategy, run, spec).map_err(js)
    }

    pub fn gp_evaluate(&mut self, spec: &str, strategies: &str) -> Result<String, JsError> {
        if self.gp.as_ref().is_none_or(|(s, _)| s != spec) {
            self.gp = Some((
                spec.to_string(),
                api::GpEval::new(&self.market, spec).map_err(js)?,
            ));
        }
        self.gp.as_mut().unwrap().1.evaluate(strategies).map_err(js)
    }

    /// The training set's member names and resampled count for a GP spec.
    pub fn gp_training(&self, spec: &str) -> Result<String, JsError> {
        api::gp_training(&self.market, spec).map_err(js)
    }

    /// First holdout date of the run's window.
    pub fn holdout(&self, run: &str, spec: &str) -> Result<String, JsError> {
        api::holdout(&self.market, run, spec).map_err(js)
    }

    pub fn bench(&self, strategy: &str, run: &str, spec: &str) -> Result<String, JsError> {
        api::bench(&self.market, strategy, run, spec).map_err(js)
    }

    pub fn gp_cpcv_split(&self, spec: &str, cpcv: &str, only: usize) -> Result<String, JsError> {
        api::gp_cpcv_split(&self.market, spec, cpcv, only).map_err(js)
    }

    pub fn gp_cpcv_paths(
        &self,
        spec: &str,
        cpcv: &str,
        splits: &str,
        extra: &str,
    ) -> Result<String, JsError> {
        api::gp_cpcv_paths(&self.market, spec, cpcv, splits, extra).map_err(js)
    }

    /// The setup of `spec` holding the prices of paths `range` (kept while
    /// the spec and range stay).
    fn plan(&mut self, spec: &str, range: Range<usize>) -> Result<&api::PlanSetup, JsError> {
        if self
            .plan
            .as_ref()
            .is_none_or(|(s, p)| s != spec || !p.holds(range.start, range.end))
        {
            self.plan = Some((
                spec.to_string(),
                api::PlanSetup::new(&self.market, spec, range).map_err(js)?,
            ));
        }
        Ok(&self.plan.as_ref().unwrap().1)
    }

    /// The futures of a plan spec: start value, paths, dates (from any
    /// setup of the spec; without one, no path is built).
    pub fn plan_futures(&mut self, spec: &str) -> Result<String, JsError> {
        match &self.plan {
            Some((s, p)) if s == spec => Ok(p.info()),
            _ => Ok(self.plan(spec, 0..0)?.info()),
        }
    }

    /// Rows of `plans` on paths from..to of the spec's futures.
    pub fn run_plans(
        &mut self,
        spec: &str,
        plans: &str,
        opts: &str,
        from: usize,
        to: usize,
    ) -> Result<String, JsError> {
        self.plan(spec, from..to)?
            .run(plans, opts, from, to)
            .map_err(js)
    }
}

#[wasm_bindgen]
pub fn plan_summary(rows: &str, spec: &str) -> Result<String, JsError> {
    api::plan_summary(rows, spec).map_err(js)
}

/// The search over a plan's open numbers: `ask()` -> run the candidates on
/// the workers -> `tell(goal values)`.
#[wasm_bindgen]
pub struct PlanSearch {
    state: SearchState,
}

#[wasm_bindgen]
impl PlanSearch {
    #[wasm_bindgen(constructor)]
    pub fn new(open: &str, budget: usize, seed: u64) -> Result<PlanSearch, JsError> {
        Ok(PlanSearch {
            state: api::plan_search_new(open, budget, seed).map_err(js)?,
        })
    }

    pub fn ask(&mut self) -> String {
        api::plan_search_ask(&mut self.state)
    }

    pub fn tell(&mut self, values: &str) -> Result<(), JsError> {
        api::plan_search_tell(&mut self.state, values).map_err(js)
    }

    pub fn best(&self) -> String {
        api::plan_search_best(&self.state)
    }
}

#[wasm_bindgen]
pub fn plan_apply(plan: &str, open: &str, values: &str, start: &str) -> Result<String, JsError> {
    api::plan_apply(plan, open, values, start).map_err(js)
}

#[wasm_bindgen]
pub fn goal_value(
    goal: &str,
    rows: &str,
    plan: &str,
    age: f64,
    horizon: f64,
) -> Result<f64, JsError> {
    api::goal_value(goal, rows, plan, age, horizon).map_err(js)
}

/// The GP loop: `pending()` -> evaluate on workers -> `tell(fitness)`.
#[wasm_bindgen]
pub struct Gp {
    state: GpState,
}

#[wasm_bindgen]
impl Gp {
    #[wasm_bindgen(constructor)]
    pub fn new(spec: &str) -> Result<Gp, JsError> {
        Ok(Gp {
            state: api::gp_new(spec).map_err(js)?,
        })
    }

    pub fn pending(&self) -> String {
        api::gp_pending(&self.state)
    }

    pub fn tell(&mut self, fitness: &str) -> Result<String, JsError> {
        api::gp_tell(&mut self.state, fitness).map_err(js)
    }

    pub fn done(&self) -> bool {
        self.state.done()
    }

    pub fn result(&self, data: &Data, spec: &str) -> Result<String, JsError> {
        api::gp_result(&self.state, &data.market, spec).map_err(js)
    }

    pub fn regions(&self) -> String {
        api::gp_regions(&self.state)
    }

    pub fn locate(&self, strategy: &str) -> Result<String, JsError> {
        api::gp_locate(&self.state, strategy).map_err(js)
    }

    pub fn sweep(&self, strategy: &str, steps: usize) -> Result<String, JsError> {
        api::gp_sweep(&self.state, strategy, steps).map_err(js)
    }
}

#[wasm_bindgen]
pub fn depot_report(
    csv: &str,
    format: &str,
    as_of: &str,
    basiszins: &str,
    allowance: f64,
    tax_types: &str,
    prices: &str,
) -> Result<String, JsError> {
    api::depot_report(csv, format, as_of, basiszins, allowance, tax_types, prices).map_err(js)
}

#[wasm_bindgen]
pub fn leverage(input: &str) -> Result<String, JsError> {
    api::leverage(input).map_err(js)
}
