//! KS.4 step 1 (blind forecast lock): CTR of three LGSO:Ce / Broadcom NUV-MT set-ups with the
//! `new` model of TM.11, unchanged (two-component decay, electronic noise, transverse emission,
//! leading edge at the best scanned threshold). The set-ups, ranges and criteria are read from
//! `validation/ks4/criteria_ks4.json`, written before the first run. The constants TM.11 inherited
//! from the TM.4 and TM.8 locks (electronics, time step, gamma energy, threshold scan, crystal
//! optics) are NOT in that file: they are read from those locks and must equal `pinned()`, the
//! values of the locked run. The measured values are not known and not read; nothing is compared.
//!
//!   cargo run --release -p df-optics --example ks4_lce
//!   cargo run --release -p df-engine-lod0 --example ks4_ctr -- point S1   (then S2, S3)
//!   cargo run --release -p df-engine-lod0 --example ks4_ctr -- merge
//!
//! `point` keeps its centre and every finished block of draws in `target/ks4/`, starts no new
//! block after `BUDGET_S` seconds and continues where it stopped when called again (a draw is
//! seeded by its index only, so splitting does not change a number). A kept file computed from
//! other criteria or inherited constants, or without a record of them, is refused, not overwritten;
//! `merge` refuses such points too and never overwrites an existing forecast.
use df_core::Rng;
use df_engine_lod0::doi::{depth_slice, flight_ns, sample_depth_mm};
use df_engine_lod0::timing::{
    run_timing_sensor_scan, spread, ArrivalMix, AvalancheNoise, OpticalTransit, TimingParams,
};
use df_engine_lod0::{SensorArtifact, SensorPulseEvent};
use rayon::prelude::*;
use serde_json::{json, Value};

const CRITERIA: &str = "validation/ks4/criteria_ks4.json";
const FORECAST: &str = "validation/ks4/predictions_ks4.json";
const FWHM_PER_SIGMA: f64 = 2.354_820_045;
/// Charge of one avalanche [pC] at gain 1e6; cancels, thresholds and noise are relative to it.
const Q_PC: f64 = 1e6 * 1.602e-19 * 1e12;
/// No new block of draws is started after this wall time [s].
const BUDGET_S: u64 = 300;
const BLOCK: usize = 32;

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

struct State {
    slices: Vec<(f64, OpticalTransit)>,
    length_mm: f64,
}

/// The constants used here that come from the TM.4 and TM.8 locks, as numbers.
fn inherited(c4: &Value, c8: &Value) -> Value {
    let (x, o, sc) = (&c4["fixed"], &c8["optics"], &c8["scan"]);
    json!({
        "energy_mev": f(x, "energy_mev"),
        "sensor_fall_ns": f(x, "sensor_fall_ns"),
        "feedback_r_ohm": f(x, "feedback_r_ohm"),
        "bandwidth_mhz": f(x, "bandwidth_mhz"),
        "cfd_fraction": f(x, "cfd_fraction"),
        "dt_ns": f(x, "dt_ns"),
        "threshold_scan_spe": list(&c8["estimator"]["threshold_scan_spe"]),
        "n_crystal": f(&o["n_crystal"], "value"),
        "l_abs_mm": f(&o["l_abs_mm"], "value"),
        "time_bins": f(sc, "time_bins"),
        "max_steps": f(sc, "max_steps"),
    })
}

/// `inherited` of the locked run (0e7035d).
fn pinned() -> Value {
    json!({
        "energy_mev": 0.511,
        "sensor_fall_ns": 2.0,
        "feedback_r_ohm": 50.0,
        "bandwidth_mhz": 3000.0,
        "cfd_fraction": 0.02,
        "dt_ns": 0.01,
        "threshold_scan_spe":
            [0.5, 1.0, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0, 12.0, 16.0, 24.0, 32.0, 48.0, 64.0],
        "n_crystal": 1.82,
        "l_abs_mm": 400.0,
        "time_bins": 6000.0,
        "max_steps": 100000.0,
    })
}

/// Whether a kept result was computed from these criteria and inherited constants.
fn same_inputs(v: &Value, c: &Value, inh: &Value) -> bool {
    v["criteria"] == *c && v["inherited"] == *inh
}

