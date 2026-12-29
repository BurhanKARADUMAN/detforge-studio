//! Optimization & UQ jobs: `POST /api/opt` request validation and the job runner.
//!
//! Three modes on top of `df-opt`:
//! - `bayes`: LHS initial design + GP (Matérn-5/2) surrogate, per-iteration acquisition
//!   maximization (EI / UCB / POI), convergence curve of the best-so-far objective.
//! - `uq`: sample two independent matrices `A`/`B` mapped to the benchmark bounds
//!   (MCM / LHS / Sobol, optional Gaussian-copula correlated inputs), compute true
//!   variance-based Sobol indices via Saltelli (2010) / Jansen (1999) (`sobol_first`,
//!   `sobol_total`), 68/95 % confidence intervals, and the deprecated legacy
//!   single-matrix frozen-mean ratio (`mean_fix_ratio`).
//! - `pareto`: LHS candidates through the bi-objective ZDT1 test problem, Pareto front.
//!
//! All failures are plain `String` errors; nothing here panics.

use df_opt::{
    branin, confidence_intervals, hartmann6, ishigami, mean_fix_ratio, pareto_front,
    sample_correlated, sample_inputs, sample_lhs, sobol_indices_saltelli, zdt1,
    ExpectedImprovement, GaussianProcess, Matérn5_2, ProbabilityOfImprovement, Sampling,
    UpperConfidenceBound,
};
use df_orchestrator::{RunHooks, StageRecord, StageStatus};
use serde_json::{json, Value};
use std::time::Instant;

/// Logical stages reported through `RunHooks` (drives the UI progress display).
pub const OPT_STAGES: [&str; 3] = ["opt_setup", "opt_evaluate", "opt_finalize"];
/// Error string used when a cancel hook stops the runner.
pub const OPT_CANCELLED: &str = "opt job cancelled";

const MAX_N_INIT: usize = 256;
const MAX_N_ITER: usize = 256;
const MIN_N_INIT: usize = 2;
const MAX_N_SAMPLES: usize = 8192;
const MIN_N_SAMPLES: usize = 8;
const MAX_SAMPLES_OUT: usize = 256;
const MAX_PARETO_DIM: usize = 8;

/// A parsed `/api/opt` request: what the job queue stores until the worker runs it.
#[derive(Debug, Clone, PartialEq)]
pub struct OptRequest {
    /// `bayes` | `uq` | `pareto`
    pub mode: String,
    /// `branin` | `hartmann6` | `ishigami` (ignored by `pareto`)
    pub benchmark: String,
    pub seed: u64,
    /// One `[lo, hi]` pair per dimension; defaults per benchmark when omitted.
    pub bounds: Vec<[f64; 2]>,
    /// Initial design size (bayes).
    pub n_init: usize,
    /// GP iterations (bayes).
    pub n_iter: usize,
    /// Number of sampled points (uq) / candidates (pareto).
    pub n_samples: usize,
    /// `mcm` | `lhs` | `sobol` (uq)
    pub sampling: String,
    /// `ei` | `ucb` | `poi` (bayes)
    pub acquisition: String,
    /// Input correlation for `uq` (`sample_correlated`), in `[0, 1)`.
    pub rho: f64,
}

fn default_bounds(benchmark: &str) -> Result<Vec<[f64; 2]>, String> {
    let pi = std::f64::consts::PI;
    Ok(match benchmark {
        "branin" => vec![[-5.0, 10.0], [0.0, 15.0]],
        "hartmann6" => vec![[0.0, 1.0]; 6],
        "ishigami" => vec![[-pi, pi]; 3],
        other => {
            return Err(format!(
                "Unknown benchmark '{other}': expected branin, hartmann6 or ishigami"
            ))
        }
    })
}

fn benchmark_dim(benchmark: &str) -> usize {
    match benchmark {
        "branin" => 2,
        "hartmann6" => 6,
        "ishigami" => 3,
        _ => 0,
    }
}

