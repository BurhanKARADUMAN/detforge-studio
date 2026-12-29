//! TM.12 (POST-HOC): light transfer check of the published optical prior, then the depth-slice
//! tables of the KS.1 and KS.4 set-ups with the old (TM.8 centre) and the published optics,
//! without and with a finite sensor behind a cover window. Inputs: `validation/tm12/
//! inputs_tm12.json` and the read-only KS.1, KS.4 and TM.8 locks. No CTR is read.
//!
//! Output: `target/tm12/<job>.json` (large; a finished file is kept while the program and its
//! inputs are unchanged, delete the directory otherwise), `validation/tm12/optics_summary_tm12.json`.
//!
//! `cargo run --release -p df-optics --example tm12_lce`
use df_optics::medium::common_media;
use df_optics::sim::{
    simulate_extended, ExtendedResult, SensorWindow, SimExtras, SimOptions, SimRequest,
};
use df_optics::surface::{ContactWrap, SurfaceFinish, TeflonWrap};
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

#[derive(Clone, Debug)]
struct Optics {
    name: String,
    l_abs_mm: f64,
    scatter_mm: Option<f64>,
    teflon: Option<TeflonWrap>,
    contact: Option<ContactWrap>,
    time_bins: usize,
}

impl Optics {
    fn run(
        &self,
        half: [f64; 3],
        n_coupling: f64,
        sensor: Option<SensorWindow>,
        photons: u64,
        seed: u64,
        pos: Option<[f64; 3]>,
    ) -> ExtendedResult {
        let mut crystal = common_media::lyso();
        crystal.refractive_index = 1.82;
        crystal.absorption_length_um = self.l_abs_mm * 1000.0;
        let mut req = SimRequest::new(crystal, SurfaceFinish::Polished, photons, seed);
        req.half_sizes = half;
        req.pde = 1.0;
        req.max_tracks = 0;
        req.time_bins = self.time_bins;
        req.max_steps = 100_000;
        req.emission_pos_mm = pos;
        let r = simulate_extended(
            &req,
            &SimOptions {
                coupling_index: Some(n_coupling),
                teflon: self.teflon,
                scatter_length_mm: self.scatter_mm,
            },
            &SimExtras {
                contact_wrap: self.contact,
                sensor,
            },
        )
        .expect("inputs");
        assert_eq!(r.sim.step_limit_lost, 0, "step limit");
        r
    }
}

struct Job {
    geom: &'static str,
    half: [f64; 3],
    bins: usize,
    n_coupling: f64,
    seed: u64,
    optics: Optics,
    sensor: Option<(String, SensorWindow)>,
}

impl Job {
    fn name(&self) -> String {
        let s = self.sensor.as_ref().map_or("full", |s| s.0.as_str());
        format!("{}_{}_{s}", self.geom, self.optics.name)
    }

    /// Depth slices emitted over the full cross-section, seeds as in TM.11 and KS.4.
    fn table(&self, photons: u64) -> Value {
        let grid = [1.0 / 6.0, 0.5, 5.0 / 6.0];
        let mut slices = Vec::new();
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
                let sensor = self.sensor.as_ref().map(|s| s.1);
                let r = self
                    .optics
                    .run(self.half, self.n_coupling, sensor, n, sd, Some(*p));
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
            slices.push(json!({"lce": lce / np, "edge_lost": edge / np,
                "mean_transit_ps": sum / tot * 1e3, "transit_hist": hist}));
        }
        json!({"slices": slices})
    }
}

fn half_of(v: &Value) -> [f64; 3] {
    [0, 1, 2].map(|i| v["half_sizes_mm"][i].as_f64().expect("half size"))
}

