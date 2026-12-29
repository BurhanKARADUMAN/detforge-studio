//! TM.8 step 1: LCE and optical transit-time distributions of the two Nadig-2023 crystals from
//! the sourced optical inputs in `validation/tm8/criteria_tm8.json` (read only). Three optical
//! states (centre, LCE-min corner, LCE-max corner of the remaining scanned axes) are chosen by LCE
//! alone; each gets a uniform-emission run (gamma depth OFF) and a depth-resolved set of runs
//! (emission at the centre of each depth slice; gamma depth ON). The measured CTR is never read.
//! Large histograms go to `target/tm8/optics_tm8.json` (not committed); a compact summary goes to
//! `validation/tm8/optics_summary_tm8.json`.
//!   cargo run --release -p df-optics --example tm8_lce
use df_optics::medium::common_media;
use df_optics::sim::{simulate_with_options, SimOptions, SimRequest, SimResult};
use df_optics::surface::{SurfaceFinish, TeflonWrap};
use serde_json::{json, Value};

fn num(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or_else(|| panic!("missing {k}"))
}

#[derive(Clone, Copy)]
struct Optics {
    refl: f64,
    sigma: f64,
    air_gap: bool,
}

struct Fixed {
    n_cr: f64,
    l_abs_mm: f64,
    n_coupling: f64,
    bins: usize,
    steps: usize,
    seed: u64,
}

fn run(
    half: [f64; 3],
    o: &Optics,
    f: &Fixed,
    photons: u64,
    seed: u64,
    pos: Option<[f64; 3]>,
) -> SimResult {
    let mut crystal = common_media::lyso();
    crystal.refractive_index = f.n_cr;
    crystal.absorption_length_um = f.l_abs_mm * 1000.0;
    let mut req = SimRequest::new(crystal, SurfaceFinish::Polished, photons, seed);
    req.half_sizes = half;
    req.pde = 1.0;
    req.max_tracks = 0;
    req.time_bins = f.bins;
    req.max_steps = f.steps;
    req.emission_pos_mm = pos;
    simulate_with_options(
        &req,
        &SimOptions {
            coupling_index: Some(f.n_coupling),
            teflon: Some(TeflonWrap {
                reflectivity: o.refl,
                air_gap: o.air_gap,
                sigma_alpha_rad: o.sigma,
            }),
            scatter_length_mm: None, // bulk scattering neglected (arXiv:1807.03457, Sec. 2.2)
        },
    )
}

fn quantile(hist: &[(f64, f64)], q: f64) -> f64 {
    let tot: f64 = hist.iter().map(|h| h.1).sum();
    let mut acc = 0.0;
    for &(t, c) in hist {
        acc += c;
        if acc >= q * tot {
            return t;
        }
    }
    hist.last().map_or(0.0, |h| h.0)
}

fn summary(r: &SimResult) -> Value {
    let tot: f64 = r.transit_hist.iter().map(|h| h.1).sum();
    let mean = r.transit_hist.iter().map(|h| h.0 * h.1).sum::<f64>() / tot.max(1.0);
    let bw = if r.transit_hist.len() > 1 {
        r.transit_hist[1].0 - r.transit_hist[0].0
    } else {
        0.0
    };
    json!({
        "emitted": r.emitted, "detected": r.detected, "absorbed": r.absorbed,
        "escaped": r.escaped, "step_limit_lost": r.step_limit_lost, "lce": r.lce,
        "lce_stat_err": (r.lce * (1.0 - r.lce) / r.emitted as f64).sqrt(),
        "transit_mean_ns": mean,
        "transit_q01_ns": quantile(&r.transit_hist, 0.01),
        "transit_q50_ns": quantile(&r.transit_hist, 0.5),
        "transit_q90_ns": quantile(&r.transit_hist, 0.9),
        "transit_q99_ns": quantile(&r.transit_hist, 0.99),
        "transit_max_bin_ns": r.transit_hist.last().map(|h| h.0 + 0.5 * bw),
        "transit_bin_width_ns": bw,
    })
}

fn params_json(o: &Optics) -> Value {
    json!({"teflon_reflectivity": o.refl, "sigma_alpha_rad": o.sigma, "air_gap": o.air_gap})
}

