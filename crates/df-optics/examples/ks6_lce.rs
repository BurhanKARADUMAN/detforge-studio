//! KS.6 (blind forecast): depth-slice light tables of the 2x2x3 and 3x3x20 mm LYSO bars with the
//! published optics of TM.12, unchanged. Centre: sensor covers the whole end face. The cover
//! windows of the uncertainty draws use the TM.12 `SensorWindow`. All inputs come from
//! `validation/ks6/criteria_ks6.json` (written before the first run) and the TM.12 inputs.
//!
//! One file per state in `target/ks6/`; a finished file with the same inputs is kept, so the run
//! can be split. The summary is written once every state is there.
//!
//!   cargo run --release -p df-optics --example ks6_lce -- check   (reproduces TM.12 exactly)
//!   cargo run --release -p df-optics --example ks6_lce            (repeat until complete)
use df_optics::medium::common_media;
use df_optics::sim::{simulate_extended, SensorWindow, SimExtras, SimOptions, SimRequest};
use df_optics::surface::{ContactWrap, SurfaceFinish};
use serde_json::{json, Value};

/// Common transit-histogram bin [ns] for merging runs.
const BIN_NS: f64 = 0.001;
/// No new state is started after this wall time [s].
const BUDGET_S: u64 = 400;

fn num(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or_else(|| panic!("missing {k}"))
}

fn read(p: &str) -> Value {
    serde_json::from_slice(&std::fs::read(p).unwrap_or_else(|e| panic!("{p}: {e}")))
        .unwrap_or_else(|e| panic!("{p}: {e}"))
}

fn list(v: &Value) -> Vec<f64> {
    v.as_array()
        .expect("array")
        .iter()
        .map(|x| x.as_f64().expect("number"))
        .collect()
}

