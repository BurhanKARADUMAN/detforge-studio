//! TM.15 / TM.16 (POST-HOC): depth-slice optical light tables for the twelve candidates locked in
//! `validation/tm15/criteria_tm15.json`. Model library code (`crates/df-optics/src`) is unchanged.
//!
//! Existing `target/tm12/` and `target/ks6/` tables are reused by `tm15_ctr`; this program builds
//! only the additional optical states required by TM.15 candidates and stores them in
//! `target/tm15/`. Finished files matching the same input key are kept so runs can be split.
//!
//!   cargo run --release -p df-optics --example tm15_lce
//!   cargo run --release -p df-optics --example tm15_lce -- --group a
//!   cargo run --release -p df-optics --example tm15_lce -- --group b --sensitivity
//!   cargo run --release -p df-optics --example tm15_lce -- --only airgap
use df_core::Rng;
use df_optics::geometry::{BoxGeometry, Intersection};
use df_optics::medium::common_media;
use df_optics::photon::{Photon, SurfaceInteractionCalculator, PS_PER_MM_VACUUM};
use df_optics::realsurface::resolve_realsurface_dir;
use df_optics::sim::{
    simulate_extended, ExtendedResult, SensorWindow, SimExtras, SimOptions, SimRequest,
};
use df_optics::surface::{ContactWrap, SurfaceFinish, SurfaceInteraction, TeflonWrap};
use rayon::prelude::*;
use serde_json::{json, Map, Value};
use std::f64::consts::TAU;
use std::time::Instant;

/// Common transit-histogram bin [ns] for merging emission-grid runs (matches TM.12 and KS.6).
const BIN_NS: f64 = 0.001;
/// Stop starting new jobs after this wall time [s] so long runs can be resumed cleanly.
const BUDGET_S: u64 = 400;
/// Photons per deterministic parallel block in the angular-Fresnel diagnostic tracker.
const PARALLEL_BLOCK_PHOTONS: u64 = 4_096;
/// Silicon refractive index at 420 nm for the `angular_fresnel_si` diagnostic candidate.
const N_SILICON_420NM: f64 = 4.8;
/// Guard on round trips between window/coupling/SiPM interfaces.
const MAX_ROUND_TRIPS: usize = 10_000;

fn num(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or_else(|| panic!("missing {k}"))
}

fn read(p: &str) -> Value {
    serde_json::from_slice(&std::fs::read(p).unwrap_or_else(|e| panic!("{p}: {e}")))
        .unwrap_or_else(|e| panic!("{p}: {e}"))
}

fn half_of(v: &Value) -> [f64; 3] {
    [0, 1, 2].map(|i| v["half_sizes_mm"][i].as_f64().expect("half size"))
}

#[derive(Clone, Debug)]
enum WrapKind {
    Contact(ContactWrap),
    Teflon(TeflonWrap),
    Davis(String),
}

#[derive(Clone, Debug)]
struct OpticsSpec {
    name: String,
    l_abs_mm: f64,
    scatter_mm: Option<f64>,
    wrap: WrapKind,
    time_bins: usize,
    angular_si_index: Option<f64>,
}

impl OpticsSpec {
    fn run(
        &self,
        half: [f64; 3],
        n_coupling: f64,
        sensor: Option<SensorWindow>,
        photons: u64,
        seed: u64,
        pos: [f64; 3],
    ) -> ExtendedResult {
        if let Some(n_si) = self.angular_si_index {
            return simulate_angular_si(self, half, n_coupling, sensor, n_si, photons, seed, pos);
        }
        let mut crystal = common_media::lyso();
        crystal.refractive_index = 1.82;
        crystal.absorption_length_um = self.l_abs_mm * 1000.0;
        let finish = match &self.wrap {
            WrapKind::Davis(surface) => SurfaceFinish::RealSurfaceDavis {
                surface: surface.clone(),
                data_dir: None,
            },
            WrapKind::Contact(_) | WrapKind::Teflon(_) => SurfaceFinish::Polished,
        };
        let mut req = SimRequest::new(crystal, finish, photons, seed);
        req.half_sizes = half;
        req.pde = 1.0;
        req.max_tracks = 0;
        req.time_bins = self.time_bins;
        req.max_steps = 100_000;
        req.emission_pos_mm = Some(pos);
        let (teflon, contact_wrap) = match &self.wrap {
            WrapKind::Contact(cw) => (None, Some(*cw)),
            WrapKind::Teflon(tw) => (Some(*tw), None),
            WrapKind::Davis(_) => (None, None),
        };
        let r = simulate_extended(
            &req,
            &SimOptions {
                coupling_index: Some(n_coupling),
                teflon,
                scatter_length_mm: self.scatter_mm,
            },
            &SimExtras {
                contact_wrap,
                sensor,
            },
        )
        .expect("optics inputs");
        assert_eq!(r.sim.step_limit_lost, 0, "step limit");
        r
    }
}