/// The `inputs` record `ks4_lce` writes for one geometry and state.
fn optics_inputs(c: &Value, c8: &Value, geom: &str, st: &Value) -> Value {
    let o = &c["optics"];
    json!({"geometry": c["geometry"][geom], "state": st, "air_gap": o["air_gap"],
        "seed": c["seed"], "photons": o["photons_per_slice"], "n_coupling": o["n_coupling"],
        "scan": c8["scan"], "n_crystal": c8["optics"]["n_crystal"]["value"],
        "l_abs_mm": c8["optics"]["l_abs_mm"]["value"]})
}

fn load_state(c: &Value, c8: &Value, geom: &str, st: &Value, length_mm: f64) -> State {
    let name = st["name"].as_str().expect("name");
    let path = format!("target/ks4/optics_{geom}_{name}.json");
    let v = read(&path);
    assert!(
        v["inputs"] == optics_inputs(c, c8, geom, st),
        "{path}: computed from other inputs, run ks4_lce again"
    );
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

#[derive(Clone, Debug, PartialEq)]
struct Cfg {
    ly: f64,
    pde: f64,
    sptr_ns: f64,
    decay: Vec<(f64, f64)>,
    rise_ns: f64,
    sensor_rise_ns: f64,
    noise_over_spe: f64,
    crosstalk_lambda: f64,
    /// relative sigma of the light yield per event on top of Poisson
    yield_sigma: f64,
}

struct Ctx<'a> {
    thr: &'a [f64],
    mu_mm: f64,
    fixed: &'a Value,
}

