//! TM.9 root-cause study of the KS.1 CTR deficit (every number is a model run, nothing is fitted
//! to the KS.1 measurements). Inputs come from the KS.1/TM.8/TM.4 locks (read only) and
//! `target/ks1/optics_ks1.json` (run `ks1_lce` first). Modes:
//!   diag  : P11, one run per optical state, CTR versus threshold (bimodality of the draws)
//!           (the only mode with two thresholds below the locked scan, to test the scan edge)
//!   ablate: the 11 KS.1 points at the centre inputs with each model change alone and together,
//!           on the locked KS.1/TM.8 threshold scan, so `base` is the KS.1 estimator
//!   rise  : noise effect at the lower end, nominal and upper end of the locked sensor rise range
//! POST-HOC: results here are not a validation, a new blind test is required.
//!   cargo run --release -p df-engine-lod0 --example tm9_ctr -- diag
//!   cargo run --release -p df-engine-lod0 --example tm9_ctr -- ablate [noise_over_spe]
//!   cargo run --release -p df-engine-lod0 --example tm9_ctr -- rise <noise_over_spe>
//! `noise_over_spe` is the electronic noise rms divided by the model's OWN single-SPAD amplitude
//! (TM.10: 4 mV / 130 mV = 0.0308 from Gundacker et al. 2023, Phys. Med. Biol. 68 165016; the
//! mV value is never copied, the model's amplitude depends on its 50 ohm / 3 GHz chain).
//! Without a noise ratio the noise conditions are NOT run and are written as null.
use df_core::Rng;
use df_engine_lod0::doi::{depth_slice, flight_ns, sample_depth_mm};
use df_engine_lod0::timing::{
    run_timing_mix_scan, spread, ArrivalMix, OpticalTransit, TimingParams,
};
use df_engine_lod0::{SensorArtifact, SensorPulseEvent};
use serde_json::{json, Value};

const FWHM_PER_SIGMA: f64 = 2.354_820_045;
/// Nominal SiPM gain. The KS.1 lock has no per-device gain. Thresholds and noise are both set
/// relative to the single-SPAD amplitude, so the gain cancels (test `gain_cancels_...`).
const NOMINAL_GAIN: f64 = 1e6;
/// Extra thresholds [spe] below the locked scan, `diag` only.
const EDGE_THRESHOLDS_SPE: [f64; 2] = [0.1, 0.25];
const EVENTS: usize = 6000;