/// Unpolarized Fresnel reflectance `R` at `n1 -> n2` for `cos_i >= 0`, or `None` on TIR.
fn fresnel_unpolarized(n1: f64, n2: f64, cos_i: f64) -> Option<(f64, f64)> {
    let sin_i_sq = (1.0 - cos_i * cos_i).max(0.0);
    let sin_t_sq = (n1 / n2).powi(2) * sin_i_sq;
    if sin_t_sq > 1.0 {
        return None;
    }
    let cos_t = (1.0 - sin_t_sq).sqrt();
    let rs = ((n1 * cos_i - n2 * cos_t) / (n1 * cos_i + n2 * cos_t)).powi(2);
    let rp = ((n2 * cos_i - n1 * cos_t) / (n2 * cos_i + n1 * cos_t)).powi(2);
    Some(((0.5 * (rs + rp)).clamp(0.0, 1.0), cos_t))
}

/// Relative angular transmission `T(theta) / T(0)` at `n_in -> n_si` (1 at normal incidence so
/// the normal-incidence PDE is unchanged; reflected light returns to the crystal).
fn relative_si_transmission(n_in: f64, n_si: f64, cos_i: f64) -> f64 {
    let r0 = ((n_in - n_si) / (n_in + n_si)).powi(2);
    let t0 = (1.0 - r0).max(1e-12);
    let Some((r_ang, _)) = fresnel_unpolarized(n_in, n_si, cos_i.clamp(0.0, 1.0)) else {
        return 0.0;
    };
    ((1.0 - r_ang) / t0).clamp(0.0, 1.0)
}

fn isotropic_direction(rng: &mut Rng) -> [f64; 3] {
    let cos_t = 1.0 - 2.0 * rng.next_f64();
    let sin_t = (1.0 - cos_t * cos_t).max(0.0).sqrt();
    let phi = TAU * rng.next_f64();
    [sin_t * phi.cos(), sin_t * phi.sin(), cos_t]
}

fn exponential_sample(rng: &mut Rng, mean: f64) -> f64 {
    if mean <= 0.0 {
        return 0.0;
    }
    let u = rng.next_f64().clamp(f64::EPSILON, 1.0 - f64::EPSILON);
    -mean * (1.0 - u).ln()
}

enum WindowOutcome {
    Active {
        delay_ps: f64,
        cos_i: f64,
        n_in: f64,
    },
    Missed,
    BackToCrystal,
    Trapped,
}

