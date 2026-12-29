//! TM.15 / TM.16 (POST-HOC): runs the twelve candidates locked in
//! `validation/tm15/criteria_tm15.json` in their registered order (1..12). Model library sources
//! (`crates/df-optics/src`, `crates/df-engine-lod0/src`) are unchanged.
//!
//! Selection uses KS.1 + KS.4 only (never reads the KS.6 measurement); audit uses KS.6 only
//! (never changes the selection). Batch execution (`--batch 1..4`) runs three candidates at a
//! time so results can be reviewed every three candidates as required by `GOREV_TM15.md`.
//!
//!   cargo run --release -p df-optics --example tm12_lce
//!   cargo run --release -p df-optics --example ks6_lce
//!   cargo run --release -p df-optics --example tm15_lce
//!   cargo run --release -p df-engine-lod0 --example tm15_ctr -- check
//!   cargo run --release -p df-engine-lod0 --example tm15_ctr -- select [--batch 1|2|3|4]
//!   cargo run --release -p df-engine-lod0 --example tm15_ctr -- audit  [--batch 1|2|3|4]
//!   cargo run --release -p df-engine-lod0 --example tm15_ctr -- fig17
use df_core::Rng;
use df_engine_lod0::doi::{depth_slice, flight_ns, mean_depth_mm, sample_depth_mm};
use df_engine_lod0::timing::{
    run_timing_sensor_scan, spread, ArrivalMix, AvalancheNoise, OpticalTransit, TimingParams,
};
use df_engine_lod0::{SensorArtifact, SensorPulseEvent};
use rayon::prelude::*;
use serde_json::{json, Map, Value};
use std::f64::consts::PI;
use std::path::Path;

const FWHM_PER_SIGMA: f64 = 2.354_820_045;
/// Charge of one avalanche [pC] at gain 1e6; cancels, thresholds and noise are relative to it.
const Q_PC: f64 = 1e6 * 1.602e-19 * 1e12;
const CRITERIA: &str = "validation/tm15/criteria_tm15.json";
const CHECKS: &str = "validation/tm15/checks_tm15.json";
const SELECTION: &str = "validation/tm15/selection_tm15.json";
const RESULTS: &str = "validation/tm15/results_tm15.json";
const PROPOSAL: &str = "validation/tm15/oneri_tm15.json";
const FIG17_OUT: &str = "validation/tm15/fig17_scan_tm15.json";

/// Gundacker 2020 (primary, Sect. 3.5 & 4.2): 7 prompt photons (390-750 nm), weighted PDE 0.42,
/// and 30% extra Gaussian amplitude fluctuation on top of Poisson.
const CHERENKOV_PHOTONS: f64 = 7.0;
const CHERENKOV_PDE: f64 = 0.42;
const CHERENKOV_REL_SD: f64 = 0.30;

/// Broadcom NUV-MT 40 um direct CT interpolated to 15.5 V OV (Avgitas 2026 primary, Sect. 5.4).
const CT_NUV_MT_15V5: f64 = 0.265 + (15.5 - 12.0) / 4.0 * (0.348 - 0.265);

/// All twelve candidates in the exact `order` recorded in `validation/tm15/criteria_tm15.json`.
const CANDIDATES: [&str; 12] = [
    "lyso_two_rise",
    "cherenkov_fluct30",
    "resin_index_p7",
    "chain_ks1_20gs",
    "sum_verified_primary",
    "wrap_airgap_s005",
    "wrap_realsurface_davis",
    "bulk_attenuation_vdl",
    "sipm_window_ks1_bracket",
    "angular_fresnel_si",
    "combo_airgap_crosstalk_verified",
    "combo_airgap_crosstalk_high_vov",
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
    if let Some(parent) = Path::new(p).parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).expect("mkdir");
    }
    std::fs::write(p, serde_json::to_string_pretty(v).expect("json") + "\n")
        .unwrap_or_else(|e| panic!("{p}: {e}"));
}

