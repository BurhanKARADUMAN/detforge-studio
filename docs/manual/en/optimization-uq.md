# Optimization & UQ — `df-opt`

> UI tab: **Optimization & UQ** (`ui/index.html` panel `tab-optuq` · mode label `MC UQ (Sobol · Saltelli/Jansen)` · KPI label `Sobol S₁ / S_T (Saltelli/Jansen)`).
> Server API: `POST /api/opt` (`crates/df-server/src/opt_api.rs`), job queue in `df-server` (default port `8787`, configurable with `--port`).
> Turkish guide: [`docs/manual/optimizasyon-uq.md`](../optimizasyon-uq.md).
> Related guide: [`uncertainty-budget.md`](uncertainty-budget.md).
> Validation against published open detector data is in progress; results will be reported in an upcoming paper.

## Purpose

The `df-opt` crate provides a pure-Rust optimization and uncertainty quantification (UQ) core for expensive detector simulations (such as LYSO crystal thickness, SiPM overvoltage `V_ov`, or TIA bandwidth):
- **Bayesian Optimization:** Latin Hypercube (LHS) initial design + Gaussian Process surrogate (Matérn-5/2 and RBF, ARD length scales, Cholesky log marginal likelihood) + acquisition functions (`EI`, `UCB`, `POI`, constrained `cEI`).
- **Monte Carlo UQ & Sobol Sensitivity:** MCM / LHS / Sobol sampling, Gaussian-copula correlated inputs (`rho`), true variance-based first-order (`S_1` / `sobol_first`) and total-effect (`S_T` / `sobol_total`) Sobol sensitivity indices using the symmetrized **Saltelli (2010) / Jansen (1999)** estimator, plus `68%` and `95%` empirical confidence intervals.
- **Multi-Objective Pareto Front:** Non-dominated solution extraction (for example CTR vs. energy resolution vs. cost trade-offs).

All public entry points are **panic-free**: invalid configurations return `OptError` (`Result`) / HTTP `400`.

## Workflow

`POST /api/opt` → `202 {job_id}` → `GET /api/job/{id}` (stages: `opt_setup`, `opt_evaluate`, `opt_finalize`) → once `status == "done"`, `job.result` holds the JSON report.
Cancellation: `POST /api/job/{id}/cancel`.

## Request Fields and Limits

| Field | Values | Default | Limit |
|---|---|---|---|
| `mode` | `bayes` \| `uq` \| `pareto` | `bayes` | — |
| `benchmark` | `branin` \| `hartmann6` \| `ishigami` | `branin` | Ignored in `pareto` mode (uses ZDT1) |
| `seed` | integer | `12345` | — |
| `bounds` | per-dimension `[lo, hi]` | per-benchmark default (below) | Not editable in UI; accepted via HTTP API |
| `n_init` | initial design size (`bayes`) | `8` | `2..256` |
| `n_iter` | GP iterations (`bayes`) | `24` | `0..256` |
| `n_samples` | samples (`uq`) / candidates (`pareto`) | `4096` | `8..8192` |
| `sampling` | `mcm` \| `lhs` \| `sobol` (`uq`) | `lhs` | — |
| `acquisition` | `ei` \| `ucb` \| `poi` (`bayes`) | `ei` | — |
| `rho` | input correlation, `uq` mode only | `0` | `[0, 1)` |

Default benchmark bounds: Branin `[-5, 10] × [0, 15]` (2D), Hartmann-6D `[0, 1]^6`, Ishigami `[-π, π]^3`.

## Modes and Report Fields