fn cross_sensor_window(
    w: &SensorWindow,
    xy: [f64; 2],
    dir: [f64; 3],
    n_cr: f64,
    n_c: f64,
    rng: &mut Rng,
) -> WindowOutcome {
    let mut at = xy;
    let mut delay_ps = 0.0;
    let mut cos_i = dir[2].abs();
    let mut n_in = n_c;
    if w.thickness_mm > 0.0 {
        let calc = SurfaceInteractionCalculator;
        let face = [0.0, 0.0, 1.0];
        let mut into_window = None;
        for _ in 0..MAX_ROUND_TRIPS {
            let (i, d) = calc.calculate_interaction(
                dir,
                face,
                n_c,
                w.refractive_index,
                &SurfaceFinish::Polished,
                rng,
            );
            if i.is_refract() {
                into_window = Some(d);
                break;
            }
            let down = [dir[0], dir[1], -dir[2]];
            let (i, _) =
                calc.calculate_interaction(down, face, n_c, n_cr, &SurfaceFinish::Polished, rng);
            if i.is_refract() {
                return WindowOutcome::BackToCrystal;
            }
        }
        let Some(d) = into_window else {
            return WindowOutcome::Trapped;
        };
        let path = w.thickness_mm / d[2];
        at = [xy[0] + d[0] * path, xy[1] + d[1] * path];
        delay_ps = path * PS_PER_MM_VACUUM * w.refractive_index;
        cos_i = d[2].abs();
        n_in = w.refractive_index;
    }
    if at[0].abs() <= w.active_half_mm[0] && at[1].abs() <= w.active_half_mm[1] {
        WindowOutcome::Active {
            delay_ps,
            cos_i,
            n_in,
        }
    } else {
        WindowOutcome::Missed
    }
}

