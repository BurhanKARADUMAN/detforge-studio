# Uncertainty Budget — `df-opt` / `df-server`

> **Status:** `experimental` (analytic verification tests pass; external validation against real laboratory uncertainty budgets is **NOT MEASURED**).
> **UI locations:** **MCA Spectroscopy** (`#tab-mca` → `#mcaUqBudgetBox` inline summary) and **Optimization & UQ** (`#tab-optuq` → `#uqBudgetCard` full budget panel).
> **HTTP API:** `POST /api/uncertainty-budget` and backward-compatible `POST /api/resolution-budget`.
> **Turkish guide:** [`docs/manual/belirsizlik-butcesi.md`](../belirsizlik-butcesi.md).
> **Related guides:** [`README.md`](README.md), [`optimization-uq.md`](optimization-uq.md), [`compare-measurement.md`](compare-measurement.md).

---

## 1. Purpose and Scope

The **Uncertainty Budget** engine (`crates/df-opt/src/budget.rs` and `crates/df-server/src/uq_budget_api.rs`) decomposes the total uncertainty of a detector observable (**Energy FWHM**, **LCE**, **CTR**, **Detection Efficiency**, or a custom linear/analytic function) into two components:

1. **Statistical uncertainty (Type A / finite counts):** Variance from finite event or photon counts ($\sigma_{\text{stat}}^2$).
2. **Input-parameter uncertainty (Type B / model inputs):** Variance propagated through the forward model from uncertain physical and electronic parameters (sensor gain, ENF, wrap reflectivity, $N_{\text{pe}}$, SPTR, $\mu$, thickness, etc.) using Monte Carlo / quasi-Monte Carlo sampling (`Sobol`, `LHS`, or `MC`).

The engine ranks input parameters from largest to smallest contributor by symmetrized Saltelli (2010) / Jansen (1999) **Sobol total-effect sensitivity index** ($S_{T,i}$; the same `Sobol S₁ / S_T (Saltelli/Jansen)` estimator used by `POST /api/opt` `uq` mode), computes `68%` and `95%` confidence intervals, and explicitly labels the **provenance** of every input uncertainty:
- `datasheet` (TR: `"veri sayfası"`),
- `user` (TR: `"kullanıcı"`),
- `assumption` (TR: `"varsayım"`) — any parameter whose source is omitted, null, or blank is automatically tagged as `"assumption"` (`source_was_assumed = true`).

---

## 2. Step-by-Step Usage

### 2.1. Inline Summary: MCA Spectroscopy Tab (`#tab-mca`)

1. Configure your project on the left panel and click **Compute Study**.
2. Open the **MCA Spectroscopy** tab; directly below the Knoll resolution budget bar, the **Uncertainty Budget (Energy FWHM)** box (`#mcaUqBudgetBox`) appears automatically.
3. It displays `FWHM = value ± 1σ [%]`, a stacked variance-share bar, provenance tags (`datasheet`, `user`, `assumption (auto)`, `statistical`), and the `95% CI`.
4. Click **Detailed Budget (Opt & UQ) →** to jump directly to the editable budget panel with the active run's values pre-synced.

### 2.2. Full Interactive Panel: Optimization & UQ Tab (`#tab-optuq`)

1. Open **Optimization & UQ** and scroll to the **Uncertainty Budget** card (`#uqBudgetCard`).
2. Pick an **Observable**:
   - `Energy FWHM [%]` (`energy_fwhm`, forward model `resolution_budget`),
   - `LCE — Light Collection [%]` (`lce`),
   - `CTR — Timing Resolution [ps]` (`ctr`),
   - `Detection Efficiency [%]` (`efficiency`).