/// splitmix64 finalizer over two words (matches TM.10 / TM.14).
fn mix64(a: u64, b: u64) -> u64 {
    let mut z = a
        .wrapping_add(b.wrapping_mul(0x9E37_79B9_7F4A_7C15))
        .wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

type Hist = Vec<(f64, f64)>;

#[derive(Clone)]
struct State {
    slices: Vec<(f64, Hist)>,
    length_mm: f64,
}

fn state(path: &str, length_mm: f64) -> State {
    let v = read(path);
    let pair = |b: &Value| (b[0].as_f64().expect("t"), b[1].as_f64().expect("count"));
    let slices = v["slices"]
        .as_array()
        .expect("slices")
        .iter()
        .map(|s| {
            let h = s["transit_hist"].as_array().expect("hist");
            (f(s, "lce"), h.iter().map(pair).collect())
        })
        .collect();
    State { slices, length_mm }
}

/// Local empirical optical-transit sampler matching `OpticalTransit::from_hist` / `sample`.
#[derive(Clone)]
struct LocalTransit {
    centers_ns: Vec<f64>,
    cdf: Vec<f64>,
    width_ns: f64,
}

impl LocalTransit {
    fn from_hist(hist: &[(f64, f64)]) -> Self {
        if hist.is_empty() {
            return Self {
                centers_ns: Vec::new(),
                cdf: Vec::new(),
                width_ns: 0.0,
            };
        }
        assert!(hist.len() >= 2, "histogram needs >= 2 bins");
        let width_ns = hist[1].0 - hist[0].0;
        let centers_ns: Vec<f64> = hist.iter().map(|h| h.0).collect();
        let mut cum = Vec::with_capacity(hist.len());
        let mut acc = 0.0;
        for h in hist {
            acc += h.1;
            cum.push(acc);
        }
        assert!(acc > 0.0, "empty transit histogram");
        let cdf = cum.iter().map(|c| (c / acc).min(1.0)).collect();
        Self {
            centers_ns,
            cdf,
            width_ns,
        }
    }

    fn max_ns(&self) -> f64 {
        self.centers_ns
            .last()
            .map_or(0.0, |c| c + 0.5 * self.width_ns)
    }

    fn sample(&self, rng: &mut Rng) -> f64 {
        if self.cdf.is_empty() {
            return 0.0;
        }
        let u = rng.next_f64();
        let i = self
            .cdf
            .partition_point(|&c| c <= u)
            .min(self.cdf.len() - 1);
        (self.centers_ns[i] - 0.5 * self.width_ns + rng.next_f64() * self.width_ns).max(0.0)
    }
}

/// Exact replica of `df_engine_lod0::timing::Chain` for candidates that need per-event prompt
/// fluctuation (`cherenkov_fluct30`) or 20 GS/s post-filter decimation (`chain_ks1_20gs`).
struct LocalChain {
    dt: f64,
    n: usize,
    a_f: f64,
    a_r: f64,
    norm: f64,
    alpha: f64,
    r_ohm: f64,
    noise_w_mv: f64,
}

impl LocalChain {
    fn new(p: &TimingParams, horizon_ns: f64) -> Self {
        let dt = p.dt_ns.max(1e-4);
        let mut tf = p.sensor_fall_ns.max(1e-3);
        let tr = p.sensor_rise_ns.max(1e-3);
        if (tf - tr).abs() < 1e-6 * tf {
            tf *= 1.0 + 1e-4;
        }
        let tau_e = 1e3 / (2.0 * PI * p.bandwidth_mhz.max(0.5));
        let alpha = dt / (tau_e + dt);
        Self {
            dt,
            n: (horizon_ns / dt).ceil() as usize + 1,
            a_f: (-dt / tf).exp(),
            a_r: (-dt / tr).exp(),
            norm: 1.0 / (tf - tr),
            alpha,
            r_ohm: p.feedback_r_ohm,
            noise_w_mv: p.noise_rms_mv * ((2.0 - alpha) / alpha).sqrt(),
        }
    }

    fn waveform(&self, times: &[f64], q_c: f64, rng: Option<&mut Rng>, buf: &mut Vec<f64>) {
        buf.clear();
        buf.resize(self.n, 0.0);
        for &t in times {
            let x = t / self.dt;
            if x < 0.0 || x >= (self.n - 1) as f64 {
                continue;
            }
            let i = x as usize;
            let w = x - i as f64;
            buf[i] += 1.0 - w;
            buf[i + 1] += w;
        }
        let k = q_c * self.norm * 1e9 * self.r_ohm * 1e3;
        let (mut yf, mut yr, mut v, mut nv) = (0.0, 0.0, 0.0, 0.0);
        let mut rng = rng;
        for s in buf.iter_mut() {
            yf = self.a_f * yf + *s;
            yr = self.a_r * yr + *s;
            v += self.alpha * (k * (yf - yr) - v);
            if let Some(r) = rng.as_deref_mut() {
                nv += self.alpha * (r.next_normal(0.0, self.noise_w_mv) - nv);
            }
            *s = v + nv;
        }
    }
}

/// First upward crossing on decimated samples `phase, phase + stride, ...` with linear
/// interpolation. `stride == 1, phase == 0` reproduces `df_engine_lod0::timing::crossing`.
fn crossing_strided(v: &[f64], level: f64, dt: f64, stride: usize, phase: usize) -> Option<f64> {
    let s = stride.max(1);
    let mut prev_idx: Option<usize> = None;
    let mut idx = phase.min(s - 1);
    while idx < v.len() {
        let cur = v[idx];
        if cur >= level {
            let Some(p) = prev_idx else {
                return Some(idx as f64 * dt);
            };
            let a = v[p];
            let frac = if (cur - a).abs() > 0.0 {
                (level - a) / (cur - a)
            } else {
                0.0
            };
            return Some((p as f64 + frac * s as f64) * dt);
        }
        prev_idx = Some(idx);
        idx += s;
    }
    None
}

fn extend_crosstalk(rng: &mut Rng, lambda: f64, times: &mut Vec<f64>) {
    if lambda <= 0.0 {
        return;
    }
    let mut i = 0;
    while i < times.len() {
        let t = times[i];
        for _ in 0..rng.next_poisson(lambda) {
            times.push(t);
        }
        i += 1;
    }
}

/// Inputs of one run. Defaults reproduce the TM.12 `published` base model bit for bit.
#[derive(Clone)]
struct Cfg {
    ly: f64,
    pde: f64,
    sptr_fwhm_ps: f64,
    decay: Vec<(f64, f64)>,
    rise: Vec<(f64, f64)>,
    sensor_rise_ns: f64,
    bandwidth_mhz: f64,
    noise: f64,
    mu_mm: f64,
    dt_ns: f64,
    crosstalk_p: f64,
    /// Mean detected Cherenkov photons per unit LCE (before 30% event-by-event fluctuation).
    cherenkov_mean_at_lce1: f64,
    /// Post-filter sampling stride in units of `dt_ns` (1 = 10 ps, 5 = 50 ps = 20 GS/s).
    sample_stride: usize,
}

#[derive(Clone)]
struct Point {
    id: String,
    set: &'static str,
    geom_tag: &'static str,
    dev_tag: String,
    ks1_win_tag: Option<&'static str>,
    long: bool,
    table: String,
    length_mm: f64,
    cfg: Cfg,
    seed: u64,
    locked_events: usize,
    recorded_ps: f64,
}

fn decay_of(cr: &Value) -> Vec<(f64, f64)> {
    list(&cr["tau_d_ns"])
        .into_iter()
        .zip(list(&cr["frac"]))
        .collect()
}

fn ks1_window_tag(id: &str) -> Option<&'static str> {
    match id {
        "P1" => Some("a3_t0.20_n1.41"),
        "P2" => Some("a3_t0.20_n1.57"),
        "P3" | "P4" => Some("a3_t0.40_n1.52"),
        "P5" => Some("a3_t0.37_n1.53"),
        "P6" | "P7" => Some("a4_t0.20_n1.41"),
        _ => None,
    }
}

/// Points of KS.1 and KS.4 (`ks6 == false`) or KS.6, without opening any measured CTR file.
fn points(root: &str, ks6: bool) -> Vec<Point> {
    let r = |p: &str| read(&format!("{root}{p}"));
    let r12 = r("validation/tm12/runs_tm12.json");
    let fixed = r("validation/tm4/criteria_tm4.json")["fixed"].clone();
    let mu_xcom = f(
        &r("validation/tm8/xcom_lyso.json")["mu_per_cm"],
        "total_with_coherent",
    ) / 10.0;
    let base = |cr: &Value, pde: f64, sptr: f64, mu_mm: f64| Cfg {
        ly: f(cr, "ly_ph_per_mev"),
        pde,
        sptr_fwhm_ps: sptr,
        decay: decay_of(cr),
        rise: vec![(f(cr, "tau_r_ps") * 1e-3, 1.0)],
        sensor_rise_ns: 0.2,
        bandwidth_mhz: f(&fixed, "bandwidth_mhz"),
        noise: 4.0 / 130.0,
        mu_mm,
        dt_ns: f(&fixed, "dt_ns"),
        crosstalk_p: 0.0,
        cherenkov_mean_at_lce1: 0.0,
        sample_stride: 1,
    };
    let mut out = Vec::new();
    if ks6 {
        let k = r("validation/ks6/criteria_ks6.json");
        let locked = r("validation/ks6/post_lock_limits_ks6.json");
        for p in k["points"].as_array().expect("points") {
            let (id, dev, geom) = (text(p, "id"), text(p, "device"), text(p, "geom"));
            let (d, cr) = (&k["devices"][dev], &k["crystals"][geom]);
            let rec = locked["points"].as_array().expect("points");
            let rec = rec.iter().find(|x| text(x, "id") == id).expect("point");
            let active = list(&d["active_mm"])[0];
            out.push(Point {
                id: id.into(),
                set: "KS.6",
                geom_tag: if geom == "G2x2x3" { "KS6G3" } else { "KS6G20" },
                dev_tag: format!("{active:.0}"),
                ks1_win_tag: None,
                long: geom == "G3x3x20",
                table: format!("target/ks6/optics_{geom}_full.json"),
                length_mm: 2.0 * list(&cr["half_sizes_mm"])[2],
                cfg: base(cr, f(d, "pde"), f(d, "sptr_fwhm_ps"), mu_xcom),
                seed: k["seed"].as_u64().expect("seed"),
                locked_events: f(&k["uncertainty"], "events_centre") as usize,
                recorded_ps: f(rec, "locked_centre_ps"),
            });
        }
        return out;
    }
    let k = r("validation/ks1/criteria_ks1.json");
    for (i, p) in k["points"].as_array().expect("points").iter().enumerate() {
        let (id, geom) = (text(p, "id"), text(p, "geom"));
        let cr = &k["crystals"][text(p, "crystal")];
        out.push(Point {
            id: id.into(),
            set: "KS.1",
            geom_tag: if geom == "G3" { "KS1G3" } else { "KS1G20" },
            dev_tag: "full".into(),
            ks1_win_tag: ks1_window_tag(id),
            long: geom == "G20",
            table: format!("target/tm12/KS1{geom}_published_full.json"),
            length_mm: 2.0 * list(&k["geometry"][geom]["half_sizes_mm"])[2],
            cfg: base(cr, f(p, "pde"), f(p, "sptr_fwhm_ps"), mu_xcom),
            seed: mix64(k["seed"].as_u64().expect("seed"), i as u64 + 1),
            locked_events: r12["events_ks1"].as_u64().expect("events") as usize,
            recorded_ps: f(&r12["ks1"][id]["published"], "ctr_ps"),
        });
    }
    let k = r("validation/ks4/criteria_ks4.json");
    let cr = &k["crystal_lgso"];
    for p in k["points"].as_array().expect("points") {
        let (id, dev, geom) = (text(p, "id"), text(p, "device"), text(p, "geom"));
        let job = if geom == "G2x2x3" { "KS4G3" } else { "KS4G20" };
        out.push(Point {
            id: id.into(),
            set: "KS.4",
            geom_tag: job,
            dev_tag: dev.into(),
            ks1_win_tag: None,
            long: geom == "G3x3x20",
            table: format!("target/tm12/{job}_published_{dev}.json"),
            length_mm: 2.0 * list(&k["geometry"][geom]["half_sizes_mm"])[2],
            cfg: base(
                cr,
                f(&k["setup"], "pde_420nm_at_12V_overvoltage"),
                f(&k["setup"]["devices"][dev], "sptr_fwhm_ps"),
                f(cr, "mu_per_cm") / 10.0,
            ),
            seed: k["seed"].as_u64().expect("seed"),
            locked_events: r12["events_ks4"].as_u64().expect("events") as usize,
            recorded_ps: f(&r12["ks4"][id]["published_window"], "ctr_ps"),
        });
    }
    out
}

