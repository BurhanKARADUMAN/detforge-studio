# Board Simulation — User Guide (`df-pcb::sim`)

This page documents the **Simulation** panel in the **PCB Design** tab and its server endpoints (`/api/pcb/sim/*`): supply-rail voltage drop, steady-state board temperature, power tree, SiPM operating-point / pulse / CTR impact, and re-solve-verified recommendations.

> **Validation status:** All outputs are numerical calculations and are **not validated by measurement** (comparison against thermal imaging, thermocouples, 4-wire Kelvin voltage drop, or bench SiPM CTR measurements: **NOT MEASURED**). The timing model **FAILED** the KS.1, KS.4, KS.6 and KS.9 blind tests; CTR values are mostly optimistic for small crystals.

Related pages: [PCB Editor](pcb-editor.md) · [Interactive PCB design](pcb.md) · [Türkçe](../pcb-simulasyon.md)

---

## 1. Overview and five tabs

The **Simulation** button in the editor top bar opens a five-tab panel on the right. Inputs are saved inside the board document (`simulation` field) and undone/redone together with board edits (`Ctrl+Z` / `Ctrl+Y`).

| Tab | Server endpoint | Outputs |
|---|---|---|
| **Drop** | `POST /api/pcb/sim/dc` | Supply or return rail voltage drop (`mV`), load voltage (`V`), copper Joule loss (`W`), current density (`A/mm²`, peak and 99th percentile), via currents, 2D/3D colour map |
| **Heat** | `POST /api/pcb/sim/thermal` | Steady-state board temperature (min / mean / max), under-package and junction temperature (when `θ_JB` is supplied), optional coupled DC copper loss, energy balance error, 2D/3D temperature map |
| **Power tree** | `POST /api/pcb/sim/power-tree` | Voltage, current, loss, system efficiency, and current / dropout / voltage limit violations across sources, regulators (LDO, Buck, Boost, Buck-Boost), and loads |
| **SiPM** | `POST /api/pcb/sim/detector` | Individual and combined impact of heat, supply drop, and input-net parasitics on breakdown voltage, overvoltage, gain, PDE, dark count rate, energy peak, and CTR |
| **Advice** | `POST /api/pcb/sim/advice` | Recommendations concretely applied to a copy of the board or power tree, re-solved on the same grid pitch, checked for conservation and DRC, and kept only when they strictly improve the target metric |

Literature-sourced convection intervals come from `GET /api/pcb/sim/references`.

### Input contract, maps, and staleness

- **No invented defaults:** Every field starts empty. Missing inputs fail with HTTP `422` and `eksik girdi: <field>` naming the exact field; no placeholder value is substituted.
- **Single value or interval:** Numeric fields accept either a single value (`0.05`) or an interval (`0.03..0.05`). Intervals are evaluated at corner combinations and reported as `[min, max]` spans.
- **2D and 3D colour maps:** Choose *Voltage*, *Current density*, or *Temperature* in the **Map** menu. The map heading states which end of an interval solve is displayed (e.g., *hottest case, h lower bound*), and when multiple thermal cases are solved a **Hottest / Coldest** selector switches between the two ends. An **Opacity** slider (default `65%` for temperature) keeps copper traces visible and selectable beneath the heatmap. Hovering the board displays the solved value beside the pointer and on the colour scale. In **Preview** (`Alt+3`), the same map paints onto the realistic 2D view and the outer faces of the 3D board (`F.Cu` top, `B.Cu` bottom) with translucent component bodies.
- **Staleness (`OUT OF DATE`):** Any input or board edit marks existing results and maps **OUT OF DATE** and disables **Apply** on stale advice. Re-computing or pressing `Ctrl+Z` restores validity.

---

## 2. Physics models and equations

### 2.1 DC voltage drop (`sim::dc`)

Each copper layer is discretized as a 2D conducting sheet built from the true track, pad, and filled-zone outlines. Copper resistivity follows the linear law:

$$\rho(T) = \rho_{20}\bigl[1 + \alpha (T - 20\,^\circ\text{C})\bigr], \qquad \alpha = 0.00393\;\text{K}^{-1} \quad (T \ge -200\,^\circ\text{C})$$

Plated via and through-hole barrels connect layer mid-planes as lumped cylindrical plating resistances:

$$R_{\text{via}} = \frac{L}{\sigma \, \pi \, t_{\text{plate}} (d_{\text{drill}} - t_{\text{plate}})}, \qquad t_{\text{plate}} \le \frac{d_{\text{drill}}}{2}$$

