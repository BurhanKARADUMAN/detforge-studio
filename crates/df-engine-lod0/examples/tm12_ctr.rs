//! TM.12 (POST-HOC): CTR of the KS.1 and KS.4 points with the published optical prior and, for
//! KS.4, a finite sensor behind a cover window, next to the old optics. The timing model is the
//! `new` model of TM.11/KS.4, unchanged. Both seals are open, so nothing here is a validation; no
//! input is fitted to a measured CTR (`run` never reads one, `compare` only divides by them).
//!
//! `old` must reproduce TM.11 (`new` condition) and the KS.4 forecast centres; `compare` checks it.
//! The chain is also run on a published simulation (light transfer, not measurement).
//!
//!   cargo run --release -p df-optics --example tm12_lce
//!   cargo run --release -p df-engine-lod0 --example tm12_ctr -- run
//!   cargo run --release -p df-engine-lod0 --example tm12_ctr -- compare
use df_core::Rng;
use df_engine_lod0::doi::{depth_slice, flight_ns, sample_depth_mm};
use df_engine_lod0::timing::{
    run_timing_sensor_scan, spread, ArrivalMix, AvalancheNoise, OpticalTransit, TimingParams,
};
use df_engine_lod0::{SensorArtifact, SensorPulseEvent};
use serde_json::{json, Value};

const FWHM_PER_SIGMA: f64 = 2.354_820_045;
/// Charge of one avalanche [pC] at gain 1e6; cancels, thresholds and noise are relative to it.
const Q_PC: f64 = 1e6 * 1.602e-19 * 1e12;
/// TM.10/TM.11: 4 mV rms / 130 mV (Phys. Med. Biol. 68 165016).
const NOISE_OVER_SPE: f64 = 4.0 / 130.0;
const EVENTS_KS1: usize = 6000;
const EVENTS_KS4: usize = 24000;
const RUNS: &str = "validation/tm12/runs_tm12.json";

fn f(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or_else(|| panic!("missing {k}"))
}

fn list(v: &Value) -> Vec<f64> {
    v.as_array()
        .expect("array")
        .iter()
        .map(|x| x.as_f64().expect("number"))
        .collect()
}

fn read(p: &str) -> Value {
    serde_json::from_slice(&std::fs::read(p).unwrap_or_else(|e| panic!("{p}: {e}")))
        .unwrap_or_else(|e| panic!("{p}: {e}"))
}

fn write(p: &str, v: &Value) {
    std::fs::write(p, serde_json::to_string_pretty(v).expect("json") + "\n")
        .unwrap_or_else(|e| panic!("{p}: {e}"));
}