3. Optionally click **⇄ Sync Active Run** to pull nominal values and counts from the active study (MCA, Optics, or Coincidence & TOF), or click **Defaults** to restore preset values.
4. Edit each row in the input table:
   - **Nominal:** Central parameter value,
   - **± Uncertainty:** Standard deviation $\sigma$ for `Normal (1σ)`, or half-width $a$ for `Uniform (±a)` and `Triangular (±a)`,
   - **Distribution:** `Normal (1σ)`, `Uniform (±a)`, or `Triangular (±a)`,
   - **Uncertainty Source:** `datasheet`, `user`, `assumption`, or `unspecified (→ assumption)`.
5. Configure sampling controls in the toolbar:
   - **Sampling:** `Sobol` (default), `LHS`, or `MC`,
   - **Samples (N):** `64..16384` (UI default `2048`),
   - **Stat. Counts:** Event/photon count $N$ (`0` disables the statistical term),
   - **Corr. ρ:** Common-factor input correlation in `0..0.95` (`0` for independent inputs).
6. Click **▶ Compute Uncertainty Budget**.
7. Inspect the outputs:
   - **Provenance audit banner:** Reports how many inputs are labelled `"assumption"` and how many were auto-assigned because no source was specified.
   - **KPI cards:** `Value ± Total Uncertainty (1σ)`, `Confidence Intervals (68% / 95%)`, `Statistical vs Parameter Split`, and `Dominant Contributor & Sources`.
   - **Contribution Bar Chart (`#canvasUqBudgetBars`) & Ranked Table:** Displays statistical and parameter components sorted by share of total variance `[%]`, with `Sobol S₁ / S_T`, `±σ`, `Share [%]`, and color-coded source badges.

### 2.3. HTTP API

- **General uncertainty budget (`POST /api/uncertainty-budget`):**
  ```json
  {
    "observable": "lce",
    "unit": "%",
    "sampling": "sobol",
    "n_samples": 4096,
    "seed": 2026,
    "rho": 0.0,
    "statistical_counts": 20000,
    "parameters": [
      { "name": "reflectivity", "nominal": 0.94, "half_width": 0.03, "distribution": "uniform", "source": "datasheet" },
      { "name": "coupling_eff", "nominal": 0.88, "sigma": 0.04, "distribution": "normal" },
      { "name": "area_fraction", "nominal": 0.92, "half_width": 0.02, "distribution": "uniform", "source": "user" },
      { "name": "atten_length_mm", "unit": "mm", "nominal": 400.0, "sigma": 40.0, "distribution": "normal", "source": "datasheet" },
      { "name": "length_mm", "unit": "mm", "nominal": 20.0, "half_width": 0.2, "distribution": "uniform", "source": "user" }
    ]
  }
  ```
  Because `coupling_eff` omits `source`, the response explicitly returns `source: "assumption"`, `source_label_en: "assumption"`, and `source_was_assumed: true`. Method/interpretation notices (for example, non-power-of-two `n_samples` under `sampling: "sobol"`, or the correlated-input Sobol caveat when `rho > 0`) are returned in the optional `warnings` array (omitted when empty).

  For custom linear models (`model: "linear"`), supply `offset` ($b$) and per-parameter `coefficient` ($c_i$, default `1.0`).

- **Backward-compatible resolution budget (`POST /api/resolution-budget`):**
  Accepts optional `parameter_uncertainties`, `statistical_sigma_pct`, `statistical_counts`, `n_samples`, `seed`, `sampling`, and `rho` alongside the existing Knoll fields and appends an `uncertainty_budget` object; omitting them preserves the original response schema verbatim.

---

## 3. Formulas

### 3.1. Input Distributions and Sample Mapping ($u \in [0, 1]$)

| Distribution (`distribution`) | Parameter | Standard Uncertainty $\sigma_x$ | Variance $\mathrm{Var}(x)$ | Offset from Nominal $\Delta x(u)$ |
|---|---|---|---|---|
| `normal` | `sigma` ($\sigma$) | $\sigma$ | $\sigma^2$ | $\sigma\,\Phi^{-1}(u)$ (Acklam rational approximation, rel. error $< 1.15 \times 10^{-9}$) |
| `uniform` (GUM Type B) | `half_width` ($a$) | $a / \sqrt{3}$ | $a^2 / 3$ | $a\,(2u - 1)$ |
| `triangular` (symmetric) | `half_width` ($a$) | $a / \sqrt{6}$ | $a^2 / 6$ | $a(\sqrt{2u} - 1)$ ($u < 0.5$); $\;a(1 - \sqrt{2(1 - u)})$ ($u \ge 0.5$) |