fn main() {
    let c = read("validation/tm12/inputs_tm12.json");
    let c8 = read("validation/tm8/criteria_tm8.json");
    let k1 = read("validation/ks1/criteria_ks1.json");
    let k4 = read("validation/ks4/criteria_ks4.json");
    let pb = &c["published_optics"];
    assert_eq!(num(&c8["optics"]["n_crystal"], "value"), 1.82);
    assert_eq!(num(pb, "n_crystal"), 1.82);
    let gap = |name: String, sigma: f64| Optics {
        name,
        l_abs_mm: num(&c8["optics"]["l_abs_mm"], "value"),
        scatter_mm: None,
        teflon: Some(TeflonWrap {
            reflectivity: num(&c8["optics"]["ptfe_reflectivity"], "centre"),
            air_gap: true,
            sigma_alpha_rad: sigma,
        }),
        contact: None,
        time_bins: num(&c8["scan"], "time_bins") as usize,
    };
    let old = gap(
        "old".into(),
        num(&c8["optics"]["sigma_alpha_rad"], "centre"),
    );
    let publ = Optics {
        name: "published".into(),
        l_abs_mm: num(pb, "l_abs_mm"),
        scatter_mm: Some(num(pb, "scatter_length_mm")),
        teflon: None,
        contact: Some(ContactWrap {
            reflectivity: num(pb, "wrap_reflectivity"),
            refractive_index: num(pb, "wrap_index"),
            sigma_alpha_rad: num(pb, "sigma_alpha_deg").to_radians(),
        }),
        time_bins: num(&c, "time_bins_new_optics") as usize,
    };
    let (seed1, seed4) = (
        k1["seed"].as_u64().expect("seed"),
        k4["seed"].as_u64().expect("seed"),
    );
    let n_uni = c["photons_uniform"].as_u64().expect("photons");

    // (0) light transfer against the published table, no timing involved
    let limit = num(pb, "accept_abs_rel_dev");
    let mut lte = Vec::new();
    let mut pass = true;
    for (len, want) in pb["lte_by_length_mm"].as_object().expect("table") {
        let l: f64 = len.parse().expect("length");
        let want = want.as_f64().expect("lte");
        let f = |o: &Optics| {
            let half = [1.0, 1.0, 0.5 * l];
            o.run(half, num(pb, "n_grease"), None, n_uni, seed1, None)
                .sim
                .lce
        };
        let (new, before) = (f(&publ), f(&old));
        let dev = new / want - 1.0;
        pass &= dev.abs() <= limit;
        println!(
            "LTE {l} mm: {new:.4} published {want} ({:+.1}%), TM.8 centre {before:.4} ({:+.1}%)",
            100.0 * dev,
            100.0 * (before / want - 1.0)
        );
        lte.push(
            json!({"length_mm": l, "published": want, "lte": new, "rel_dev": dev,
            "tm8_centre": before, "tm8_centre_rel_dev": before / want - 1.0}),
        );
    }
    println!("LTE check {}", if pass { "PASS" } else { "FAIL" });

    let mut set1 = vec![old.clone(), publ.clone()];
    for s in c["gap_sigmas_rad"].as_array().expect("sigmas") {
        let s = s.as_f64().expect("sigma");
        set1.push(gap(format!("gap{s:.2}"), s));
    }
    // uniform light transfer of the KS.1 crystal at n = 1.582, 1.42 and 1.0 (L1-L3)
    let mut transfer = serde_json::Map::new();
    for o in &set1 {
        let half = half_of(&k1["geometry"]["G3"]);
        let v = [1.582, 1.42, 1.0].map(|n| o.run(half, n, None, n_uni, seed1, None).sim.lce);
        println!("L1-L3 {}: {v:.4?}", o.name);
        transfer.insert(o.name.clone(), json!(v));
    }

    let mut jobs = Vec::new();
    let n1 = num(&c8["optics"]["n_coupling"], "value");
    for (geom, key) in [("KS1G3", "G3"), ("KS1G20", "G20")] {
        let g = &k1["geometry"][key];
        for o in &set1 {
            jobs.push(Job {
                geom,
                half: half_of(g),
                bins: num(g, "depth_bins") as usize,
                n_coupling: n1,
                seed: seed1,
                optics: o.clone(),
                sensor: None,
            });
        }
        // crystals of the published simulation: the same boxes with grease
        jobs.push(Job {
            geom: if key == "G3" { "GREASE3" } else { "GREASE20" },
            half: half_of(g),
            bins: num(g, "depth_bins") as usize,
            n_coupling: num(pb, "n_grease"),
            seed: seed1,
            optics: publ.clone(),
            sensor: None,
        });
    }
    let w = &c["window_ks4"];
    let window = |device: &str, n: f64| {
        let a = &k4["setup"]["devices"][device]["active_mm"];
        SensorWindow {
            active_half_mm: [0, 1].map(|i| 0.5 * a[i].as_f64().expect("active area")),
            thickness_mm: num(w, "thickness_mm"),
            refractive_index: n,
        }
    };
    let nw = num(w, "refractive_index");
    for (geom, key) in [("KS4G3", "G2x2x3"), ("KS4G20", "G3x3x20")] {
        let g = &k4["geometry"][key];
        let devices: &[&str] = if key == "G2x2x3" {
            &["2mm", "4mm"]
        } else {
            &["4mm"]
        };
        for o in [&old, &publ] {
            let mut sensors = vec![None];
            for d in devices {
                sensors.push(Some((d.to_string(), window(d, nw))));
                if o.contact.is_some() {
                    for n in w["refractive_index_variants"].as_array().expect("list") {
                        let n = n.as_f64().expect("index");
                        sensors.push(Some((format!("{d}_n{n:.2}"), window(d, n))));
                    }
                }
            }
            for sensor in sensors {
                jobs.push(Job {
                    geom,
                    half: half_of(g),
                    bins: num(g, "depth_bins") as usize,
                    n_coupling: num(&k4["optics"], "n_coupling"),
                    seed: seed4,
                    optics: o.clone(),
                    sensor,
                });
            }
        }
    }
    let photons = c["photons_per_slice"].as_u64().expect("photons");
    std::fs::create_dir_all("target/tm12").expect("mkdir");
    let mut tables = serde_json::Map::new();
    for j in &jobs {
        let path = format!("target/tm12/{}.json", j.name());
        let key = json!(format!(
            "{:?} {} {} {} {:?} {:?} {photons}",
            j.half, j.bins, j.n_coupling, j.seed, j.optics, j.sensor
        ));
        let kept = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .filter(|v| v["inputs"] == key);
        let t = kept.unwrap_or_else(|| {
            let mut t = j.table(photons);
            t["inputs"] = key;
            std::fs::write(&path, t.to_string()).unwrap_or_else(|e| panic!("{path}: {e}"));
            t
        });
        let col = |k: &str| -> Vec<f64> {
            let s = t["slices"].as_array().expect("slices");
            s.iter().map(|v| num(v, k)).collect()
        };
        let mean = |k: &str| col(k).iter().sum::<f64>() / j.bins as f64;
        println!(
            "{}: LCE {:.4} edge lost {:.4} transit {:.0} ps",
            j.name(),
            mean("lce"),
            mean("edge_lost"),
            mean("mean_transit_ps")
        );
        tables.insert(
            j.name(),
            json!({"slice_lce": col("lce"), "slice_edge_lost": col("edge_lost"),
                "slice_mean_transit_ps": col("mean_transit_ps"), "mean_lce": mean("lce"),
                "mean_edge_lost": mean("edge_lost")}),
        );
    }
    let out = json!({"task": "TM.12", "post_hoc": true, "photons_per_slice": photons,
        "light_transfer_check": {"n_grease": pb["n_grease"], "limit_abs_rel_dev": limit,
            "status": if pass { "PASS" } else { "FAIL" }, "rows": lte},
        "transfer_n1.582_n1.42_n1.0": transfer, "tables": tables});
    std::fs::write(
        "validation/tm12/optics_summary_tm12.json",
        serde_json::to_string_pretty(&out).expect("json") + "\n",
    )
    .expect("write summary");
}
