//! TM.14 (POST-HOC): second search for the root of the short-crystal optimism. Every candidate is a
//! published input or definition with a fixed value; nothing is calibrated to a measured CTR. The
//! rules are those of `validation/tm14/criteria_tm14.json`, written before the first run. The model
//! (`df-engine-lod0/src`, `df-optics/src`) is unchanged.
//!
//!   cargo run --release -p df-optics --example tm12_lce
//!   cargo run --release -p df-optics --example ks6_lce
//!   cargo run --release -p df-engine-lod0 --example tm14_ctr -- check   (code checks)
//!   cargo run --release -p df-engine-lod0 --example tm14_ctr -- select  (KS.1 and KS.4 only)
//!   cargo run --release -p df-engine-lod0 --example tm14_ctr -- audit   (KS.6, selection is fixed)
//!
//! `select` does not open the KS.6 measurement. `audit` refuses a selection made with other criteria.
use df_core::Rng;
use df_engine_lod0::doi::{depth_slice, flight_ns, mean_depth_mm, sample_depth_mm};
use df_engine_lod0::timing::{
    run_timing_sensor_scan, spread, ArrivalMix, AvalancheNoise, OpticalTransit, TimingParams,
};
use df_engine_lod0::{SensorArtifact, SensorPulseEvent};
use serde_json::{json, Map, Value};

const FWHM_PER_SIGMA: f64 = 2.354_820_045;
/// Charge of one avalanche [pC] at gain 1e6; cancels, thresholds and noise are relative to it.
const Q_PC: f64 = 1e6 * 1.602e-19 * 1e12;
const CRITERIA: &str = "validation/tm14/criteria_tm14.json";
const CHECKS: &str = "validation/tm14/checks_tm14.json";
const SELECTION: &str = "validation/tm14/selection_tm14.json";
const RESULTS: &str = "validation/tm14/results_tm14.json";
/// Single-cell slope over amplitude of the KS.6 readout [1/ns]: 0.3 mV/ps, 130 mV (TM.10).
const SLOPE_OVER_AMPLITUDE: f64 = 0.3 / 130.0 * 1e3;
/// Electronic jitter of one cell, 2.355 x 4 mV / 0.3 mV/ps [ps FWHM] (TM.10).
const NOISE_JITTER_PS: f64 = FWHM_PER_SIGMA * 4.0 / 0.3;
/// Cherenkov photons per event and their weighted detection efficiency (arXiv:2510.05461).
const CHERENKOV: (f64, f64) = (10.6, 0.41);
/// Relative sigma of the light per event: 9.2 % FWHM (arXiv:2305.14855).
const YIELD_SIGMA: f64 = 0.092 / FWHM_PER_SIGMA;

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

type Hist = Vec<(f64, f64)>;

#[derive(Clone)]
struct State {
    /// Depth slices: (light collection, transit histogram [ns]); empty = instantaneous.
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

/// Inputs of one run. The defaults of `base` are the TM.12 model.
#[derive(Clone)]
struct Cfg {
    ly: f64,
    pde: f64,
    sptr_fwhm_ps: f64,
    decay: Vec<(f64, f64)>,
    rise_ns: f64,
    sensor_rise_ns: f64,
    bandwidth_mhz: f64,
    noise: f64,
    mu_mm: f64,
    dt_ns: f64,
    /// Exponential tail over Gaussian sigma of the SPTR at fixed FWHM.
    tail_ratio: f64,
    crosstalk_p: f64,
    cherenkov: bool,
    yield_sigma: f64,
    window: [f64; 2],
    transit_scale: f64,
    light: f64,
}

#[derive(Clone)]
struct Point {
    id: String,
    set: &'static str,
    /// Device label inside the set.
    device: String,
    long: bool,
    meltmount: bool,
    table: String,
    window_table: Option<String>,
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

/// Points of KS.1 and KS.4 (`ks6 == false`) or KS.6, without any measured value.
fn points(root: &str, ks6: bool) -> Vec<Point> {
    let r = |p: &str| read(&format!("{root}{p}"));
    let r12 = r("validation/tm12/runs_tm12.json");
    let fixed = r("validation/tm4/criteria_tm4.json")["fixed"].clone();
    let mu_xcom = f(
        &r("validation/tm8/xcom_lyso.json")["mu_per_cm"],
        "total_with_coherent",
    ) / 10.0;
    let base = |cr: &Value, pde: f64, sptr: f64, mu_mm: f64, window: [f64; 2]| Cfg {
        ly: f(cr, "ly_ph_per_mev"),
        pde,
        sptr_fwhm_ps: sptr,
        decay: decay_of(cr),
        rise_ns: f(cr, "tau_r_ps") * 1e-3,
        sensor_rise_ns: 0.2,
        bandwidth_mhz: f(&fixed, "bandwidth_mhz"),
        noise: 4.0 / 130.0,
        mu_mm,
        dt_ns: f(&fixed, "dt_ns"),
        tail_ratio: 0.0,
        crosstalk_p: 0.0,
        cherenkov: false,
        yield_sigma: 0.0,
        window,
        transit_scale: 1.0,
        light: 1.0,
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
                device: dev.into(),
                long: geom == "G3x3x20",
                meltmount: true,
                table: format!("target/ks6/optics_{geom}_full.json"),
                window_table: Some(format!(
                    "target/ks6/optics_{geom}_a{active:.0}_t0.20_n1.52.json"
                )),
                length_mm: 2.0 * list(&cr["half_sizes_mm"])[2],
                cfg: base(cr, f(d, "pde"), f(d, "sptr_fwhm_ps"), mu_xcom, [-2.0, 2.0]),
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
            device: text(p, "sipm").into(),
            long: geom == "G20",
            meltmount: true,
            table: format!("target/tm12/KS1{geom}_published_full.json"),
            window_table: None,
            length_mm: 2.0 * list(&k["geometry"][geom]["half_sizes_mm"])[2],
            cfg: base(cr, f(p, "pde"), f(p, "sptr_fwhm_ps"), mu_xcom, [-1.5, 2.0]),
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
            device: dev.into(),
            long: geom == "G3x3x20",
            meltmount: false,
            table: format!("target/tm12/{job}_published_{dev}.json"),
            window_table: None,
            length_mm: 2.0 * list(&k["geometry"][geom]["half_sizes_mm"])[2],
            cfg: base(
                cr,
                f(&k["setup"], "pde_420nm_at_12V_overvoltage"),
                f(&k["setup"]["devices"][dev], "sptr_fwhm_ps"),
                f(cr, "mu_per_cm") / 10.0,
                [-1.5, 2.0],
            ),
            seed: k["seed"].as_u64().expect("seed"),
            locked_events: r12["events_ks4"].as_u64().expect("events") as usize,
            recorded_ps: f(&r12["ks4"][id]["published_window"], "ctr_ps"),
        });
    }
    out
}