/// Diagnostic tracker for candidate `angular_fresnel_si`: identical box geometry, bulk
/// absorption/scattering, wrap and window physics as `df-optics`, plus normalized angular Fresnel
/// transmission `T(theta) / T(0)` into silicon (`n_si`) on the +Z SiPM face.
#[allow(clippy::too_many_arguments)]
fn simulate_angular_si(
    spec: &OpticsSpec,
    half: [f64; 3],
    n_coupling: f64,
    sensor: Option<SensorWindow>,
    n_si: f64,
    photons: u64,
    seed: u64,
    birth: [f64; 3],
) -> ExtendedResult {
    let n_cr = 1.82;
    let l_abs = spec.l_abs_mm;
    let l_sc = spec.scatter_mm;
    let max_steps = 100_000usize;
    let box_geom = BoxGeometry::new(half);
    let calc = SurfaceInteractionCalculator;

    let n_blocks = photons.div_ceil(PARALLEL_BLOCK_PHOTONS);
    let blocks: Vec<(u64, u64, u64, Vec<f64>)> = (0..n_blocks)
        .into_par_iter()
        .map(|block_idx| {
            let start = block_idx * PARALLEL_BLOCK_PHOTONS;
            let count = (photons - start).min(PARALLEL_BLOCK_PHOTONS);
            let mut rng = Rng::stream(seed, block_idx);
            let (mut detected, mut edge_lost, mut step_lost) = (0u64, 0u64, 0u64);
            let mut transit_ns = Vec::new();
            for _ in 0..count {
                let mut p = Photon::new(birth, isotropic_direction(&mut rng), 420.0, 0.0);
                let mut steps = 0usize;
                let mut finished = false;
                while steps < max_steps {
                    steps += 1;
                    let hits = box_geom.intersect_ray(p.position, p.direction);
                    let Some(hit) = Intersection::closest(&hits) else {
                        finished = true;
                        break;
                    };
                    let da = if l_abs > 0.0 {
                        exponential_sample(&mut rng, l_abs)
                    } else {
                        f64::INFINITY
                    };
                    let ds = match l_sc {
                        Some(ls) => exponential_sample(&mut rng, ls),
                        None => f64::INFINITY,
                    };
                    if da < hit.distance_mm && da <= ds {
                        finished = true;
                        break;
                    }
                    if ds < hit.distance_mm {
                        p.propagate(ds);
                        p.time_ps += ds * PS_PER_MM_VACUUM * (n_cr - 1.0);
                        p.direction = calc.scatter_rayleigh(p.direction, &mut rng);
                        continue;
                    }
                    p.propagate(hit.distance_mm);
                    p.time_ps += hit.distance_mm * PS_PER_MM_VACUUM * (n_cr - 1.0);

                    let det = hit.normal[2].abs() > 0.5 && hit.position[2] > 0.0;
                    if det {
                        let (inter, new_dir) = calc.calculate_interaction(
                            p.direction,
                            hit.normal,
                            n_cr,
                            n_coupling,
                            &SurfaceFinish::Polished,
                            &mut rng,
                        );
                        match inter {
                            SurfaceInteraction::Reflect { .. } | SurfaceInteraction::TIR => {
                                p.direction = new_dir;
                                p.n_reflections += 1;
                                for (pos, dir) in p.position.iter_mut().zip(p.direction) {
                                    *pos += dir * 1e-9;
                                }
                            }
                            SurfaceInteraction::Refract { .. } => {
                                let (delay_ps, cos_i, n_in) = match &sensor {
                                    Some(w) => match cross_sensor_window(
                                        w,
                                        [p.position[0], p.position[1]],
                                        new_dir,
                                        n_cr,
                                        n_coupling,
                                        &mut rng,
                                    ) {
                                        WindowOutcome::Active {
                                            delay_ps,
                                            cos_i,
                                            n_in,
                                        } => (delay_ps, cos_i, n_in),
                                        WindowOutcome::Missed => {
                                            edge_lost += 1;
                                            finished = true;
                                            break;
                                        }
                                        WindowOutcome::Trapped => {
                                            step_lost += 1;
                                            finished = true;
                                            break;
                                        }
                                        WindowOutcome::BackToCrystal => {
                                            p.direction[2] = -p.direction[2].abs();
                                            p.n_reflections += 1;
                                            p.position[2] -= 1e-9;
                                            continue;
                                        }
                                    },
                                    None => (0.0, new_dir[2].abs(), n_coupling),
                                };
                                let rel_t = relative_si_transmission(n_in, n_si, cos_i);
                                if rng.next_f64() < rel_t {
                                    p.time_ps += delay_ps;
                                    detected += 1;
                                    transit_ns.push((p.time_ps / 1000.0).max(0.0));
                                    finished = true;
                                    break;
                                }
                                // Reflected off the silicon face back into the crystal.
                                p.time_ps += 2.0 * delay_ps;
                                p.direction[2] = -p.direction[2].abs();
                                p.n_reflections += 1;
                                p.position[2] -= 1e-9;
                            }
                            SurfaceInteraction::Absorb => {
                                finished = true;
                                break;
                            }
                        }
                    } else {
                        let (inter, new_dir) = match &spec.wrap {
                            WrapKind::Contact(cw) => calc.calculate_contact_wrap(
                                p.direction,
                                hit.normal,
                                n_cr,
                                cw,
                                &mut rng,
                            ),
                            WrapKind::Teflon(tw) => calc.calculate_teflon_wrap(
                                p.direction,
                                hit.normal,
                                n_cr,
                                tw,
                                &mut rng,
                            ),
                            WrapKind::Davis(_) => unreachable!("davis not paired with angular_si"),
                        };
                        match inter {
                            SurfaceInteraction::Reflect { .. } | SurfaceInteraction::TIR => {
                                p.direction = new_dir;
                                p.n_reflections += 1;
                                for (pos, dir) in p.position.iter_mut().zip(p.direction) {
                                    *pos += dir * 1e-9;
                                }
                            }
                            SurfaceInteraction::Refract { .. } | SurfaceInteraction::Absorb => {
                                finished = true;
                                break;
                            }
                        }
                    }
                }
                if !finished {
                    step_lost += 1;
                }
            }
            (detected, edge_lost, step_lost, transit_ns)
        })
        .collect();

    let (mut detected, mut edge_lost, mut step_limit_lost) = (0u64, 0u64, 0u64);
    let total_t: usize = blocks.iter().map(|b| b.3.len()).sum();
    let mut transit_all = Vec::with_capacity(total_t);
    for (d, e, s, t) in blocks {
        detected += d;
        edge_lost += e;
        step_limit_lost += s;
        transit_all.extend_from_slice(&t);
    }
    assert_eq!(step_limit_lost, 0, "step limit in angular_si");
    let n_bins = spec.time_bins.max(1);
    let t_peak = transit_all.iter().fold(0.0_f64, |a, &b| a.max(b));
    let tw = (t_peak * 1.05).max(1e-3) / n_bins as f64;
    let mut counts = vec![0u64; n_bins];
    for t in &transit_all {
        counts[((t / tw) as usize).min(n_bins - 1)] += 1;
    }
    let transit_hist = counts
        .iter()
        .enumerate()
        .map(|(i, c)| ((i as f64 + 0.5) * tw, *c as f64))
        .collect();
    let sim = df_optics::SimResult {
        emitted: photons,
        detected,
        absorbed: 0,
        escaped: 0,
        lost: edge_lost + step_limit_lost,
        pde_missed: 0,
        step_limit_lost,
        lce: detected as f64 / photons as f64,
        half_sizes: half,
        arrival_hist: Vec::new(),
        transit_hist,
        mean_arrival_ns: None,
        tracks: Vec::new(),
        array_readout: None,
        warnings: Vec::new(),
    };
    ExtendedResult { sim, edge_lost }
}

