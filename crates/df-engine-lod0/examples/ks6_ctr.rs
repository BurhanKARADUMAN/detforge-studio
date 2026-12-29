//! KS.6 step 1 (third blind forecast lock): CTR of FBK NUV-HD SiPMs on 2x2x3 and 3x3x20 mm
//! LYSO:Ce,Mg with the published-optics main condition of TM.12 (`tm12_ctr`), unchanged. Set-ups,
//! ranges and criteria are read from `validation/ks6/criteria_ks6.json`, written before the first
//! run. The measured values are not known and not read; nothing is compared.
//!
//!   cargo run --release -p df-optics --example ks6_lce -- check
//!   cargo run --release -p df-optics --example ks6_lce
//!   cargo run --release -p df-engine-lod0 --example ks6_ctr -- check   (reproduces TM.12 exactly)
//!   cargo run --release -p df-engine-lod0 --example ks6_ctr -- run     (repeat until complete)
//!   cargo run --release -p df-engine-lod0 --example ks6_ctr -- merge
//!
//!   cargo run --release -p df-engine-lod0 --example ks6_ctr -- audit   (kept draws, frozen code)
//!   cargo run --release -p df-engine-lod0 --example ks6_ctr -- limits  (after the lock)
//!
//! `limits` changes nothing in the forecast. It measures two of its limits at the centres: lower
//! thresholds than the locked scan holds, and what the one-sided input ranges do to the draws.
//!
//! `run` keeps the centre and every finished block of draws of a point in `target/ks6/`, starts no
//! new block after `BUDGET_S` seconds and continues where it stopped (a draw is seeded by its
//! index only). A kept file computed from other inputs is refused, not overwritten; `merge` never
//! overwrites an existing forecast.
//!
//! The model is the frozen `run_timing_sensor_scan`. `early_scan` returns the same stamps bit for
//! bit but stops each waveform once the highest threshold is crossed; `check`, `audit` and a unit
//! test hold it to the frozen function.
use df_core::Rng;
use df_engine_lod0::doi::{depth_slice, flight_ns, sample_depth_mm};
use df_engine_lod0::timing::{
    run_timing_sensor_scan, spread, ArrivalMix, AvalancheNoise, OpticalTransit, TimingParams,
};
use df_engine_lod0::{SensorArtifact, SensorPulseEvent};
use rayon::prelude::*;
use serde_json::{json, Value};
use std::collections::HashMap;

const CRITERIA: &str = "validation/ks6/criteria_ks6.json";
const FORECAST: &str = "validation/ks6/predictions_ks6.json";
const LIMITS: &str = "validation/ks6/post_lock_limits_ks6.json";
/// Source of the lower thresholds and of the false-trigger rule (written for TM.13).
const TM13_CRITERIA: &str = "validation/tm13/criteria_tm13.json";
const FWHM_PER_SIGMA: f64 = 2.354_820_045;
/// Charge of one avalanche [pC] at gain 1e6; cancels, thresholds and noise are relative to it.
const Q_PC: f64 = 1e6 * 1.602e-19 * 1e12;
/// No new block of draws is started after this wall time [s].
const BUDGET_S: u64 = 440;
const BLOCK: usize = 32;
/// Ensembles: every layer drawn, only the shared layers, only the device and point layers.
const SETS: [(&str, bool, bool); 3] = [
    ("all", true, true),
    ("common", true, false),
    ("specific", false, true),
];

fn f(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or_else(|| panic!("missing {k}"))
}

fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_else(|| panic!("missing {k}"))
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

/// Seed word of a layer name (FNV-1a).
fn tag(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// A transit distribution with its own table (the fields of `OpticalTransit` are private).
struct Transit {
    dist: OpticalTransit,
    centers_ns: Vec<f64>,
    cdf: Vec<f64>,
    width_ns: f64,
}

impl Transit {
    fn new(h: &[(f64, f64)]) -> Self {
        let dist = OpticalTransit::from_hist(h).expect("hist");
        let v = serde_json::to_value(&dist).expect("json");
        Transit {
            centers_ns: list(&v["centers_ns"]),
            cdf: list(&v["cdf"]),
            width_ns: f(&v, "width_ns"),
            dist,
        }
    }
}

/// Depth slices: (light collection, transit distribution).
struct State {
    slices: Vec<(f64, Transit)>,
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
            (f(s, "lce"), Transit::new(&h))
        })
        .collect();
    State { slices, length_mm }
}

/// Constants TM.12 inherited from the TM.4 and TM.8 locks, as numbers.
fn inherited(c4: &Value, c8: &Value, xc: &Value) -> Value {
    let x = &c4["fixed"];
    json!({
        "energy_mev": f(x, "energy_mev"),
        "sensor_fall_ns": f(x, "sensor_fall_ns"),
        "feedback_r_ohm": f(x, "feedback_r_ohm"),
        "bandwidth_mhz": f(x, "bandwidth_mhz"),
        "cfd_fraction": f(x, "cfd_fraction"),
        "dt_ns": f(x, "dt_ns"),
        "threshold_scan_spe": list(&c8["estimator"]["threshold_scan_spe"]),
        "mu_per_cm": f(&xc["mu_per_cm"], "total_with_coherent"),
    })
}

fn load_inherited(root: &str) -> Value {
    let r = |p: &str| read(&format!("{root}{p}"));
    inherited(
        &r("validation/tm4/criteria_tm4.json"),
        &r("validation/tm8/criteria_tm8.json"),
        &r("validation/tm8/xcom_lyso.json"),
    )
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
}

/// Photoelectrons that surely arrive later than this [ns] are first left out by `early_scan`.
const EARLY_NS: f64 = 3.0;