fn f(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or_else(|| panic!("missing {k}"))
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

struct State {
    slices: Vec<(f64, OpticalTransit)>,
    length_mm: f64,
}

/// One model configuration of the study.
#[derive(Clone)]
struct Cfg {
    ly: f64,
    pde: f64,
    sptr_ns: f64,
    /// decay mixture [(tau, weight)]; one entry = single exponential
    decay: Vec<(f64, f64)>,
    rise_ns: f64,
    sensor_rise_ns: f64,
    noise_mv: f64,
    gain: f64,
}

/// Sensor artifact of events with `n_pe` photoelectrons; gain and charge come from one number.
fn sensor_of(c: &Cfg, fall_ns: f64, n_pe: impl Iterator<Item = u64>) -> SensorArtifact {
    SensorArtifact {
        sensor_id: "tm9".into(),
        effective_qe_or_pde: c.pde,
        operating_point: None,
        effective_gain: c.gain,
        tts_sigma_ns: 0.0,
        events: n_pe
            .enumerate()
            .map(|(i, n)| SensorPulseEvent {
                event_id: i,
                n_optical_photons: n,
                n_fired_or_pe: n,
                total_charge_pc: n as f64 * c.gain * 1.602e-19 * 1e12,
                tau_rise_ns: c.sensor_rise_ns,
                tau_fall_ns: fall_ns,
            })
            .collect(),
    }
}

/// Threshold scan of a mode: the locked list, plus the edge points in `diag` only.
fn scan_thresholds(c8: &Value, mode: &str) -> Vec<f64> {
    let locked = c8["estimator"]["threshold_scan_spe"]
        .as_array()
        .expect("threshold_scan_spe")
        .iter()
        .map(|v| v.as_f64().expect("threshold"));
    if mode == "diag" {
        EDGE_THRESHOLDS_SPE.into_iter().chain(locked).collect()
    } else {
        locked.collect()
    }
}

/// Noise ratio argument: absent = 0 (noise not run); anything not finite and >= 0 is an error.
fn parse_ratio(arg: Option<&str>) -> Result<f64, String> {
    let Some(a) = arg else { return Ok(0.0) };
    match a.parse::<f64>() {
        Ok(v) if v.is_finite() && v >= 0.0 => Ok(v),
        _ => Err(format!("noise_over_spe must be a number >= 0, got '{a}'")),
    }
}

/// Ablation conditions `(name, two_decay, noise_over_spe)`; `None` = not run. At zero ratio the
/// noise conditions would only repeat base/two_decay, so they are not run.
fn conditions(ratio: f64) -> [(&'static str, bool, Option<f64>); 4] {
    let nz = (ratio > 0.0).then_some(ratio);
    [
        ("base", false, Some(0.0)),
        ("two_decay", true, Some(0.0)),
        ("noise", false, nz),
        ("both", true, nz),
    ]
}

/// Centre configuration of a KS.1 point (noise-free).
fn cfg_of(k1: &Value, p: &Value, two_decay: bool, sensor_rise_ns: f64) -> Cfg {
    let cr = &k1["crystals"][p["crystal"].as_str().unwrap()];
    let list = |k: &str| -> Vec<f64> {
        let a = cr[k].as_array().unwrap();
        a.iter().map(|v| v.as_f64().unwrap()).collect()
    };
    let (td, fr) = (list("tau_d_ns"), list("frac"));
    let tau_eff = 1.0 / td.iter().zip(&fr).map(|(t, a)| a / t).sum::<f64>();
    Cfg {
        ly: f(cr, "ly_ph_per_mev"),
        pde: f(p, "pde"),
        sptr_ns: f(p, "sptr_fwhm_ps") / FWHM_PER_SIGMA * 1e-3,
        decay: if two_decay {
            td.into_iter().zip(fr).collect()
        } else {
            vec![(tau_eff, 1.0)]
        },
        rise_ns: f(cr, "tau_r_ps") * 1e-3,
        sensor_rise_ns,
        noise_mv: 0.0,
        gain: NOMINAL_GAIN,
    }
}

/// Sets the noise from the ratio and THIS configuration's own single-SPAD amplitude.
fn with_noise(mut c: Cfg, ratio: f64, cx: &Ctx) -> Cfg {
    c.noise_mv = ratio * spe_amplitude_mv(&c, cx);
    c
}

struct Ctx<'a> {
    fx: &'a Value,
    thr: &'a [f64],
    mu_mm: f64,
}

/// CTR [ps] and number of stamped events at every scan threshold.
fn estimate(c: &Cfg, st: &State, events: usize, seed: u64, cx: &Ctx) -> Vec<(Option<f64>, usize)> {
    let p = TimingParams {
        scint_rise_ns: c.rise_ns,
        scint_decay_ns: c.decay[0].0,
        transit_sigma_ns: c.sptr_ns,
        sensor_rise_ns: c.sensor_rise_ns,
        sensor_fall_ns: f(cx.fx, "sensor_fall_ns"),
        feedback_r_ohm: f(cx.fx, "feedback_r_ohm"),
        bandwidth_mhz: f(cx.fx, "bandwidth_mhz"),
        noise_rms_mv: c.noise_mv,
        le_threshold_mv: None,
        cfd_fraction: f(cx.fx, "cfd_fraction"),
        dt_ns: f(cx.fx, "dt_ns"),
    };
    let mix = ArrivalMix::new(vec![(c.rise_ns, 1.0)], 0.0)
        .and_then(|m| m.with_decay(c.decay.clone()))
        .expect("mixture");
    let e_mev = f(cx.fx, "energy_mev");
    let nslice = st.slices.len();
    let mut rng = Rng::new(seed ^ 0x00D0_1D01);
    let mut by_slice: Vec<Vec<(u64, f64)>> = vec![Vec::new(); nslice];
    for _ in 0..events {
        let d = sample_depth_mm(rng.next_f64(), cx.mu_mm, st.length_mm);
        let k = depth_slice(d, st.length_mm, nslice);
        let n = rng.next_poisson(e_mev * c.ly * st.slices[k].0 * c.pde);
        by_slice[k].push((n, flight_ns(d)));
    }
    let mut stamps: Vec<Vec<f64>> = vec![Vec::new(); cx.thr.len()];
    for (k, evs) in by_slice.iter().enumerate() {
        if evs.is_empty() {
            continue;
        }
        let sensor = sensor_of(c, f(cx.fx, "sensor_fall_ns"), evs.iter().map(|e| e.0));
        let idx: Vec<usize> = (0..evs.len()).collect();
        let r = run_timing_mix_scan(
            &sensor,
            &idx,
            "tm9",
            &p,
            &st.slices[k].1,
            &mix,
            cx.thr,
            seed ^ (k as u64 + 1),
        )
        .expect("scan");
        for (i, &(_, off)) in evs.iter().enumerate() {
            for (j, t) in r.t_le_scan_ns[i].iter().enumerate() {
                if let Some(t) = t {
                    stamps[j].push(t + off);
                }
            }
        }
    }
    stamps
        .iter()
        .map(|s| (spread(s).map(|v| v.ctr_fwhm_ps), s.len()))
        .collect()
}

/// Single-SPAD amplitude [mV] of the model chain (same charge per pe as `estimate`).
fn spe_amplitude_mv(c: &Cfg, cx: &Ctx) -> f64 {
    let p = TimingParams {
        scint_rise_ns: c.rise_ns,
        scint_decay_ns: c.decay[0].0,
        transit_sigma_ns: c.sptr_ns,
        sensor_rise_ns: c.sensor_rise_ns,
        sensor_fall_ns: f(cx.fx, "sensor_fall_ns"),
        feedback_r_ohm: f(cx.fx, "feedback_r_ohm"),
        bandwidth_mhz: f(cx.fx, "bandwidth_mhz"),
        noise_rms_mv: 0.0,
        le_threshold_mv: None,
        cfd_fraction: f(cx.fx, "cfd_fraction"),
        dt_ns: f(cx.fx, "dt_ns"),
    };
    let sensor = sensor_of(c, f(cx.fx, "sensor_fall_ns"), std::iter::once(1));
    let mix = ArrivalMix::new(vec![(c.rise_ns, 1.0)], 0.0).expect("mixture");
    let hist = OpticalTransit::from_hist(&[(0.0, 1.0), (0.1, 0.0)]).expect("hist");
    run_timing_mix_scan(&sensor, &[0], "tm9", &p, &hist, &mix, &[1.0], 1)
        .expect("probe")
        .artifact
        .summary
        .single_pe_amplitude_mv
}

/// Best threshold on an independent selection set, value on a second set (as in KS.1).
fn led_best(c: &Cfg, st: &State, events: usize, seed: u64, cx: &Ctx) -> Option<(f64, f64)> {
    let sel = estimate(c, st, events, seed ^ 0x5E1E_C7ED, cx);
    let kb = sel
        .iter()
        .enumerate()
        .filter_map(|(i, v)| v.0.map(|v| (i, v)))
        .min_by(|a, b| a.1.total_cmp(&b.1))?
        .0;
    let ev = estimate(c, st, events, seed, cx);
    ev[kb].0.map(|v| (v, cx.thr[kb]))
}

fn main() {
    let rd = |p: &str| -> Value {
        serde_json::from_slice(&std::fs::read(p).unwrap_or_else(|_| panic!("read {p}")))
            .unwrap_or_else(|_| panic!("json {p}"))
    };
    let k1 = rd("validation/ks1/criteria_ks1.json");
    let c4 = rd("validation/tm4/criteria_tm4.json");
    let c8 = rd("validation/tm8/criteria_tm8.json");
    let xc = rd("validation/tm8/xcom_lyso.json");
    let opt = rd("target/ks1/optics_ks1.json");
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(String::as_str).unwrap_or("diag");
    let ratio = parse_ratio(args.get(2).map(String::as_str)).unwrap_or_else(|e| panic!("{e}"));
    let thr = scan_thresholds(&c8, mode);
    let cx = Ctx {
        fx: &c4["fixed"],
        thr: &thr,
        mu_mm: f(&xc["mu_per_cm"], "total_with_coherent") / 10.0,
    };
    let seed = k1["seed"].as_u64().unwrap();
    let rise_nominal = f(&k1["nominal"], "sensor_rise_ns");
    let mk_state = |set: &str, i: usize, length_mm: f64| -> State {
        let s = &opt["sets"][set]["states"][i];
        State {
            slices: s["slices"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| (f(v, "lce"), hist_of(&v["transit_hist"])))
                .collect(),
            length_mm,
        }
    };
    // centre optical state of a KS.1 point
    let centre = |p: &Value| -> State {
        let geom = p["geom"].as_str().unwrap();
        let len = 2.0 * k1["geometry"][geom]["half_sizes_mm"][2].as_f64().unwrap();
        mk_state(&format!("{geom}_n1.582"), 0, len)
    };
    let pts = k1["points"].as_array().unwrap();
    match mode {
        "diag" => {
            let p = pts.iter().find(|p| p["id"] == "P11").unwrap();
            let geom = p["geom"].as_str().unwrap();
            let len = 2.0 * k1["geometry"][geom]["half_sizes_mm"][2].as_f64().unwrap();
            let set = format!("{geom}_n1.582");
            let c = cfg_of(&k1, p, false, rise_nominal);
            let mut out = Vec::new();
            for i in 0..9 {
                let st = mk_state(&set, i, len);
                let name = opt["sets"][&set]["states"][i]["state"].clone();
                let lce = f(&opt["sets"][&set]["states"][i], "uniform_lce");
                let sc = estimate(&c, &st, EVENTS, seed, &cx);
                let best = led_best(&c, &st, EVENTS, seed, &cx);
                println!("state {i} {name} lce {lce:.3} best {best:?}");
                for (j, (v, n)) in sc.iter().enumerate() {
                    println!(
                        "   thr {:>5} spe  ctr {:?}  n {n}",
                        thr[j],
                        v.map(|v| v.round())
                    );
                }
                let scan: Vec<Value> = sc
                    .iter()
                    .enumerate()
                    .map(|(j, (v, n))| json!({"thr_spe": thr[j], "ctr_ps": v, "n": n}))
                    .collect();
                out.push(json!({"state": name, "uniform_lce": lce, "best": best, "scan": scan}));
            }
            std::fs::write(
                "target/ks1/tm9_diag_p11.json",
                serde_json::to_string_pretty(&out).unwrap(),
            )
            .unwrap();
        }
        "ablate" => {
            let spe_mv = spe_amplitude_mv(&cfg_of(&k1, &pts[0], false, rise_nominal), &cx);
            let noise = ratio * spe_mv;
            println!("single-SPAD amplitude of the model {spe_mv:.3} mV, noise {noise:.4} mV");
            let mut rows = Vec::new();
            for p in pts {
                let st = centre(p);
                let mut row = json!({"id": p["id"]});
                for (name, two, nz) in conditions(ratio) {
                    let r = nz.and_then(|nz| {
                        let c = with_noise(cfg_of(&k1, p, two, rise_nominal), nz, &cx);
                        led_best(&c, &st, EVENTS, seed, &cx)
                    });
                    row[name] = json!(r.map(|r| r.0));
                    row[format!("{name}_thr")] = json!(r.map(|r| r.1));
                }
                println!("{row}");
                rows.push(row);
            }
            let status = if ratio > 0.0 {
                "RUN"
            } else {
                "NOT_RUN (no noise ratio given; noise and both are null, effect not measured)"
            };
            let out = json!({"noise_over_spe": ratio, "model_spe_mv": spe_mv,
                "noise_rms_mv": noise, "noise_status": status, "threshold_scan_spe": thr,
                "rows": rows});
            // noise runs are the TM.10 POST-HOC table; the zero-noise run stays under target/
            let dest = if ratio > 0.0 {
                std::fs::create_dir_all("validation/tm10").unwrap();
                "validation/tm10/ablate_noise.json"
            } else {
                "target/ks1/tm9_ablate.json"
            };
            std::fs::write(dest, serde_json::to_string_pretty(&out).unwrap()).unwrap();
        }
        "rise" => {
            assert!(ratio > 0.0, "rise mode needs noise_over_spe > 0");
            let range = &c4["points"][0]["params"]["sensor_rise_ns"]["range"];
            let ends = [0, 1].map(|i| range[i].as_f64().expect("sensor_rise_ns range"));
            let mut rows = Vec::new();
            for rise in [ends[0], rise_nominal, ends[1]] {
                for p in pts {
                    let st = centre(p);
                    let c = cfg_of(&k1, p, false, rise);
                    let n = with_noise(c.clone(), ratio, &cx);
                    let b = led_best(&c, &st, EVENTS, seed, &cx);
                    let r = led_best(&n, &st, EVENTS, seed, &cx);
                    let row = json!({"id": p["id"], "sensor_rise_ns": rise,
                        "noise_rms_mv": n.noise_mv,
                        "base": b.map(|v| v.0), "base_thr": b.map(|v| v.1),
                        "noise": r.map(|v| v.0), "noise_thr": r.map(|v| v.1)});
                    println!("{row}");
                    rows.push(row);
                }
            }
            let out = json!({"post_hoc": true, "noise_over_spe": ratio, "rows": rows});
            std::fs::write(
                "validation/tm9/noise_rise_sensitivity.json",
                serde_json::to_string_pretty(&out).unwrap(),
            )
            .unwrap();
        }
        m => panic!("unknown mode {m}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lock(p: &str) -> Value {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../validation/");
        serde_json::from_slice(&std::fs::read(format!("{root}{p}")).unwrap()).unwrap()
    }

    fn state() -> State {
        let h = OpticalTransit::from_hist(&[(0.0, 0.7), (0.02, 0.3)]).unwrap();
        State {
            slices: vec![(0.5, h.clone()), (0.45, h)],
            length_mm: 3.0,
        }
    }

    #[test]
    fn only_diag_extends_the_locked_threshold_scan() {
        let c8 = lock("tm8/criteria_tm8.json");
        let locked: Vec<f64> = c8["estimator"]["threshold_scan_spe"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect();
        assert_eq!(locked[0], 0.5);
        assert_eq!(scan_thresholds(&c8, "ablate"), locked);
        assert_eq!(scan_thresholds(&c8, "rise"), locked);
        let diag = scan_thresholds(&c8, "diag");
        assert_eq!(diag[..2], EDGE_THRESHOLDS_SPE);
        assert_eq!(diag[2..], locked);
    }

    #[test]
    fn zero_or_bad_noise_ratio_never_yields_a_noise_result() {
        for (name, _, nz) in conditions(0.0) {
            assert_eq!(nz.is_none(), name == "noise" || name == "both", "{name}");
        }
        assert!(conditions(0.03).iter().all(|c| c.2.is_some()));
        assert_eq!(conditions(0.03)[2].2, Some(0.03));
        assert_eq!(parse_ratio(None), Ok(0.0));
        assert_eq!(parse_ratio(Some("0.030769")), Ok(0.030769));
        for bad in ["0,03", "abc", "-0.1", "NaN", "inf", ""] {
            assert!(parse_ratio(Some(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn gain_cancels_when_noise_is_relative_to_the_spad_amplitude() {
        let (k1, c4) = (lock("ks1/criteria_ks1.json"), lock("tm4/criteria_tm4.json"));
        let thr = [0.5, 2.0, 6.0];
        let cx = Ctx {
            fx: &c4["fixed"],
            thr: &thr,
            mu_mm: 0.08,
        };
        let st = state();
        let run = |c: &Cfg| estimate(c, &st, 150, 7, &cx);
        let lo = cfg_of(&k1, &k1["points"][6], false, 0.2);
        let mut hi = lo.clone();
        hi.gain = 3.0 * lo.gain;

        // one gain feeds both the artifact field and the charge
        let s = sensor_of(&hi, 2.0, [5u64].into_iter());
        assert_eq!(s.effective_gain, hi.gain);
        let q = 5.0 * s.effective_gain * 1.602e-19 * 1e12;
        assert!((s.events[0].total_charge_pc / q - 1.0).abs() < 1e-12);
        let amp = spe_amplitude_mv(&hi, &cx) / spe_amplitude_mv(&lo, &cx);
        assert!((amp - 3.0).abs() < 1e-9);

        let clean = run(&lo);
        let (a, b) = (
            run(&with_noise(lo.clone(), 0.2, &cx)),
            run(&with_noise(hi.clone(), 0.2, &cx)),
        );
        for ((x, y), c) in a.iter().zip(&b).zip(&clean) {
            assert_eq!(x.1, y.1);
            let (x, y) = (x.0.unwrap(), y.0.unwrap());
            assert!((x / y - 1.0).abs() < 1e-6, "{x} {y}");
            // the noise reaches the model
            assert!((x - c.0.unwrap()).abs() > 1e-6);
        }
        // a fixed mV noise would NOT cancel: the ratio convention is what makes the gain drop out
        hi.noise_mv = with_noise(lo, 0.2, &cx).noise_mv;
        assert!(run(&hi)
            .iter()
            .zip(&a)
            .any(|(x, y)| (x.0.unwrap() - y.0.unwrap()).abs() > 1e-6));
    }

    #[test]
    fn noise_follows_the_amplitude_at_the_configured_sensor_rise() {
        let (k1, c4) = (lock("ks1/criteria_ks1.json"), lock("tm4/criteria_tm4.json"));
        let cx = Ctx {
            fx: &c4["fixed"],
            thr: &[1.0],
            mu_mm: 0.08,
        };
        let at = |rise| with_noise(cfg_of(&k1, &k1["points"][0], false, rise), 0.03, &cx);
        let (fast, slow) = (at(0.1), at(0.5));
        assert_eq!(slow.sensor_rise_ns, 0.5);
        assert!(slow.noise_mv < fast.noise_mv);
        for c in [&fast, &slow] {
            assert!((c.noise_mv / spe_amplitude_mv(c, &cx) - 0.03).abs() < 1e-12);
        }
    }

    #[test]
    fn recorded_tm9_ablation_does_not_present_noise_as_measured() {
        let r = lock("tm9/ablate_tm9.json");
        assert_eq!(r["noise_over_spe"], 0.0);
        assert!(r["noise_status"].as_str().unwrap().starts_with("NOT_RUN"));
        let rows = r["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 11);
        for row in rows {
            assert!(row["base"].is_f64() && row["two_decay"].is_f64());
            assert!(row["noise"].is_null() && row["both"].is_null());
        }
        // the TM.10 run did use noise: every point differs from its noise-free partner
        let n = lock("tm10/ablate_noise.json");
        for row in n["rows"].as_array().unwrap() {
            assert_ne!(row["noise"], row["base"], "{}", row["id"]);
            assert_ne!(row["both"], row["two_decay"], "{}", row["id"]);
        }
    }
}