/// FWHM of a unit Gaussian convolved with an exponential of mean `r`, from the convolution on a
/// grid (the published SPTR is the FWHM of this curve, arXiv:2305.14855).
fn emg_fwhm(r: f64) -> f64 {
    if r == 0.0 {
        return FWHM_PER_SIGMA;
    }
    let h = 1e-3;
    let a = (-h / r).exp();
    let mut y = 0.0;
    let v: Vec<f64> = (0..((8.0 + 8.0 * r) / h) as usize)
        .map(|i| {
            let x = i as f64 * h - 6.0;
            y = a * y + (1.0 - a) * (-0.5 * x * x).exp();
            y
        })
        .collect();
    let half = 0.5 * v.iter().copied().fold(0.0, f64::max);
    let first = v.iter().position(|&x| x >= half).expect("rise");
    let last = v.iter().rposition(|&x| x >= half).expect("fall");
    (last - first) as f64 * h
}

const MAX_TAIL_BINS: usize = 10_000_000;

/// Histogram convolved with an exponential of mean `tau` [ns] (independent delay of each photon).
fn with_tail(h: &[(f64, f64)], tau: f64) -> Result<Hist, String> {
    if !tau.is_finite() || tau < 0.0 {
        return Err(format!("with_tail: tau must be finite and >= 0, got {tau}"));
    }
    if h.is_empty() {
        if tau == 0.0 {
            return Ok(Vec::new());
        }
        return Err("with_tail: empty histogram has no bin width for tail convolution".into());
    }
    if h.len() < 2 {
        return Err(format!(
            "with_tail: histogram needs at least 2 bins, got {}",
            h.len()
        ));
    }
    let w = h[1].0 - h[0].0;
    if !h[0].0.is_finite() || !w.is_finite() || w <= 0.0 {
        return Err(format!(
            "with_tail: bin width must be finite and > 0, got {w}"
        ));
    }
    if h.iter()
        .any(|&(t, c)| !t.is_finite() || !c.is_finite() || c < 0.0)
    {
        return Err("with_tail: histogram entries must be finite with counts >= 0".into());
    }
    let tol = 1e-6 * w;
    if h.windows(2).any(|p| {
        let dw = p[1].0 - p[0].0;
        !dw.is_finite() || (dw - w).abs() > tol
    }) {
        return Err("with_tail: histogram bins must be uniformly spaced".into());
    }
    if tau == 0.0 {
        return Ok(h.to_vec());
    }
    let extra_f = 12.0 * tau / w;
    if !extra_f.is_finite() || extra_f > MAX_TAIL_BINS as f64 {
        return Err(format!(
            "with_tail: {extra_f} tail bins exceeds limit {MAX_TAIL_BINS}"
        ));
    }
    let Some(total) = h.len().checked_add(extra_f as usize) else {
        return Err("with_tail: histogram length overflow".into());
    };
    let a = (-w / tau).exp();
    let mut y = 0.0;
    Ok((0..total)
        .map(|i| {
            y = a * y + (1.0 - a) * h.get(i).map_or(0.0, |b| b.1);
            (h[0].0 + i as f64 * w, y)
        })
        .collect())
}

/// Largest slope over amplitude [1/ns] of the model's single-cell pulse.
fn slope_over_amplitude(rise_ns: f64, fall_ns: f64, bandwidth_mhz: f64) -> Result<f64, String> {
    if !(rise_ns.is_finite() && fall_ns.is_finite() && bandwidth_mhz.is_finite()) {
        return Err("slope_over_amplitude: inputs must be finite".into());
    }
    if rise_ns <= 0.0 || fall_ns <= rise_ns || bandwidth_mhz <= 0.0 {
        return Err(format!(
            "slope_over_amplitude: invalid rise={rise_ns}, fall={fall_ns}, bw={bandwidth_mhz}"
        ));
    }
    let dt = 1e-3;
    let tau = 1e3 / (2.0 * std::f64::consts::PI * bandwidth_mhz);
    let (mut v, mut peak, mut slope) = (0.0_f64, 0.0_f64, 0.0_f64);
    for i in 0..10_000 {
        let t = (i as f64 + 0.5) * dt;
        let step = ((-t / fall_ns).exp() - (-t / rise_ns).exp() - v) / tau;
        v += step * dt;
        peak = peak.max(v);
        slope = slope.max(step);
    }
    if !(peak.is_finite() && peak > 0.0 && slope.is_finite() && slope > 0.0) {
        return Err("slope_over_amplitude: non-positive or non-finite pulse peak/slope".into());
    }
    let ratio = slope / peak;
    if !ratio.is_finite() {
        return Err("slope_over_amplitude: non-finite ratio".into());
    }
    Ok(ratio)
}