/// The `t_le_scan_ns` of `run_timing_sensor_scan` (two decay components, one rise time, no
/// correlated avalanches), bit for bit: same random streams and operations, but a waveform ends
/// at its last crossing, and photoelectrons too late to matter only advance the random stream. An
/// event that does not cross every threshold early is repeated with the whole waveform.
fn early_scan(
    n_pe: &[u64],
    p: &TimingParams,
    mix: &ArrivalMix,
    tr: &Transit,
    thr_spe: &[f64],
    seed: u64,
) -> Vec<Vec<Option<f64>>> {
    use std::f64::consts::PI;
    let [(td0, w0), (td1, _)] = mix.decay[..] else {
        panic!("two decay components expected")
    };
    let (rise, sigma) = (mix.rise[0].0, p.transit_sigma_ns);
    assert!(mix.rise.len() == 1 && mix.prompt_frac == 0.0 && rise > 0.0);
    assert!(sigma > 0.0 && sigma < 0.1 && p.noise_rms_mv > 0.0);
    assert!(n_pe.iter().all(|&n| n > 0) && thr_spe.is_sorted());
    // chain constants of the frozen model
    let decay_max = p.scint_decay_ns.max(td0).max(td1);
    let horizon = 3.0 * (decay_max + mix.max_rise_ns() + p.sensor_fall_ns)
        + tr.dist.max_ns()
        + 6.0 * sigma
        + 5.0e3 / (2.0 * PI * p.bandwidth_mhz.max(0.5));
    let dt = p.dt_ns.max(1e-4);
    let (tf, ts) = (p.sensor_fall_ns, p.sensor_rise_ns);
    assert!((tf - ts).abs() > 1e-3 && ts > 1e-3);
    let tau_e = 1e3 / (2.0 * PI * p.bandwidth_mhz.max(0.5));
    let alpha = dt / (tau_e + dt);
    let n_full = (horizon.clamp(5.0, 2000.0) / dt).ceil() as usize + 1;
    let (a_f, a_r, norm) = ((-dt / tf).exp(), (-dt / ts).exp(), 1.0 / (tf - ts));
    let noise_w = p.noise_rms_mv * ((2.0 - alpha) / alpha).sqrt();
    let gain = |q_c: f64| q_c * norm * 1e9 * p.feedback_r_ohm * 1e3;
    let charge = |n: u64| n as f64 * Q_PC * 1e-12 / n as f64;

    let q_mean = n_pe.iter().map(|&n| charge(n)).sum::<f64>() / n_pe.len() as f64;
    let (k, mut yf, mut yr, mut v, mut spe) = (gain(q_mean), 0.0, 0.0, 0.0, 0.0_f64);
    for i in 0..n_full {
        let s = if i == 0 { 1.0 } else { 0.0 };
        yf = a_f * yf + s;
        yr = a_r * yr + s;
        v += alpha * (k * (yf - yr) - v);
        spe = spe.max(v);
    }
    let level: Vec<f64> = thr_spe.iter().map(|t| t * spe).collect();

    // stamps from the first `n` samples; None if some threshold is not crossed within them
    let event = |ie: usize, n: usize, buf: &mut Vec<f64>| -> Option<Vec<Option<f64>>> {
        let whole = n == n_full;
        // the transit offset is above -8.4 sigma + 6 sigma: 1 ns is a safe margin
        let late = [td0, td1].map(|td| {
            if whole {
                f64::INFINITY
            } else {
                1.0 - (-(n as f64 * dt + 1.0) / td).exp()
            }
        });
        let mut rng = Rng::stream(seed ^ 0x7131_96A1, ie as u64);
        buf.clear();
        buf.resize(n + 1, 0.0);
        for _ in 0..n_pe[ie] {
            let j = usize::from(rng.next_f64() >= w0);
            let u = rng.next_f64();
            if u > late[j] {
                for _ in 0..5 {
                    rng.next_u64();
                }
                continue;
            }
            let mut t = -[td0, td1][j] * (1.0 - u).ln();
            t += -rise * (1.0 - rng.next_f64()).ln();
            t += rng.next_normal(0.0, sigma);
            let u = rng.next_f64();
            let i = tr.cdf.partition_point(|&c| c <= u).min(tr.cdf.len() - 1);
            let w = tr.width_ns;
            t += (tr.centers_ns[i] - 0.5 * w + rng.next_f64() * w).max(0.0);
            let x = (t + 6.0 * sigma) / dt;
            if x < 0.0 || x >= (n_full - 1) as f64 || x >= n as f64 {
                continue;
            }
            let i = x as usize;
            let w = x - i as f64;
            buf[i] += 1.0 - w;
            buf[i + 1] += w;
        }
        let k = gain(charge(n_pe[ie]));
        let (mut yf, mut yr, mut v, mut nv, mut last) = (0.0, 0.0, 0.0, 0.0, 0.0);
        let mut out = Vec::with_capacity(level.len());
        for (i, &s) in buf[..n].iter().enumerate() {
            yf = a_f * yf + s;
            yr = a_r * yr + s;
            v += alpha * (k * (yf - yr) - v);
            nv += alpha * (rng.next_normal(0.0, noise_w) - nv);
            let y = v + nv;
            while out.len() < level.len() && y >= level[out.len()] {
                let l = level[out.len()];
                out.push(Some(if i == 0 {
                    0.0
                } else {
                    ((i - 1) as f64 + (l - last) / (y - last)) * dt
                }));
            }
            if out.len() == level.len() {
                return Some(out);
            }
            last = y;
        }
        whole.then(|| {
            out.resize(level.len(), None);
            out
        })
    };
    let n_early = ((EARLY_NS / dt) as usize).min(n_full);
    (0..n_pe.len())
        .into_par_iter()
        .map_init(Vec::new, |buf, ie| {
            event(ie, n_early, buf)
                .or_else(|| event(ie, n_full, buf))
                .expect("whole waveform")
        })
        .collect()
}

/// Which code gives the stamps: the frozen function, or `early_scan`.
#[derive(Clone, Copy, Debug)]
enum Path {
    Frozen,
    Early,
}

fn chain(c: &Cfg, inh: &Value, noise_rms_mv: f64) -> TimingParams {
    TimingParams {
        scint_rise_ns: c.rise_ns,
        scint_decay_ns: c.decay[0].0,
        transit_sigma_ns: c.sptr_ns,
        sensor_rise_ns: c.sensor_rise_ns,
        sensor_fall_ns: f(inh, "sensor_fall_ns"),
        feedback_r_ohm: f(inh, "feedback_r_ohm"),
        bandwidth_mhz: f(inh, "bandwidth_mhz"),
        noise_rms_mv,
        le_threshold_mv: None,
        cfd_fraction: f(inh, "cfd_fraction"),
        dt_ns: f(inh, "dt_ns"),
    }
}

fn mixture(c: &Cfg) -> ArrivalMix {
    ArrivalMix::single(c.rise_ns)
        .and_then(|m| m.with_decay(c.decay.clone()))
        .expect("mixture")
}

