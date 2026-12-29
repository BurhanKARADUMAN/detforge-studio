# Compare My Measurement — `df-calib` / `df-server`

> **Status:** `experimental` (qualitative comparison workflow; uploaded measurements are never used as calibration fit inputs).
> **UI location:** **Calibration (EC)** tab (`#tab-calib`) → **Compare my measurement** card (`#userCompareCard`).
> **HTTP API:** `POST /api/user-compare`, `POST /api/exp-compare`, `POST /api/comparison-report`.
> **Turkish guide:** [`docs/manual/olcum-karsilastirma.md`](../olcum-karsilastirma.md).
> **Related guides:** [`README.md`](README.md), [`data-uploads.md`](data-uploads.md), [`uncertainty-budget.md`](uncertainty-budget.md).

---

## 1. Purpose and Scope

The **Compare my measurement** workflow compares a laboratory spectrum (or a digitized waveform via API) against an archived DetForge Studio simulation run (`runs/<run_id>/events.csv`) or a binned simulated reference. It produces:

- An overlay spectrum (measured vs. scaled simulation) and normalized residual (*pull*) plot,
- Explicit amplitude normalization mode and factor, free-parameter count ($k$), $\chi^2 / \mathrm{ndf}$, and binned Kolmogorov–Smirnov ($D, p$),
- Photopeak position, FWHM, and energy resolution differences ($\text{sim} - \text{meas}$),
- **Calibration vs. Validation** SHA-256 split-separation and leakage audit (`calibration/results/dataset_split_ledger.jsonl`),
- Exportable **JSON** (`detforge.comparison.report/v1`) and script-free, XSS-safe static **HTML** reports.

---

## 2. Supported Measurement Formats

| Format | Extensions | Endpoint / Reader | Notes |
|---|---|---|---|
| Spectrum CSV / TSV / text | `.csv`, `.tsv`, `.txt`, `.dat` | `/api/user-compare`, `/api/exp-compare` | 1 column (`counts`), 2 columns (`x, counts`), or (via `/api/exp-compare`) 3+ columns (`x, counts, sigma/err`). `df_calib::import::parse_csv_spectrum` preserves non-uniform bin spacing; `userdata::csv_spectrum` (`/api/user-compare`) requires an evenly spaced $x$ axis and at least 10 rows. |
| Amptek PMCA | `.mca` | `/api/user-compare`, `/api/exp-compare` | `<<PMCA SPECTRUM>>`, optional `<<CALIBRATION>>` (`LABEL - ...` and $\ge 2$ `channel value` pairs fitted linearly), `<<DATA>>` … `<<END>>`, `LIVE_TIME`. |
| NPES JSON v2 | `.json` | `/api/user-compare`, `/api/exp-compare` | `schemaVersion: "NPESv2"`, `data[0].resultData.energySpectrum` (validates `numberOfChannels` and `polynomialOrder` consistency). |
| ANSI N42.42 XML | `.n42`, `.xml` | `/api/user-compare`, `/api/exp-compare` | `<Spectrum>` + `<ChannelData>` (`compressionCode="None"` or `"CountedZeroes"`), `<EnergyCalibration>` (`<CoefficientValues>` or `<ChannelBoundaries>`), ISO-8601 `<LiveTimeDuration>`/`<LiveTime>`. |
| Binary ORTEC Maestro | `.chn` | `/api/user-compare` (`content_base64`), `/api/exp-compare` (`exp_base64`) | 32-byte little-endian header (type `-1`, 20 ms real/live ticks, `u16` channel count), `u32` counts, and optional 512-byte `-102` energy calibration trailer. |
| Waveform CSV | `.csv` | `/api/exp-compare` (`kind: "waveform"` or auto-detected from time header) | `t_ns` / `time [s|ms|us|ns|ps]`, amplitude column, and optional `sigma` column. Time units are converted automatically to `ns`. |

Synthetic example files for testing the workflow (explicitly **not** measurements) are shipped in `examples/user_measurement/synthetic_cs137.csv` and `examples/user_measurement/synthetic_cs137.mca`.