struct Ctx {
    thr: Vec<f64>,
    fixed: Value,
}

fn context(root: &str, thr: Vec<f64>) -> Ctx {
    let p = format!("{root}validation/tm4/criteria_tm4.json");
    Ctx {
        thr,
        fixed: read(&p)["fixed"].clone(),
    }
}

fn timing_params(c: &Cfg, cx: &Ctx, noise_mv: f64) -> TimingParams {
    TimingParams {
        scint_rise_ns: c.rise[0].0,
        scint_decay_ns: c.decay[0].0,
        transit_sigma_ns: c.sptr_fwhm_ps * 1e-3 / FWHM_PER_SIGMA,
        sensor_rise_ns: c.sensor_rise_ns,
        sensor_fall_ns: f(&cx.fixed, "sensor_fall_ns"),
        feedback_r_ohm: f(&cx.fixed, "feedback_r_ohm"),
        bandwidth_mhz: c.bandwidth_mhz,
        noise_rms_mv: noise_mv,
        le_threshold_mv: None,
        cfd_fraction: f(&cx.fixed, "cfd_fraction"),
        dt_ns: c.dt_ns,
    }
}

/// Standard `df-engine-lod0` scan (bit-identical to TM.12 / TM.14 when no extra feature is set).
fn library_scan(
    c: &Cfg,
    cx: &Ctx,
    n: &[u64],
    tr: &OpticalTransit,
    noise_mv: f64,
    seed: u64,
) -> (Vec<Vec<Option<f64>>>, f64) {
    let mix = ArrivalMix::new(c.rise.clone(), 0.0)
        .and_then(|m| m.with_decay(c.decay.clone()))
        .expect("mixture");
    let fall = f(&cx.fixed, "sensor_fall_ns");
    let event = |(i, &cnt): (usize, &u64)| SensorPulseEvent {
        event_id: i,
        n_optical_photons: cnt,
        n_fired_or_pe: cnt,
        total_charge_pc: cnt as f64 * Q_PC,
        tau_rise_ns: c.sensor_rise_ns,
        tau_fall_ns: fall,
    };
    let s = SensorArtifact {
        sensor_id: "tm15".into(),
        effective_qe_or_pde: c.pde,
        operating_point: None,
        effective_gain: 1e6,
        tts_sigma_ns: 0.0,
        events: n.iter().enumerate().map(event).collect(),
    };
    let p = timing_params(c, cx, noise_mv);
    let idx: Vec<usize> = (0..n.len()).collect();
    let av = AvalancheNoise {
        crosstalk_lambda: -(-c.crosstalk_p).ln_1p(),
        ..Default::default()
    };
    let r =
        run_timing_sensor_scan(&s, &idx, "tm15", &p, tr, &mix, &av, &cx.thr, seed).expect("scan");
    (r.t_le_scan_ns, r.artifact.summary.single_pe_amplitude_mv)
}

/// Custom scan supporting per-event fluctuated prompt photons (`cherenkov_fluct30`) and
/// post-filter decimated sampling (`sample_stride > 1`, 50 ps = 20 GS/s). When both are off
/// (`n_prompt == 0`, `stride == 1`) it matches `library_scan` to machine precision.
fn custom_scan(
    c: &Cfg,
    cx: &Ctx,
    n_scint: &[u64],
    n_prompt: &[u64],
    tr: &LocalTransit,
    noise_mv: f64,
    seed: u64,
) -> (Vec<Vec<Option<f64>>>, f64) {
    let mix = ArrivalMix::new(c.rise.clone(), 0.0)
        .and_then(|m| m.with_decay(c.decay.clone()))
        .expect("mixture");
    let p = timing_params(c, cx, noise_mv);
    let decay_max = mix.decay.iter().fold(p.scint_decay_ns, |a, d| a.max(d.0));
    let horizon = 3.0 * (decay_max + mix.max_rise_ns() + p.sensor_fall_ns)
        + tr.max_ns()
        + 6.0 * p.transit_sigma_ns
        + 5.0e3 / (2.0 * PI * p.bandwidth_mhz.max(0.5));
    let chain = LocalChain::new(&p, horizon.clamp(5.0, 2000.0));
    let q_c = Q_PC * 1e-12;
    let mut single_buf = Vec::new();
    chain.waveform(&[0.0], q_c, None, &mut single_buf);
    let spe_amp = single_buf.iter().copied().fold(0.0, f64::max);
    let scan_mv: Vec<f64> = cx.thr.iter().map(|k| k * spe_amp).collect();
    let ct_lambda = -(-c.crosstalk_p).ln_1p();
    let stride = c.sample_stride.max(1);

    let out: Vec<Vec<Option<f64>>> = n_scint
        .par_iter()
        .zip(n_prompt.par_iter())
        .enumerate()
        .map_init(
            || (Vec::new(), Vec::new()),
            |(times, buf): &mut (Vec<f64>, Vec<f64>), (k, (&ns, &np))| {
                let mut rng = Rng::stream(seed ^ 0x7131_96A1, k as u64);
                times.clear();
                for _ in 0..ns {
                    let mut t = mix.sample(&mut rng, p.scint_decay_ns);
                    if p.transit_sigma_ns > 0.0 {
                        t += rng.next_normal(0.0, p.transit_sigma_ns);
                    }
                    t += tr.sample(&mut rng);
                    times.push(t + 6.0 * p.transit_sigma_ns);
                }
                if np > 0 {
                    let mut prng = Rng::stream(seed ^ 0xC4E2_E4C0, k as u64);
                    for _ in 0..np {
                        let mut t = 0.0;
                        if p.transit_sigma_ns > 0.0 {
                            t += prng.next_normal(0.0, p.transit_sigma_ns);
                        }
                        t += tr.sample(&mut prng);
                        times.push(t + 6.0 * p.transit_sigma_ns);
                    }
                }
                if ct_lambda > 0.0 {
                    let mut crng = Rng::stream(seed ^ 0x5C0B_A7E1, k as u64);
                    extend_crosstalk(&mut crng, ct_lambda, times);
                }
                chain.waveform(times, q_c, Some(&mut rng), buf);
                let phase = if stride > 1 {
                    let mut drng = Rng::stream(seed ^ 0x2065_5050, k as u64);
                    (drng.next_u64() as usize) % stride
                } else {
                    0
                };
                scan_mv
                    .iter()
                    .map(|&th| crossing_strided(buf, th, chain.dt, stride, phase))
                    .collect()
            },
        )
        .collect();
    (out, spe_amp)
}

