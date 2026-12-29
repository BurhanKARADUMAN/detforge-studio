//! TM.6: where does the ~1.2x between the full CTR simulation and the Cramér-Rao bound come
//! from at TM.4 point A (centre parameters, 2x2x3 mm3)? One factor at a time is changed from the
//! locked TM.4 configuration: estimator (CFD fraction sweep, leading edge at 0.5 photoelectron),
//! pulse shape (sensor rise/fall), bandwidth, and the grid step. Reads `validation/tm4/criteria_tm4.json`
//! (never writes it); nothing is tuned to the measurement. Writes `validation/tm6/results_tm6.json`.
//!   cargo run --release -p df-engine-lod0 --example tm6_decompose

use df_core::Rng;
use df_engine_lod0::timing::{run_timing_optical, OpticalTransit, TimingParams};
use df_engine_lod0::timing_crlb::time_resolution_bound;
use df_engine_lod0::{SensorArtifact, SensorPulseEvent};
use serde_json::{json, Value};

fn f(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or_else(|| panic!("missing {k}"))
}

struct Cfg {
    name: String,
    p: TimingParams,
}

fn sensor(n_events: usize, lam: f64, p: &TimingParams, seed: u64) -> SensorArtifact {
    let mut rng = Rng::new(seed);
    SensorArtifact {
        sensor_id: "tm6".into(),
        effective_qe_or_pde: 0.0,
        operating_point: None,
        effective_gain: 0.0,
        tts_sigma_ns: 0.0,
        events: (0..n_events)
            .map(|i| {
                let n = rng.next_poisson(lam);
                SensorPulseEvent {
                    event_id: i,
                    n_optical_photons: n,
                    n_fired_or_pe: n,
                    total_charge_pc: n as f64 * 1e6 * 1.602e-19 * 1e12,
                    tau_rise_ns: p.sensor_rise_ns,
                    tau_fall_ns: p.sensor_fall_ns,
                }
            })
            .collect(),
    }
}

fn main() {
    let raw = std::fs::read("validation/tm4/criteria_tm4.json").expect("tm4 lock");
    let c4: Value = serde_json::from_slice(&raw).unwrap();
    let fx = &c4["fixed"];
    let seed = fx["seed"].as_u64().unwrap();
    let events = 8000usize;
    let pt = &c4["points"][0];
    let g = |k: &str| f(&pt["params"][k], "centre");
    let lam = f(fx, "energy_mev") * g("light_yield_ph_per_mev") * g("lce") * g("pde");
    let base = TimingParams {
        scint_rise_ns: g("rise_ns"),
        scint_decay_ns: g("decay_ns"),
        transit_sigma_ns: g("sptr_sigma_ps") * 1e-3,
        sensor_rise_ns: g("sensor_rise_ns"),
        sensor_fall_ns: f(fx, "sensor_fall_ns"),
        feedback_r_ohm: f(fx, "feedback_r_ohm"),
        bandwidth_mhz: f(fx, "bandwidth_mhz"),
        noise_rms_mv: f(fx, "noise_rms_mv"),
        le_threshold_mv: None,
        cfd_fraction: f(fx, "cfd_fraction"),
        dt_ns: f(fx, "dt_ns"),
    };
    let o = OpticalTransit::instant();
    let bound = time_resolution_bound(&base, &o, &[lam.round() as u64])
        .expect("bound")
        .ctr_fwhm_ps;
    let mut cfgs = vec![Cfg {
        name: "baseline (TM.4: CFD 2 %, 0.2/2 ns, 3 GHz)".into(),
        p: base.clone(),
    }];
    for fr in [0.05, 0.1, 0.2, 0.3, 0.5] {
        cfgs.push(Cfg {
            name: format!("estimator: CFD fraction {fr}"),
            p: TimingParams {
                cfd_fraction: fr,
                ..base.clone()
            },
        });
    }
    for (n, r, fl) in [
        ("pulse: sensor rise 0.05 ns", 0.05, base.sensor_fall_ns),
        ("pulse: sensor fall 0.5 ns", base.sensor_rise_ns, 0.5),
        ("pulse: rise 0.05 + fall 0.5 ns", 0.05, 0.5),
        ("pulse: rise 0.02 + fall 0.1 ns", 0.02, 0.1),
    ] {
        cfgs.push(Cfg {
            name: n.into(),
            p: TimingParams {
                sensor_rise_ns: r,
                sensor_fall_ns: fl,
                ..base.clone()
            },
        });
    }
    for bw in [10_000.0, 50_000.0] {
        cfgs.push(Cfg {
            name: format!("bandwidth {bw} MHz"),
            p: TimingParams {
                bandwidth_mhz: bw,
                ..base.clone()
            },
        });
    }
    cfgs.push(Cfg {
        name: "grid step dt 0.002 ns".into(),
        p: TimingParams {
            dt_ns: 0.002,
            ..base.clone()
        },
    });
    cfgs.push(Cfg {
        name: "all: rise 0.02 + fall 0.1 ns + 50 GHz + dt 0.002".into(),
        p: TimingParams {
            sensor_rise_ns: 0.02,
            sensor_fall_ns: 0.1,
            bandwidth_mhz: 50_000.0,
            dt_ns: 0.002,
            ..base.clone()
        },
    });

    let mut rows = Vec::new();
    println!("CRLB {bound:.1} ps  mean pe {lam:.0}  events {events}");
    for c in &cfgs {
        let s = sensor(events, lam, &c.p, seed);
        let idx: Vec<usize> = (0..events).collect();
        let spe = run_timing_optical(&s, &idx[..1], "tm6", &c.p, &o, seed)
            .summary
            .single_pe_amplitude_mv;
        let p = TimingParams {
            le_threshold_mv: Some(0.5 * spe),
            ..c.p.clone()
        };
        let r = run_timing_optical(&s, &idx, "tm6", &p, &o, seed).summary;
        let le = r.leading_edge.map(|x| x.ctr_fwhm_ps);
        let cfd = r.cfd.map(|x| x.ctr_fwhm_ps);
        // statistical error of a standard deviation: 1/sqrt(2(n-1))
        let err = 1.0 / (2.0 * (events as f64 - 1.0)).sqrt();
        println!(
            "{:<52} LE(0.5pe) {:>7.1} ({:.2}x)  CFD {:>7.1} ({:.2}x)",
            c.name,
            le.unwrap_or(f64::NAN),
            le.unwrap_or(f64::NAN) / bound,
            cfd.unwrap_or(f64::NAN),
            cfd.unwrap_or(f64::NAN) / bound
        );
        rows.push(json!({
            "variant": c.name, "le_half_pe_ctr_ps": le, "cfd_ctr_ps": cfd,
            "le_over_bound": le.map(|v| v / bound), "cfd_over_bound": cfd.map(|v| v / bound),
            "rel_stat_error": err,
        }));
    }
    std::fs::create_dir_all("validation/tm6").expect("mkdir");
    let res = json!({
        "task": "TM.6", "point": "A centre", "crlb_ctr_ps": bound, "mean_pe": lam,
        "events": events, "tm4_criteria_bytes": raw.len(), "rows": rows,
    });
    std::fs::write(
        "validation/tm6/results_tm6.json",
        serde_json::to_string_pretty(&res).unwrap(),
    )
    .expect("write");
}
