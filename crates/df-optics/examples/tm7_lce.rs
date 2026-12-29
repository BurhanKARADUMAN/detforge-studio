//! TM.7 step 1: light-collection efficiency (LCE) and optical transit-time distribution of the two
//! Nadig-2023 crystals (2x2x3 and 3x3x19 mm3 LYSO, end readout, Meltmount n = 1.582, Teflon wrap),
//! computed from the locked optical parameters only. The measured CTR is never read here, so the
//! LCE cannot depend on it. Reads `validation/tm7/criteria_tm7.json` (never writes it) and writes
//! `validation/tm7/optics_tm7.json`, which `df-engine-lod0`'s `tm7_ctr` example consumes.
//!   cargo run --release -p df-optics --example tm7_lce
use df_optics::medium::common_media;
use df_optics::sim::{simulate_with_options, SimOptions, SimRequest};
use df_optics::surface::{SurfaceFinish, TeflonWrap};
use serde_json::{json, Value};

fn num(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or_else(|| panic!("missing {k}"))
}

/// (centre, [lo, hi]) of a scanned numeric parameter.
fn span(v: &Value) -> (f64, [f64; 2]) {
    (
        num(v, "centre"),
        [
            v["range"][0].as_f64().expect("lo"),
            v["range"][1].as_f64().expect("hi"),
        ],
    )
}

#[derive(Clone, Copy)]
struct Optics {
    n_cr: f64,
    l_abs: f64,
    l_sc: f64,
    refl: f64,
    sigma: f64,
    air_gap: bool,
}