fn benchmark_fn(benchmark: &str) -> Result<fn(&[f64]) -> f64, String> {
    Ok(match benchmark {
        "branin" => branin,
        "hartmann6" => hartmann6,
        "ishigami" => ishigami,
        other => {
            return Err(format!(
                "Unknown benchmark '{other}': expected branin, hartmann6 or ishigami"
            ))
        }
    })
}

fn get_str(obj: &serde_json::Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("'{key}' must be a string")),
    }
}

fn get_u64(obj: &serde_json::Map<String, Value>, key: &str) -> Result<Option<u64>, String> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .map(Some)
            .ok_or_else(|| format!("'{key}' must be a non-negative integer")),
    }
}

fn get_usize(
    obj: &serde_json::Map<String, Value>,
    key: &str,
    lo: usize,
    hi: usize,
) -> Result<Option<usize>, String> {
    match get_u64(obj, key)? {
        None => Ok(None),
        Some(v) if (v as usize) >= lo && (v as usize) <= hi => Ok(Some(v as usize)),
        Some(_) => Err(format!("'{key}' must be in [{lo}, {hi}]")),
    }
}

fn get_f64(obj: &serde_json::Map<String, Value>, key: &str) -> Result<Option<f64>, String> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_f64()
            .filter(|x| x.is_finite())
            .map(Some)
            .ok_or_else(|| format!("'{key}' must be a finite number")),
    }
}