struct Stamps {
    t: Vec<Vec<f64>>,
    mean_pe: f64,
    mean_depth_mm: f64,
}

fn stamps(c: &Cfg, st: &State, events: usize, seed: u64, cx: &Ctx) -> Stamps {
    let quiet = Cfg {
        crosstalk_p: 0.0,
        cherenkov_mean_at_lce1: 0.0,
        sample_stride: 1,
        ..c.clone()
    };
    let instant = OpticalTransit::instant();
    let noise = c.noise * library_scan(&quiet, cx, &[1], &instant, 0.0, 1).1;
    let energy = f(&cx.fixed, "energy_mev");
    let nslice = st.slices.len();
    let mut rng = Rng::new(mix64(seed, 0));
    let mut ch_rng = Rng::new(mix64(seed, 0xC4E0_3000));
    let mut by_slice: Vec<Vec<(u64, u64, f64)>> = vec![Vec::new(); nslice];
    let (mut pe, mut depth) = (0.0, 0.0);
    for _ in 0..events {
        let d = sample_depth_mm(rng.next_f64(), c.mu_mm, st.length_mm);
        let k = depth_slice(d, st.length_mm, nslice);
        let lce = st.slices[k].0;
        // Identical factor order as TM.12 / TM.14 so the base case reproduces to the last bit.
        let ns = rng.next_poisson(energy * c.ly * lce * c.pde);
        let np = if c.cherenkov_mean_at_lce1 > 0.0 {
            let scale = (1.0 + CHERENKOV_REL_SD * ch_rng.next_normal(0.0, 1.0)).max(0.0);
            ch_rng.next_poisson(c.cherenkov_mean_at_lce1 * lce * scale)
        } else {
            0
        };
        pe += (ns + np) as f64;
        depth += d;
        by_slice[k].push((ns, np, flight_ns(d)));
    }
    let use_custom = c.cherenkov_mean_at_lce1 > 0.0 || c.sample_stride > 1;
    let mut out = vec![Vec::new(); cx.thr.len()];
    for (k, evs) in by_slice.iter().enumerate().filter(|(_, e)| !e.is_empty()) {
        let ns: Vec<u64> = evs.iter().map(|e| e.0).collect();
        let h = &st.slices[k].1;
        let slice_seed = mix64(seed, k as u64 + 1);
        let r = if use_custom {
            let np: Vec<u64> = evs.iter().map(|e| e.1).collect();
            let tr = LocalTransit::from_hist(h);
            custom_scan(c, cx, &ns, &np, &tr, noise, slice_seed).0
        } else {
            let tr = if h.is_empty() {
                instant.clone()
            } else {
                OpticalTransit::from_hist(h).expect("hist")
            };
            library_scan(c, cx, &ns, &tr, noise, slice_seed).0
        };
        for (&(_, _, off), ts) in evs.iter().zip(&r) {
            for (o, t) in out.iter_mut().zip(ts) {
                if let Some(t) = t {
                    o.push(t + off);
                }
            }
        }
    }
    Stamps {
        t: out,
        mean_pe: pe / events as f64,
        mean_depth_mm: depth / events as f64,
    }
}

fn ctr_sd(t: &[f64]) -> Option<f64> {
    spread(t).map(|v| v.ctr_fwhm_ps)
}

/// Gaussian fit to the coincidence time-difference histogram (matches TM.14).
fn ctr_gauss_fit(t: &[f64]) -> Option<f64> {
    let sd = ctr_sd(t)? / FWHM_PER_SIGMA;
    let mut rng = Rng::new(0x9A55);
    let w = sd / 10.0;
    let mut h = vec![0.0_f64; 50];
    for (i, a) in t.iter().enumerate() {
        for _ in 0..8 {
            let j = (rng.next_f64() * t.len() as f64) as usize;
            let k = ((a - t[j]).abs() * 1e3 / w) as usize;
            if i != j && k < h.len() {
                h[k] += 1.0;
            }
        }
    }
    let cost = |s: f64| {
        let g = |k: usize| (-0.5 * ((k as f64 + 0.5) * w / s).powi(2)).exp();
        let (mut hg, mut gg, mut hh) = (0.0, 0.0, 0.0);
        for (k, y) in h.iter().enumerate() {
            hg += y * g(k);
            gg += g(k) * g(k);
            hh += y * y;
        }
        hh - hg * hg / gg
    };
    let (mut lo, mut hi) = (0.3 * sd, 1.5 * sd);
    for _ in 0..60 {
        let (a, b) = (lo + 0.382 * (hi - lo), lo + 0.618 * (hi - lo));
        if cost(a) < cost(b) {
            hi = b;
        } else {
            lo = a;
        }
    }
    Some(FWHM_PER_SIGMA * 0.5 * (lo + hi))
}

type Metric = fn(&[f64]) -> Option<f64>;

