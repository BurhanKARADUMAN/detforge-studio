//! TM.3: Cramér-Rao CTR lower bound (TM.2) vs a published LYSO end-readout CTR measurement.
//! Parameters and criterion are pre-registered in `validation/PRE_REGISTERED_CRITERIA_R3.md`
//! (addendum TM.3). Run once:
//!   cargo run --release -p df-engine-lod0 --example tm3_ctr_bound -- validation/tm3/results_tm3.json

use df_engine_lod0::timing::{OpticalTransit, TimingParams};
use df_engine_lod0::timing_crlb::time_resolution_bound;
use serde_json::json;

const E_MEV: f64 = 0.511;
const MEASURED_CTR_PS: f64 = 226.86;

fn params(rise: f64, decay: f64, sptr_sigma: f64) -> TimingParams {
    TimingParams {
        scint_rise_ns: rise,
        scint_decay_ns: decay,
        transit_sigma_ns: sptr_sigma,
        // not used by the bound
        sensor_rise_ns: 1.0,
        sensor_fall_ns: 40.0,
        feedback_r_ohm: 50.0,
        bandwidth_mhz: 3000.0,
        noise_rms_mv: 0.0,
        le_threshold_mv: None,
        cfd_fraction: 0.02,
        dt_ns: 0.01,
    }
}

/// Writes the result; an output name without a directory part ("out.json") must not panic.
pub(crate) fn write_result(out: &str, text: &str) {
    if let Some(dir) = std::path::Path::new(out)
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
    {
        std::fs::create_dir_all(dir).expect("create output dir");
    }
    std::fs::write(out, text).expect("write result");
}

/// A bound carries information only if it is non-trivial, finite and positive (same rule for the
/// centre point and every grid point).
pub(crate) fn is_informative(method: &str, ctr_fwhm_ps: f64) -> bool {
    method != "trivial" && ctr_fwhm_ps.is_finite() && ctr_fwhm_ps > 0.0
}

/// JSON value of a bound: the number if informative, else `null` (never a raw 0.0 / Inf).
pub(crate) fn bound_json(method: &str, ctr_fwhm_ps: f64) -> serde_json::Value {
    if is_informative(method, ctr_fwhm_ps) {
        json!(ctr_fwhm_ps)
    } else {
        json!(null)
    }
}

fn main() {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "validation/tm3/results_tm3.json".into());
    let optics = OpticalTransit::instant();
    let (decays, rises, sptrs) = (
        [36.0, 40.0, 44.0],
        [0.0, 0.070, 0.100],
        [0.030, 0.050, 0.080],
    );
    let (lys, lces, pdes) = (
        [25000.0, 32000.0, 40000.0],
        [0.30, 0.45, 0.60],
        [0.45, 0.54],
    );

    let n_pe = |ly: f64, lce: f64, pde: f64| (E_MEV * ly * lce * pde).round() as u64;

    // centre point
    let n0 = n_pe(32000.0, 0.45, 0.54);
    let c = time_resolution_bound(&params(0.070, 40.0, 0.030), &optics, &[n0])
        .expect("centre point parameters invalid");
    // a trivial or zero bound carries no information: never PASS, no ratio
    let c_informative = is_informative(&c.method, c.ctr_fwhm_ps);
    let c1 = if !c_informative {
        "NOT_EVALUATED"
    } else if c.ctr_fwhm_ps <= MEASURED_CTR_PS {
        "PASS"
    } else {
        "FAIL"
    };

    // sweep
    let mut grid = Vec::new();
    let (mut lo, mut hi, mut above, mut trivial) = (f64::INFINITY, 0.0_f64, 0usize, 0usize);
    for &td in &decays {
        for &tr in &rises {
            for &s in &sptrs {
                for &ly in &lys {
                    for &lce in &lces {
                        for &pde in &pdes {
                            let n = n_pe(ly, lce, pde);
                            let b = time_resolution_bound(&params(tr, td, s), &optics, &[n])
                                .expect("grid point parameters invalid");
                            if !is_informative(&b.method, b.ctr_fwhm_ps) {
                                trivial += 1;
                            } else {
                                lo = lo.min(b.ctr_fwhm_ps);
                                hi = hi.max(b.ctr_fwhm_ps);
                                if b.ctr_fwhm_ps > MEASURED_CTR_PS {
                                    above += 1;
                                }
                            }
                            grid.push(json!({
                                "decay_ns": td, "rise_ns": tr, "sptr_sigma_ns": s,
                                "light_yield_ph_per_mev": ly, "lce": lce, "pde": pde,
                                "n_pe": n, "method": b.method, "ctr_bound_fwhm_ps": bound_json(&b.method, b.ctr_fwhm_ps),
                            }));
                        }
                    }
                }
            }
        }
    }
    let total = grid.len();
    let informative = total - trivial;
    let (lo_j, hi_j) = if informative > 0 {
        (json!(lo), json!(hi))
    } else {
        (json!(null), json!(null))
    };
    let ratio_j = if c_informative {
        json!(MEASURED_CTR_PS / c.ctr_fwhm_ps)
    } else {
        json!(null)
    };
    let frac_j = if informative > 0 {
        json!(above as f64 / informative as f64)
    } else {
        json!(null)
    };
    let res = json!({
        "task": "TM.3",
        "preregistration": "validation/PRE_REGISTERED_CRITERIA_R3.md (EK TM.3)",
        "model": "df_engine_lod0::timing_crlb::time_resolution_bound",
        "crlb_doi": c.doi,
        "TM3-A": {
            "reference_doi": "10.26565/2312-4334-2025-4-71",
            "measured_ctr_fwhm_ps": MEASURED_CTR_PS,
            "centre": {
                "n_pe": n0, "method": c.method, "fisher_per_pe_ns2": c.fisher_per_pe_ns2,
                "ctr_bound_fwhm_ps": bound_json(&c.method, c.ctr_fwhm_ps),
                "ratio_measured_to_bound": ratio_j,
            },
            "C1": c1,
            "C2": {
                "grid_points": total, "trivial_points": trivial,
                "ctr_bound_min_ps": lo_j, "ctr_bound_max_ps": hi_j,
                "points_bound_above_measured": above,
                "fraction_above_measured": frac_j,
            },
            "grid": grid,
        },
        "TM3-B": { "status": "NOT_EVALUATED", "reason": "second published measurement could not be read (no web access)" },
    });
    write_result(&out, &serde_json::to_string_pretty(&res).unwrap());
    let sweep = if informative > 0 {
        format!("[{lo:.1}, {hi:.1}] ps")
    } else {
        "NOT_EVALUATED".to_string()
    };
    println!(
        "TM3-A C1={c1} centre N={n0} bound={:.1} ps ({}) meas={MEASURED_CTR_PS} | sweep {sweep}, {above}/{informative} above, {trivial} trivial -> {out}",
        c.ctr_fwhm_ps, c.method
    );
}
