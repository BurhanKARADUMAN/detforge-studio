//! TM.7 step 2: predict the CTR of the two Nadig-2023 points from the LCE and optical transit-time
//! distribution that `df-optics` computed from optical inputs only (`validation/tm7/optics_tm7.json`,
//! written by `cargo run --release -p df-optics --example tm7_lce`). One run, no tuning.
//! Reads the TM.7 and TM.4 locks (never writes them); writes `validation/tm7/results_tm7.json`.
//!   cargo run --release -p df-engine-lod0 --example tm7_ctr

use df_core::Rng;
use df_engine_lod0::timing::{run_timing_optical, OpticalTransit, TimingParams};
use df_engine_lod0::timing_crlb::time_resolution_bound;
use df_engine_lod0::{SensorArtifact, SensorPulseEvent};
use serde_json::{json, Value};

/// Non-optical axes (bit order of the corner mask): LY, PDE, SPTR, decay, rise, sensor rise.
const KEYS: [&str; 6] = [
    "light_yield_ph_per_mev",
    "pde",
    "sptr_sigma_ps",
    "decay_ns",
    "rise_ns",
    "sensor_rise_ns",
];

fn f(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or_else(|| panic!("missing {k}"))
}

fn params(x: &[f64; 6], fx: &Value) -> TimingParams {
    TimingParams {
        scint_rise_ns: x[4],
        scint_decay_ns: x[3],
        transit_sigma_ns: x[2] * 1e-3,
        sensor_rise_ns: x[5],
        sensor_fall_ns: f(fx, "sensor_fall_ns"),
        feedback_r_ohm: f(fx, "feedback_r_ohm"),
        bandwidth_mhz: f(fx, "bandwidth_mhz"),
        noise_rms_mv: f(fx, "noise_rms_mv"),
        le_threshold_mv: None,
        cfd_fraction: f(fx, "cfd_fraction"),
        dt_ns: f(fx, "dt_ns"),
    }
}

/// One optical state from `optics_tm7.json`: LCE and the transit-time histogram.
struct Optical {
    lce: f64,
    transit: OpticalTransit,
}

fn optical(v: &Value) -> Optical {
    let hist: Vec<(f64, f64)> = v["transit_hist"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| (b[0].as_f64().unwrap(), b[1].as_f64().unwrap()))
        .collect();
    Optical {
        lce: f(&v["summary"], "lce"),
        transit: OpticalTransit::from_hist(&hist).expect("transit histogram"),
    }
}

use df_engine_lod0::ctr_range::{complete_range, derive_seed};

fn mean_pe(x: &[f64; 6], lce: f64, e_mev: f64) -> f64 {
    e_mev * x[0] * lce * x[1]
}

fn full_ctr(x: &[f64; 6], o: &Optical, fx: &Value, events: usize, seed: u64) -> Option<f64> {
    // independent streams: photoelectron counts vs. timing/noise draws
    let mut rng = Rng::new(derive_seed(seed, 0x50E));
    let lam = mean_pe(x, o.lce, f(fx, "energy_mev"));
    let evs: Vec<SensorPulseEvent> = (0..events)
        .map(|i| {
            let n = rng.next_poisson(lam);
            SensorPulseEvent {
                event_id: i,
                n_optical_photons: n,
                n_fired_or_pe: n,
                total_charge_pc: n as f64 * 1e6 * 1.602e-19 * 1e12,
                tau_rise_ns: x[5],
                tau_fall_ns: f(fx, "sensor_fall_ns"),
            }
        })
        .collect();
    let art = SensorArtifact {
        sensor_id: "tm7".into(),
        effective_qe_or_pde: x[1],
        operating_point: None,
        effective_gain: 0.0,
        tts_sigma_ns: 0.0,
        events: evs,
    };
    let idx: Vec<usize> = (0..events).collect();
    run_timing_optical(
        &art,
        &idx,
        "tm7",
        &params(x, fx),
        &o.transit,
        derive_seed(seed, 0x71E),
    )
    .summary
    .cfd
    .map(|s| s.ctr_fwhm_ps)
}

