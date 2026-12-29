//! Shared physical-range check for every numeric field of every POST body (AV.2).
//!
//! One table (`RULES`) names each physical field once with a physical lower/upper bound and a
//! unit; [`check_body`] walks the parsed JSON body (nested objects and arrays included) and
//! rejects the first value that is non-finite, outside its bound, or (catch-all) a floating-point
//! number larger than [`ABSURD`] in magnitude. The message names the field path, the given value,
//! the valid interval and the unit, in English and Turkish.
//!
//! Bounds are chosen for the physics of the quantity, not for the engine: they are the widest
//! range a real instrument, sample or circuit can have, so every shipped example and test stays
//! valid while `-1`, `1e308` and similar impossible values are refused.
//!
//! Deliberate non-rejections (see `.agent/devlog/AV.2.md` and `.agent/devlog/AV.3.md`):
//! - `counts` / `bg_counts` on `/api/spectroscopy-analyze` may be negative, because a
//!   background-subtracted (net) spectrum legitimately has negative bins; only magnitudes beyond
//!   +-1e15 counts (more than any counter can hold) are refused.
//! - `delta_t_ns` on `/api/spice-chain` is the signed arrival delay `t2 - t1` (Ch2 may arrive
//!   before Ch1, e.g. `-1 ns`), so small negative values are physically legitimate; values outside
//!   `[-13, 100] ns` are refused because `t1 = 15 ns` and `t2 = 15 + delta_t_ns` would otherwise
//!   be silently clamped at `2 ns` or miss the 140 ns transient window.

use serde_json::Value;
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

/// Catch-all magnitude for any floating-point JSON number without a specific rule. Nothing
/// measurable in this tool (length, time, charge, voltage, rate...) reaches 1e15 in SI-derived
/// units used here. Integers (seeds, ids, timestamps) are exempt.
pub const ABSURD: f64 = 1e15;