struct Job {
    group: &'static str,
    name: String,
    half: [f64; 3],
    bins: usize,
    n_coupling: f64,
    seed: u64,
    optics: OpticsSpec,
    sensor: Option<SensorWindow>,
}

impl Job {
    fn table(&self, photons: u64) -> Value {
        let grid = [1.0 / 6.0, 0.5, 5.0 / 6.0];
        let mut slices = Vec::with_capacity(self.bins);
        for k in 0..self.bins {
            let z = 2.0 * self.half[2] * (k as f64 + 0.5) / self.bins as f64 - self.half[2];
            let pos: Vec<[f64; 3]> = grid
                .iter()
                .flat_map(|&x| grid.map(|y| [x * self.half[0], y * self.half[1], z]))
                .collect();
            let mut h: Vec<f64> = Vec::new();
            let (mut lce, mut edge, mut sum, mut tot) = (0.0, 0.0, 0.0, 0.0);
            for (j, p) in pos.iter().enumerate() {
                let sd = self
                    .seed
                    .wrapping_add(((k * 16 + j) as u64 + 1) * 0x9E37_79B9);
                let n = photons / pos.len() as u64;
                let r = self
                    .optics
                    .run(self.half, self.n_coupling, self.sensor, n, sd, *p);
                lce += r.sim.lce;
                edge += r.edge_lost as f64 / n as f64;
                for &(t, c) in &r.sim.transit_hist {
                    let i = (t / BIN_NS) as usize;
                    if i >= h.len() {
                        h.resize(i + 1, 0.0);
                    }
                    h[i] += c;
                    sum += t * c;
                    tot += c;
                }
            }
            let hist: Vec<(f64, f64)> = h
                .into_iter()
                .enumerate()
                .map(|(i, c)| ((i as f64 + 0.5) * BIN_NS, c))
                .collect();
            let np = pos.len() as f64;
            let mean_ps = if tot > 0.0 { sum / tot * 1e3 } else { 0.0 };
            slices.push(json!({
                "lce": lce / np,
                "edge_lost": edge / np,
                "mean_transit_ps": mean_ps,
                "transit_hist": hist,
            }));
        }
        json!({"slices": slices})
    }
}

struct Cli {
    group: String,
    only: Option<String>,
    sensitivity: bool,
}

fn parse_cli() -> Cli {
    let mut group = "all".to_string();
    let mut only = None;
    let mut sensitivity = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--group" => group = args.next().expect("missing --group value").to_lowercase(),
            "--only" => only = Some(args.next().expect("missing --only value")),
            "--sensitivity" => sensitivity = true,
            other => panic!("unknown argument: {other}"),
        }
    }
    Cli {
        group,
        only,
        sensitivity,
    }
}

