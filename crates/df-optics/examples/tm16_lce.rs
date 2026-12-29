//! TM.16 (POST-HOC): depth-slice light tables of the optical candidates in
//! `validation/tm15/criteria_tm15.json`. No CTR is read. The library is unchanged; the angular
//! acceptance of the silicon surface, which it does not have, is a small tracer in this file built
//! on the public surface functions.
//!
//!   cargo run --release -p df-optics --example tm16_lce -- check   (against the TM.12 tables)
//!   cargo run --release -p df-optics --example tm16_lce
//!
//! Output: `target/tm16/<optics>_<geometry>.json` (a finished file with the same inputs is kept)
//! and `validation/tm15/optics_summary_tm16.json`.
use df_core::Rng;
use df_optics::geometry::{BoxGeometry, Intersection};
use df_optics::medium::common_media;
use df_optics::photon::{SurfaceInteractionCalculator, PS_PER_MM_VACUUM};
use df_optics::sim::{simulate_extended, SensorWindow, SimExtras, SimOptions, SimRequest};
use df_optics::surface::{ContactWrap, SurfaceFinish, TeflonWrap};
use rayon::prelude::*;
use serde_json::{json, Map, Value};

/// Common transit-histogram bin [ns].
const BIN_NS: f64 = 0.001;
const N_CRYSTAL: f64 = 1.82;
/// Real index of silicon near 420 nm (criteria, candidate `angular_fresnel_si`).
const N_SILICON: f64 = 4.8;
const PHOTONS: u64 = 200_000;
const TIME_BINS: usize = 20_000;

fn read(p: &str) -> Value {
    serde_json::from_slice(&std::fs::read(p).unwrap_or_else(|e| panic!("{p}: {e}")))
        .unwrap_or_else(|e| panic!("{p}: {e}"))
}

fn num(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or_else(|| panic!("missing {k}"))
}

#[derive(Clone, Copy, Debug)]
enum Wrap {
    Contact(ContactWrap),
    Gap(TeflonWrap),
}

/// Acceptance of the active area for light that has reached it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Silicon {
    /// Everything is accepted (the library model).
    Black,
    /// T(theta)/T(0) of the silicon surface; the rest goes back towards the crystal.
    Angular,
}

#[derive(Clone, Copy, Debug)]
struct Optics {
    wrap: Wrap,
    l_abs_mm: f64,
    l_sc_mm: f64,
    silicon: Silicon,
}

#[derive(Clone, Copy, Debug)]
struct Geom {
    half: [f64; 3],
    bins: usize,
    n_coupling: f64,
    seed: u64,
    sensor: Option<SensorWindow>,
}

/// Unpolarised reflectance from index `n1` (cosine `c1`) to `n2`; 1 at total reflection.
fn reflectance(n1: f64, n2: f64, c1: f64) -> f64 {
    let s2 = (n1 / n2).powi(2) * (1.0 - c1 * c1);
    if s2 >= 1.0 {
        return 1.0;
    }
    let c2 = (1.0 - s2).sqrt();
    let rs = (n1 * c1 - n2 * c2) / (n1 * c1 + n2 * c2);
    let rp = (n1 * c2 - n2 * c1) / (n1 * c2 + n2 * c1);
    0.5 * (rs * rs + rp * rp)
}

/// Angular transmission into silicon relative to normal incidence.
fn relative_transmission(n: f64, c: f64) -> f64 {
    ((1.0 - reflectance(n, N_SILICON, c)) / (1.0 - reflectance(n, N_SILICON, 1.0))).min(1.0)
}

enum End {
    Hit(f64),
    Beside,
    Lost,
    Back,
}