(If `sigma` is supplied instead of `half_width` for `uniform` or `triangular` via HTTP API, $a = \sigma\sqrt{3}$ or $a = \sigma\sqrt{6}$ is derived automatically.)

### 3.2. Statistical Component (Type A)

When `statistical_sigma` is omitted and `statistical_counts` $= N$ is provided:

- **Energy FWHM and CTR** (`from_fwhm_counts`):
  $$\sigma_{\text{stat}} = \frac{|\text{nominal}|}{\sqrt{2 N}}$$
- **LCE and Detection Efficiency** (`from_binomial_trials`, $p = \text{nominal}/\text{scale} \in [0,1]$, $\text{scale} = 100$ for `%`):
  $$\sigma_{\text{stat}} = \text{scale}\,\sqrt{\frac{p(1 - p)}{N}}$$
- **Custom observables** (`from_poisson_counts`):
  $$\sigma_{\text{stat}} = \frac{|\text{nominal}|}{\sqrt{N}}$$

### 3.3. Sampling, Correlation, Total Variance, and Confidence Intervals

- **Independent sampling (`rho = 0`):**
  - `sobol`: prime-base generalized van der Corput (Halton) low-discrepancy sequence with deterministic per-dimension linear digit scrambling (`r' = (r · mult_j) mod p_j`, with `mult_0 = 1` for base 2 on dimension 0; up to 64 parameters using $2d \le 128$ columns for matrices $A$ and $B$). Power-of-two sample counts ($N = 2^m$) are recommended for balanced base-2 stratification; if `n_samples` is not a power of two, computation still succeeds and adds a warning naming the nearest powers of two to `warnings`.
  - `lhs`: Latin Hypercube sampling (`seed` for $A$, independent `seed ^ 0x9E3779B97F4A7C15` for $B$).
  - `mcm`: independent pseudorandom Monte Carlo sampling (`seed` for $A$, `seed ^ 0x9E3779B97F4A7C15` for $B$).
- **Correlated sampling (`rho ∈ (0, 1)` — Gaussian copula):** For each sample $k$, draw independent standard normals $g_k \sim \mathcal{N}(0, 1)$ and $e_{k,i} \sim \mathcal{N}(0, 1)$:
  $$z_{k,i} = \sqrt{\rho}\,g_k + \sqrt{1 - \rho}\,e_{k,i} \sim \mathcal{N}(0, 1), \qquad u_{k,i} = \Phi(z_{k,i}) \in (0, 1)$$
  where $\Phi$ is the standard normal CDF guarded strictly inside $[10^{-15}, 1 - 10^{-15}]$ so `0` and `1` (and thus $\Phi^{-1}(0)$ / $\Phi^{-1}(1)$) never occur. No clamping of $z$ and no min-max rescaling are performed, preserving exact $\mathrm{Uniform}(0, 1)$ marginals and exact input marginal variances (`Normal`, `Uniform`, `Triangular`) after inverse-CDF mapping. Pairwise correlation is $\rho$ for Normal marginals and $\frac{6}{\pi}\arcsin(\rho/2)$ for Uniform marginals. Whenever `rho > 0`, the Gaussian copula PRNG is used regardless of `sampling`.
- **Total variance:** Over model evaluations on matrix $A$, $y_{A,k} = f(\mathbf{x}_{A,k})$, with sample mean $\bar{y}$ and $\mathrm{Var}_{\text{param}} = \frac{1}{N}\sum_{k=1}^N (y_{A,k} - \bar{y})^2$:
  $$\mathrm{Var}_{\text{total}} = \sigma_{\text{stat}}^2 + \mathrm{Var}_{\text{param}}, \qquad \sigma_{\text{total}} = \sqrt{\mathrm{Var}_{\text{total}}}$$