/// Sensor rise constant [ns] that gives the published single-cell slope.
fn rise_for_slope(target: f64, fall_ns: f64, bandwidth_mhz: f64) -> Result<f64, String> {
    if !(target.is_finite() && target > 0.0) {
        return Err(format!("rise_for_slope: invalid target {target}"));
    }
    let bw = bandwidth_mhz;
    if !(fall_ns.is_finite() && fall_ns > 0.0 && bw.is_finite() && bw > 0.0) {
        return Err("rise_for_slope: fall_ns and bandwidth_mhz must be finite and > 0".into());
    }
    let lo_init = 0.01;
    let hi_init = 1.5_f64.min(fall_ns * (1.0 - 1e-6));
    if lo_init >= hi_init {
        return Err(format!(
            "rise_for_slope: empty search bracket [{lo_init}, {hi_init}] for fall_ns={fall_ns}"
        ));
    }
    let s_lo = slope_over_amplitude(lo_init, fall_ns, bw)?;
    let s_hi = slope_over_amplitude(hi_init, fall_ns, bw)?;
    if !(s_hi..=s_lo).contains(&target) {
        return Err(format!(
            "rise_for_slope: target {target} outside [{s_hi}, {s_lo}] on [{lo_init}, {hi_init}]"
        ));
    }
    let (mut lo, mut hi) = (lo_init, hi_init);
    for _ in 0..40 {
        let m = 0.5 * (lo + hi);
        if slope_over_amplitude(m, fall_ns, bw)? > target {
            lo = m;
        } else {
            hi = m;
        }
    }
    Ok(0.5 * (lo + hi))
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

/// Leading-edge stamps `[event][threshold]` [ns] and the single-cell amplitude [mV].
fn scan(
    c: &Cfg,
    cx: &Ctx,
    n: &[u64],
    tr: &OpticalTransit,
    prompt: f64,
    noise_mv: f64,
    seed: u64,
) -> (Vec<Vec<Option<f64>>>, f64) {
    let mix = ArrivalMix::new(vec![(c.rise_ns, 1.0)], prompt)
        .and_then(|m| m.with_decay(c.decay.clone()))
        .expect("mixture");
    let fall = f(&cx.fixed, "sensor_fall_ns");
    let event = |(i, &n): (usize, &u64)| SensorPulseEvent {
        event_id: i,
        n_optical_photons: n,
        n_fired_or_pe: n,
        total_charge_pc: n as f64 * Q_PC,
        tau_rise_ns: c.sensor_rise_ns,
        tau_fall_ns: fall,
    };
    let s = SensorArtifact {
        sensor_id: "tm14".into(),
        effective_qe_or_pde: c.pde,
        operating_point: None,
        effective_gain: 1e6,
        tts_sigma_ns: 0.0,
        events: n.iter().enumerate().map(event).collect(),
    };
    let p = TimingParams {
        scint_rise_ns: c.rise_ns,
        scint_decay_ns: c.decay[0].0,
        transit_sigma_ns: c.sptr_fwhm_ps * 1e-3 / emg_fwhm(c.tail_ratio),
        sensor_rise_ns: c.sensor_rise_ns,
        sensor_fall_ns: fall,
        feedback_r_ohm: f(&cx.fixed, "feedback_r_ohm"),
        bandwidth_mhz: c.bandwidth_mhz,
        noise_rms_mv: noise_mv,
        le_threshold_mv: None,
        cfd_fraction: f(&cx.fixed, "cfd_fraction"),
        dt_ns: c.dt_ns,
    };
    let idx: Vec<usize> = (0..n.len()).collect();
    // P(>1.5)/P(>0.5) = 1 - exp(-lambda) for the Poisson branching of the model
    let av = AvalancheNoise {
        crosstalk_lambda: -(-c.crosstalk_p).ln_1p(),
        ..Default::default()
    };
    let r = run_timing_sensor_scan(&s, &idx, "tm14", &p, tr, &mix, &av, &cx.thr, seed);
    let r = r.expect("scan");
    (r.t_le_scan_ns, r.artifact.summary.single_pe_amplitude_mv)
}

struct Stamps {
    /// `[threshold][event]` [ns]
    t: Vec<Vec<f64>>,
    mean_pe: f64,
    mean_depth_mm: f64,
}

fn stamps(c: &Cfg, st: &State, events: usize, seed: u64, cx: &Ctx) -> Stamps {
    let quiet = Cfg {
        crosstalk_p: 0.0,
        ..c.clone()
    };
    let instant = OpticalTransit::instant();
    let noise = c.noise * scan(&quiet, cx, &[1], &instant, 0.0, 0.0, 1).1;
    let energy = f(&cx.fixed, "energy_mev");
    let scint = energy * c.ly * c.pde;
    let prompt = if c.cherenkov {
        CHERENKOV.0 * CHERENKOV.1
    } else {
        0.0
    };
    let tail = c.tail_ratio * c.sptr_fwhm_ps * 1e-3 / emg_fwhm(c.tail_ratio);
    let nslice = st.slices.len();
    let mut rng = Rng::new(mix64(seed, 0));
    let mut yield_rng = Rng::new(mix64(seed, 0xD1E1D)); // own stream: the base case is TM.12
    let mut by_slice: Vec<Vec<(u64, f64)>> = vec![Vec::new(); nslice];
    let (mut pe, mut depth) = (0.0, 0.0);
    for _ in 0..events {
        let d = sample_depth_mm(rng.next_f64(), c.mu_mm, st.length_mm);
        let k = depth_slice(d, st.length_mm, nslice);
        let mut y = 1.0;
        if c.yield_sigma > 0.0 {
            y = loop {
                let g = yield_rng.next_normal(0.0, 1.0);
                if (c.window[0]..=c.window[1]).contains(&g) {
                    break 1.0 + c.yield_sigma * g;
                }
            };
        }
        // same order of the factors as TM.12, so that the base case is identical to the last bit
        let lce = st.slices[k].0 * c.light;
        let n = rng.next_poisson(energy * c.ly * lce * c.pde * y + prompt * lce);
        pe += n as f64;
        depth += d;
        by_slice[k].push((n, flight_ns(d)));
    }
    let mut out = vec![Vec::new(); cx.thr.len()];
    for (k, evs) in by_slice.iter().enumerate().filter(|(_, e)| !e.is_empty()) {
        let n: Vec<u64> = evs.iter().map(|e| e.0).collect();
        let mut h = st.slices[k].1.clone();
        let tr = if h.is_empty() {
            instant.clone()
        } else {
            if c.transit_scale != 1.0 {
                h.iter_mut().for_each(|b| b.0 *= c.transit_scale);
            }
            if tail > 0.0 {
                h = with_tail(&h, tail).expect("with_tail");
            }
            OpticalTransit::from_hist(&h).expect("hist")
        };
        let frac = prompt / (scint + prompt);
        let (r, _) = scan(c, cx, &n, &tr, frac, noise, mix64(seed, k as u64 + 1));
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
        mean_pe: pe / events as f64,
        mean_depth_mm: depth / events as f64,
    }
}

/// CTR [ps] as 2.355 sqrt(2) times the clipped standard deviation (the model's definition).
fn ctr_sd(t: &[f64]) -> Option<f64> {
    spread(t).map(|v| v.ctr_fwhm_ps)
}

/// Best centred-Gaussian sigma on a half-histogram `h` (bin width `w`) within `[0.3*sd, 1.5*sd]`.
/// Returns `None` if inputs are invalid, `h` has no positive counts, or the optimum hits a bound.
fn fit_gauss_sigma(h: &[f64], w: f64, sd: f64) -> Option<f64> {
    if !(w.is_finite() && w > 0.0 && sd.is_finite() && sd > 0.0) {
        return None;
    }
    if h.iter().any(|&y| !y.is_finite() || y < 0.0) || !h.iter().any(|&y| y > 0.0) {
        return None;
    }
    // squared residual at width s with the best amplitude
    let cost = |s: f64| {
        let g = |k: usize| (-0.5 * ((k as f64 + 0.5) * w / s).powi(2)).exp();
        let (mut hg, mut gg, mut hh) = (0.0, 0.0, 0.0);
        for (k, y) in h.iter().enumerate() {
            hg += y * g(k);
            gg += g(k) * g(k);
            hh += y * y;
        }
        if !gg.is_finite() || gg <= 0.0 {
            return f64::INFINITY;
        }
        hh - hg * hg / gg
    };
    let (lo_init, hi_init) = (0.3 * sd, 1.5 * sd);
    let (mut lo, mut hi) = (lo_init, hi_init);
    for _ in 0..60 {
        let (a, b) = (lo + 0.382 * (hi - lo), lo + 0.618 * (hi - lo));
        if cost(a) < cost(b) {
            hi = b;
        } else {
            lo = a;
        }
    }
    let s = 0.5 * (lo + hi);
    let tol = 1e-4 * (hi_init - lo_init);
    let c_s = cost(s);
    if !s.is_finite()
        || !c_s.is_finite()
        || s - lo_init <= tol
        || hi_init - s <= tol
        || !(c_s < cost(lo_init) && c_s < cost(hi_init))
    {
        return None;
    }
    Some(s)
}

/// CTR [ps] read as in the experiments: histogram of the time difference of two identical
/// detectors, least-squares Gaussian (centred, the difference is symmetric), FWHM of the fit.
/// Pairs are random events of the same set, eight partners per event.
fn ctr_gauss_fit(t: &[f64]) -> Option<f64> {
    let sd = ctr_sd(t)? / FWHM_PER_SIGMA;
    if !sd.is_finite() || sd <= 0.0 {
        return None;
    }
    let mut rng = Rng::new(0x9A55);
    let w = sd / 10.0;
    let mut h = vec![0.0_f64; 50]; // |difference| up to 5 standard deviations
    for (i, a) in t.iter().enumerate() {
        for _ in 0..8 {
            let j = ((rng.next_f64() * t.len() as f64) as usize).min(t.len() - 1);
            let diff = (a - t[j]).abs();
            if i != j && diff.is_finite() {
                let k = (diff * 1e3 / w) as usize;
                if k < h.len() {
                    h[k] += 1.0;
                }
            }
        }
    }
    fit_gauss_sigma(&h, w, sd).map(|s| FWHM_PER_SIGMA * s)
}

type Metric = fn(&[f64]) -> Option<f64>;

/// Choose the threshold with the smallest finite CTR among those with >50% efficiency on `sel`,
/// then evaluate that fixed threshold on the independent `ev` set without re-gating on >50%.
fn select_and_eval(
    sel: &[Vec<f64>],
    ev: &[Vec<f64>],
    thr: &[f64],
    events: usize,
    m: Metric,
) -> Result<(f64, f64), String> {
    if sel.len() != thr.len() || ev.len() != thr.len() {
        return Err("select_and_eval: threshold/stamp length mismatch".into());
    }
    let k = (0..thr.len())
        .filter_map(|k| {
            if sel[k].len().saturating_mul(2) <= events {
                return None;
            }
            let v = m(&sel[k])?;
            v.is_finite().then_some((k, v))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .ok_or_else(|| "no selectable threshold".to_string())?
        .0;
    let val = m(&ev[k])
        .filter(|v| v.is_finite())
        .ok_or_else(|| format!("evaluation CTR unavailable at threshold {}", thr[k]))?;
    Ok((val, thr[k]))
}

/// CTR with the threshold chosen on an independent set (TM.12), for both definitions.
fn evaluate(c: &Cfg, st: &State, events: usize, seed: u64, cx: &Ctx) -> Value {
    let sel = stamps(c, st, events, mix64(seed, 0x5E1E_C7ED), cx);
    let ev = stamps(c, st, events, seed, cx);
    let sd = select_and_eval(&sel.t, &ev.t, &cx.thr, events, ctr_sd).expect("sd ctr");
    let fit = select_and_eval(&sel.t, &ev.t, &cx.thr, events, ctr_gauss_fit).expect("fit ctr");
    json!({"ctr_ps": sd.0, "thr_spe": sd.1, "fit_ctr_ps": fit.0, "fit_thr_spe": fit.1,
        "mean_pe": ev.mean_pe})
}

/// Published direct crosstalk probability of a device, `None` without a source.
fn crosstalk_of(p: &Point) -> Option<f64> {
    match (p.set, p.device.as_str()) {
        ("KS.4", _) => Some(0.265 + (15.5 - 12.0) / 4.0 * (0.348 - 0.265)),
        ("KS.6", "E") => Some(0.23),
        ("KS.1", d) if d.starts_with("FBK NUV-HD") => Some(0.23),
        ("KS.1", d) if d.starts_with("HPK S13360") => Some(0.06),
        _ => None,
    }
}

const CANDIDATES: [&str; 15] = [
    "gauss_fit",
    "sptr_tail_r1",
    "sptr_tail_r3",
    "sptr_with_noise",
    "chain",
    "group_velocity",
    "lte_073",
    "window_200um",
    "cherenkov",
    "rise_20ps",
    "crosstalk",
    "crosstalk_bracket",
    "photopeak",
    "sum_central",
    "sum_edge",
];

/// Whether the candidate's CTR is read from the Gaussian fit.
fn uses_fit(name: &str) -> bool {
    matches!(name, "gauss_fit" | "sum_central" | "sum_edge")
}

/// Inputs and light table of a point under a candidate; `None` = same run as the base.
fn apply(name: &str, p: &Point) -> Option<(Cfg, String)> {
    let mut c = p.cfg.clone();
    let mut table = p.table.clone();
    let chain = |c: &mut Cfg| match p.set {
        "KS.1" => {
            c.sensor_rise_ns = 0.4;
            c.bandwidth_mhz = 1500.0;
            c.noise = 1.07 / 40.0;
        }
        "KS.4" => c.bandwidth_mhz = 2000.0,
        _ => {
            let r = rise_for_slope(SLOPE_OVER_AMPLITUDE, 2.0, c.bandwidth_mhz);
            c.sensor_rise_ns = r.expect("rise_for_slope");
        }
    };
    let lso = p.set == "KS.1" && p.cfg.rise_ns < 0.012;
    match name {
        "sptr_tail_r1" => c.tail_ratio = 1.0,
        "sptr_tail_r3" => c.tail_ratio = 3.0,
        "sptr_with_noise" => {
            c.sptr_fwhm_ps = (c.sptr_fwhm_ps.powi(2) - NOISE_JITTER_PS.powi(2)).sqrt();
        }
        "chain" => chain(&mut c),
        "group_velocity" => c.transit_scale = 1.07,
        "lte_073" if p.meltmount && !p.long => c.light = 0.73 / 0.789,
        "window_200um" => table = p.window_table.clone()?,
        "cherenkov" => c.cherenkov = true,
        "rise_20ps" if lso => c.rise_ns = 0.020,
        "crosstalk" => c.crosstalk_p = crosstalk_of(p)?,
        "crosstalk_bracket" => c.crosstalk_p = crosstalk_of(p).unwrap_or(0.23),
        "photopeak" => c.yield_sigma = YIELD_SIGMA,
        "sum_central" | "sum_edge" => {
            chain(&mut c);
            c.crosstalk_p = crosstalk_of(p).unwrap_or(0.0);
            c.yield_sigma = YIELD_SIGMA;
            c.cherenkov = true;
            if name == "sum_edge" {
                c.ly *= 0.90;
                c.pde *= 0.95;
                if p.meltmount && !p.long {
                    c.light = 0.73 / 0.789;
                }
                if lso {
                    c.rise_ns = 0.020;
                }
                c.sptr_fwhm_ps += match p.set {
                    "KS.6" => 2.0,
                    _ if p.device.starts_with("FBK") => 6.0,
                    _ => 0.0,
                };
            }
        }
        _ => return None,
    }
    Some((c, table))
}

fn criteria_thresholds(cr: &Value) -> Vec<f64> {
    list(&cr["base"]["thresholds_spe"])
}

/// Base and candidates at every point of a set. Finished points are kept in `target/tm14/`.
fn run(pts: &[Point], cr: &Value) -> Value {
    let cx = context("", criteria_thresholds(cr));
    let events = f(&cr["base"], "events") as usize;
    std::fs::create_dir_all("target/tm14").expect("mkdir");
    let mut out = json!({});
    for p in pts {
        let path = format!("target/tm14/{}.json", p.id);
        if std::path::Path::new(&path).exists() {
            let kept = read(&path);
            assert_eq!(kept["criteria"], *cr, "{path}: other criteria, delete it");
            out[&p.id] = kept["runs"].clone();
            continue;
        }
        let st = state(&p.table, p.length_mm);
        // the locked scan starts at 0.5 photoelectrons (TM.8)
        let locked =
            list(&read("validation/tm8/criteria_tm8.json")["estimator"]["threshold_scan_spe"]);
        let old = context("", locked);
        let got = f(
            &evaluate(&p.cfg, &st, p.locked_events, p.seed, &old),
            "ctr_ps",
        );
        assert!(
            (got - p.recorded_ps).abs() < 1e-6,
            "{}: recorded centre not reproduced, {got} {}",
            p.id,
            p.recorded_ps
        );
        let base = evaluate(&p.cfg, &st, events, p.seed, &cx);
        println!("{} base {}", p.id, base);
        let mut runs = json!({"base": base, "recorded_ps": p.recorded_ps});
        for name in CANDIDATES {
            runs[name] = match apply(name, p) {
                None => runs["base"].clone(),
                Some((c, table)) => {
                    let s = if table == p.table {
                        st.clone()
                    } else {
                        state(&table, p.length_mm)
                    };
                    evaluate(&c, &s, events, p.seed, &cx)
                }
            };
            println!("{} {name} {}", p.id, runs[name]);
        }
        write(&path, &json!({"criteria": cr, "runs": runs}));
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

/// CTR of every point under a candidate, as read by its definition.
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

/// Deviations of one candidate and the ratio deviations of the (long, short) pairs.
fn score(runs: &Value, name: &str, meas: &Map<String, Value>, pairs: &[(&str, &str)]) -> Value {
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
        "median_abs": med_abs(&all), "max_abs": max_abs(&all),
        "short_median": median(&of(false)), "short_median_abs": med_abs(&of(false)),
        "short_max_abs": max_abs(&of(false)), "long_median": median(&of(true)),
        "long_max_abs": max_abs(&of(true)), "short_change": change(false),
        "long_change": change(true), "length_ratio_dev": ratio,
        "length_ratio_median_abs": med_abs(&r), "length_ratio_max_abs": max_abs(&r),
        "length_ratio_within_15pct": r.iter().filter(|x| x.abs() <= 0.15).count()
    })
}

/// Rules S1-S4 of the criteria.
fn selection_rules(s: &Value, base: &Value) -> Value {
    json!({
        "S1": f(s, "short_median_abs") <= 0.10 && f(s, "short_max_abs") <= 0.20,
        "S2": f(s, "long_max_abs") <= 0.10,
        "S3": f(s, "length_ratio_max_abs") <= 0.15,
        "S4": f(s, "median_abs") < f(base, "median_abs"),
    })
}

/// Rules A1-A3 of the criteria.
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

/// Single-candidate statement of the criteria from the median change of the short points.
fn size_note(change: f64) -> &'static str {
    if change < 0.0 {
        "TERS_YON"
    } else if change < 0.05 {
        "KUCUK"
    } else {
        "YETERLI_BUYUKLUK"
    }
}

fn select() {
    let cr = read(CRITERIA);
    let runs = run(&points("", false), &cr);
    let cx = context("", criteria_thresholds(&cr));
    let meas = measured(&[
        "validation/ks1/comparison_ks1.json",
        "validation/ks4/comparison_ks4.json",
    ]);
    let pairs = [("P11", "P10"), ("S3", "S2")];
    let base = score(&runs, "base", &meas, &pairs);
    let mut cands = json!({});
    let mut passed = Vec::new();
    for name in CANDIDATES {
        let mut s = score(&runs, name, &meas, &pairs);
        s["rules"] = selection_rules(&s, &base);
        s["size"] = json!(size_note(f(&s, "short_change")));
        s["sourced"] = cr["candidates"][name]["sourced"].clone();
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
    write(
        SELECTION,
        &json!({"task": "TM.14", "status": "POST-HOC secim: yalniz KS.1 ve KS.4; KS.6 olcumu okunmadi",
            "criteria": cr, "base": base, "candidates": cands, "passed": passed,
            "clue_P7": clue(&cx, &cr), "runs": runs}),
    );
}

/// The TM.13 hint at P7: SPTR and photon spread counted once and twice, and the authors' chain.
fn clue(cx: &Ctx, cr: &Value) -> Value {
    let pts = points("", false);
    let p = pts.iter().find(|p| p.id == "P7").expect("P7");
    let st = state(&p.table, p.length_mm);
    let mut flat = st.clone();
    flat.slices.iter_mut().for_each(|s| s.1.clear());
    let events = f(&cr["base"], "events") as usize;
    let go = |c: &Cfg, s: &State| evaluate(c, s, events, p.seed, cx);
    let mut c39 = p.cfg.clone();
    c39.sptr_fwhm_ps = 39.0 * FWHM_PER_SIGMA;
    let mut authors = c39.clone();
    authors.sensor_rise_ns = 0.4;
    authors.bandwidth_mhz = 1500.0;
    authors.noise = 1.07 / 40.0;
    authors.light = 0.73 / 0.789;
    // added after the first selection run: size of the seed scatter, and the authors' chain with
    // the SPTR switched off (their figure: 56 ps, second hand)
    let mut no_sptr = authors.clone();
    no_sptr.sptr_fwhm_ps = 0.0;
    let mut cherenkov = p.cfg.clone();
    cherenkov.cherenkov = true;
    let seeds = |c: &Cfg| {
        let v: Vec<f64> = (1..=8)
            .map(|k| evaluate(c, &st, events, mix64(p.seed, 900 + k), cx))
            .map(|r| f(&r, "ctr_ps"))
            .collect();
        let m = v.iter().sum::<f64>() / 8.0;
        let var = v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / 7.0;
        json!({"mean_ps": m, "sd_ps": var.sqrt(), "seeds": 8})
    };
    let v = json!({
        "added_after_first_run": {
            "base_seed_scatter": seeds(&p.cfg),
            "cherenkov_seed_scatter": seeds(&cherenkov),
            "authors_inputs_no_sptr_ray_traced_transit": go(&no_sptr, &st),
            "authors_mc_no_sptr_ps_second_hand": 56.0
        },
        "sigma39_with_ray_traced_transit": go(&c39, &st),
        "sigma39_instant_optics": go(&c39, &flat),
        "base": go(&p.cfg, &st),
        "sptr_only_instant_optics": go(&p.cfg, &flat),
        "authors_inputs_instant_optics": go(&authors, &flat),
        "authors_mc_ps_second_hand": 60.0, "measured_ps": 63.0
    });
    println!("P7 hint: {v}");
    v
}

fn audit() {
    let cr = read(CRITERIA);
    let sel = read(SELECTION);
    assert_eq!(sel["criteria"], cr, "selection made with other criteria");
    // the locked prediction also has points without a measurement (KS.6: twelve centres, ten measured)
    let ids = cr["split"]["audit"].as_array().expect("audit");
    let mut pts = points("", true);
    pts.retain(|p| ids.contains(&json!(p.id)));
    assert_eq!(pts.len(), ids.len(), "audit points");
    let runs = run(&pts, &cr);
    let meas = measured(&["validation/ks6/comparison_ks6.json"]);
    let pairs = [
        ("A20", "A3"),
        ("B20", "B3"),
        ("C20", "C3"),
        ("D20", "D3"),
        ("E20", "E3"),
    ];
    let base = score(&runs, "base", &meas, &pairs);
    let mut cands = json!({});
    let mut proposal = Vec::new();
    for name in CANDIDATES {
        let mut s = score(&runs, name, &meas, &pairs);
        s["rules"] = audit_rules(&s, &base);
        s["passed"] = json!(all_true(&s["rules"]));
        let picked = &sel["candidates"][name];
        let ok = picked["passed"] == json!(true)
            && s["passed"] == json!(true)
            && picked["sourced"] == json!(true);
        println!(
            "{name}: short {:+.3} ({:+.3}) long {:+.3} ({:+.3}) {} selected {}",
            f(&s, "short_median"),
            f(&s, "short_change"),
            f(&s, "long_median"),
            f(&s, "long_change"),
            s["rules"],
            picked["passed"]
        );
        if ok {
            proposal.push(name);
        }
        cands[name] = s;
    }
    let verdict = if proposal.is_empty() {
        "BULUNAMADI".to_string()
    } else {
        proposal.join(", ")
    };
    println!("verdict: {verdict}");
    let mut selection = sel.clone();
    for k in ["criteria", "runs", "clue_P7", "task", "status"] {
        selection.as_object_mut().expect("object").remove(k);
    }
    write(
        RESULTS,
        &json!({"task": "TM.14",
            "status": "POST-HOC tani, dogrulama degildir; KS.1, KS.4 ve KS.6 FAIL kalir, model degismedi",
            "verdict": verdict, "proposal": proposal, "selection": selection,
            "audit": {"base": base, "candidates": cands}, "clue_P7": sel["clue_P7"],
            "code_checks": read(CHECKS)["checks"], "runs_ks6": runs}),
    );
}

/// K1 and K2: CTR [ps] of single prompt photoelectrons over sqrt(2) x SPTR FWHM, both definitions.
fn single_photon_ratio(root: &str, events: usize) -> [f64; 2] {
    let p = points(root, false).remove(6);
    let c = Cfg {
        sptr_fwhm_ps: 100.0,
        ..p.cfg
    };
    let cx = context(root, vec![0.5]);
    let instant = OpticalTransit::instant();
    let (r, _) = scan(&c, &cx, &vec![1; events], &instant, 1.0, 0.0, 77);
    let t: Vec<f64> = r.iter().map(|e| e[0].expect("crossed")).collect();
    [ctr_sd, ctr_gauss_fit].map(|m: Metric| m(&t).expect("ctr") / (100.0 * 2f64.sqrt()))
}

fn check() {
    let mut pts = points("", false);
    let long = pts.remove(10);
    let p8 = pts.remove(7);
    let [k1, k2] = single_photon_ratio("", 40_000);
    let st = state(&long.table, long.length_mm);
    let cx = context("", vec![1.0]);
    let s = stamps(&long.cfg, &st, 24_000, 5, &cx);
    // expected photoelectrons: light collection weighted with the exact slice probabilities
    let (mu, l, n) = (long.cfg.mu_mm, long.length_mm, st.slices.len());
    let edge = |k: usize| (-mu * l * k as f64 / n as f64).exp();
    let lce: f64 = (0..n)
        .map(|k| (edge(k) - edge(k + 1)) / (1.0 - edge(n)) * st.slices[k].0)
        .sum();
    let k3 = s.mean_pe / (0.511 * long.cfg.ly * long.cfg.pde * lce);
    let k4 = s.mean_depth_mm / mean_depth_mm(mu, l);
    let st8 = state(&p8.table, p8.length_mm);
    let at = |dt_ns: f64| {
        let c = Cfg {
            dt_ns,
            noise: 0.0,
            ..p8.cfg.clone()
        };
        ctr_sd(&stamps(&c, &st8, 6000, 5, &cx).t[0]).expect("ctr")
    };
    let k5 = at(0.0025) / at(0.01);
    let fall = f(&cx.fixed, "sensor_fall_ns");
    let slope = |r: f64, b: f64| slope_over_amplitude(r, fall, b).expect("slope");
    let rise_ks6 = rise_for_slope(SLOPE_OVER_AMPLITUDE, fall, 3000.0).expect("rise");
    let one =
        |v: f64, limit: f64| json!({"ratio": v, "limit": limit, "ok": (v - 1.0).abs() <= limit});
    let v = json!({"checks": {
        "K1_units": one(k1, 0.03), "K2_two_detectors": one(k2, 0.03),
        "K3_photon_count": one(k3, 0.005), "K4_depth": one(k4, 0.01),
        "K5_time_step": one(k5, 0.01),
        "pulse_slope_over_amplitude_per_ns": {
            "published_ks6": SLOPE_OVER_AMPLITUDE, "model": slope(0.2, 3000.0),
            "ks1_chain": slope(0.4, 1500.0),
            "rise_ns_matching_ks6": rise_ks6}}});
    println!("{}", serde_json::to_string_pretty(&v).expect("json"));
    write(CHECKS, &v);
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("check") => check(),
        Some("select") => select(),
        Some("audit") => audit(),
        _ => {
            eprintln!("usage: tm14_ctr check|select|audit");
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
    fn one_photon_gives_sqrt2_times_the_published_fwhm() {
        for r in single_photon_ratio(&root(), 20_000) {
            assert!((r - 1.0).abs() < 0.03, "{r}");
        }
    }

    #[test]
    fn gaussian_fit_equals_the_standard_deviation_only_without_tails() {
        let mut rng = Rng::new(3);
        let g: Vec<f64> = (0..20_000).map(|_| rng.next_normal(1.0, 0.03)).collect();
        let r = ctr_gauss_fit(&g).unwrap() / ctr_sd(&g).unwrap();
        assert!((r - 1.0).abs() < 0.02, "{r}");
        let tailed: Vec<f64> = g
            .iter()
            .enumerate()
            .map(|(i, t)| if i % 20 == 0 { t + 0.08 } else { *t })
            .collect();
        assert!(ctr_gauss_fit(&tailed).unwrap() < 0.97 * ctr_sd(&tailed).unwrap());
    }

    #[test]
    fn tail_keeps_the_fwhm_definition() {
        assert!((emg_fwhm(1e-6) - FWHM_PER_SIGMA).abs() < 0.01);
        // far tail: the FWHM grows but stays below that of the variance sum
        for r in [1.0, 3.0] {
            let w = emg_fwhm(r);
            assert!(w > FWHM_PER_SIGMA && w < FWHM_PER_SIGMA * (1.0 + r * r).sqrt());
        }
        let h: Hist = (0..100)
            .map(|i| (i as f64 * 0.001, f64::from(i == 10)))
            .collect();
        let t = with_tail(&h, 0.02).expect("with_tail");
        let n: f64 = t.iter().map(|b| b.1).sum();
        let mean = t.iter().map(|b| b.0 * b.1).sum::<f64>() / n;
        assert!(
            (n - 1.0).abs() < 1e-3 && (mean - 0.030).abs() < 1e-3,
            "{n} {mean}"
        );
    }

    #[test]
    fn sensor_rise_reproduces_the_published_slope() {
        let r = rise_for_slope(SLOPE_OVER_AMPLITUDE, 2.0, 3000.0).expect("rise");
        let s = slope_over_amplitude(r, 2.0, 3000.0).expect("slope");
        assert!((s / SLOPE_OVER_AMPLITUDE - 1.0).abs() < 1e-3, "{r} {s}");
    }

    #[test]
    fn slope_and_rise_reject_invalid_or_unbracketed_inputs() {
        // Degenerate or non-finite inputs to slope_over_amplitude must error, not return NaN.
        for (rise, fall, bw) in [
            (2.0, 2.0, 3000.0),
            (3.0, 2.0, 3000.0),
            (0.0, 2.0, 3000.0),
            (-0.1, 2.0, 3000.0),
            (0.2, 2.0, 0.0),
            (0.2, 2.0, -500.0),
            (f64::NAN, 2.0, 3000.0),
            (0.2, f64::INFINITY, 3000.0),
        ] {
            assert!(
                slope_over_amplitude(rise, fall, bw).is_err(),
                "expected Err for ({rise}, {fall}, {bw})"
            );
        }
        // Low bandwidth (e.g. 150 MHz, where peak attenuation keeps slope/peak < 1.93 / ns even
        // as rise -> 0) cannot reach SLOPE_OVER_AMPLITUDE; must not silently clamp to 0.01 ns.
        assert!(slope_over_amplitude(0.01, 2.0, 150.0).expect("slope") < SLOPE_OVER_AMPLITUDE);
        assert!(rise_for_slope(SLOPE_OVER_AMPLITUDE, 2.0, 150.0).is_err());
        // Target above the lower-bound (0.01 ns) slope must not silently clamp to 0.01 ns.
        assert!(rise_for_slope(100.0, 2.0, 3000.0).is_err());
        // Target below the upper-bound (1.5 ns) slope must not silently clamp to 1.5 ns.
        assert!(rise_for_slope(0.05, 2.0, 3000.0).is_err());
        // Invalid targets or empty search bracket (fall_ns <= 0.01) must error.
        assert!(rise_for_slope(0.0, 2.0, 3000.0).is_err());
        assert!(rise_for_slope(f64::NAN, 2.0, 3000.0).is_err());
        assert!(rise_for_slope(SLOPE_OVER_AMPLITUDE, 0.005, 3000.0).is_err());
    }

    #[test]
    fn with_tail_guards_short_histograms_and_bad_tau_or_width() {
        assert!(with_tail(&[], 0.02).is_err());
        assert!(with_tail(&[], 0.0).expect("instant").is_empty());
        assert!(with_tail(&[(0.01, 1.0)], 0.02).is_err());
        assert!(with_tail(&[(0.01, 1.0), (0.01, 1.0)], 0.02).is_err());
        assert!(with_tail(&[(0.02, 1.0), (0.01, 1.0)], 0.02).is_err());
        assert!(with_tail(&[(0.001, 1.0), (0.002, 1.0), (0.005, 1.0)], 0.02).is_err());
        assert!(with_tail(&[(0.001, -1.0), (0.002, 1.0)], 0.02).is_err());
        let h: Hist = vec![(0.001, 0.0), (0.002, 1.0), (0.003, 0.0)];
        assert!(with_tail(&h, -0.01).is_err());
        assert!(with_tail(&h, f64::NAN).is_err());
        assert!(with_tail(&h, f64::INFINITY).is_err());
        assert!(with_tail(&h, 1e9).is_err());
        assert_eq!(with_tail(&h, 0.0).expect("zero tau"), h);
    }

    #[test]
    fn ctr_gauss_fit_rejects_zero_non_finite_and_boundary_clamped_fits() {
        assert_eq!(ctr_gauss_fit(&[1.0; 100]), None);
        let mut with_nan = [1.0; 100];
        with_nan[0] = f64::NAN;
        assert_eq!(ctr_gauss_fit(&with_nan), None);
        assert_eq!(fit_gauss_sigma(&[10.0, 5.0, 1.0], 0.0, 10.0), None);
        assert_eq!(fit_gauss_sigma(&[10.0, 5.0, 1.0], 1.0, 0.0), None);
        assert_eq!(fit_gauss_sigma(&[10.0, 5.0, 1.0], 1.0, f64::NAN), None);
        // 80% narrow core (1 ps) + 20% at +-20 ps (all within 5*sd=45 ps, unclipped): best
        // Gaussian sigma (~1.4 ps) < 0.3 * sd (~3.8 ps), so the fit must not clamp to the bound.
        let mut rng = Rng::new(42);
        let narrow_core: Vec<f64> = (0..20_000)
            .map(|i| {
                let shift = match i % 10 {
                    0 => 0.020,
                    5 => -0.020,
                    _ => 0.0,
                };
                rng.next_normal(1.0 + shift, 0.001)
            })
            .collect();
        assert!(ctr_sd(&narrow_core).is_some_and(|v| v.is_finite() && v > 0.0));
        assert_eq!(ctr_gauss_fit(&narrow_core), None);
        // Flat histogram pushes Gaussian width to the upper bound (1.5 * sd) -> must return None.
        assert_eq!(fit_gauss_sigma(&[100.0; 50], 1.0, 10.0), None);
        assert_eq!(fit_gauss_sigma(&[0.0; 50], 1.0, 10.0), None);
    }

    #[test]
    fn select_and_eval_filters_negative_nan_and_handles_borderline_efficiency() {
        fn neg_nan_60(ts: &[f64]) -> Option<f64> {
            if ts.len() == 60 {
                Some(-f64::NAN)
            } else {
                Some(50.0)
            }
        }
        assert!((-f64::NAN).total_cmp(&50.0).is_lt());
        let sel_nan = [vec![0.0; 60], vec![0.0; 80]];
        let ev_nan = [vec![0.0; 60], vec![0.0; 80]];
        let got = select_and_eval(&sel_nan, &ev_nan, &[0.5, 1.0], 100, neg_nan_60).expect("ok");
        assert!(
            (got.0 - 50.0).abs() < 1e-12 && (got.1 - 1.0).abs() < 1e-12,
            "{got:?}"
        );

        // Borderline >50% on `sel` (51/100) dropping to <=50% on `ev` (50/100) must not panic.
        let mut rng = Rng::new(7);
        let sample = |n: usize, sigma: f64, r: &mut Rng| -> Vec<f64> {
            (0..n).map(|_| r.next_normal(1.0, sigma)).collect()
        };
        let sel = [sample(51, 0.010, &mut rng), sample(90, 0.050, &mut rng)];
        let ev = [sample(50, 0.010, &mut rng), sample(90, 0.050, &mut rng)];
        let (ctr, chosen) = select_and_eval(&sel, &ev, &[0.5, 1.0], 100, ctr_sd).expect("ok");
        assert!((chosen - 0.5).abs() < 1e-12, "{chosen}");
        assert!(ctr.is_finite() && ctr > 0.0, "{ctr}");

        // Too few stamps on `ev` or no >50% threshold on `sel` returns Err instead of panicking.
        let ev_empty = [vec![1.0; 5], sample(90, 0.050, &mut rng)];
        assert!(select_and_eval(&sel, &ev_empty, &[0.5, 1.0], 100, ctr_sd).is_err());
        let sel_low = [sample(50, 0.010, &mut rng), sample(40, 0.050, &mut rng)];
        assert!(select_and_eval(&sel_low, &ev, &[0.5, 1.0], 100, ctr_sd).is_err());
    }

    /// Criteria, code and record describe the same candidates and the same verdict.
    #[test]
    fn recorded_results_follow_from_the_criteria() {
        let r = |p: &str| read(&format!("{}{p}", root()));
        let (cr, sel, res) = (r(CRITERIA), r(SELECTION), r(RESULTS));
        assert_eq!(sel["criteria"], cr);
        let names: Vec<&String> = cr["candidates"].as_object().unwrap().keys().collect();
        assert_eq!(names.len(), CANDIDATES.len());
        assert!(sel["runs"].as_object().unwrap().keys().all(|k| {
            let c = k.as_bytes()[0];
            c == b'P' || c == b'S'
        }));
        let mut proposal = Vec::new();
        for name in CANDIDATES {
            let (s, a) = (&sel["candidates"][name], &res["audit"]["candidates"][name]);
            assert_eq!(s["rules"], selection_rules(s, &sel["base"]), "{name}");
            assert_eq!(a["rules"], audit_rules(a, &res["audit"]["base"]), "{name}");
            let sourced = cr["candidates"][name]["sourced"] == json!(true);
            if all_true(&s["rules"]) && all_true(&a["rules"]) && sourced {
                proposal.push(name);
            }
        }
        assert_eq!(res["proposal"], json!(proposal));
        assert_eq!(res["verdict"] == json!("BULUNAMADI"), proposal.is_empty());
    }
}