/// Plane stack coupling (no thickness) / optional window / silicon, entered from the crystal with
/// direction `d`. The lateral wave vector is conserved, so each layer has one polar angle.
fn stack(g: &Geom, silicon: Silicon, xy: &mut [f64; 2], d: [f64; 3], rng: &mut Rng) -> End {
    let s0 = N_CRYSTAL * (1.0 - d[2] * d[2]).max(0.0).sqrt();
    let cos_in = |n: f64| (1.0 - (s0 / n).powi(2)).max(0.0).sqrt();
    // crystal, coupling, window
    let mut layers = vec![(N_CRYSTAL, 0.0), (g.n_coupling, 0.0)];
    if let Some(w) = g.sensor.filter(|w| w.thickness_mm > 0.0) {
        layers.push((w.refractive_index, w.thickness_mm));
    }
    let last = layers.len() - 1;
    let (mut k, mut down, mut t) = (0usize, true, 0.0);
    for _ in 0..100_000 {
        let (n, h) = layers[k];
        if h > 0.0 {
            let c = cos_in(n);
            for i in 0..2 {
                xy[i] += d[i] * N_CRYSTAL / n * h / c;
            }
            t += h / c * n * PS_PER_MM_VACUUM;
        }
        if down && k == last {
            if let Some(w) = &g.sensor {
                if xy[0].abs() > w.active_half_mm[0] || xy[1].abs() > w.active_half_mm[1] {
                    return End::Beside;
                }
            }
            if silicon == Silicon::Black || rng.next_f64() < relative_transmission(n, cos_in(n)) {
                return End::Hit(t);
            }
            down = false;
            continue;
        }
        let next = if down { k + 1 } else { k - 1 };
        if rng.next_f64() < reflectance(n, layers[next].0, cos_in(n)) {
            if k == 0 {
                return End::Back;
            }
            down = !down;
        } else {
            k = next;
            if k == 0 {
                xy[0] = xy[0].clamp(-g.half[0], g.half[0]);
                xy[1] = xy[1].clamp(-g.half[1], g.half[1]);
                return End::Back;
            }
        }
    }
    End::Lost
}

#[derive(Default)]
struct Tally {
    detected: u64,
    edge: u64,
    hist: Vec<f64>,
}

impl Tally {
    fn add(&mut self, t_ns: f64, c: f64) {
        let i = (t_ns / BIN_NS) as usize;
        if i >= self.hist.len() {
            self.hist.resize(i + 1, 0.0);
        }
        self.hist[i] += c;
    }
}

/// Photons from the point `from`, traced with the wrap and scattering functions of the library.
fn trace(o: &Optics, g: &Geom, from: [f64; 3], photons: u64, seed: u64) -> Tally {
    let calc = SurfaceInteractionCalculator;
    let shape = BoxGeometry::new(g.half);
    let mut out = Tally::default();
    let mut rng = Rng::new(seed);
    let free = |rng: &mut Rng, l: f64| -l * (1.0 - rng.next_f64()).ln();
    for _ in 0..photons {
        let z = 1.0 - 2.0 * rng.next_f64();
        let (s, c) = (std::f64::consts::TAU * rng.next_f64()).sin_cos();
        let r = (1.0 - z * z).max(0.0).sqrt();
        let (mut p, mut d, mut t) = (from, [r * c, r * s, z], 0.0);
        for _ in 0..100_000 {
            let hits = shape.intersect_ray(p, d);
            let Some(hit) = Intersection::closest(&hits) else {
                break;
            };
            let (a, sc) = (free(&mut rng, o.l_abs_mm), free(&mut rng, o.l_sc_mm));
            let step = hit.distance_mm.min(a).min(sc);
            t += step * N_CRYSTAL * PS_PER_MM_VACUUM;
            for i in 0..3 {
                p[i] += d[i] * step;
            }
            if a < hit.distance_mm && a <= sc {
                break;
            }
            if sc < hit.distance_mm {
                d = calc.scatter_rayleigh(d, &mut rng);
                continue;
            }
            if hit.normal[2] > 0.5 {
                let mut xy = [p[0], p[1]];
                match stack(g, o.silicon, &mut xy, d, &mut rng) {
                    End::Hit(dt) => {
                        out.detected += 1;
                        out.add((t + dt) * 1e-3, 1.0);
                        break;
                    }
                    End::Beside => {
                        out.edge += 1;
                        break;
                    }
                    End::Lost => break,
                    // the lateral shift inside the window is smaller than the face; the point is
                    // kept on it
                    End::Back => {
                        (p[0], p[1]) = (xy[0], xy[1]);
                        d[2] = -d[2].abs();
                    }
                }
            } else {
                let (i, nd) = match &o.wrap {
                    Wrap::Contact(w) => {
                        calc.calculate_contact_wrap(d, hit.normal, N_CRYSTAL, w, &mut rng)
                    }
                    Wrap::Gap(w) => {
                        calc.calculate_teflon_wrap(d, hit.normal, N_CRYSTAL, w, &mut rng)
                    }
                };
                if !(i.is_reflect() || i.is_tir()) {
                    break;
                }
                d = nd;
            }
            for i in 0..3 {
                p[i] += d[i] * 1e-9;
            }
        }
    }
    out
}

