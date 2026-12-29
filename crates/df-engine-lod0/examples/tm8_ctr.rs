//! TM.8 step 2: CTR of the two Nadig-2023 points from the sourced optical inputs (`tm8_lce`),
//! gamma interaction depth ON/OFF and two time-stamp estimators (leading edge at the best
//! threshold of a scan, as in the paper; CFD). One run, no tuning; every choice is fixed in
//! `validation/tm8/criteria_tm8.json` before the run. Reads the TM.8 and TM.4 locks and
//! `validation/tm8/xcom_lyso.json`; writes `validation/tm8/results_tm8.json`.
//!   cargo run --release -p df-optics --example tm8_lce
//!   cargo run --release -p df-engine-lod0 --example tm8_ctr
//! POST-HOC, NOT BLIND: the measured CTR values were known before the lock.

use df_core::Rng;
use df_engine_lod0::doi::{depth_slice, flight_ns, sample_depth_mm};
use df_engine_lod0::timing::{run_timing_optical_scan, spread, OpticalTransit, TimingParams};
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

/// Order-sensitive 64-bit mixer (splitmix64 finalizer). Plain XOR of small counters collapses
/// whenever `(a + 1) ^ (b + 1)` coincides (all a == b, and symmetric pairs).
fn mix(a: u64, b: u64) -> u64 {
    let mut z = a
        .wrapping_add(b.wrapping_mul(0x9E37_79B9_7F4A_7C15))
        .wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Seed of the optical run of depth slice `k` inside one evaluation seeded `seed`.
fn slice_seed(seed: u64, k: usize) -> u64 {
    mix(seed, k as u64 + 1)
}

/// Seed of the evaluation of corner `m`.
fn corner_seed(seed: u64, m: u32) -> u64 {
    mix(seed, m as u64 + 1)
}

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

fn hist_of(v: &Value) -> OpticalTransit {
    let h: Vec<(f64, f64)> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|b| (b[0].as_f64().unwrap(), b[1].as_f64().unwrap()))
        .collect();
    OpticalTransit::from_hist(&h).expect("transit histogram")
}

/// One optical state: uniform emission and the depth slices (from the -Z face).
struct State {
    uni_lce: f64,
    uni: OpticalTransit,
    slices: Vec<(f64, OpticalTransit)>,
    length_mm: f64,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// uniform emission, no gamma flight (TM.7 model with the new optical inputs)
    Off,
    /// per-event depth for the optics, gamma flight time NOT added (information)
    OpticalOnly,
    /// per-event depth for the optics and gamma flight time, entry at the -Z face (primary)
    On,
    /// as `On`, gamma enters through the sensor face (information)
    OnNear,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Mode::Off => "doi_off",
            Mode::OpticalOnly => "doi_optical_only",
            Mode::On => "doi_on",
            Mode::OnNear => "doi_on_entry_at_sensor_face",
        }
    }
}

/// CTR [ps] of the leading edge at each scan threshold and of the CFD.
struct Est {
    led: Vec<Option<f64>>,
    cfd: Option<f64>,
}

struct Ctx<'a> {
    fx: &'a Value,
    thr: &'a [f64],
    mu_mm: f64,
}

fn estimate(x: &[f64; 6], st: &State, mode: Mode, events: usize, seed: u64, cx: &Ctx) -> Est {
    let e_mev = f(cx.fx, "energy_mev");
    let p = params(x, cx.fx);
    let nslice = st.slices.len();
    let mut rng = Rng::new(seed ^ 0x00D0_1D01);
    // per event: slice index, photoelectron count, gamma flight time
    let mut by_slice: Vec<Vec<(u64, f64)>> =
        vec![Vec::new(); if mode == Mode::Off { 1 } else { nslice }];
    for _ in 0..events {
        if mode == Mode::Off {
            let n = rng.next_poisson(e_mev * x[0] * st.uni_lce * x[1]);
            by_slice[0].push((n, 0.0));
            continue;
        }
        let d = sample_depth_mm(rng.next_f64(), cx.mu_mm, st.length_mm);
        let from_far = if mode == Mode::OnNear {
            st.length_mm - d
        } else {
            d
        };
        let k = depth_slice(from_far, st.length_mm, nslice);
        let n = rng.next_poisson(e_mev * x[0] * st.slices[k].0 * x[1]);
        let off = if mode == Mode::OpticalOnly {
            0.0
        } else {
            flight_ns(d)
        };
        by_slice[k].push((n, off));
    }
    let mut stamps: Vec<Vec<f64>> = vec![Vec::new(); cx.thr.len()];
    let mut cfd: Vec<f64> = Vec::new();
    for (k, evs) in by_slice.iter().enumerate() {
        if evs.is_empty() {
            continue;
        }
        let tr = if mode == Mode::Off {
            &st.uni
        } else {
            &st.slices[k].1
        };
        let sensor = SensorArtifact {
            sensor_id: "tm8".into(),
            effective_qe_or_pde: x[1],
            operating_point: None,
            effective_gain: 0.0,
            tts_sigma_ns: 0.0,
            events: evs
                .iter()
                .enumerate()
                .map(|(i, &(n, _))| SensorPulseEvent {
                    event_id: i,
                    n_optical_photons: n,
                    n_fired_or_pe: n,
                    total_charge_pc: n as f64 * 1e6 * 1.602e-19 * 1e12,
                    tau_rise_ns: x[5],
                    tau_fall_ns: f(cx.fx, "sensor_fall_ns"),
                })
                .collect(),
        };
        let idx: Vec<usize> = (0..evs.len()).collect();
        let r = run_timing_optical_scan(&sensor, &idx, "tm8", &p, tr, cx.thr, slice_seed(seed, k));
        for (i, &(_, off)) in evs.iter().enumerate() {
            for (j, t) in r.t_le_scan_ns[i].iter().enumerate() {
                if let Some(t) = t {
                    stamps[j].push(t + off);
                }
            }
            if let Some(t) = r.artifact.events[i].t_cfd_ns {
                cfd.push(t + off);
            }
        }
    }
    Est {
        led: stamps
            .iter()
            .map(|s| spread(s).map(|v| v.ctr_fwhm_ps))
            .collect(),
        cfd: spread(&cfd).map(|v| v.ctr_fwhm_ps),
    }
}