/// Depth slices emitted over the full cross-section, as `Job::table` of `tm12_lce`.
fn table(
    inp12: &Value,
    g: &Value,
    n_coupling: f64,
    sensor: Option<SensorWindow>,
    photons: u64,
    seed: u64,
) -> Vec<Value> {
    let pb = &inp12["published_optics"];
    let h = list(&g["half_sizes_mm"]);
    let half = [h[0], h[1], h[2]];
    let bins = num(g, "depth_bins") as usize;
    let grid = [1.0 / 6.0, 0.5, 5.0 / 6.0];
    (0..bins)
        .map(|k| {
            let z = 2.0 * half[2] * (k as f64 + 0.5) / bins as f64 - half[2];
            let pos: Vec<[f64; 3]> = grid
                .iter()
                .flat_map(|&x| grid.map(|y| [x * half[0], y * half[1], z]))
                .collect();
            let n = photons / pos.len() as u64;
            let mut h: Vec<f64> = Vec::new();
            let (mut lce, mut edge, mut sum, mut tot) = (0.0, 0.0, 0.0, 0.0);
            for (j, p) in pos.iter().enumerate() {
                let mut crystal = common_media::lyso();
                crystal.refractive_index = num(pb, "n_crystal");
                crystal.absorption_length_um = num(pb, "l_abs_mm") * 1000.0;
                let sd = seed.wrapping_add(((k * 16 + j) as u64 + 1) * 0x9E37_79B9);
                let mut req = SimRequest::new(crystal, SurfaceFinish::Polished, n, sd);
                req.half_sizes = half;
                req.pde = 1.0;
                req.max_tracks = 0;
                req.time_bins = num(inp12, "time_bins_new_optics") as usize;
                req.max_steps = 100_000;
                req.emission_pos_mm = Some(*p);
                let r = simulate_extended(
                    &req,
                    &SimOptions {
                        coupling_index: Some(n_coupling),
                        teflon: None,
                        scatter_length_mm: Some(num(pb, "scatter_length_mm")),
                    },
                    &SimExtras {
                        contact_wrap: Some(ContactWrap {
                            reflectivity: num(pb, "wrap_reflectivity"),
                            refractive_index: num(pb, "wrap_index"),
                            sigma_alpha_rad: num(pb, "sigma_alpha_deg").to_radians(),
                        }),
                        sensor,
                    },
                )
                .expect("inputs");
                assert_eq!(r.sim.step_limit_lost, 0, "step limit");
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
            json!({"lce": lce / np, "edge_lost": edge / np,
                "mean_transit_ps": sum / tot * 1e3, "transit_hist": hist})
        })
        .collect()
}

fn col(slices: &[Value], k: &str) -> Vec<f64> {
    slices.iter().map(|v| num(v, k)).collect()
}

fn save(path: &str, v: &Value) {
    std::fs::write(path, v.to_string()).unwrap_or_else(|e| panic!("{path}: {e}"));
}

/// The frozen sources must give the recorded TM.12 light tables of the KS.1 crystals bit for bit.
fn check(inp12: &Value) {
    let k1 = read("validation/ks1/criteria_ks1.json");
    let rec = read("validation/tm12/optics_summary_tm12.json");
    let seed = k1["seed"].as_u64().expect("seed");
    let photons = inp12["photons_per_slice"].as_u64().expect("photons");
    for g in ["G3", "G20"] {
        let s = table(inp12, &k1["geometry"][g], 1.582, None, photons, seed);
        let t = &rec["tables"][format!("KS1{g}_published_full")];
        assert_eq!(col(&s, "lce"), list(&t["slice_lce"]), "{g} LCE");
        let transit = list(&t["slice_mean_transit_ps"]);
        assert_eq!(col(&s, "mean_transit_ps"), transit, "{g} transit");
        save(&format!("target/ks6/check_{g}.json"), &json!({"slices": s}));
        println!("{g}: light tables identical to TM.12");
    }
}

fn main() {
    let inp12 = read("validation/tm12/inputs_tm12.json");
    std::fs::create_dir_all("target/ks6").expect("mkdir");
    if std::env::args().nth(1).as_deref() == Some("check") {
        check(&inp12);
        return;
    }
    let c = read("validation/ks6/criteria_ks6.json");
    let o = &c["optics"];
    let seed = c["seed"].as_u64().expect("seed");
    let photons = o["photons_per_slice"].as_u64().expect("photons");
    let n_coupling = num(o, "n_coupling");
    let t0 = std::time::Instant::now();
    let mut small = serde_json::Map::new();
    for (geom, g) in c["crystals"].as_object().expect("crystals") {
        // the window-free state first, then every window in front of the 3 mm and the 4 mm device
        let mut states = vec![("full".to_string(), None)];
        for active in [3.0, 4.0] {
            for t in list(&o["window_thickness_mm"]) {
                for n in list(&o["window_index"]) {
                    if t > 0.0 {
                        let w = SensorWindow {
                            active_half_mm: [0.5 * active; 2],
                            thickness_mm: t,
                            refractive_index: n,
                        };
                        states.push((format!("a{active:.0}_t{t:.2}_n{n:.2}"), Some(w)));
                    }
                }
            }
        }
        for (name, sensor) in states {
            let path = format!("target/ks6/optics_{geom}_{name}.json");
            let inputs = json!({"half_sizes_mm": g["half_sizes_mm"], "depth_bins": g["depth_bins"],
                "optics": inp12["published_optics"], "n_coupling": n_coupling, "seed": seed,
                "photons": photons, "time_bins": inp12["time_bins_new_optics"],
                "sensor": sensor.map(|s| json!([s.active_half_mm[0], s.thickness_mm,
                    s.refractive_index]))});
            let kept = std::fs::read(&path)
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                .filter(|v| v["inputs"] == inputs);
            let t = match kept {
                Some(v) => v,
                None if t0.elapsed().as_secs() > BUDGET_S => {
                    println!("incomplete, run again");
                    return;
                }
                None => {
                    let s = table(&inp12, g, n_coupling, sensor, photons, seed);
                    let v = json!({"inputs": inputs, "slices": s});
                    save(&path, &v);
                    v
                }
            };
            let s = t["slices"].as_array().expect("slices");
            let mean = |k: &str| col(s, k).iter().sum::<f64>() / s.len() as f64;
            let (lce, edge) = (mean("lce"), mean("edge_lost"));
            println!("{geom} {name}: LCE {lce:.4} edge lost {edge:.4}");
            small.insert(
                format!("{geom}_{name}"),
                json!({"slice_lce": col(s, "lce"), "mean_lce": lce, "mean_edge_lost": edge,
                    "slice_mean_transit_ps": col(s, "mean_transit_ps")}),
            );
        }
    }
    std::fs::write(
        "validation/ks6/optics_summary_ks6.json",
        serde_json::to_string_pretty(&json!({"task": "KS.6", "n_coupling": n_coupling,
            "photons_per_slice": photons, "states": small}))
        .expect("json")
            + "\n",
    )
    .expect("write summary");
    println!("complete");
}
