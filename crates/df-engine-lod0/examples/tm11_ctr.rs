//! TM.11 (POST-HOC): one-at-a-time audit of the KS.1 CTR deficit. The KS.1 measurements were
//! known when this was written, so nothing here is a validation. No input is fitted to them:
//! `audit` never reads a measured CTR, `compare` only divides finished numbers by them. One
//! diagnostic condition, `all_sensitivities`, takes its light loss from the light transfer
//! L1 = 0.73; it is a stack of sensitivities, neither a model nor a bound.
//!
//! Corrected in TM.12: the origin of L1 = 0.73 (measured or simulated) is not stated in the
//! paper, so it is not a measurement. The KS.1 PDE is already emission weighted, so
//! `pde_weighted` and the PDE part of `all_sensitivities` count the spectrum TWICE. Both are kept
//! only to reproduce the recorded audit; neither is evidence.
//!
//! Adoption rule, fixed before the first run: a change enters the `new` model only if it has an
//! independent published source or follows from geometry/physics without a free value. That is
//! the two-component decay (TM.9), the electronic noise ratio 4/130 (TM.10) and the uniform
//! transverse emission. Everything else is a sensitivity and stays out, whatever its effect.
//!
//!   cargo run --release -p df-optics --example ks1_lce     (target/ks1/optics_ks1.json)
//!   cargo run --release -p df-optics --example tm11_lce    (target/tm11/optics_tm11.json)
//!   cargo run --release -p df-engine-lod0 --example tm11_ctr -- audit
//!   cargo run --release -p df-engine-lod0 --example tm11_ctr -- compare
use df_core::Rng;
use df_engine_lod0::doi::{depth_slice, flight_ns, sample_depth_mm};
use df_engine_lod0::timing::{
    run_timing_sensor_scan, spread, ArrivalMix, AvalancheNoise, OpticalTransit, TimingParams,
};
use df_engine_lod0::{SensorArtifact, SensorPulseEvent};
use serde_json::{json, Value};

const FWHM_PER_SIGMA: f64 = 2.354_820_045;
const EVENTS: usize = 6000;
/// Charge of one avalanche [pC] at gain 1e6; cancels, thresholds and noise are relative to it.
const Q_PC: f64 = 1e6 * 1.602e-19 * 1e12;
/// Gundacker et al. 2023, Phys. Med. Biol. 68 165016 (read in TM.10): 4 mV rms / 130 mV.
const NOISE_OVER_SPE: f64 = 4.0 / 130.0;
/// 511 keV Compton edge [MeV], 2 E^2 / (m_e c^2 + 2 E) with E = m_e c^2.
const COMPTON_EDGE_MEV: f64 = 0.511 * 2.0 / 3.0;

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
    std::fs::write(p, serde_json::to_string_pretty(v).expect("json"))
        .unwrap_or_else(|e| panic!("{p}: {e}"));
}

/// splitmix64 finalizer over two words (no `d == k` cancellation, TM.10).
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

fn state(v: &Value, length_mm: f64) -> State {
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
    sensor_fall_ns: f64,
    bandwidth_mhz: f64,
    dt_ns: f64,
    noise_over_spe: f64,
    /// multiplies the collected light at unchanged transit-time distribution
    light_scale: f64,
    /// relative sigma of the light yield per event on top of Poisson (energy resolution)
    yield_sigma: f64,
    av: AvalancheNoise,
}

struct Ctx<'a> {
    thr: &'a [f64],
    mu_mm: f64,
    e_mev: f64,
}

impl Cfg {
    fn params(&self, noise_rms_mv: f64) -> TimingParams {
        TimingParams {
            scint_rise_ns: self.rise_ns,
            scint_decay_ns: self.decay[0].0,
            transit_sigma_ns: self.sptr_ns,
            sensor_rise_ns: self.sensor_rise_ns,
            sensor_fall_ns: self.sensor_fall_ns,
            feedback_r_ohm: 50.0,
            bandwidth_mhz: self.bandwidth_mhz,
            noise_rms_mv,
            le_threshold_mv: None,
            cfd_fraction: 0.02,
            dt_ns: self.dt_ns,
        }
    }
}

