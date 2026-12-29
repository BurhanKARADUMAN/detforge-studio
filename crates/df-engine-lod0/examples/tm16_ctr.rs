//! TM.16 (POST-HOC): runs the candidates of `validation/tm15/criteria_tm15.json` in the order in
//! which they were written there. Rules, limits, points and seeds are those of TM.14; nothing is
//! calibrated to a measured CTR and the model sources are unchanged.
//!
//!   cargo run --release -p df-optics --example tm16_lce
//!   cargo run --release -p df-engine-lod0 --example tm16_ctr -- check
//!   cargo run --release -p df-engine-lod0 --example tm16_ctr -- run <candidate>...  (KS.1, KS.4)
//!   cargo run --release -p df-engine-lod0 --example tm16_ctr -- select
//!   cargo run --release -p df-engine-lod0 --example tm16_ctr -- audit               (KS.6)
//!
//! The event loop of the library is repeated here with the same random streams, because two
//! candidates need what it does not offer: a prompt yield that fluctuates from event to event and
//! a waveform sampled at 20 GS/s. `check` compares both; the base case must give the recorded
//! centres within 1e-6 ps. `run` and `select` do not open the KS.6 measurement.
use df_core::Rng;
use df_engine_lod0::doi::{depth_slice, flight_ns, sample_depth_mm};
use df_engine_lod0::timing::{spread, ArrivalMix};
use rayon::prelude::*;
use serde_json::{json, Map, Value};

const FWHM_PER_SIGMA: f64 = 2.354_820_045;
const CRITERIA: &str = "validation/tm15/criteria_tm15.json";
const CHECKS: &str = "validation/tm15/checks_tm16.json";
const SELECTION: &str = "validation/tm15/selection_tm16.json";
const RESULTS: &str = "validation/tm15/results_tm15.json";
/// Prompt photons per event, their detection efficiency, extra relative fluctuation
/// (Gundacker 2020, sections 3.5 and 4.2).
const CHERENKOV: (f64, f64, f64) = (7.0, 0.42, 0.30);
/// Fine steps per oscilloscope sample: 50 ps (20 GS/s) on the 10 ps grid.
const SAMPLE_EVERY: usize = 5;

fn f(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or_else(|| panic!("missing {k}"))
}

fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_else(|| panic!("missing {k}"))
}