Every solve reports current conservation (`current_balance_rel`), power conservation (`power_balance_rel`), and sensitivity to a grid twice as coarse (`coarse_grid_change_rel`).

### 2.2 Steady-state thermal solver and DC–thermal coupling (`sim::thermal`)

The layered-plate finite-volume model combines local in-plane copper coverage $f_{\text{Cu}}$ with each layer's share of FR-4 dielectric:

$$k_{\text{sheet}} = f_{\text{Cu}} \, k_{\text{Cu}} \, t_{\text{Cu}} + k_{\text{diel},xy} \, t_{\text{diel}}$$

Through-plane (z) heat transfer couples adjacent copper sheets across the dielectric thickness and through plated via / through-hole copper barrels. Outer faces reject heat via convection and nonlinear Stefan–Boltzmann radiation ($\sigma = 5.670374419 \times 10^{-8}\;\text{W}/(\text{m}^2\text{K}^4)$, CODATA 2018):

$$q''_{\text{surf}} = h (T - T_{\text{amb}}) + \varepsilon \sigma \bigl(T_K^4 - T_{\text{amb},K}^4\bigr)$$

- **Sourced convection ranges (`GET /api/pcb/sim/references`):**
  - Free convection in gases: `2..25 W/(m²·K)`
  - Forced convection in gases: `25..250 W/(m²·K)`
  - Source: Bergman, Lavine, Incropera & DeWitt, *Fundamentals of Heat and Mass Transfer*, 7th ed., Table 1.1.
- **Junction temperature:** When datasheet $\theta_{JB}$ is supplied, $T_j = T_{\text{board}} + P \, \theta_{JB}$.
- **Bidirectional DC–thermal coupling (`dc_nets`):** Copper Joule losses from `sim::dc` heat the copper layers and the spatially varying board temperature feeds back into local $\rho(T)$ via Picard fixed-point iteration until $\Delta T \le 10^{-4}\;\text{K}$ and relative copper power change $\le 10^{-6}$ (aborts with an error on thermal runaway $T > 500\,^\circ\text{C}$ or non-convergence after 50 iterations).

### 2.3 Power tree (`sim::power_tree`)

- **LDO (linear):** $I_{\text{in}} = I_{\text{out}} + I_q$, $P_{\text{loss}} = (V_{\text{in}} - V_{\text{out}}) I_{\text{out}} + V_{\text{in}} I_q$, dropout margin $V_{\text{in}} - V_{\text{out}} - V_{\text{dropout}}$.
- **Switching (Buck, Boost, Buck-Boost):** $I_{\text{in}} = \frac{V_{\text{out}} I_{\text{out}}}{\eta V_{\text{in}}} + I_q$, $P_{\text{loss}} = V_{\text{in}} I_{\text{in}} - V_{\text{out}} I_{\text{out}}$.
- Every solved corner checks Kirchhoff current conservation at each node and global power conservation ($P_{\text{sources}} = P_{\text{loads}} + P_{\text{reg}} + P_{\text{line}}$).

### 2.4 Effect on the SiPM and detector chain (`sim::detector`, `sim::detector_chain`)

No second SiPM model is introduced; the existing `/api/chain/v1` and `/api/run` routes are evaluated at the board-shifted operating point:

$$V_{\text{ov}} = V_{\text{bias}} - V_{\text{loss}} - V_{\text{br}}(T_0) - k_{V_{\text{br}}} (T_{\text{SiPM}} - T_0)$$

Contributions are evaluated both individually (**Heat only**, **Supply drop only**, **Parasitics only**) and together (**All enabled contributions**) against the bare chain. When `breakdown_coeff` ($dV_{\text{br}}/dT$) or `dark_rate_doubling_k` is omitted, catalog parameters are used; if absent from the catalog, the affected dark-count metric is left empty and listed in `missing`.

### 2.5 Re-solve-verified advice (`sim::advice`)

Every candidate edit is applied to a cloned board or power tree, zones are refilled identically to the baseline, the board is validated and checked error-by-error by DRC (`adds_or_worsens_drc`), re-solved on the **same grid pitch**, and verified for current/energy conservation. Candidates that fail DRC or do not strictly improve the target metric are discarded and never shown:

