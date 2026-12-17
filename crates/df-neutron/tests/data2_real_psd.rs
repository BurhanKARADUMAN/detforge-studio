//! DATA.2 integration tests: real experimental neutron/gamma PSD waveforms
//! from Zenodo 7754573 (CC-BY-4.0, EJ299-33) and Zenodo 14305929 (CC-BY-4.0, NE213A).

use df_daq::dsp::{dcfd_triggers, trapezoid_filter_f64, DcfdConfig, TrapezoidConfig};
use df_daq::{quantize, AdcConfig};
use df_neutron::psd::{
    baseline_subtract, cfd_zero_crossing_time, charge_comparison_window, separation_fom,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

fn dataset_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../calibration/datasets/zenodo_psd_waveforms_7754573")
}

fn sha256_hex(path: &Path) -> String {
    let bytes = fs::read(path).expect("failed to read derived file");
    let digest = Sha256::digest(&bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn load_csv_waveforms(path: &Path) -> (Vec<Vec<f64>>, Vec<Vec<f64>>) {
    let text = fs::read_to_string(path).expect("failed to read CSV");
    let mut neutrons = Vec::new();
    let mut gammas = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        if idx == 0 || line.trim().is_empty() {
            continue;
        }
        let mut parts = line.split(',');
        let label = parts.next().expect("missing label");
        let _pulse_idx = parts.next().expect("missing pulse_idx");
        let samples: Vec<f64> = parts
            .map(|s| s.parse::<f64>().expect("invalid sample float"))
            .collect();
        match label {
            "neutron" => neutrons.push(samples),
            "gamma" => gammas.push(samples),
            other => panic!("unexpected label {other}"),
        }
    }
    (neutrons, gammas)
}

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn data2_metadata_license_and_sha256_are_verified() {
    let root = dataset_root();
    let ds: Value = serde_json::from_str(
        &fs::read_to_string(root.join("dataset.json")).expect("missing dataset.json"),
    )
    .expect("invalid dataset.json");
    assert_eq!(ds["license"]["id"].as_str(), Some("CC-BY-4.0"));
    assert_eq!(ds["license"]["verified"].as_bool(), Some(true));
    assert_eq!(ds["record_verified"].as_bool(), Some(true));

    let prov: Value = serde_json::from_str(
        &fs::read_to_string(root.join("derived/provenance.json")).expect("missing provenance.json"),
    )
    .expect("invalid provenance.json");
    let sources = prov["sources"].as_array().expect("sources array");
    assert_eq!(sources.len(), 2);
    for src in sources {
        assert_eq!(src["license"].as_str(), Some("CC-BY-4.0"));
        let rel = src["derived"]["file"].as_str().expect("derived file");
        let expected_sha = src["derived"]["sha256"].as_str().expect("derived sha256");
        let actual_sha = sha256_hex(&root.join("derived").join(rel));
        assert_eq!(actual_sha, expected_sha, "SHA-256 mismatch for {rel}");
    }
}

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn data2_liu_7754573_real_psd_and_daq_pipeline() {
    let csv_path = dataset_root().join("derived/liu_7754573_subset.csv");
    let (neutrons, gammas) = load_csv_waveforms(&csv_path);
    assert_eq!(neutrons.len(), 30);
    assert_eq!(gammas.len(), 30);

    let adc = AdcConfig {
        n_bits: 8,
        fsr_v: 2.0,
        f_s_hz: 1.0e9,
        ..AdcConfig::default()
    };
    let trap_cfg = TrapezoidConfig::new(4, 2, 8);
    let dcfd_cfg = DcfdConfig::default();

    let mut n_ratios = Vec::with_capacity(neutrons.len());
    let mut g_ratios = Vec::with_capacity(gammas.len());

    for (target, group) in [(&mut n_ratios, &neutrons), (&mut g_ratios, &gammas)] {
        for raw in group {
            // Baseline subtraction over pre-trigger region, then df-daq quantization/shaping/CFD
            let wf = baseline_subtract(raw, 40);
            let codes: Vec<u32> = wf.iter().map(|&v| quantize(&adc, v.max(0.0))).collect();
            assert!(codes.iter().copied().max().unwrap_or(0) > 0);
            let shaped = trapezoid_filter_f64(&wf, &trap_cfg).expect("trapezoid ok");
            assert_eq!(shaped.len(), wf.len());
            let _triggers = dcfd_triggers(&wf, &dcfd_cfg).expect("dcfd ok");

            // Charge comparison matching Liu et al. windows around peak: pre=10, tail_start=27, end=90
            let load = charge_comparison_window(&wf, 10, 27, 90).expect("valid cc window");
            let ratio = load.ratio();
            assert!(ratio.is_finite() && (0.0..=1.0).contains(&ratio));

            let zc = cfd_zero_crossing_time(&wf, 4.0, 0.5);
            assert!(
                zc.is_finite() && zc > 0.0,
                "expected finite CFD zero crossing"
            );

            target.push(ratio);
        }
    }

    let mean_n = n_ratios.iter().sum::<f64>() / n_ratios.len() as f64;
    let mean_g = g_ratios.iter().sum::<f64>() / g_ratios.len() as f64;
    assert!(
        mean_n > mean_g,
        "neutron mean Q_tail/Q_total ({mean_n:.4}) must exceed gamma ({mean_g:.4})"
    );
    let fom = separation_fom(&n_ratios, &g_ratios).expect("finite FoM");
    assert!(
        fom > 1.0,
        "Zenodo 7754573 EJ299-33 real waveform separation FoM expected > 1.0, got {fom:.3}"
    );
}

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn data2_wang_14305929_ne213a_real_psd() {
    let csv_path = dataset_root().join("derived/wang_ne213a_14305929_subset.csv");
    let (neutrons, gammas) = load_csv_waveforms(&csv_path);
    assert_eq!(neutrons.len(), 20);
    assert_eq!(gammas.len(), 20);

    let mut n_ratios = Vec::with_capacity(neutrons.len());
    let mut g_ratios = Vec::with_capacity(gammas.len());

    for (target, group) in [(&mut n_ratios, &neutrons), (&mut g_ratios, &gammas)] {
        for raw in group {
            let wf = baseline_subtract(raw, 100);
            let load = charge_comparison_window(&wf, 15, 40, 250).expect("valid cc window");
            let ratio = load.ratio();
            assert!(ratio.is_finite() && (0.0..=1.0).contains(&ratio));
            target.push(ratio);
        }
    }

    let mean_n = n_ratios.iter().sum::<f64>() / n_ratios.len() as f64;
    let mean_g = g_ratios.iter().sum::<f64>() / g_ratios.len() as f64;
    assert!(
        mean_n > mean_g,
        "NE213A neutron mean Q_tail/Q_total ({mean_n:.4}) must exceed gamma ({mean_g:.4})"
    );
    let fom = separation_fom(&n_ratios, &g_ratios).expect("finite FoM");
    assert!(
        fom > 0.75,
        "Zenodo 14305929 NE213A real waveform separation FoM expected > 0.75, got {fom:.3}"
    );
}