fn build_jobs(include_sensitivity: bool) -> (Vec<Job>, u64, bool) {
    let c12 = read("validation/tm12/inputs_tm12.json");
    let k1 = read("validation/ks1/criteria_ks1.json");
    let k4 = read("validation/ks4/criteria_ks4.json");
    let k6 = read("validation/ks6/criteria_ks6.json");
    let pb = &c12["published_optics"];
    let time_bins = num(&c12, "time_bins_new_optics") as usize;
    let photons = c12["photons_per_slice"].as_u64().expect("photons");
    let seed1 = k1["seed"].as_u64().expect("seed1");
    let seed4 = k4["seed"].as_u64().expect("seed4");
    let seed6 = k6["seed"].as_u64().expect("seed6");

    let contact_pub = ContactWrap {
        reflectivity: num(pb, "wrap_reflectivity"),
        refractive_index: num(pb, "wrap_index"),
        sigma_alpha_rad: num(pb, "sigma_alpha_deg").to_radians(),
    };
    let pub_opt = OpticsSpec {
        name: "published".into(),
        l_abs_mm: num(pb, "l_abs_mm"),
        scatter_mm: Some(num(pb, "scatter_length_mm")),
        wrap: WrapKind::Contact(contact_pub),
        time_bins,
        angular_si_index: None,
    };
    let airgap_opt = |sigma: f64| OpticsSpec {
        name: format!("airgap{sigma:.2}"),
        l_abs_mm: num(pb, "l_abs_mm"),
        scatter_mm: Some(num(pb, "scatter_length_mm")),
        wrap: WrapKind::Teflon(TeflonWrap {
            reflectivity: num(pb, "wrap_reflectivity"),
            air_gap: true,
            sigma_alpha_rad: sigma,
        }),
        time_bins,
        angular_si_index: None,
    };
    let vdl_opt = OpticsSpec {
        name: "vdl".into(),
        l_abs_mm: 1000.0,
        scatter_mm: Some(138.0),
        wrap: WrapKind::Contact(contact_pub),
        time_bins,
        angular_si_index: None,
    };
    let angsi_opt = OpticsSpec {
        name: "angsi".into(),
        l_abs_mm: num(pb, "l_abs_mm"),
        scatter_mm: Some(num(pb, "scatter_length_mm")),
        wrap: WrapKind::Contact(contact_pub),
        time_bins,
        angular_si_index: Some(N_SILICON_420NM),
    };

    let ks4_win = |dev: &str| {
        let a = &k4["setup"]["devices"][dev]["active_mm"];
        SensorWindow {
            active_half_mm: [0, 1].map(|i| 0.5 * a[i].as_f64().expect("active")),
            thickness_mm: num(&c12["window_ks4"], "thickness_mm"),
            refractive_index: num(&c12["window_ks4"], "refractive_index"),
        }
    };
    let n4 = num(&k4["optics"], "n_coupling");
    let n6 = num(&k6["optics"], "n_coupling");
    let g1_3 = &k1["geometry"]["G3"];
    let g1_20 = &k1["geometry"]["G20"];
    let g4_3 = &k4["geometry"]["G2x2x3"];
    let g4_20 = &k4["geometry"]["G3x3x20"];
    let g6_3 = &k6["crystals"]["G2x2x3"];
    let g6_20 = &k6["crystals"]["G3x3x20"];

    let mut jobs = Vec::new();

    // Group A (sourced: true): resin_index_p7 (n_coupling = 1.42, zero thickness).
    jobs.push(Job {
        group: "a",
        name: "KS1G3_resin_n1.42_full".into(),
        half: half_of(g1_3),
        bins: num(g1_3, "depth_bins") as usize,
        n_coupling: 1.42,
        seed: seed1,
        optics: pub_opt.clone(),
        sensor: None,
    });

    // Helper: add all 7 base geometries (KS.1, KS.4 with window, KS.6) for a given optics spec.
    let push_all_geoms = |jobs: &mut Vec<Job>, spec: &OpticsSpec| {
        for (tag, g, nc, sd, sens) in [
            ("KS1G3", g1_3, 1.582, seed1, None),
            ("KS1G20", g1_20, 1.582, seed1, None),
            ("KS4G3_2mm", g4_3, n4, seed4, Some(ks4_win("2mm"))),
            ("KS4G3_4mm", g4_3, n4, seed4, Some(ks4_win("4mm"))),
            ("KS4G20_4mm", g4_20, n4, seed4, Some(ks4_win("4mm"))),
            ("KS6G3", g6_3, n6, seed6, None),
            ("KS6G20", g6_20, n6, seed6, None),
        ] {
            let (base_tag, suffix) = match tag.split_once('_') {
                Some((a, b)) => (a, b),
                None => (tag, "full"),
            };
            jobs.push(Job {
                group: "b",
                name: format!("{base_tag}_{}_{suffix}", spec.name),
                half: half_of(g),
                bins: num(g, "depth_bins") as usize,
                n_coupling: nc,
                seed: sd,
                optics: spec.clone(),
                sensor: sens,
            });
        }
    };

    // Candidate 6: wrap_airgap_s005 (+ optional sensitivity endpoints 0.00 and 0.10 rad).
    push_all_geoms(&mut jobs, &airgap_opt(0.05));
    if include_sensitivity {
        push_all_geoms(&mut jobs, &airgap_opt(0.00));
        push_all_geoms(&mut jobs, &airgap_opt(0.10));
    }

    // Candidate 7: wrap_realsurface_davis (conditional on local RealSurface 2.2 dataset).
    let has_davis = resolve_realsurface_dir(None).is_some();
    if has_davis {
        let davis_opt = OpticsSpec {
            name: "davis".into(),
            l_abs_mm: num(pb, "l_abs_mm"),
            scatter_mm: Some(num(pb, "scatter_length_mm")),
            wrap: WrapKind::Davis("PolishedTeflon".into()),
            time_bins,
            angular_si_index: None,
        };
        push_all_geoms(&mut jobs, &davis_opt);
    }

    // Candidate 8: bulk_attenuation_vdl (L_abs = 1000 mm, L_sc = 138 mm).
    push_all_geoms(&mut jobs, &vdl_opt);

    // Candidate 9: sipm_window_ks1_bracket (KS.1 protective windows; KS.4 and KS.6 exist).
    let ks1_windows = [
        ("a3_t0.40_n1.52", 3.0_f64, 0.40_f64, 1.52_f64),
        ("a3_t0.37_n1.53", 3.0, 0.37, 1.53),
        ("a3_t0.20_n1.41", 3.0, 0.20, 1.41),
        ("a4_t0.20_n1.41", 4.0, 0.20, 1.41),
        ("a3_t0.20_n1.57", 3.0, 0.20, 1.57),
    ];
    for &(label, active, thick, n_win) in &ks1_windows {
        let win = SensorWindow {
            active_half_mm: [0.5 * active; 2],
            thickness_mm: thick,
            refractive_index: n_win,
        };
        jobs.push(Job {
            group: "b",
            name: format!("KS1G3_win_{label}"),
            half: half_of(g1_3),
            bins: num(g1_3, "depth_bins") as usize,
            n_coupling: 1.582,
            seed: seed1,
            optics: pub_opt.clone(),
            sensor: Some(win),
        });
    }

    // Candidate 10: angular_fresnel_si (normalized SiPM angular Fresnel reflectance).
    push_all_geoms(&mut jobs, &angsi_opt);

    // Candidates 11 & 12: airgap (sigma = 0.05) combined with KS.1 and KS.6 windows.
    let ag05 = airgap_opt(0.05);
    for &(label, active, thick, n_win) in &ks1_windows {
        let win = SensorWindow {
            active_half_mm: [0.5 * active; 2],
            thickness_mm: thick,
            refractive_index: n_win,
        };
        jobs.push(Job {
            group: "b",
            name: format!("KS1G3_airgap0.05_win_{label}"),
            half: half_of(g1_3),
            bins: num(g1_3, "depth_bins") as usize,
            n_coupling: 1.582,
            seed: seed1,
            optics: ag05.clone(),
            sensor: Some(win),
        });
    }
    for (geom_tag, g) in [("KS6G3", g6_3), ("KS6G20", g6_20)] {
        for active in [3.0_f64, 4.0_f64] {
            let win = SensorWindow {
                active_half_mm: [0.5 * active; 2],
                thickness_mm: 0.20,
                refractive_index: 1.52,
            };
            jobs.push(Job {
                group: "b",
                name: format!("{geom_tag}_airgap0.05_win_a{active:.0}_t0.20_n1.52"),
                half: half_of(g),
                bins: num(g, "depth_bins") as usize,
                n_coupling: n6,
                seed: seed6,
                optics: ag05.clone(),
                sensor: Some(win),
            });
        }
    }

    (jobs, photons, has_davis)
}