/// Parses and validates an `/api/opt` body. Cheap checks only; the study itself is not run.
pub fn parse_opt_request(body: &[u8]) -> Result<OptRequest, String> {
    let v: Value =
        serde_json::from_slice(body).map_err(|e| format!("Invalid /api/opt JSON: {e}"))?;
    let obj = v
        .as_object()
        .ok_or_else(|| "'body' must be a JSON object".to_string())?;

    let mode = get_str(obj, "mode")?.unwrap_or_else(|| "bayes".to_string());
    if !matches!(mode.as_str(), "bayes" | "uq" | "pareto") {
        return Err("mode must be bayes, uq or pareto".to_string());
    }
    let benchmark = if mode == "pareto" {
        String::from("zdt1")
    } else {
        get_str(obj, "benchmark")?.unwrap_or_else(|| "branin".to_string())
    };
    if mode != "pareto" {
        benchmark_dim(&benchmark); // validates the name via benchmark_dim/fn defaults
    }
    let seed = get_u64(obj, "seed")?.unwrap_or(12345);

    // Bounds: optional. For bayes/uq the dimension must match the benchmark; for pareto
    // only the count matters (ZDT1 is defined on [0,1]^n and ignores the bound values).
    let mut bounds: Option<Vec<[f64; 2]>> = None;
    match obj.get("bounds") {
        None | Some(Value::Null) => {}
        Some(Value::Array(arr)) => {
            if arr.is_empty() {
                bounds = None;
            } else {
                let mut rows = Vec::with_capacity(arr.len());
                for (i, row) in arr.iter().enumerate() {
                    let pair = row
                        .as_array()
                        .filter(|p| p.len() == 2)
                        .ok_or_else(|| format!("bounds[{i}] must be [lo, hi]"))?;
                    let lo = pair[0]
                        .as_f64()
                        .filter(|x| x.is_finite())
                        .ok_or_else(|| format!("bounds[{i}][0] must be a finite number"))?;
                    let hi = pair[1]
                        .as_f64()
                        .filter(|x| x.is_finite())
                        .ok_or_else(|| format!("bounds[{i}][1] must be a finite number"))?;
                    if lo >= hi {
                        return Err(format!("bounds[{i}] requires lo < hi"));
                    }
                    rows.push([lo, hi]);
                }
                if mode == "pareto" && rows.len() > MAX_PARETO_DIM {
                    return Err(format!(
                        "pareto mode is limited to {MAX_PARETO_DIM} dimensions"
                    ));
                }
                bounds = Some(rows);
            }
        }
        Some(_) => return Err("'bounds' must be an array of [lo, hi] pairs".to_string()),
    }
    let bounds = match bounds {
        Some(b) if mode != "pareto" => {
            let want = benchmark_dim(&benchmark);
            if want == 0 {
                return Err("unknown benchmark".to_string());
            }
            if b.len() != want {
                return Err(format!(
                    "'{benchmark}' needs {want} bounds entries, got {}",
                    b.len()
                ));
            }
            b
        }
        Some(b) => b, // pareto: count only
        None if mode == "pareto" => vec![[0.0, 1.0]; 2],
        None => default_bounds(&benchmark)?,
    };

    let n_init = get_usize(obj, "n_init", MIN_N_INIT, MAX_N_INIT)?.unwrap_or(8);
    let n_iter = get_usize(obj, "n_iter", 0, MAX_N_ITER)?.unwrap_or(24);
    let n_samples = get_usize(obj, "n_samples", MIN_N_SAMPLES, MAX_N_SAMPLES)?
        .unwrap_or(if mode == "pareto" { 64 } else { 256 });

    let sampling = if mode == "uq" {
        get_str(obj, "sampling")?.unwrap_or_else(|| "lhs".to_string())
    } else {
        String::from("lhs")
    };
    if mode == "uq" && !matches!(sampling.as_str(), "mcm" | "lhs" | "sobol") {
        return Err("sampling must be mcm, lhs or sobol".to_string());
    }
    let acquisition = if mode == "bayes" {
        get_str(obj, "acquisition")?.unwrap_or_else(|| "ei".to_string())
    } else {
        String::from("ei")
    };
    if mode == "bayes" && !matches!(acquisition.as_str(), "ei" | "ucb" | "poi") {
        return Err("acquisition must be ei, ucb or poi".to_string());
    }
    let rho = if mode == "uq" {
        get_f64(obj, "rho")?.unwrap_or(0.0)
    } else {
        0.0
    };
    if mode == "uq" && !(rho.is_finite() && (0.0..1.0).contains(&rho)) {
        return Err("rho must be in [0, 1)".to_string());
    }

    Ok(OptRequest {
        mode,
        benchmark,
        seed,
        bounds,
        n_init,
        n_iter,
        n_samples,
        sampling,
        acquisition,
        rho,
    })
}

/// Evenly spaced indices, at most `cap` of them, always including the last one.
fn downsample_indices(len: usize, cap: usize) -> Vec<usize> {
    if len <= cap || cap == 0 {
        return (0..len).collect();
    }
    let mut out = Vec::with_capacity(cap);
    for k in 0..cap {
        out.push(k * (len - 1) / (cap - 1));
    }
    out.dedup();
    out
}

fn stage_rec(stage: &str, key: &str, t0: Instant) -> StageRecord {
    StageRecord {
        stage: stage.to_string(),
        cache_key: key.to_string(),
        status: StageStatus::Computed,
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
    }
}

/// Maps unit-cube coordinates to the requested bounds and evaluates the benchmark.
fn eval_at(f: fn(&[f64]) -> f64, bounds: &[[f64; 2]], u: &[f64]) -> f64 {
    let x: Vec<f64> = u
        .iter()
        .enumerate()
        .map(|(i, &ui)| bounds[i][0] + ui * (bounds[i][1] - bounds[i][0]))
        .collect();
    f(&x)
}