fn sensor_of(c: &Cfg, n_pe: impl Iterator<Item = u64>) -> SensorArtifact {
    SensorArtifact {
        sensor_id: "tm11".into(),
        effective_qe_or_pde: c.pde,
        operating_point: None,
        effective_gain: 1e6,
        tts_sigma_ns: 0.0,
        events: n_pe
            .enumerate()
            .map(|(i, n)| SensorPulseEvent {
                event_id: i,
                n_optical_photons: n,
                n_fired_or_pe: n,
                total_charge_pc: n as f64 * Q_PC,
                tau_rise_ns: c.sensor_rise_ns,
                tau_fall_ns: c.sensor_fall_ns,
            })
            .collect(),
    }
}

/// `[threshold][event] = (primary photoelectrons, stamp)` for one event set.
fn stamps(c: &Cfg, st: &State, seed: u64, cx: &Ctx) -> Vec<Vec<(f64, f64)>> {
    let mix = ArrivalMix::single(c.rise_ns)
        .and_then(|m| m.with_decay(c.decay.clone()))
        .expect("mixture");
    let scan = |n: &[u64], tr: &OpticalTransit, noise_mv: f64, sd: u64| {
        let s = sensor_of(c, n.iter().copied());
        let idx: Vec<usize> = (0..n.len()).collect();
        let p = c.params(noise_mv);
        run_timing_sensor_scan(&s, &idx, "tm11", &p, tr, &mix, &c.av, cx.thr, sd).expect("scan")
    };
    let noise_mv = if c.noise_over_spe > 0.0 {
        let probe = scan(&[1], &OpticalTransit::instant(), 0.0, 1);
        c.noise_over_spe * probe.artifact.summary.single_pe_amplitude_mv
    } else {
        0.0
    };
    let nslice = st.slices.len();
    let mut rng = Rng::new(mix64(seed, 0));
    let mut by_slice: Vec<Vec<(u64, f64)>> = vec![Vec::new(); nslice];
    for _ in 0..EVENTS {
        let d = sample_depth_mm(rng.next_f64(), cx.mu_mm, st.length_mm);
        let k = depth_slice(d, st.length_mm, nslice);
        let g = if c.yield_sigma > 0.0 {
            rng.next_normal(1.0, c.yield_sigma).max(0.0)
        } else {
            1.0
        };
        let n = rng.next_poisson(cx.e_mev * c.ly * st.slices[k].0 * c.light_scale * c.pde * g);
        by_slice[k].push((n, flight_ns(d)));
    }
    let mut out = vec![Vec::new(); cx.thr.len()];
    for (k, evs) in by_slice.iter().enumerate().filter(|(_, e)| !e.is_empty()) {
        let n: Vec<u64> = evs.iter().map(|e| e.0).collect();
        let r = scan(&n, &st.slices[k].1, noise_mv, mix64(seed, k as u64 + 1));
        for (&(n, off), ts) in evs.iter().zip(&r.t_le_scan_ns) {
            for (o, t) in out.iter_mut().zip(ts) {
                if let Some(t) = t {
                    o.push((n as f64, t + off));
                }
            }
        }
    }
    out
}

fn ctr_of(s: &[(f64, f64)]) -> Option<f64> {
    let t: Vec<f64> = s.iter().map(|x| x.1).collect();
    spread(&t).map(|v| v.ctr_fwhm_ps)
}

/// Share of the stamp variance explained by a linear dependence on the photoelectron number
/// (what a perfect linear time-walk correction would remove).
fn walk_share(s: &[(f64, f64)]) -> f64 {
    let n = s.len() as f64;
    let (mx, my) = (
        s.iter().map(|v| v.0).sum::<f64>() / n,
        s.iter().map(|v| v.1).sum::<f64>() / n,
    );
    let (mut xx, mut yy, mut xy) = (0.0, 0.0, 0.0);
    for v in s {
        xx += (v.0 - mx).powi(2);
        yy += (v.1 - my).powi(2);
        xy += (v.0 - mx) * (v.1 - my);
    }
    xy * xy / (xx * yy)
}