- **Confidence intervals (`ci68`, `ci95`):**
  - Parameter-only (`parameter_ci`): linearly interpolated empirical quantiles $[q(0.16),\, q(0.84)]$ (`68%`) and $[q(0.025),\, q(0.975)]$ (`95%`) of sorted $y_{A,k}$.
  - Combined (`ci`): when both $\sigma_{\text{stat}} > 0$ and $\mathrm{Var}_{\text{param}} > 0$, empirical quantiles of $y_{\text{total},k} = y_{A,k} + \varepsilon_k$ with deterministic $\varepsilon_k \sim \mathcal{N}(0, \sigma_{\text{stat}}^2)$; when $\mathrm{Var}_{\text{param}} = 0$, $\bar{y} \pm z_{68}\sigma_{\text{stat}}$ ($z_{68} \approx 0.99446$) and $\bar{y} \pm z_{95}\sigma_{\text{stat}}$ ($z_{95} \approx 1.95996$).

### 3.4. Sobol Sensitivity Indices and Variance Attribution

The uncertainty budget computes true variance-based Sobol sensitivity indices (`uq::sobol_indices_saltelli`) from two independent $N \times d$ sample matrices $A$ and $B$. For each input $i \in \{1,\dots,d\}$, hybrid matrices $A_B^{(i)}$ ($A$ with column $i$ taken from $B$) and $B_A^{(i)}$ ($B$ with column $i$ taken from $A$) are evaluated; pooled mean $\hat{\mu} = \frac{1}{2N}\sum_{k=1}^N (y_{A,k} + y_{B,k})$ and pooled variance $\hat{V} = \frac{1}{2N}\sum_{k=1}^N \big[(y_{A,k} - \hat{\mu})^2 + (y_{B,k} - \hat{\mu})^2\big]$ are used:

- **First-order (main-effect) index ($S_{1,i}$, symmetrized Saltelli 2010 Eq. b):**
  $$S_{1,i} = \mathrm{clamp}\!\left(\frac{1}{2 N \hat{V}} \sum_{k=1}^N \Big[(y_{B,k} - \hat{\mu})(y_{AB,k}^{(i)} - y_{A,k}) + (y_{A,k} - \hat{\mu})(y_{BA,k}^{(i)} - y_{B,k})\Big],\; 0,\; 1\right)$$
- **Total-effect index ($S_{T,i}$, symmetrized Jansen 1999 / Saltelli 2010 Eq. f):**
  $$S_{T,i} = \mathrm{clamp}\!\left(\frac{1}{4 N \hat{V}} \sum_{k=1}^N \Big[(y_{A,k} - y_{AB,k}^{(i)})^2 + (y_{B,k} - y_{BA,k}^{(i)})^2\Big],\; 0,\; 1\right)$$
- **Boundary cases:** For non-constant 1D models ($d = 1$, $\hat{V} > 0$), $S_{1,0} = S_{T,0} = 1$ analytically; for constant models ($\hat{V} = 0$), all indices are `0`.
- **Ranking and share of total variance:** Parameters are sorted descending by $S_{T,i}$ (`rank = 1` is dominant). Attributed variance and share:
  $$w_i = \frac{S_{T,i}}{\sum_j S_{T,j}}, \qquad \mathrm{Var}_i = w_i\,\mathrm{Var}_{\text{param}}, \qquad \sigma_i = \sqrt{\mathrm{Var}_i}, \qquad \mathrm{Share}_i\,[\%] = 100\,\frac{\mathrm{Var}_i}{\mathrm{Var}_{\text{total}}}$$
  The statistical share $100\,\sigma_{\text{stat}}^2 / \mathrm{Var}_{\text{total}}$ plus all parameter shares sum to `100%`. For independent linear models $y = b + \sum_i c_i x_i$, this reproduces the exact closed-form decomposition $\mathrm{Var}_{\text{param}} = \sum_i c_i^2 \mathrm{Var}(x_i)$ and $S_{1,i} = S_{T,i} = c_i^2 \mathrm{Var}(x_i) / \mathrm{Var}_{\text{param}}$ (`closed_form_linear_budget`); for nonlinear interacting models (such as Ishigami–Homma and $x_1^2 x_2$), both $S_{1,i}$ and $S_{T,i}$ converge to the analytical Sobol indices as $N$ grows.