fn run(
    half: [f64; 3],
    o: &Optics,
    n_coupling: f64,
    photons: u64,
    seed: u64,
    bins: usize,
    steps: usize,
) -> df_optics::sim::SimResult {
    let mut crystal = common_media::lyso();
    crystal.refractive_index = o.n_cr;
    crystal.absorption_length_um = o.l_abs * 1000.0;
    let mut req = SimRequest::new(crystal, SurfaceFinish::Polished, photons, seed);
    req.half_sizes = half;
    req.pde = 1.0;
    req.max_tracks = 0;
    req.time_bins = bins;
    req.max_steps = steps;
    simulate_with_options(
        &req,
        &SimOptions {
            coupling_index: Some(n_coupling),
            teflon: Some(TeflonWrap {
                reflectivity: o.refl,
                air_gap: o.air_gap,
                sigma_alpha_rad: o.sigma,
            }),
            scatter_length_mm: Some(o.l_sc),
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

fn summary(r: &df_optics::sim::SimResult) -> Value {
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
        "transit_q50_ns": quantile(&r.transit_hist, 0.5),
        "transit_q90_ns": quantile(&r.transit_hist, 0.9),
        "transit_q99_ns": quantile(&r.transit_hist, 0.99),
        "transit_max_bin_ns": r.transit_hist.last().map(|h| h.0 + 0.5 * bw),
    })
}

fn main() {
    let raw = std::fs::read("validation/tm7/criteria_tm7.json").expect("tm7 lock");
    let c: Value = serde_json::from_slice(&raw).unwrap();
    let op = &c["optics"];
    let n_coupling = num(&op["n_coupling"], "value");
    let (n_c, n_r) = span(&op["n_crystal"]);
    let (la_c, la_r) = span(&op["l_abs_mm"]);
    let (ls_c, ls_r) = span(&op["l_scatter_mm"]);
    let (r_c, r_r) = span(&op["teflon_reflectivity"]);
    let (s_c, s_r) = span(&op["sigma_alpha_rad"]);
    let centre = Optics {
        n_cr: n_c,
        l_abs: la_c,
        l_sc: ls_c,
        refl: r_c,
        sigma: s_c,
        air_gap: op["air_gap"]["centre"].as_bool().unwrap(),
    };
    let sc = &c["scan"];
    let (seed, bins, steps) = (
        sc["seed"].as_u64().unwrap(),
        sc["time_bins"].as_u64().unwrap() as usize,
        sc["max_steps"].as_u64().unwrap() as usize,
    );
    let (ph_corner, ph_centre) = (
        sc["photons_corner"].as_u64().unwrap(),
        sc["photons_centre"].as_u64().unwrap(),
    );
    let mut points = Vec::new();
    for key in ["A", "B"] {
        let g = &c["geometry"][key];
        let hs = [
            g["half_sizes_mm"][0].as_f64().unwrap(),
            g["half_sizes_mm"][1].as_f64().unwrap(),
            g["half_sizes_mm"][2].as_f64().unwrap(),
        ];
        let rc = run(hs, &centre, n_coupling, ph_centre, seed, bins, steps);
        println!("{key} centre: LCE {:.4}", rc.lce);
        // 2^6 corners; the bit order is [n_crystal, l_abs, l_scatter, R, sigma, air_gap]
        let mut corners = Vec::new();
        let mut lo: Option<(f64, Value)> = None;
        let mut hi: Option<(f64, Value)> = None;
        for m in 0..64u32 {
            let b = |k: u32| ((m >> k) & 1) as usize;
            let o = Optics {
                n_cr: n_r[b(0)],
                l_abs: la_r[b(1)],
                l_sc: ls_r[b(2)],
                refl: r_r[b(3)],
                sigma: s_r[b(4)],
                air_gap: b(5) == 0,
            };
            let r = run(hs, &o, n_coupling, ph_corner, seed, bins, steps);
            let params = json!({"n_crystal": o.n_cr, "l_abs_mm": o.l_abs, "l_scatter_mm": o.l_sc,
                "teflon_reflectivity": o.refl, "sigma_alpha_rad": o.sigma, "air_gap": o.air_gap});
            corners.push(json!({"mask": m, "params": params, "lce": r.lce,
                "step_limit_lost": r.step_limit_lost}));
            let entry =
                json!({"params": params, "summary": summary(&r), "transit_hist": r.transit_hist});
            if lo.as_ref().is_none_or(|(l, _)| r.lce < *l) {
                lo = Some((r.lce, entry.clone()));
            }
            if hi.as_ref().is_none_or(|(l, _)| r.lce > *l) {
                hi = Some((r.lce, entry));
            }
        }
        println!(
            "{key} corners: LCE min {:.4}  max {:.4}",
            lo.as_ref().unwrap().0,
            hi.as_ref().unwrap().0
        );
        // cross-check with the repository's analytic LUT record (not part of any criterion)
        let mut crystal = common_media::lyso();
        crystal.refractive_index = n_c;
        crystal.absorption_length_um = la_c * 1000.0;
        let mut req = SimRequest::new(
            crystal,
            SurfaceFinish::AnalyticLut {
                profile: "analytic_rough_teflon".into(),
            },
            ph_corner,
            seed,
        );
        req.half_sizes = hs;
        req.pde = 1.0;
        req.max_tracks = 0;
        req.max_steps = steps;
        let lut = simulate_with_options(
            &req,
            &SimOptions {
                coupling_index: Some(n_coupling),
                teflon: None,
                scatter_length_mm: Some(ls_c),
            },
        );
        points.push(json!({
            "id": g["id"], "half_sizes_mm": hs,
            "centre": {"params": {"n_crystal": centre.n_cr, "l_abs_mm": centre.l_abs,
                "l_scatter_mm": centre.l_sc, "teflon_reflectivity": centre.refl,
                "sigma_alpha_rad": centre.sigma, "air_gap": centre.air_gap},
                "summary": summary(&rc), "transit_hist": rc.transit_hist},
            "lce_min_corner": lo.unwrap().1,
            "lce_max_corner": hi.unwrap().1,
            "corners": corners,
            "crosscheck_analytic_lut": {"profile": "analytic_rough_teflon",
                "note": "kutuphane LUT kaydi, yalniz capraz kontrol, olcut disi",
                "summary": summary(&lut)},
        }));
    }
    std::fs::create_dir_all("validation/tm7").expect("mkdir");
    let res = json!({"task": "TM.7", "step": "optics", "criteria_lock_bytes": raw.len(),
        "n_coupling": n_coupling, "points": points});
    std::fs::write(
        "validation/tm7/optics_tm7.json",
        serde_json::to_string(&res).unwrap(),
    )
    .expect("write");
}