fn main() {
    let raw7 = std::fs::read("validation/tm7/criteria_tm7.json").expect("tm7 lock");
    let c7: Value = serde_json::from_slice(&raw7).unwrap();
    let raw4 = std::fs::read("validation/tm4/criteria_tm4.json").expect("tm4 lock");
    let c4: Value = serde_json::from_slice(&raw4).unwrap();
    let opt: Value =
        serde_json::from_slice(&std::fs::read("validation/tm7/optics_tm7.json").expect("optics"))
            .expect("parse optics");
    let fx = &c4["fixed"];
    let e_mev = f(fx, "energy_mev");
    let (ev_pt, ev_c) = (
        fx["events_per_point"].as_u64().unwrap() as usize,
        fx["events_centre"].as_u64().unwrap() as usize,
    );
    let seed = fx["seed"].as_u64().unwrap();

    let mut out = Vec::new();
    let mut all_pass = true;
    for (pi, p4) in c4["points"].as_array().unwrap().iter().enumerate() {
        let id = p4["id"].as_str().unwrap();
        let g7 = if pi == 0 {
            &c7["geometry"]["A"]
        } else {
            &c7["geometry"]["B"]
        };
        assert_eq!(g7["id"].as_str().unwrap(), id, "point order");
        let (meas, err) = (f(p4, "measured_ctr_fwhm_ps"), f(p4, "measured_err_ps"));
        assert_eq!(meas, f(g7, "measured_ctr_fwhm_ps"));
        let op = &opt["points"][pi];
        assert_eq!(op["id"].as_str().unwrap(), id);
        let (o_c, o_lo, o_hi) = (
            optical(&op["centre"]),
            optical(&op["lce_min_corner"]),
            optical(&op["lce_max_corner"]),
        );
        // non-optical axes: centre and range
        let mut centre = [0.0; 6];
        let mut ranges = [[0.0; 2]; 6];
        for (i, k) in KEYS.iter().enumerate() {
            let src = if *k == "rise_ns" {
                &c7["timing_non_optical"]["rise_ns"]
            } else {
                &p4["params"][*k]
            };
            centre[i] = f(src, "centre");
            let r = src["range"].as_array().unwrap();
            ranges[i] = [r[0].as_f64().unwrap(), r[1].as_f64().unwrap()];
        }
        let ctr_c = full_ctr(&centre, &o_c, fx, ev_c, seed);
        let mut corner_vals: Vec<Option<f64>> = Vec::with_capacity(128);
        for m in 0..128u32 {
            let mut x = centre;
            for i in 0..6 {
                x[i] = ranges[i][((m >> i) & 1) as usize];
            }
            let o = if (m >> 6) & 1 == 0 { &o_lo } else { &o_hi };
            corner_vals.push(full_ctr(&x, o, fx, ev_pt, seed ^ (m as u64 + 1)));
        }
        let n_ok = corner_vals
            .iter()
            .filter(|v| v.is_some_and(f64::is_finite))
            .count();
        // range exists only if all 128 corners are finite and positive
        let range = complete_range(&corner_vals);
        let (lo, hi) = range.unwrap_or((f64::NAN, f64::NAN));
        // information only: Cramer-Rao bound at the centre with the computed transit
        let n_pe = mean_pe(&centre, o_c.lce, e_mev).round() as u64;
        let crlb = time_resolution_bound(&params(&centre, fx), &o_c.transit, &[n_pe]).ok();
        let crlb_ok = crlb
            .as_ref()
            .filter(|b| b.method != "trivial" && b.ctr_fwhm_ps.is_finite() && b.ctr_fwhm_ps > 0.0);
        let dev = ctr_c.map(|v| (v - meas) / meas);
        let in_range = range.is_some_and(|(l, h)| l <= meas && meas <= h);
        let within = dev.is_some_and(|d| d.abs() <= 0.25);
        let c2 = if in_range && within { "PASS" } else { "FAIL" };
        all_pass &= c2 == "PASS";
        println!(
            "{id}: LCE {:.4} [{:.4},{:.4}]  N {n_pe}  CTR centre {:?}  range [{lo:.1},{hi:.1}]  meas {meas}  dev {:?}  C2 {c2}  CRLB {:?}",
            o_c.lce, o_lo.lce, o_hi.lce, ctr_c, dev, crlb_ok.map(|b| b.ctr_fwhm_ps)
        );
        out.push(json!({
            "id": id, "measured_ctr_fwhm_ps": meas, "measured_err_ps": err,
            "lce_centre": o_c.lce, "lce_min_corner": o_lo.lce, "lce_max_corner": o_hi.lce,
            "optics_centre_summary": op["centre"]["summary"],
            "optics_lce_min_summary": op["lce_min_corner"]["summary"],
            "optics_lce_max_summary": op["lce_max_corner"]["summary"],
            "crosscheck_analytic_lut": op["crosscheck_analytic_lut"],
            "mean_pe_centre": mean_pe(&centre, o_c.lce, e_mev),
            "ctr_centre_ps": ctr_c, "deviation_centre": dev,
            "range_ps": range.map(|(l, h)| json!([l, h])), "range_complete": range.is_some(), "range_corners_ok": n_ok,
            "measured_in_range": in_range, "centre_within_25pct": within,
            "C2": c2,
            "crlb_centre": crlb_ok.map(|b| json!({"ctr_fwhm_ps": b.ctr_fwhm_ps, "method": b.method})),
            "crlb_status": if crlb_ok.is_some() { "EVALUATED" } else { "NOT_EVALUATED" },
            "crlb_note": "yalniz bilgi, tek ustel yukselme; olcut degil",
        }));
    }
    let res = json!({
        "task": "TM.7", "blind": false,
        "blind_note": "Olculen CTR degerleri ve TM.4-TM.6 sonuclari kilitten once biliniyordu; KOR DEGIL. LCE yalniz optik girdilerden hesaplandi, CTR'ye gore secilmedi.",
        "deviation": "Gorev TM.6 cift ustel (cipak kristal) yukselme istedi; cipak kristal degerleri depoda yok, makale okunamadi -> OLCULMEDI. Tek ustel 0,070 ns (kutuphane kaydi) [0, 0,176] kullanildi.",
        "tm7_lock_bytes": raw7.len(), "tm4_lock_bytes": raw4.len(),
        "events_per_corner": ev_pt, "events_centre": ev_c, "seed": seed,
        "points": out, "C2_overall": if all_pass { "PASS" } else { "FAIL" },
    });
    std::fs::write(
        "validation/tm7/results_tm7.json",
        serde_json::to_string_pretty(&res).unwrap(),
    )
    .expect("write");
}