- **DC:** widen tracks (`WidenTracks`), parallel via beside highest-loss via (`AddParallelVias`), upgrade copper layers to 2 oz / `0.070 mm` (`IncreaseCopperThickness`).
- **Thermal:** thermal via array under hottest powered part (`AddThermalVias`, only when `via_plating_mm` is supplied), copper pour on lowest-coverage layer (`AddCopperPour`), 2 oz copper (`IncreaseCopperThickness`).
- **Power tree:** replace LDO with switching Buck using user-sourced efficiency/dropout/$I_q$ (`ReplaceLdoWithBuck`, skipped unless source and parameters are provided). Every LDO → Buck recommendation warns that switching ripple and noise can disturb SiPM bias and timing and marks the noise impact as **NOT MEASURED**; when the rail feeds a SiPM or preamplifier, the recommendation is additionally flagged as **loss only**.

> Before/after numbers on an advice card are computed at the baseline grid pitch. After clicking **Apply**, a fresh run picks its own automatic grid pitch for the updated board and may differ slightly.

---

## 3. End-to-end acceptance workflow (SiPM + TIA board)

The following end-to-end flow is exercised live in the browser by `tools/playwright_sim_e2e.py`; the DC, power-tree, thermal, and SiPM operating-point quantities listed in the table below (`V_br`, `V_ov`, `gain`, `q_1pe`, `PDE`, `DCR`) are compared against independent pure-Python reference solvers in `tools/sim_independent_check.py` within pre-registered tolerances (all inputs are illustrative, not measurements). Independent Python comparison of timing (`ctr_leading_edge_ps`, `ctr_cfd_ps`) and energy peak (`energy_peak_mv`) is **NOT MEASURED**; those quantities are checked for post-advice improvement direction only:

1. Start from the built-in 2-layer SiPM + TIA carrier and add a hot LDO regulator (`U_REG`, `5 V -> 1.8 V`, `0.22 A`, `max_current_a = 0.5 A`, loss `0.729 W`) beside `D_SIPM` plus a deliberately thin (`0.15 mm`) supply trace (`V_SUP_THIN`: `U_REG.1 -> TP_SUP.1`) carrying the exact same `0.22 A` with 0 DRC errors, so power tree, DC drop, and coupled thermal share one consistent physical operating point (`1.8 V / 0.22 A`).
2. **Drop** tab shows the voltage drop and colour map along the thin supply rail.
3. **Power tree** computes the LDO loss (`0.729 W`); **Heat** solves the board hotspot (`U_REG` + `X_TIA` + coupled `V_SUP_THIN` copper Joule heating).
4. **SiPM** couples `D_SIPM.K` pad temperature, coupled `V_SUP_THIN` (`TP_SUP.1`) drop, and `det_in` parasitics to show overvoltage/gain/PDE loss, dark-count rise, and CTR degradation. *(Scenario assumption: `V_SUP_THIN` is not electrically wired to the SiPM bias circuit on the board and `TP_SUP` is an isolated test pad; subtracting its drop from `V_ov` via `rail: "supply"` is an explicit manual mapping.)*
5. **Advice** verifies and applies track widening, board thermal improvement (copper pour / thermal vias / 2 oz), and LDO → Buck replacement (`0.729 W -> 0.059 W`); the new Buck loss is fed back into Heat.
6. Re-solving confirms all three quantities move in the right direction: supply drop decreases, hotspot and SiPM temperatures drop, SiPM overvoltage / gain / PDE recover, and CTR improves.

### Pre-registered independent Python comparison tolerances

| Domain | Compared quantity | Tolerance |
|---|---|---|
| DC | `drop_mv`, `copper_power_w`, widening ratio `after/before` | relative error `<= 5.0%` |
| DC | `p99_density_a_mm2` (independent 2D FVM current density) | relative error `<= 10.0%` |
| DC (independent solver self-check) | Linear residual `||b - Ax|| / ||b||` and source-face current balance | `<= 1e-10` and `<= 1e-6` |
| Power tree | Loss, input current, efficiency, junction temperature | relative error `<= 1e-6` |
| Thermal | Mean temperature rise $T_{\text{mean}} - T_{\text{amb}}$ | relative error `<= 5.0%` |
| Thermal | Peak / part / `D_SIPM.K` pad temperature rise | relative error `<= 8.0%` |
| Thermal | Coupled copper power `copper_power_w` | relative error `<= 6.0%` |
| SiPM | Direct operating-point consistency (`V_br`, `V_ov`, `gain`, `q_1pe`, `PDE`, `DCR`) | relative error `<= 1e-6` |
| SiPM | End-to-end with independent Python thermal + DC (`V_br` / `V_ov`, `gain`, `PDE`) | relative error `<= 0.5%` / `<= 4.0%` |
| SiPM timing & energy | `ctr_leading_edge_ps`, `ctr_cfd_ps`, `energy_peak_mv` | Independent comparison: **NOT MEASURED** (direction check only) |

