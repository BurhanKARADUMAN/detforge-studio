//! TM.5 (post-hoc): why does the TM.4 point A (2x2x3 mm3, measured CTR 67 ps) give a Cramér-Rao
//! bound of 82.3 ps? Hypotheses H1 (bi-exponential rise), H2 (intrinsic SPTR), H3 (photoelectron
//! count) and H4 (prompt photoelectrons needed, inverse calculation only), alone and combined,
//! for A and for B (3x3x19 mm3, 108 ps). Reads the locked `validation/tm4/criteria_tm4.json`
//! (never writes it) and `validation/tm5/criteria_tm5.json`; see `validation/PRE_REGISTERED_CRITERIA_R3.md`,
//! addendum TM.5. Nothing here tunes the model to the measurement. Run once:
//!   cargo run --release -p df-engine-lod0 --example tm5_postmortem

use df_core::Rng;
use df_engine_lod0::timing::{run_timing_optical, OpticalTransit, TimingParams};
use df_engine_lod0::timing_crlb::time_resolution_bound_mix;
use df_engine_lod0::{SensorArtifact, SensorPulseEvent};
use serde_json::{json, Value};

const KEYS: [&str; 7] = [
    "light_yield_ph_per_mev",
    "lce",
    "pde",
    "sptr_sigma_ps",
    "decay_ns",
    "rise_ns",
    "sensor_rise_ns",
];

fn f(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or_else(|| panic!("missing {k}"))
}

fn params(x: &[f64; 7], fx: &Value) -> TimingParams {
    TimingParams {
        scint_rise_ns: x[5],
        scint_decay_ns: x[4],
        transit_sigma_ns: x[3] * 1e-3,
        sensor_rise_ns: x[6],
        sensor_fall_ns: f(fx, "sensor_fall_ns"),
        feedback_r_ohm: f(fx, "feedback_r_ohm"),
        bandwidth_mhz: f(fx, "bandwidth_mhz"),
        noise_rms_mv: f(fx, "noise_rms_mv"),
        le_threshold_mv: None,
        cfd_fraction: f(fx, "cfd_fraction"),
        dt_ns: f(fx, "dt_ns"),
    }
}

fn mean_pe(x: &[f64; 7], e_mev: f64) -> f64 {
    e_mev * x[0] * x[1] * x[2]
}

/// Full simulation CTR (CFD), identical to TM.4 (single-exponential rise only).
fn full_ctr(x: &[f64; 7], fx: &Value, events: usize, seed: u64) -> Option<f64> {
    let mut rng = Rng::new(seed);
    let lam = mean_pe(x, f(fx, "energy_mev"));
    let evs: Vec<SensorPulseEvent> = (0..events)
        .map(|i| {
            let n = rng.next_poisson(lam);
            SensorPulseEvent {
                event_id: i,
                n_optical_photons: n,
                n_fired_or_pe: n,
                total_charge_pc: n as f64 * 1e6 * 1.602e-19 * 1e12,
                tau_rise_ns: x[6],
                tau_fall_ns: f(fx, "sensor_fall_ns"),
            }
        })
        .collect();
    let art = SensorArtifact {
        sensor_id: "tm5".into(),
        effective_qe_or_pde: x[2],
        operating_point: None,
        effective_gain: 0.0,
        tts_sigma_ns: 0.0,
        events: evs,
    };
    let idx: Vec<usize> = (0..events).collect();
    run_timing_optical(
        &art,
        &idx,
        "tm5",
        &params(x, fx),
        &OpticalTransit::instant(),
        seed,
    )
    .summary
    .cfd
    .map(|s| s.ctr_fwhm_ps)
}

/// CRLB CTR [ps] for `n_delayed` scintillation + `n_prompt` prompt photoelectrons.
fn crlb(
    x: &[f64; 7],
    fx: &Value,
    rise: &[(f64, f64)],
    n_delayed: u64,
    n_prompt: u64,
) -> Option<f64> {
    let total = n_delayed + n_prompt;
    let q = n_prompt as f64 / total as f64;
    let b = time_resolution_bound_mix(
        &params(x, fx),
        &OpticalTransit::instant(),
        &[total],
        rise,
        q,
    )
    .ok()?;
    (b.method != "trivial" && b.ctr_fwhm_ps.is_finite() && b.ctr_fwhm_ps > 0.0)
        .then_some(b.ctr_fwhm_ps)
}