/// The frozen scan: `[event][threshold]` stamps [ns] and the single-photoelectron amplitude [mV].
fn frozen_scan(
    c: &Cfg,
    inh: &Value,
    n: &[u64],
    tr: &OpticalTransit,
    noise_rms_mv: f64,
    seed: u64,
) -> (Vec<Vec<Option<f64>>>, f64) {
    let s = SensorArtifact {
        sensor_id: "ks6".into(),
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
                tau_fall_ns: f(inh, "sensor_fall_ns"),
            })
            .collect(),
    };
    let p = chain(c, inh, noise_rms_mv);
    let idx: Vec<usize> = (0..n.len()).collect();
    let av = AvalancheNoise::default();
    let thr = list(&inh["threshold_scan_spe"]);
    let r = run_timing_sensor_scan(&s, &idx, "ks6", &p, tr, &mixture(c), &av, &thr, seed);
    let r = r.expect("scan");
    (r.t_le_scan_ns, r.artifact.summary.single_pe_amplitude_mv)
}

/// Noise rms [mV] from its ratio to the single-photoelectron amplitude.
fn noise_mv(c: &Cfg, inh: &Value) -> f64 {
    c.noise_over_spe * frozen_scan(c, inh, &[1], &OpticalTransit::instant(), 0.0, 1).1
}

/// `[threshold][event]` leading-edge stamps [ns] and the mean photoelectron number, as `tm12_ctr`.
fn stamps(
    c: &Cfg,
    st: &State,
    events: usize,
    seed: u64,
    inh: &Value,
    path: Path,
) -> (Vec<Vec<f64>>, f64) {
    let thr = list(&inh["threshold_scan_spe"]);
    let mu_mm = f(inh, "mu_per_cm") / 10.0;
    let noise_mv = noise_mv(c, inh);
    let nslice = st.slices.len();
    let mut rng = Rng::new(mix64(seed, 0));
    let mut by_slice: Vec<Vec<(u64, f64)>> = vec![Vec::new(); nslice];
    let mut pe = 0.0;
    for _ in 0..events {
        let d = sample_depth_mm(rng.next_f64(), mu_mm, st.length_mm);
        let k = depth_slice(d, st.length_mm, nslice);
        let n = rng.next_poisson(f(inh, "energy_mev") * c.ly * st.slices[k].0 * c.pde);
        pe += n as f64;
        by_slice[k].push((n, flight_ns(d)));
    }
    let mut out = vec![Vec::new(); thr.len()];
    for (k, evs) in by_slice.iter().enumerate().filter(|(_, e)| !e.is_empty()) {
        let n: Vec<u64> = evs.iter().map(|e| e.0).collect();
        let (tr, sd) = (&st.slices[k].1, mix64(seed, k as u64 + 1));
        let r = match path {
            Path::Frozen => frozen_scan(c, inh, &n, &tr.dist, noise_mv, sd).0,
            Path::Early => early_scan(&n, &chain(c, inh, noise_mv), &mixture(c), tr, &thr, sd),
        };
        for (&(_, off), ts) in evs.iter().zip(&r) {
            for (o, t) in out.iter_mut().zip(ts) {
                if let Some(t) = t {
                    o.push(t + off);
                }
            }
        }
    }
    (out, pe / events as f64)
}