- **`bayes`**: LHS initial design + GP (Matérn-5/2) surrogate with per-iteration acquisition maximization. Report fields: `convergence` (best-so-far curve), `best_f`, `best_x`, `gp_log_marginal_likelihood`, `samples` (`≤ 256` points), `elapsed_ms`.
- **`uq`**: Generates two independent sample matrices (`A`, `B`) mapped onto `bounds` (for `sampling: "sobol"`, a `2d`-dimensional low-discrepancy sequence is split into `A` and `B`; for `rho > 0`, Gaussian-copula correlated inputs are sampled), then computes true variance-based **Saltelli (2010) / Jansen (1999)** Sobol indices (`df_opt::sobol_indices_saltelli`) and `68%`/`95%` confidence intervals.
  - Report fields: `mean`, `std`, `sobol_estimator` (`"saltelli_jansen"`), `sobol_first` (`S_1`), `sobol_total` (`S_T`), `ci68`, `ci95`, `warnings`, `samples`.
  - **Deprecated legacy field — `mean_fix_ratio`:** The legacy single-matrix frozen-mean residual variance ratios (`df_opt::mean_fix_ratio`: `residual_var_ratio = Var(f_{-i}) / V` and `complement_ratio = 1 - Var(f_{-i}) / V`) that were previously returned under the `sobol_*` keys are now isolated under `mean_fix_ratio` with `deprecated: true` and a `deprecation_note` stating they are scheduled for removal in a future release. They are **not** true Sobol indices; use `sobol_first` and `sobol_total` instead.
  - **Warnings (`warnings`):** Emits explicit warnings when `rho > 0` (Saltelli/Jansen column swapping assumes independent inputs, so results are only an independent-input approximation) or when `sampling: "sobol"` is used with a non-power-of-two `n_samples`.
  - **Analytic Ishigami reference** (`f(x) = sin(x1) + 7 sin^2(x2) + 0.1 x1^3 sin(x3)` on `[-π, π]^3`, `df_opt::ishigami_variance(7.0, 0.1)`): `mean = 3.5`, `std ≈ 2.7040`, `S_1 ≈ [0.0684, 0.8377, 0.0000]`, `S_T ≈ [0.1623, 0.8377, 0.0939]`.
  - In the UI, the mode is labeled `MC UQ (Sobol · Saltelli/Jansen)`, the KPI card is labeled `Sobol S₁ / S_T (Saltelli/Jansen)`, and it displays per-dimension `x1..xd` pairs along with the estimator name and any warning.
- **`pareto`**: Evaluates LHS candidates on the bi-objective ZDT1 problem and extracts the Pareto front. Report fields: `front` (objective vectors), `dominated`, `candidates`, `n_candidates`.

## Runnable Examples and Tests

- **Crate unit & analytic Sobol tests:**
  ```bash
  cargo test -p df-opt -q
  ```
- **Server `/api/opt` unit and end-to-end Ishigami tests:**
  ```bash
  cargo test -p df-server opt_
  ```
- **HTTP example:** With `df-server` running, open the **Optimization & UQ** tab or `POST /api/opt` with `{"mode":"uq","benchmark":"ishigami","seed":1,"n_samples":8192,"sampling":"sobol"}`.

## Known Limitations

- Bounds cannot be edited in the UI; the UI uses each benchmark's defaults (custom bounds are supported over HTTP).
- The `samples` payload is downsampled to at most `256` points (`MAX_SAMPLES_OUT`); the full sample array is not returned.
- The GP kernel in `bayes` mode is fixed to Matérn-5/2 without online hyperparameter optimization (`rho` applies only to the `uq` correlated-input generator, not the GP kernel).
- `pareto` mode supports only ZDT1; `benchmark` is ignored.
- In `uq` mode, `sobol_first` and `sobol_total` use the Saltelli/Jansen estimator (`sobol_estimator: "saltelli_jansen"`). For correlated inputs (`rho > 0`), column swapping breaks input correlation, so Sobol indices are an independent-input approximation (`warnings` reports this). The legacy `mean_fix_ratio` field is deprecated (`deprecated: true`) and scheduled for removal. Behavior on heavily noisy functions is **NOT MEASURED**.

## Related Engines in `df-opt`

- **Inverse Design (`POST /api/inverse-design`):** Searches scintillator × SiPM × wrap × length × cross-section × TIA combinations against user constraints (`max_ctr_ps`, `max_fwhm_pct`, `min_efficiency_pct`, `max_budget_usd`, `max_length_mm`) and returns a 3-objective Pareto front (CTR vs. FWHM vs. Cost).
- **Uncertainty Budget (`POST /api/uncertainty-budget`):** Shares the same `df_opt::sobol_indices_saltelli` estimator and `Sobol S₁ / S_T` naming for detector observable budgets (`energy_fwhm`, `lce`, `ctr`, `efficiency`, `linear`) with provenance labels (`datasheet`, `user`, `assumption`); see [`uncertainty-budget.md`](uncertainty-budget.md).
