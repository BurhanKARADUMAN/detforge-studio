//! TM.11 (POST-HOC): extra optical runs for the KS.1 root-cause audit, with the locked TM.8/KS.1
//! optical inputs (read only). No state is selected here; three questions:
//!
//! - `transverse`: KS.1 emitted every depth slice from the crystal AXIS. A 511 keV beam that
//!   covers the 2x2 mm face interacts uniformly in x and y, so the slice should be emitted over
//!   the full cross-section (midpoints of a 3x3 grid in one quadrant; the other three follow
//!   from the mirror symmetry of the box).
//! - `sigma_*`: how light and transit time move between sigma_alpha = 0 and 0.20 (axis emission,
//!   other inputs at the centre).
//! - `contact_*`: wrap in optical contact (no air gap) at the tabulated PTFE reflectivities of 4
//!   and 8 layers (TM.8 lock).
//!
//! Every 2x2x3 state also gets the uniform LCE at the KS.1 couplings 1.42 and 1.0 (L2, L3).
//! Output: `target/tm11/optics_tm11.json` (large), `validation/tm11/optics_summary_tm11.json`.
//!
//! `cargo run --release -p df-optics --example tm11_lce`
use df_optics::medium::common_media;
use df_optics::sim::{simulate_with_options, SimOptions, SimRequest, SimResult};
use df_optics::surface::{SurfaceFinish, TeflonWrap};
use serde_json::{json, Value};

const PHOTONS_SLICE: u64 = 200_000;
/// Common transit-histogram bin [ns] for merging runs.
const BIN_NS: f64 = 0.001;
const SIGMAS: [f64; 5] = [0.02, 0.05, 0.10, 0.15, 0.20];

fn num(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or_else(|| panic!("missing {k}"))
}

fn read(p: &str) -> Value {
    serde_json::from_slice(&std::fs::read(p).unwrap_or_else(|e| panic!("{p}: {e}")))
        .unwrap_or_else(|e| panic!("{p}: {e}"))
}

struct Setup {
    half: [f64; 3],
    n_cr: f64,
    l_abs_mm: f64,
    n_coupling: f64,
    time_bins: usize,
    max_steps: usize,
}

struct State {
    name: String,
    wrap: TeflonWrap,
    transverse: bool,
}

fn run(
    s: &Setup,
    wrap: &TeflonWrap,
    n_coupling: f64,
    photons: u64,
    seed: u64,
    pos: Option<[f64; 3]>,
) -> SimResult {
    let mut crystal = common_media::lyso();
    crystal.refractive_index = s.n_cr;
    crystal.absorption_length_um = s.l_abs_mm * 1000.0;
    let mut req = SimRequest::new(crystal, SurfaceFinish::Polished, photons, seed);
    req.half_sizes = s.half;
    req.pde = 1.0;
    req.max_tracks = 0;
    req.time_bins = s.time_bins;
    req.max_steps = s.max_steps;
    req.emission_pos_mm = pos;
    simulate_with_options(
        &req,
        &SimOptions {
            coupling_index: Some(n_coupling),
            teflon: Some(TeflonWrap {
                reflectivity: wrap.reflectivity,
                air_gap: wrap.air_gap,
                sigma_alpha_rad: wrap.sigma_alpha_rad,
            }),
            scatter_length_mm: None,
        },
    )
}

/// Merged result of equal-size runs: (LCE, mean transit [ns], transit histogram on `BIN_NS`).
fn merge(runs: &[SimResult]) -> (f64, f64, Vec<(f64, f64)>) {
    let mut h: Vec<f64> = Vec::new();
    let (mut sum, mut tot) = (0.0, 0.0);
    for &(t, c) in runs.iter().flat_map(|r| &r.transit_hist) {
        let i = (t / BIN_NS) as usize;
        if i >= h.len() {
            h.resize(i + 1, 0.0);
        }
        h[i] += c;
        sum += t * c;
        tot += c;
    }
    let lce = runs.iter().map(|r| r.lce).sum::<f64>() / runs.len() as f64;
    let hist = h
        .into_iter()
        .enumerate()
        .map(|(i, c)| ((i as f64 + 0.5) * BIN_NS, c))
        .collect();
    (lce, sum / tot, hist)
}