/// splitmix64 finalizer over two words (TM.10).
fn mix64(a: u64, b: u64) -> u64 {
    let mut z = a
        .wrapping_add(b.wrapping_mul(0x9E37_79B9_7F4A_7C15))
        .wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Depth slices: (light collection, transit distribution).
#[derive(Clone)]
struct State {
    slices: Vec<(f64, OpticalTransit)>,
    length_mm: f64,
}

fn state(job: &str, length_mm: f64) -> State {
    let v = read(&format!("target/tm12/{job}.json"));
    let slices = v["slices"]
        .as_array()
        .expect("slices")
        .iter()
        .map(|s| {
            let h: Vec<(f64, f64)> = s["transit_hist"]
                .as_array()
                .expect("hist")
                .iter()
                .map(|b| (b[0].as_f64().expect("t"), b[1].as_f64().expect("count")))
                .collect();
            (f(s, "lce"), OpticalTransit::from_hist(&h).expect("hist"))
        })
        .collect();
    State { slices, length_mm }
}

#[derive(Clone)]
struct Cfg {
    ly: f64,
    pde: f64,
    sptr_ns: f64,
    decay: Vec<(f64, f64)>,
    rise_ns: f64,
    sensor_rise_ns: f64,
    mu_mm: f64,
    /// 0 switches the gamma flight time off
    flight: f64,
    events: usize,
}

struct Ctx {
    thr: Vec<f64>,
    fixed: Value,
}

/// `[threshold][event]` leading-edge stamps [ns] and the mean photoelectron number.
fn stamps(c: &Cfg, st: &State, seed: u64, cx: &Ctx) -> (Vec<Vec<f64>>, f64) {
    let mix = ArrivalMix::single(c.rise_ns)
        .and_then(|m| m.with_decay(c.decay.clone()))
        .expect("mixture");
    let fall = f(&cx.fixed, "sensor_fall_ns");
    let scan = |n: &[u64], tr: &OpticalTransit, noise_rms_mv: f64, sd: u64| {
        let s = SensorArtifact {
            sensor_id: "tm12".into(),
            effective_qe_or_pde: c.pde,
            operating_point: None,
            effective_gain: 1e6,
            tts_sigma_ns: 0.0,
            events: n
                .iter()
                .enumerate()
                .map(|(i, &n)| SensorPulseEvent {
                    event_id: i,
                    n_optical_photons: n,
                    n_fired_or_pe: n,
                    total_charge_pc: n as f64 * Q_PC,
                    tau_rise_ns: c.sensor_rise_ns,
                    tau_fall_ns: fall,
                })
                .collect(),
        };
        let p = TimingParams {
            scint_rise_ns: c.rise_ns,
            scint_decay_ns: c.decay[0].0,
            transit_sigma_ns: c.sptr_ns,
            sensor_rise_ns: c.sensor_rise_ns,
            sensor_fall_ns: fall,
            feedback_r_ohm: f(&cx.fixed, "feedback_r_ohm"),
            bandwidth_mhz: f(&cx.fixed, "bandwidth_mhz"),
            noise_rms_mv,
            le_threshold_mv: None,
            cfd_fraction: f(&cx.fixed, "cfd_fraction"),
            dt_ns: f(&cx.fixed, "dt_ns"),
        };
        let idx: Vec<usize> = (0..n.len()).collect();
        let av = AvalancheNoise::default();
        run_timing_sensor_scan(&s, &idx, "tm12", &p, tr, &mix, &av, &cx.thr, sd).expect("scan")
    };
    let probe = scan(&[1], &OpticalTransit::instant(), 0.0, 1);
    let noise_mv = NOISE_OVER_SPE * probe.artifact.summary.single_pe_amplitude_mv;
    let nslice = st.slices.len();
    let mut rng = Rng::new(mix64(seed, 0));
    let mut by_slice: Vec<Vec<(u64, f64)>> = vec![Vec::new(); nslice];
    let mut pe = 0.0;
    for _ in 0..c.events {
        let d = sample_depth_mm(rng.next_f64(), c.mu_mm, st.length_mm);
        let k = depth_slice(d, st.length_mm, nslice);
        let n = rng.next_poisson(f(&cx.fixed, "energy_mev") * c.ly * st.slices[k].0 * c.pde);
        pe += n as f64;
        by_slice[k].push((n, c.flight * flight_ns(d)));
    }
    let mut out = vec![Vec::new(); cx.thr.len()];
    for (k, evs) in by_slice.iter().enumerate().filter(|(_, e)| !e.is_empty()) {
        let n: Vec<u64> = evs.iter().map(|e| e.0).collect();
        let r = scan(&n, &st.slices[k].1, noise_mv, mix64(seed, k as u64 + 1));
        for (&(_, off), ts) in evs.iter().zip(&r.t_le_scan_ns) {
            for (o, t) in out.iter_mut().zip(ts) {
                if let Some(t) = t {
                    o.push(t + off);
                }
            }
        }
    }
    (out, pe / c.events as f64)
}

/// Threshold from an independent selection set, CTR from the evaluation set.
fn evaluate(c: &Cfg, st: &State, seed: u64, cx: &Ctx) -> Value {
    let ctr = |s: &[f64]| spread(s).map(|v| v.ctr_fwhm_ps);
    let kb = stamps(c, st, mix64(seed, 0x5E1E_C7ED), cx)
        .0
        .iter()
        .enumerate()
        .filter_map(|(i, s)| ctr(s).map(|v| (i, v)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .expect("no stamped events")
        .0;
    let (ev, pe) = stamps(c, st, seed, cx);
    json!({"ctr_ps": ctr(&ev[kb]).expect("ctr"), "thr_spe": cx.thr[kb], "mean_pe": pe})
}

fn decay_of(cr: &Value) -> Vec<(f64, f64)> {
    list(&cr["tau_d_ns"])
        .into_iter()
        .zip(list(&cr["frac"]))
        .collect()
}

/// Light transfer of every slice multiplied by `k`, transit times unchanged.
fn scaled(st: &State, k: f64) -> State {
    let mut s = st.clone();
    s.slices.iter_mut().for_each(|v| v.0 *= k);
    s
}

fn run() {
    let inp = read("validation/tm12/inputs_tm12.json");
    let k1 = read("validation/ks1/criteria_ks1.json");
    let k4 = read("validation/ks4/criteria_ks4.json");
    let c4 = read("validation/tm4/criteria_tm4.json");
    let c8 = read("validation/tm8/criteria_tm8.json");
    let xc = read("validation/tm8/xcom_lyso.json");
    let opt = read("validation/tm12/optics_summary_tm12.json");
    let cx = Ctx {
        thr: list(&c8["estimator"]["threshold_scan_spe"]),
        fixed: c4["fixed"].clone(),
    };
    let mu1 = f(&xc["mu_per_cm"], "total_with_coherent") / 10.0;
    let mut out = json!({"task": "TM.12", "post_hoc": true, "events_ks1": EVENTS_KS1,
        "events_ks4": EVENTS_KS4, "noise_over_spe": NOISE_OVER_SPE,
        "ks1": {}, "ks4": {}, "published_simulation": {}, "sensitivity_P7": {}});
    let done = |group: &str, id: &str, cond: &str, r: Value, out: &mut Value| {
        println!("{id} {cond}: {:.2} @ {}", f(&r, "ctr_ps"), r["thr_spe"]);
        out[group][id][cond] = r;
        write(RUNS, out);
    };

    // chain against the published simulation, before any point of the two seals
    let e = &inp["published_simulation"];
    for (len, job) in [(3.0, "GREASE3"), (20.0, "GREASE20")] {
        let st = state(&format!("{job}_published_full"), len);
        let c = Cfg {
            ly: f(e, "ly_ph_per_mev"),
            pde: f(e, "pde"),
            sptr_ns: f(e, "sptr_sigma_ps") * 1e-3,
            decay: vec![(f(e, "decay_ns"), 1.0)],
            rise_ns: f(e, "rise_ps") * 1e-3,
            sensor_rise_ns: f(&k1["nominal"], "sensor_rise_ns"),
            mu_mm: mu1,
            flight: 1.0,
            events: EVENTS_KS4,
        };
        let mut off = st.clone();
        off.slices
            .iter_mut()
            .for_each(|s| s.1 = OpticalTransit::instant());
        let mut full = st.clone();
        full.slices.iter_mut().for_each(|s| s.0 = 1.0);
        let still = Cfg {
            flight: 0.0,
            ..c.clone()
        };
        let seed = k1["seed"].as_u64().expect("seed");
        let id = format!("{len}mm");
        for (cond, c, s) in [
            ("standard", &c, &st),
            ("spread_off", &c, &off),
            ("lte1", &c, &full),
            ("spread_and_flight_off", &still, &off),
        ] {
            let r = evaluate(c, s, seed, &cx);
            done("published_simulation", &id, cond, r, &mut out);
        }
    }

    for (ip, p) in k1["points"].as_array().expect("points").iter().enumerate() {
        let id = p["id"].as_str().expect("id");
        let geom = p["geom"].as_str().expect("geom");
        let len = 2.0 * list(&k1["geometry"][geom]["half_sizes_mm"])[2];
        let cr = &k1["crystals"][p["crystal"].as_str().expect("crystal")];
        let c = Cfg {
            ly: f(cr, "ly_ph_per_mev"),
            pde: f(p, "pde"),
            sptr_ns: f(p, "sptr_fwhm_ps") / FWHM_PER_SIGMA * 1e-3,
            decay: decay_of(cr),
            rise_ns: f(cr, "tau_r_ps") * 1e-3,
            sensor_rise_ns: f(&k1["nominal"], "sensor_rise_ns"),
            mu_mm: mu1,
            flight: 1.0,
            events: EVENTS_KS1,
        };
        let seed = mix64(k1["seed"].as_u64().expect("seed"), ip as u64 + 1);
        for o in [
            "old",
            "published",
            "gap0.00",
            "gap0.05",
            "gap0.10",
            "gap0.15",
        ] {
            let st = state(&format!("KS1{geom}_{o}_full"), len);
            done("ks1", id, o, evaluate(&c, &st, seed, &cx), &mut out);
            if id == "P7" && o == "published" {
                let s = &inp["sensitivity_P7"];
                for r in list(&s["rise_ps"]) {
                    let mut v = c.clone();
                    v.rise_ns = r * 1e-3;
                    let n = format!("rise_{r}ps");
                    done(
                        "sensitivity_P7",
                        id,
                        &n,
                        evaluate(&v, &st, seed, &cx),
                        &mut out,
                    );
                }
                let l1 = list(&opt["transfer_n1.582_n1.42_n1.0"]["published"])[0];
                let st = scaled(&st, f(s, "lte") / l1);
                let r = evaluate(&c, &st, seed, &cx);
                done("sensitivity_P7", id, "lte_0.73", r, &mut out);
            }
        }
    }

    let cr = &k4["crystal_lgso"];
    for p in k4["points"].as_array().expect("points") {
        let id = p["id"].as_str().expect("id");
        let device = p["device"].as_str().expect("device");
        let geom = p["geom"].as_str().expect("geom");
        let len = 2.0 * list(&k4["geometry"][geom]["half_sizes_mm"])[2];
        let job = if geom == "G2x2x3" { "KS4G3" } else { "KS4G20" };
        assert_eq!(f(&k4["nominal"], "noise_over_spe"), NOISE_OVER_SPE);
        assert_eq!(f(&k4["nominal"], "crosstalk_lambda"), 0.0);
        assert_eq!(f(&k4["nominal"], "yield_sigma"), 0.0);
        let c = Cfg {
            ly: f(cr, "ly_ph_per_mev"),
            pde: f(&k4["setup"], "pde_420nm_at_12V_overvoltage"),
            sptr_ns: f(&k4["setup"]["devices"][device], "sptr_fwhm_ps") / FWHM_PER_SIGMA * 1e-3,
            decay: decay_of(cr),
            rise_ns: f(cr, "tau_r_ps") * 1e-3,
            sensor_rise_ns: f(&k4["nominal"], "sensor_rise_ns"),
            mu_mm: f(cr, "mu_per_cm") / 10.0,
            flight: 1.0,
            events: EVENTS_KS4,
        };
        let seed = k4["seed"].as_u64().expect("seed");
        for (cond, job) in [
            ("old", format!("{job}_old_full")),
            ("old_window", format!("{job}_old_{device}")),
            ("published", format!("{job}_published_full")),
            ("published_window", format!("{job}_published_{device}")),
            (
                "published_window_n1.41",
                format!("{job}_published_{device}_n1.41"),
            ),
            (
                "published_window_n1.57",
                format!("{job}_published_{device}_n1.57"),
            ),
        ] {
            let r = evaluate(&c, &state(&job, len), seed, &cx);
            done("ks4", id, cond, r, &mut out);
        }
    }
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    0.5 * (v[(n - 1) / 2] + v[n / 2])
}

/// Largest absolute value. `f64::max` drops NaN, so a non-finite entry is refused here.
fn max_abs(v: &[f64]) -> f64 {
    v.iter().fold(0.0, |a: f64, x| {
        assert!(x.is_finite(), "non-finite value {x} in a comparison");
        a.max(x.abs())
    })
}

/// Next to the open measurements (POST-HOC) and to the published simulation.
fn compare() {
    let a = read(RUNS);
    let inp = read("validation/tm12/inputs_tm12.json");
    let ctr = |v: &Value, c: &str| f(&v[c], "ctr_ps");
    let mut out = json!({"task": "TM.12",
        "status": "POST-HOC: measurements known, not a validation; KS.1 and KS.4 stay FAIL"});

    let e = &inp["published_simulation"];
    let limit = f(e, "accept_abs_rel_dev");
    let (mut rows, mut pass) = (vec![], true);
    for (key, want) in e["authors_mc_ps"].as_object().expect("table") {
        let (id, cond) = key.split_once('_').expect("key");
        let want = want.as_f64().expect("ps");
        let got = ctr(&a["published_simulation"][id], cond);
        let dev = got / want - 1.0;
        pass &= dev.abs() <= limit;
        println!("{key}: {got:.1} authors' MC {want} ({:+.1}%)", 100.0 * dev);
        rows.push(json!({"case": key, "authors_mc_ps": want, "ctr_ps": got, "rel_dev": dev}));
    }
    out["published_simulation"] = json!({"limit_abs_rel_dev": limit,
        "status": if pass { "PASS" } else { "FAIL" }, "rows": rows});

    // the old optics must be the recorded model, otherwise "old" is not the old result
    let t11 = read("validation/tm11/audit_tm11.json");
    let locked4 = read("validation/ks4/predictions_ks4.json");
    let mut diffs = Vec::new();
    for r in t11["rows"].as_array().expect("rows") {
        let id = r["id"].as_str().expect("id");
        diffs.push(ctr(&a["ks1"][id], "old") - ctr(&r["conditions"], "new"));
    }
    for p in locked4["ctr_predictions"].as_array().expect("points") {
        let id = p["id"].as_str().expect("id");
        diffs.push(ctr(&a["ks4"][id], "old") - f(p, "ctr_fwhm_ps_centre"));
    }
    let worst = max_abs(&diffs);
    println!("old optics against TM.11 new and KS.4 centres: max |difference| {worst:.2e} ps");
    assert!(worst < 1e-6, "the old model is not reproduced");
    out["old_vs_recorded_max_abs_diff_ps"] = json!(worst);

    for (set, file) in [
        ("ks1", "validation/ks1/comparison_ks1.json"),
        ("ks4", "validation/ks4/comparison_ks4.json"),
    ] {
        let m = read(file);
        let pts = m["points"].as_array().expect("points");
        let mut rows = Vec::new();
        let conds: Vec<String> = a[set][pts[0]["id"].as_str().expect("id")]
            .as_object()
            .expect("conditions")
            .keys()
            .cloned()
            .collect();
        for p in pts {
            let id = p["id"].as_str().expect("id");
            let meas = f(p, "measured_ps");
            let mut o = json!({"id": id, "measured_ps": meas,
                "locked_centre_ps": p["pred_centre_ps"]});
            for c in &conds {
                let v = ctr(&a[set][id], c);
                o[c] = json!({"ctr_ps": v, "rel_dev": v / meas - 1.0,
                    "mean_pe": a[set][id][c]["mean_pe"], "thr_spe": a[set][id][c]["thr_spe"]});
            }
            rows.push(o);
        }
        let mut sum = serde_json::Map::new();
        for c in &conds {
            let dev: Vec<f64> = rows.iter().map(|r| f(&r[c], "rel_dev")).collect();
            let abs: Vec<f64> = dev.iter().map(|d| d.abs()).collect();
            let v = json!({"median_abs_rel_dev": median(abs), "max_abs_rel_dev": max_abs(&dev)});
            let line: Vec<String> = dev.iter().map(|d| format!("{:+.1}", 100.0 * d)).collect();
            println!("{set} {c}: {v} [{}]", line.join(" "));
            sum.insert(c.clone(), v);
        }
        out[set] = json!({"points": rows, "summary": sum});
    }
    // does the finite sensor turn the order of S1 (2 mm) and S2 (4 mm)?
    let mut order = serde_json::Map::new();
    for c in a["ks4"]["S1"].as_object().expect("conditions").keys() {
        let (s1, s2) = (ctr(&a["ks4"]["S1"], c), ctr(&a["ks4"]["S2"], c));
        println!("S1 - S2, {c}: {:+.2} ps", s1 - s2);
        order.insert(
            c.clone(),
            json!({"S1_minus_S2_ps": s1 - s2, "S2_faster": s2 < s1}),
        );
    }
    out["S1_S2_order"] = json!(order);
    out["sensitivity_P7"] = a["sensitivity_P7"]["P7"].clone();
    println!("P7: {}", out["sensitivity_P7"]);
    write("validation/tm12/comparison_tm12.json", &out);
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("run") => run(),
        Some("compare") => compare(),
        _ => {
            eprintln!("usage: tm12_ctr run|compare");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(p: &str) -> String {
        format!("{}/../../{p}", env!("CARGO_MANIFEST_DIR"))
    }

    #[test]
    fn scaling_changes_the_light_only() {
        let st = State {
            slices: vec![(0.5, OpticalTransit::instant()); 2],
            length_mm: 3.0,
        };
        let s = scaled(&st, 0.8);
        assert!(s.slices.iter().all(|v| (v.0 - 0.4).abs() < 1e-12));
        assert!(s.slices.iter().all(|v| v.1.is_instant()) && s.length_mm == 3.0);
    }

    #[test]
    fn median_of_even_and_odd_samples() {
        assert_eq!(median(vec![3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median(vec![4.0, 1.0, 2.0, 3.0]), 2.5);
    }

    #[test]
    fn max_abs_takes_the_magnitude_and_refuses_non_finite_values() {
        assert_eq!(max_abs(&[0.1, -0.3, 0.2]), 0.3);
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            for v in [[bad, 0.1], [0.1, bad]] {
                assert!(std::panic::catch_unwind(|| max_abs(&v)).is_err(), "{v:?}");
            }
        }
    }

    /// JSON has no NaN: serde_json stores it as null, which `f` refuses.
    #[test]
    fn a_nan_ctr_in_the_runs_file_is_refused() {
        let v = json!({"ctr_ps": f64::NAN});
        assert!(v["ctr_ps"].is_null());
        assert!(std::panic::catch_unwind(|| f(&v, "ctr_ps")).is_err());
    }

    /// The recorded comparison follows from the recorded runs and says POST-HOC.
    #[test]
    fn recorded_comparison_is_consistent_with_the_runs() {
        let a = read(&root(RUNS));
        let c = read(&root("validation/tm12/comparison_tm12.json"));
        assert!(c["status"].as_str().expect("status").contains("POST-HOC"));
        for (set, n) in [("ks1", 11), ("ks4", 3)] {
            let p = c[set]["points"].as_array().expect("points");
            assert_eq!(p.len(), n);
            for r in p {
                let id = r["id"].as_str().expect("id");
                for k in ["old", "published"] {
                    let v = f(&a[set][id][k], "ctr_ps");
                    assert_eq!(v, f(&r[k], "ctr_ps"));
                    let d = v / f(r, "measured_ps") - 1.0;
                    assert!((d - f(&r[k], "rel_dev")).abs() < 1e-12);
                }
            }
        }
    }
}
