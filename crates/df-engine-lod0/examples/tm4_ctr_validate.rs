//! TM.4: independent second LYSO end-readout CTR measurement (Nadig et al. 2023) vs the
//! Cramér-Rao bound (C1) and the full timing simulation (C2). All parameters, ranges and
//! thresholds are read from the locked `validation/tm4/criteria_tm4.json` (not blind; see
//! `validation/PRE_REGISTERED_CRITERIA_R3.md`, addendum TM.4). Run once:
//!   cargo run --release -p df-engine-lod0 --example tm4_ctr_validate

use df_core::Rng;
use df_engine_lod0::timing::{run_timing_optical, OpticalTransit, TimingParams};
use df_engine_lod0::timing_crlb::time_resolution_bound;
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

/// Full simulation CTR (CFD) with Poisson photoelectron counts.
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
        sensor_id: "tm4".into(),
        effective_qe_or_pde: x[2],
        operating_point: None,
        effective_gain: 0.0,
        tts_sigma_ns: 0.0,
        events: evs,
    };
    let idx: Vec<usize> = (0..events).collect();
    let r = run_timing_optical(
        &art,
        &idx,
        "tm4",
        &params(x, fx),
        &OpticalTransit::instant(),
        seed,
    );
    r.summary.cfd.map(|s| s.ctr_fwhm_ps)
}

fn crlb(x: &[f64; 7], fx: &Value) -> Option<(f64, String)> {
    let n = mean_pe(x, f(fx, "energy_mev")).round() as u64;
    let b = time_resolution_bound(&params(x, fx), &OpticalTransit::instant(), &[n]).ok()?;
    if b.method == "trivial" || !b.ctr_fwhm_ps.is_finite() || b.ctr_fwhm_ps <= 0.0 {
        return None;
    }
    Some((b.ctr_fwhm_ps, b.method))
}

fn main() {
    let path = "validation/tm4/criteria_tm4.json";
    let raw = std::fs::read(path).expect("locked criteria file");
    let crit: Value = serde_json::from_slice(&raw).expect("parse criteria");
    let fx = &crit["fixed"];
    let (ev_pt, ev_c) = (
        fx["events_per_point"].as_u64().unwrap() as usize,
        fx["events_centre"].as_u64().unwrap() as usize,
    );
    let seed = fx["seed"].as_u64().unwrap();

    let mut pts = Vec::new();
    let mut c2_all = true;
    for p in crit["points"].as_array().unwrap() {
        let id = p["id"].as_str().unwrap();
        let (meas, limit) = (f(p, "measured_ctr_fwhm_ps"), f(p, "c1_limit_ps"));
        let pr = &p["params"];
        let mut centre = [0.0; 7];
        let mut ranges = [[0.0; 2]; 7];
        for (i, k) in KEYS.iter().enumerate() {
            centre[i] = f(&pr[*k], "centre");
            let r = pr[*k]["range"].as_array().unwrap();
            ranges[i] = [r[0].as_f64().unwrap(), r[1].as_f64().unwrap()];
        }
        // C1
        let c1_val = crlb(&centre, fx);
        let c1 = match &c1_val {
            None => "NOT_EVALUATED",
            Some((v, _)) if *v <= limit => "PASS",
            Some(_) => "FAIL",
        };
        // C2: centre + 2^7 corners
        let ctr_c = full_ctr(&centre, fx, ev_c, seed);
        let (mut lo, mut hi) = (f64::INFINITY, 0.0_f64);
        let (mut n_ok, mut crlb_hi, mut crlb_lo) = (0usize, 0.0_f64, f64::INFINITY);
        let mut crlb_above = 0usize;
        for m in 0..128u32 {
            let mut x = centre;
            for i in 0..7 {
                x[i] = ranges[i][((m >> i) & 1) as usize];
            }
            if let Some(v) = full_ctr(&x, fx, ev_pt, seed ^ (m as u64 + 1)) {
                lo = lo.min(v);
                hi = hi.max(v);
                n_ok += 1;
            }
            if let Some((b, _)) = crlb(&x, fx) {
                crlb_lo = crlb_lo.min(b);
                crlb_hi = crlb_hi.max(b);
                if b > meas {
                    crlb_above += 1;
                }
            }
        }
        let c2 = match ctr_c {
            Some(c) if n_ok > 0 => {
                let inside = meas >= lo && meas <= hi;
                let rel = (c - meas) / meas;
                if inside && rel.abs() <= 0.25 {
                    "PASS"
                } else {
                    "FAIL"
                }
            }
            _ => "NOT_EVALUATED",
        };
        if c2 != "PASS" {
            c2_all = false;
        }
        pts.push(json!({
            "id": id,
            "measured_ctr_fwhm_ps": meas,
            "mean_pe_centre": mean_pe(&centre, f(fx, "energy_mev")),
            "C1": {
                "limit_ps": limit,
                "crlb_centre_ps": c1_val.as_ref().map(|v| v.0),
                "method": c1_val.as_ref().map(|v| v.1.clone()),
                "verdict": c1,
                "corner_crlb_min_ps": crlb_lo.is_finite().then_some(crlb_lo),
                "corner_crlb_max_ps": (crlb_hi > 0.0).then_some(crlb_hi),
                "corners_crlb_above_measured": crlb_above,
            },
            "C2": {
                "sim_centre_ctr_ps": ctr_c,
                "rel_diff_centre": ctr_c.map(|c| (c - meas) / meas),
                "corner_min_ps": lo.is_finite().then_some(lo),
                "corner_max_ps": (hi > 0.0).then_some(hi),
                "corners_ok": n_ok,
                "measured_inside_interval": lo.is_finite().then_some(meas >= lo && meas <= hi),
                "verdict": c2,
            },
        }));
        println!(
            "{id}: C1 {c1} (crlb {:?}) | C2 {c2} (centre {:?}, [{lo:.1},{hi:.1}] vs {meas})",
            c1_val.as_ref().map(|v| v.0),
            ctr_c
        );
    }
    let res = json!({
        "task": "TM.4",
        "blind": false,
        "criteria_file": path,
        "criteria_sha256_note": "compute with sha256sum; locked value in PRE_REGISTERED_CRITERIA_R3.md EK TM.4",
        "criteria_bytes": raw.len(),
        "C2_overall": if c2_all { "PASS" } else { "NOT_PASS" },
        "points": pts,
    });
    std::fs::write(
        "validation/tm4/results_tm4.json",
        serde_json::to_string_pretty(&res).unwrap(),
    )
    .expect("write result");
}