/// Smallest N_p (to ~1 %) with CRLB <= target. `Some(0)` if none needed, `None` if unreachable
/// below 1e6 photoelectrons.
fn required_prompt(
    x: &[f64; 7],
    fx: &Value,
    rise: &[(f64, f64)],
    n: u64,
    target: f64,
) -> Option<u64> {
    if crlb(x, fx, rise, n, 0)? <= target {
        return Some(0);
    }
    let (mut lo, mut hi) = (0u64, 16u64);
    while crlb(x, fx, rise, n, hi)? > target {
        lo = hi;
        hi *= 2;
        if hi > 1_000_000 {
            return None;
        }
    }
    while hi - lo > (hi / 100).max(1) {
        let mid = (lo + hi) / 2;
        if crlb(x, fx, rise, n, mid)? <= target {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    Some(hi)
}

fn main() {
    let (p4, p5) = (
        "validation/tm4/criteria_tm4.json",
        "validation/tm5/criteria_tm5.json",
    );
    let (raw4, raw5) = (
        std::fs::read(p4).expect("tm4 lock"),
        std::fs::read(p5).expect("tm5 lock"),
    );
    let c4: Value = serde_json::from_slice(&raw4).unwrap();
    let c5: Value = serde_json::from_slice(&raw5).unwrap();
    let fx = &c4["fixed"];
    let seed = fx["seed"].as_u64().unwrap();
    let ev_c = fx["events_centre"].as_u64().unwrap() as usize;
    let hyp = &c5["hypotheses"];
    let h1_rise: Vec<(f64, f64)> = hyp["H1"]["rise_components_ns_weight"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c[0].as_f64().unwrap(), c[1].as_f64().unwrap()))
        .collect();
    let h2_sigma = f(&hyp["H2"], "sptr_fwhm_ps") / f(&hyp["H2"], "fwhm_over_sigma");
    let h3c = &hyp["H3"]["corner"];
    let h3m = &hyp["H3"]["mid"];
    let target = f(&hyp["H4"], "inverse_target_ctr_fwhm_ps");
    let e_mev = f(fx, "energy_mev");
    let mut names: Vec<String> = c5["scenarios"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap().to_string())
        .collect();
    names.push("H2+H3mid".into()); // cheap, completes the H2+H3 pair for the full simulation

    let mut points = Vec::new();
    for p in c4["points"].as_array().unwrap() {
        let id = p["id"].as_str().unwrap();
        let (meas, limit) = (f(p, "measured_ctr_fwhm_ps"), f(p, "c1_limit_ps"));
        let mut centre = [0.0; 7];
        for (i, k) in KEYS.iter().enumerate() {
            centre[i] = f(&p["params"][*k], "centre");
        }
        let mut scen = Vec::new();
        for name in &names {
            let parts: Vec<&str> = name.split('+').collect();
            let has = |h: &str| parts.contains(&h);
            let mut x = centre;
            if has("H2") {
                x[3] = h2_sigma;
            }
            for (tag, set) in [("H3corner", h3c), ("H3mid", h3m)] {
                if has(tag) {
                    x[0] = f(set, "light_yield_ph_per_mev");
                    x[1] = f(set, "lce");
                    x[2] = f(set, "pde");
                }
            }
            let rise: Vec<(f64, f64)> = if has("H1") {
                h1_rise.clone()
            } else {
                vec![(x[5], 1.0)]
            };
            let n = mean_pe(&x, e_mev).round() as u64;
            let bound = crlb(&x, fx, &rise, n, 0);
            let np = required_prompt(&x, fx, &rise, n, target);
            let sim = if has("H1") {
                None
            } else {
                full_ctr(&x, fx, ev_c, seed)
            };
            let sim_rel = sim.map(|s| (s - meas) / meas);
            let b_broken = id.starts_with('B')
                && (bound.is_some_and(|b| b > limit) || sim_rel.is_some_and(|r| r.abs() > 0.25));
            println!(
                "{id} {name}: N {n} crlb {:?} N_p(67) {:?} sim {:?}",
                bound.map(|b| (b * 10.0).round() / 10.0),
                np,
                sim.map(|s| (s * 10.0).round() / 10.0)
            );
            scen.push(json!({
                "scenario": name,
                "mean_pe": n,
                "sptr_sigma_ps": x[3],
                "rise": rise,
                "crlb_ctr_ps": bound,
                "crlb_le_c1_limit": bound.map(|b| b <= limit),
                "crlb_le_67": bound.map(|b| b <= target),
                "crlb_over_measured": bound.map(|b| b / meas),
                "required_prompt_pe_for_67ps": np,
                "required_prompt_fraction": np.map(|k| k as f64 / (n + k) as f64),
                "full_sim_centre_ctr_ps": sim,
                "full_sim_rel_diff": sim_rel,
                "full_sim_note": if has("H1") { Some("SINANAMAZ: motor cift ustel yukselme desteklemez") } else { None },
                "B_broken_by_pre_registered_definition": if id.starts_with('B') { Some(b_broken) } else { None },
            }));
        }
        // H3 grid, base rise and H1+H2
        let h3 = &hyp["H3"];
        let lvl = |k: &str| -> Vec<f64> {
            h3[k]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_f64().unwrap())
                .collect()
        };
        let (lys, lces, pdes) = (lvl("light_yield_ph_per_mev"), lvl("lce"), lvl("pde"));
        let mut grids = Vec::new();
        for (gname, with_h1h2) in [("base_rise_base_sptr", false), ("H1+H2", true)] {
            let (mut tot, mut le_lim, mut le_67, mut lo, mut hi) =
                (0, 0, 0, f64::INFINITY, 0.0_f64);
            for &ly in &lys {
                for &lce in &lces {
                    for &pde in &pdes {
                        let mut x = centre;
                        x[0] = ly;
                        x[1] = lce;
                        x[2] = pde;
                        let rise = if with_h1h2 {
                            x[3] = h2_sigma;
                            h1_rise.clone()
                        } else {
                            vec![(x[5], 1.0)]
                        };
                        let n = mean_pe(&x, e_mev).round() as u64;
                        if let Some(b) = crlb(&x, fx, &rise, n, 0) {
                            tot += 1;
                            le_lim += (b <= limit) as usize;
                            le_67 += (b <= target) as usize;
                            lo = lo.min(b);
                            hi = hi.max(b);
                        }
                    }
                }
            }
            grids.push(json!({
                "grid": gname, "points_evaluated": tot,
                "crlb_min_ps": lo, "crlb_max_ps": hi,
                "n_le_c1_limit": le_lim, "n_le_67": le_67,
            }));
        }
        points.push(json!({
            "id": id, "measured_ctr_fwhm_ps": meas, "c1_limit_ps": limit,
            "scenarios": scen, "H3_grid_3x3x3": grids,
        }));
    }
    let res = json!({
        "task": "TM.5",
        "post_hoc": true,
        "tm4_criteria_sha256_note": "sha256sum validation/tm4/criteria_tm4.json (beklenen 51ee4e12...ba505)",
        "tm4_criteria_bytes": raw4.len(),
        "tm5_criteria_bytes": raw5.len(),
        "tm5_criteria_sha256_note": "sha256sum validation/tm5/criteria_tm5.json",
        "h2_sigma_ps": h2_sigma,
        "h1_mean_rise_ns": h1_rise.iter().map(|r| r.0 * r.1).sum::<f64>(),
        "points": points,
    });
    std::fs::write(
        "validation/tm5/results_tm5.json",
        serde_json::to_string_pretty(&res).unwrap(),
    )
    .expect("write result");
}