---

## 3. Step-by-Step Usage

### 3.1. Web Workbench (UI)

1. **Generate an archived simulation run:** Configure or load a project on the left panel and click **Compute Study**. Completed study runs are archived automatically under `runs/<run_id>/`.
2. **Open the Calibration (EC) tab:** Select **Calibration (EC)** in the tab bar; the **Compare my measurement** card appears at the top.
3. **Upload a measurement file:** Click **📂 Upload Measurement** and choose a `.csv`, `.tsv`, `.txt`, `.dat`, `.mca`, `.json`, `.n42`, `.xml`, or `.chn` file. Binary `.chn` files are base64-encoded in the browser automatically.
4. **Select a simulation run:** Pick an archived run from **Simulation Run** (use **↻** to refresh the list).
5. **Fill out the setup form (Comparison Gate):**
   - Optionally select **Active project setup** or a built-in preset from **Setup**, then adjust values as needed.
   - **Four required fields:** **Crystal** (use `"none"` for a bare sensor), **Sensor**, **Bias [V]** (`> 0`), and **Temperature [°C]** (`[-273.15, 200]`).
   - **Optional field:** **Electronics** (e.g., `Fast TIA`).
   - If any required field is missing or invalid, the **gate remains closed**, missing items are listed in the warning banner, and no comparison or disk report is generated.
6. **Choose Dataset Role and Study ID:**
   - **Dataset Role:** `Calibration` (wire token `"ayar"`) or `Validation` (wire token `"sınama"`).
   - **Study ID (`study_id`):** Optional study label (defaults to `"default"`). If the same file SHA-256 was previously used as calibration under a different `study_id`, cross-study leakage is still detected and the warning names the prior study.
7. **Select normalization and photopeak alignment:**
   - **Normalization:** `Area (integral)` (default), `Peak height`, `Least squares (χ²)`, `Live-time ratio`, or `Unscaled (1.0×)`.
   - **Align photopeak:** When checked, the simulated axis is scaled to match the measured photopeak centroid (gain/calibration differences are reported in `scale`). Uncheck to test absolute peak position.
8. **Run the comparison:** Click **▶ Compare Measurement**.
   - Top banners report synthetic-file status, gate status, and calibration/validation leakage checks.
   - KPI cards display **Goodness of Fit (χ²/ndf)** (+ KS $D, p$), **Peak Diff (Δμ = Meas − Sim, same sign rule as the residual plot)**, **FWHM Diff (ΔFWHM)**, and **Dataset Role & Scale**.
   - The left canvas plots the overlay spectrum (toggle **Y: Lin** / **Y: Log**); the right canvas plots pull residuals $(O - E)/\sigma$ with $\pm 1\sigma$ and $\pm 2\sigma$ guide lines.
9. **Export reports:** After a comparison completes, click **⬇ Report JSON** (`detforge.comparison.report/v1`) or **⬇ Report HTML** (self-contained static HTML with inline SVG plots and zero `<script>` tags).

### 3.2. HTTP API

- **User measurement + gate + archived run (`POST /api/user-compare`):**
  ```json
  {
    "file_name": "synthetic_cs137.csv",
    "content": "energy [keV],counts\n...",
    "setup": {
      "crystal": "LYSO 3x3x20 mm",
      "sensor": "Hamamatsu S14160-3015PS",
      "bias_v": 42.0,
      "temperature_c": 25.0,
      "electronics": "Fast TIA"
    },
    "run_id": "20261223_...",
    "normalization": "area",
    "align_photopeak": true,
    "uncertainty_mode": "auto",
    "dataset_role": "validation",
    "study_id": "lab_run_01"
  }
  ```
  - For binary `.chn` files, send `content_base64` instead of `content`.
  - Leaving `run_id` empty performs a read-only gate and split check without writing files to disk.
  - When the gate is open and `run_id` is valid, disk artifacts are written to `calibration/reports/user/<run_id>/`: `report.md`, `comparison.json`, `overlay.csv`, `overlay.svg`, `residuals.svg`, `user_import.json`, `comparison_report.json`, and `comparison_report.html`.