/// The same with the library driver.
fn library(o: &Optics, g: &Geom, from: [f64; 3], photons: u64, seed: u64) -> Tally {
    let mut crystal = common_media::lyso();
    crystal.refractive_index = N_CRYSTAL;
    crystal.absorption_length_um = o.l_abs_mm * 1000.0;
    let mut req = SimRequest::new(crystal, SurfaceFinish::Polished, photons, seed);
    req.half_sizes = g.half;
    req.pde = 1.0;
    req.max_tracks = 0;
    req.time_bins = TIME_BINS;
    req.max_steps = 100_000;
    req.emission_pos_mm = Some(from);
    let (teflon, contact_wrap) = match o.wrap {
        Wrap::Contact(w) => (None, Some(w)),
        Wrap::Gap(w) => (Some(w), None),
    };
    let opts = SimOptions {
        coupling_index: Some(g.n_coupling),
        teflon,
        scatter_length_mm: Some(o.l_sc_mm),
    };
    let extras = SimExtras {
        contact_wrap,
        sensor: g.sensor,
    };
    let r = simulate_extended(&req, &opts, &extras).expect("inputs");
    assert_eq!(r.sim.step_limit_lost, 0, "step limit");
    let mut out = Tally {
        detected: r.sim.detected,
        edge: r.edge_lost,
        hist: Vec::new(),
    };
    for &(t, c) in &r.sim.transit_hist {
        out.add(t, c);
    }
    out
}

/// Depth slices over the full cross-section; positions and seeds as in `tm12_lce`.
fn table(o: &Optics, g: &Geom, own: bool) -> Vec<Value> {
    let grid = [1.0 / 6.0, 0.5, 5.0 / 6.0];
    let per = PHOTONS / 9;
    (0..g.bins)
        .into_par_iter()
        .map(|k| {
            let z = 2.0 * g.half[2] * (k as f64 + 0.5) / g.bins as f64 - g.half[2];
            let mut all = Tally::default();
            for j in 0..9 {
                let at = [grid[j / 3] * g.half[0], grid[j % 3] * g.half[1], z];
                let sd = g.seed.wrapping_add(((k * 16 + j) as u64 + 1) * 0x9E37_79B9);
                let run = if own { trace } else { library };
                let r = run(o, g, at, per, sd);
                all.detected += r.detected;
                all.edge += r.edge;
                for (i, c) in r.hist.iter().enumerate().filter(|(_, c)| **c > 0.0) {
                    all.add((i as f64 + 0.5) * BIN_NS, *c);
                }
            }
            let hist: Vec<(f64, f64)> = all
                .hist
                .iter()
                .enumerate()
                .map(|(i, c)| ((i as f64 + 0.5) * BIN_NS, *c))
                .collect();
            let n = (per * 9) as f64;
            let sum: f64 = hist.iter().map(|b| b.0 * b.1).sum();
            json!({"lce": all.detected as f64 / n, "edge_lost": all.edge as f64 / n,
                "mean_transit_ps": sum / all.detected as f64 * 1e3, "transit_hist": hist})
        })
        .collect()
}

fn col(s: &[Value], k: &str) -> Vec<f64> {
    s.iter().map(|v| num(v, k)).collect()
}

fn published() -> Optics {
    let i12 = read("validation/tm12/inputs_tm12.json");
    let p = &i12["published_optics"];
    Optics {
        wrap: Wrap::Contact(ContactWrap {
            reflectivity: num(p, "wrap_reflectivity"),
            refractive_index: num(p, "wrap_index"),
            sigma_alpha_rad: num(p, "sigma_alpha_deg").to_radians(),
        }),
        l_abs_mm: num(p, "l_abs_mm"),
        l_sc_mm: num(p, "scatter_length_mm"),
        silicon: Silicon::Black,
    }
}

