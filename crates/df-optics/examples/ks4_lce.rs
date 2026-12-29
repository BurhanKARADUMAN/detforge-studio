//! KS.4 (blind forecast): light collection and transit-time tables of the LGSO bars with the
//! TM.11 optics (depth slices emitted over the full cross-section). All inputs come from
//! `validation/ks4/criteria_ks4.json` (locked before the run) and the TM.8 lock.
//!
//! One file per geometry and state in `target/ks4/`; a finished file with the same inputs is not
//! recomputed, so the run can be split. The summary is written once every state is there.
//!
//! `cargo run --release -p df-optics --example ks4_lce [-- <geometry>]`
use df_optics::medium::common_media;
use df_optics::sim::{simulate_with_options, SimOptions, SimRequest, SimResult};
use df_optics::surface::{SurfaceFinish, TeflonWrap};
use serde_json::{json, Value};

/// Common transit-histogram bin [ns] for merging runs.
const BIN_NS: f64 = 0.001;

fn num(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or_else(|| panic!("missing {k}"))
}

fn read(p: &str) -> Value {
    serde_json::from_slice(&std::fs::read(p).unwrap_or_else(|e| panic!("{p}: {e}")))
        .unwrap_or_else(|e| panic!("{p}: {e}"))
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
    let c = read("validation/ks4/criteria_ks4.json");
    let c8 = read("validation/tm8/criteria_tm8.json");
    let only = std::env::args().nth(1);
    let (op, sc) = (&c["optics"], &c8["scan"]);
    let seed = c["seed"].as_u64().expect("seed");
    let photons = op["photons_per_slice"].as_u64().expect("photons");
    let n_coupling = num(op, "n_coupling");
    let air_gap = op["air_gap"].as_bool().expect("air gap");
    let grid = [1.0 / 6.0, 0.5, 5.0 / 6.0];
    std::fs::create_dir_all("target/ks4").expect("mkdir");
    let mut small = serde_json::Map::new();
    let mut complete = true;
    for (geom, g) in c["geometry"].as_object().expect("geometry") {
        let half = [0, 1, 2].map(|i| g["half_sizes_mm"][i].as_f64().expect("half size"));
        let nb = g["depth_bins"].as_u64().expect("bins") as usize;
        for st in op["states"].as_array().expect("states") {
            let name = st["name"].as_str().expect("name");
            let path = format!("target/ks4/optics_{geom}_{name}.json");
            let inputs = json!({"geometry": g, "state": st, "air_gap": air_gap, "seed": seed,
                "photons": photons, "n_coupling": n_coupling, "scan": sc,
                "n_crystal": c8["optics"]["n_crystal"]["value"],
                "l_abs_mm": c8["optics"]["l_abs_mm"]["value"]});
            let done = std::fs::read(&path)
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                .filter(|v| v["inputs"] == inputs);
            let table = match done {
                Some(v) => v,
                None if only.as_ref().is_some_and(|o| o != geom) => {
                    complete = false;
                    continue;
                }
                None => {
                    let mut slices = Vec::new();
                    for k in 0..nb {
                        let z = 2.0 * half[2] * (k as f64 + 0.5) / nb as f64 - half[2];
                        let pos: Vec<[f64; 3]> = grid
                            .iter()
                            .flat_map(|&x| grid.map(|y| [x * half[0], y * half[1], z]))
                            .collect();
                        let runs: Vec<SimResult> = pos
                            .iter()
                            .enumerate()
                            .map(|(j, p)| {
                                let mut crystal = common_media::lyso();
                                crystal.refractive_index = num(&c8["optics"]["n_crystal"], "value");
                                crystal.absorption_length_um =
                                    num(&c8["optics"]["l_abs_mm"], "value") * 1000.0;
                                let mut req = SimRequest::new(
                                    crystal,
                                    SurfaceFinish::Polished,
                                    photons / pos.len() as u64,
                                    seed.wrapping_add(((k * 16 + j) as u64 + 1) * 0x9E37_79B9),
                                );
                                req.half_sizes = half;
                                req.pde = 1.0;
                                req.max_tracks = 0;
                                req.time_bins = num(sc, "time_bins") as usize;
                                req.max_steps = num(sc, "max_steps") as usize;
                                req.emission_pos_mm = Some(*p);
                                simulate_with_options(
                                    &req,
                                    &SimOptions {
                                        coupling_index: Some(n_coupling),
                                        teflon: Some(TeflonWrap {
                                            reflectivity: num(st, "refl"),
                                            air_gap,
                                            sigma_alpha_rad: num(st, "sigma"),
                                        }),
                                        scatter_length_mm: None,
                                    },
                                )
                            })
                            .collect();
                        assert!(runs.iter().all(|r| r.step_limit_lost == 0), "step limit");
                        let (lce, mean, hist) = merge(&runs);
                        slices.push(json!({"lce": lce, "mean_transit_ps": mean * 1e3,
                            "transit_hist": hist}));
                    }
                    let v = json!({"inputs": inputs, "slices": slices});
                    std::fs::write(&path, serde_json::to_string(&v).expect("json"))
                        .unwrap_or_else(|e| panic!("{path}: {e}"));
                    v
                }
            };
            let col = |k: &str| -> Vec<f64> {
                let s = table["slices"].as_array().expect("slices");
                s.iter().map(|v| num(v, k)).collect()
            };
            let (lce, mean) = (col("lce"), col("mean_transit_ps"));
            println!("{geom} {name}: LCE {lce:.3?} transit ps {mean:.0?}");
            small.insert(
                format!("{geom}_{name}"),
                json!({"refl": st["refl"], "sigma": st["sigma"], "air_gap": air_gap,
                    "slice_lce": lce, "slice_mean_transit_ps": mean}),
            );
        }
    }
    if !complete {
        println!("incomplete: summary not written");
        return;
    }
    std::fs::write(
        "validation/ks4/optics_summary_ks4.json",
        serde_json::to_string_pretty(&json!({"task": "KS.4", "n_coupling": n_coupling,
            "photons_per_slice": photons, "states": small}))
        .expect("json"),
    )
    .expect("write summary");
}