- **Binned spectrum or waveform comparison (`POST /api/exp-compare`):**
  Accepts `sim_x`, `sim_counts`, and `exp_text` / `exp_base64`, supports conservative count-preserving rebinning across differing bin widths, waveform comparisons, optional per-bin `user_uncertainty`, `normalization`, `uncertainty_mode`, `dataset_role`, `study_id`, `calibration_sha256s`, and returns an embedded `comparison_report`.

- **Report export (`POST /api/comparison-report`):**
  Accepts `format: "json"` or `"html"` together with either a prior `report` object or raw measurement + `run_id` / (`sim_x`, `sim_counts`), returning pretty-printed JSON or static XSS-safe HTML.

---

## 4. Formulas

### 4.1. Axis Calibration and Conservative Rebinning

For 0-based channel index $\text{ch}$, the calibrated axis is:

$$x(\text{ch}) = c_0 + c_1\,\text{ch} + c_2\,\text{ch}^2 + \dots$$

When comparing a binned simulated spectrum (bin edges $[s_l, s_r]$, counts $c_j$) against a measured spectrum with different bin edges $[d_l, d_r]$, counts are transferred via **overlap-fraction integration** (`rebin_conservative`):

$$f_{i,j} = \frac{\max\big(0,\, \min(d_{r,i}, s_{r,j}) - \max(d_{l,i}, s_{l,j})\big)}{s_{r,j} - s_{l,j}}, \qquad s_i = \sum_j f_{i,j}\,c_j, \qquad \mathrm{Var}(s_i) = \sum_j f_{i,j}^2\,c_j$$