/// `(path, field, lo, hi, unit)`. `field` matches the last non-index key of the value's
/// path; `path` must equal the request path.
const RULES: &[(&str, &str, f64, f64, &str)] = &[
    // --- /api/imaging (checked in every mode: a stale value must not ride along unseen) ---
    ("/api/imaging", "voxel_mm", 0.5, 50.0, "mm"),
    ("/api/imaging", "energy_res_pct", 0.1, 20.0, "%"),
    ("/api/imaging", "muon_momentum_mev_c", 100.0, 1.0e6, "MeV/c"),
    ("/api/imaging/import-root", "voxel_mm", 0.5, 50.0, "mm"),
    ("/api/imaging/import-root", "energy_res_pct", 0.1, 20.0, "%"),
    (
        "/api/imaging/import-root",
        "muon_momentum_mev_c",
        100.0,
        1.0e6,
        "MeV/c",
    ),
    // --- resolution budget (also nested under `resolution_budget` in /api/uncertainty-budget) ---
    // Lower bounds are strictly positive where values divide photoelectrons Q/(G*e) or noise/photopeak
    // and match the compute_resolution_budget floors so 0 is rejected with 400 instead of silently
    // clamping or risking Inf/NaN.
    (
        "/api/resolution-budget",
        "total_resolution_pct",
        0.01,
        1000.0,
        "%",
    ),
    ("/api/resolution-budget", "photopeak_mv", 0.01, 1.0e6, "mV"),
    (
        "/api/resolution-budget",
        "baseline_noise_rms_mv",
        0.0,
        1.0e6,
        "mV",
    ),
    (
        "/api/resolution-budget",
        "mean_charge_pc",
        1e-3,
        1.0e9,
        "pC",
    ),
    (
        "/api/resolution-budget",
        "sensor_gain",
        1.0,
        1.0e9,
        "(dimensionless)",
    ),
    (
        "/api/resolution-budget",
        "excess_noise_factor",
        1.0,
        100.0,
        "(dimensionless)",
    ),
    (
        "/api/uncertainty-budget",
        "total_resolution_pct",
        0.01,
        1000.0,
        "%",
    ),
    ("/api/uncertainty-budget", "photopeak_mv", 0.01, 1.0e6, "mV"),
    (
        "/api/uncertainty-budget",
        "baseline_noise_rms_mv",
        0.0,
        1.0e6,
        "mV",
    ),
    (
        "/api/uncertainty-budget",
        "mean_charge_pc",
        1e-3,
        1.0e9,
        "pC",
    ),
    (
        "/api/uncertainty-budget",
        "sensor_gain",
        1.0,
        1.0e9,
        "(dimensionless)",
    ),
    (
        "/api/uncertainty-budget",
        "excess_noise_factor",
        1.0,
        100.0,
        "(dimensionless)",
    ),
    // --- /api/coinc (silent clamps of AV.1-era became rejections) ---
    ("/api/coinc", "det_x_mm", 1.0, 2000.0, "mm"),
    ("/api/coinc", "det_y_mm", 1.0, 2000.0, "mm"),
    ("/api/coinc", "det_thick_mm", 0.5, 500.0, "mm"),
    ("/api/coinc", "target_thick_mm", 1.0, 400.0, "mm"),
    ("/api/coinc", "pulse_stretch_ns", 1.0, 10_000.0, "ns"),
    ("/api/coinc", "comparator_prop_delay_ns", 0.0, 500.0, "ns"),
    ("/api/coinc", "min_and_overlap_ns", 0.1, 500.0, "ns"),
    ("/api/coinc", "mcu_capture_latency_us", 0.0, 10_000.0, "us"),
    ("/api/coinc", "rail_mv", 100.0, 20_000.0, "mV"),
    (
        "/api/coinc",
        "muon_momentum_mev_c",
        200.0,
        50_000.0,
        "MeV/c",
    ),
    // --- /api/coinc-vcd ---
    ("/api/coinc-vcd", "pulse_width_ns", 0.01, 1.0e6, "ns"),
    ("/api/coinc-vcd", "threshold_mv", 0.0, 20_000.0, "mV"),
    // --- /api/spice-chain ---
    ("/api/spice-chain", "charge_ch1_pc", 0.0, 1.0e6, "pC"),
    ("/api/spice-chain", "charge_ch2_pc", 0.0, 1.0e6, "pC"),
    ("/api/spice-chain", "delta_t_ns", -13.0, 100.0, "ns"),
    ("/api/spice-chain", "tau_rise_ns", 0.001, 1.0e6, "ns"),
    ("/api/spice-chain", "tau_decay_ns", 0.001, 1.0e6, "ns"),
    ("/api/spice-chain", "rf_ohm", 1.0, 1.0e9, "Ohm"),
    ("/api/spice-chain", "bw_mhz", 0.1, 1.0e5, "MHz"),
    ("/api/spice-chain", "vcc_v", 0.5, 100.0, "V"),
    ("/api/spice-chain", "threshold_mv", 0.0, 20_000.0, "mV"),
    ("/api/spice-chain", "noise_rms_mv", 0.0, 1.0e4, "mV"),
    // --- /api/chain/v1 (the board document has its own validation) ---
    ("/api/chain/v1", "size_mm", 0.5, 500.0, "mm"),
    ("/api/chain/v1", "bias_v", 1.0, 200.0, "V"),
    ("/api/chain/v1", "temperature_k", 200.0, 350.0, "K"),
    (
        "/api/chain/v1",
        "optical_collection_eff",
        0.01,
        1.0,
        "(fraction)",
    ),
    ("/api/chain/v1", "energy_kev", 1.0, 20_000.0, "keV"),
    ("/api/chain/v1", "events", 100.0, 20_000.0, "events"),
    ("/api/chain/v1", "rf_ohm", 1.0, 1.0e6, "Ohm"),
    ("/api/chain/v1", "bw_mhz", 1.0, 1.0e4, "MHz"),
    ("/api/chain/v1", "vcc_v", 0.6, 100.0, "V"),
    // --- /api/semi-mca (AV.3: engine clamped energy_kev.max(1.0) and ignored bad lifetimes) ---
    ("/api/semi-mca", "energy_kev", 1.0, 20_000.0, "keV"),
    ("/api/semi-mca", "events", 1.0, 100_000.0, "events"),
    ("/api/semi-mca", "tau_e_us", 1e-4, 1.0e6, "us"),
    ("/api/semi-mca", "tau_h_us", 1e-4, 1.0e6, "us"),
    ("/api/semi-mca", "enc_electrons", 0.0, 1.0e5, "electrons"),
    ("/api/semi-mca", "bins", 16.0, 256.0, "bins"),
    ("/api/semi-mca", "expected_thickness_um", 1.0, 1.0e6, "um"),
    // --- /api/fem-compare-czt (sibling semiconductor endpoint; negative bias_v is standard) ---
    ("/api/fem-compare-czt", "energy_kev", 1.0, 20_000.0, "keV"),
    ("/api/fem-compare-czt", "width_mm", 0.5, 500.0, "mm"),
    ("/api/fem-compare-czt", "thickness_mm", 0.05, 200.0, "mm"),
    ("/api/fem-compare-czt", "pixel_mm", 0.05, 200.0, "mm"),
    ("/api/fem-compare-czt", "pixel_pitch_mm", 0.05, 200.0, "mm"),
    ("/api/fem-compare-czt", "bias_v", -50_000.0, 50_000.0, "V"),
    ("/api/fem-compare-czt", "tau_e_us", 1e-4, 1.0e6, "us"),
    ("/api/fem-compare-czt", "tau_h_us", 1e-4, 1.0e6, "us"),
    (
        "/api/fem-compare-czt",
        "enc_electrons",
        0.0,
        10_000.0,
        "electrons",
    ),
    // --- /api/field-sim ---
    ("/api/field-sim", "edep_kev", 0.0, 1.0e6, "keV"),
    ("/api/field-sim", "depth_um", -1.0e5, 1.0e5, "um"),
    ("/api/field-sim", "bandwidth_mhz", 0.1, 1.0e5, "MHz"),
    // --- /api/spectro (unified on HTTP 400 for every physical-range violation) ---
    ("/api/spectro", "kev_per_channel", 1e-3, 100.0, "keV/ch"),
    ("/api/spectro", "e_offset_kev", -1_000.0, 1_000.0, "keV"),
    ("/api/spectro", "efficiency", 1e-6, 1.0, "(fraction)"),
    ("/api/spectro", "live_time_s", 1e-6, 1.0e8, "s"),
    ("/api/spectro", "detector_area_cm2", 1e-6, 1.0e6, "cm^2"),
    ("/api/spectro", "energy_tol_kev", 1e-3, 100.0, "keV"),
    (
        "/api/spectro",
        "false_alarm_threshold",
        1e-6,
        1.0,
        "(fraction)",
    ),
    // --- /api/spectroscopy-analyze (net spectra: negative counts are legitimate) ---
    (
        "/api/spectroscopy-analyze",
        "default_kev_per_mv",
        1e-6,
        1.0e4,
        "keV/mV",
    ),
    (
        "/api/spectroscopy-analyze",
        "counts",
        -1.0e15,
        1.0e15,
        "counts",
    ),
    (
        "/api/spectroscopy-analyze",
        "bg_counts",
        -1.0e15,
        1.0e15,
        "counts",
    ),
    ("/api/spectroscopy-analyze", "x_mv", -1.0e6, 1.0e7, "mV"),
    ("/api/spectroscopy-analyze", "bg_x_mv", -1.0e6, 1.0e7, "mV"),
    (
        "/api/spectroscopy-analyze",
        "bg_alpha",
        0.0,
        1.0e3,
        "(dimensionless)",
    ),
    (
        "/api/spectroscopy-analyze",
        "efficiency",
        0.0,
        1.0,
        "(fraction)",
    ),
    ("/api/spectroscopy-analyze", "live_time_s", 0.0, 1.0e9, "s"),
    (
        "/api/spectroscopy-analyze",
        "branching_ratio",
        0.0,
        1.0,
        "(fraction)",
    ),
    // --- /api/pcb-doc/* (PE.1 unified detforge.pcb/v2 document endpoints) ---
    ("/api/pcb-doc/new", "width_mm", 5.0, 2000.0, "mm"),
    ("/api/pcb-doc/new", "height_mm", 5.0, 2000.0, "mm"),
    ("/api/pcb-doc/new", "layers", 2.0, 4.0, "layers"),
    ("/api/pcb-doc/validate", "thickness_mm", 0.001, 20.0, "mm"),
    ("/api/pcb-doc/validate", "width", 0.01, 2000.0, "mm"),
    ("/api/pcb-doc/validate", "drill", 0.05, 50.0, "mm"),
    ("/api/pcb-doc/validate", "dia", 0.1, 200.0, "mm"),
    ("/api/pcb-doc/validate", "w", 0.01, 500.0, "mm"),
    ("/api/pcb-doc/validate", "h", 0.01, 500.0, "mm"),
    (
        "/api/pcb-doc/validate",
        "min_trace_width_mm",
        0.02,
        50.0,
        "mm",
    ),
    (
        "/api/pcb-doc/validate",
        "default_trace_width_mm",
        0.02,
        50.0,
        "mm",
    ),
    (
        "/api/pcb-doc/validate",
        "min_clearance_mm",
        0.02,
        50.0,
        "mm",
    ),
    (
        "/api/pcb-doc/validate",
        "edge_clearance_mm",
        0.0,
        50.0,
        "mm",
    ),
    (
        "/api/pcb-doc/validate",
        "epsilon_r",
        1.0,
        100.0,
        "(dimensionless)",
    ),
    ("/api/pcb-doc/convert", "width_mm", 0.1, 2000.0, "mm"),
    ("/api/pcb-doc/convert", "height_mm", 0.1, 2000.0, "mm"),
    ("/api/pcb-doc/convert", "thickness_mm", 0.001, 20.0, "mm"),
    ("/api/pcb-doc/convert", "drill", 0.05, 50.0, "mm"),
    ("/api/pcb-doc/convert", "dia", 0.1, 200.0, "mm"),
    ("/api/pcb-doc/convert", "w", 0.01, 500.0, "mm"),
    ("/api/pcb-doc/convert", "h", 0.01, 500.0, "mm"),
    (
        "/api/pcb-doc/convert",
        "min_trace_width_mm",
        0.02,
        50.0,
        "mm",
    ),
    (
        "/api/pcb-doc/convert",
        "default_trace_width_mm",
        0.02,
        50.0,
        "mm",
    ),
    ("/api/pcb-doc/convert", "min_clearance_mm", 0.02, 50.0, "mm"),
    (
        "/api/pcb-doc/convert",
        "epsilon_r",
        1.0,
        100.0,
        "(dimensionless)",
    ),
    // --- /api/assembly/check (MT.1 detector mechanical/optical assembly check) ---
    (
        "/api/assembly/check",
        "wall_thickness_mm",
        0.05,
        500.0,
        "mm",
    ),
    (
        "/api/assembly/check",
        "nominal_thickness_mm",
        0.0,
        100.0,
        "mm",
    ),
    (
        "/api/assembly/check",
        "ray_samples_per_opening",
        1.0,
        100.0,
        "rays",
    ),
    (
        "/api/assembly/check",
        "stl_sphere_rays",
        0.0,
        10_000.0,
        "rays",
    ),
    (
        "/api/assembly/enclosure-stl",
        "wall_thickness_mm",
        0.05,
        500.0,
        "mm",
    ),
];

/// Number formatting that stays short for 1e308 and 1e-300 (plain `{}` prints 300+ digits).
pub fn fmt_num(v: f64) -> String {
    if v != 0.0 && (v.abs() >= 1e9 || v.abs() < 1e-4) {
        format!("{v:e}")
    } else {
        format!("{v}")
    }
}

/// Bilingual (EN / TR) rejection text: field, given value, valid interval, unit.
pub fn range_message(field: &str, v: f64, lo: f64, hi: f64, unit: &str) -> String {
    let (g, l, h) = (fmt_num(v), fmt_num(lo), fmt_num(hi));
    let why_en = if v.is_finite() {
        "outside the valid range"
    } else {
        "not a finite number; valid range"
    };
    let why_tr = if v.is_finite() {
        "geçerli aralığın dışında"
    } else {
        "sonlu bir sayı değil; geçerli aralık"
    };
    format!(
        "EN: {field} = {g} is {why_en} [{l}, {h}] {unit}. \
         TR: {field} = {g} değeri {why_tr} [{l}, {h}] {unit}."
    )
}

/// Checks one scalar against `[lo, hi]` (finite required) and returns it, or the bilingual message.
pub fn check_range(name: &str, v: f64, lo: f64, hi: f64, unit: &str) -> Result<f64, String> {
    if v.is_finite() && v >= lo && v <= hi {
        Ok(v)
    } else {
        Err(range_message(name, v, lo, hi, unit))
    }
}

fn rule_for(path: &str, key: &str) -> Option<(f64, f64, &'static str)> {
    RULES
        .iter()
        .find(|(p, k, ..)| *k == key && path == *p)
        .map(|&(_, _, lo, hi, u)| (lo, hi, u))
}

