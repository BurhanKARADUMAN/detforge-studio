//! Benchmark q3 (validation/benchmarks/q_tia_daq_bridge): behavioral TIA (run_lod0_electronics) vs a
//! real ngspice run of the library `tia_fast_ideal` deck vs the closed form, on the q1 pulses.
//! Skips with an explicit message when no ngspice engine is available (result then NOT EVALUATED).

use super::*;
use df_catalog::Catalog;
use df_engine_lod0::{run_lod0_electronics, SensorPulseEvent};
use std::sync::atomic::{AtomicU32, Ordering};

/// Temporary directory unique to this process and call, removed on drop (also when a test fails).
struct TestDir(PathBuf);

impl TestDir {
    fn new(tag: &str) -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!("df_q3_{tag}_{}_{n}", std::process::id()));
        // a killed process may have left a directory under a recycled process id
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Self(d)
    }
}

impl std::ops::Deref for TestDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn closed_form_v(t: f64, rf: f64, tr: f64, tf: f64, tau: f64) -> f64 {
    let lp = |a: f64| a / (a - tau) * ((-t / a).exp() - (-t / tau).exp());
    rf / (tf - tr) * (lp(tf) - lp(tr))
}

#[test]
fn behavioral_tia_matches_ngspice() {
    let Some(engine) = detect_spice_engine(Some("ngspice")) else {
        eprintln!("benchmark q: q3 NOT EVALUATED (no ngspice engine found)");
        return;
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cat = Catalog::load_from_dir(&root.join("library")).unwrap();
    let circuit = cat.get("circuit.tia_fast_ideal").unwrap();
    let work = TestDir::new("ngspice");
    let rf = 1000.0;
    let mut worst_peak = 0.0f64;
    let mut worst_shape = 0.0f64;
    let mut msg = String::new();
    for (i, (tr, tf, bw)) in [(1.0, 40.0, 150.0), (2.0, 50.0, 20.0), (0.5, 10.0, 300.0)]
        .into_iter()
        .enumerate()
    {
        let pwl = generate_pwl_pulse(1e-12, tr * 1e-9, tf * 1e-9);
        let params = SpiceSimParams {
            feedback_r_ohm: rf,
            bandwidth_mhz: bw,
            temperature_k: 300.0,
            rail_v: 3.3,
            anchor_count: 1,
            seed: 1,
        };
        let (wf, _) =
            run_single_spice_pulse(&engine, &work, &format!("q3_{i}"), circuit, &pwl, &params)
                .unwrap();
        let sensor = SensorArtifact {
            sensor_id: "q3".into(),
            effective_qe_or_pde: 1.0,
            operating_point: None,
            effective_gain: 1.0,
            tts_sigma_ns: 0.0,
            events: vec![SensorPulseEvent {
                event_id: 0,
                n_optical_photons: 0,
                n_fired_or_pe: 0,
                total_charge_pc: 1.0,
                tau_rise_ns: tr,
                tau_fall_ns: tf,
            }],
        };
        let beh = run_lod0_electronics(&sensor, rf, bw, 4.0, 1e12, 1).peak_voltages_mv[0];
        let ng_peak = wf.voltage_mv.iter().fold(0.0f64, |a, &v| a.max(v.abs()));
        let peak_ratio = ng_peak / beh;
        // shape: max |ngspice - closed form| / closed-form peak over the ngspice grid
        let tau = 1.0 / (2.0 * PI * bw * 1e6);
        let cf: Vec<f64> = wf
            .t_ns
            .iter()
            .map(|&t| closed_form_v(t * 1e-9, rf, tr * 1e-9, tf * 1e-9, tau) * 1e-12 * 1e3)
            .collect();
        let cf_peak = cf.iter().cloned().fold(0.0f64, f64::max);
        let shape = wf
            .voltage_mv
            .iter()
            .zip(&cf)
            .map(|(a, b)| (a.abs() - b).abs())
            .fold(0.0f64, f64::max)
            / cf_peak;
        worst_peak = worst_peak.max((peak_ratio - 1.0).abs());
        worst_shape = worst_shape.max(shape);
        msg += &format!(
            "(tr {tr}, tf {tf} ns, BW {bw} MHz): ngspice {ng_peak:.4} mV vs behavioral {beh:.4} mV (ratio {peak_ratio:.4}), shape dev {:.3} %; ",
            100.0 * shape
        );
    }
    let ok = worst_peak <= 0.02;
    eprintln!(
        "benchmark q: q3 {} engine {} {msg}worst peak dev {:.3} %, worst shape dev {:.3} %",
        if ok { "PASS" } else { "FAIL" },
        engine.label(),
        100.0 * worst_peak,
        100.0 * worst_shape
    );
    assert!(ok, "q3 failed: {msg}");
}