Whenever a source bin is split across multiple destination bins, adjacent rebinned bins become positively correlated ($\mathrm{Cov}(s_i, s_{i'}) = \sum_j f_{i,j} f_{i',j}\,c_j > 0$); the diagonal $\chi^2$ calculation **ignores** this inter-bin covariance and emits an explicit warning in the comparison report.

For per-event simulation lists (`events.csv` → `peak_mv`), events are scaled ($x_v = v \cdot \text{scale}$) and histogrammed onto the measured bins ($\mathrm{Var}(s_i) = s_i$); events above the upper window bound ($x_v > w_1$) are accumulated into a single overflow bin so peaks shifting outside the measured range are penalized rather than silently dropped.

### 4.2. Photopeak Estimation and Axis Alignment

- **Primary estimator (`gaussian_fit`):** A 5-parameter Gaussian + linear background Levenberg–Marquardt fit is run on $[\mu_0(1-h),\, \mu_0(1+h)]$ (default `peak_half_width` $h = 0.15$):
  $$\mathrm{FWHM} = 2\sqrt{2\ln 2}\,\sigma \approx 2.354820045\,\sigma, \qquad R\,[\%] = 100\,\frac{\mathrm{FWHM}}{\mu}$$
- **Fallback / waveform estimator (`direct_fallback` / `direct`):** When a Gaussian fit cannot converge (e.g., too few bins) or for waveforms, a 3-point parabolic vertex around the maximum and linearly interpolated half-maximum crossings estimate $\mu$ and $\mathrm{FWHM}$ (`used_fallback = true` triggers an explicit warning in reports). For time-domain waveforms, $R = \mathrm{FWHM}/t_{\text{peak}}$ is unphysical because $t_{\text{peak}}$ depends on an arbitrary trigger offset; `resolution_pct` and `d_resolution_pp` are therefore `None` (`—`).
- **Axis alignment (`align_photopeak = true`):**
  - Spectra: multiplicative scale $\text{scale} = \mu_{\text{meas}} / \mu_{\text{sim}}$ ($+1$ free parameter).
  - Waveforms: additive time shift $\Delta t = t_{\text{meas}} - t_{\text{sim}}$ ($t' = t_{\text{sim}} + \Delta t$, preserving pulse width, $+1$ free parameter).
- **Peak differences (evaluated after scaling/shifting):**
  $$\Delta\mu = \mu_{\text{sim}} - \mu_{\text{meas}}, \qquad \Delta\mu\,[\%] = 100\,\frac{\Delta\mu}{\mu_{\text{meas}}}, \qquad \Delta\mathrm{FWHM} = \mathrm{FWHM}_{\text{sim}} - \mathrm{FWHM}_{\text{meas}}, \qquad \Delta R\,[\text{pp}] = R_{\text{sim}} - R_{\text{meas}}$$

### 4.3. Normalization Modes and Free Parameters

Inside comparison window $W$ (default $[0.05\,\mu_m,\, 1.3\,\mu_m]$ for event lists; full overlapping range for binned spectra and waveforms), the scaled simulation is $\tilde{s}_i = \text{norm} \cdot s_i$:

| Mode (`normalization`) | Scale Factor (`norm`) | $k_{\text{norm}}$ |
|---|---|---|
| `none` | $1.0$ | $0$ |
| `area` (default) | $\frac{\sum_{i \in W} m_i (+ m_{\text{over}})}{\sum_{i \in W} s_i (+ s_{\text{over}})}$ (trapezoidal absolute area for waveforms) | $1$ |
| `peak` | $\frac{\max_{i \in W} |m_i|}{\max_{i \in W} |s_i|}$ | $1$ |
| `live_time` | $t_{\text{live,meas}} / t_{\text{live,sim}}$ (spectra only; rejected on waveforms) | $0$ |
| `least_squares` | $c > 0$ minimizing $\chi^2(c) = \sum (m_i - c s_i)^2 / \sigma_i^2(c)$ under the active uncertainty model (closed-form if $\sigma_i$ is independent of $c$; exact 1D minimization if $\sigma_i^2$ includes $c^2 \mathrm{Var}(s_i)$) | $1$ |

Total free parameters and degrees of freedom:

$$k = k_{\text{norm}} + \mathbb{I}[\text{align\_photopeak}] + k_{\text{extra}}, \qquad \mathrm{ndf} = \max(0,\, N_{\text{used}} - k)$$

### 4.4. Uncertainty Models, $\chi^2 / \mathrm{ndf}$, and Pull Residuals

| Uncertainty Model (`uncertainty_model`) | Per-Bin / Sample Variance $\sigma_i^2$ | When Used |
|---|---|---|
| `counting_statistics` | $m_i + \text{norm}^2 \cdot \mathrm{Var}(s_i)$ | Spectra (`auto` without user uncertainty, or `counting_statistics`) |
| `user_only` | $\sigma_{\text{user},i}^2$ | Spectra (`user_only`) or waveforms (when user uncertainties are provided) |
| `combined_quadrature` | $m_i + \text{norm}^2 \cdot \mathrm{Var}(s_i) + \sigma_{\text{user},i}^2$ | Spectra (`auto` with user uncertainty, or `combined_quadrature`) |
| `estimated_noise` | Sample variance $s_{\text{bl}}^2$ of the first $n_{\text{bl}} = \mathrm{clamp}(\lfloor N/10 \rfloor,\, 4,\, \min(32, N))$ samples | Waveforms (`auto` without user uncertainty; returns an explicit error without panicking if $N < 4$ or $s_{\text{bl}} \le 10^{-12}$, never silently falls back to `1.0`, and checks whether the initial window is pre-pulse—emitting a warning if pulse-contaminated) |

Over active bins ($\sigma_i > 0$):

$$r_i = m_i - \tilde{s}_i, \qquad \mathrm{pull}_i = \frac{m_i - \tilde{s}_i}{\sigma_i}, \qquad \chi^2 = \sum_{\substack{i \in W \\ \sigma_i > 0}} \frac{(m_i - \tilde{s}_i)^2}{\sigma_i^2}, \qquad \frac{\chi^2}{\mathrm{ndf}} = \begin{cases} \chi^2 / \mathrm{ndf}, & \mathrm{ndf} > 0 \\ \text{undefined (NaN)}, & \mathrm{ndf} = 0 \end{cases}$$

For spectra, pure counting-statistics $\chi^2_{\text{stat}}$ and $\chi^2_{\text{stat}}/\mathrm{ndf}$ are also reported alongside the primary metric.

### 4.5. Binned Kolmogorov–Smirnov (KS) Test (Spectra)

$$D = \max_{i \in W} \left| F_m(i) - F_s(i) \right|, \qquad n_{\text{eff}} = \frac{A_m A_s}{A_m + A_s}, \qquad \lambda = \left(\sqrt{n_{\text{eff}}} + 0.12 + \frac{0.11}{\sqrt{n_{\text{eff}}}}\right) D$$

$$p = Q(\lambda) = 2 \sum_{k=1}^{100} (-1)^{k-1} e^{-2 k^2 \lambda^2} \quad (p = 1.0 \text{ for } \lambda < 0.2)$$

---

## 5. Gate, Synthetic Labelling, and Calibration/Validation Split Audit

1. **Comparison Gate (`df_calib::userdata::gate`):**
   - Requires non-empty `crystal` and `sensor`, finite `bias_v > 0`, finite `temperature_c ∈ [-273.15, 200.0]`, at least 10 spectrum channels, and positive total counts.
   - When closed, nothing is guessed and no report files are written to disk.
   - User uploads are permanently `Role::Qualitative` and never enter automated parameter fits.
2. **Synthetic Data Detection:**
   - If the file text contains `"synthetic"`, `"not a measurement"`, `"ölçüm değil"`, or `"olcum degil"` (case-insensitive), `synthetic = true`, every report carries the **`ÖLÇÜM DEĞİL / NOT A MEASUREMENT — synthetic example data`** banner, and the independent validation label is withheld.
3. **SHA-256 Calibration vs. Validation Split Ledger (`df_calib::split`):**
   - Only after a comparison and its staged report writes succeed does DetForge append the uploaded bytes' SHA-256 digest and role (`calibration`/`"ayar"` or `validation`/`"sınama"`) under `study_id` to the gitignored append-only ledger `calibration/results/dataset_split_ledger.jsonl`. Report files are written to a temporary staging subdirectory first and published via a two-phase backup/rename with rollback only after `tx.commit()` succeeds—so failed comparisons or write errors never pollute the ledger, a failed ledger commit never leaves `"bağımsız sınama"`-labelled outputs visible on disk without a persisted ledger entry, and a mid-publish rename error restores the prior outputs instead of leaving mixed versions (preserving the staging and `.backup` directories for manual recovery if rollback itself fails). Concurrent access across multiple server processes is serialized via an OS file lock (`dataset_split_ledger.jsonl.lock`).
   - If the same SHA-256 digest (even under a renamed file or a different `study_id`) appears in both calibration and validation — in either order, or via an explicit `calibration_sha256s` list — `leakage_detected = true`, a warning naming any prior study scope is emitted, and `independent_validation` becomes `false`.
   - When reading the ledger, only `NotFound` is treated as an empty ledger; any other I/O error fails explicitly. Malformed JSONL lines are never skipped silently: an explicit warning is emitted and the independent validation label is withheld (see §5.1 for recovery steps).
   - The independent validation label (`"bağımsız sınama"`) is granted **only** when `role == validation`, `leakage_detected == false`, `synthetic == false`, and the ledger contains no corrupt JSONL lines.
   - **Important — files later used for calibration:** If a file is first evaluated as `validation` (receiving `"bağımsız sınama"`) and is **subsequently** used as `calibration` (in the same or another `study_id`), previously saved or exported report artifacts (`report.md`, `comparison_report.json`, `comparison_report.html`, `user_import.json`) are **not retroactively rewritten**; the `"bağımsız sınama"` label in that older report becomes **invalid**. Verify the current ledger state or re-run the comparison before citing an earlier report.

### 5.1. Recovering from a Corrupt Ledger Line (`dataset_split_ledger.jsonl`)

If DetForge reports a corrupt JSONL line in `calibration/results/dataset_split_ledger.jsonl`, **do not delete the entire ledger file** to clear the warning—deleting it erases prior calibration/validation history and can mask real data leakage. Instead, recover it safely:

1. **Stop active writers and create a backup:** Stop `df-server` (or verify no comparison process holds `calibration/results/dataset_split_ledger.jsonl.lock`) and copy `calibration/results/dataset_split_ledger.jsonl` to a timestamped backup file (e.g., `dataset_split_ledger.jsonl.bak`) before editing.
2. **Inspect the cited 1-based line number(s):** Open `calibration/results/dataset_split_ledger.jsonl` at the line number(s) listed in the warning and identify the defect—for example, a truncated write after a crash, two JSON objects concatenated without a newline, a malformed 64-hex `sha256`, or an invalid `study_id` (must be 1–64 ASCII `[A-Za-z0-9_-]` characters).
3. **Repair or quarantine only the corrupt line(s):**
   - **If the original entry is unambiguously recoverable** (e.g., two valid JSON objects joined on one line, or exact `sha256`, `role` (`"calibration"` / `"validation"`), `file_name`, `study_id`, `endpoint`, and `unix_time_s` can be verified from the backup or archived `user_import.json` / `comparison_report.json`): restore it as one valid single-line JSON object per entry:
     ```json
     {"sha256":"<64-hex>","role":"calibration","file_name":"...","study_id":"...","endpoint":"/api/user-compare","unix_time_s":1700000000}
     ```
   - **If the line is irreparably truncated/garbled and its original digest or role cannot be recovered:** keep all valid lines intact and move only the corrupt line out of the ledger into a separate quarantine/audit log (e.g., `calibration/results/dataset_split_ledger.corrupt.log`). If the lost entry might have been a prior `calibration` run, re-record that measurement's SHA-256 as `calibration` (or pass it in `calibration_sha256s` on future validation checks); if prior calibration usage cannot be verified, do **not** claim `"bağımsız sınama"` for files from that study.
4. **Validate UTF-8 and JSONL syntax, then re-check:** Verify the edited file is valid UTF-8 and every non-empty line parses as JSON (`python3 -c "import json; [json.loads(l) for l in open('calibration/results/dataset_split_ledger.jsonl', encoding='utf-8') if l.strip()]"`). Restart `df-server` and run a read-only check (`POST /api/user-compare` with an empty `run_id` and `dataset_role: "validation"`) to confirm the corrupt-line warning is cleared before running new comparisons.

---

## 6. Code-Enforced Limits

| Limit / Rule | Value / Behavior |
|---|---|
| HTTP request body (`MAX_BODY_BYTES`) | `24 MiB` maximum (exceeding returns HTTP `413`). |
| ANSI N42.42 channel count (`MAX_SPECTRUM_CHANNELS`) | Up to `1,000,000` channels (including `CountedZeroes` expansion). |
| Event-list comparison (`/api/user-compare`, `compare`) | Measured spectrum requires `≥ 10` channels and positive total counts; simulation requires `≥ 100` positive (`> 0`) events. |
| Binned spectrum comparison (`/api/exp-compare`, `compare_binned_spectrum`) | Both spectra require `≥ 2` bins, finite non-negative counts, and strictly increasing axes. |
| Waveform comparison (`compare_waveform`) | Requires `≥ 2` samples (`≥ 4` samples with non-zero baseline std for automatic `estimated_noise`), strictly increasing time axis, and non-empty time overlap. |
| `peak_half_width` | Finite and strictly inside `(0, 1)` (default `0.15`). |
| `study_id` | 1–64 ASCII `[A-Za-z0-9_-]` characters (default `"default"`). |
| `run_id` | ASCII `[A-Za-z0-9_-]` only (path traversal rejected). |
| `calibration_sha256s` | 64-hex-character SHA-256 strings; requires `dataset_role` to be set. |
| HTML report safety | All dynamic and user strings are escaped via `escape_html`; zero `<script>` tags; embedded `Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; img-src data:;`. |

---

## 7. When Not to Trust the Result

Do **not** treat the reported $\chi^2/\mathrm{ndf}$, peak difference, or validation badge as authoritative when any of the following apply:

1. **Synthetic example data (`NOT A MEASUREMENT`):** Example files only test the software pipeline; they provide no physical validation.
2. **Data leakage, corrupt/deleted ledger, or retroactive calibration reuse:** If `leakage_detected = true` or a corrupt JSONL ledger warning is present, the comparison is not an independent validation (see §5.1 for corrupt-line recovery steps). In addition, if a file initially reported as `"bağımsız sınama"` is **later used as calibration data**, the label inside that earlier static report is not retroactively updated and becomes **invalid**—do not cite the older report as independent validation. Deleting `calibration/results/dataset_split_ledger.jsonl` also erases prior split history.
3. **Photopeak alignment enabled (`align_photopeak = true`):** $\Delta\mu = 0$ is true by construction; real gain or calibration offsets are absorbed into `scale`. Misidentifying which peak is the photopeak (e.g., a low-energy noise edge or a different isotope line) will rescale the entire spectrum incorrectly.
4. **Setup mismatch with the simulation run:** The gate verifies that setup form fields are filled and plausible, not that your typed crystal/sensor/bias/temperature physically match the selected archived `run_id` project.
5. **Low-count bins and `ndf = 0`:** In bins with very few counts (e.g., `< 5`), the normal/Poisson variance approximation ($\sigma_i^2 = m_i + \text{norm}^2 s_i$) is inaccurate; when active bins drop to `≤ k`, `ndf = 0` and $\chi^2/\mathrm{ndf}$ is undefined.
6. **High-statistics systematic differences or inflated user errors:** At very high count statistics, minor background, dead-time/pile-up, scattering geometry, or nonlinearity mismatches can drive $\chi^2/\mathrm{ndf} \gg 1$. Conversely, overly large `user_uncertainty` values can mask real model errors.
7. **Binned KS $p$-value:** The Kolmogorov–Smirnov test assumes continuous distributions; on coarsely binned histograms, the $p$-value is approximate and conservative.
8. **`direct_fallback` peak estimates:** When a report warns that `direct_fallback` was used, the 5-parameter Gaussian fit did not succeed; `position_err` is reported as `0`, and FWHM is unreliable on asymmetric tails or overlapping peaks.
9. **Ignored inter-bin covariance after conservative rebinning:** Whenever simulated and measured bin edges do not coincide (differing/non-integer bin widths, shifted edges, or `align_photopeak = true` axis rescaling), source bins split across adjacent destination bins induce positive off-diagonal covariance ($\mathrm{Cov}(s_i, s_{i'}) = \sum_j f_{i,j} f_{i',j} c_j > 0$). Because the reported $\chi^2$, $\chi^2/\mathrm{ndf}$, and `pull` use only diagonal bin variances and **ignore** this inter-bin covariance, do not interpret $\chi^2/\mathrm{ndf}$ as an exact independent-bin statistic when the rebinning covariance warning is present.
10. **Non-pre-pulse waveform baseline under `EstimatedNoise`:** Without `user_uncertainty`, `EstimatedNoise` estimates $\sigma$ from the first $n_{\text{bl}}$ samples. If the pulse peak, leading edge, or a prior pile-up tail intrudes into that prefix (flagged by an `EstimatedNoise` warning in the report), $\sigma$ is artificially inflated and $\chi^2/\mathrm{ndf}$ is underestimated; supply per-sample `user_uncertainty` instead.
11. **Unsubtracted background, clipping/saturation, or mismatched live times:** Comparing raw spectra without background subtraction or dead-time corrections biases `live_time` and `none` normalizations.
12. **External laboratory validation:** This workflow is `experimental`; it is verified by unit and regression tests (hand-calculable spectra, conservative rebinning, split leakage detection, XSS escaping), whereas broad blind laboratory benchmark accuracy for this UI workflow is **NOT MEASURED**.