---

## 4. Assumptions list

Every response returns its active assumptions in the `assumptions` array:

- **DC:** Standalone DC assumes uniform copper temperature across the net (spatially varying `T` requires thermal coupling); terminal pads are equipotential (zero solder/lead resistance); connector, cable, contact, and series-component resistances are excluded; via barrels have no hole fill.
- **Thermal:** Steady-state only (no transient warm-up); component power is uniform over the footprint courtyard (or pad bounding box); unclamped board edges are adiabatic; through-thickness thermal resistance of the thin outer solder mask is neglected; ambient air and radiation enclosure share `ambient_c`; interval outputs are extremes of jointly chosen corner cases (not strict global bounds for conductivity or plating).
- **Power tree:** Steady-state DC only (switching ripple, inrush current, and dynamic load steps are not modelled); zero feed-line drop unless explicitly supplied; beyond 8 active interval dimensions, grouped extreme-axis corners are evaluated (not guaranteed global bounds; warned explicitly).
- **SiPM:** Uniform temperature over the active SiPM face; when direct temperature effects are enabled, the preamplifier feedback resistor shares the SiPM temperature because the detector chain has one temperature parameter; supply loss is mapped manually from the user-selected net/load pad (board netlist continuity to the SiPM bias pin is not verified — in the SM.6 acceptance scenario `V_SUP_THIN` / isolated test pad `TP_SUP` is subtracted from `V_ov` under this explicit assumption) and is static (no feedback from thermal dark-current growth into rail drop); input-net parasitics alter pulse shape and timing only (not energy peak, gain, or noise); `pde_saturation_voltage_v` is an unvalidated model parameter.
- **Not modelled with temperature (`NOT MEASURED`):** Temperature dependence of crystal light yield, quenching resistor, SPTR, and pulse time constants is not modelled.

---

## 5. Limits and when not to trust results

- **Physical measurement validation:** **NOT MEASURED.** Do not substitute these calculations for thermal imaging, thermocouple measurements, or bench SiPM/CTR characterization.
- **Timing / CTR:** All of the KS.1, KS.4, KS.6 and KS.9 blind timing tests **FAILED**; CTR values are mostly optimistic for small crystals. The chain CTR does not include dark counts. Do not interpret changes smaller than the Monte Carlo statistical uncertainty (`ctr_*_stat`, `energy_peak_stat`) as real effects.
- **Current-density corner singularity:** Peak `max_density_a_mm2` diverges at sharp 90° inner copper corners under mesh refinement; use `p99_density_a_mm2` and inspect `coarse_grid_change_rel`.
- **Convection uncertainty:** `h` depends strongly on orientation, enclosure, and airflow. Avoid single arbitrary `h` values; supply a sourced interval (the solver warns on scalar `h`).
- **3D map display:** 3D preview maps outer faces (`F.Cu` top, `B.Cu` bottom) only; inspect inner layers of 4-layer boards via the 2D layer selector.
- **Battery life inputs:** Multi-state duty-profile battery runtime is available both on `POST /api/pcb/sim/power-tree` and via the *Battery source (runtime)* option in the Power tree tab; capacity, usable fraction, and duty profile come strictly from the user (no invented defaults).
- **Code-enforced solver and memory limits:**
  - DC: `MAX_GRID_NODES = 1,800,000` (auto target `250,000`), `MAX_TERMINALS = 500`, `grid_pitch_mm in [0.001, 5.0] mm`, `temperature_c in [-60, 200] °C`.
  - Thermal: `MAX_THERMAL_NODES = 1,200,000` (auto target `60,000`), peak memory cap `<= 500 MB`, `MAX_PARTS_INPUT = 2,000`, `grid_pitch_mm in [0.05, 10.0] mm`, thermal runaway abort `T > 500 °C`, at most `50` Picard iterations.
  - Power tree: `MAX_POWER_NODES = 1,000`, `MAX_DUTY_STATES = 256`, exact corner enumeration up to `8` interval dimensions.
  - SiPM chain: sensor temperature `200..350 K` (`-73.15..+76.85 °C`), positive overvoltage (`V_ov > 0`) required.
  - Advice: at most `24` candidates (default `12`), evaluated sequentially (`<= 500 MB`).