fn window(active: [f64; 2], t: f64, n: f64) -> SensorWindow {
    SensorWindow {
        active_half_mm: active.map(|a| 0.5 * a),
        thickness_mm: t,
        refractive_index: n,
    }
}

/// The seven base geometries: KS.1 and KS.6 without window, KS.4 with its 200 um window.
fn base_geometries() -> Vec<(&'static str, Geom)> {
    let (k1, k4, k6) = (
        read("validation/ks1/criteria_ks1.json"),
        read("validation/ks4/criteria_ks4.json"),
        read("validation/ks6/criteria_ks6.json"),
    );
    let i12 = read("validation/tm12/inputs_tm12.json");
    let w4 = &i12["window_ks4"];
    let geom = |g: &Value, n: f64, seed: &Value, sensor| Geom {
        half: [0, 1, 2].map(|i| g["half_sizes_mm"][i].as_f64().expect("half")),
        bins: num(g, "depth_bins") as usize,
        n_coupling: n,
        seed: seed.as_u64().expect("seed"),
        sensor,
    };
    let dev = |d: &str| {
        let a = &k4["setup"]["devices"][d]["active_mm"];
        let a = [0, 1].map(|i| a[i].as_f64().expect("active"));
        Some(window(
            a,
            num(w4, "thickness_mm"),
            num(w4, "refractive_index"),
        ))
    };
    let n4 = num(&k4["optics"], "n_coupling");
    let n6 = num(&k6["optics"], "n_coupling");
    let (g1, g4, g6) = (&k1["geometry"], &k4["geometry"], &k6["crystals"]);
    vec![
        ("KS1G3", geom(&g1["G3"], 1.582, &k1["seed"], None)),
        ("KS1G20", geom(&g1["G20"], 1.582, &k1["seed"], None)),
        (
            "KS4G3_2mm",
            geom(&g4["G2x2x3"], n4, &k4["seed"], dev("2mm")),
        ),
        (
            "KS4G3_4mm",
            geom(&g4["G2x2x3"], n4, &k4["seed"], dev("4mm")),
        ),
        (
            "KS4G20_4mm",
            geom(&g4["G3x3x20"], n4, &k4["seed"], dev("4mm")),
        ),
        ("KS6G3", geom(&g6["G2x2x3"], n6, &k6["seed"], None)),
        ("KS6G20", geom(&g6["G3x3x20"], n6, &k6["seed"], None)),
    ]
}

/// KS.1 cover windows of the criteria: (active width, thickness, index) [mm].
const WINDOWS_KS1: [(f64, f64, f64); 5] = [
    (3.0, 0.40, 1.52), // P3, P4
    (3.0, 0.37, 1.53), // P5
    (3.0, 0.20, 1.41), // P1
    (4.0, 0.20, 1.41), // P6, P7
    (3.0, 0.20, 1.57), // P2
];

fn jobs() -> Vec<(String, Optics, Geom)> {
    let publ = published();
    let gap = |sigma: f64| Optics {
        wrap: Wrap::Gap(TeflonWrap {
            reflectivity: 0.98,
            air_gap: true,
            sigma_alpha_rad: sigma,
        }),
        ..publ
    };
    let sets = [
        ("gap0.05", gap(0.05)),
        ("gap0.00", gap(0.0)),
        ("gap0.10", gap(0.10)),
        (
            "bulk",
            Optics {
                l_abs_mm: 1000.0,
                l_sc_mm: 138.0,
                ..publ
            },
        ),
        (
            "angular",
            Optics {
                silicon: Silicon::Angular,
                ..publ
            },
        ),
    ];
    let base = base_geometries();
    let mut out = Vec::new();
    for (name, o) in &sets {
        for (g, geom) in &base {
            out.push((format!("{name}_{g}"), *o, *geom));
        }
    }
    let g3 = base[0].1;
    for (a, t, n) in WINDOWS_KS1 {
        let g = Geom {
            sensor: Some(window([a, a], t, n)),
            ..g3
        };
        for (name, o) in [("published", publ), ("gap0.05", gap(0.05))] {
            out.push((format!("{name}_KS1G3_a{a:.0}_t{t:.2}_n{n:.2}"), o, g));
        }
    }
    for (name, geom) in &base[5..] {
        for a in [3.0, 4.0] {
            let g = Geom {
                sensor: Some(window([a, a], 0.20, 1.52)),
                ..*geom
            };
            out.push((format!("gap0.05_{name}_a{a:.0}_t0.20_n1.52"), gap(0.05), g));
        }
    }
    let resin = Geom {
        n_coupling: 1.42,
        ..g3
    };
    out.push(("published_KS1G3_nc1.42".into(), publ, resin));
    out
}

