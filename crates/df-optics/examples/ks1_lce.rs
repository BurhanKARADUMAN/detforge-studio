//! KS.1 step 1 (blind forecast): LCE and optical transit-time distributions for the geometries and
//! couplings of `validation/ks1/criteria_ks1.json`, with the optical inputs of the TM.8 lock
//! (`validation/tm8/criteria_tm8.json`, read only). Nine optical states per set: the TM.8 centre
//! plus the 2^3 corners of (PTFE reflectivity, sigma_alpha, air gap). Sets with depth slices
//! (gamma depth ON) are the CTR sets; the other couplings only need the uniform-emission LCE.
//! The library models are NOT changed. Large histograms go to `target/ks1/optics_ks1.json`.
//!   cargo run --release -p df-optics --example ks1_lce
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

#[allow(clippy::too_many_arguments)]
fn run(
    half: [f64; 3],
    o: &Optics,
    n_cr: f64,
    l_abs_mm: f64,
    n_coupling: f64,
    sc: &Value,
    photons: u64,
    seed: u64,
    pos: Option<[f64; 3]>,
) -> SimResult {
    let mut crystal = common_media::lyso();
    crystal.refractive_index = n_cr;
    crystal.absorption_length_um = l_abs_mm * 1000.0;
    let mut req = SimRequest::new(crystal, SurfaceFinish::Polished, photons, seed);
    req.half_sizes = half;
    req.pde = 1.0;
    req.max_tracks = 0;
    req.time_bins = sc["time_bins"].as_u64().unwrap() as usize;
    req.max_steps = sc["max_steps"].as_u64().unwrap() as usize;
    req.emission_pos_mm = pos;
    simulate_with_options(
        &req,
        &SimOptions {
            coupling_index: Some(n_coupling),
            teflon: Some(TeflonWrap {
                reflectivity: o.refl,
                air_gap: o.air_gap,
                sigma_alpha_rad: o.sigma,
            }),
            scatter_length_mm: None,
        },
    )
}

fn main() {
    let c8: Value =
        serde_json::from_slice(&std::fs::read("validation/tm8/criteria_tm8.json").expect("tm8"))
            .unwrap();
    let k1: Value =
        serde_json::from_slice(&std::fs::read("validation/ks1/criteria_ks1.json").expect("ks1"))
            .unwrap();
    let op = &c8["optics"];
    let sc = &c8["scan"];
    let n_cr = num(&op["n_crystal"], "value");
    let l_abs = num(&op["l_abs_mm"], "value");
    let rr = &op["ptfe_reflectivity"];
    let r_rng = [
        rr["range"][0].as_f64().unwrap(),
        rr["range"][1].as_f64().unwrap(),
    ];
    let sg = &op["sigma_alpha_rad"];
    let s_rng = [
        sg["range"][0].as_f64().unwrap(),
        sg["range"][1].as_f64().unwrap(),
    ];
    let seed = k1["seed"].as_u64().unwrap();
    let ph_state = sc["photons_uniform_state"].as_u64().unwrap();
    let ph_bin = 200_000u64; // per depth slice (TM.8: 300000; reduced for 9 states x 4 sets)
    let mut states_list = vec![(
        "centre".to_string(),
        Optics {
            refl: num(rr, "centre"),
            sigma: num(sg, "centre"),
            air_gap: op["air_gap"]["centre"].as_bool().unwrap(),
        },
    )];
    for m in 0..8u32 {
        let b = |k: u32| ((m >> k) & 1) as usize;
        states_list.push((
            format!("corner{m}"),
            Optics {
                refl: r_rng[b(0)],
                sigma: s_rng[b(1)],
                air_gap: b(2) == 0,
            },
        ));
    }
    // (key, geometry, coupling index, depth slices?)
    let sets = [
        ("G3_n1.582", "G3", 1.582, true),
        ("G20_n1.582", "G20", 1.582, true),
        ("G3_n1.42", "G3", 1.42, false),
        ("G3_n1.0", "G3", 1.0, false),
    ];
    let mut big = serde_json::Map::new();
    let mut small = serde_json::Map::new();
    for (key, g, n_c, slices) in sets {
        let hs_v = &k1["geometry"][g]["half_sizes_mm"];
        let hs = [
            hs_v[0].as_f64().unwrap(),
            hs_v[1].as_f64().unwrap(),
            hs_v[2].as_f64().unwrap(),
        ];
        let nb = k1["geometry"][g]["depth_bins"].as_u64().unwrap() as usize;
        let mut st_big = Vec::new();
        let mut st_small = Vec::new();
        for (name, o) in &states_list {
            let uni = run(hs, o, n_cr, l_abs, n_c, sc, ph_state, seed, None);
            let mut sl_big = Vec::new();
            let mut lces = Vec::new();
            if slices {
                let len = 2.0 * hs[2];
                for k in 0..nb {
                    let d_lo = len * k as f64 / nb as f64;
                    let d_hi = len * (k + 1) as f64 / nb as f64;
                    let z = 0.5 * (d_lo + d_hi) - hs[2];
                    let r = run(
                        hs,
                        o,
                        n_cr,
                        l_abs,
                        n_c,
                        sc,
                        ph_bin,
                        seed ^ (0x9E37 + k as u64),
                        Some([0.0, 0.0, z]),
                    );
                    lces.push((r.lce * 1e4).round() / 1e4);
                    sl_big.push(json!({"d_lo_mm": d_lo, "d_hi_mm": d_hi, "lce": r.lce,
                        "transit_hist": r.transit_hist}));
                }
            }
            println!(
                "{key} {name}: LCE uniform {:.4} (lost {}) slices {:?}",
                uni.lce, uni.step_limit_lost, lces
            );
            st_small.push(json!({"state": name, "refl": o.refl, "sigma": o.sigma,
                "air_gap": o.air_gap, "lce_uniform": uni.lce,
                "lce_stat_err": (uni.lce * (1.0 - uni.lce) / uni.emitted as f64).sqrt(),
                "step_limit_lost": uni.step_limit_lost, "slice_lce": lces}));
            st_big.push(json!({"state": name, "uniform_lce": uni.lce,
                "uniform_hist": uni.transit_hist, "slices": sl_big}));
        }
        small.insert(
            key.into(),
            json!({"geom": g, "n_coupling": n_c, "states": st_small}),
        );
        big.insert(
            key.into(),
            json!({"geom": g, "n_coupling": n_c, "states": st_big}),
        );
    }
    std::fs::create_dir_all("target/ks1").expect("mkdir");
    std::fs::write(
        "target/ks1/optics_ks1.json",
        serde_json::to_string(&json!({"task": "KS.1", "sets": big})).unwrap(),
    )
    .expect("write big");
    std::fs::write(
        "validation/ks1/optics_summary_ks1.json",
        serde_json::to_string_pretty(&json!({"task": "KS.1", "photons_uniform_state": ph_state,
            "photons_per_depth_bin": ph_bin, "sets": small}))
        .unwrap(),
    )
    .expect("write summary");
}