- **Correlated-input Sobol caveat (`rho > 0`):** Replacing column $i$ in $A_B^{(i)}$ / $B_A^{(i)}$ breaks the correlation between $X_i$ and $X_{\sim i}$, so Saltelli/Jansen pick-freeze assumes independent inputs. Under `rho > 0`, $\mathrm{Var}_{\text{total}}$ and confidence intervals accurately reflect the Gaussian-copula correlation, but $S_{1,i}$, $S_{T,i}$, and per-parameter shares do not decompose correlation-induced covariance terms and emit an explicit warning in `warnings`.

### 3.5. Built-in Forward Models (`uq_budget_api.rs`)

| `model` | Formula ($k_{\text{FWHM}} = 2.354820045$) | Accepted Parameter Names |
|---|---|---|
| `resolution_budget` | $N_{\text{pe}} = \max\!\big(1,\, \frac{Q_{\text{pC}}\cdot 10^{-12}}{e\,G}\big)$, $R_{\text{stat}} = 100\frac{k_{\text{FWHM}}}{\sqrt{N_{\text{pe}}}}$, $R_{\text{ENF}} = 100\,k_{\text{FWHM}}\sqrt{\frac{\text{ENF}-1}{N_{\text{pe}}}}$, $R_{\text{elec}} = 100\,k_{\text{FWHM}}\frac{\sigma_{\text{noise}}}{V_{\text{peak}}}$, $R = \sqrt{R_{\text{stat}}^2 + R_{\text{ENF}}^2 + R_{\text{elec}}^2 + R_{\text{intr}}^2}$ | `photopeak_mv`, `baseline_noise_rms_mv`, `mean_charge_pc`, `sensor_gain`, `excess_noise_factor`, `r_intrinsic_pct` |
| `lce` | $\mathrm{LCE} = c_{\text{coupl}}\,R_{\text{wrap}}\,f_{\text{area}}\,\exp(-L/\lambda_{\text{att}})$ ($\times 100$ for `%`) | `coupling_eff`, `reflectivity`, `area_fraction`, `length_mm`, `atten_length_mm` |
| `ctr` | $\sigma_{\text{phot}} = 1000\sqrt{\tau_r \tau_d / N_{\text{pe}}}$ [ps], $\sigma_{\text{sptr}} = \text{SPTR}/\sqrt{N_{\text{pe}}}$, $\mathrm{CTR} = k_{\text{FWHM}}\sqrt{2(\sigma_{\text{phot}}^2 + \sigma_{\text{sptr}}^2 + \sigma_{\text{elec}}^2)}$ [ps] | `n_pe`, `tau_rise_ns`, `tau_decay_ns`, `sptr_ps`, `elec_jitter_ps` |
| `efficiency` | $\varepsilon = \varepsilon_{\text{geom}}\,(1 - e^{-\mu d})\,f_{\text{photo}}\,f_{\text{live}}$ ($\times 100$ for `%`) | `geom_eff`, `mu_per_cm`, `thickness_cm`, `photofraction`, `live_fraction` |
| `linear` | $y = \text{offset} + \sum_i c_i x_i$ | User-defined unique names |

---

## 4. Code-Enforced Limits

