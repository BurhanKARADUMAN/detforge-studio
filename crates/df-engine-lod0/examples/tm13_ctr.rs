//! TM.13 (POST-HOC diagnosis): which candidate explains the CTR gap left by TM.12? The timing model
//! is the one of TM.12, unchanged; the leading-edge scan is extended below 0.5 photoelectrons with
//! a false-trigger limit. `predict` runs every candidate on a parameter grid and never reads a
//! measured CTR; `compare` sets the single parameter of each candidate on P1-P8 (label TANI,
//! diagnosis only, never a model input) and tests it on the points left out, with the rules of
//! `validation/tm13/criteria_tm13.json`.
//!
//!   cargo run --release -p df-optics --example tm12_lce
//!   cargo run --release -p df-optics --example tm13_lce
//!   cargo run --release -p df-engine-lod0 --example tm13_ctr -- predict
//!   cargo run --release -p df-engine-lod0 --example tm13_ctr -- compare
use df_core::Rng;
use df_engine_lod0::doi::{depth_slice, flight_ns, sample_depth_mm};
use df_engine_lod0::timing::{
    run_timing_sensor_scan, spread, ArrivalMix, AvalancheNoise, OpticalTransit, TimingParams,
};
use df_engine_lod0::timing_crlb::fisher_per_pe;
use df_engine_lod0::{SensorArtifact, SensorPulseEvent};
use serde_json::{json, Map, Value};

const FWHM_PER_SIGMA: f64 = 2.354_820_045;
/// Charge of one avalanche [pC] at gain 1e6; cancels, thresholds and noise are relative to it.
const Q_PC: f64 = 1e6 * 1.602e-19 * 1e12;
/// TM.10-TM.12: 4 mV rms / 130 mV.
const NOISE_OVER_SPE: f64 = 4.0 / 130.0;
const EVENTS_KS1: usize = 6000;
const EVENTS_KS4: usize = 24000;
/// Lowest threshold of the TM.12 scan [photoelectrons].
const TM12_MIN_THR: f64 = 0.5;
const PREDICTIONS: &str = "validation/tm13/predictions_tm13.json";
const CRITERIA: &str = "validation/tm13/criteria_tm13.json";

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
struct State {
    slices: Vec<(f64, OpticalTransit)>,
    length_mm: f64,
}

fn state(path: &str, length_mm: f64) -> State {
    let v = read(path);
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
    events: usize,
    // candidates; the defaults are the TM.12 model
    light: f64,
    noise: f64,
    crosstalk: f64,
    /// Relative sigma of the light yield; > 0 also applies the photopeak window.
    yield_sigma: f64,
}

struct Ctx {
    thr: Vec<f64>,
    fixed: Value,
    window: [f64; 2],
    false_trigger: Value,
}

/// Leading-edge scan of events with `n` photoelectrons.
fn scan(
    c: &Cfg,
    cx: &Ctx,
    n: &[u64],
    tr: &OpticalTransit,
    noise_rms_mv: f64,
    seed: u64,
) -> (Vec<Vec<Option<f64>>>, f64) {
    let mix = ArrivalMix::single(c.rise_ns)
        .and_then(|m| m.with_decay(c.decay.clone()))
        .expect("mixture");
    let s = SensorArtifact {
        sensor_id: "tm13".into(),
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
                tau_fall_ns: f(&cx.fixed, "sensor_fall_ns"),
            })
            .collect(),
    };
    let p = params(c, cx, noise_rms_mv);
    let idx: Vec<usize> = (0..n.len()).collect();
    let av = AvalancheNoise {
        crosstalk_lambda: c.crosstalk,
        ..Default::default()
    };
    let r = run_timing_sensor_scan(&s, &idx, "tm13", &p, tr, &mix, &av, &cx.thr, seed);
    let r = r.expect("scan");
    (r.t_le_scan_ns, r.artifact.summary.single_pe_amplitude_mv)
}

fn params(c: &Cfg, cx: &Ctx, noise_rms_mv: f64) -> TimingParams {
    TimingParams {
        scint_rise_ns: c.rise_ns,
        scint_decay_ns: c.decay[0].0,
        transit_sigma_ns: c.sptr_ns,
        sensor_rise_ns: c.sensor_rise_ns,
        sensor_fall_ns: f(&cx.fixed, "sensor_fall_ns"),
        feedback_r_ohm: f(&cx.fixed, "feedback_r_ohm"),
        bandwidth_mhz: f(&cx.fixed, "bandwidth_mhz"),
        noise_rms_mv,
        le_threshold_mv: None,
        cfd_fraction: f(&cx.fixed, "cfd_fraction"),
        dt_ns: f(&cx.fixed, "dt_ns"),
    }
}

/// Noise rms [mV] from its ratio to the single-photoelectron amplitude.
fn noise_mv(c: &Cfg, cx: &Ctx) -> f64 {
    let quiet = Cfg {
        crosstalk: 0.0,
        ..c.clone()
    };
    c.noise * scan(&quiet, cx, &[1], &OpticalTransit::instant(), 0.0, 1).1
}