fn evaluate(c: &Cfg, st: &State, events: usize, seed: u64, cx: &Ctx) -> Value {
    let sel = stamps(c, st, events, mix64(seed, 0x5E1E_C7ED), cx);
    let ev = stamps(c, st, events, seed, cx);
    let read_as = |m: Metric| {
        let ctr = |s: &Stamps, k: usize| m(&s.t[k]).filter(|_| 2 * s.t[k].len() > events);
        let k = (0..cx.thr.len())
            .filter_map(|k| ctr(&sel, k).map(|v| (k, v)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .expect("no selectable threshold")
            .0;
        (ctr(&ev, k).expect("ctr"), cx.thr[k])
    };
    let (sd, fit) = (read_as(ctr_sd), read_as(ctr_gauss_fit));
    json!({
        "ctr_ps": sd.0,
        "thr_spe": sd.1,
        "fit_ctr_ps": fit.0,
        "fit_thr_spe": fit.1,
        "mean_pe": ev.mean_pe,
    })
}

fn uses_fit(name: &str) -> bool {
    matches!(
        name,
        "chain_ks1_20gs"
            | "sum_verified_primary"
            | "combo_airgap_crosstalk_verified"
            | "combo_airgap_crosstalk_high_vov"
    )
}

fn apply_ks1_chain(p: &Point, c: &mut Cfg) {
    if p.set == "KS.1" {
        c.sensor_rise_ns = 0.4;
        c.bandwidth_mhz = 1500.0;
        c.noise = 1.07 / 40.0;
        c.sample_stride = 5; // 50 ps = 20 GS/s sampling after the 1.5 GHz filter
    }
}

fn apply_cherenkov(p: &Point, c: &mut Cfg) {
    if p.set == "KS.4" {
        return; // LGSO Cherenkov yield is unverified; excluded by criteria_tm15.json.
    }
    let bare_gain = if matches!(p.id.as_str(), "P8" | "P10" | "P11") {
        1.1
    } else {
        1.0
    };
    c.cherenkov_mean_at_lce1 = CHERENKOV_PHOTONS * CHERENKOV_PDE * bare_gain;
}

fn apply_lyso_two_rise(p: &Point, c: &mut Cfg) {
    if p.id == "P9" {
        c.rise = vec![(0.008, 0.83), (0.304, 0.17)];
    }
}

fn tm15_optics_table(p: &Point, optics_name: &str) -> String {
    let suffix = match p.set {
        "KS.4" => p.dev_tag.as_str(),
        _ => "full",
    };
    format!("target/tm15/{}_{optics_name}_{suffix}.json", p.geom_tag)
}

fn window_table(p: &Point, airgap: bool) -> String {
    match p.set {
        "KS.1" => match p.ks1_win_tag {
            Some(tag) if airgap => format!("target/tm15/KS1G3_airgap0.05_win_{tag}.json"),
            Some(tag) => format!("target/tm15/KS1G3_win_{tag}.json"),
            None if airgap => tm15_optics_table(p, "airgap0.05"),
            None => p.table.clone(),
        },
        "KS.4" => {
            if airgap {
                tm15_optics_table(p, "airgap0.05")
            } else {
                p.table.clone() // KS.4 base already carries the 200 um n=1.52 cover window.
            }
        }
        _ => {
            if airgap {
                format!(
                    "target/tm15/{}_airgap0.05_win_a{}_t0.20_n1.52.json",
                    p.geom_tag, p.dev_tag
                )
            } else {
                let g = if p.long { "G3x3x20" } else { "G2x2x3" };
                format!("target/ks6/optics_{g}_a{}_t0.20_n1.52.json", p.dev_tag)
            }
        }
    }
}

fn ct_known_low_vov(p: &Point) -> f64 {
    match (p.set, p.id.as_str()) {
        ("KS.4", _) => CT_NUV_MT_15V5,
        ("KS.1", "P1") => 0.06,
        ("KS.1", "P7" | "P8" | "P9" | "P10" | "P11") => 0.23,
        ("KS.6", "E3" | "E20") => 0.23,
        _ => 0.0,
    }
}

enum Applied {
    SameAsBase,
    Run(Cfg, String),
    MissingTable(String),
}

fn apply(name: &str, p: &Point) -> Applied {
    let mut c = p.cfg.clone();
    let mut table = p.table.clone();
    match name {
        "lyso_two_rise" => {
            if p.id != "P9" {
                return Applied::SameAsBase;
            }
            apply_lyso_two_rise(p, &mut c);
        }
        "cherenkov_fluct30" => {
            if p.set == "KS.4" {
                return Applied::SameAsBase;
            }
            apply_cherenkov(p, &mut c);
        }
        "resin_index_p7" => {
            if p.id != "P7" {
                return Applied::SameAsBase;
            }
            table = "target/tm15/KS1G3_resin_n1.42_full.json".into();
        }
        "chain_ks1_20gs" => {
            if p.set != "KS.1" {
                return Applied::SameAsBase;
            }
            apply_ks1_chain(p, &mut c);
        }
        "sum_verified_primary" => {
            apply_lyso_two_rise(p, &mut c);
            apply_cherenkov(p, &mut c);
            apply_ks1_chain(p, &mut c);
            if p.id == "P7" {
                table = "target/tm15/KS1G3_resin_n1.42_full.json".into();
            }
            if p.set == "KS.4" {
                c.crosstalk_p = CT_NUV_MT_15V5;
            }
        }
        "wrap_airgap_s005" => {
            table = tm15_optics_table(p, "airgap0.05");
        }
        "wrap_realsurface_davis" => {
            table = tm15_optics_table(p, "davis");
            if !Path::new(&table).exists() {
                return Applied::MissingTable(table);
            }
        }
        "bulk_attenuation_vdl" => {
            table = tm15_optics_table(p, "vdl");
        }
        "sipm_window_ks1_bracket" => {
            table = window_table(p, false);
            if table == p.table {
                return Applied::SameAsBase;
            }
        }
        "angular_fresnel_si" => {
            table = tm15_optics_table(p, "angsi");
        }
        "combo_airgap_crosstalk_verified" => {
            table = window_table(p, true);
            apply_lyso_two_rise(p, &mut c);
            apply_cherenkov(p, &mut c);
            apply_ks1_chain(p, &mut c);
            c.crosstalk_p = ct_known_low_vov(p);
        }
        "combo_airgap_crosstalk_high_vov" => {
            table = window_table(p, true);
            apply_lyso_two_rise(p, &mut c);
            apply_cherenkov(p, &mut c);
            apply_ks1_chain(p, &mut c);
            c.crosstalk_p = if p.set == "KS.4" {
                CT_NUV_MT_15V5
            } else {
                0.35
            };
        }
        _ => panic!("unknown candidate: {name}"),
    }
    Applied::Run(c, table)
}

fn criteria_thresholds(cr: &Value) -> Vec<f64> {
    list(&cr["base"]["thresholds_spe"])
}

fn selected_candidates(batch: Option<usize>, only: Option<&str>) -> Vec<&'static str> {
    if let Some(list_str) = only {
        let wanted: Vec<&str> = list_str.split(',').map(str::trim).collect();
        return CANDIDATES
            .iter()
            .copied()
            .filter(|c| wanted.contains(c))
            .collect();
    }
    match batch {
        Some(b @ 1..=4) => {
            let start = (b - 1) * 3;
            CANDIDATES[start..start + 3].to_vec()
        }
        Some(other) => panic!("--batch must be 1..=4, got {other}"),
        None => CANDIDATES.to_vec(),
    }
}

/// Evaluates base (checked to 1e-6 ps against locked centres) and the requested candidates.
/// Results are cached per `(point, candidate)` under `target/tm15/cache/` so batches compose.
fn run_candidates(pts: &[Point], cr: &Value, names: &[&str]) -> Value {
    let cx = context("", criteria_thresholds(cr));
    let events = f(&cr["base"], "events") as usize;
    let locked_thr =
        list(&read("validation/tm8/criteria_tm8.json")["estimator"]["threshold_scan_spe"]);
    let locked_cx = context("", locked_thr);
    std::fs::create_dir_all("target/tm15/cache").expect("mkdir cache");

    let mut out = json!({});
    for p in pts {
        let cache_path = format!("target/tm15/cache/{}.json", p.id);
        let mut runs = if Path::new(&cache_path).exists() {
            let kept = read(&cache_path);
            assert_eq!(
                kept["criteria"], *cr,
                "{cache_path}: criteria changed, remove target/tm15/cache/"
            );
            kept["runs"].clone()
        } else {
            let st = state(&p.table, p.length_mm);
            let got = f(
                &evaluate(&p.cfg, &st, p.locked_events, p.seed, &locked_cx),
                "ctr_ps",
            );
            assert!(
                (got - p.recorded_ps).abs() < 1e-6,
                "{}: recorded centre not reproduced: {got} vs {}",
                p.id,
                p.recorded_ps
            );
            let base = evaluate(&p.cfg, &st, events, p.seed, &cx);
            println!("{} base {}", p.id, base);
            json!({"base": base, "recorded_ps": p.recorded_ps})
        };

        let mut st_base: Option<State> = None;
        let mut changed = !Path::new(&cache_path).exists();
        for &name in names {
            if !runs[name].is_null() {
                continue;
            }
            runs[name] = match apply(name, p) {
                Applied::SameAsBase => runs["base"].clone(),
                Applied::MissingTable(missing) => json!({
                    "skipped": true,
                    "status": "ATLANDI/OLCULMEDI",
                    "missing_table": missing,
                }),
                Applied::Run(c, table) => {
                    let s = if table == p.table {
                        st_base
                            .get_or_insert_with(|| state(&p.table, p.length_mm))
                            .clone()
                    } else {
                        state(&table, p.length_mm)
                    };
                    evaluate(&c, &s, events, p.seed, &cx)
                }
            };
            println!("{} {name} {}", p.id, runs[name]);
            changed = true;
        }
        if changed {
            write(&cache_path, &json!({"criteria": cr, "runs": runs}));
        }
        out[&p.id] = runs;
    }
    out
}

fn median(v: &[f64]) -> f64 {
    let mut v = v.to_vec();
    v.sort_by(f64::total_cmp);
    0.5 * (v[(v.len() - 1) / 2] + v[v.len() / 2])
}

fn max_abs(v: &[f64]) -> f64 {
    assert!(v.iter().all(|x| x.is_finite()), "non-finite value");
    v.iter().fold(0.0, |a: f64, x| a.max(x.abs()))
}

fn med_abs(v: &[f64]) -> f64 {
    median(&v.iter().map(|x| x.abs()).collect::<Vec<_>>())
}

fn measured(files: &[&str]) -> Map<String, Value> {
    files
        .iter()
        .flat_map(|p| read(p)["points"].as_array().expect("points").clone())
        .map(|p| (text(&p, "id").to_string(), p["measured_ps"].clone()))
        .collect()
}

fn is_skipped(runs: &Value, name: &str) -> bool {
    runs.as_object()
        .expect("runs")
        .values()
        .any(|r| r[name]["skipped"] == json!(true))
}

fn column(runs: &Value, name: &str) -> Vec<(String, f64)> {
    let key = if uses_fit(name) {
        "fit_ctr_ps"
    } else {
        "ctr_ps"
    };
    runs.as_object()
        .expect("runs")
        .iter()
        .map(|(id, r)| (id.clone(), f(&r[name], key)))
        .collect()
}

fn is_long(id: &str) -> bool {
    id == "P11" || id == "S3" || id.ends_with("20")
}

fn score(runs: &Value, name: &str, meas: &Map<String, Value>, pairs: &[(&str, &str)]) -> Value {
    if is_skipped(runs, name) {
        return json!({
            "skipped": true,
            "status": "ATLANDI/OLCULMEDI",
            "passed": false,
        });
    }
    let col = column(runs, name);
    let base = column(runs, "base");
    let m = |id: &str| meas[id].as_f64().expect("measured");
    let dev: Vec<(String, f64)> = col
        .iter()
        .map(|(id, v)| (id.clone(), v / m(id) - 1.0))
        .collect();
    let of = |long: bool| -> Vec<f64> {
        dev.iter()
            .filter(|d| is_long(&d.0) == long)
            .map(|d| d.1)
            .collect()
    };
    let change = |long: bool| -> f64 {
        let v: Vec<f64> = col
            .iter()
            .zip(&base)
            .filter(|(c, _)| is_long(&c.0) == long)
            .map(|(c, b)| c.1 / b.1 - 1.0)
            .collect();
        median(&v)
    };
    let d = |id: &str| 1.0 + dev.iter().find(|x| x.0 == id).expect("point").1;
    let ratio: Map<String, Value> = pairs
        .iter()
        .map(|(l, s)| (format!("{l}/{s}"), json!(d(l) / d(s) - 1.0)))
        .collect();
    let r: Vec<f64> = ratio.values().map(|v| v.as_f64().expect("ratio")).collect();
    let all: Vec<f64> = dev.iter().map(|d| d.1).collect();
    json!({
        "rel_dev": dev.iter().map(|(k, v)| (k.clone(), json!(v))).collect::<Map<_, _>>(),
        "median_abs": med_abs(&all),
        "max_abs": max_abs(&all),
        "short_median": median(&of(false)),
        "short_median_abs": med_abs(&of(false)),
        "short_max_abs": max_abs(&of(false)),
        "long_median": median(&of(true)),
        "long_max_abs": max_abs(&of(true)),
        "short_change": change(false),
        "long_change": change(true),
        "length_ratio_dev": ratio,
        "length_ratio_median_abs": med_abs(&r),
        "length_ratio_max_abs": max_abs(&r),
        "length_ratio_within_15pct": r.iter().filter(|x| x.abs() <= 0.15).count(),
    })
}

fn selection_rules(s: &Value, base: &Value) -> Value {
    json!({
        "S1": f(s, "short_median_abs") <= 0.10 && f(s, "short_max_abs") <= 0.20,
        "S2": f(s, "long_max_abs") <= 0.10,
        "S3": f(s, "length_ratio_max_abs") <= 0.15,
        "S4": f(s, "median_abs") < f(base, "median_abs"),
    })
}

fn audit_rules(s: &Value, base: &Value) -> Value {
    json!({
        "A1": f(s, "median_abs") < f(base, "median_abs"),
        "A2": f(s, "max_abs") <= f(base, "max_abs"),
        "A3": f(s, "length_ratio_within_15pct") >= f(base, "length_ratio_within_15pct")
            && f(s, "length_ratio_median_abs") < f(base, "length_ratio_median_abs"),
    })
}

fn all_true(v: &Value) -> bool {
    v.as_object()
        .expect("rules")
        .values()
        .all(|x| *x == json!(true))
}

fn size_note(change: f64) -> &'static str {
    if change < 0.0 {
        "TERS_YON"
    } else if change < 0.05 {
        "KUCUK"
    } else {
        "YETERLI_BUYUKLUK"
    }
}