fn run_bayes(req: &OptRequest, hooks: &mut dyn RunHooks) -> Result<Value, String> {
    let t0 = Instant::now();
    let f = benchmark_fn(&req.benchmark)?;
    let dim = req.bounds.len();
    let mut xs = sample_lhs(req.seed, req.n_init, dim).map_err(|e| e.to_string())?;
    let mut ys: Vec<f64> = xs.iter().map(|u| -eval_at(f, &req.bounds, u)).collect();
    hooks.stage_done(&stage_rec("opt_setup", "opt-setup", t0));

    let mut best_y = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let mut convergence = vec![best_y];
    let mut gp = GaussianProcess::new(
        &xs,
        &ys,
        Matérn5_2::new(vec![0.3; dim]).map_err(|e| e.to_string())?,
        1e-6,
    )
    .map_err(|e| e.to_string())?;
    for it in 0..req.n_iter {
        if !hooks.progress("opt_evaluate", it as u64, req.n_iter as u64) {
            return Err(OPT_CANCELLED.to_string());
        }
        // Rebuild the acquisition each iteration: `f_best` tracks the best (maximum)
        // of the negated objective, i.e. minus the best (minimum) benchmark value.
        let mut best_c: Option<Vec<f64>> = None;
        let mut best_a = f64::NEG_INFINITY;
        let cands = sample_lhs(
            req.seed.wrapping_mul(31).wrapping_add(it as u64 + 1),
            64,
            dim,
        )
        .map_err(|e| e.to_string())?;
        for c in &cands {
            let p = gp.predict(c).map_err(|e| e.to_string())?;
            let a = match req.acquisition.as_str() {
                "ucb" => UpperConfidenceBound::new(2.0).evaluate(p.mean, p.sigma),
                "poi" => ProbabilityOfImprovement::new(best_y, 1e-6).evaluate(p.mean, p.sigma),
                _ => ExpectedImprovement::new(best_y, 0.0).evaluate(p.mean, p.sigma),
            };
            if a > best_a {
                best_a = a;
                best_c = Some(c.clone());
            }
        }
        let c = best_c.unwrap_or_else(|| xs[0].clone());
        xs.push(c.clone());
        let fy = -eval_at(f, &req.bounds, &c);
        ys.push(fy);
        best_y = best_y.max(fy);
        convergence.push(best_y);
        gp = GaussianProcess::new(
            &xs,
            &ys,
            Matérn5_2::new(vec![0.3; dim]).map_err(|e| e.to_string())?,
            1e-6,
        )
        .map_err(|e| e.to_string())?;
    }
    hooks.stage_done(&stage_rec("opt_evaluate", "opt-evaluate", t0));

    let lml = gp.log_marginal_likelihood();
    hooks.stage_done(&stage_rec("opt_finalize", "opt-finalize", t0));

    let best_idx = ys
        .iter()
        .enumerate()
        .find(|(_, y)| (**y - best_y).abs() < 1e-12)
        .map(|(i, _)| i);
    let best_u: &[f64] = best_idx.map_or(&[], |i| xs[i].as_slice());
    let best_x: Vec<f64> = best_u
        .iter()
        .enumerate()
        .map(|(i, &ui)| req.bounds[i][0] + ui * (req.bounds[i][1] - req.bounds[i][0]))
        .collect();
    let samples: Vec<Value> = downsample_indices(xs.len(), MAX_SAMPLES_OUT)
        .into_iter()
        .map(|i| {
            let u = &xs[i];
            let x: Vec<f64> = u
                .iter()
                .enumerate()
                .map(|(k, &ui)| req.bounds[k][0] + ui * (req.bounds[k][1] - req.bounds[k][0]))
                .collect();
            json!({ "x": x, "f": f(&x) })
        })
        .collect();

    Ok(json!({
        "mode": "bayes",
        "benchmark": req.benchmark,
        "seed": req.seed,
        "bounds": req.bounds,
        "acquisition": req.acquisition,
        "n_evaluations": xs.len(),
        "convergence": convergence,
        "best_f": -best_y,
        "best_x": best_x,
        "gp_log_marginal_likelihood": lml,
        "samples": samples,
        "elapsed_ms": t0.elapsed().as_secs_f64() * 1000.0,
    }))
}