/// Fraction of traces without any light that cross each threshold within the window.
fn false_triggers(c: &Cfg, cx: &Ctx) -> Vec<f64> {
    let mut n = vec![0u64; f(&cx.false_trigger, "events") as usize + 1];
    n[0] = 1; // sets the single-photoelectron amplitude, not counted
    let within = f(&cx.false_trigger, "window_ns");
    let tr = OpticalTransit::instant();
    let (t, _) = scan(c, cx, &n, &tr, noise_mv(c, cx), 0xFA15E);
    (0..cx.thr.len())
        .map(|k| {
            let hits = t[1..].iter().filter(|e| e[k].is_some_and(|t| t < within));
            hits.count() as f64 / (n.len() - 1) as f64
        })
        .collect()
}

/// Yield factor inside the photopeak window [mu + lo sigma, mu + hi sigma].
fn windowed_yield(rng: &mut Rng, sigma: f64, window: [f64; 2]) -> f64 {
    loop {
        let g = rng.next_normal(0.0, 1.0);
        if g >= window[0] && g <= window[1] {
            return (1.0 + sigma * g).max(0.0);
        }
    }
}

struct Stamps {
    /// `[threshold][event]` [ns]
    t: Vec<Vec<f64>>,
    mean_pe: f64,
    /// `(share of the events, mean photoelectrons)` of every depth slice
    slices: Vec<(f64, f64)>,
}

fn stamps(c: &Cfg, st: &State, seed: u64, cx: &Ctx) -> Stamps {
    let noise = noise_mv(c, cx);
    let nslice = st.slices.len();
    let mut rng = Rng::new(mix64(seed, 0));
    let mut yield_rng = Rng::new(mix64(seed, 0xD1E1D)); // own stream: the base case is TM.12
    let mut by_slice: Vec<Vec<(u64, f64)>> = vec![Vec::new(); nslice];
    for _ in 0..c.events {
        let d = sample_depth_mm(rng.next_f64(), c.mu_mm, st.length_mm);
        let k = depth_slice(d, st.length_mm, nslice);
        let y = if c.yield_sigma > 0.0 {
            windowed_yield(&mut yield_rng, c.yield_sigma, cx.window)
        } else {
            1.0
        };
        let mean = f(&cx.fixed, "energy_mev") * c.ly * (st.slices[k].0 * c.light) * c.pde * y;
        by_slice[k].push((rng.next_poisson(mean), flight_ns(d)));
    }
    let mut out = vec![Vec::new(); cx.thr.len()];
    let (mut slices, mut pe) = (Vec::new(), 0.0);
    for (k, evs) in by_slice.iter().enumerate().filter(|(_, e)| !e.is_empty()) {
        let n: Vec<u64> = evs.iter().map(|e| e.0).collect();
        let sum = n.iter().sum::<u64>() as f64;
        pe += sum;
        slices.push((n.len() as f64 / c.events as f64, sum / n.len() as f64));
        let (r, _) = scan(c, cx, &n, &st.slices[k].1, noise, mix64(seed, k as u64 + 1));
        for (&(_, off), ts) in evs.iter().zip(&r) {
            for (o, t) in out.iter_mut().zip(ts) {
                if let Some(t) = t {
                    o.push(t + off);
                }
            }
        }
    }
    Stamps {
        t: out,
        mean_pe: pe / c.events as f64,
        slices,
    }
}

