//! TM.13 (POST-HOC diagnosis): depth-slice tables of the KS.1 crystals with the published optics
//! of TM.12 and a different surface on the face opposite to the sensor (unpolished crystal end;
//! `far_face_states` of `validation/tm13/criteria_tm13.json`). No CTR is read.
//!
//! Output: `target/tm13/<geom>_<state>.json` (large), `validation/tm13/optics_summary_tm13.json`.
//!
//! `cargo run --release -p df-optics --example tm13_lce`
use df_optics::medium::common_media;
use df_optics::sim::{simulate_far_face, SimExtras, SimOptions, SimRequest};
use df_optics::surface::{ContactWrap, SurfaceFinish};
use serde_json::{json, Value};

/// Common transit-histogram bin [ns] for merging runs (TM.12).
const BIN_NS: f64 = 0.001;

fn num(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or_else(|| panic!("missing {k}"))
}

fn read(p: &str) -> Value {
    serde_json::from_slice(&std::fs::read(p).unwrap_or_else(|e| panic!("{p}: {e}")))
        .unwrap_or_else(|e| panic!("{p}: {e}"))
}

fn main() {
    let c = read("validation/tm13/criteria_tm13.json");
    let c12 = read("validation/tm12/inputs_tm12.json");
    let k1 = read("validation/ks1/criteria_ks1.json");
    let c8 = read("validation/tm8/criteria_tm8.json");
    let s12 = read("validation/tm12/optics_summary_tm12.json");
    let pb = &c12["published_optics"];
    let side = ContactWrap {
        reflectivity: num(pb, "wrap_reflectivity"),
        refractive_index: num(pb, "wrap_index"),
        sigma_alpha_rad: num(pb, "sigma_alpha_deg").to_radians(),
    };
    let opts = SimOptions {
        coupling_index: Some(num(&c8["optics"]["n_coupling"], "value")),
        teflon: None,
        scatter_length_mm: Some(num(pb, "scatter_length_mm")),
    };
    let extras = SimExtras {
        contact_wrap: Some(side),
        sensor: None,
    };
    let mut states = vec![("same".to_string(), side)];
    for (name, v) in c["far_face_states"].as_object().expect("states") {
        states.push((
            name.clone(),
            ContactWrap {
                reflectivity: num(v, "refl"),
                refractive_index: num(v, "n"),
                sigma_alpha_rad: num(v, "sigma_rad"),
            },
        ));
    }
    let seed0 = k1["seed"].as_u64().expect("seed");
    let photons = c12["photons_per_slice"].as_u64().expect("photons");
    std::fs::create_dir_all("target/tm13").expect("mkdir");
    let mut tables = serde_json::Map::new();
    for geom in ["G3", "G20"] {
        let g = &k1["geometry"][geom];
        let half = [0, 1, 2].map(|i| g["half_sizes_mm"][i].as_f64().expect("half size"));
        let bins = num(g, "depth_bins") as usize;
        let grid = [1.0 / 6.0, 0.5, 5.0 / 6.0];
        for (name, far) in &states {
            let mut slices = Vec::new();
            for k in 0..bins {
                let z = 2.0 * half[2] * (k as f64 + 0.5) / bins as f64 - half[2];
                let pos = grid.map(|x| grid.map(|y| [x * half[0], y * half[1], z]));
                let (mut h, mut lce) = (Vec::<f64>::new(), 0.0);
                for (j, p) in pos.iter().flatten().enumerate() {
                    let mut crystal = common_media::lyso();
                    crystal.refractive_index = num(pb, "n_crystal");
                    crystal.absorption_length_um = num(pb, "l_abs_mm") * 1000.0;
                    // seeds and photon numbers of TM.12: `same` must reproduce its table
                    let sd = seed0.wrapping_add(((k * 16 + j) as u64 + 1) * 0x9E37_79B9);
                    let mut req =
                        SimRequest::new(crystal, SurfaceFinish::Polished, photons / 9, sd);
                    req.half_sizes = half;
                    req.pde = 1.0;
                    req.max_tracks = 0;
                    req.time_bins = num(&c12, "time_bins_new_optics") as usize;
                    req.max_steps = 100_000;
                    req.emission_pos_mm = Some(*p);
                    let r = simulate_far_face(&req, &opts, &extras, Some(far)).expect("inputs");
                    assert_eq!(r.sim.step_limit_lost, 0, "step limit");
                    lce += r.sim.lce / 9.0;
                    for &(t, n) in &r.sim.transit_hist {
                        let i = (t / BIN_NS) as usize;
                        if i >= h.len() {
                            h.resize(i + 1, 0.0);
                        }
                        h[i] += n;
                    }
                }
                let hist: Vec<(f64, f64)> = h
                    .into_iter()
                    .enumerate()
                    .map(|(i, n)| ((i as f64 + 0.5) * BIN_NS, n))
                    .collect();
                slices.push(json!({"lce": lce, "transit_hist": hist}));
            }
            let l: Vec<f64> = slices.iter().map(|s| num(s, "lce")).collect();
            let mean = l.iter().sum::<f64>() / bins as f64;
            println!("{geom} {name}: mean LCE {mean:.4}");
            if name == "same" {
                let want = num(
                    &s12["tables"][format!("KS1{geom}_published_full")],
                    "mean_lce",
                );
                assert!((mean - want).abs() < 1e-9, "TM.12 table: {mean} {want}");
            } else {
                let path = format!("target/tm13/{geom}_{name}.json");
                std::fs::write(&path, json!({"slices": slices}).to_string())
                    .unwrap_or_else(|e| panic!("{path}: {e}"));
            }
            tables.insert(
                format!("{geom}_{name}"),
                json!({"mean_lce": mean, "slice_lce": l}),
            );
        }
    }
    let out = json!({"task": "TM.13", "post_hoc": true, "photons_per_slice": photons,
        "optics": "TM.12 published, far face replaced", "tables": tables});
    std::fs::write(
        "validation/tm13/optics_summary_tm13.json",
        serde_json::to_string_pretty(&out).expect("json") + "\n",
    )
    .expect("write summary");
}