/// Best threshold from an independent selection set, everything else from the evaluation set.
fn evaluate(c: &Cfg, st: &State, seed: u64, cx: &Ctx) -> Value {
    let sel = stamps(c, st, mix64(seed, 0x5E1E_C7ED), cx);
    let kb = sel
        .iter()
        .enumerate()
        .filter_map(|(i, s)| ctr_of(s).map(|v| (i, v)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .expect("no stamped events")
        .0;
    let ev = stamps(c, st, seed, cx);
    let scan: Vec<Value> = ev.iter().map(|s| json!(ctr_of(s))).collect();
    json!({"ctr_ps": ctr_of(&ev[kb]), "thr_spe": cx.thr[kb], "scan_ctr_ps": scan,
        "walk_variance_share": walk_share(&ev[kb]),
        "mean_pe": ev[kb].iter().map(|v| v.0).sum::<f64>() / ev[kb].len() as f64})
}

/// At least two finite points on a strictly increasing wavelength grid.
fn check_curve(what: &str, t: &[(f64, f64)]) -> Result<(), String> {
    if t.len() < 2 {
        return Err(format!("{what}: {} point(s), need at least 2", t.len()));
    }
    if t.iter().any(|p| !p.0.is_finite() || !p.1.is_finite()) {
        return Err(format!("{what}: non-finite value"));
    }
    if t.windows(2).any(|w| w[1].0 <= w[0].0) {
        return Err(format!("{what}: wavelengths are not strictly increasing"));
    }
    Ok(())
}

/// Mean of `pde(λ)` over the emission spectrum (trapezoid on the emission grid). Outside its
/// table the PDE is held at the end value: an assumption, but it cannot leave [0, 1].
fn weighted_pde(emission: &[(f64, f64)], pde: &[(f64, f64)]) -> Result<f64, String> {
    check_curve("emission", emission)?;
    check_curve("pde", pde)?;
    if pde.iter().any(|p| !(0.0..=1.0).contains(&p.1)) {
        return Err("pde: value outside [0, 1]".into());
    }
    if emission.iter().any(|p| p.1 < 0.0) {
        return Err("emission: negative intensity".into());
    }
    let at = |x: f64| -> f64 {
        let x = x.clamp(pde[0].0, pde[pde.len() - 1].0);
        let i = pde.partition_point(|p| p.0 <= x).clamp(1, pde.len() - 1);
        let ((x0, y0), (x1, y1)) = (pde[i - 1], pde[i]);
        y0 + (y1 - y0) * (x - x0) / (x1 - x0)
    };
    let (mut a, mut b) = (0.0, 0.0);
    for w in emission.windows(2) {
        let h = 0.5 * (w[1].0 - w[0].0);
        a += h * (w[0].1 * at(w[0].0) + w[1].1 * at(w[1].0));
        b += h * (w[0].1 + w[1].1);
    }
    if b <= 0.0 {
        return Err("emission: spectrum integrates to zero".into());
    }
    Ok(a / b)
}

fn csv(p: &str) -> Vec<(f64, f64)> {
    std::fs::read_to_string(p)
        .unwrap_or_else(|e| panic!("{p}: {e}"))
        .lines()
        .filter_map(|l| {
            let (a, b) = l.split_once(',')?;
            Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
        })
        .collect()
}

fn audit() {
    let k1 = read("validation/ks1/criteria_ks1.json");
    let c4 = read("validation/tm4/criteria_tm4.json");
    let c8 = read("validation/tm8/criteria_tm8.json");
    let xc = read("validation/tm8/xcom_lyso.json");
    let o1 = read("target/ks1/optics_ks1.json");
    let o11 = read("target/tm11/optics_tm11.json");
    let thr = list(&c8["estimator"]["threshold_scan_spe"]);
    let fx = &c4["fixed"];
    let cx = Ctx {
        thr: &thr,
        mu_mm: f(&xc["mu_per_cm"], "total_with_coherent") / 10.0,
        e_mev: f(fx, "energy_mev"),
    };
    let emission = csv("library/scintillators/lyso_ce/tables/emission_spectrum.csv");
    let pde_ratio = |dir: &str| {
        let t = csv(&format!(
            "library/sensors/{dir}/tables/pde_vs_wavelength.csv"
        ));
        weighted_pde(&emission, &t).unwrap_or_else(|e| panic!("{dir}: {e}"))
            / t.iter().fold(0.0, |a: f64, p| a.max(p.1))
    };
    let (w_hpk, w_bcm) = (
        pde_ratio("hamamatsu_s14160_3050hs"),
        pde_ratio("broadcom_afbr_s4n44p014m"),
    );
    let w_min = w_hpk.min(w_bcm);
    println!("emission-weighted PDE / peak PDE: S14160 {w_hpk:.4}, NUV-MT {w_bcm:.4}");
    let base_seed = k1["seed"].as_u64().expect("seed");
    let mut rows = Vec::new();
    for (ip, p) in k1["points"].as_array().expect("points").iter().enumerate() {
        let geom = p["geom"].as_str().expect("geom");
        let len = 2.0 * list(&k1["geometry"][geom]["half_sizes_mm"])[2];
        let states = &o1["sets"][format!("{geom}_n1.582")]["states"];
        let old = |i: usize| state(&states[i], len);
        let extra = |name: &str| state(&o11["states"][format!("{geom}_{name}")], len);
        let cr = &k1["crystals"][p["crystal"].as_str().expect("crystal")];
        let two: Vec<(f64, f64)> = list(&cr["tau_d_ns"])
            .into_iter()
            .zip(list(&cr["frac"]))
            .collect();
        let tau_eff = 1.0 / two.iter().map(|(t, a)| a / t).sum::<f64>();
        let tau_mean = two.iter().map(|(t, a)| a * t).sum::<f64>();
        let base = Cfg {
            ly: f(cr, "ly_ph_per_mev"),
            pde: f(p, "pde"),
            sptr_ns: f(p, "sptr_fwhm_ps") / FWHM_PER_SIGMA * 1e-3,
            decay: vec![(tau_eff, 1.0)],
            rise_ns: f(cr, "tau_r_ps") * 1e-3,
            sensor_rise_ns: f(&k1["nominal"], "sensor_rise_ns"),
            sensor_fall_ns: f(fx, "sensor_fall_ns"),
            bandwidth_mhz: f(fx, "bandwidth_mhz"),
            dt_ns: f(fx, "dt_ns"),
            noise_over_spe: 0.0,
            light_scale: 1.0,
            yield_sigma: 0.0,
            av: AvalancheNoise::default(),
        };
        let with = |g: &dyn Fn(&mut Cfg)| {
            let mut c = base.clone();
            g(&mut c);
            c
        };
        let new = with(&|c| {
            c.decay = two.clone();
            c.noise_over_spe = NOISE_OVER_SPE;
        });
        let xt = |l: f64| AvalancheNoise {
            crosstalk_lambda: l,
            ..Default::default()
        };
        let mut runs: Vec<(String, Cfg, State)> = vec![
            ("base".into(), base.clone(), old(0)),
            ("new".into(), new.clone(), extra("transverse")),
            ("transverse".into(), base.clone(), extra("transverse")),
            // wrap in optical contact, added after the first run (see TM11.md)
            ("contact_0.944".into(), new.clone(), extra("contact_0.944")),
            ("contact_0.962".into(), new.clone(), extra("contact_0.962")),
        ];
        // The rest of the audit is about the 2x2x3 deficit; the 20 mm point gets old and new.
        if geom == "G3" {
            for i in 1..=6 {
                // corner6/7 repeat corner4/5: sigma_alpha has no effect without an air gap
                runs.push((format!("corner{}", i - 1), base.clone(), old(i)));
            }
            for s in ["0.05", "0.10", "0.15", "0.20"] {
                let name = format!("sigma_{s}");
                let st = extra(&name);
                runs.push((name, base.clone(), st));
            }
            let mut pile = new.clone();
            pile.av = xt(0.14);
            pile.yield_sigma = 0.05;
            pile.sensor_rise_ns = 0.5;
            // double counting (w_min) and a light transfer of unclear origin (0.73), see header
            pile.light_scale = w_min * 0.73 / 0.782;
            runs.push(("all_sensitivities".into(), pile, extra("transverse")));
            let more: Vec<(&str, Cfg)> = vec![
                ("light_x0.50", with(&|c| c.light_scale = 0.5)),
                ("decay_mean", with(&|c| c.decay = vec![(tau_mean, 1.0)])),
                ("rise_0.10", with(&|c| c.sensor_rise_ns = 0.1)),
                ("rise_0.30", with(&|c| c.sensor_rise_ns = 0.3)),
                ("rise_0.50", with(&|c| c.sensor_rise_ns = 0.5)),
                ("rise_1.50", with(&|c| c.sensor_rise_ns = 1.5)),
                ("bw_500", with(&|c| c.bandwidth_mhz = 500.0)),
                ("bw_1500", with(&|c| c.bandwidth_mhz = 1500.0)),
                ("fall_45", with(&|c| c.sensor_fall_ns = 45.0)),
                ("dt_0.005", with(&|c| c.dt_ns = 0.005)),
                ("xt_0.07", with(&|c| c.av = xt(0.07))),
                ("xt_0.14", with(&|c| c.av = xt(0.14))),
                ("xt_0.30", with(&|c| c.av = xt(0.30))),
                (
                    "afterpulse_0.05",
                    with(&|c| {
                        c.av = AvalancheNoise {
                            crosstalk_lambda: 0.0,
                            afterpulse_prob: 0.05,
                            afterpulse_tau_ns: 5.0,
                        }
                    }),
                ),
                // double counting: the KS.1 PDE is already emission weighted (TM.12)
                ("pde_weighted", with(&|c| c.light_scale = w_min)),
                ("energy_sigma_0.05", with(&|c| c.yield_sigma = 0.05)),
            ];
            runs.extend(more.into_iter().map(|(n, c)| (n.to_string(), c, old(0))));
        }
        let seed = mix64(base_seed, ip as u64 + 1);
        let mut res = serde_json::Map::new();
        for (name, c, st) in &runs {
            let r = evaluate(c, st, seed, &cx);
            println!(
                "{} {name}: {:.2} @ {}",
                p["id"],
                f(&r, "ctr_ps"),
                r["thr_spe"]
            );
            res.insert(name.clone(), r);
        }
        rows.push(json!({"id": p["id"], "conditions": res}));
        // rewritten after every point, so an interrupted run keeps the finished ones
        write(
            "validation/tm11/audit_tm11.json",
            &json!({"task": "TM.11", "post_hoc": true, "events": EVENTS,
                "thresholds_spe": thr, "noise_over_spe": NOISE_OVER_SPE,
                "pde_weight_over_peak": {"S14160-3050HS": w_hpk, "AFBR-S4N44P014M": w_bcm},
                "compton_edge_mev": COMPTON_EDGE_MEV, "rows": rows}),
        );
    }
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    0.5 * (v[(n - 1) / 2] + v[n / 2])
}

/// Old and new model next to the measurement, and per condition the median change (2x2x3).
fn compare() {
    let a = read("validation/tm11/audit_tm11.json");
    let m = read("validation/ks1/comparison_ks1.json");
    let rows = a["rows"].as_array().expect("rows");
    assert_eq!(rows.len(), 11, "audit is incomplete");
    let ctr = |r: &Value, c: &str| f(&r["conditions"][c], "ctr_ps");
    let (mut pts, mut dev_old, mut dev_new, mut dev_locked) = (vec![], vec![], vec![], vec![]);
    for (r, p) in rows.iter().zip(m["points"].as_array().expect("points")) {
        assert_eq!(r["id"], p["id"]);
        let (meas, locked) = (f(p, "measured_ps"), f(p, "pred_centre_ps"));
        let (old, new) = (ctr(r, "base"), ctr(r, "new"));
        dev_locked.push((locked / meas - 1.0).abs());
        dev_old.push((old / meas - 1.0).abs());
        dev_new.push((new / meas - 1.0).abs());
        let mut o = json!({"id": r["id"], "measured_ps": meas, "locked_ks1_ps": locked,
            "old_ps": old, "new_ps": new, "locked_dev": locked / meas - 1.0,
            "old_dev": old / meas - 1.0, "new_dev": new / meas - 1.0,
            "contact_0.944_dev": ctr(r, "contact_0.944") / meas - 1.0,
            "contact_0.962_dev": ctr(r, "contact_0.962") / meas - 1.0,
            "mean_pe_new": r["conditions"]["new"]["mean_pe"]});
        if !r["conditions"]["light_x0.50"].is_null() {
            // CTR ~ N^-a from the model itself; light factor that would close the gap alone
            let e = (ctr(r, "light_x0.50") / old).ln() / 2f64.ln();
            o["light_exponent"] = json!(e);
            o["light_factor_to_close"] = json!((new / meas).powf(1.0 / e));
            let mut c: Vec<f64> = (0..6).map(|i| ctr(r, &format!("corner{i}"))).collect();
            c.extend([c[4], c[5]]);
            o["corner_median_ps"] = json!(median(c));
            o["all_sensitivities_dev"] = json!(ctr(r, "all_sensitivities") / meas - 1.0);
        }
        println!("{o}");
        pts.push(o);
    }
    let g3: Vec<&Value> = rows
        .iter()
        .filter(|r| !r["conditions"]["light_x0.50"].is_null())
        .collect();
    let mut eff = serde_json::Map::new();
    for name in g3[0]["conditions"].as_object().expect("conditions").keys() {
        let d: Vec<f64> = g3
            .iter()
            .map(|r| ctr(r, name) / ctr(r, "base") - 1.0)
            .collect();
        let (lo, hi) = d
            .iter()
            .fold((f64::MAX, f64::MIN), |(l, h), &x| (l.min(x), h.max(x)));
        println!(
            "{name}: median {:+.1}% [{:+.1}; {:+.1}]",
            100.0 * median(d.clone()),
            100.0 * lo,
            100.0 * hi
        );
        eff.insert(
            name.clone(),
            json!({"median": median(d), "min": lo, "max": hi}),
        );
    }
    let walk: Vec<f64> = g3
        .iter()
        .map(|r| f(&r["conditions"]["base"], "walk_variance_share"))
        .collect();
    let k1 = |d: Vec<f64>| {
        json!({"n_within_25pct": d.iter().filter(|x| **x <= 0.25).count(),
            "median_abs_rel_dev": median(d)})
    };
    let out = json!({"task": "TM.11",
        "status": "POST-HOC: measurements known, not a validation; KS.1 stays FAIL",
        "locked_ks1": k1(dev_locked), "old_model_mixed_seeds": k1(dev_old),
        "new_model": k1(dev_new), "points": pts, "effects_2x2x3_vs_base": eff,
        "walk_variance_share_max": walk.iter().fold(0.0, |a: f64, b| a.max(*b))});
    println!(
        "locked {} old {} new {} walk {}",
        out["locked_ks1"],
        out["old_model_mixed_seeds"],
        out["new_model"],
        out["walk_variance_share_max"]
    );
    write("validation/tm11/old_vs_new_tm11.json", &out);
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("audit") => audit(),
        Some("compare") => compare(),
        _ => {
            eprintln!("usage: tm11_ctr audit|compare");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weighted_pde_is_exact_for_flat_and_linear_curves() {
        let em = [(400.0, 1.0), (420.0, 1.0), (440.0, 1.0)];
        assert!((weighted_pde(&em, &[(300.0, 0.4), (600.0, 0.4)]).unwrap() - 0.4).abs() < 1e-12);
        let lin = [(300.0, 0.3), (600.0, 0.6)];
        assert!((weighted_pde(&em, &lin).unwrap() - 0.42).abs() < 1e-12);
    }

    #[test]
    fn weighted_pde_holds_the_end_values_outside_the_table() {
        // linear extrapolation would give -0.5 below and 1.7 above this table
        let pde = [(400.0, 0.1), (500.0, 0.9)];
        let below = weighted_pde(&[(320.0, 1.0), (330.0, 1.0)], &pde).unwrap();
        assert!((below - 0.1).abs() < 1e-12, "{below}");
        let above = weighted_pde(&[(590.0, 1.0), (610.0, 1.0)], &pde).unwrap();
        assert!((above - 0.9).abs() < 1e-12, "{above}");
    }

    #[test]
    fn weighted_pde_rejects_degenerate_input() {
        let em = [(400.0, 1.0), (420.0, 1.0)];
        let pde = [(300.0, 0.4), (600.0, 0.4)];
        assert!(weighted_pde(&em, &pde).is_ok());
        let bad_pde: [&[(f64, f64)]; 7] = [
            &[],
            &[(400.0, 0.4)],
            &[(400.0, 0.4), (400.0, 0.5)],
            &[(500.0, 0.4), (400.0, 0.5)],
            &[(300.0, -0.1), (600.0, 0.4)],
            &[(300.0, 0.4), (600.0, 1.1)],
            &[(300.0, f64::NAN), (600.0, 0.4)],
        ];
        for t in bad_pde {
            assert!(weighted_pde(&em, t).is_err(), "pde {t:?}");
        }
        let bad_em: [&[(f64, f64)]; 5] = [
            &[],
            &[(400.0, 1.0)],
            &[(400.0, 0.0), (420.0, 0.0)],
            &[(400.0, 1.0), (400.0, 1.0)],
            &[(400.0, 1.0), (420.0, -1.0)],
        ];
        for t in bad_em {
            assert!(weighted_pde(t, &pde).is_err(), "emission {t:?}");
        }
    }

    /// The library tables cover the emission range, so the recorded audit values must not move.
    #[test]
    fn weighted_pde_reproduces_the_recorded_audit_ratios() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        let a = read(&format!("{root}/validation/tm11/audit_tm11.json"));
        let em = csv(&format!(
            "{root}/library/scintillators/lyso_ce/tables/emission_spectrum.csv"
        ));
        for (dir, key) in [
            ("hamamatsu_s14160_3050hs", "S14160-3050HS"),
            ("broadcom_afbr_s4n44p014m", "AFBR-S4N44P014M"),
        ] {
            let t = csv(&format!(
                "{root}/library/sensors/{dir}/tables/pde_vs_wavelength.csv"
            ));
            assert!(t[0].0 <= em[0].0 && t[t.len() - 1].0 >= em[em.len() - 1].0);
            let peak = t.iter().fold(0.0, |m: f64, p| m.max(p.1));
            let w = weighted_pde(&em, &t).unwrap() / peak;
            assert!(
                (w - f(&a["pde_weight_over_peak"], key)).abs() < 1e-12,
                "{w}"
            );
        }
    }

    #[test]
    fn walk_share_is_one_for_a_pure_line_and_zero_without_dependence() {
        let line: Vec<(f64, f64)> = (0..9).map(|i| (i as f64, 3.0 - 0.1 * i as f64)).collect();
        assert!((walk_share(&line) - 1.0).abs() < 1e-12);
        let flat = [(0.0, 1.0), (0.0, -1.0), (2.0, 1.0), (2.0, -1.0)];
        assert!(walk_share(&flat).abs() < 1e-12);
    }

    #[test]
    fn median_and_compton_edge() {
        assert_eq!(median(vec![3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median(vec![4.0, 1.0, 2.0, 3.0]), 2.5);
        assert!((COMPTON_EDGE_MEV - 0.3407).abs() < 1e-4);
    }
}