fn main() {
    let raw = std::fs::read("validation/tm8/criteria_tm8.json").expect("tm8 lock");
    let c: Value = serde_json::from_slice(&raw).unwrap();
    let op = &c["optics"];
    let sc = &c["scan"];
    let f = Fixed {
        n_cr: num(&op["n_crystal"], "value"),
        l_abs_mm: num(&op["l_abs_mm"], "value"),
        n_coupling: num(&op["n_coupling"], "value"),
        bins: sc["time_bins"].as_u64().unwrap() as usize,
        steps: sc["max_steps"].as_u64().unwrap() as usize,
        seed: sc["seed"].as_u64().unwrap(),
    };
    let r_c = num(&op["ptfe_reflectivity"], "centre");
    let r_r = [
        op["ptfe_reflectivity"]["range"][0].as_f64().unwrap(),
        op["ptfe_reflectivity"]["range"][1].as_f64().unwrap(),
    ];
    let s_c = num(&op["sigma_alpha_rad"], "centre");
    let s_r = [
        op["sigma_alpha_rad"]["range"][0].as_f64().unwrap(),
        op["sigma_alpha_rad"]["range"][1].as_f64().unwrap(),
    ];
    let centre = Optics {
        refl: r_c,
        sigma: s_c,
        air_gap: op["air_gap"]["centre"].as_bool().unwrap(),
    };
    let (ph_corner, ph_uni, ph_bin) = (
        sc["photons_corner"].as_u64().unwrap(),
        sc["photons_uniform_state"].as_u64().unwrap(),
        c["gamma_depth"]["photons_per_depth_bin"].as_u64().unwrap(),
    );
    let mut big = Vec::new();
    let mut small = Vec::new();
    for key in ["A", "B"] {
        let g = &c["geometry"][key];
        let hs = [
            g["half_sizes_mm"][0].as_f64().unwrap(),
            g["half_sizes_mm"][1].as_f64().unwrap(),
            g["half_sizes_mm"][2].as_f64().unwrap(),
        ];
        let nb = c["gamma_depth"]["bins"][key].as_u64().unwrap() as usize;
        // 2^3 corners, bit order [R, sigma_alpha, air_gap]; selection by LCE only
        let mut corners = Vec::new();
        let mut lo: Option<(f64, Optics)> = None;
        let mut hi: Option<(f64, Optics)> = None;
        for m in 0..8u32 {
            let b = |k: u32| ((m >> k) & 1) as usize;
            let o = Optics {
                refl: r_r[b(0)],
                sigma: s_r[b(1)],
                air_gap: b(2) == 0,
            };
            let r = run(hs, &o, &f, ph_corner, f.seed, None);
            corners.push(json!({"mask": m, "params": params_json(&o), "lce": r.lce,
                "step_limit_lost": r.step_limit_lost}));
            if lo.as_ref().is_none_or(|(l, _)| r.lce < *l) {
                lo = Some((r.lce, o));
            }
            if hi.as_ref().is_none_or(|(l, _)| r.lce > *l) {
                hi = Some((r.lce, o));
            }
        }
        println!(
            "{key}: corner LCE min {:.4}  max {:.4}",
            lo.as_ref().unwrap().0,
            hi.as_ref().unwrap().0
        );
        let mut states_big = serde_json::Map::new();
        let mut states_small = serde_json::Map::new();
        for (name, o) in [
            ("centre", centre),
            ("lce_min_corner", lo.unwrap().1),
            ("lce_max_corner", hi.unwrap().1),
        ] {
            let uni = run(hs, &o, &f, ph_uni, f.seed, None);
            let mut slices_big = Vec::new();
            let mut slices_small = Vec::new();
            let len = 2.0 * hs[2];
            for k in 0..nb {
                // depth slice k measured from the -Z face; emission at the slice centre (sim z in [-h, h])
                let d_lo = len * k as f64 / nb as f64;
                let d_hi = len * (k + 1) as f64 / nb as f64;
                let z = 0.5 * (d_lo + d_hi) - hs[2];
                let r = run(
                    hs,
                    &o,
                    &f,
                    ph_bin,
                    f.seed ^ (0x9E37 + k as u64),
                    Some([0.0, 0.0, z]),
                );
                slices_small
                    .push(json!({"d_lo_mm": d_lo, "d_hi_mm": d_hi, "summary": summary(&r)}));
                slices_big.push(json!({"d_lo_mm": d_lo, "d_hi_mm": d_hi, "lce": r.lce,
                    "transit_hist": r.transit_hist}));
            }
            println!(
                "{key} {name}: LCE uniform {:.4}  slices {:?}",
                uni.lce,
                slices_small
                    .iter()
                    .map(|s| (s["summary"]["lce"].as_f64().unwrap() * 1e4).round() / 1e4)
                    .collect::<Vec<_>>()
            );
            states_small.insert(
                name.into(),
                json!({"params": params_json(&o), "uniform": summary(&uni), "slices": slices_small}),
            );
            states_big.insert(
                name.into(),
                json!({"params": params_json(&o), "uniform_lce": uni.lce,
                    "uniform_hist": uni.transit_hist, "slices": slices_big}),
            );
        }
        small.push(
            json!({"id": g["id"], "half_sizes_mm": hs, "corners": corners, "states": states_small}),
        );
        big.push(json!({"id": g["id"], "half_sizes_mm": hs, "states": states_big}));
    }
    std::fs::create_dir_all("target/tm8").expect("mkdir target");
    std::fs::write(
        "target/tm8/optics_tm8.json",
        serde_json::to_string(&json!({"task": "TM.8", "points": big})).unwrap(),
    )
    .expect("write big");
    std::fs::write(
        "validation/tm8/optics_summary_tm8.json",
        serde_json::to_string_pretty(&json!({"task": "TM.8", "step": "optics",
            "criteria_lock_bytes": raw.len(), "n_coupling": f.n_coupling, "points": small}))
        .unwrap(),
    )
    .expect("write summary");
}