fn map_to_bounds(bounds: &[[f64; 2]], unit_rows: &[Vec<f64>]) -> Vec<Vec<f64>> {
    unit_rows
        .iter()
        .map(|u| {
            u.iter()
                .enumerate()
                .map(|(k, &ui)| bounds[k][0] + ui * (bounds[k][1] - bounds[k][0]))
                .collect()
        })
        .collect()
}

fn run_uq(req: &OptRequest, hooks: &mut dyn RunHooks) -> Result<Value, String> {
    let t0 = Instant::now();
    let f = benchmark_fn(&req.benchmark)?;
    let dim = req.bounds.len();
    let scheme = match req.sampling.as_str() {
        "mcm" => Sampling::Mcm,
        "sobol" => Sampling::Sobol,
        _ => Sampling::Lhs,
    };
    let seed_b = req.seed ^ 0x9E37_79B9_7F4A_7C15;
    let mut warnings: Vec<String> = Vec::new();
    let (unit_a, unit_b) = if req.rho > 0.0 {
        warnings.push(format!(
            "Correlated inputs (rho = {:.3}) use a Gaussian copula; Saltelli/Jansen Sobol indices assume independent inputs and should be interpreted as an independent-input approximation.",
            req.rho
        ));
        let a =
            sample_correlated(req.seed, req.n_samples, dim, req.rho).map_err(|e| e.to_string())?;
        let b =
            sample_correlated(seed_b, req.n_samples, dim, req.rho).map_err(|e| e.to_string())?;
        (a, b)
    } else if scheme == Sampling::Sobol {
        if !req.n_samples.is_power_of_two() {
            let lo = req.n_samples.next_power_of_two() >> 1;
            let hi = req.n_samples.next_power_of_two();
            warnings.push(format!(
                "Sobol sequence sample count n_samples = {} is not a power of two; quasi-Monte Carlo balance is best at powers of two (e.g. {} or {}).",
                req.n_samples, lo, hi
            ));
        }
        let ab = sample_inputs(req.seed, req.n_samples, 2 * dim, Sampling::Sobol)
            .map_err(|e| e.to_string())?;
        let mut a = Vec::with_capacity(req.n_samples);
        let mut b = Vec::with_capacity(req.n_samples);
        for row in ab {
            a.push(row[..dim].to_vec());
            b.push(row[dim..].to_vec());
        }
        (a, b)
    } else {
        let a = sample_inputs(req.seed, req.n_samples, dim, scheme).map_err(|e| e.to_string())?;
        let b = sample_inputs(seed_b, req.n_samples, dim, scheme).map_err(|e| e.to_string())?;
        (a, b)
    };
    let xs_a = map_to_bounds(&req.bounds, &unit_a);
    let xs_b = map_to_bounds(&req.bounds, &unit_b);
    hooks.stage_done(&stage_rec("opt_setup", "opt-setup", t0));
    if !hooks.progress("opt_evaluate", 0, 1) {
        return Err(OPT_CANCELLED.to_string());
    }
    let ys: Vec<f64> = xs_a.iter().map(|x| f(x)).collect();
    if ys.iter().any(|y| !y.is_finite()) {
        return Err("benchmark produced a non-finite value during UQ evaluation".to_string());
    }
    let sobol = sobol_indices_saltelli(f, &xs_a, &xs_b).map_err(|e| e.to_string())?;
    let legacy_mean_fix = mean_fix_ratio(f, &xs_a).map_err(|e| e.to_string())?;
    let ci = confidence_intervals(&ys);
    hooks.stage_done(&stage_rec("opt_evaluate", "opt-evaluate", t0));

    let n = ys.len();
    let mean = ys.iter().sum::<f64>() / n as f64;
    let var = ys.iter().map(|y| (y - mean) * (y - mean)).sum::<f64>() / n as f64;
    let std = var.sqrt();
    hooks.stage_done(&stage_rec("opt_finalize", "opt-finalize", t0));

    let samples: Vec<Value> = downsample_indices(n, MAX_SAMPLES_OUT)
        .into_iter()
        .map(|i| json!({ "u": &unit_a[i], "x": &xs_a[i], "f": ys[i] }))
        .collect();

    Ok(json!({
        "mode": "uq",
        "benchmark": req.benchmark,
        "seed": req.seed,
        "bounds": req.bounds,
        "sampling": req.sampling,
        "rho": req.rho,
        "n": n,
        "mean": mean,
        "std": std,
        "sobol_estimator": "saltelli_jansen",
        "sobol_first": sobol.s_first,
        "sobol_total": sobol.s_total,
        "mean_fix_ratio": {
            "residual_var_ratio": legacy_mean_fix.residual_var_ratio,
            "complement_ratio": legacy_mean_fix.complement_ratio,
            "deprecated": true,
            "deprecation_note": "Deprecated single-matrix frozen-mean residual variance ratio (Var(f_{-i})/V and 1 - Var(f_{-i})/V); not true Sobol indices. Use sobol_first and sobol_total (Saltelli/Jansen). Scheduled for removal in a future release.",
        },
        "warnings": warnings,
        "ci68": [ci.lower68, ci.upper68],
        "ci95": [ci.lower95, ci.upper95],
        "samples": samples,
        "elapsed_ms": t0.elapsed().as_secs_f64() * 1000.0,
    }))
}