fn list(v: &Value) -> Vec<f64> {
    let a = v.as_array().expect("array").iter();
    a.map(|x| x.as_f64().expect("number")).collect()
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

/// Transit-time distribution of one depth slice, sampled as in the library.
#[derive(Clone)]
struct Transit {
    centers: Vec<f64>,
    cdf: Vec<f64>,
    width: f64,
}

impl Transit {
    fn new(h: &[(f64, f64)]) -> Self {
        let total: f64 = h.iter().map(|b| b.1).sum();
        let mut acc = 0.0;
        Transit {
            centers: h.iter().map(|b| b.0).collect(),
            cdf: h
                .iter()
                .map(|b| {
                    acc += b.1;
                    (acc / total).min(1.0)
                })
                .collect(),
            width: h[1].0 - h[0].0,
        }
    }

    fn sample(&self, rng: &mut Rng) -> f64 {
        let u = rng.next_f64();
        let i = self
            .cdf
            .partition_point(|&c| c <= u)
            .min(self.cdf.len() - 1);
        (self.centers[i] - 0.5 * self.width + rng.next_f64() * self.width).max(0.0)
    }
}

/// Depth slices: (light collection, transit distribution).
struct State {
    slices: Vec<(f64, Transit)>,
}

fn state(path: &str) -> State {
    let v = read(path);
    let pair = |b: &Value| (b[0].as_f64().expect("t"), b[1].as_f64().expect("count"));
    let slices = v["slices"].as_array().expect("slices").iter();
    State {
        slices: slices
            .map(|s| {
                let h = s["transit_hist"].as_array().expect("hist");
                let h: Vec<(f64, f64)> = h.iter().map(pair).collect();
                (f(s, "lce"), Transit::new(&h))
            })
            .collect(),
    }
}

#[derive(Clone, PartialEq, Debug)]
struct Cfg {
    ly: f64,
    pde: f64,
    sptr_fwhm_ps: f64,
    decay: Vec<(f64, f64)>,
    rise: Vec<(f64, f64)>,
    sensor_rise_ns: f64,
    sensor_fall_ns: f64,
    bandwidth_mhz: f64,
    /// Noise rms in single-cell amplitudes.
    noise: f64,
    mu_mm: f64,
    dt_ns: f64,
    crosstalk_p: f64,
    /// Detection efficiency of the prompt photons; 0 = no prompt emission.
    prompt_pde: f64,
    /// Relative fluctuation of the prompt yield on top of the Poisson one.
    prompt_sd: f64,
    sampled: bool,
}

#[derive(Clone)]
struct Point {
    id: String,
    set: &'static str,
    device: String,
    /// Name of the base geometry in `tm16_lce`.
    geom: &'static str,
    table: String,
    length_mm: f64,
    cfg: Cfg,
    seed: u64,
    locked_events: usize,
    recorded_ps: f64,
}

/// Points of KS.1 and KS.4 (`ks6 == false`) or KS.6, without any measured value.
fn points(root: &str, ks6: bool) -> Vec<Point> {
    let r = |p: &str| read(&format!("{root}{p}"));
    let r12 = r("validation/tm12/runs_tm12.json");
    let fixed = r("validation/tm4/criteria_tm4.json")["fixed"].clone();
    let xcom = r("validation/tm8/xcom_lyso.json");
    let mu_xcom = f(&xcom["mu_per_cm"], "total_with_coherent") / 10.0;
    let base = |cr: &Value, pde: f64, sptr: f64, mu_mm: f64| Cfg {
        ly: f(cr, "ly_ph_per_mev"),
        pde,
        sptr_fwhm_ps: sptr,
        decay: list(&cr["tau_d_ns"])
            .into_iter()
            .zip(list(&cr["frac"]))
            .collect(),
        rise: vec![(f(cr, "tau_r_ps") * 1e-3, 1.0)],
        sensor_rise_ns: 0.2,
        sensor_fall_ns: f(&fixed, "sensor_fall_ns"),
        bandwidth_mhz: f(&fixed, "bandwidth_mhz"),
        noise: 4.0 / 130.0,
        mu_mm,
        dt_ns: f(&fixed, "dt_ns"),
        crosstalk_p: 0.0,
        prompt_pde: 0.0,
        prompt_sd: CHERENKOV.2,
        sampled: false,
    };
    let length = |g: &Value| 2.0 * list(&g["half_sizes_mm"])[2];
    let mut out = Vec::new();
    if ks6 {
        let k = r("validation/ks6/criteria_ks6.json");
        let locked = r("validation/ks6/post_lock_limits_ks6.json");
        for p in k["points"].as_array().expect("points") {
            let (id, dev, geom) = (text(p, "id"), text(p, "device"), text(p, "geom"));
            let (d, cr) = (&k["devices"][dev], &k["crystals"][geom]);
            let rec = locked["points"].as_array().expect("points");
            let rec = rec.iter().find(|x| text(x, "id") == id).expect("point");
            out.push(Point {
                id: id.into(),
                set: "KS.6",
                device: dev.into(),
                geom: if geom == "G2x2x3" { "KS6G3" } else { "KS6G20" },
                table: format!("target/ks6/optics_{geom}_full.json"),
                length_mm: length(cr),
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
            device: text(p, "sipm").into(),
            geom: if geom == "G3" { "KS1G3" } else { "KS1G20" },
            table: format!("target/tm12/KS1{geom}_published_full.json"),
            length_mm: length(&k["geometry"][geom]),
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
        let (job, name) = match (geom, dev) {
            ("G2x2x3", "2mm") => ("KS4G3", "KS4G3_2mm"),
            ("G2x2x3", _) => ("KS4G3", "KS4G3_4mm"),
            _ => ("KS4G20", "KS4G20_4mm"),
        };
        out.push(Point {
            id: id.into(),
            set: "KS.4",
            device: dev.into(),
            geom: name,
            table: format!("target/tm12/{job}_published_{dev}.json"),
            length_mm: length(&k["geometry"][geom]),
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

/// Single-cell pulse and one-pole filter, the recursion of the library.
struct Chain {
    dt: f64,
    n: usize,
    a_f: f64,
    a_r: f64,
    alpha: f64,
    amplitude: f64,
    noise_w: f64,
}

impl Chain {
    fn new(c: &Cfg, max_transit_ns: f64) -> Self {
        let sigma = c.sptr_fwhm_ps * 1e-3 / FWHM_PER_SIGMA;
        let slowest = c.decay.iter().fold(0.0_f64, |a, d| a.max(d.0));
        let rise = c.rise.iter().fold(0.0_f64, |a, r| a.max(r.0));
        let horizon = 3.0 * (slowest + rise + c.sensor_fall_ns)
            + max_transit_ns
            + 6.0 * sigma
            + 5.0e3 / (2.0 * std::f64::consts::PI * c.bandwidth_mhz);
        let dt = c.dt_ns;
        let tau = 1e3 / (2.0 * std::f64::consts::PI * c.bandwidth_mhz);
        let alpha = dt / (tau + dt);
        let mut out = Chain {
            dt,
            n: (horizon.clamp(5.0, 2000.0) / dt).ceil() as usize + 1,
            a_f: (-dt / c.sensor_fall_ns).exp(),
            a_r: (-dt / c.sensor_rise_ns).exp(),
            alpha,
            amplitude: 1.0,
            noise_w: c.noise * ((2.0 - alpha) / alpha).sqrt(),
        };
        let mut one = vec![0.0; out.n];
        one[0] = 1.0;
        let mut v = Vec::new();
        out.run(&one, None, |x| {
            v.push(x);
            true
        });
        out.amplitude = v.iter().copied().fold(0.0, f64::max);
        out
    }

    /// Feeds the waveform in single-cell amplitudes to `sink` until it returns false.
    fn run(&self, cells: &[f64], mut rng: Option<&mut Rng>, mut sink: impl FnMut(f64) -> bool) {
        let (mut yf, mut yr, mut v, mut nv) = (0.0, 0.0, 0.0, 0.0);
        for s in cells {
            yf = self.a_f * yf + s;
            yr = self.a_r * yr + s;
            v += self.alpha * ((yf - yr) / self.amplitude - v);
            if let Some(r) = rng.as_deref_mut() {
                nv += self.alpha * (r.next_normal(0.0, self.noise_w) - nv);
            }
            if !sink(v + nv) {
                return;
            }
        }
    }
}

/// First upward crossings of increasing levels by a sampled waveform, linear interpolation.
struct Crossings<'a> {
    levels: &'a [f64],
    found: Vec<f64>,
    last: Option<f64>,
    count: usize,
}

impl Crossings<'_> {
    /// Next sample; false once every level is crossed. Times are in samples.
    fn push(&mut self, x: f64) -> bool {
        while let Some(&level) = self.levels.get(self.found.len()) {
            if x < level {
                break;
            }
            self.found.push(match self.last {
                None => 0.0,
                Some(a) => (self.count - 1) as f64 + (level - a) / (x - a),
            });
        }
        self.last = Some(x);
        self.count += 1;
        self.found.len() < self.levels.len()
    }
}

struct Stamps {
    /// `[threshold][event]` [ns]
    t: Vec<Vec<f64>>,
    mean_pe: f64,
}

fn stamps(c: &Cfg, st: &State, length_mm: f64, events: usize, seed: u64, thr: &[f64]) -> Stamps {
    let nslice = st.slices.len();
    let mix = ArrivalMix::new(c.rise.clone(), 0.0)
        .and_then(|m| m.with_decay(c.decay.clone()))
        .expect("mixture");
    let sigma = c.sptr_fwhm_ps * 1e-3 / FWHM_PER_SIGMA;
    let lambda = -(-c.crosstalk_p).ln_1p();
    let mut rng = Rng::new(mix64(seed, 0));
    let mut prompt_rng = Rng::new(mix64(seed, 0xC4E2)); // own stream: the base case is TM.12
    let mut by_slice: Vec<Vec<(u64, u64, f64)>> = vec![Vec::new(); nslice];
    let mut pe = 0;
    for _ in 0..events {
        let d = sample_depth_mm(rng.next_f64(), c.mu_mm, length_mm);
        let k = depth_slice(d, length_mm, nslice);
        let lce = st.slices[k].0;
        let n = rng.next_poisson(0.511 * c.ly * lce * c.pde);
        let mut m = 0;
        if c.prompt_pde > 0.0 {
            let g = (1.0 + c.prompt_sd * prompt_rng.next_normal(0.0, 1.0)).max(0.0);
            m = prompt_rng.next_poisson(CHERENKOV.0 * c.prompt_pde * lce * g);
        }
        pe += n + m;
        by_slice[k].push((n, m, flight_ns(d)));
    }
    let mut out = vec![Vec::new(); thr.len()];
    for (k, evs) in by_slice.iter().enumerate().filter(|(_, e)| !e.is_empty()) {
        let tr = &st.slices[k].1;
        let last = tr.centers[tr.centers.len() - 1] + 0.5 * tr.width;
        let chain = Chain::new(c, last);
        let seed = mix64(seed, k as u64 + 1);
        let rows: Vec<Vec<f64>> = evs
            .par_iter()
            .enumerate()
            .map_init(
                || (Vec::new(), Vec::new()),
                |(times, cells): &mut (Vec<f64>, Vec<f64>), (i, &(n, m, _))| {
                    let i = i as u64;
                    let mut rng = Rng::stream(seed ^ 0x7131_96A1, i);
                    times.clear();
                    for _ in 0..n {
                        let mut t = mix.sample(&mut rng, c.decay[0].0);
                        if sigma > 0.0 {
                            t += rng.next_normal(0.0, sigma);
                        }
                        times.push(t + tr.sample(&mut rng) + 6.0 * sigma);
                    }
                    let mut own = Rng::stream(seed ^ 0xC4E2_77A1, i);
                    for _ in 0..m {
                        let t = own.next_normal(0.0, sigma);
                        times.push(t + tr.sample(&mut own) + 6.0 * sigma);
                    }
                    if lambda > 0.0 {
                        let mut ct = Rng::stream(seed ^ 0x5C0B_A7E1, i);
                        let mut j = 0;
                        while j < times.len() {
                            let t = times[j];
                            for _ in 0..ct.next_poisson(lambda) {
                                times.push(t);
                            }
                            j += 1;
                        }
                    }
                    cells.clear();
                    cells.resize(chain.n, 0.0);
                    for t in times.iter() {
                        let x = t / chain.dt;
                        if (0.0..(chain.n - 1) as f64).contains(&x) {
                            let j = x as usize;
                            cells[j] += 1.0 - (x - j as f64);
                            cells[j + 1] += x - j as f64;
                        }
                    }
                    let (every, phase) = if c.sampled {
                        let u = Rng::stream(seed ^ 0x2065_A5A5, i).next_f64();
                        (SAMPLE_EVERY, (u * SAMPLE_EVERY as f64) as usize)
                    } else {
                        (1, 0)
                    };
                    let mut cross = Crossings {
                        levels: thr,
                        found: Vec::with_capacity(thr.len()),
                        last: None,
                        count: 0,
                    };
                    let mut j = 0;
                    chain.run(cells, Some(&mut rng), |x| {
                        let take = j >= phase && (j - phase) % every == 0;
                        j += 1;
                        !take || cross.push(x)
                    });
                    let step = chain.dt * every as f64;
                    let start = phase as f64 * chain.dt;
                    cross.found.iter().map(|s| s * step + start).collect()
                },
            )
            .collect();
        for (&(_, _, off), ts) in evs.iter().zip(&rows) {
            for (o, t) in out.iter_mut().zip(ts) {
                o.push(t + off);
            }
        }
    }
    Stamps {
        t: out,
        mean_pe: pe as f64 / events as f64,
    }
}

fn ctr_sd(t: &[f64]) -> Option<f64> {
    spread(t).map(|v| v.ctr_fwhm_ps)
}

/// CTR [ps] from a Gaussian fitted to the time differences of random pairs (TM.14).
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

/// CTR with the threshold chosen on an independent set, for both definitions (TM.14).
fn evaluate(c: &Cfg, st: &State, length: f64, events: usize, seed: u64, thr: &[f64]) -> Value {
    let sel = stamps(c, st, length, events, mix64(seed, 0x5E1E_C7ED), thr);
    let ev = stamps(c, st, length, events, seed, thr);
    let read_as = |m: fn(&[f64]) -> Option<f64>| {
        let ctr = |s: &Stamps, k: usize| m(&s.t[k]).filter(|_| 2 * s.t[k].len() > events);
        let k = (0..thr.len())
            .filter_map(|k| ctr(&sel, k).map(|v| (k, v)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .expect("no selectable threshold")
            .0;
        (ctr(&ev, k).expect("ctr"), thr[k])
    };
    let (sd, fit) = (read_as(ctr_sd), read_as(ctr_gauss_fit));
    json!({"ctr_ps": sd.0, "thr_spe": sd.1, "fit_ctr_ps": fit.0, "fit_thr_spe": fit.1,
        "mean_pe": ev.mean_pe})
}

/// Direct crosstalk used in TM.14; `None` without a source.
fn crosstalk_tm14(p: &Point) -> Option<f64> {
    match (p.set, p.device.as_str()) {
        ("KS.4", _) => Some(0.265 + (15.5 - 12.0) / 4.0 * (0.348 - 0.265)),
        ("KS.6", "E") => Some(0.23),
        ("KS.1", d) if d.starts_with("FBK NUV-HD") => Some(0.23),
        ("KS.1", d) if d.starts_with("HPK S13360") => Some(0.06),
        _ => None,
    }
}

/// Cover window of the point in the criteria: suffix of its light table, `None` = bare.
fn window_of(p: &Point) -> Option<String> {
    let (a, t, n) = match p.id.as_str() {
        "P1" => (3, 0.20, 1.41),
        "P2" => (3, 0.20, 1.57),
        "P3" | "P4" => (3, 0.40, 1.52),
        "P5" => (3, 0.37, 1.53),
        "P6" | "P7" => (4, 0.20, 1.41),
        _ if p.set == "KS.6" => (if p.device == "E" { 4 } else { 3 }, 0.20, 1.52),
        _ => return None,
    };
    Some(format!("a{a}_t{t:.2}_n{n:.2}"))
}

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
/// Ends of a range named in the criteria, and the prompt light without the 1.1 gain (already in
/// the traced light collection) and without the extra fluctuation; reported, never selected.
const SENSITIVITY: [&str; 4] = [
    "wrap_airgap_s000",
    "wrap_airgap_s010",
    "cherenkov_no_gain",
    "cherenkov_poisson",
];
/// Not run: the measured surface table is not in the repository.
const NOT_RUN: [&str; 1] = ["wrap_realsurface_davis"];

fn uses_fit(name: &str) -> bool {
    name.starts_with("chain") || name.starts_with("sum") || name.starts_with("combo")
}

/// Inputs and light table of a point under a candidate; `None` = nothing changes there.
fn apply(name: &str, p: &Point) -> Option<(Cfg, String)> {
    let mut c = p.cfg.clone();
    let mut table = p.table.clone();
    let lyso = |c: &mut Cfg| {
        if p.id == "P9" {
            c.rise = vec![(0.008, 0.83), (0.304, 0.17)];
        }
    };
    let bare = matches!(p.id.as_str(), "P8" | "P10" | "P11");
    let cherenkov = |c: &mut Cfg, gain: f64| {
        if p.set != "KS.4" {
            c.prompt_pde = CHERENKOV.1 * if bare { gain } else { 1.0 };
        }
    };
    let chain = |c: &mut Cfg| {
        if p.set == "KS.1" {
            c.sensor_rise_ns = 0.4;
            c.bandwidth_mhz = 1500.0;
            c.noise = 1.07 / 40.0;
            c.sampled = true;
        }
    };
    let gap = |s: &str| format!("target/tm16/{s}_{}.json", p.geom);
    match name {
        "lyso_two_rise" => lyso(&mut c),
        "cherenkov_fluct30" => cherenkov(&mut c, 1.1),
        "cherenkov_no_gain" => cherenkov(&mut c, 1.0),
        "cherenkov_poisson" => {
            cherenkov(&mut c, 1.0);
            c.prompt_sd = if p.set == "KS.4" { c.prompt_sd } else { 0.0 };
        }
        "resin_index_p7" => {
            if p.id == "P7" {
                table = "target/tm16/published_KS1G3_nc1.42.json".into();
            }
        }
        "chain_ks1_20gs" => chain(&mut c),
        "sum_verified_primary" => {
            lyso(&mut c);
            cherenkov(&mut c, 1.1);
            chain(&mut c);
            if p.id == "P7" {
                table = "target/tm16/published_KS1G3_nc1.42.json".into();
            }
            if p.set == "KS.4" {
                c.crosstalk_p = crosstalk_tm14(p)?;
            }
        }
        "wrap_airgap_s005" => table = gap("gap0.05"),
        "wrap_airgap_s000" => table = gap("gap0.00"),
        "wrap_airgap_s010" => table = gap("gap0.10"),
        "bulk_attenuation_vdl" => table = gap("bulk"),
        "angular_fresnel_si" => table = gap("angular"),
        "sipm_window_ks1_bracket" => {
            let w = window_of(p)?;
            table = match p.geom {
                "KS6G3" => format!("target/ks6/optics_G2x2x3_{w}.json"),
                "KS6G20" => format!("target/ks6/optics_G3x3x20_{w}.json"),
                g => format!("target/tm16/published_{g}_{w}.json"),
            };
        }
        "combo_airgap_crosstalk_verified" | "combo_airgap_crosstalk_high_vov" => {
            lyso(&mut c);
            cherenkov(&mut c, 1.1);
            chain(&mut c);
            table = match window_of(p) {
                Some(w) => format!("target/tm16/gap0.05_{}_{w}.json", p.geom),
                None => gap("gap0.05"),
            };
            c.crosstalk_p = if name.ends_with("high_vov") && p.set != "KS.4" {
                0.35
            } else {
                crosstalk_tm14(p).unwrap_or(0.0)
            };
        }
        _ => panic!("unknown candidate {name}"),
    }
    (c != p.cfg || table != p.table).then_some((c, table))
}

fn thresholds(cr: &Value) -> Vec<f64> {
    list(&cr["base"]["thresholds_spe"])
}

/// Definition of a run, stored with it so that a changed input is never reused.
fn key_of(c: &Cfg, table: &str) -> Value {
    json!(format!("{c:?} {table}"))
}

/// Base and the named candidates at every point; finished runs are kept in `target/tm16/runs`.
fn run(pts: &[Point], cr: &Value, names: &[&str]) -> Value {
    let thr = thresholds(cr);
    let events = f(&cr["base"], "events") as usize;
    std::fs::create_dir_all("target/tm16/runs").expect("mkdir");
    let mut out = json!({});
    for p in pts {
        let path = format!("target/tm16/runs/{}.json", p.id);
        let mut kept = if std::path::Path::new(&path).exists() {
            read(&path)
        } else {
            let locked = read("validation/tm8/criteria_tm8.json");
            let locked = list(&locked["estimator"]["threshold_scan_spe"]);
            let st = state(&p.table);
            let got = evaluate(&p.cfg, &st, p.length_mm, p.locked_events, p.seed, &locked);
            let d = f(&got, "ctr_ps") - p.recorded_ps;
            assert!(d.abs() < 1e-6, "{}: recorded centre missed by {d} ps", p.id);
            json!({})
        };
        let mut runs = json!({"recorded_ps": p.recorded_ps});
        for name in std::iter::once("base").chain(names.iter().copied()) {
            let job = if name == "base" {
                Some((p.cfg.clone(), p.table.clone()))
            } else {
                apply(name, p)
            };
            let Some((c, table)) = job else {
                runs[name] = runs["base"].clone();
                runs[name]["applied"] = json!(false);
                continue;
            };
            let key = key_of(&c, &table);
            if kept[name]["key"] != key {
                let mut v = evaluate(&c, &state(&table), p.length_mm, events, p.seed, &thr);
                v["applied"] = json!(true);
                kept[name] = json!({"key": key, "run": v});
                write(&path, &kept);
            }
            runs[name] = kept[name]["run"].clone();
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

fn column(runs: &Value, name: &str) -> Vec<(String, f64)> {
    let key = if uses_fit(name) {
        "fit_ctr_ps"
    } else {
        "ctr_ps"
    };
    let runs = runs.as_object().expect("runs").iter();
    runs.map(|(id, r)| (id.clone(), f(&r[name], key))).collect()
}

fn is_long(id: &str) -> bool {
    id == "P11" || id == "S3" || id.ends_with("20")
}

/// Deviations of one candidate and of the (long, short) ratios; definitions of TM.14.
fn score(runs: &Value, name: &str, meas: &Map<String, Value>, pairs: &[(&str, &str)]) -> Value {
    let col = column(runs, name);
    let base = column(runs, "base");
    let m = |id: &str| meas[id].as_f64().expect("measured");
    let dev: Vec<(String, f64)> = col
        .iter()
        .map(|(id, v)| (id.clone(), v / m(id) - 1.0))
        .collect();
    let of = |long: bool| -> Vec<f64> {
        let d = dev.iter().filter(|d| is_long(&d.0) == long);
        d.map(|d| d.1).collect()
    };
    let pairwise = col.iter().zip(&base);
    let changes: Vec<(String, f64)> = pairwise
        .map(|(c, b)| (c.0.clone(), c.1 / b.1 - 1.0))
        .collect();
    let change = |long: bool| -> f64 {
        let v = changes.iter().filter(|c| is_long(&c.0) == long);
        median(&v.map(|c| c.1).collect::<Vec<_>>())
    };
    let d = |id: &str| 1.0 + dev.iter().find(|x| x.0 == id).expect("point").1;
    let ratio: Map<String, Value> = pairs
        .iter()
        .map(|(l, s)| (format!("{l}/{s}"), json!(d(l) / d(s) - 1.0)))
        .collect();
    let r: Vec<f64> = ratio.values().map(|v| v.as_f64().expect("ratio")).collect();
    let all: Vec<f64> = dev.iter().map(|d| d.1).collect();
    let map = |v: &[(String, f64)]| -> Map<String, Value> {
        v.iter().map(|(k, v)| (k.clone(), json!(v))).collect()
    };
    let applied = runs.as_object().expect("runs").iter();
    let applied: Vec<&String> = applied
        .filter(|(_, r)| r[name]["applied"] == json!(true))
        .map(|(id, _)| id)
        .collect();
    json!({
        "applied_at": applied, "rel_dev": map(&dev), "rel_change": map(&changes),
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
    let v = v.as_object().expect("rules");
    v.values().all(|x| *x == json!(true))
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

/// Runs and scores of the selection points; prints one line per candidate.
fn selection(cr: &Value, names: &[&str]) -> (Value, Value, Value) {
    let runs = run(&points("", false), cr, names);
    let meas = measured(&[
        "validation/ks1/comparison_ks1.json",
        "validation/ks4/comparison_ks4.json",
    ]);
    let pairs = [("P11", "P10"), ("S3", "S2")];
    let base = score(&runs, "base", &meas, &pairs);
    let mut cands = json!({});
    for name in names {
        let mut s = score(&runs, name, &meas, &pairs);
        s["rules"] = selection_rules(&s, &base);
        s["size"] = json!(size_note(f(&s, "short_change")));
        s["sourced"] = cr["candidates"][name]["sourced"].clone();
        s["passed"] = json!(all_true(&s["rules"]));
        println!(
            "{name}: short {:+.3} (max {:.3}, change {:+.3}) long {:+.3} (change {:+.3}) {} {} {}",
            f(&s, "short_median"),
            f(&s, "short_max_abs"),
            f(&s, "short_change"),
            f(&s, "long_median"),
            f(&s, "long_change"),
            s["length_ratio_dev"],
            s["rules"],
            text(&s, "size")
        );
        cands[*name] = s;
    }
    (runs, base, cands)
}

fn planned() -> Vec<&'static str> {
    let all = CANDIDATES.iter().filter(|c| !NOT_RUN.contains(c));
    all.chain(&SENSITIVITY).copied().collect()
}

/// The code covers the candidates of the criteria, in their order.
fn criteria(root: &str) -> Value {
    let cr = read(&format!("{root}{CRITERIA}"));
    let c = cr["candidates"].as_object().expect("candidates");
    assert_eq!(c.len(), CANDIDATES.len(), "candidate list");
    for (i, name) in CANDIDATES.iter().enumerate() {
        assert_eq!(cr["candidates"][name]["order"], json!(i + 1), "{name}");
    }
    cr
}

fn select() {
    let cr = criteria("");
    let (runs, base, mut cands) = selection(&cr, &planned());
    let mut sensitivity = json!({});
    for name in SENSITIVITY {
        sensitivity[name] = cands
            .as_object_mut()
            .expect("object")
            .remove(name)
            .expect("run");
    }
    let passed: Vec<&str> = CANDIDATES
        .into_iter()
        .filter(|n| cands[n]["passed"] == json!(true))
        .collect();
    write(
        SELECTION,
        &json!({"task": "TM.16", "status": "POST-HOC secim: yalniz KS.1 ve KS.4; KS.6 olcumu okunmadi",
            "criteria": cr, "base": base, "candidates": cands, "sensitivity": sensitivity,
            "not_run": NOT_RUN, "passed": passed, "runs": runs}),
    );
    println!("passed: {passed:?}");
}

fn audit() {
    let cr = criteria("");
    let sel = read(SELECTION);
    assert_eq!(sel["criteria"], cr, "selection made with other criteria");
    let ids = cr["split"]["audit"].as_array().expect("audit");
    let mut pts = points("", true);
    pts.retain(|p| ids.contains(&json!(p.id)));
    assert_eq!(pts.len(), ids.len(), "audit points");
    let names = planned();
    let runs = run(&pts, &cr, &names);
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
    for name in names {
        let mut s = score(&runs, name, &meas, &pairs);
        s["rules"] = audit_rules(&s, &base);
        s["passed"] = json!(all_true(&s["rules"]));
        let picked = &sel["candidates"][name];
        println!(
            "{name}: short {:+.3} ({:+.3}) long {:+.3} ({:+.3}) {} selected {}",
            f(&s, "short_median"),
            f(&s, "short_change"),
            f(&s, "long_median"),
            f(&s, "long_change"),
            s["rules"],
            picked["passed"]
        );
        if picked["passed"] == json!(true)
            && s["passed"] == json!(true)
            && picked["sourced"] == json!(true)
        {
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
    for k in ["criteria", "runs", "task", "status"] {
        selection.as_object_mut().expect("object").remove(k);
    }
    write(
        RESULTS,
        &json!({"task": "TM.16",
            "status": "POST-HOC tani, dogrulama degildir; KS.1, KS.4 ve KS.6 FAIL kalir, model degismedi",
            "verdict": verdict, "proposal": proposal, "selection": selection,
            "audit": {"base": base, "candidates": cands}, "checks": read(CHECKS),
            "runs_ks6": runs}),
    );
}

/// Limits that can be worked out by hand, for the parts that are new here.
fn check() {
    let p = points("", false).remove(7); // P8
    let instant = Transit::new(&[(0.0005, 1.0), (0.0015, 0.0)]);
    // one prompt photoelectron per event, no noise: the CTR is sqrt(2) x SPTR
    let single = |sampled: bool| {
        let c = Cfg {
            sptr_fwhm_ps: 100.0,
            ..p.cfg.clone()
        };
        let chain = Chain::new(&c, 0.0);
        let sigma = 0.1 / FWHM_PER_SIGMA;
        let mut rng = Rng::new(77);
        let t: Vec<f64> = (0..40_000)
            .map(|_| {
                let x = (6.0 * sigma + rng.next_normal(0.0, sigma)) / chain.dt;
                let mut cells = vec![0.0; 400];
                cells[x as usize] = 1.0 - x.fract();
                cells[x as usize + 1] = x.fract();
                let (every, phase) = if sampled {
                    (SAMPLE_EVERY, (rng.next_f64() * 5.0) as usize)
                } else {
                    (1, 0)
                };
                let mut cross = Crossings {
                    levels: &[0.5],
                    found: Vec::new(),
                    last: None,
                    count: 0,
                };
                let mut j = 0;
                chain.run(&cells, None, |v| {
                    let take = j >= phase && (j - phase) % every == 0;
                    j += 1;
                    !take || cross.push(v)
                });
                (cross.found[0] * every as f64 + phase as f64) * chain.dt
            })
            .collect();
        ctr_sd(&t).expect("ctr") / (100.0 * 2f64.sqrt())
    };
    // prompt yield: mean and variance over the mean of a Poisson number with a relative
    // fluctuation of 30 % are m and 1 + 0.09 m (the cut at zero is negligible: 3.3 sigma)
    let m = 20.0;
    let mut rng = Rng::new(5);
    let n: Vec<f64> = (0..200_000)
        .map(|_| {
            let g = (1.0 + CHERENKOV.2 * rng.next_normal(0.0, 1.0)).max(0.0);
            rng.next_poisson(m * g) as f64
        })
        .collect();
    let mean = n.iter().sum::<f64>() / n.len() as f64;
    let var = n.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / n.len() as f64;
    // mean photoelectrons of P8 with prompt light against energy x yield x PDE x light collection
    let st = State {
        slices: vec![(0.8, instant)],
    };
    let c = Cfg {
        prompt_pde: 0.42,
        ..p.cfg.clone()
    };
    let pe = stamps(&c, &st, p.length_mm, 4000, 3, &[1.0]).mean_pe;
    let want = 0.8 * (0.511 * c.ly * c.pde + 7.0 * 0.42);
    let one =
        |v: f64, limit: f64| json!({"ratio": v, "limit": limit, "ok": (v - 1.0).abs() <= limit});
    let v = json!({
        "single_photon_ctr": one(single(false), 0.03),
        "single_photon_ctr_20gs": one(single(true), 0.03),
        "prompt_mean": one(mean / m, 0.01),
        "prompt_variance": one(var / mean / (1.0 + 0.09 * m), 0.02),
        "photon_count": one(pe / want, 0.005),
        "recorded_centre_limit_ps_asserted_by_run": 1e-6
    });
    println!("{}", serde_json::to_string_pretty(&v).expect("json"));
    write(CHECKS, &v);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("check") => check(),
        Some("run") => {
            let names: Vec<&str> = args[1..].iter().map(String::as_str).collect();
            selection(&criteria(""), &names);
        }
        Some("select") => select(),
        Some("audit") => audit(),
        _ => {
            eprintln!("usage: tm16_ctr check|run <candidate>...|select|audit");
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
    fn crossings_interpolate_between_samples() {
        let mut c = Crossings {
            levels: &[0.5, 1.0, 1.5],
            found: Vec::new(),
            last: None,
            count: 0,
        };
        assert!(c.push(0.0) && c.push(1.0) && !c.push(3.0));
        assert_eq!(c.found, [0.5, 1.0, 1.25]);
    }

    #[test]
    fn candidates_change_only_the_points_named_in_the_criteria() {
        let pts: Vec<Point> = [points(&root(), false), points(&root(), true)].concat();
        let at = |name: &str| -> Vec<String> {
            let hit = pts.iter().filter(|p| apply(name, p).is_some());
            hit.map(|p| p.id.clone()).collect()
        };
        assert_eq!(at("lyso_two_rise"), ["P9"]);
        assert_eq!(at("resin_index_p7"), ["P7"]);
        assert!(at("cherenkov_fluct30")
            .iter()
            .all(|id| !id.starts_with('S')));
        assert!(at("chain_ks1_20gs").iter().all(|id| id.starts_with('P')));
        let w = at("sipm_window_ks1_bracket");
        assert!(!w.contains(&"P8".into()) && !w.contains(&"S1".into()));
    }

    /// Criteria, code and record describe the same candidates and the same verdict.
    #[test]
    fn recorded_results_follow_from_the_criteria() {
        let cr = criteria(&root());
        let r = |p: &str| read(&format!("{}{p}", root()));
        let (sel, res) = (r(SELECTION), r(RESULTS));
        assert_eq!(sel["criteria"], cr);
        let ids = sel["runs"].as_object().unwrap().keys();
        assert!(ids
            .clone()
            .all(|k| k.starts_with('P') || k.starts_with('S')));
        let mut proposal = Vec::new();
        for name in CANDIDATES.iter().filter(|c| !NOT_RUN.contains(c)) {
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