| Field / Rule | Limit |
|---|---|
| Sample count (`n_samples`) | Core `≥ 2`; HTTP API `[2, 16384]` (default `4096`); UI `[64, 16384]` (default `2048`). Non-power-of-two `n_samples` under `sampling = "sobol"` (`rho = 0`) emits a notice in `warnings`. |
| Parameter count | Maximum `64` (`MAX_PARAMS`, `MAX_SOBOL_DIM`). |
| Correlation (`rho`) | Finite in `[0, 1)` (UI `0..0.95`). |
| Uncertainty magnitudes | `sigma >= 0`, `half_width >= 0`, `statistical_sigma >= 0`, `statistical_counts >= 1`, all nominals and coefficients finite. |
| Parameter names | Non-empty and unique; built-in models accept only their listed parameter names (otherwise HTTP `400` / `OptError`, panic-free). |
| Uncertainty source (`source`) | `datasheet`/`catalog`/`veri sayfası`/`katalog`, `user`/`measured`/`kullanıcı`/`ölçüm`, `assumption`/`default`/`estimated`/`varsayım`/`tahmin`, or blank/`None` (`→ assumption`). Unknown strings are rejected. |

---

## 5. When Not to Trust the Result

Do **not** rely on the uncertainty budget alone when any of the following apply:

1. **Dominant contributors are labelled `"assumption"`:** Especially when `source_was_assumed = true` (auto-assigned due to omitted source), the reported $\pm 1\sigma$ and `95% CI` reflect guessed input widths rather than measured or datasheet uncertainties.
2. **Inline MCA quick summary (`#mcaUqBudgetBox`):** For instant preview, the MCA tab pre-populates heuristic relative uncertainties (e.g., `sensor_gain ±10%`, unspecified `excess_noise_factor ±0.04`, `mean_charge_pc ±3%`). Before citing or publishing a budget, replace them in the **Optimization & UQ** panel with verified datasheet or measurement uncertainties.
3. **Model (structural) error is excluded:** Built-in `resolution_budget`, `lce`, `ctr`, and `efficiency` forward models are closed-form parametric equations; they do not re-run full 3D optical ray tracing, Geant4 multiple scattering, crystal non-proportionality, SiPM microcell saturation, DOI, or amplifier clipping. If the forward model itself is systematically biased, the uncertainty band will be narrow around the wrong value.
4. **Correlated inputs (`rho > 0`):** The Gaussian-copula common-factor model applies one uniform positive latent correlation $\rho$ across all pairs; negative correlations and custom pairwise covariance matrices are not supported. While marginal distributions, total variance, and confidence intervals accurately reflect the correlation, Saltelli/Jansen $S_{1,i}$ / $S_{T,i}$ pick-freeze resampling breaks input correlation and assumes independent inputs (correlation-induced covariance cannot be uniquely attributed to individual inputs); the response emits an explicit warning in `warnings`.
5. **Strong nonlinear interactions ($\sum S_{T,i} > 1.1$):** Interaction variance is not plotted as a separate bar; parameter shares are normalized via $w_i = S_{T,i}/\sum S_{T,j}$ so bars sum to `100%`. When `sobol_total_sum` is notably above `1.0`, treat per-parameter shares as an approximate ranking rather than an exact additive decomposition.
6. **Physical clamping:** Built-in models clamp efficiencies/fractions to `[0, 1]` and lengths/gains/`excess_noise_factor >= 1` to their physical lower bounds. Wide `Normal` inputs that frequently hit those clamps truncate the output distribution and can underestimate variance (the `resolution_budget` model reports any clamping in `warnings`; consider bounded `Uniform` or `Triangular` distributions).
7. **Small or non-power-of-two sample counts ($N$):** For `n_samples < 512`, `95% CI` tails and small-contributor Sobol indices exhibit noticeable sampling noise. Under `Sobol` sampling, choose a power of two ($N = 2^m$, e.g. `1024`, `2048`, `4096`) for balanced base-2 stratification; non-power-of-two values emit a notice in `warnings`.
8. **External laboratory validation:** While the core passes analytic verification tests (`cargo test -p df-opt --test uncertainty_budget`), external validation against complete laboratory detector uncertainty budgets is **NOT MEASURED**.