/// Paper-like estimator: the threshold is chosen on an independent selection set (other seed)
/// as the one with the smallest CTR, then evaluated on the evaluation set.
fn led_best(
    x: &[f64; 6],
    st: &State,
    mode: Mode,
    events: usize,
    seed: u64,
    cx: &Ctx,
) -> (Est, usize, Option<f64>) {
    let sel = estimate(x, st, mode, events, seed ^ 0x5E1E_C7ED, cx);
    let kb = sel
        .led
        .iter()
        .enumerate()
        .filter_map(|(i, v)| v.map(|v| (i, v)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map_or(0, |a| a.0);
    let ev = estimate(x, st, mode, events, seed, cx);
    let v = ev.led[kb];
    (ev, kb, v)
}

/// Range of the corner values. Only finite values are counted; `lo`/`hi` are meaningful
/// only when `n_ok > 0`.
struct Verdict {
    lo: f64,
    hi: f64,
    n_ok: usize,
}

impl Verdict {
    fn new() -> Self {
        Verdict {
            lo: f64::INFINITY,
            hi: f64::NEG_INFINITY,
            n_ok: 0,
        }
    }

    /// Adds a value; NaN/Inf are ignored (not counted).
    fn add(&mut self, val: Option<f64>) {
        if let Some(val) = val.filter(|v| v.is_finite()) {
            self.lo = self.lo.min(val);
            self.hi = self.hi.max(val);
            self.n_ok += 1;
        }
    }

    fn range(&self) -> Option<[f64; 2]> {
        (self.n_ok > 0).then_some([self.lo, self.hi])
    }
}

/// `evaluated` = the corner scan was run for this mode. Without it, or without a single
/// finite corner value, there is no range and C2 is NOT_EVALUATED (never a PASS, and not a
/// FAIL of a test that was not run).
fn verdict_json(centre: Option<f64>, v: &Verdict, meas: f64, evaluated: bool) -> Value {
    let centre = centre.filter(|c| c.is_finite());
    let dev = centre.map(|c| (c - meas) / meas);
    let range = if evaluated { v.range() } else { None };
    let in_range = range.is_some_and(|[lo, hi]| lo <= meas && meas <= hi);
    let within = dev.is_some_and(|d| d.abs() <= 0.25);
    let c2 = if range.is_none() {
        "NOT_EVALUATED"
    } else if in_range && within {
        "PASS"
    } else {
        "FAIL"
    };
    json!({"ctr_centre_ps": centre, "deviation_centre": dev, "range_ps": range,
        "range_corners_ok": v.n_ok, "measured_in_range": in_range,
        "centre_within_25pct": within, "C2": c2})
}

fn main() {
    let raw8 = std::fs::read("validation/tm8/criteria_tm8.json").expect("tm8 lock");
    let c8: Value = serde_json::from_slice(&raw8).unwrap();
    let raw4 = std::fs::read("validation/tm4/criteria_tm4.json").expect("tm4 lock");
    let c4: Value = serde_json::from_slice(&raw4).unwrap();
    let opt: Value =
        serde_json::from_slice(&std::fs::read("target/tm8/optics_tm8.json").expect("optics"))
            .expect("parse optics");
    let xc: Value =
        serde_json::from_slice(&std::fs::read("validation/tm8/xcom_lyso.json").expect("xcom"))
            .expect("parse xcom");
    let mu_cm = f(&xc["mu_per_cm"], "total_with_coherent");
    let fx = &c4["fixed"];
    let thr: Vec<f64> = c8["estimator"]["threshold_scan_spe"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_f64().unwrap())
        .collect();
    let cx = Ctx {
        fx,
        thr: &thr,
        mu_mm: mu_cm / 10.0,
    };
    let (ev_pt, ev_c) = (
        fx["events_per_point"].as_u64().unwrap() as usize,
        fx["events_centre"].as_u64().unwrap() as usize,
    );
    let seed = fx["seed"].as_u64().unwrap();
    let rise8 = &c8["timing_non_optical"]["rise_ns"];

    let mut out = Vec::new();
    let mut all_pass = true;
    for (pi, p4) in c4["points"].as_array().unwrap().iter().enumerate() {
        let id = p4["id"].as_str().unwrap();
        let key = if pi == 0 { "A" } else { "B" };
        assert_eq!(
            c8["geometry"][key]["id"].as_str().unwrap(),
            id,
            "point order"
        );
        let (meas, err) = (f(p4, "measured_ctr_fwhm_ps"), f(p4, "measured_err_ps"));
        let op = &opt["points"][pi];
        assert_eq!(op["id"].as_str().unwrap(), id);
        let length_mm = 2.0 * c8["geometry"][key]["half_sizes_mm"][2].as_f64().unwrap();
        let mk_state = |name: &str| -> State {
            let s = &op["states"][name];
            State {
                uni_lce: f(s, "uniform_lce"),
                uni: hist_of(&s["uniform_hist"]),
                slices: s["slices"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| (f(v, "lce"), hist_of(&v["transit_hist"])))
                    .collect(),
                length_mm,
            }
        };
        let (st_c, st_lo, st_hi) = (
            mk_state("centre"),
            mk_state("lce_min_corner"),
            mk_state("lce_max_corner"),
        );
        let mut centre = [0.0; 6];
        let mut ranges = [[0.0; 2]; 6];
        for (i, k) in KEYS.iter().enumerate() {
            let src = if *k == "rise_ns" {
                rise8
            } else {
                &p4["params"][*k]
            };
            centre[i] = f(src, "centre");
            let r = src["range"].as_array().unwrap();
            ranges[i] = [r[0].as_f64().unwrap(), r[1].as_f64().unwrap()];
        }
        let mut modes_json = serde_json::Map::new();
        let mut primary_c2 = "FAIL".to_string();
        for mode in [Mode::Off, Mode::OpticalOnly, Mode::On, Mode::OnNear] {
            let (e_c, kb, led_c) = led_best(&centre, &st_c, mode, ev_c, seed, &cx);
            let cfd_c = e_c.cfd;
            // 2^7 corners only for the two models that enter the verdict tables
            let full = matches!(mode, Mode::Off | Mode::On);
            let mut led = Verdict::new();
            let mut cfd = Verdict::new();
            if full {
                for m in 0..128u32 {
                    let mut x = centre;
                    for i in 0..6 {
                        x[i] = ranges[i][((m >> i) & 1) as usize];
                    }
                    let st = if (m >> 6) & 1 == 0 { &st_lo } else { &st_hi };
                    let (e, _, l) = led_best(&x, st, mode, ev_pt, corner_seed(seed, m), &cx);
                    led.add(l);
                    cfd.add(e.cfd);
                }
            }
            let (vl, vc) = (
                verdict_json(led_c, &led, meas, full),
                verdict_json(cfd_c, &cfd, meas, full),
            );
            println!(
                "{id} {:<28} LEDbest k={:>4}: {:?} {} {}   CFD: {:?} {} {}",
                mode.name(),
                thr[kb],
                led_c.map(|v| (v * 10.0).round() / 10.0),
                vl["range_ps"],
                vl["C2"],
                cfd_c.map(|v| (v * 10.0).round() / 10.0),
                vc["range_ps"],
                vc["C2"]
            );
            if mode == Mode::On {
                primary_c2 = vl["C2"].as_str().unwrap().to_string();
            }
            modes_json.insert(
                mode.name().into(),
                json!({"threshold_best_spe": thr[kb],
                    "led_ctr_by_threshold_ps_centre_eval": e_c.led,
                    "corners_evaluated": full,
                    "led_best": vl, "cfd": vc}),
            );
        }
        all_pass &= primary_c2 == "PASS";
        // information only: Cramer-Rao bound at the centre, DOI off (uniform emission)
        let p = params(&centre, fx);
        let n_pe = (f(fx, "energy_mev") * centre[0] * st_c.uni_lce * centre[1]).round() as u64;
        let crlb = time_resolution_bound(&p, &st_c.uni, &[n_pe]).ok();
        let crlb_ok = crlb
            .as_ref()
            .filter(|b| b.method != "trivial" && b.ctr_fwhm_ps.is_finite() && b.ctr_fwhm_ps > 0.0);
        println!(
            "{id} CRLB (centre, DOI off, N={n_pe}): {:?}",
            crlb.as_ref().map(|b| (&b.method, b.ctr_fwhm_ps))
        );
        out.push(json!({
            "id": id, "measured_ctr_fwhm_ps": meas, "measured_err_ps": err,
            "length_mm": length_mm,
            "lce_uniform": {"centre": st_c.uni_lce, "min": st_lo.uni_lce, "max": st_hi.uni_lce},
            "modes": modes_json, "C2_primary_led_best_doi_on": primary_c2,
            "crlb_centre_doi_off": crlb_ok.map(|b| json!({"ctr_fwhm_ps": b.ctr_fwhm_ps, "method": b.method, "n_pe": n_pe})),
            "crlb_status": if crlb_ok.is_some() { "EVALUATED" } else { "NOT_EVALUATED" },
            "crlb_note": "yalniz bilgi, olcut degil; tek ustel yukselme; zaman damgasi DOI'den bagimsiz tek dagilim",
        }));
    }
    let res = json!({
        "task": "TM.8", "blind": false,
        "blind_note": "post-hoc, kor degil: olculen CTR degerleri ve TM.4-TM.7 sonuclari kilitten once biliniyordu; hicbir parametre CTR olcumune gore secilmedi.",
        "tm8_lock_bytes": raw8.len(), "tm4_lock_bytes": raw4.len(),
        "mu_total_per_cm_xcom_511keV": mu_cm,
        "events_per_corner": ev_pt, "events_centre": ev_c, "seed": seed,
        "noise_note": "noise_rms_mv = 0 (TM.4 kilidi): elektronik gurultu modelde yok; lider-kenar esik taramasi yalniz foton istatistigi ve sensor yukselmesiyle sekillenir, gercek gurultulu en iyi esik OLCULMEDI.",
        "points": out, "C2_overall_primary": if all_pass { "PASS" } else { "FAIL" },
    });
    std::fs::write(
        "validation/tm8/results_tm8.json",
        serde_json::to_string_pretty(&res).unwrap(),
    )
    .expect("write");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unscanned_corners_are_not_evaluated_not_fail() {
        let v = Verdict::new();
        let j = verdict_json(Some(100.0), &v, 100.0, false);
        assert_eq!(j["C2"], "NOT_EVALUATED");
        assert!(j["range_ps"].is_null());
        // full scan but no finite corner: still no range, never PASS
        let j = verdict_json(Some(100.0), &v, 100.0, true);
        assert_eq!(j["C2"], "NOT_EVALUATED");
        assert!(j["range_ps"].is_null());
    }

    #[test]
    fn non_finite_values_are_not_counted() {
        let mut v = Verdict::new();
        v.add(Some(f64::NAN));
        v.add(Some(f64::INFINITY));
        v.add(Some(f64::NEG_INFINITY));
        v.add(None);
        assert_eq!(v.n_ok, 0);
        v.add(Some(90.0));
        v.add(Some(110.0));
        assert_eq!((v.n_ok, v.range()), (2, Some([90.0, 110.0])));
        let j = verdict_json(Some(f64::NAN), &v, 100.0, true);
        assert_eq!(j["C2"], "FAIL"); // centre not finite: cannot be within 25 %
        assert_eq!(verdict_json(Some(100.0), &v, 100.0, true)["C2"], "PASS");
        assert_eq!(verdict_json(Some(100.0), &v, 150.0, true)["C2"], "FAIL");
    }

    /// The old `seed ^ (m+1)` then `^ (k+1)` gave identical seeds whenever `(m+1)^(k+1)`
    /// repeated (all m == k, symmetric pairs).
    #[test]
    fn corner_and_slice_seeds_do_not_collide() {
        let seed = 1234567u64;
        let mut all = std::collections::HashSet::new();
        let mut n = 0usize;
        for m in 0..128u32 {
            assert!(all.insert(corner_seed(seed, m)));
            n += 1;
            for k in 0..16usize {
                assert!(all.insert(slice_seed(corner_seed(seed, m), k)), "m{m} k{k}");
                n += 1;
            }
        }
        assert_eq!(all.len(), n);
        assert_ne!(
            slice_seed(corner_seed(seed, 3), 2),
            slice_seed(corner_seed(seed, 2), 3)
        );
        for m in 0..16u32 {
            assert_ne!(slice_seed(corner_seed(seed, m), m as usize), seed);
        }
    }
}