fn all_candidates_present(runs: &Value) -> bool {
    let map = runs.as_object().expect("runs");
    CANDIDATES
        .iter()
        .all(|&n| map.values().all(|r| !r[n].is_null()))
}

fn select(batch: Option<usize>, only: Option<&str>) {
    let cr = read(CRITERIA);
    let names = selected_candidates(batch, only);
    let runs = run_candidates(&points("", false), &cr, &names);
    let meas = measured(&[
        "validation/ks1/comparison_ks1.json",
        "validation/ks4/comparison_ks4.json",
    ]);
    let pairs = [("P11", "P10"), ("S3", "S2")];
    let base = score(&runs, "base", &meas, &pairs);
    let mut cands = json!({});
    let mut passed = Vec::new();
    for &name in &names {
        let mut s = score(&runs, name, &meas, &pairs);
        s["sourced"] = cr["candidates"][name]["sourced"].clone();
        if s["skipped"] == json!(true) {
            println!("{name}: ATLANDI/OLCULMEDI");
            cands[name] = s;
            continue;
        }
        s["rules"] = selection_rules(&s, &base);
        s["size"] = json!(size_note(f(&s, "short_change")));
        let ok = all_true(&s["rules"]);
        s["passed"] = json!(ok);
        println!(
            "{name}: short {:+.3} ({:+.3}) long {:+.3} ({:+.3}) {} {}",
            f(&s, "short_median"),
            f(&s, "short_change"),
            f(&s, "long_median"),
            f(&s, "long_change"),
            s["rules"],
            s["size"]
        );
        if ok {
            passed.push(name);
        }
        cands[name] = s;
    }
    if let Some(b) = batch {
        write(
            &format!("target/tm15/batch_{b}_selection.json"),
            &json!({
                "task": "TM.16",
                "batch": b,
                "candidates_in_batch": names,
                "base": base,
                "candidates": cands,
                "passed_in_batch": passed,
            }),
        );
    }
    // Write the full selection lock once all 12 candidates are present in the cache.
    let all_present = all_candidates_present(&runs);
    if all_present {
        let mut all_cands = json!({});
        let mut all_passed = Vec::new();
        for name in CANDIDATES {
            let mut s = score(&runs, name, &meas, &pairs);
            s["sourced"] = cr["candidates"][name]["sourced"].clone();
            if s["skipped"] != json!(true) {
                s["rules"] = selection_rules(&s, &base);
                s["size"] = json!(size_note(f(&s, "short_change")));
                let ok = all_true(&s["rules"]);
                s["passed"] = json!(ok);
                if ok {
                    all_passed.push(name);
                }
            }
            all_cands[name] = s;
        }
        write(
            SELECTION,
            &json!({
                "task": "TM.16",
                "status": "POST-HOC secim: yalniz KS.1 ve KS.4; KS.6 olcumu okunmadi",
                "criteria": cr,
                "base": base,
                "candidates": all_cands,
                "passed": all_passed,
                "runs": runs,
            }),
        );
    }
}