/// Library tables reproduce TM.12 exactly; the tracer of this file agrees with them when the
/// silicon accepts everything.
fn check() {
    let old = read("validation/tm12/optics_summary_tm12.json");
    let publ = published();
    let mut rows = Map::new();
    for ((name, g), rec) in base_geometries().iter().zip([
        "KS1G3_published_full",
        "KS1G20_published_full",
        "KS4G3_published_2mm",
        "KS4G3_published_4mm",
        "KS4G20_published_4mm",
    ]) {
        let want: Vec<f64> = old["tables"][rec]["slice_lce"]
            .as_array()
            .expect("record")
            .iter()
            .map(|x| x.as_f64().expect("lce"))
            .collect();
        let lib = table(&publ, g, false);
        let worst_old = want
            .iter()
            .zip(col(&lib, "lce"))
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f64::max);
        assert!(worst_old < 1e-12, "{name}: TM.12 table not reproduced");
        let own = table(&publ, g, true);
        let dev = |k: &str| {
            col(&own, k)
                .iter()
                .zip(col(&lib, k))
                .map(|(a, b)| (a / b - 1.0).abs())
                .fold(0.0, f64::max)
        };
        let (l, t) = (dev("lce"), dev("mean_transit_ps"));
        println!("{name}: own tracer, largest slice deviation LCE {l:.4} transit {t:.4}");
        assert!(l < 0.01 && t < 0.02, "{name}: tracer differs from library");
        rows.insert(
            name.to_string(),
            json!({"tm12_table_max_abs_diff": worst_old, "own_tracer_lce_max_rel_dev": l,
                "own_tracer_transit_max_rel_dev": t}),
        );
    }
    let v = json!({"task": "TM.16", "limits": {"lce": 0.01, "transit": 0.02}, "rows": rows});
    write("validation/tm15/optics_check_tm16.json", &v);
}

fn write(p: &str, v: &Value) {
    std::fs::write(p, serde_json::to_string_pretty(v).expect("json") + "\n").expect("write");
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("check") {
        return check();
    }
    std::fs::create_dir_all("target/tm16").expect("mkdir");
    let mut small = Map::new();
    for (name, o, g) in jobs() {
        let path = format!("target/tm16/{name}.json");
        let key = json!(format!("{o:?} {g:?} {PHOTONS}"));
        let kept = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .filter(|v| v["inputs"] == key);
        let t = kept.unwrap_or_else(|| {
            let v = json!({"inputs": key, "slices": table(&o, &g, o.silicon != Silicon::Black)});
            std::fs::write(&path, v.to_string()).expect("write");
            v
        });
        let s = t["slices"].as_array().expect("slices");
        let mean = |k: &str| col(s, k).iter().sum::<f64>() / s.len() as f64;
        println!(
            "{name}: LCE {:.4} beside {:.4} transit {:.0} ps",
            mean("lce"),
            mean("edge_lost"),
            mean("mean_transit_ps")
        );
        small.insert(
            name,
            json!({"mean_lce": mean("lce"), "mean_edge_lost": mean("edge_lost"),
                "slice_lce": col(s, "lce"), "slice_mean_transit_ps": col(s, "mean_transit_ps")}),
        );
    }
    write(
        "validation/tm15/optics_summary_tm16.json",
        &json!({"task": "TM.16", "photons_per_slice": PHOTONS, "tables": small}),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silicon_acceptance_limits() {
        // normal incidence from n = 1.582: R = ((4.8 - 1.582) / (4.8 + 1.582))^2
        assert!((reflectance(1.582, N_SILICON, 1.0) - 0.254_25).abs() < 1e-4);
        assert!((relative_transmission(1.582, 1.0) - 1.0).abs() < 1e-12);
        assert!(relative_transmission(1.582, 0.05) < 0.6);
        assert_eq!(reflectance(1.82, 1.0, 0.5), 1.0);
    }
}