/// `[threshold][event]` leading-edge stamps [ns] of one event set.
fn stamps(c: &Cfg, st: &State, events: usize, seed: u64, cx: &Ctx) -> Vec<Vec<f64>> {
    let mix = ArrivalMix::single(c.rise_ns)
        .and_then(|m| m.with_decay(c.decay.clone()))
        .expect("mixture");
    let av = AvalancheNoise {
        crosstalk_lambda: c.crosstalk_lambda,
        ..Default::default()
    };
    let fall = f(cx.fixed, "sensor_fall_ns");
    let scan = |n: &[u64], tr: &OpticalTransit, noise_rms_mv: f64, sd: u64| {
        let s = SensorArtifact {
            sensor_id: "ks4".into(),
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
            feedback_r_ohm: f(cx.fixed, "feedback_r_ohm"),
            bandwidth_mhz: f(cx.fixed, "bandwidth_mhz"),
            noise_rms_mv,
            le_threshold_mv: None,
            cfd_fraction: f(cx.fixed, "cfd_fraction"),
            dt_ns: f(cx.fixed, "dt_ns"),
        };
        let idx: Vec<usize> = (0..n.len()).collect();
        run_timing_sensor_scan(&s, &idx, "ks4", &p, tr, &mix, &av, cx.thr, sd).expect("scan")
    };
    let probe = scan(&[1], &OpticalTransit::instant(), 0.0, 1);
    let noise_mv = c.noise_over_spe * probe.artifact.summary.single_pe_amplitude_mv;
    let nslice = st.slices.len();
    let mut rng = Rng::new(mix64(seed, 0));
    let mut by_slice: Vec<Vec<(u64, f64)>> = vec![Vec::new(); nslice];
    for _ in 0..events {
        let d = sample_depth_mm(rng.next_f64(), cx.mu_mm, st.length_mm);
        let k = depth_slice(d, st.length_mm, nslice);
        let g = if c.yield_sigma > 0.0 {
            rng.next_normal(1.0, c.yield_sigma).max(0.0)
        } else {
            1.0
        };
        let n = rng.next_poisson(f(cx.fixed, "energy_mev") * c.ly * st.slices[k].0 * c.pde * g);
        by_slice[k].push((n, flight_ns(d)));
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
    out
}

/// (CTR FWHM [ps], threshold [spe]): threshold from an independent selection set.
fn led_best(c: &Cfg, st: &State, events: usize, seed: u64, cx: &Ctx) -> Option<(f64, f64)> {
    let ctr = |s: &[f64]| spread(s).map(|v| v.ctr_fwhm_ps);
    let kb = stamps(c, st, events, mix64(seed, 0x5E1E_C7ED), cx)
        .iter()
        .enumerate()
        .filter_map(|(i, s)| ctr(s).map(|v| (i, v)))
        .min_by(|a, b| a.1.total_cmp(&b.1))?
        .0;
    ctr(&stamps(c, st, events, seed, cx)[kb]).map(|v| (v, cx.thr[kb]))
}

/// Nominal inputs of a point.
fn nominal(c: &Value, device: &str) -> Cfg {
    let (cr, nm) = (&c["crystal_lgso"], &c["nominal"]);
    Cfg {
        ly: f(cr, "ly_ph_per_mev"),
        pde: f(&c["setup"], "pde_420nm_at_12V_overvoltage"),
        sptr_ns: f(&c["setup"]["devices"][device], "sptr_fwhm_ps") / FWHM_PER_SIGMA * 1e-3,
        decay: list(&cr["tau_d_ns"])
            .into_iter()
            .zip(list(&cr["frac"]))
            .collect(),
        rise_ns: f(cr, "tau_r_ps") * 1e-3,
        sensor_rise_ns: f(nm, "sensor_rise_ns"),
        noise_over_spe: f(nm, "noise_over_spe"),
        crosstalk_lambda: f(nm, "crosstalk_lambda"),
        yield_sigma: f(nm, "yield_sigma"),
    }
}

/// One draw: (inputs, optical state index in `0..n_states`, model-discrepancy factor).
fn draw(u: &Value, base: &Cfg, device: &str, n_states: usize, seed: u64) -> (Cfg, usize, f64) {
    let mut rng = Rng::new(seed);
    let mut nrm = |k: &str| (1.0 + f(u, k) * rng.next_normal(0.0, 1.0)).max(1e-3);
    let mut c = base.clone();
    c.ly *= nrm("ly_rel_sigma");
    c.pde *= nrm("pde_rel_sigma");
    c.sptr_ns *= nrm("sptr_rel_sigma");
    let td = nrm("decay_rel_sigma");
    c.decay.iter_mut().for_each(|d| d.0 *= td);
    c.rise_ns *= (f(u, "rise_ln_sigma") * rng.next_normal(0.0, 1.0)).exp();
    let mut uni = |k: &str| {
        let r = list(&u[k]);
        r[0] + (r[1] - r[0]) * rng.next_f64()
    };
    c.pde *= uni("pde_overvoltage_factor") * uni("pde_emission_factor");
    c.pde = c.pde.min(1.0);
    c.sensor_rise_ns = uni("sensor_rise_ns");
    c.crosstalk_lambda = uni("crosstalk_lambda");
    c.yield_sigma = uni("yield_sigma");
    // light lost at the sensor edge: drawn for every device, applied to the 2 mm one only
    let edge = uni("edge_light_factor_2mm");
    if device == "2mm" {
        c.ly *= edge;
    }
    let r = list(&u["noise_over_spe_loguniform"]);
    c.noise_over_spe = r[0] * (r[1] / r[0]).powf(rng.next_f64());
    let k = ((rng.next_f64() * n_states as f64) as usize).min(n_states - 1);
    let disc = (f(u, "model_discrepancy_ln_sigma") * rng.next_normal(0.0, 1.0)).exp();
    (c, k, disc)
}

/// Linear-interpolation quantile of a sorted, non-empty sample.
fn pct(s: &[f64], q: f64) -> f64 {
    let pos = q * (s.len() - 1) as f64;
    let (lo, hi) = (pos.floor() as usize, pos.ceil() as usize);
    s[lo] + (s[hi] - s[lo]) * (pos - lo as f64)
}

fn point(id: &str) {
    let c = read(CRITERIA);
    let c4 = read("validation/tm4/criteria_tm4.json");
    let c8 = read("validation/tm8/criteria_tm8.json");
    let inh = inherited(&c4, &c8);
    assert_eq!(inh, pinned(), "TM.4/TM.8 constants differ from the lock");
    let points = c["points"].as_array().expect("points");
    let ip = points
        .iter()
        .position(|p| p["id"] == id)
        .unwrap_or_else(|| panic!("unknown point {id}"));
    let device = points[ip]["device"].as_str().expect("device");
    let geom = points[ip]["geom"].as_str().expect("geom");
    let thr = list(&inh["threshold_scan_spe"]);
    let cx = Ctx {
        thr: &thr,
        mu_mm: f(&c["crystal_lgso"], "mu_per_cm") / 10.0,
        fixed: &inh,
    };
    let len = 2.0 * list(&c["geometry"][geom]["half_sizes_mm"])[2];
    let states: Vec<State> = c["optics"]["states"]
        .as_array()
        .expect("states")
        .iter()
        .map(|s| load_state(&c, &c8, geom, s, len))
        .collect();
    let u = &c["uncertainty"];
    let count = |k: &str| u[k].as_u64().unwrap_or_else(|| panic!("missing {k}")) as usize;
    let seed = c["seed"].as_u64().expect("seed");
    let base = nominal(&c, device);
    let t0 = std::time::Instant::now();
    let part_path = format!("target/ks4/part_{id}.json");
    let mut part = if std::path::Path::new(&part_path).exists() {
        let v = read(&part_path);
        assert!(
            same_inputs(&v, &c, &inh),
            "{part_path}: other or unrecorded inputs, move it away to start again"
        );
        v
    } else {
        // same seed at every point: S1 and S2 differ only by their inputs, not by the noise
        let r = led_best(&base, &states[0], count("events_centre"), seed, &cx);
        let (ctr, thr_spe) = r.expect("centre");
        let v = json!({"criteria": c, "inherited": inh, "centre": [ctr, thr_spe], "draws": []});
        write(&part_path, &v);
        v
    };
    let centre_thr = list(&part["centre"]);
    let (centre, thr_spe) = (centre_thr[0], centre_thr[1]);
    println!("{id}: centre {centre:.2} ps @ {thr_spe} spe");
    let pseed = mix64(seed, ip as u64 + 1);
    let n_draws = count("n_draws");
    let mut v = list(&part["draws"]);
    while v.len() < n_draws {
        if t0.elapsed().as_secs() > BUDGET_S {
            println!("{id}: {} of {n_draws} draws, run again", v.len());
            return;
        }
        let block: Vec<f64> = (v.len()..(v.len() + BLOCK).min(n_draws))
            .into_par_iter()
            .map(|d| {
                let sd = mix64(pseed, d as u64 + 1);
                let (x, k, disc) = draw(u, &base, device, states.len() - 1, mix64(sd, 1));
                let n = count("events_per_draw");
                let r = led_best(&x, &states[k + 1], n, mix64(sd, 2), &cx);
                r.expect("a draw gave no CTR").0 * disc
            })
            .collect();
        v.extend(block);
        part["draws"] = json!(v);
        write(&part_path, &part);
    }
    v.sort_by(f64::total_cmp);
    let (p68, p95) = (
        [pct(&v, 0.16), pct(&v, 0.84)],
        [pct(&v, 0.025), pct(&v, 0.975)],
    );
    let half = 0.5 * (p68[1] - p68[0]) / centre;
    println!("{id}: p68 {p68:.1?} p95 {p95:.1?} half width / centre {half:.3}");
    let o = json!({"id": id, "device": device, "geom": geom, "crystal": "LGSO:Ce",
        "ctr_fwhm_ps_centre": centre, "best_threshold_spe_centre": thr_spe,
        "p68": p68, "p95": p95, "median_of_draws": pct(&v, 0.5), "n_draws": v.len(),
        "p68_half_width_over_centre": half});
    write(
        &format!("target/ks4/point_{id}.json"),
        &json!({"criteria": c, "inherited": inh, "point": o}),
    );
}

fn git(args: &[&str]) -> String {
    let o = std::process::Command::new("git")
        .args(args)
        .output()
        .expect("git");
    assert!(o.status.success(), "git {args:?} failed");
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn merge() {
    assert!(
        !std::path::Path::new(FORECAST).exists(),
        "{FORECAST} is locked"
    );
    let c = read(CRITERIA);
    // the model sources must be the frozen ones, committed and unmodified
    for (dir, tree) in c["model"]["src_trees"].as_object().expect("src_trees") {
        assert_eq!(git(&["rev-parse", &format!("HEAD:{dir}")]), *tree, "{dir}");
        assert_eq!(git(&["status", "--porcelain", "--", dir]), "", "{dir}");
    }
    let pts: Vec<Value> = c["points"]
        .as_array()
        .expect("points")
        .iter()
        .map(|p| {
            let id = p["id"].as_str().expect("id");
            let v = read(&format!("target/ks4/point_{id}.json"));
            assert!(
                same_inputs(&v, &c, &pinned()),
                "{id}: computed from other or unrecorded inputs"
            );
            v["point"].clone()
        })
        .collect();
    let mut order: Vec<&Value> = pts.iter().collect();
    order.sort_by(|a, b| f(a, "ctr_fwhm_ps_centre").total_cmp(&f(b, "ctr_fwhm_ps_centre")));
    let order: Vec<&Value> = order.iter().map(|p| &p["id"]).collect();
    let sec = &c["secondary_not_a_criterion"];
    let bgo = ["B1", "B2", "B3"].map(
        |id| json!({"id": id, "setup": sec[id], "status": "ÖNGÖRÜLMEDİ", "reason": sec["reason"]}),
    );
    let out = json!({"task": "KS.4", "step": c["step"], "status": "MÜHÜR AÇILMADI",
        "comparison": "YAPILMADI", "K1": "MÜHÜR AÇILMADI", "K2": "MÜHÜR AÇILMADI",
        "K3": "MÜHÜR AÇILMADI", "reference": c["reference"],
        "sealed_answer_sha256": c["sealed_answer_sha256"], "blind_note": c["blind_note"],
        "model": c["model"], "run_head": git(&["rev-parse", "HEAD"]), "seed": c["seed"],
        "criteria_file": CRITERIA, "ctr_predictions": pts,
        "predicted_order_fast_to_slow": order, "secondary_not_a_criterion": bgo});
    write(FORECAST, &out);
    println!("{FORECAST} written");
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    match a.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["point", id] => point(id),
        ["merge"] => merge(),
        _ => {
            eprintln!("usage: ks4_ctr point <id> | merge");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn criteria() -> Value {
        read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../validation/ks4/criteria_ks4.json"
        ))
    }

    fn earlier_locks() -> (Value, Value) {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../validation");
        (
            read(&format!("{root}/tm4/criteria_tm4.json")),
            read(&format!("{root}/tm8/criteria_tm8.json")),
        )
    }

    #[test]
    fn inherited_constants_are_the_locked_ones() {
        let (c4, c8) = earlier_locks();
        assert_eq!(inherited(&c4, &c8), pinned());
    }

    /// Any change of a TM.4/TM.8 constant is seen, and a kept result made with it is refused.
    #[test]
    fn changed_or_unrecorded_inherited_constants_are_refused() {
        let (c, (c4, c8)) = (criteria(), earlier_locks());
        let kept = |inh: Value| json!({"criteria": c, "inherited": inh});
        assert!(same_inputs(&kept(inherited(&c4, &c8)), &c, &pinned()));
        for k in [
            "energy_mev",
            "sensor_fall_ns",
            "feedback_r_ohm",
            "bandwidth_mhz",
            "cfd_fraction",
            "dt_ns",
        ] {
            let mut x = c4.clone();
            x["fixed"][k] = json!(f(&c4["fixed"], k) * 1.5);
            let v = kept(inherited(&x, &c8));
            assert!(!same_inputs(&v, &c, &pinned()), "{k}");
        }
        for p in [
            "/estimator/threshold_scan_spe/0",
            "/optics/n_crystal/value",
            "/optics/l_abs_mm/value",
            "/scan/time_bins",
            "/scan/max_steps",
        ] {
            let mut x = c8.clone();
            *x.pointer_mut(p).expect(p) = json!(0.25);
            let v = kept(inherited(&c4, &x));
            assert!(!same_inputs(&v, &c, &pinned()), "{p}");
        }
        // files kept before this check existed carry no record of the constants
        assert!(!same_inputs(&json!({"criteria": c}), &c, &pinned()));
        let mut other = c.clone();
        other["seed"] = json!(1);
        assert!(!same_inputs(&kept(pinned()), &other, &pinned()));
    }

    #[test]
    fn optics_inputs_follow_the_state_and_the_tm8_lock() {
        let (c, (_, c8)) = (criteria(), earlier_locks());
        let st = &c["optics"]["states"];
        let a = optics_inputs(&c, &c8, "G2x2x3", &st[0]);
        assert!(a
            .as_object()
            .expect("object")
            .values()
            .all(|v| !v.is_null()));
        assert_ne!(a, optics_inputs(&c, &c8, "G2x2x3", &st[1]));
        assert_ne!(a, optics_inputs(&c, &c8, "G3x3x20", &st[0]));
        let mut x = c8.clone();
        x["optics"]["n_crystal"]["value"] = json!(1.81);
        assert_ne!(a, optics_inputs(&c, &x, "G2x2x3", &st[0]));
    }

    #[test]
    fn draws_are_reproducible_and_stay_in_the_locked_ranges() {
        let c = criteria();
        let u = &c["uncertainty"];
        let base = nominal(&c, "2mm");
        let mut seen = [false; 6];
        for s in 0..500 {
            let (x, k, disc) = draw(u, &base, "2mm", 6, s);
            assert_eq!((x.clone(), k, disc), draw(u, &base, "2mm", 6, s));
            seen[k] = true;
            assert!(disc > 0.0 && x.ly > 0.0 && x.pde > 0.0 && x.pde <= 1.0);
            assert!((0.1..=0.5).contains(&x.sensor_rise_ns));
            assert!((0.0..=0.30).contains(&x.crosstalk_lambda));
            assert!((0.0..=0.05).contains(&x.yield_sigma));
            assert!((0.0154..=0.2501).contains(&x.noise_over_spe));
            // the 4 mm device sees the same draw without the edge loss
            let (y, _, _) = draw(u, &base, "4mm", 6, s);
            assert!((0.95 - 1e-9..=1.0 + 1e-9).contains(&(x.ly / y.ly)));
        }
        assert!(seen.iter().all(|&b| b));
    }

    #[test]
    fn nominal_inputs_are_the_task_values() {
        let c = criteria();
        let (a, b) = (nominal(&c, "2mm"), nominal(&c, "4mm"));
        assert!((a.sptr_ns * FWHM_PER_SIGMA - 0.045).abs() < 1e-12);
        assert!((b.sptr_ns * FWHM_PER_SIGMA - 0.055).abs() < 1e-12);
        assert_eq!(a.decay, vec![(37.2, 0.906), (11.8, 0.094)]);
        assert_eq!((a.ly, a.pde, a.crosstalk_lambda), (28000.0, 0.63, 0.0));
        // not a task value: see `nominal_noise_is_the_tm10_ratio_not_the_task_noise`
        assert!((a.noise_over_spe - 4.0 / 130.0).abs() < 1e-12);
    }

    /// The task gives 1.6 mV rms but no single-cell amplitude, so it fixes no noise ratio. The
    /// nominal ratio is the one of TM.10 and TM.11: 4 mV rms / 130 mV (Gundacker et al. 2023,
    /// Phys. Med. Biol. 68 165016, another device). It would match 1.6 mV only for a 52 mV cell,
    /// which is not measured; the draws therefore span a wide range around it.
    #[test]
    fn nominal_noise_is_the_tm10_ratio_not_the_task_noise() {
        let c = criteria();
        let has = |v: &Value, s: &str| assert!(v.as_str().expect("text").contains(s), "{s}");
        has(&c["setup"]["readout"], "taban gurultusu 1,6 mV rms");
        has(&c["model"]["name"], "gurultu/SPE 4/130");
        has(
            &c["uncertainty"]["notes"]["noise"],
            "tek hucre genligi verilmedi",
        );
        has(&c["uncertainty"]["notes"]["noise"], "Merkez TM.10 orani");
        let r = list(&c["uncertainty"]["noise_over_spe_loguniform"]);
        for device in ["2mm", "4mm"] {
            let n = nominal(&c, device).noise_over_spe;
            assert!((n - 4.0 / 130.0).abs() < 1e-12);
            assert!((1.6 / n - 52.0).abs() < 1e-9);
            assert!(r[0] < n && n < r[1]);
        }
    }

    #[test]
    fn quantiles_interpolate() {
        assert_eq!(pct(&[1.0, 3.0], 0.5), 2.0);
        assert_eq!(pct(&[2.0], 0.9), 2.0);
    }

    /// The locked forecast is internally consistent and holds no comparison.
    #[test]
    fn locked_forecast_is_consistent() {
        let d = read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../validation/ks4/predictions_ks4.json"
        ));
        let c = criteria();
        assert_eq!(d["sealed_answer_sha256"], c["sealed_answer_sha256"]);
        assert_eq!(d["status"], "MÜHÜR AÇILMADI");
        let p = d["ctr_predictions"].as_array().expect("points");
        assert_eq!(p.len(), 3);
        for o in p {
            let (a, b) = (list(&o["p68"]), list(&o["p95"]));
            let m = f(o, "median_of_draws");
            assert!(b[0] <= a[0] && a[0] <= m && m <= a[1] && a[1] <= b[1]);
            let h = 0.5 * (a[1] - a[0]) / f(o, "ctr_fwhm_ps_centre");
            assert!((h - f(o, "p68_half_width_over_centre")).abs() < 1e-12);
        }
    }
}