fn audit(batch: Option<usize>, only: Option<&str>) {
    let cr = read(CRITERIA);
    let sel = read(SELECTION);
    assert_eq!(sel["criteria"], cr, "selection made with other criteria");
    let ids = cr["split"]["audit"].as_array().expect("audit");
    let mut pts = points("", true);
    pts.retain(|p| ids.contains(&json!(p.id)));
    assert_eq!(pts.len(), ids.len(), "audit points");
    let names = selected_candidates(batch, only);
    let runs = run_candidates(&pts, &cr, &names);
    let meas = measured(&["validation/ks6/comparison_ks6.json"]);
    let pairs = [
        ("A20", "A3"),
        ("B20", "B3"),
        ("C20", "C3"),
        ("D20", "D3"),
        ("E20", "E3"),
    ];
    let base = score(&runs, "base", &meas, &pairs);

    let all_present = all_candidates_present(&runs);
    let eval_names: Vec<&str> = if all_present {
        CANDIDATES.to_vec()
    } else {
        names.clone()
    };
    let mut cands = json!({});
    let mut proposal = Vec::new();
    for &name in &eval_names {
        let mut s = score(&runs, name, &meas, &pairs);
        if s["skipped"] == json!(true) {
            println!("{name}: ATLANDI/OLCULMEDI");
            cands[name] = s;
            continue;
        }
        s["rules"] = audit_rules(&s, &base);
        s["passed"] = json!(all_true(&s["rules"]));
        let picked = &sel["candidates"][name];
        let ok = picked["passed"] == json!(true)
            && s["passed"] == json!(true)
            && picked["sourced"] == json!(true);
        println!(
            "{name}: short {:+.3} ({:+.3}) long {:+.3} ({:+.3}) {} selected {} sourced {}",
            f(&s, "short_median"),
            f(&s, "short_change"),
            f(&s, "long_median"),
            f(&s, "long_change"),
            s["rules"],
            picked["passed"],
            picked["sourced"]
        );
        if ok {
            proposal.push(name);
        }
        cands[name] = s;
    }
    if !all_present {
        println!("partial audit cached; run remaining batches to emit {RESULTS}");
        return;
    }
    let verdict = if proposal.is_empty() {
        "BULUNAMADI".to_string()
    } else {
        proposal.join(", ")
    };
    println!("verdict: {verdict}");
    let mut selection = sel.clone();
    for k in ["criteria", "runs", "task", "status"] {
        selection.as_object_mut().expect("object").remove(k);
    }
    let code_checks = if Path::new(CHECKS).exists() {
        read(CHECKS)["checks"].clone()
    } else {
        json!(null)
    };
    write(
        RESULTS,
        &json!({
            "task": "TM.16",
            "status": "POST-HOC tani, dogrulama degildir; KS.1, KS.4 ve KS.6 FAIL kalir, model degismedi",
            "ks6_weakness": cr["split"]["ks6_weakness"],
            "cumulative_candidate_count": cr["cumulative_candidate_count"],
            "verdict": verdict,
            "proposal": proposal,
            "selection": selection,
            "audit": {"base": base, "candidates": cands},
            "code_checks": code_checks,
            "runs_ks1_ks4": sel["runs"],
            "runs_ks6": runs,
        }),
    );
    if !proposal.is_empty() {
        write(
            PROPOSAL,
            &json!({
                "task": "TM.16",
                "status": "POST-HOC oneri; yalniz gorulmemis dorduncu kor sinama bunu dogrular",
                "proposal": proposal,
                "ks6_weakness": cr["split"]["ks6_weakness"],
                "cumulative_candidate_count": cr["cumulative_candidate_count"],
            }),
        );
    }
}

/// Diagnostic Figure 17 SPTR sweep (0..200 ps) for 3 mm (P7 resin & P8 bare) and 20 mm (P11).
fn fig17_scan() {
    let cr = read(CRITERIA);
    let cx = context("", criteria_thresholds(&cr));
    let events = f(&cr["base"], "events") as usize;
    let sptrs = list(&cr["figure17_diagnostic"]["sptr_fwhm_ps"]);
    let pts = points("", false);
    let p7 = pts.iter().find(|p| p.id == "P7").expect("P7");
    let p8 = pts.iter().find(|p| p.id == "P8").expect("P8");
    let p11 = pts.iter().find(|p| p.id == "P11").expect("P11");

    let st_p8 = state(&p8.table, p8.length_mm);
    let st_p11 = state(&p11.table, p11.length_mm);
    let st_p7_resin = state("target/tm15/KS1G3_resin_n1.42_full.json", p7.length_mm);

    let sweep = |p: &Point, st: &State, with_chain_ch: bool| -> Vec<Value> {
        sptrs
            .iter()
            .map(|&sptr| {
                let mut c = p.cfg.clone();
                c.sptr_fwhm_ps = sptr;
                if with_chain_ch {
                    apply_ks1_chain(p, &mut c);
                    apply_cherenkov(p, &mut c);
                }
                let r = evaluate(&c, st, events, p.seed, &cx);
                json!({"sptr_fwhm_ps": sptr, "ctr_ps": r["ctr_ps"], "fit_ctr_ps": r["fit_ctr_ps"]})
            })
            .collect()
    };

    let out = json!({
        "task": "TM.16",
        "purpose": cr["figure17_diagnostic"]["purpose"],
        "sptr_fwhm_ps": sptrs,
        "p8_bare_base": sweep(p8, &st_p8, false),
        "p8_bare_chain_ch": sweep(p8, &st_p8, true),
        "p7_resin_base": sweep(p7, &st_p7_resin, false),
        "p7_resin_chain_ch": sweep(p7, &st_p7_resin, true),
        "p11_20mm_base": sweep(p11, &st_p11, false),
        "p11_20mm_chain_ch": sweep(p11, &st_p11, true),
    });
    write(FIG17_OUT, &out);
    println!("wrote {FIG17_OUT}");
}