fn main() {
    let cli = parse_cli();
    let (jobs, photons, has_davis) = build_jobs(cli.sensitivity);
    if !has_davis {
        println!("NOTE: RealSurface 2.2 LUT not found; wrap_realsurface_davis skipped.");
    }
    std::fs::create_dir_all("target/tm15").expect("mkdir target/tm15");
    let t0 = Instant::now();
    let mut summary = Map::new();
    let mut incomplete = false;

    for j in &jobs {
        if cli.group != "all" && j.group != cli.group {
            continue;
        }
        if cli.only.as_deref().is_some_and(|f| !j.name.contains(f)) {
            continue;
        }
        let path = format!("target/tm15/{}.json", j.name);
        let key = json!(format!(
            "{:?} {} {} {} {:?} {:?} {photons}",
            j.half, j.bins, j.n_coupling, j.seed, j.optics, j.sensor
        ));
        let kept = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .filter(|v| v["inputs"] == key);
        let t = match kept {
            Some(v) => v,
            None if t0.elapsed().as_secs() > BUDGET_S => {
                println!("budget reached before {}; rerun to finish", j.name);
                incomplete = true;
                break;
            }
            None => {
                let mut tbl = j.table(photons);
                tbl["inputs"] = key;
                std::fs::write(&path, tbl.to_string()).unwrap_or_else(|e| panic!("{path}: {e}"));
                tbl
            }
        };
        let slices = t["slices"].as_array().expect("slices");
        let mean = |k: &str| slices.iter().map(|s| num(s, k)).sum::<f64>() / slices.len() as f64;
        let (lce, edge, tr_ps) = (mean("lce"), mean("edge_lost"), mean("mean_transit_ps"));
        println!(
            "{}: LCE {:.4} edge_lost {:.4} transit {:.0} ps",
            j.name, lce, edge, tr_ps
        );
        summary.insert(
            j.name.clone(),
            json!({"mean_lce": lce, "mean_edge_lost": edge, "mean_transit_ps": tr_ps}),
        );
    }

    if !incomplete && cli.group == "all" && cli.only.is_none() {
        let out = json!({
            "task": "TM.16",
            "post_hoc": true,
            "photons_per_slice": photons,
            "realsurface_davis_available": has_davis,
            "tables": summary,
        });
        std::fs::write(
            "target/tm15/optics_summary_tm15.json",
            serde_json::to_string_pretty(&out).expect("json") + "\n",
        )
        .expect("write summary");
        println!("complete");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn angular_fresnel_is_unity_at_normal_and_decreases_toward_grazing() {
        let t0 = relative_si_transmission(1.582, N_SILICON_420NM, 1.0);
        assert!((t0 - 1.0).abs() < 1e-12, "{t0}");
        let t45 = relative_si_transmission(1.582, N_SILICON_420NM, 45.0_f64.to_radians().cos());
        let t75 = relative_si_transmission(1.582, N_SILICON_420NM, 75.0_f64.to_radians().cos());
        let t88 = relative_si_transmission(1.582, N_SILICON_420NM, 88.0_f64.to_radians().cos());
        assert!(t0 >= t45 && t45 > t75 && t75 > t88 && t88 > 0.0);
    }

    #[test]
    fn angular_fresnel_matches_plain_optics_when_index_matches() {
        // When n_si == n_coupling, relative_si_transmission == 1 at every angle.
        for deg in [0.0_f64, 30.0, 60.0, 85.0] {
            let t = relative_si_transmission(1.582, 1.582, deg.to_radians().cos());
            assert!((t - 1.0).abs() < 1e-12, "{deg}: {t}");
        }
    }
}