/// `[CTR FWHM ps, threshold spe, mean pe]`: threshold from an independent selection set.
fn evaluate(c: &Cfg, st: &State, events: usize, seed: u64, inh: &Value, path: Path) -> [f64; 3] {
    let ctr = |s: &[f64]| spread(s).map(|v| v.ctr_fwhm_ps);
    let kb = stamps(c, st, events, mix64(seed, 0x5E1E_C7ED), inh, path)
        .0
        .iter()
        .enumerate()
        .filter_map(|(i, s)| ctr(s).map(|v| (i, v)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .expect("no stamped events")
        .0;
    let (ev, pe) = stamps(c, st, events, seed, inh, path);
    let thr = list(&inh["threshold_scan_spe"])[kb];
    [ctr(&ev[kb]).expect("ctr"), thr, pe]
}

fn decay_of(cr: &Value) -> Vec<(f64, f64)> {
    list(&cr["tau_d_ns"])
        .into_iter()
        .zip(list(&cr["frac"]))
        .collect()
}

/// Nominal inputs of a point.
fn nominal(c: &Value, p: &Value) -> Cfg {
    let (cr, d) = (
        &c["crystals"][text(p, "geom")],
        &c["devices"][text(p, "device")],
    );
    Cfg {
        ly: f(cr, "ly_ph_per_mev"),
        pde: f(d, "pde"),
        sptr_ns: f(d, "sptr_fwhm_ps") / FWHM_PER_SIGMA * 1e-3,
        decay: decay_of(cr),
        rise_ns: f(cr, "tau_r_ps") * 1e-3,
        sensor_rise_ns: f(&c["nominal"], "sensor_rise_ns"),
        noise_over_spe: f(&c["nominal"], "noise_over_spe"),
    }
}

/// Quantile `q` of the triangular distribution on `[lo, hi]` with the given mode.
fn triangular(lo: f64, mode: f64, hi: f64, q: f64) -> f64 {
    if q < (mode - lo) / (hi - lo) {
        lo + (q * (hi - lo) * (mode - lo)).sqrt()
    } else {
        hi - ((1.0 - q) * (hi - lo) * (hi - mode)).sqrt()
    }
}

/// Name of the optical state in front of a device; thickness 0 is the full coverage.
fn state_name(active_mm: f64, thickness: f64, index: f64) -> String {
    if thickness == 0.0 {
        "full".into()
    } else {
        format!("a{active_mm:.0}_t{thickness:.2}_n{index:.2}")
    }
}

/// Draw `d` of a point: (inputs, optical state, model-discrepancy factor). Every layer has its own
/// stream, so points that share a layer see the same values in the same draw.
fn draw(c: &Value, p: &Value, d: u64, common: bool, specific: bool) -> (Cfg, String, f64) {
    let u = &c["uncertainty"];
    let (dev, geom) = (text(p, "device"), text(p, "geom"));
    let device = &c["devices"][dev];
    let seed = c["seed"].as_u64().expect("seed");
    let stream = |layer: &str| Rng::new(mix64(mix64(seed, tag(layer)), d));
    let rel =
        |rng: &mut Rng, v: &Value, k: &str| (1.0 + f(v, k) * rng.next_normal(0.0, 1.0)).max(1e-3);
    let uni = |rng: &mut Rng, v: &Value| {
        let r = list(v);
        r[0] + (r[1] - r[0]) * rng.next_f64()
    };
    let mut x = nominal(c, p);
    let mut window = "full".to_string();
    let mut ln_disc = 0.0;
    if common {
        let (a, mut r) = (&u["common"]["all_points"], stream("all_points"));
        x.ly *= uni(&mut r, &a["ly_factor"]) * rel(&mut r, a, "ly_rel_sigma");
        let lf2 = rel(&mut r, a, "pde_lf2_rel_sigma");
        if device["lf2"].as_bool().expect("lf2") {
            x.pde *= lf2;
        }
        x.sensor_rise_ns = uni(&mut r, &a["sensor_rise_ns"]);

        let (g, mut r) = (&u["common"]["same_crystal"], stream(geom));
        let lim = list(&g["rise_ps_triangular"]);
        x.rise_ns = triangular(lim[0], x.rise_ns * 1e3, lim[1], r.next_f64()) * 1e-3;
        for (t, s) in x.decay.iter_mut().zip(list(&g["decay_sigma_ns"])) {
            t.0 = (t.0 + s * r.next_normal(0.0, 1.0)).max(1.0);
        }
        let w = x.decay[0].1 + f(g, "frac_sigma") * r.next_normal(0.0, 1.0);
        x.decay[0].1 = w.clamp(0.01, 0.99);
        x.decay[1].1 = 1.0 - x.decay[0].1;
        // the light transfer enters only as a factor on the photon number
        x.ly *= rel(&mut r, g, "light_transfer_rel_sigma");
        ln_disc += f(g, "model_discrepancy_ln_sigma") * r.next_normal(0.0, 1.0);
    }
    if specific {
        let (s, mut r) = (
            &u["specific"]["same_device"],
            stream(&format!("device {dev}")),
        );
        let ps = f(s, "sptr_sigma_ps") * r.next_normal(0.0, 1.0);
        x.sptr_ns += ps / FWHM_PER_SIGMA * 1e-3;
        x.pde *= rel(&mut r, s, "pde_rel_sigma") * uni(&mut r, &device["pde_factor"]);
        x.noise_over_spe *= rel(&mut r, s, "noise_rel_sigma");
        let mut pick = |v: &Value| {
            let l = list(v);
            l[((r.next_f64() * l.len() as f64) as usize).min(l.len() - 1)]
        };
        let o = &c["optics"];
        let (t, n) = (pick(&o["window_thickness_mm"]), pick(&o["window_index"]));
        window = state_name(list(&device["active_mm"])[0], t, n);
        let mut r = stream(text(p, "id"));
        ln_disc +=
            f(&u["specific"]["point"], "model_discrepancy_ln_sigma") * r.next_normal(0.0, 1.0);
    }
    x.pde = x.pde.min(1.0);
    (x, window, ln_disc.exp())
}

/// Linear-interpolation quantile of a sample.
fn pct(v: &[f64], q: f64) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    let pos = q * (s.len() - 1) as f64;
    let (lo, hi) = (pos.floor() as usize, pos.ceil() as usize);
    s[lo] + (s[hi] - s[lo]) * (pos - lo as f64)
}

fn interval(v: &[f64], a: f64) -> [f64; 2] {
    [pct(v, a), pct(v, 1.0 - a)]
}

/// The frozen sources must give the recorded TM.12 `published` CTR of all KS.1 points exactly.
fn check() {
    let k1 = read("validation/ks1/criteria_ks1.json");
    let rec = read("validation/tm12/runs_tm12.json");
    let inh = load_inherited("");
    let events = rec["events_ks1"].as_u64().expect("events") as usize;
    for (ip, p) in k1["points"].as_array().expect("points").iter().enumerate() {
        let (id, geom) = (text(p, "id"), text(p, "geom"));
        let len = 2.0 * list(&k1["geometry"][geom]["half_sizes_mm"])[2];
        let st = state(&read(&format!("target/ks6/check_{geom}.json")), len);
        let cr = &k1["crystals"][text(p, "crystal")];
        let c = Cfg {
            ly: f(cr, "ly_ph_per_mev"),
            pde: f(p, "pde"),
            sptr_ns: f(p, "sptr_fwhm_ps") / FWHM_PER_SIGMA * 1e-3,
            decay: decay_of(cr),
            rise_ns: f(cr, "tau_r_ps") * 1e-3,
            sensor_rise_ns: f(&k1["nominal"], "sensor_rise_ns"),
            noise_over_spe: f(&rec, "noise_over_spe"),
        };
        let seed = mix64(k1["seed"].as_u64().expect("seed"), ip as u64 + 1);
        let want = &rec["ks1"][id]["published"];
        let want = ["ctr_ps", "thr_spe", "mean_pe"].map(|k| f(want, k));
        for path in [Path::Frozen, Path::Early] {
            // `early_scan` handles two decay components only
            if matches!(path, Path::Frozen) || c.decay.len() == 2 {
                let got = evaluate(&c, &st, events, seed, &inh, path);
                assert_eq!(got, want, "{id} {path:?}");
            }
        }
        println!("{id}: identical to TM.12");
    }
}

fn all_points(c: &Value) -> Vec<Value> {
    ["points", "secondary_not_a_criterion"]
        .iter()
        .flat_map(|k| c[*k].as_array().expect("points").clone())
        .collect()
}

/// Whether a kept result was computed from these criteria and inherited constants.
fn same_inputs(v: &Value, c: &Value, inh: &Value) -> bool {
    v["criteria"] == *c && v["inherited"] == *inh
}

fn n_draws(c: &Value, set: &str) -> usize {
    let k = if set == "all" {
        "n_draws"
    } else {
        "n_draws_split"
    };
    c["uncertainty"][k].as_u64().expect("draws") as usize
}

/// A kept result of a point, or an empty one.
fn load_part(id: &str, c: &Value, inh: &Value) -> Value {
    let path = format!("target/ks6/part_{id}.json");
    if !std::path::Path::new(&path).exists() {
        return json!({"criteria": c, "inherited": inh});
    }
    let v = read(&path);
    assert!(
        same_inputs(&v, c, inh),
        "{path}: other inputs, move it away"
    );
    v
}

/// Light tables of a crystal in one optical state.
fn optics(c: &Value, geom: &str, name: &str) -> State {
    let len = 2.0 * list(&c["crystals"][geom]["half_sizes_mm"])[2];
    let v = read(&format!("target/ks6/optics_{geom}_{name}.json"));
    state(&v, len)
}

/// Every optical state the draws of a point can pick.
fn states_of(c: &Value, p: &Value) -> HashMap<String, State> {
    let geom = text(p, "geom");
    let active = list(&c["devices"][text(p, "device")]["active_mm"])[0];
    let mut states = HashMap::new();
    for t in list(&c["optics"]["window_thickness_mm"]) {
        for n in list(&c["optics"]["window_index"]) {
            states
                .entry(state_name(active, t, n))
                .or_insert_with_key(|name| optics(c, geom, name));
        }
    }
    states
}

/// CTR [ps] of draw `d` of a point in one ensemble.
fn draw_ctr(
    c: &Value,
    p: &Value,
    states: &HashMap<String, State>,
    (set, common, specific): (&str, bool, bool),
    d: usize,
    inh: &Value,
    path: Path,
) -> f64 {
    let (x, w, disc) = draw(c, p, d as u64, common, specific);
    let seed = c["seed"].as_u64().expect("seed");
    let id = text(p, "id");
    let sd = mix64(mix64(seed, tag(&format!("{set} {id}"))), d as u64);
    let events = c["uncertainty"]["events_per_draw"]
        .as_u64()
        .expect("events");
    evaluate(&x, &states[&w], events as usize, sd, inh, path)[0] * disc
}

/// Recomputes the first and last kept draw of every ensemble with the frozen function and the
/// first twelve with `early_scan`: all must equal the kept numbers exactly.
fn audit() {
    let c = read(CRITERIA);
    let inh = load_inherited("");
    let mut n = [0, 0];
    for p in c["points"].as_array().expect("points") {
        let id = text(p, "id");
        let part = load_part(id, &c, &inh);
        let states = states_of(&c, p);
        for ens in SETS {
            let kept = part[ens.0]
                .as_array()
                .map_or(vec![], |_| list(&part[ens.0]));
            if kept.is_empty() {
                continue;
            }
            for d in [0, kept.len() - 1] {
                let got = draw_ctr(&c, p, &states, ens, d, &inh, Path::Frozen);
                assert_eq!(got, kept[d], "{id} {} {d} frozen", ens.0);
                n[0] += 1;
            }
            for (d, &k) in kept.iter().enumerate().take(12) {
                let got = draw_ctr(&c, p, &states, ens, d, &inh, Path::Early);
                assert_eq!(got, k, "{id} {} {d} early", ens.0);
                n[1] += 1;
            }
        }
        println!("{id}: kept draws identical");
    }
    println!("audit: {} draws with the frozen code, {} early", n[0], n[1]);
}

/// Every centre first, then each ensemble for the ten criterion points. The secondary points have
/// an unknown PDE: centre only.
fn run() {
    let t0 = std::time::Instant::now();
    let c = read(CRITERIA);
    let inh = load_inherited("");
    let count = |k: &str| c["uncertainty"][k].as_u64().expect("count") as usize;
    let seed = c["seed"].as_u64().expect("seed");
    let save = |id: &str, v: &Value| write(&format!("target/ks6/part_{id}.json"), v);
    for p in all_points(&c) {
        let id = text(&p, "id");
        let mut part = load_part(id, &c, &inh);
        if part["centre"].is_null() {
            // same seed at every point: points differ by their inputs, not by the noise
            let st = optics(&c, text(&p, "geom"), "full");
            let r = evaluate(
                &nominal(&c, &p),
                &st,
                count("events_centre"),
                seed,
                &inh,
                Path::Frozen,
            );
            part["centre"] = json!(r);
            save(id, &part);
            println!("{id}: centre {r:.2?}");
        }
    }
    for ens in SETS {
        let set = ens.0;
        let total = n_draws(&c, set);
        for p in c["points"].as_array().expect("points") {
            let id = text(p, "id");
            let mut part = load_part(id, &c, &inh);
            let mut v = part[set].as_array().map_or(vec![], |_| list(&part[set]));
            if v.len() == total {
                continue;
            }
            let states = states_of(&c, p);
            while v.len() < total {
                if t0.elapsed().as_secs() > BUDGET_S {
                    println!("{id}: {} of {total} draws of '{set}', run again", v.len());
                    return;
                }
                let block: Vec<f64> = (v.len()..(v.len() + BLOCK).min(total))
                    .into_par_iter()
                    .map(|d| draw_ctr(&c, p, &states, ens, d, &inh, Path::Early))
                    .collect();
                v.extend(block);
                part[set] = json!(v);
                save(id, &part);
            }
            println!("{id} {set}: p68 {:.1?}", interval(&v, 0.16));
        }
    }
    println!("complete");
}

fn git(args: &[&str]) -> String {
    let o = std::process::Command::new("git")
        .args(args)
        .output()
        .expect("git");
    assert!(o.status.success(), "git {args:?} failed");
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn half_width(v: &[f64], centre: f64) -> f64 {
    let p = interval(v, 0.16);
    0.5 * (p[1] - p[0]) / centre
}

fn merge() {
    assert!(
        !std::path::Path::new(FORECAST).exists(),
        "{FORECAST} is locked"
    );
    let c = read(CRITERIA);
    let inh = load_inherited("");
    // the model sources and its inputs must be the frozen ones, committed and unmodified
    for k in ["src_trees", "blobs"] {
        for (path, id) in c["model"][k].as_object().expect("model") {
            assert_eq!(git(&["rev-parse", &format!("HEAD:{path}")]), *id, "{path}");
            assert_eq!(git(&["status", "--porcelain", "--", path]), "", "{path}");
        }
    }
    let mut rows: HashMap<String, (f64, Vec<f64>)> = HashMap::new();
    let mut out = Vec::new();
    let mut secondary = Vec::new();
    for p in all_points(&c) {
        let id = text(&p, "id");
        let v = load_part(id, &c, &inh);
        let centre = list(&v["centre"]);
        let mut o = json!({"id": id, "device": p["device"],
            "sipm": c["devices"][text(&p, "device")]["name"], "geom": p["geom"],
            "ctr_fwhm_ps_centre": centre[0], "best_threshold_spe_centre": centre[1],
            "mean_pe_centre": centre[2]});
        if let Some(s) = p.get("status") {
            o["status"] = s.clone();
            o["intervals"] = json!("ÖLÇÜLMEDİ");
            secondary.push(o);
            continue;
        }
        let set = |k: &str| {
            let s = list(&v[k]);
            assert_eq!(s.len(), n_draws(&c, k), "{id}: incomplete");
            s
        };
        let (all, common, specific) = (set("all"), set("common"), set("specific"));
        let part = |s: &[f64]| {
            json!({"p68": interval(s, 0.16), "p95": interval(s, 0.025),
            "p68_half_width_over_centre": half_width(s, centre[0])})
        };
        for (k, x) in [
            ("p68", json!(interval(&all, 0.16))),
            ("p95", json!(interval(&all, 0.025))),
            ("median_of_draws", json!(pct(&all, 0.5))),
            (
                "p68_half_width_over_centre",
                json!(half_width(&all, centre[0])),
            ),
            ("common_only", part(&common)),
            ("specific_only", part(&specific)),
        ] {
            o[k] = x;
        }
        rows.insert(id.to_string(), (centre[0], all));
        out.push(o);
    }
    let mut order: Vec<&Value> = out.iter().collect();
    order.sort_by(|a, b| f(a, "ctr_fwhm_ps_centre").total_cmp(&f(b, "ctr_fwhm_ps_centre")));
    let order: Vec<&Value> = order.iter().map(|p| &p["id"]).collect();
    let ratios: Vec<Value> = ["A", "B", "C", "D", "E"]
        .iter()
        .map(|d| {
            let (s, l) = (&rows[&format!("{d}3")], &rows[&format!("{d}20")]);
            // draw i of both points shares the device and the all-point layers
            let r: Vec<f64> = l.1.iter().zip(&s.1).map(|(a, b)| a / b).collect();
            json!({"device": d, "ratio_20mm_over_3mm_centre": l.0 / s.0,
                "p68": interval(&r, 0.16), "p95": interval(&r, 0.025)})
        })
        .collect();
    let sealed = "MÜHÜR AÇILMADI";
    let v = json!({"task": "KS.6", "step": c["step"], "status": sealed,
        "comparison": "YAPILMADI", "K1": sealed, "K2": sealed, "K3": sealed, "K4": sealed,
        "reference": c["reference"], "sealed_answer_sha256": c["sealed_answer_sha256"],
        "blind_note": c["blind_note"], "model": c["model"],
        "run_head": git(&["rev-parse", "HEAD"]), "inherited": inh, "seed": c["seed"],
        "evaluator_note": "Merkezler ve çekilişlerin bir bölümü donmuş run_timing_sensor_scan ile, kalan çekilişler dalga biçimini son eşik geçişinde kesen early_scan ile koştu; ikisi örneklenen çekilişlerde bit düzeyinde aynı (ks6_ctr audit).",
        "criteria_file": CRITERIA, "split_note": c["uncertainty"]["notes"]["split"],
        "ctr_predictions": out, "ratio_predictions": ratios,
        "predicted_order_fast_to_slow": order, "secondary_not_a_criterion": secondary});
    write(FORECAST, &v);
    println!("{FORECAST} written");
}

/// The inherited constants with lower thresholds added to the scan.
fn with_lower_thresholds(inh: &Value, extra: &[f64]) -> Value {
    let mut thr = extra.to_vec();
    thr.extend(list(&inh["threshold_scan_spe"]));
    assert!(thr.windows(2).all(|w| w[0] < w[1]), "ascending thresholds");
    let mut out = inh.clone();
    out["threshold_scan_spe"] = json!(thr);
    out
}

/// Fraction of traces without light that cross each threshold within the window (TM.13 rule).
fn false_triggers(c: &Cfg, inh: &Value, rule: &Value) -> Vec<f64> {
    let mut n = vec![0u64; f(rule, "events") as usize + 1];
    n[0] = 1; // sets the single-photoelectron amplitude, not counted
    let tr = OpticalTransit::instant();
    let t = frozen_scan(c, inh, &n, &tr, noise_mv(c, inh), 0xFA15E).0;
    let within = f(rule, "window_ns");
    (0..list(&inh["threshold_scan_spe"]).len())
        .map(|k| {
            let hits = t[1..].iter().filter(|e| e[k].is_some_and(|t| t < within));
            hits.count() as f64 / (n.len() - 1) as f64
        })
        .collect()
}

/// Index of the smallest value among the allowed ones.
fn best(v: &[Option<f64>], ok: impl Fn(usize) -> bool) -> usize {
    v.iter()
        .enumerate()
        .filter_map(|(i, x)| x.filter(|_| ok(i)).map(|x| (i, x)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .expect("no selectable threshold")
        .0
}

/// Inputs whose range is not centred on the nominal value.
const ONE_SIDED: [&str; 5] = [
    "light_yield",
    "pde_factor",
    "sensor_rise",
    "crystal_rise",
    "window",
];

/// The nominal inputs with the named one-sided inputs moved to the median of their draws.
fn shifted(c: &Value, p: &Value, which: &[&str]) -> (Cfg, String) {
    let a = &c["uncertainty"]["common"]["all_points"];
    let device = &c["devices"][text(p, "device")];
    let mid = |v: &Value| 0.5 * (list(v)[0] + list(v)[1]);
    let (mut x, mut window) = (nominal(c, p), "full".to_string());
    for k in which {
        match *k {
            "light_yield" => x.ly *= mid(&a["ly_factor"]),
            "pde_factor" => x.pde *= mid(&device["pde_factor"]),
            "sensor_rise" => x.sensor_rise_ns = mid(&a["sensor_rise_ns"]),
            "crystal_rise" => {
                let l = list(&c["uncertainty"]["common"]["same_crystal"]["rise_ps_triangular"]);
                x.rise_ns = triangular(l[0], x.rise_ns * 1e3, l[1], 0.5) * 1e-3;
            }
            "window" => {
                let middle = |k: &str| {
                    let l = list(&c["optics"][k]);
                    l[l.len() / 2]
                };
                let (t, n) = (middle("window_thickness_mm"), middle("window_index"));
                window = state_name(list(&device["active_mm"])[0], t, n);
            }
            _ => panic!("unknown input {k}"),
        }
    }
    (x, window)
}

/// Two limits of the locked forecast, measured afterwards at the centres. Not a criterion and not
/// a new forecast; the locked centre must come out again exactly.
fn limits() {
    let c = read(CRITERIA);
    let forecast = read(FORECAST);
    let inh = load_inherited("");
    let t13 = read(TM13_CRITERIA);
    let rule = &t13["false_trigger"];
    let low = with_lower_thresholds(&inh, &list(&t13["threshold_scan_extra_spe"]));
    let thr = list(&low["threshold_scan_spe"]);
    let lowest_locked = list(&inh["threshold_scan_spe"])[0];
    let events = f(&c["uncertainty"], "events_centre") as usize;
    let seed = c["seed"].as_u64().expect("seed");
    let points = c["points"].as_array().expect("points");
    // noise and sensor pulse are the same at every centre
    let false_frac = false_triggers(&nominal(&c, &points[0]), &low, rule);
    let mut out = Vec::new();
    for (p, locked) in points
        .iter()
        .zip(forecast["ctr_predictions"].as_array().expect("points"))
    {
        let id = text(p, "id");
        assert_eq!(locked["id"], *id);
        let centre = f(locked, "ctr_fwhm_ps_centre");
        let x = nominal(&c, p);
        let st = optics(&c, text(p, "geom"), "full");
        let ctr = |sd: u64| -> Vec<Option<f64>> {
            let t = stamps(&x, &st, events, sd, &low, Path::Early).0;
            t.iter().map(|s| spread(s).map(|v| v.ctr_fwhm_ps)).collect()
        };
        let (sel, ev) = (ctr(mix64(seed, 0x5E1E_C7ED)), ctr(seed));
        let old = best(&sel, |i| thr[i] >= lowest_locked);
        assert_eq!(ev[old], Some(centre), "{id}: locked centre");
        assert_eq!(thr[old], f(locked, "best_threshold_spe_centre"), "{id}");
        let new = best(&sel, |i| false_frac[i] <= f(rule, "max_fraction"));
        let shift = |which: &[&str]| {
            let (x, w) = shifted(&c, p, which);
            let st = optics(&c, text(p, "geom"), &w);
            evaluate(&x, &st, events, seed, &inh, Path::Early)[0] / centre - 1.0
        };
        let mut s = json!({"all_five": shift(&ONE_SIDED)});
        for k in ONE_SIDED {
            s[k] = json!(shift(&[k]));
        }
        println!("{id}: {:?} @ {} spe; {s}", ev[new], thr[new]);
        out.push(
            json!({"id": id, "locked_centre_ps": centre, "locked_threshold_spe": thr[old],
            "best_threshold_spe": thr[new], "ctr_ps": ev[new], "ctr_by_threshold_ps": ev,
            "median_of_draws_over_centre_minus_1": f(locked, "median_of_draws") / centre - 1.0,
            "centre_shift_with_input_at_its_draw_median": s}),
        );
    }
    let v = json!({"task": "DZ.KS.6",
        "status": "KİLİT SONRASI TANI: öngörü, aralık ve ölçüt değişmedi; hiçbir ölçüte girmez. MÜHÜR AÇILMADI",
        "events": events, "seed": seed, "thresholds_spe": thr, "false_trigger_rule": rule,
        "false_trigger_fraction": false_frac, "points": out});
    write(LIMITS, &v);
    println!("{LIMITS} written");
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("check") => check(),
        Some("run") => run(),
        Some("audit") => audit(),
        Some("merge") => merge(),
        Some("limits") => limits(),
        _ => {
            eprintln!("usage: ks6_ctr check|run|audit|merge|limits");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../");

    fn criteria() -> Value {
        read(&format!("{ROOT}{CRITERIA}"))
    }

    fn point(c: &Value, id: &str) -> Value {
        let all = all_points(c);
        all.into_iter().find(|p| p["id"] == id).expect("point")
    }

    #[test]
    fn no_layer_drawn_gives_the_nominal_inputs() {
        let c = criteria();
        for p in all_points(&c) {
            let (x, w, disc) = draw(&c, &p, 7, false, false);
            assert_eq!((x, w.as_str(), disc), (nominal(&c, &p), "full", 1.0));
        }
    }

    #[test]
    fn nominal_inputs_are_the_task_values() {
        let c = criteria();
        let n = |id: &str| nominal(&c, &point(&c, id));
        let (c3, d20) = (n("C3"), n("D20"));
        assert!((c3.pde - 0.6 * 0.894).abs() < 1e-12 && (d20.pde - 0.6 * 0.703).abs() < 1e-12);
        assert!((d20.sptr_ns * FWHM_PER_SIGMA - 0.0419).abs() < 1e-12);
        assert_eq!(c3.decay, vec![(31.0, 0.524), (55.0, 0.476)]);
        assert_eq!(d20.decay, vec![(24.0, 0.224), (47.0, 0.776)]);
        assert_eq!((c3.rise_ns, d20.rise_ns), (0.027, 0.035));
        assert!((c3.noise_over_spe - 4.0 / 130.0).abs() < 1e-12);
    }

    /// Shared layers are shared by the right points and by no others; ranges hold.
    #[test]
    fn layers_are_shared_as_documented() {
        let c = criteria();
        let p = |id: &str| point(&c, id);
        for d in 0..300 {
            let com = |id: &str| draw(&c, &p(id), d, true, false);
            let spe = |id: &str| draw(&c, &p(id), d, false, true);
            let (a3, b3, a20) = (com("A3"), com("B3"), com("A20"));
            assert_eq!((a3.0.rise_ns, a3.2), (b3.0.rise_ns, b3.2));
            assert_eq!(a3.0.ly, b3.0.ly);
            assert_eq!(a3.0.sensor_rise_ns, a20.0.sensor_rise_ns);
            assert_eq!(a3.0.pde, a20.0.pde);
            assert_ne!(a3.0.rise_ns, a20.0.rise_ns);
            assert!((0.004..=0.085).contains(&a3.0.rise_ns));
            assert!((0.1..=0.5).contains(&a3.0.sensor_rise_ns));
            assert!((a3.0.decay[0].1 + a3.0.decay[1].1 - 1.0).abs() < 1e-12);
            assert_eq!(com("E3").0.pde, 0.59);
            let (a3, b3, a20) = (spe("A3"), spe("B3"), spe("A20"));
            assert_eq!((&a3.0.sptr_ns, &a3.1), (&a20.0.sptr_ns, &a20.1));
            assert_ne!(a3.0.sptr_ns, b3.0.sptr_ns);
            assert_ne!(a3.2, a20.2);
        }
    }

    /// Same stamps from the short and the frozen code, also when the early window is not enough.
    #[test]
    fn early_scan_is_bit_identical_to_the_frozen_scan() {
        let (c, inh) = (criteria(), load_inherited(ROOT));
        let h: Vec<(f64, f64)> = (0..400)
            .map(|i| ((i as f64 + 0.5) * 1e-3, 400.0 - i as f64))
            .collect();
        let st = State {
            slices: vec![(0.6, Transit::new(&h)), (0.5, Transit::new(&h))],
            length_mm: 3.0,
        };
        let p = point(&c, "D3");
        for (d, light) in [(1, 1.0), (2, 1.0), (3, 0.05), (4, 0.01)] {
            let mut x = draw(&c, &p, d, true, true).0;
            x.ly *= light;
            let a = stamps(&x, &st, 60, d, &inh, Path::Frozen);
            let b = stamps(&x, &st, 60, d, &inh, Path::Early);
            assert_eq!(a, b, "light x{light}");
            assert_eq!(a.0[0].len(), 60);
            // weak light does not reach the top threshold in every event: whole waveform needed
            assert_eq!(a.0.last().expect("thr").len() < 60, light < 0.1);
        }
    }

    /// Lower thresholds only add rows: the stamps of the locked thresholds stay the same, so the
    /// extended scan can be compared with the locked centre.
    #[test]
    fn lower_thresholds_leave_the_locked_ones_unchanged() {
        let (c, inh) = (criteria(), load_inherited(ROOT));
        let t13 = read(&format!("{ROOT}{TM13_CRITERIA}"));
        let extra = list(&t13["threshold_scan_extra_spe"]);
        let low = with_lower_thresholds(&inh, &extra);
        let h = [(0.005, 2.0), (0.015, 1.0)];
        let st = State {
            slices: vec![(0.6, Transit::new(&h))],
            length_mm: 3.0,
        };
        let x = nominal(&c, &point(&c, "C3"));
        for path in [Path::Frozen, Path::Early] {
            let a = stamps(&x, &st, 40, 5, &inh, path).0;
            let b = stamps(&x, &st, 40, 5, &low, path).0;
            assert_eq!(a[..], b[extra.len()..], "{path:?}");
        }
        // pure noise: a threshold near the noise is refused, the lowest locked one is not
        let r = false_triggers(&x, &low, &t13["false_trigger"]);
        let limit = f(&t13["false_trigger"], "max_fraction");
        assert!(r[0] > limit && r[extra.len()] <= limit);
        assert!(r.windows(2).all(|w| w[0] >= w[1]));
        let v = [Some(1.0), None, Some(3.0), Some(2.0)];
        assert_eq!((best(&v, |_| true), best(&v, |i| i > 0)), (0, 3));
    }

    /// `shifted` moves the one-sided inputs to the medians of what `draw` gives, and no others.
    #[test]
    fn shifted_inputs_are_the_medians_of_the_draws() {
        let c = criteria();
        for (id, active) in [("A3", 3), ("E3", 4), ("D20", 3)] {
            let p = point(&c, id);
            let n = nominal(&c, &p);
            assert_eq!(shifted(&c, &p, &[]), (n.clone(), "full".into()));
            let (x, w) = shifted(&c, &p, &ONE_SIDED);
            assert_eq!(w, format!("a{active}_t0.10_n1.52"));
            assert_eq!((x.sptr_ns, x.noise_over_spe), (n.sptr_ns, n.noise_over_spe));
            assert_eq!(x.decay, n.decay);
            let draws: Vec<Cfg> = (0..4000).map(|d| draw(&c, &p, d, true, true).0).collect();
            let get: [fn(&Cfg) -> f64; 4] =
                [|x| x.ly, |x| x.pde, |x| x.rise_ns, |x| x.sensor_rise_ns];
            for (k, g) in get.iter().enumerate() {
                let m = pct(&draws.iter().map(g).collect::<Vec<_>>(), 0.5);
                assert!((m / g(&x) - 1.0).abs() < 0.03, "{id} {k}: {m} {}", g(&x));
            }
        }
    }

    #[test]
    fn triangular_quantiles_match_the_distribution() {
        let q = |x| triangular(4.0, 27.0, 85.0, x);
        assert_eq!((q(0.0), q(1.0)), (4.0, 85.0));
        assert!((q(23.0 / 81.0) - 27.0).abs() < 1e-9);
        let n = 100_000;
        let mean = (0..n).map(|i| q((i as f64 + 0.5) / n as f64)).sum::<f64>() / n as f64;
        assert!((mean - (4.0 + 27.0 + 85.0) / 3.0).abs() < 1e-3);
    }

    #[test]
    fn kept_results_of_other_inputs_are_refused() {
        let (c, inh) = (criteria(), load_inherited(ROOT));
        let v = json!({"criteria": c, "inherited": inh});
        assert!(same_inputs(&v, &c, &inh));
        let mut other = inh.clone();
        other["bandwidth_mhz"] = json!(4000.0);
        assert!(!same_inputs(&v, &c, &other));
        assert!(!same_inputs(&json!({"criteria": c}), &c, &inh));
    }

    /// The locked forecast is internally consistent and holds no comparison.
    #[test]
    fn locked_forecast_is_consistent() {
        let (c, d) = (criteria(), read(&format!("{ROOT}{FORECAST}")));
        assert_eq!(d["sealed_answer_sha256"], c["sealed_answer_sha256"]);
        for k in ["status", "K1", "K2", "K3", "K4"] {
            assert_eq!(d[k], "MÜHÜR AÇILMADI");
        }
        assert_eq!(d["inherited"], load_inherited(ROOT));
        let p = d["ctr_predictions"].as_array().expect("points");
        assert_eq!(p.len(), 10);
        for o in p {
            let (a, b, m) = (list(&o["p68"]), list(&o["p95"]), f(o, "median_of_draws"));
            assert!(b[0] <= a[0] && a[0] <= m && m <= a[1] && a[1] <= b[1]);
            let h = 0.5 * (a[1] - a[0]) / f(o, "ctr_fwhm_ps_centre");
            assert!((h - f(o, "p68_half_width_over_centre")).abs() < 1e-12);
        }
    }
}