fn walk(path: &str, trail: &mut String, key: &str, v: &Value) -> Result<(), String> {
    match v {
        Value::Number(n) => {
            let Some(f) = n.as_f64() else { return Ok(()) };
            if let Some((lo, hi, unit)) = rule_for(path, key) {
                check_range(trail, f, lo, hi, unit)?;
            } else if (n.is_f64()) && !key.contains("seed") && f.abs() > ABSURD {
                return Err(range_message(
                    trail,
                    f,
                    -ABSURD,
                    ABSURD,
                    "(any physical unit)",
                ));
            }
            Ok(())
        }
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                let keep = trail.len();
                trail.push_str(&format!(".{i}"));
                walk(path, trail, key, x)?;
                trail.truncate(keep);
            }
            Ok(())
        }
        Value::Object(m) => {
            for (k, x) in m {
                let keep = trail.len();
                if !trail.is_empty() {
                    trail.push('.');
                }
                trail.push_str(k);
                walk(path, trail, k, x)?;
                trail.truncate(keep);
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Checks every numeric field of a POST body for `path`. A body that is not JSON is passed
/// through: the endpoint's own parser reports that.
pub fn check_body(path: &str, body: &[u8]) -> Result<(), String> {
    let Ok(v) = serde_json::from_slice::<Value>(body) else {
        return Ok(());
    };
    walk(path, &mut String::new(), "", &v)
}

/// Maximum `background_rate_hz * coincidence_window_ns * 1e-9` (`B * tau`) so the low-rate
/// accidental coincidence formula `2 * tau * R1 * R2` remains valid.
pub const MAX_COINC_BTAU: f64 = 0.01;

/// Maximum expected coincidence timestamps (`events + expected_accidentals`) accepted by
/// `/api/coinc` before rejecting with HTTP 400.
///
/// `df_coinc_engine::run_coincidence_sim` stores true + accidental timestamps in a `Vec<f64>`
/// and clones it to compute histogram percentiles (~24 B/event peak after doubling + clone).
/// Capping the analytic upper bound at 2,000,000 keeps peak heap allocation under ~60 MB
/// (far below the 512 MB ceiling) while keeping all physically meaningful coincidence studies
/// untouched (at 50,000 primaries, 2M accidentals is already a 40:1 random-to-true ratio).
pub const MAX_COINC_EXPECTED_EVENTS: usize = 2_000_000;

/// Maximum primary events accepted by synchronous project endpoints (`/api/run`, `/api/sweep`,
/// `/api/sweep-2d`).
pub const MAX_PROJECT_SYNC_EVENTS: usize = 500_000;

/// Maximum MCA histogram bins accepted on project endpoints (`/api/run`, `/api/sweep`,
/// `/api/sweep-2d`).
pub const MAX_PROJECT_MCA_BINS: usize = 65_536;

/// Maximum structured FEM mesh cells (`nx * ny * nz`, or `s * s * nz` for solid cylinders)
/// accepted on server endpoints so tetrahedral assembly and sparse linear solves stay under
/// the 512 MiB request memory ceiling across all physics blocks.
///
/// At 24,000 cells (144,000 P1 tetrahedra), 3D linear elasticity (`Elasticity::solve`) holds
/// ~126 MB of per-element stress caches (`872 B/tet`) plus ~60–85 MB for the 3-DOF CSR matrix
/// and ~35–45 MB for IC(0), peaking around ~250–280 MB (well below 512 MiB); scalar
/// electrostatics/heat peaks around ~100–120 MB. (At 64,000 cells / 384,000 tets, linear
/// elasticity alone would exceed 600 MB.)
pub const MAX_FEM_MESH_CELLS: usize = 24_000;

/// Maximum P1 tetrahedra accepted in any FEM mesh (structured or Gmsh `.msh` v4):
/// matches `6 * MAX_FEM_MESH_CELLS` (Kuhn split of a structured hexahedral grid).
pub const MAX_FEM_MESH_TETS: usize = 6 * MAX_FEM_MESH_CELLS;

/// Maximum mesh nodes accepted in any FEM mesh (structured or Gmsh `.msh` v4), keeping 3-DOF
/// structural solves (`<= 196,608` DOFs) and sparse matrices well under 512 MiB.
pub const MAX_FEM_MESH_NODES: usize = 65_536;

/// Maximum boundary triangles (type 2 elements) accepted in a Gmsh `.msh` v4 file.
pub const MAX_FEM_MESH_FACES: usize = 96_000;

/// Maximum total element records accepted across all element types in a Gmsh `.msh` v4 file.
pub const MAX_FEM_MESH_ELEMENTS: usize =
    MAX_FEM_MESH_TETS + MAX_FEM_MESH_FACES + MAX_FEM_MESH_NODES;

/// Maximum Gmsh `.msh` ASCII file size read from disk (`24 MiB`), checked via `fs::metadata`
/// before reading any file bytes.
pub const MAX_FEM_GMSH_FILE_BYTES: u64 = 24 * 1024 * 1024;

/// Maximum 2D sweep grid cells (`values_x.len() * values_y.len()`).
pub const MAX_SWEEP_2D_CELLS: usize = 64;

/// Analytic upper bound on `true_coincidences + E[accidental_coincidences]` stored in `dts`
/// by `df_coinc_engine::run_coincidence_sim` for `cfg`.
///
/// Mirrors the engine's exact rate and equivalent live-time formulas (`T = N_true / R_true`,
/// where `N_true` cancels whenever `R_true > 1e-12`) using channel efficiencies `<= 1.0`.
pub fn coinc_expected_events_upper_bound(cfg: &df_coinc_engine::CoincConfig) -> f64 {
    use df_coinc_engine::{
        analytic_random_coincidence_hz, analytic_triple_random_hz, rect_solid_angle_sr, CoincMode,
    };
    use std::f64::consts::PI;

    let events = cfg.events as f64;
    let bg = cfg.background_rate_hz.max(0.0);
    let n_planes = match cfg.mode {
        CoincMode::MuonHodoscope => cfg.n_planes.clamp(2, 3),
        CoincMode::Pet511 => 2,
        CoincMode::MuonTomography => 4,
    };

    let (r1_max, r2_max, live_time_max_s) = match cfg.mode {
        CoincMode::MuonHodoscope | CoincMode::MuonTomography => {
            let area_cm2 = (cfg.det_x_mm * cfg.det_y_mm) / 100.0;
            let flux_per_s = cfg.muon_flux_cm2_min_sr.max(0.0) / 60.0;
            let r_muon_single = flux_per_s * area_cm2 * (PI / 2.0);
            let r1 = bg + r_muon_single;
            let t_max = if r_muon_single > 1e-12 {
                events / r_muon_single
            } else {
                0.0
            };
            (r1, r1, t_max)
        }
        CoincMode::Pet511 => {
            let d1 = (0.5 * cfg.separation_mm + cfg.source_offset_mm).max(1.0);
            let d2 = (0.5 * cfg.separation_mm - cfg.source_offset_mm).max(1.0);
            let om1 = rect_solid_angle_sr(cfg.det_x_mm, cfg.det_y_mm, d1);
            let om2 = rect_solid_angle_sr(cfg.det_x_mm, cfg.det_y_mm, d2);
            let om_c = om1.min(om2);
            let act = cfg.source_activity_bq.max(0.0);
            let r1 = bg + 2.0 * act * (om1 / (4.0 * PI));
            let r2 = bg + 2.0 * act * (om2 / (4.0 * PI));
            let r_true_max = act * (om_c / (2.0 * PI));
            let t_max = if r_true_max > 1e-12 {
                events / r_true_max
            } else {
                0.0
            };
            (r1, r2, t_max)
        }
    };

    let r_acc_max = if n_planes >= 3 {
        analytic_triple_random_hz(cfg.coincidence_window_ns, r1_max, r2_max, r2_max)
    } else {
        analytic_random_coincidence_hz(cfg.coincidence_window_ns, r1_max, r2_max)
    };

    events + r_acc_max * live_time_max_s
}

/// Checks composite rate and memory bounds on a parsed `/api/coinc` configuration before running
/// the simulation. Returns a bilingual (EN/TR) error naming the contributing fields and limit.
pub fn check_coinc_composite(cfg: &df_coinc_engine::CoincConfig) -> Result<(), String> {
    use df_coinc_engine::CoincMode;

    let btau = cfg.background_rate_hz * cfg.coincidence_window_ns * 1e-9;
    if !btau.is_finite() || btau > MAX_COINC_BTAU {
        return Err(format!(
            "EN: background_rate_hz x coincidence_window_ns must be <= {MAX_COINC_BTAU} \
             (accidental-rate validity); got {btau:.3e} \
             (background_rate_hz in [0, 100000] Hz, coincidence_window_ns in [0.01, 1000] ns). \
             TR: background_rate_hz x coincidence_window_ns <= {MAX_COINC_BTAU} olmalıdır \
             (rastlantısal hız geçerliliği); verilen {btau:.3e} \
             (background_rate_hz [0, 100000] Hz, coincidence_window_ns [0.01, 1000] ns)."
        ));
    }

    let expected_total = coinc_expected_events_upper_bound(cfg);
    if !expected_total.is_finite() || expected_total > MAX_COINC_EXPECTED_EVENTS as f64 {
        let est = fmt_num(expected_total);
        let fields = match cfg.mode {
            CoincMode::MuonHodoscope => format!(
                "events={}, coincidence_window_ns={}, background_rate_hz={}, \
                 det_x_mm={}, det_y_mm={}, n_planes={}",
                cfg.events,
                fmt_num(cfg.coincidence_window_ns),
                fmt_num(cfg.background_rate_hz),
                fmt_num(cfg.det_x_mm),
                fmt_num(cfg.det_y_mm),
                cfg.n_planes.clamp(2, 3),
            ),
            CoincMode::MuonTomography => format!(
                "events={}, coincidence_window_ns={}, background_rate_hz={}, \
                 det_x_mm={}, det_y_mm={}",
                cfg.events,
                fmt_num(cfg.coincidence_window_ns),
                fmt_num(cfg.background_rate_hz),
                fmt_num(cfg.det_x_mm),
                fmt_num(cfg.det_y_mm),
            ),
            CoincMode::Pet511 => format!(
                "events={}, coincidence_window_ns={}, background_rate_hz={}, \
                 source_activity_bq={}, separation_mm={}, source_offset_mm={}, \
                 det_x_mm={}, det_y_mm={}",
                cfg.events,
                fmt_num(cfg.coincidence_window_ns),
                fmt_num(cfg.background_rate_hz),
                fmt_num(cfg.source_activity_bq),
                fmt_num(cfg.separation_mm),
                fmt_num(cfg.source_offset_mm),
                fmt_num(cfg.det_x_mm),
                fmt_num(cfg.det_y_mm),
            ),
        };
        return Err(format!(
            "EN: composite coincidence event count (events + expected accidentals <= {est}) \
             exceeds the limit {MAX_COINC_EXPECTED_EVENTS} ({fields}); reduce events, \
             coincidence_window_ns, or rate parameters. \
             TR: bileşik çakışma olay sayısı (events + beklenen rastlantı <= {est}) \
             sınırı ({MAX_COINC_EXPECTED_EVENTS}) aşıyor ({fields}); events, \
             coincidence_window_ns veya hız parametrelerini azaltın."
        ));
    }

    Ok(())
}

/// Node and element counts extracted from a Gmsh `.msh` v4 ASCII file by streaming its headers
/// and block headers without materializing mesh coordinates or connectivity in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GmshMeshCounts {
    pub file_bytes: u64,
    pub nodes: usize,
    pub tets: usize,
    pub faces: usize,
}

fn next_non_empty_line<R: BufRead>(reader: &mut R, buf: &mut String) -> Result<bool, String> {
    loop {
        buf.clear();
        let n = reader
            .read_line(buf)
            .map_err(|e| format!("failed reading Gmsh mesh line: {e}"))?;
        if n == 0 {
            return Ok(false);
        }
        if !buf.trim().is_empty() {
            return Ok(true);
        }
    }
}

fn parse_msh_count(token: &str) -> Result<usize, String> {
    if let Ok(v) = token.parse::<usize>() {
        return Ok(v);
    }
    let f = token
        .parse::<f64>()
        .map_err(|_| format!("invalid numeric header token '{token}'"))?;
    if !f.is_finite() || f < 0.0 {
        return Err(format!("out-of-range numeric header token '{token}'"));
    }
    if f >= 1.0e15 {
        return Ok(usize::MAX);
    }
    Ok(f as usize)
}

fn gmsh_limit_err(path: &str, metric_en: &str, metric_tr: &str, got: u64, limit: u64) -> String {
    format!(
        "EN: physics.mesh (Gmsh '{path}') {metric_en} ({got}) exceeds the limit {limit}. \
         TR: physics.mesh (Gmsh '{path}') {metric_tr} ({got}) sınırı ({limit}) aşıyor."
    )
}

/// Validates a Gmsh `.msh` v4 ASCII file under `root` against file-size, node, tetrahedron,
/// boundary-face, and total-element ceilings before the FEM solver reads it into memory.
pub fn check_gmsh_mesh_file(root: &Path, rel_path: &str) -> Result<GmshMeshCounts, String> {
    if !df_schema::physics::safe_relative_path(rel_path) {
        return Err(format!(
            "EN: physics.mesh.path '{rel_path}' must be a relative path inside the project (no '..'). \
             TR: physics.mesh.path '{rel_path}' proje içinde göreli bir yol olmalıdır ('..' içeremez)."
        ));
    }
    let full = root.join(rel_path);
    let meta = std::fs::metadata(&full).map_err(|e| {
        format!(
            "EN: cannot read physics.mesh.path '{rel_path}': {e}. \
             TR: physics.mesh.path '{rel_path}' okunamadı: {e}."
        )
    })?;
    if !meta.is_file() {
        return Err(format!(
            "EN: physics.mesh.path '{rel_path}' must be a regular file. \
             TR: physics.mesh.path '{rel_path}' normal bir dosya olmalıdır."
        ));
    }
    let file_bytes = meta.len();
    if file_bytes > MAX_FEM_GMSH_FILE_BYTES {
        return Err(gmsh_limit_err(
            rel_path,
            "file size in bytes",
            "dosya boyutu (bayt)",
            file_bytes,
            MAX_FEM_GMSH_FILE_BYTES,
        ));
    }

    let file = File::open(&full).map_err(|e| {
        format!(
            "EN: cannot open physics.mesh.path '{rel_path}': {e}. \
             TR: physics.mesh.path '{rel_path}' açılamadı: {e}."
        )
    })?;
    let mut reader = BufReader::new(file.take(MAX_FEM_GMSH_FILE_BYTES + 1));
    let mut line = String::new();
    let mut seen_format = false;
    let mut total_entities = 0usize;
    let mut header_nodes = 0usize;
    let mut counted_nodes = 0usize;
    let mut tets = 0usize;
    let mut faces = 0usize;
    let mut counted_elems = 0usize;

    while next_non_empty_line(&mut reader, &mut line)? {
        match line.trim() {
            "$MeshFormat" => {
                if !next_non_empty_line(&mut reader, &mut line)? {
                    return Err(format!(
                        "EN: physics.mesh.path '{rel_path}' has a truncated $MeshFormat section. \
                         TR: physics.mesh.path '{rel_path}' eksik $MeshFormat bölümü içeriyor."
                    ));
                }
                let mut toks = line.split_whitespace();
                let ver = toks
                    .next()
                    .and_then(|t| t.parse::<f64>().ok())
                    .unwrap_or(f64::NAN);
                let fmt = toks
                    .next()
                    .and_then(|t| t.parse::<f64>().ok())
                    .unwrap_or(f64::NAN);
                if !(4.0..5.0).contains(&ver) {
                    return Err(format!(
                        "EN: physics.mesh.path '{rel_path}' must be Gmsh .msh version 4. \
                         TR: physics.mesh.path '{rel_path}' Gmsh .msh sürüm 4 olmalıdır."
                    ));
                }
                if fmt != 0.0 {
                    return Err(format!(
                        "EN: physics.mesh.path '{rel_path}' must be ASCII .msh format. \
                         TR: physics.mesh.path '{rel_path}' ASCII .msh biçiminde olmalıdır."
                    ));
                }
                seen_format = true;
            }
            "$Entities" => {
                if !next_non_empty_line(&mut reader, &mut line)? {
                    return Err(format!(
                        "EN: physics.mesh.path '{rel_path}' has a truncated $Entities section. \
                         TR: physics.mesh.path '{rel_path}' eksik $Entities bölümü içeriyor."
                    ));
                }
                let hdr: Vec<&str> = line.split_whitespace().collect();
                if hdr.len() < 4 {
                    return Err(format!(
                        "EN: physics.mesh.path '{rel_path}' has a malformed $Entities header. \
                         TR: physics.mesh.path '{rel_path}' geçersiz $Entities başlığı içeriyor."
                    ));
                }
                for tok in &hdr[..4] {
                    total_entities = total_entities.saturating_add(parse_msh_count(tok)?);
                }
                if total_entities > MAX_FEM_MESH_ELEMENTS {
                    return Err(gmsh_limit_err(
                        rel_path,
                        "entities",
                        "varlık sayısı",
                        total_entities as u64,
                        MAX_FEM_MESH_ELEMENTS as u64,
                    ));
                }
            }
            "$Nodes" => {
                if !next_non_empty_line(&mut reader, &mut line)? {
                    return Err(format!(
                        "EN: physics.mesh.path '{rel_path}' has a truncated $Nodes section. \
                         TR: physics.mesh.path '{rel_path}' eksik $Nodes bölümü içeriyor."
                    ));
                }
                let hdr: Vec<&str> = line.split_whitespace().collect();
                if hdr.len() < 2 {
                    return Err(format!(
                        "EN: physics.mesh.path '{rel_path}' has a malformed $Nodes header. \
                         TR: physics.mesh.path '{rel_path}' geçersiz $Nodes başlığı içeriyor."
                    ));
                }
                let blocks = parse_msh_count(hdr[0])?;
                let declared_nodes = parse_msh_count(hdr[1])?;
                header_nodes = header_nodes.max(declared_nodes);
                if declared_nodes > MAX_FEM_MESH_NODES {
                    return Err(gmsh_limit_err(
                        rel_path,
                        "nodes",
                        "düğüm sayısı",
                        declared_nodes as u64,
                        MAX_FEM_MESH_NODES as u64,
                    ));
                }
                for _ in 0..blocks {
                    if !next_non_empty_line(&mut reader, &mut line)? {
                        break;
                    }
                    if line.trim() == "$EndNodes" {
                        break;
                    }
                    let blk: Vec<&str> = line.split_whitespace().collect();
                    if blk.len() < 4 {
                        return Err(format!(
                            "EN: physics.mesh.path '{rel_path}' has a malformed $Nodes block header. \
                             TR: physics.mesh.path '{rel_path}' geçersiz $Nodes blok başlığı içeriyor."
                        ));
                    }
                    let n = parse_msh_count(blk[3])?;
                    counted_nodes = counted_nodes.saturating_add(n);
                    if counted_nodes > MAX_FEM_MESH_NODES {
                        return Err(gmsh_limit_err(
                            rel_path,
                            "nodes",
                            "düğüm sayısı",
                            counted_nodes as u64,
                            MAX_FEM_MESH_NODES as u64,
                        ));
                    }
                    let skip_lines = n.saturating_mul(2);
                    for _ in 0..skip_lines {
                        if !next_non_empty_line(&mut reader, &mut line)? {
                            break;
                        }
                        if line.trim_start().starts_with('$') {
                            return Err(format!(
                                "EN: physics.mesh.path '{rel_path}' has a truncated $Nodes block. \
                                 TR: physics.mesh.path '{rel_path}' eksik $Nodes bloğu içeriyor."
                            ));
                        }
                    }
                }
            }
            "$Elements" => {
                if !next_non_empty_line(&mut reader, &mut line)? {
                    return Err(format!(
                        "EN: physics.mesh.path '{rel_path}' has a truncated $Elements section. \
                         TR: physics.mesh.path '{rel_path}' eksik $Elements bölümü içeriyor."
                    ));
                }
                let hdr: Vec<&str> = line.split_whitespace().collect();
                if hdr.len() < 2 {
                    return Err(format!(
                        "EN: physics.mesh.path '{rel_path}' has a malformed $Elements header. \
                         TR: physics.mesh.path '{rel_path}' geçersiz $Elements başlığı içeriyor."
                    ));
                }
                let blocks = parse_msh_count(hdr[0])?;
                let declared_elems = parse_msh_count(hdr[1])?;
                if declared_elems > MAX_FEM_MESH_ELEMENTS {
                    return Err(gmsh_limit_err(
                        rel_path,
                        "elements",
                        "eleman sayısı",
                        declared_elems as u64,
                        MAX_FEM_MESH_ELEMENTS as u64,
                    ));
                }
                for _ in 0..blocks {
                    if !next_non_empty_line(&mut reader, &mut line)? {
                        break;
                    }
                    if line.trim() == "$EndElements" {
                        break;
                    }
                    let blk: Vec<&str> = line.split_whitespace().collect();
                    if blk.len() < 4 {
                        return Err(format!(
                            "EN: physics.mesh.path '{rel_path}' has a malformed $Elements block header. \
                             TR: physics.mesh.path '{rel_path}' geçersiz $Elements blok başlığı içeriyor."
                        ));
                    }
                    let ty = parse_msh_count(blk[2])?;
                    let n = parse_msh_count(blk[3])?;
                    counted_elems = counted_elems.saturating_add(n);
                    if counted_elems > MAX_FEM_MESH_ELEMENTS {
                        return Err(gmsh_limit_err(
                            rel_path,
                            "elements",
                            "eleman sayısı",
                            counted_elems as u64,
                            MAX_FEM_MESH_ELEMENTS as u64,
                        ));
                    }
                    if ty == 4 {
                        tets = tets.saturating_add(n);
                        if tets > MAX_FEM_MESH_TETS {
                            return Err(gmsh_limit_err(
                                rel_path,
                                "tetrahedra",
                                "dörtyüzlü (tetrahedron) sayısı",
                                tets as u64,
                                MAX_FEM_MESH_TETS as u64,
                            ));
                        }
                    } else if ty == 2 {
                        faces = faces.saturating_add(n);
                        if faces > MAX_FEM_MESH_FACES {
                            return Err(gmsh_limit_err(
                                rel_path,
                                "boundary faces",
                                "sınır yüzeyi sayısı",
                                faces as u64,
                                MAX_FEM_MESH_FACES as u64,
                            ));
                        }
                    }
                    for _ in 0..n {
                        if !next_non_empty_line(&mut reader, &mut line)? {
                            break;
                        }
                        if line.trim_start().starts_with('$') {
                            return Err(format!(
                                "EN: physics.mesh.path '{rel_path}' has a truncated $Elements block. \
                                 TR: physics.mesh.path '{rel_path}' eksik $Elements bloğu içeriyor."
                            ));
                        }
                    }
                }
            }
            _ => {}
        }
    }

    if reader.into_inner().limit() == 0 {
        return Err(gmsh_limit_err(
            rel_path,
            "file size in bytes",
            "dosya boyutu (bayt)",
            MAX_FEM_GMSH_FILE_BYTES + 1,
            MAX_FEM_GMSH_FILE_BYTES,
        ));
    }

    if !seen_format {
        return Err(format!(
            "EN: physics.mesh.path '{rel_path}' is missing a $MeshFormat header. \
             TR: physics.mesh.path '{rel_path}' $MeshFormat başlığını içermiyor."
        ));
    }

    Ok(GmshMeshCounts {
        file_bytes,
        nodes: counted_nodes.max(header_nodes),
        tets,
        faces,
    })
}

/// Exact cell count produced by `df_fem::mesh::box_mesh_with_pixel` along a pixel-aligned axis.
fn pixel_aligned_axis_cells(len: f64, pix: f64, n_target: usize) -> usize {
    let n_tot = n_target.max(4);
    let mut n_pix = ((n_tot as f64) * (pix / len)).round() as usize;
    n_pix = n_pix.clamp(2, n_tot.saturating_sub(2).max(2));
    let rem = n_tot.saturating_sub(n_pix);
    let n_side = (rem / 2).max(1);
    let base = n_side.saturating_mul(2).saturating_add(n_pix);
    if base.checked_add(1) == Some(n_tot) {
        n_pix = n_pix.saturating_add(1);
    }
    n_side.saturating_mul(2).saturating_add(n_pix)
}

/// Checks FEM mesh bounds on a project's optional `physics` block for every mesh kind:
/// `Box` (including pixel-aligned axis expansion and node ceiling), `Cylinder` (hollow and
/// solid `s = max(ntheta/4, 2)` expansion plus node ceiling), and `Gmsh` (streaming file-size,
/// node, tetrahedron, boundary-face, and total-element checks under `root`).
pub fn check_project_fem_cells(
    project: &df_schema::ProjectFile,
    root: &Path,
) -> Result<(), String> {
    if let Some(ph) = &project.physics {
        match &ph.mesh {
            df_schema::physics::MeshConfig::Box {
                size_mm,
                cells,
                pixel_anode_mm,
            } => {
                let nx_req = cells[0].max(1);
                let ny_req = cells[1].max(1);
                let nz = cells[2].max(1);
                let nx = match pixel_anode_mm {
                    Some([px, _]) if *px > 0.0 && *px < size_mm[0] => {
                        pixel_aligned_axis_cells(size_mm[0], *px, nx_req)
                    }
                    _ => nx_req,
                };
                let ny = match pixel_anode_mm {
                    Some([_, py]) if *py > 0.0 && *py < size_mm[1] => {
                        pixel_aligned_axis_cells(size_mm[1], *py, ny_req)
                    }
                    _ => ny_req,
                };
                let total = nx.saturating_mul(ny).saturating_mul(nz);
                if total > MAX_FEM_MESH_CELLS {
                    return Err(format!(
                        "EN: physics.mesh.cells product ({}x{}x{} -> {total}) exceeds the limit \
                         {MAX_FEM_MESH_CELLS}. \
                         TR: physics.mesh.cells çarpımı ({}x{}x{} -> {total}) sınırı \
                         ({MAX_FEM_MESH_CELLS}) aşıyor.",
                        cells[0], cells[1], cells[2], cells[0], cells[1], cells[2]
                    ));
                }
                let nodes = nx
                    .saturating_add(1)
                    .saturating_mul(ny.saturating_add(1))
                    .saturating_mul(nz.saturating_add(1));
                if nodes > MAX_FEM_MESH_NODES {
                    return Err(format!(
                        "EN: physics.mesh.cells ({}x{}x{}) generates {nodes} nodes, exceeding \
                         the limit {MAX_FEM_MESH_NODES}. \
                         TR: physics.mesh.cells ({}x{}x{}) {nodes} düğüm üretiyor; sınır \
                         ({MAX_FEM_MESH_NODES}) aşılıyor.",
                        cells[0], cells[1], cells[2], cells[0], cells[1], cells[2]
                    ));
                }
            }
            df_schema::physics::MeshConfig::Cylinder {
                r_inner_mm, cells, ..
            } => {
                let nz = cells[2].max(1);
                let (total, nodes) = if *r_inner_mm > 0.0 {
                    let nr = cells[0].max(1);
                    let nt = cells[1].max(3);
                    (
                        nr.saturating_mul(nt).saturating_mul(nz),
                        nr.saturating_add(1)
                            .saturating_mul(nt)
                            .saturating_mul(nz.saturating_add(1)),
                    )
                } else {
                    // `df_fem::mesh::cylinder_mesh` expands solid cylinders to `s x s x nz`
                    // cells where `s = (ntheta / 4).max(2)`.
                    let s = (cells[1] / 4).max(2);
                    (
                        s.saturating_mul(s).saturating_mul(nz),
                        s.saturating_add(1)
                            .saturating_mul(s.saturating_add(1))
                            .saturating_mul(nz.saturating_add(1)),
                    )
                };
                if total > MAX_FEM_MESH_CELLS {
                    return Err(format!(
                        "EN: physics.mesh.cells ({}x{}x{}) expands to {total} cells, exceeding \
                         the limit {MAX_FEM_MESH_CELLS}. \
                         TR: physics.mesh.cells ({}x{}x{}) {total} hücre üretiyor; sınır \
                         ({MAX_FEM_MESH_CELLS}) aşılıyor.",
                        cells[0], cells[1], cells[2], cells[0], cells[1], cells[2]
                    ));
                }
                if nodes > MAX_FEM_MESH_NODES {
                    return Err(format!(
                        "EN: physics.mesh.cells ({}x{}x{}) generates {nodes} nodes, exceeding \
                         the limit {MAX_FEM_MESH_NODES}. \
                         TR: physics.mesh.cells ({}x{}x{}) {nodes} düğüm üretiyor; sınır \
                         ({MAX_FEM_MESH_NODES}) aşılıyor.",
                        cells[0], cells[1], cells[2], cells[0], cells[1], cells[2]
                    ));
                }
            }
            df_schema::physics::MeshConfig::Gmsh { path, .. } => {
                check_gmsh_mesh_file(root, path)?;
            }
        }
    }
    Ok(())
}

/// Checks `source.events <= MAX_PROJECT_SYNC_EVENTS`.
pub fn check_project_sync_events(project: &df_schema::ProjectFile) -> Result<(), String> {
    if project.source.events > MAX_PROJECT_SYNC_EVENTS {
        return Err(format!(
            "EN: source.events = {} exceeds the limit {MAX_PROJECT_SYNC_EVENTS}. \
             TR: source.events = {} değeri sınırı ({MAX_PROJECT_SYNC_EVENTS}) aşıyor.",
            project.source.events, project.source.events
        ));
    }
    Ok(())
}

/// Checks `study.mca_bins <= MAX_PROJECT_MCA_BINS`.
pub fn check_project_mca_bins(project: &df_schema::ProjectFile) -> Result<(), String> {
    if project.study.mca_bins > MAX_PROJECT_MCA_BINS {
        return Err(format!(
            "EN: study.mca_bins = {} exceeds the limit {MAX_PROJECT_MCA_BINS}. \
             TR: study.mca_bins = {} değeri sınırı ({MAX_PROJECT_MCA_BINS}) aşıyor.",
            project.study.mca_bins, project.study.mca_bins
        ));
    }
    Ok(())
}

/// Checks composite memory ceilings (`source.events`, `study.mca_bins`, and `physics.mesh`
/// including `Box`, `Cylinder`, and `Gmsh` under `root`) for synchronous project endpoints
/// (`/api/run`, `/api/sweep`, `/api/sweep-2d`, `/api/fem-export-field`).
pub fn check_project_composite(
    project: &df_schema::ProjectFile,
    root: &Path,
) -> Result<(), String> {
    check_project_sync_events(project)?;
    check_project_mca_bins(project)?;
    check_project_fem_cells(project, root)?;
    Ok(())
}

/// Checks 2D sweep grid size (`values_x.len() * values_y.len() <= MAX_SWEEP_2D_CELLS`).
pub fn check_sweep_2d_composite(nx: usize, ny: usize) -> Result<(), String> {
    let total = nx.saturating_mul(ny);
    if total > MAX_SWEEP_2D_CELLS {
        return Err(format!(
            "EN: values_x x values_y grid size ({nx}x{ny} = {total}) exceeds the limit \
             {MAX_SWEEP_2D_CELLS}. \
             TR: values_x x values_y ızgara boyutu ({nx}x{ny} = {total}) sınırı \
             ({MAX_SWEEP_2D_CELLS}) aşıyor."
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coinc_composite_rejects_high_accidental_combinations_and_keeps_defaults() {
        // Default presets in all 3 modes pass cleanly.
        for cfg in [
            df_coinc_engine::CoincConfig::default_muon_hodoscope(),
            df_coinc_engine::CoincConfig::default_pet_511(),
            df_coinc_engine::CoincConfig::default_muon_tomography(),
        ] {
            assert!(check_coinc_composite(&cfg).is_ok(), "{:?}", cfg.mode);
        }

        // Exact 1.85 GB culprit from av1_bounds.rs: muon-hodoscope at edge values.
        let mut hodo = df_coinc_engine::CoincConfig::default_muon_hodoscope();
        hodo.events = 50_000;
        hodo.coincidence_window_ns = 100.0;
        hodo.background_rate_hz = 1e5;
        let err = check_coinc_composite(&hodo).unwrap_err();
        for needle in [
            "EN:",
            "TR:",
            "events",
            "coincidence_window_ns",
            "background_rate_hz",
            "det_x_mm",
            "det_y_mm",
            "2000000",
        ] {
            assert!(err.contains(needle), "`{needle}` missing in: {err}");
        }

        // PET high activity + close separation + wide window.
        let mut pet = df_coinc_engine::CoincConfig::default_pet_511();
        pet.events = 50_000;
        pet.det_x_mm = 100.0;
        pet.det_y_mm = 100.0;
        pet.separation_mm = 1.0;
        pet.source_activity_bq = 1e10;
        pet.coincidence_window_ns = 100.0;
        pet.background_rate_hz = 1e5;
        let err_pet = check_coinc_composite(&pet).unwrap_err();
        for needle in [
            "EN:",
            "TR:",
            "source_activity_bq",
            "separation_mm",
            "coincidence_window_ns",
            "events",
            "2000000",
        ] {
            assert!(err_pet.contains(needle), "`{needle}` missing in: {err_pet}");
        }

        // PET tiny nonzero activity + background -> huge equivalent live time.
        let mut pet_low = df_coinc_engine::CoincConfig::default_pet_511();
        pet_low.events = 50_000;
        pet_low.source_activity_bq = 1e-4;
        pet_low.separation_mm = 10_000.0;
        pet_low.coincidence_window_ns = 1_000.0;
        pet_low.background_rate_hz = 1e4;
        assert!(check_coinc_composite(&pet_low).is_err());

        // Muon tomography with tiny area -> huge equivalent live time.
        let mut tomo = df_coinc_engine::CoincConfig::default_muon_tomography();
        tomo.events = 50_000;
        tomo.det_x_mm = 10.0;
        tomo.det_y_mm = 10.0;
        tomo.coincidence_window_ns = 100.0;
        tomo.background_rate_hz = 1e5;
        assert!(check_coinc_composite(&tomo).is_err());
    }

    #[test]
    fn sweep_2d_composite_rejects_oversized_grid() {
        assert!(check_sweep_2d_composite(8, 8).is_ok());
        let e = check_sweep_2d_composite(9, 8).unwrap_err();
        for needle in ["EN:", "TR:", "values_x", "values_y", "64"] {
            assert!(e.contains(needle), "`{needle}` missing in: {e}");
        }
    }

    #[test]
    fn gmsh_mesh_file_checks_nodes_tets_faces_and_forged_headers() {
        let tmp = std::env::temp_dir().join(format!(
            "df_bounds_gmsh_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("meshes")).unwrap();

        // 1. Valid minimal 1-tet Gmsh v4 file passes and reports exact counts.
        let ok_msh = "$MeshFormat\n4.1 0 8\n$EndMeshFormat\n\
            $Nodes\n1 4 1 4\n3 1 0 4\n1\n2\n3\n4\n0 0 0\n1 0 0\n0 1 0\n0 0 1\n$EndNodes\n\
            $Elements\n2 2 1 2\n2 5 2 1\n1 1 2 3\n3 1 4 1\n2 1 2 3 4\n$EndElements\n";
        std::fs::write(tmp.join("meshes/ok.msh"), ok_msh).unwrap();
        let counts = check_gmsh_mesh_file(&tmp, "meshes/ok.msh").unwrap();
        assert_eq!(counts.nodes, 4);
        assert_eq!(counts.tets, 1);
        assert_eq!(counts.faces, 1);

        // 2. Declared node count exceeding MAX_FEM_MESH_NODES is rejected immediately.
        let too_many_nodes = format!(
            "$MeshFormat\n4.1 0 8\n$EndMeshFormat\n$Nodes\n1 {} 1 {}\n$EndNodes\n",
            MAX_FEM_MESH_NODES + 1,
            MAX_FEM_MESH_NODES + 1
        );
        std::fs::write(tmp.join("meshes/nodes.msh"), too_many_nodes).unwrap();
        let err = check_gmsh_mesh_file(&tmp, "meshes/nodes.msh").unwrap_err();
        for needle in [
            "EN:",
            "TR:",
            "physics.mesh",
            &MAX_FEM_MESH_NODES.to_string(),
        ] {
            assert!(err.contains(needle), "`{needle}` missing in: {err}");
        }

        // 3. Forged header (claims 4 nodes) with oversized block count is still rejected.
        let forged_nodes = format!(
            "$MeshFormat\n4.1 0 8\n$EndMeshFormat\n$Nodes\n1 4 1 4\n3 1 0 {}\n$EndNodes\n",
            MAX_FEM_MESH_NODES + 1
        );
        std::fs::write(tmp.join("meshes/forged.msh"), forged_nodes).unwrap();
        let err = check_gmsh_mesh_file(&tmp, "meshes/forged.msh").unwrap_err();
        assert!(err.contains(&MAX_FEM_MESH_NODES.to_string()), "{err}");

        // 4. Oversized tetrahedron block count is rejected.
        let too_many_tets = format!(
            "$MeshFormat\n4.1 0 8\n$EndMeshFormat\n\
             $Nodes\n1 4 1 4\n3 1 0 4\n1\n2\n3\n4\n0 0 0\n1 0 0\n0 1 0\n0 0 1\n$EndNodes\n\
             $Elements\n1 {} 1 {}\n3 1 4 {}\n$EndElements\n",
            MAX_FEM_MESH_TETS + 1,
            MAX_FEM_MESH_TETS + 1,
            MAX_FEM_MESH_TETS + 1
        );
        std::fs::write(tmp.join("meshes/tets.msh"), too_many_tets).unwrap();
        let err = check_gmsh_mesh_file(&tmp, "meshes/tets.msh").unwrap_err();
        for needle in ["EN:", "TR:", "tetrahedra", &MAX_FEM_MESH_TETS.to_string()] {
            assert!(err.contains(needle), "`{needle}` missing in: {err}");
        }

        // 5. Oversized boundary-face block count is rejected.
        let too_many_faces = format!(
            "$MeshFormat\n4.1 0 8\n$EndMeshFormat\n\
             $Elements\n1 {} 1 {}\n2 5 2 {}\n$EndElements\n",
            MAX_FEM_MESH_FACES + 1,
            MAX_FEM_MESH_FACES + 1,
            MAX_FEM_MESH_FACES + 1
        );
        std::fs::write(tmp.join("meshes/faces.msh"), too_many_faces).unwrap();
        let err = check_gmsh_mesh_file(&tmp, "meshes/faces.msh").unwrap_err();
        assert!(err.contains(&MAX_FEM_MESH_FACES.to_string()), "{err}");

        // 6. Traversal path is rejected.
        assert!(check_gmsh_mesh_file(&tmp, "../escape.msh").is_err());

        // 7. Truncated $Nodes block followed immediately by $Elements is rejected.
        let truncated_nodes = "$MeshFormat\n4.1 0 8\n$EndMeshFormat\n\
            $Nodes\n1 4 1 4\n3 1 0 4\n1\n$Elements\n1 1 1 1\n3 1 4 1\n1 1 2 3 4\n$EndElements\n";
        std::fs::write(tmp.join("meshes/trunc.msh"), truncated_nodes).unwrap();
        let err = check_gmsh_mesh_file(&tmp, "meshes/trunc.msh").unwrap_err();
        assert!(err.contains("EN:") && err.contains("TR:"), "{err}");

        // 8. Oversized file (> MAX_FEM_GMSH_FILE_BYTES) is rejected by metadata before reading.
        let oversized_path = tmp.join("meshes/oversized.msh");
        std::fs::File::create(&oversized_path)
            .unwrap()
            .set_len(MAX_FEM_GMSH_FILE_BYTES + 1)
            .unwrap();
        let err = check_gmsh_mesh_file(&tmp, "meshes/oversized.msh").unwrap_err();
        for needle in [
            "EN:",
            "TR:",
            "file size",
            &MAX_FEM_GMSH_FILE_BYTES.to_string(),
        ] {
            assert!(err.contains(needle), "`{needle}` missing in: {err}");
        }

        // 9. Oversized total elements via non-tet/non-face type (type 1 lines) is rejected.
        let too_many_elems = format!(
            "$MeshFormat\n4.1 0 8\n$EndMeshFormat\n\
             $Elements\n1 {} 1 {}\n1 1 1 {}\n$EndElements\n",
            MAX_FEM_MESH_ELEMENTS + 1,
            MAX_FEM_MESH_ELEMENTS + 1,
            MAX_FEM_MESH_ELEMENTS + 1
        );
        std::fs::write(tmp.join("meshes/elems.msh"), too_many_elems).unwrap();
        let err = check_gmsh_mesh_file(&tmp, "meshes/elems.msh").unwrap_err();
        assert!(err.contains(&MAX_FEM_MESH_ELEMENTS.to_string()), "{err}");

        // 10. Forged $Elements header (claims 1) with oversized tetrahedron block is rejected.
        let forged_elems = format!(
            "$MeshFormat\n4.1 0 8\n$EndMeshFormat\n\
             $Elements\n1 1 1 1\n3 1 4 {}\n$EndElements\n",
            MAX_FEM_MESH_TETS + 1
        );
        std::fs::write(tmp.join("meshes/forged_elems.msh"), forged_elems).unwrap();
        let err = check_gmsh_mesh_file(&tmp, "meshes/forged_elems.msh").unwrap_err();
        assert!(err.contains(&MAX_FEM_MESH_TETS.to_string()), "{err}");

        // 11. Missing $MeshFormat header is rejected.
        std::fs::write(
            tmp.join("meshes/no_fmt.msh"),
            "$Nodes\n0 0 0 0\n$EndNodes\n",
        )
        .unwrap();
        let err = check_gmsh_mesh_file(&tmp, "meshes/no_fmt.msh").unwrap_err();
        assert!(err.contains("$MeshFormat"), "{err}");

        // 12. Oversized $Entities header is rejected before reading entity lines.
        let huge_entities = format!(
            "$MeshFormat\n4.1 0 8\n$EndMeshFormat\n$Entities\n{} 0 0 0\n$EndEntities\n",
            MAX_FEM_MESH_ELEMENTS + 1
        );
        std::fs::write(tmp.join("meshes/entities.msh"), huge_entities).unwrap();
        let err = check_gmsh_mesh_file(&tmp, "meshes/entities.msh").unwrap_err();
        assert!(err.contains(&MAX_FEM_MESH_ELEMENTS.to_string()), "{err}");

        // 13. Repeated $Entities sections accumulate toward MAX_FEM_MESH_ELEMENTS.
        let half = MAX_FEM_MESH_ELEMENTS / 2 + 1;
        let split_entities = format!(
            "$MeshFormat\n4.1 0 8\n$EndMeshFormat\n\
             $Entities\n{half} 0 0 0\n$EndEntities\n\
             $Entities\n{half} 0 0 0\n$EndEntities\n"
        );
        std::fs::write(tmp.join("meshes/split_entities.msh"), split_entities).unwrap();
        let err = check_gmsh_mesh_file(&tmp, "meshes/split_entities.msh").unwrap_err();
        assert!(err.contains(&MAX_FEM_MESH_ELEMENTS.to_string()), "{err}");

        // 14. Directory path is rejected as non-regular file with bilingual message.
        let err = check_gmsh_mesh_file(&tmp, "meshes").unwrap_err();
        assert!(err.contains("EN:") && err.contains("TR:"), "{err}");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn project_fem_cells_enforces_24k_cap_and_gmsh_file_check() {
        let tmp = std::env::temp_dir().join(format!(
            "df_bounds_proj_fem_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("meshes")).unwrap();
        let raw = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../examples/fem_czt_pixelated.dfproj.json"),
        )
        .unwrap();
        let mut proj: df_schema::ProjectFile = serde_json::from_str(&raw).unwrap();

        // Exact MAX_FEM_MESH_CELLS (24,000 = 20 x 40 x 30) passes.
        if let Some(ph) = proj.physics.as_mut() {
            ph.mesh = df_schema::physics::MeshConfig::Box {
                size_mm: [10.0, 10.0, 5.0],
                cells: [20, 40, 30],
                pixel_anode_mm: None,
            };
        }
        assert!(check_project_fem_cells(&proj, &tmp).is_ok());

        // Just above MAX_FEM_MESH_CELLS (20 x 40 x 31 = 24,800) fails with 24000 limit.
        if let Some(ph) = proj.physics.as_mut() {
            ph.mesh = df_schema::physics::MeshConfig::Box {
                size_mm: [10.0, 10.0, 5.0],
                cells: [20, 40, 31],
                pixel_anode_mm: None,
            };
        }
        let err = check_project_fem_cells(&proj, &tmp).unwrap_err();
        assert!(err.contains(&MAX_FEM_MESH_CELLS.to_string()), "{err}");

        // Gmsh mesh check is enforced directly through check_project_fem_cells.
        let ok_msh = "$MeshFormat\n4.1 0 8\n$EndMeshFormat\n\
            $Nodes\n1 4 1 4\n3 1 0 4\n1\n2\n3\n4\n0 0 0\n1 0 0\n0 1 0\n0 0 1\n$EndNodes\n\
            $Elements\n1 1 1 1\n3 1 4 1\n1 1 2 3 4\n$EndElements\n";
        std::fs::write(tmp.join("meshes/ok.msh"), ok_msh).unwrap();
        if let Some(ph) = proj.physics.as_mut() {
            ph.mesh = df_schema::physics::MeshConfig::Gmsh {
                path: "meshes/ok.msh".into(),
                unit: "mm".into(),
            };
        }
        assert!(check_project_fem_cells(&proj, &tmp).is_ok());

        let bad_msh = format!(
            "$MeshFormat\n4.1 0 8\n$EndMeshFormat\n$Nodes\n1 {} 1 {}\n$EndNodes\n",
            MAX_FEM_MESH_NODES + 1,
            MAX_FEM_MESH_NODES + 1
        );
        std::fs::write(tmp.join("meshes/bad.msh"), bad_msh).unwrap();
        if let Some(ph) = proj.physics.as_mut() {
            ph.mesh = df_schema::physics::MeshConfig::Gmsh {
                path: "meshes/bad.msh".into(),
                unit: "mm".into(),
            };
        }
        let err = check_project_fem_cells(&proj, &tmp).unwrap_err();
        assert!(err.contains(&MAX_FEM_MESH_NODES.to_string()), "{err}");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn box_pixel_anode_expansion_is_bounded() {
        assert_eq!(pixel_aligned_axis_cells(10.0, 2.0, 1), 4);
        assert_eq!(pixel_aligned_axis_cells(10.0, 2.0, 100), 100);
        assert_eq!(pixel_aligned_axis_cells(10.0, 2.0, 120), 120);
        // Extreme usize::MAX target must never panic with integer overflow in debug builds.
        assert!(pixel_aligned_axis_cells(10.0, 9.999_999, usize::MAX) > MAX_FEM_MESH_CELLS);
    }

    #[test]
    fn message_names_field_value_range_unit_in_both_languages() {
        let e = check_range("voxel_mm", -1.0, 0.5, 50.0, "mm").unwrap_err();
        for s in ["EN:", "TR:", "voxel_mm", "-1", "[0.5, 50]", "mm"] {
            assert!(e.contains(s), "{s} missing in {e}");
        }
        assert!(range_message("x", 1e308, 0.0, 1.0, "s").len() < 200);
    }

    #[test]
    fn nested_and_indexed_paths_are_reported() {
        let b = br#"{"resolution_budget":{"mean_charge_pc":1e308}}"#;
        let e = check_body("/api/uncertainty-budget", b).unwrap_err();
        assert!(e.contains("resolution_budget.mean_charge_pc"), "{e}");
        let b = br#"{"counts":[1,-1e308]}"#;
        let e = check_body("/api/spectroscopy-analyze", b).unwrap_err();
        assert!(e.contains("counts.1"), "{e}");
        assert!(check_body("/api/spectroscopy-analyze", br#"{"counts":[1,-5,3]}"#).is_ok());
    }

    #[test]
    fn catch_all_rejects_huge_floats_but_not_seeds() {
        assert!(check_body("/api/other", br#"{"anything":1e300}"#).is_err());
        assert!(check_body("/api/other", br#"{"seed":18446744073709551615}"#).is_ok());
    }

    #[test]
    fn resolution_budget_and_spectro_rules_reject_zero_and_out_of_range() {
        for path in ["/api/resolution-budget", "/api/uncertainty-budget"] {
            for (field, unit) in [
                ("total_resolution_pct", "%"),
                ("photopeak_mv", "mV"),
                ("mean_charge_pc", "pC"),
                ("sensor_gain", "(dimensionless)"),
            ] {
                let body = format!(r#"{{"{field}":0}}"#);
                let e = check_body(path, body.as_bytes()).unwrap_err();
                assert!(e.contains(field) && e.contains(unit), "{path} {field}: {e}");
            }
            assert!(check_body(path, br#"{"baseline_noise_rms_mv":0}"#).is_ok());
        }

        for (body, field, unit) in [
            (r#"{"kev_per_channel":1e-300}"#, "kev_per_channel", "keV/ch"),
            (r#"{"efficiency":-1}"#, "efficiency", "(fraction)"),
            (r#"{"live_time_s":-1}"#, "live_time_s", "s"),
            (r#"{"live_time_s":1e308}"#, "live_time_s", "s"),
            (r#"{"detector_area_cm2":0}"#, "detector_area_cm2", "cm^2"),
            (
                r#"{"detector_area_cm2":1e-300}"#,
                "detector_area_cm2",
                "cm^2",
            ),
            (
                r#"{"detector_area_cm2":-1e308}"#,
                "detector_area_cm2",
                "cm^2",
            ),
        ] {
            let e = check_body("/api/spectro", body.as_bytes()).unwrap_err();
            assert!(
                e.contains(field) && e.contains(unit) && e.contains("EN:") && e.contains("TR:"),
                "{body}: {e}"
            );
        }
    }
}