fn run_pareto(req: &OptRequest, hooks: &mut dyn RunHooks) -> Result<Value, String> {
    let t0 = Instant::now();
    let dim = req.bounds.len();
    // ZDT1 requires x in [0,1]^n, n >= 2; the bound values themselves are not used.
    let xs = sample_lhs(req.seed, req.n_samples, dim).map_err(|e| e.to_string())?;
    hooks.stage_done(&stage_rec("opt_setup", "opt-setup", t0));
    if !hooks.progress("opt_evaluate", 0, 1) {
        return Err(OPT_CANCELLED.to_string());
    }
    let mut objectives: Vec<Vec<f64>> = Vec::with_capacity(xs.len());
    for (k, u) in xs.iter().enumerate() {
        if !hooks.progress("opt_evaluate", k as u64 + 1, xs.len() as u64) {
            return Err(OPT_CANCELLED.to_string());
        }
        objectives.push(zdt1(u).map_err(|e| e.to_string())?);
    }
    let front = pareto_front(&objectives).map_err(|e| e.to_string())?;
    hooks.stage_done(&stage_rec("opt_evaluate", "opt-evaluate", t0));
    hooks.stage_done(&stage_rec("opt_finalize", "opt-finalize", t0));

    let candidates: Vec<Value> = downsample_indices(objectives.len(), MAX_SAMPLES_OUT)
        .into_iter()
        .map(|i| json!({ "u": xs[i], "objectives": objectives[i] }))
        .collect();

    Ok(json!({
        "mode": "pareto",
        "benchmark": "zdt1",
        "seed": req.seed,
        "dims": dim,
        "n_candidates": objectives.len(),
        "front": front.points,
        "dominated": front.dominated,
        "candidates": candidates,
        "elapsed_ms": t0.elapsed().as_secs_f64() * 1000.0,
    }))
}

/// Runs one optimization/UQ job. `hooks` receive progress per evaluation and may cancel
/// (returning `Err(OPT_CANCELLED)`); the queue turns a cancelled job into `Status::Cancelled`.
pub fn run_opt_job(req: &OptRequest, hooks: &mut dyn RunHooks) -> Result<Value, String> {
    match req.mode.as_str() {
        "bayes" => run_bayes(req, hooks),
        "uq" => run_uq(req, hooks),
        "pareto" => run_pareto(req, hooks),
        other => Err(format!("Unknown mode '{other}'")),
    }
}