/// Code and physics checks for the TM.15 extensions.
fn check() {
    let pts = points("", false);
    let p7 = pts.iter().find(|p| p.id == "P7").expect("P7");
    let p11 = pts.iter().find(|p| p.id == "P11").expect("P11");
    let cx = context("", vec![0.5, 1.0, 2.0]);
    let st7 = state(&p7.table, p7.length_mm);
    let tr_lib = OpticalTransit::from_hist(&st7.slices[0].1).expect("hist");
    let tr_loc = LocalTransit::from_hist(&st7.slices[0].1);
    let n = [4000u64; 64];
    let zeros = [0u64; 64];
    let instant = OpticalTransit::instant();
    let noise_mv = p7.cfg.noise * library_scan(&p7.cfg, &cx, &[1], &instant, 0.0, 1).1;
    let (a, spe_a) = library_scan(&p7.cfg, &cx, &n, &tr_lib, noise_mv, 42);
    let (b, spe_b) = custom_scan(&p7.cfg, &cx, &n, &zeros, &tr_loc, noise_mv, 42);
    let mut max_diff_ns = 0.0_f64;
    for (ea, eb) in a.iter().zip(&b) {
        for (ta, tb) in ea.iter().zip(eb) {
            if let (Some(x), Some(y)) = (ta, tb) {
                max_diff_ns = max_diff_ns.max((x - y).abs());
            }
        }
    }
    let st11 = state(&p11.table, p11.length_mm);
    let s11 = stamps(&p11.cfg, &st11, 24_000, 5, &cx);
    let depth_ratio = s11.mean_depth_mm / mean_depth_mm(p11.cfg.mu_mm, p11.length_mm);
    let out = json!({
        "checks": {
            "custom_matches_library_spe_rel_diff": (spe_a - spe_b).abs() / spe_a,
            "custom_matches_library_max_stamp_diff_ns": max_diff_ns,
            "custom_matches_library_ok": max_diff_ns < 1e-12 && (spe_a - spe_b).abs() < 1e-12,
            "p11_depth_ratio": depth_ratio,
            "p11_depth_ok": (depth_ratio - 1.0).abs() <= 0.01,
        }
    });
    println!("{}", serde_json::to_string_pretty(&out).expect("json"));
    write(CHECKS, &out);
}

fn parse_flags(args: &[String]) -> (Option<usize>, Option<String>) {
    let mut batch = None;
    let mut only = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--batch" => {
                i += 1;
                batch = Some(args[i].parse().expect("integer --batch 1..=4"));
            }
            "--only" => {
                i += 1;
                only = Some(args[i].clone());
            }
            other => panic!("unknown flag: {other}"),
        }
        i += 1;
    }
    (batch, only)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else {
        eprintln!("usage: tm15_ctr check|select|audit|fig17 [--batch 1..4 | --only a,b]");
        std::process::exit(2);
    };
    let (batch, only) = parse_flags(&args[1..]);
    match cmd {
        "check" => check(),
        "select" => select(batch, only.as_deref()),
        "audit" => audit(batch, only.as_deref()),
        "fig17" => fig17_scan(),
        _ => {
            eprintln!("unknown command: {cmd}");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> String {
        format!("{}/../../", env!("CARGO_MANIFEST_DIR"))
    }

    #[test]
    fn candidate_list_matches_criteria_order_and_names() {
        let cr = read(&format!("{}{CRITERIA}", root()));
        let map = cr["candidates"].as_object().expect("candidates");
        assert_eq!(map.len(), CANDIDATES.len());
        for (idx, &name) in CANDIDATES.iter().enumerate() {
            let entry = &map[name];
            assert_eq!(entry["order"].as_u64(), Some((idx + 1) as u64), "{name}");
        }
    }

    #[test]
    fn custom_scan_matches_library_scan_when_extensions_disabled() {
        let pts = points(&root(), false);
        let p = pts.iter().find(|x| x.id == "P7").expect("P7");
        let cx = context(&root(), vec![0.5, 1.0, 2.0]);
        let hist: Hist = (0..20)
            .map(|i| (0.005 + i as f64 * 0.01, (20 - i) as f64))
            .collect();
        let tr_lib = OpticalTransit::from_hist(&hist).expect("hist");
        let tr_loc = LocalTransit::from_hist(&hist);
        let n = [800u64; 24];
        let zeros = [0u64; 24];
        let (a, spe_a) = library_scan(&p.cfg, &cx, &n, &tr_lib, 0.5, 17);
        let (b, spe_b) = custom_scan(&p.cfg, &cx, &n, &zeros, &tr_loc, 0.5, 17);
        assert!((spe_a - spe_b).abs() < 1e-12, "{spe_a} vs {spe_b}");
        for (ea, eb) in a.iter().zip(&b) {
            for (ta, tb) in ea.iter().zip(eb) {
                match (ta, tb) {
                    (Some(x), Some(y)) => assert!((x - y).abs() < 1e-12, "{x} vs {y}"),
                    (None, None) => {}
                    _ => panic!("crossing mismatch: {ta:?} vs {tb:?}"),
                }
            }
        }
    }

    #[test]
    fn strided_crossing_recovers_exact_linear_ramp() {
        // v(t) = 2.0 * t with dt = 0.01 ns; level 0.50 crossed at t = 0.25 ns.
        let v: Vec<f64> = (0..100).map(|i| 2.0 * (i as f64 * 0.01)).collect();
        for phase in 0..5 {
            let t = crossing_strided(&v, 0.50, 0.01, 5, phase).expect("crossed");
            assert!((t - 0.25).abs() < 1e-12, "phase {phase}: {t}");
        }
    }

    #[test]
    fn cherenkov_extra_fluctuation_increases_variance_above_poisson() {
        let mut rng = Rng::new(99);
        let mu = CHERENKOV_PHOTONS * CHERENKOV_PDE * 0.789;
        let n = 100_000;
        let mut sum = 0.0;
        let mut sum2 = 0.0;
        for _ in 0..n {
            let scale = (1.0 + CHERENKOV_REL_SD * rng.next_normal(0.0, 1.0)).max(0.0);
            let k = rng.next_poisson(mu * scale) as f64;
            sum += k;
            sum2 += k * k;
        }
        let mean = sum / n as f64;
        let var = sum2 / n as f64 - mean * mean;
        let expected_var = mu + (CHERENKOV_REL_SD * mu).powi(2);
        assert!((mean - mu).abs() < 0.05, "{mean} vs {mu}");
        assert!((var - expected_var).abs() < 0.10, "{var} vs {expected_var}");
    }

    #[test]
    fn batches_cover_all_twelve_candidates_in_order() {
        let mut seen = Vec::new();
        for b in 1..=4 {
            let chunk = selected_candidates(Some(b), None);
            assert_eq!(chunk.len(), 3);
            seen.extend(chunk);
        }
        assert_eq!(seen, CANDIDATES);
    }
}