/// Index of the smallest selectable value.
fn best(v: &[Option<f64>], ok: impl Fn(usize) -> bool) -> usize {
    v.iter()
        .enumerate()
        .filter_map(|(i, x)| x.filter(|_| ok(i)).map(|x| (i, x)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .expect("no selectable threshold")
        .0
}

/// Threshold from an independent selection set, CTR from the evaluation set (TM.12).
/// `false_frac` = [`false_triggers`] at the noise of `c`.
fn evaluate(c: &Cfg, st: &State, seed: u64, cx: &Ctx, false_frac: &[f64]) -> (Value, Stamps) {
    let ctr = |s: &Stamps| -> Vec<Option<f64>> {
        s.t.iter()
            .map(|t| {
                spread(t)
                    .filter(|_| 2 * t.len() > c.events) // most events must cross
                    .map(|v| v.ctr_fwhm_ps)
            })
            .collect()
    };
    let sel = ctr(&stamps(c, st, mix64(seed, 0x5E1E_C7ED), cx));
    let ev = stamps(c, st, seed, cx);
    let e = ctr(&ev);
    let limit = f(&cx.false_trigger, "max_fraction");
    let k = best(&sel, |i| false_frac[i] <= limit);
    let k12 = best(&sel, |i| cx.thr[i] >= TM12_MIN_THR);
    let kept = spread(&ev.t[k]).expect("spread").n as f64;
    let v = json!({"ctr_ps": e[k], "thr_spe": cx.thr[k], "mean_pe": ev.mean_pe,
        "clipped_fraction": 1.0 - kept / c.events as f64,
        "tm12_scan_ctr_ps": e[k12], "tm12_scan_thr_spe": cx.thr[k12], "ctr_by_threshold_ps": e});
    (v, ev)
}

/// Cramer-Rao bound of the CTR [ps] with known depth and light yield, decay replaced by the
/// single constant with the same initial rate.
fn bound_ps(c: &Cfg, st: &State, slices: &[(f64, f64)], cx: &Ctx) -> f64 {
    let mut p = params(c, cx, 0.0);
    p.scint_decay_ns = 1.0 / c.decay.iter().map(|d| d.1 / d.0).sum::<f64>();
    assert_eq!(slices.len(), st.slices.len(), "empty depth slice");
    let var: f64 = slices
        .iter()
        .zip(&st.slices)
        .map(|(&(w, n), s)| {
            let i = fisher_per_pe(&p, &s.1).expect("inputs").expect("smooth");
            w / (n * i)
        })
        .sum();
    std::f64::consts::SQRT_2 * FWHM_PER_SIGMA * var.sqrt() * 1e3
}

fn decay_of(cr: &Value) -> Vec<(f64, f64)> {
    list(&cr["tau_d_ns"])
        .into_iter()
        .zip(list(&cr["frac"]))
        .collect()
}

struct Point {
    id: String,
    /// optics name of the criteria -> table
    tables: Vec<(String, String)>,
    length_mm: f64,
    cfg: Cfg,
    seed: u64,
}

fn points() -> Vec<Point> {
    let k1 = read("validation/ks1/criteria_ks1.json");
    let k4 = read("validation/ks4/criteria_ks4.json");
    let xc = read("validation/tm8/xcom_lyso.json");
    let mu1 = f(&xc["mu_per_cm"], "total_with_coherent") / 10.0;
    let base = |cr: &Value, pde: f64, fwhm_ps: f64, k: &Value, mu_mm: f64, events: usize| Cfg {
        ly: f(cr, "ly_ph_per_mev"),
        pde,
        sptr_ns: fwhm_ps / FWHM_PER_SIGMA * 1e-3,
        decay: decay_of(cr),
        rise_ns: f(cr, "tau_r_ps") * 1e-3,
        sensor_rise_ns: f(&k["nominal"], "sensor_rise_ns"),
        mu_mm,
        events,
        light: 1.0,
        noise: NOISE_OVER_SPE,
        crosstalk: 0.0,
        yield_sigma: 0.0,
    };
    let mut out = Vec::new();
    for (i, p) in k1["points"].as_array().expect("points").iter().enumerate() {
        let geom = p["geom"].as_str().expect("geom");
        let cr = &k1["crystals"][p["crystal"].as_str().expect("crystal")];
        out.push(Point {
            id: p["id"].as_str().expect("id").into(),
            tables: ["published", "old", "gap0.00"]
                .map(|o| (o.into(), format!("target/tm12/KS1{geom}_{o}_full.json")))
                .into(),
            length_mm: 2.0 * list(&k1["geometry"][geom]["half_sizes_mm"])[2],
            cfg: base(cr, f(p, "pde"), f(p, "sptr_fwhm_ps"), &k1, mu1, EVENTS_KS1),
            seed: mix64(k1["seed"].as_u64().expect("seed"), i as u64 + 1),
        });
    }
    let cr = &k4["crystal_lgso"];
    for p in k4["points"].as_array().expect("points") {
        let device = p["device"].as_str().expect("device");
        let geom = p["geom"].as_str().expect("geom");
        let job = if geom == "G2x2x3" { "KS4G3" } else { "KS4G20" };
        let pde = f(&k4["setup"], "pde_420nm_at_12V_overvoltage");
        let sptr = f(&k4["setup"]["devices"][device], "sptr_fwhm_ps");
        out.push(Point {
            id: p["id"].as_str().expect("id").into(),
            tables: ["published", "old"]
                .map(|o| (o.into(), format!("target/tm12/{job}_{o}_{device}.json")))
                .into(),
            length_mm: 2.0 * list(&k4["geometry"][geom]["half_sizes_mm"])[2],
            cfg: base(cr, pde, sptr, &k4, f(cr, "mu_per_cm") / 10.0, EVENTS_KS4),
            seed: k4["seed"].as_u64().expect("seed"),
        });
    }
    out
}

/// Copies the finished runs of an interrupted `predict` with the same settings into `out`.
fn resume(out: &mut Value, old: &Value) {
    for k in [
        "thresholds_spe",
        "noise_over_spe",
        "events_ks1",
        "events_ks4",
    ] {
        assert_eq!(
            out[k], old[k],
            "{PREDICTIONS} has other settings ({k}): delete it"
        );
    }
    for k in [
        "runs",
        "far_face",
        "sptr_P7",
        "attenuated_P7",
        "crlb_published_ps",
    ] {
        out[k] = old[k].clone();
    }
}

/// `a` and `b` are the same result up to the decimal round trip of the file.
fn same_ctr(a: &Value, b: &Value) -> bool {
    (f(a, "ctr_ps") - f(b, "ctr_ps")).abs() < 1e-6 && a["thr_spe"] == b["thr_spe"]
}

/// Parameter grids of the simulated candidates: (name in the criteria, setter).
type Setter = fn(&mut Cfg, f64);
const GRIDS: [(&str, Setter); 4] = [
    ("light_factor", |c, v| c.light = v),
    ("noise_over_spe", |c, v| c.noise = v),
    ("crosstalk_lambda", |c, v| c.crosstalk = v),
    ("yield_sigma", |c, v| c.yield_sigma = v),
];

/// Attenuated-light runs of P7: grid value of each simulated candidate near its P1-P8 calibration.
/// Added after the first comparison; not part of the criteria and of no verdict.
const ATTENUATED: [(&str, &str, f64); 3] = [
    ("c_noise", "noise_over_spe", 0.8),
    ("c_crosstalk", "crosstalk_lambda", 0.3),
    ("d", "yield_sigma", 0.3),
];
const ATTENUATION: [f64; 3] = [0.7, 0.5, 0.3];

fn predict() {
    let cr = read(CRITERIA);
    let c8 = read("validation/tm8/criteria_tm8.json");
    let r12 = read("validation/tm12/runs_tm12.json");
    let mut thr = list(&cr["threshold_scan_extra_spe"]);
    thr.extend(list(&c8["estimator"]["threshold_scan_spe"]));
    let w = list(&cr["photopeak_window_sigma"]);
    let cx = Ctx {
        thr,
        fixed: read("validation/tm4/criteria_tm4.json")["fixed"].clone(),
        window: [w[0], w[1]],
        false_trigger: cr["false_trigger"].clone(),
    };
    let pts = points();
    let mut out = json!({"task": "TM.13", "post_hoc": true, "measured_ctr_read": false,
        "events_ks1": EVENTS_KS1, "events_ks4": EVENTS_KS4, "noise_over_spe": NOISE_OVER_SPE,
        "thresholds_spe": cx.thr, "false_trigger_fraction": {}, "runs": {}, "far_face": {},
        "sptr_P7": {}, "attenuated_P7": {}, "crlb_published_ps": {}});
    let mut levels = vec![NOISE_OVER_SPE];
    levels.extend(list(&cr["grids"]["noise_over_spe"]));
    let falses: Vec<(f64, Vec<f64>)> = levels
        .into_iter()
        .map(|noise| {
            let c = Cfg {
                noise,
                ..pts[0].cfg.clone()
            };
            (noise, false_triggers(&c, &cx))
        })
        .collect();
    for (noise, v) in &falses {
        println!("false triggers, noise {noise:.4}: {v:.4?}");
        out["false_trigger_fraction"][format!("{noise:.4}")] = json!(v);
    }
    let eval = |c: &Cfg, st: &State, seed: u64| {
        let fr = falses.iter().find(|x| x.0 == c.noise).expect("noise level");
        evaluate(c, st, seed, &cx, &fr.1)
    };
    if std::path::Path::new(PREDICTIONS).exists() {
        resume(&mut out, &read(PREDICTIONS));
    }
    let show = |id: &str, what: &str, r: &Value| {
        println!("{id} {what}: {:.2} @ {}", f(r, "ctr_ps"), r["thr_spe"]);
    };
    for p in &pts {
        for (o, table) in &p.tables {
            let st = state(table, p.length_mm);
            let (b, ev) = eval(&p.cfg, &st, p.seed);
            show(&p.id, o, &b);
            // the old scan range must give the recorded TM.12 result
            let (group, cond) = match (p.id.starts_with('S'), o.as_str()) {
                (true, o) => ("ks4", format!("{o}_window")),
                (false, o) => ("ks1", o.to_string()),
            };
            let want = f(&r12[group][&p.id][&cond], "ctr_ps");
            let d = (f(&b, "tm12_scan_ctr_ps") - want).abs();
            assert!(d < 1e-6, "{} {o}: TM.12 is not reproduced, {d}", p.id);
            if o == "published" {
                let lb = bound_ps(&p.cfg, &st, &ev.slices, &cx);
                println!("{} Cramer-Rao bound {lb:.2}", p.id);
                out["crlb_published_ps"][&p.id] = json!(lb);
            }
            let old = &out["runs"][o][&p.id]["base"];
            assert!(
                old.is_null() || same_ctr(old, &b),
                "{} {o}: stale file",
                p.id
            );
            out["runs"][o][&p.id]["base"] = b;
            for (name, set) in GRIDS {
                let todo: Vec<f64> = list(&cr["grids"][name])
                    .into_iter()
                    .filter(|v| out["runs"][o][&p.id][name][format!("{v}")].is_null())
                    .collect();
                // every run has its own seed: the order of the threads does not matter
                let done: Vec<Value> = std::thread::scope(|s| {
                    let run = |v: f64| {
                        let mut c = p.cfg.clone();
                        set(&mut c, v);
                        let (eval, st) = (&eval, &st);
                        s.spawn(move || eval(&c, st, p.seed).0)
                    };
                    let jobs: Vec<_> = todo.iter().map(|&v| run(v)).collect();
                    jobs.into_iter().map(|j| j.join().expect("run")).collect()
                });
                for (v, r) in todo.iter().zip(done) {
                    show(&p.id, &format!("{o} {name} {v}"), &r);
                    out["runs"][o][&p.id][name][format!("{v}")] = r;
                }
                write(PREDICTIONS, &out);
            }
        }
        if p.id == "P7" {
            let st = state(&p.tables[0].1, p.length_mm);
            // 0 and 39 ps sigma: the authors' single-photon jitter settings (second-hand)
            for ps in [0.0, 39.0] {
                if !out["sptr_P7"][format!("sigma_{ps}ps")].is_null() {
                    continue;
                }
                let mut c = p.cfg.clone();
                c.sptr_ns = ps * 1e-3;
                let r = eval(&c, &st, p.seed).0;
                show(&p.id, &format!("SPTR sigma {ps} ps"), &r);
                out["sptr_P7"][format!("sigma_{ps}ps")] = r;
            }
            for (cand, name, v) in ATTENUATED {
                let set = GRIDS.iter().find(|g| g.0 == name).expect("grid").1;
                for k in ATTENUATION {
                    if !out["attenuated_P7"][cand][format!("{k}")].is_null() {
                        continue;
                    }
                    let mut c = p.cfg.clone();
                    set(&mut c, v);
                    c.light = k;
                    let r = eval(&c, &st, p.seed).0;
                    show(&p.id, &format!("{name} {v} light {k}"), &r);
                    out["attenuated_P7"][cand][format!("{k}")] = r;
                }
            }
        }
        if p.id.starts_with('P') {
            let g = if p.length_mm > 5.0 { "G20" } else { "G3" };
            for s in cr["far_face_states"].as_object().expect("states").keys() {
                if !out["far_face"][s][&p.id].is_null() {
                    continue;
                }
                let st = state(&format!("target/tm13/{g}_{s}.json"), p.length_mm);
                let r = eval(&p.cfg, &st, p.seed).0;
                show(&p.id, s, &r);
                out["far_face"][s][&p.id] = r;
            }
        }
    }
    write(PREDICTIONS, &out);
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    0.5 * (v[(n - 1) / 2] + v[n / 2])
}

/// Largest absolute value; a non-finite entry is refused (TM.12).
fn max_abs(v: &[f64]) -> f64 {
    v.iter().fold(0.0, |a: f64, x| {
        assert!(x.is_finite(), "non-finite value {x} in a comparison");
        a.max(x.abs())
    })
}

/// ln(CTR) interpolated linearly in the abscissa; `None` outside the grid.
///
/// Bad data is refused, not returned as `None`: `calibrate` would read that as "not reached".
/// A repeated abscissa is accepted only with the same CTR.
fn interp(curve: &[(f64, f64)], x: f64) -> Option<f64> {
    assert!(x.is_finite(), "non-finite abscissa {x}");
    for &(a, y) in curve {
        assert!(
            a.is_finite() && y.is_finite() && y > 0.0,
            "invalid curve point ({a}, {y})"
        );
    }
    for w in curve.windows(2) {
        assert!(
            w[0].0 != w[1].0 || w[0].1 == w[1].1,
            "conflicting values at one abscissa: {w:?}"
        );
    }
    let w = curve
        .windows(2)
        .find(|w| (w[0].0..=w[1].0).contains(&x) || (w[1].0..=w[0].0).contains(&x))?;
    if w[0].0 == w[1].0 {
        return Some(w[0].1);
    }
    let u = (x - w[0].0) / (w[1].0 - w[0].0);
    Some((w[0].1.ln() * (1.0 - u) + w[1].1.ln() * u).exp())
}

/// CTR of (point, parameter); `None` outside the grid or without data.
type Curve = Box<dyn Fn(&str, f64) -> Option<f64>>;

/// One candidate: CTR of a point as a function of its single parameter.
struct Candidate {
    name: &'static str,
    /// Parameter values tried, starting at the model.
    grid: Vec<f64>,
    ctr: Curve,
}

const SMALL: [&str; 8] = ["P1", "P2", "P3", "P4", "P5", "P6", "P7", "P8"];

fn is_long(id: &str) -> bool {
    id == "P11" || id == "S3"
}

/// `runs` = `predictions["runs"][optics]`.
fn candidates(runs: &Value, thr: &[f64]) -> Vec<Candidate> {
    let steps = |a: f64, b: f64| -> Vec<f64> {
        (0..=1000)
            .map(|i| a + (b - a) * i as f64 / 1000.0)
            .collect()
    };
    let base = |runs: &Value, id: &str| runs[id]["base"]["ctr_ps"].as_f64();
    // (abscissa, CTR) of a simulated grid, the model first
    let curve = |name: &'static str, x0: f64, log: bool| {
        let runs = runs.clone();
        move |id: &str, x: f64| {
            let tr = |v: f64| if log { v.ln() } else { v };
            let mut c = vec![(tr(x0), base(&runs, id)?)];
            for (k, r) in runs[id][name].as_object()? {
                c.push((tr(k.parse().expect("grid value")), f(r, "ctr_ps")));
            }
            c.sort_by(|a, b| a.0.total_cmp(&b.0));
            interp(&c, tr(x))
        }
    };
    let end = |name: &str| -> f64 {
        let o = runs["P1"][name].as_object().expect("grid");
        let v: Vec<f64> = o.keys().map(|k| k.parse().expect("number")).collect();
        if name == "light_factor" {
            v.into_iter().fold(f64::INFINITY, f64::min)
        } else {
            v.into_iter().fold(0.0, f64::max)
        }
    };
    let light_grid: Vec<f64> = steps(0.0, end("light_factor").ln())
        .into_iter()
        .map(f64::exp)
        .collect();
    let light = |applies: fn(&str) -> bool| {
        let (c, runs) = (curve("light_factor", 1.0, true), runs.clone());
        Box::new(move |id: &str, k: f64| {
            if applies(id) {
                c(id, k)
            } else {
                base(&runs, id)
            }
        })
    };
    let quad = runs.clone();
    let (scan, thr) = (runs.clone(), thr.to_vec());
    let top = thr.iter().copied().fold(0.0, f64::max);
    vec![
        Candidate {
            name: "a_all",
            grid: light_grid.clone(),
            ctr: light(|_| true),
        },
        Candidate {
            name: "a_short",
            grid: light_grid.clone(),
            ctr: light(|id| !is_long(id)),
        },
        Candidate {
            name: "a_lso04",
            grid: light_grid,
            ctr: light(|id| SMALL.contains(&id)),
        },
        Candidate {
            name: "b",
            grid: steps(0.0, 100.0),
            ctr: Box::new(move |id, x| Some(base(&quad, id)?.hypot(x))),
        },
        Candidate {
            name: "c_threshold",
            grid: steps(TM12_MIN_THR, top),
            ctr: Box::new(move |id, t| {
                let v = scan[id]["base"]["ctr_by_threshold_ps"].as_array()?;
                let c: Vec<(f64, f64)> = thr
                    .iter()
                    .zip(v)
                    .filter_map(|(&t, v)| Some((t, v.as_f64()?)))
                    .collect();
                interp(&c, t)
            }),
        },
        Candidate {
            name: "c_noise",
            grid: steps(NOISE_OVER_SPE, end("noise_over_spe")),
            ctr: Box::new(curve("noise_over_spe", NOISE_OVER_SPE, false)),
        },
        Candidate {
            name: "c_crosstalk",
            grid: steps(0.0, end("crosstalk_lambda")),
            ctr: Box::new(curve("crosstalk_lambda", 0.0, false)),
        },
        Candidate {
            name: "d",
            grid: steps(0.0, end("yield_sigma")),
            ctr: Box::new(curve("yield_sigma", 0.0, false)),
        },
    ]
}

/// First grid value at which the median model / measured of P1-P8 reaches 1.
fn calibrate(c: &Candidate, measured: &Map<String, Value>) -> Option<f64> {
    c.grid.iter().copied().find(|&x| {
        let r: Option<Vec<f64>> = SMALL
            .iter()
            .map(|id| Some((c.ctr)(id, x)? / f(&json!(measured), id)))
            .collect();
        r.is_some_and(|r| median(r) >= 1.0)
    })
}

/// T4 of the criteria: `None` when there is no independent limit.
fn size_ok(name: &str, x: f64, limits: &Value) -> Option<bool> {
    let l = &limits[if name.starts_with("a_") { "a" } else { name }];
    let (lo, hi) = (l["min"].as_f64(), l["max"].as_f64());
    (lo.is_some() || hi.is_some()).then(|| lo.is_none_or(|v| x >= v) && hi.is_none_or(|v| x <= v))
}

fn compare() {
    let cr = read(CRITERIA);
    let pred = read(PREDICTIONS);
    let limit = f(&cr["tests"], "limit");
    let thr = list(&pred["thresholds_spe"]);
    let mut measured = Map::new();
    for file in [
        "validation/ks1/comparison_ks1.json",
        "validation/ks4/comparison_ks4.json",
    ] {
        for p in read(file)["points"].as_array().expect("points") {
            let id = p["id"].as_str().expect("id").to_string();
            measured.insert(id, p["measured_ps"].clone());
        }
    }
    let meas = |id: &str| measured[id].as_f64().expect("measured");
    let mut out = json!({"task": "TM.13", "measured_ps": measured,
        "status": "POST-HOC TANI: parametreler olcume ayarlandi, modele girmez; KS.1 ve KS.4 FAIL kalir",
        "base": {}, "candidates": {}, "far_face_rel_dev": {}, "attenuation_P7": {}});

    for (o, runs) in pred["runs"].as_object().expect("runs") {
        for (id, r) in runs.as_object().expect("points") {
            let c = f(&r["base"], "ctr_ps");
            out["base"][o][id] = json!({"ctr_ps": c, "rel_dev": c / meas(id) - 1.0,
                "thr_spe": r["base"]["thr_spe"], "tm12_ctr_ps": r["base"]["tm12_scan_ctr_ps"],
                "clipped_fraction": r["base"]["clipped_fraction"]});
        }
        for c in candidates(runs, &thr) {
            let Some(x) = calibrate(&c, &measured) else {
                let e = *c.grid.last().expect("grid");
                let devs: Vec<f64> = SMALL
                    .iter()
                    .filter_map(|id| Some((c.ctr)(id, e)? / meas(id) - 1.0))
                    .collect();
                let m = (!devs.is_empty()).then(|| median(devs));
                println!("{o} {}: not reached, median {m:?} at {e}", c.name);
                out["candidates"][c.name][o] = json!({"reached": false, "grid_end": e,
                    "median_rel_dev_at_grid_end": m, "T1_T2_T3": false});
                continue;
            };
            let dev: Map<String, Value> = runs
                .as_object()
                .expect("points")
                .keys()
                .map(|id| {
                    let v = (c.ctr)(id, x).map(|v| v / meas(id) - 1.0);
                    (id.clone(), json!(v))
                })
                .collect();
            let d = |id: &str| f(&json!(dev), id);
            let t1 = max_abs(&SMALL.map(d));
            let t2 = max_abs(&["P9", "P10"].map(d));
            let t3 = (1.0 + d("P11")) / (1.0 + d("P10")) - 1.0;
            let t4 = size_ok(c.name, x, &cr["size_limits"]);
            let pass = t1 <= limit && t2 <= limit && t3.abs() <= limit;
            println!(
                "{o} {}: {x:.3} T1 {t1:.3} T2 {t2:.3} T3 {t3:+.3} T4 {t4:?} P9 {:+.3} P10 {:+.3} P11 {:+.3}",
                c.name, d("P9"), d("P10"), d("P11")
            );
            out["candidates"][c.name][o] = json!({"reached": true, "parameter_TANI": x,
                "rel_dev": dev, "T1_max_abs": t1, "T2_max_abs": t2, "T3_length_ratio": t3,
                "T4_size_ok": t4, "T1_T2_T3": pass});
        }
    }
    let mut survivors = Vec::new();
    for (name, v) in out["candidates"].as_object_mut().expect("candidates") {
        let verdict = verdict(v);
        println!("{name}: {verdict}");
        if verdict == "AYIRT_EDILEMEDI" {
            survivors.push(name.clone());
        }
        v["verdict"] = json!(verdict);
    }
    let root = match survivors.as_slice() {
        [one] => one.as_str(),
        _ => "BULUNAMADI",
    };
    println!("root cause: {root} (not refuted with the published optics: {survivors:?})");
    out["root_cause"] = json!(root);

    for (s, v) in pred["far_face"].as_object().expect("states") {
        for (id, r) in v.as_object().expect("points") {
            out["far_face_rel_dev"][s][id] = json!(f(r, "ctr_ps") / meas(id) - 1.0);
        }
    }
    // the separating measurement: CTR of P7 with attenuated light over the CTR at full light
    let runs = &pred["runs"]["published"];
    let all = candidates(runs, &thr);
    let light = |k: f64| (all[0].ctr)("P7", k).expect("light grid");
    let at = |name: &str| {
        let c = all.iter().find(|c| c.name == name).expect("candidate");
        calibrate(c, &measured).expect("reached")
    };
    let (a, b) = (at("a_all"), at("b"));
    for k in ATTENUATION {
        let key = format!("{k}");
        let att = &mut out["attenuation_P7"];
        att["model"][&key] = json!(light(k) / light(1.0));
        att["a_all"][&key] = json!(light(k * a) / light(a));
        att["b"][&key] = json!(light(k).hypot(b) / light(1.0).hypot(b));
        for (cand, name, v) in ATTENUATED {
            let full = f(&runs["P7"][name][format!("{v}")], "ctr_ps");
            att[cand][&key] = json!(f(&pred["attenuated_P7"][cand][&key], "ctr_ps") / full);
        }
    }
    println!("P7 attenuated: {}", out["attenuation_P7"]);
    write("validation/tm13/comparison_tm13.json", &out);
}

/// Rules of `criteria_tm13.json` for one candidate over the optics.
fn verdict(v: &Value) -> &'static str {
    let ok = |o: &str| v[o]["T1_T2_T3"] == json!(true);
    if v["published"]["T4_size_ok"] == json!(false) {
        "CURUDU"
    } else if ok("published") {
        "AYIRT_EDILEMEDI"
    } else if ok("old") || ok("gap0.00") {
        "OPTIGE_BAGLI"
    } else {
        "CURUDU"
    }
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("predict") => predict(),
        Some("compare") => compare(),
        _ => {
            eprintln!("usage: tm13_ctr predict|compare");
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
    fn interpolation_is_exact_on_the_grid_and_none_outside() {
        let c = [(0.0, 50.0), (1.0, 100.0), (3.0, 80.0)];
        assert!((interp(&c, 1.0).unwrap() - 100.0).abs() < 1e-9);
        assert!((interp(&c, 0.5).unwrap() - (50.0_f64 * 100.0).sqrt()).abs() < 1e-9);
        assert!(interp(&c, 3.1).is_none());
    }

    #[test]
    fn repeated_abscissa_gives_the_value_not_nan() {
        // at the start, in the middle and at the end of the curve
        for c in [
            [(0.0, 50.0), (0.0, 50.0), (1.0, 100.0)],
            [(-1.0, 70.0), (0.0, 50.0), (0.0, 50.0)],
            [(0.0, 50.0), (0.0, 50.0), (0.0, 50.0)],
        ] {
            assert!((interp(&c, 0.0).unwrap() - 50.0).abs() < 1e-9, "{c:?}");
        }
        let c = [(0.0, 50.0), (0.0, 50.0), (1.0, 100.0)];
        assert!((interp(&c, 0.5).unwrap() - (50.0_f64 * 100.0).sqrt()).abs() < 1e-9);
        assert!(interp(&c, -0.1).is_none());
    }

    /// The two ways named in the review: a grid holding the model value, a repeated threshold.
    #[test]
    fn candidates_accept_the_model_value_in_the_grid_and_a_repeated_threshold() {
        let mut p = json!({"base": {"ctr_ps": 60.0, "ctr_by_threshold_ps": [60.0, 60.0, 90.0]}});
        for (name, _) in GRIDS {
            p[name] = json!({"0.5": {"ctr_ps": 90.0}});
        }
        p["crosstalk_lambda"]["0"] = json!({"ctr_ps": 60.0});
        let all = candidates(&json!({ "P1": p }), &[0.5, 0.5, 1.0]);
        for (name, x) in [("c_crosstalk", 0.0), ("c_threshold", 0.5)] {
            let c = all.iter().find(|c| c.name == name).unwrap();
            assert!(((c.ctr)("P1", x).unwrap() - 60.0).abs() < 1e-9, "{name}");
        }
    }

    #[test]
    fn interpolation_refuses_bad_data() {
        let ok = (1.0, 100.0);
        for bad in [
            (0.0, 0.0),
            (0.0, -5.0),
            (0.0, f64::NAN),
            (0.0, f64::INFINITY),
            (f64::NEG_INFINITY, 50.0),
            (1.0, 90.0), // another CTR at the same abscissa
        ] {
            let r = std::panic::catch_unwind(|| interp(&[bad, ok], 1.0));
            assert!(r.is_err(), "{bad:?} gave {r:?}");
        }
        assert!(std::panic::catch_unwind(|| interp(&[(0.0, 50.0), ok], f64::NAN)).is_err());
    }

    #[test]
    fn resume_keeps_finished_runs_and_refuses_other_settings() {
        let old = json!({"thresholds_spe": [0.5], "noise_over_spe": 0.1, "events_ks1": 1,
            "events_ks4": 2, "runs": {"published": {"P1": 3}}, "far_face": {}, "sptr_P7": {},
            "attenuated_P7": {}, "crlb_published_ps": {}});
        let mut new = old.clone();
        new["runs"] = json!({});
        resume(&mut new, &old);
        assert_eq!(new, old);
        new["events_ks1"] = json!(7);
        assert!(std::panic::catch_unwind(move || resume(&mut new, &old)).is_err());
    }

    #[test]
    fn yield_window_truncates_at_the_given_sigmas() {
        let mut rng = Rng::new(3);
        let v: Vec<f64> = (0..20_000)
            .map(|_| windowed_yield(&mut rng, 0.1, [-1.5, 2.0]))
            .collect();
        assert!(v.iter().all(|y| (0.85..=1.2).contains(y)));
        // mean of a standard normal truncated to [a, b]: (phi(a) - phi(b)) / (Phi(b) - Phi(a))
        let phi = |x: f64| (-0.5 * x * x).exp() / (2.0 * std::f64::consts::PI).sqrt();
        let want = 1.0 + 0.1 * (phi(-1.5) - phi(2.0)) / (0.977_249_9 - 0.066_807_2);
        let mean = v.iter().sum::<f64>() / v.len() as f64;
        assert!((mean - want).abs() < 4.0 * 0.1 / (v.len() as f64).sqrt());
    }

    /// Synthetic data with a constant 40 ps term: the calibration returns 40 ps and no deviation.
    #[test]
    fn calibration_recovers_a_synthetic_quadratic_term() {
        let mut runs = json!({});
        let mut measured = Map::new();
        for (i, id) in SMALL.iter().chain(&["P9", "P10", "P11"]).enumerate() {
            let c = 50.0 + 4.0 * i as f64;
            runs[id] = json!({"base": {"ctr_ps": c, "ctr_by_threshold_ps": [c]}});
            for (name, _) in GRIDS {
                runs[id][name]["0.5"] = json!({"ctr_ps": 1.5 * c});
            }
            measured.insert(id.to_string(), json!(c.hypot(40.0)));
        }
        let all = candidates(&runs, &[0.5]);
        let b = all.iter().find(|c| c.name == "b").unwrap();
        let x = calibrate(b, &measured).unwrap();
        assert!((x - 40.0).abs() < 0.11, "{x}");
        let d = (b.ctr)("P11", x).unwrap() / measured["P11"].as_f64().unwrap() - 1.0;
        assert!(d.abs() < 2e-3);
    }

    #[test]
    fn verdict_follows_the_criteria() {
        let v = |p: bool, o: bool, t4: Option<bool>| {
            verdict(&json!({"published": {"T1_T2_T3": p, "T4_size_ok": t4},
                "old": {"T1_T2_T3": o}, "gap0.00": {"T1_T2_T3": false}}))
        };
        assert_eq!(v(true, false, None), "AYIRT_EDILEMEDI");
        assert_eq!(v(true, true, Some(false)), "CURUDU");
        assert_eq!(v(false, true, None), "OPTIGE_BAGLI");
        assert_eq!(v(false, false, Some(true)), "CURUDU");
    }

    /// The recorded comparison follows from the recorded predictions.
    #[test]
    fn recorded_comparison_is_consistent() {
        let p = read(&root(PREDICTIONS));
        let c = read(&root("validation/tm13/comparison_tm13.json"));
        assert_eq!(p["measured_ctr_read"], json!(false));
        assert!(c["status"].as_str().unwrap().contains("POST-HOC"));
        for (o, pts) in c["base"].as_object().unwrap() {
            for (id, r) in pts.as_object().unwrap() {
                let v = f(&p["runs"][o][id]["base"], "ctr_ps");
                assert_eq!(v, f(r, "ctr_ps"));
                assert!((v / f(&c["measured_ps"], id) - 1.0 - f(r, "rel_dev")).abs() < 1e-12);
            }
        }
        for v in c["candidates"].as_object().unwrap().values() {
            assert_eq!(v["verdict"], json!(verdict(v)));
        }
    }
}