fn main() {
    let c8 = read("validation/tm8/criteria_tm8.json");
    let k1 = read("validation/ks1/criteria_ks1.json");
    let (op, sc) = (&c8["optics"], &c8["scan"]);
    let seed = k1["seed"].as_u64().expect("seed");
    let rr = &op["ptfe_reflectivity"];
    let sigma0 = num(&op["sigma_alpha_rad"], "centre");
    let air_gap0 = op["air_gap"]["centre"].as_bool().expect("air gap");
    let grid = [1.0 / 6.0, 0.5, 5.0 / 6.0];
    let mut big = serde_json::Map::new();
    let mut small = serde_json::Map::new();
    for geom in ["G3", "G20"] {
        let hs = &k1["geometry"][geom]["half_sizes_mm"];
        let half = [0, 1, 2].map(|i| hs[i].as_f64().expect("half size"));
        let nb = k1["geometry"][geom]["depth_bins"].as_u64().expect("bins") as usize;
        let s = Setup {
            half,
            n_cr: num(&op["n_crystal"], "value"),
            l_abs_mm: num(&op["l_abs_mm"], "value"),
            n_coupling: num(&op["n_coupling"], "value"),
            time_bins: sc["time_bins"].as_u64().expect("time_bins") as usize,
            max_steps: sc["max_steps"].as_u64().expect("max_steps") as usize,
        };
        let state = |name: String, refl: f64, sigma: f64, air_gap: bool, transverse: bool| State {
            name,
            wrap: TeflonWrap {
                reflectivity: refl,
                air_gap,
                sigma_alpha_rad: sigma,
            },
            transverse,
        };
        let r0 = num(rr, "centre");
        let mut states = vec![state("transverse".into(), r0, sigma0, air_gap0, true)];
        if geom == "G3" {
            states.extend(SIGMAS.map(|v| state(format!("sigma_{v:.2}"), r0, v, air_gap0, false)));
        }
        for layers in ["4", "8"] {
            let r = num(&rr["table_by_layers"], layers);
            states.push(state(format!("contact_{r:.3}"), r, sigma0, false, true));
        }
        for st in &states {
            let w = &st.wrap;
            let (mut sl_big, mut lces, mut means) = (Vec::new(), Vec::new(), Vec::new());
            for k in 0..nb {
                let z = 2.0 * half[2] * (k as f64 + 0.5) / nb as f64 - half[2];
                let pos: Vec<[f64; 3]> = if st.transverse {
                    grid.iter()
                        .flat_map(|&x| grid.map(|y| [x * half[0], y * half[1], z]))
                        .collect()
                } else {
                    vec![[0.0, 0.0, z]]
                };
                let photons = PHOTONS_SLICE / pos.len() as u64;
                let runs: Vec<SimResult> = pos
                    .iter()
                    .enumerate()
                    .map(|(j, p)| {
                        let sd = seed.wrapping_add(((k * 16 + j) as u64 + 1) * 0x9E37_79B9);
                        run(&s, w, s.n_coupling, photons, sd, Some(*p))
                    })
                    .collect();
                assert!(runs.iter().all(|r| r.step_limit_lost == 0), "step limit");
                let (lce, mean, hist) = merge(&runs);
                lces.push(lce);
                means.push(mean * 1e3);
                sl_big.push(json!({"lce": lce, "transit_hist": hist}));
            }
            let uniform = |n_c: f64| run(&s, w, n_c, 1_000_000, seed, None).lce;
            let uni = uniform(s.n_coupling);
            let other = (geom == "G3").then(|| [uniform(1.42), uniform(1.0)]);
            println!(
                "{geom} {}: LCE {uni:.4} (n 1.42, 1.0: {other:.4?}) slices {lces:.3?} ps {means:.0?}",
                st.name
            );
            let key = format!("{geom}_{}", st.name);
            small.insert(
                key.clone(),
                json!({"refl": w.reflectivity, "sigma": w.sigma_alpha_rad, "air_gap": w.air_gap,
                    "lce_uniform": uni, "lce_uniform_n1.42_n1.0": other, "slice_lce": lces,
                    "slice_mean_transit_ps": means}),
            );
            big.insert(key, json!({"slices": sl_big}));
        }
    }
    std::fs::create_dir_all("target/tm11").expect("mkdir");
    std::fs::create_dir_all("validation/tm11").expect("mkdir");
    std::fs::write(
        "target/tm11/optics_tm11.json",
        serde_json::to_string(&json!({"task": "TM.11", "states": big})).expect("json"),
    )
    .expect("write big");
    std::fs::write(
        "validation/tm11/optics_summary_tm11.json",
        serde_json::to_string_pretty(&json!({"task": "TM.11", "post_hoc": true,
            "photons_per_slice": PHOTONS_SLICE, "states": small}))
        .expect("json"),
    )
    .expect("write summary");
}
