//! DATA.1 regression tests: real open experimental I-V data from
//! Zenodo 14520936 (CC-BY-4.0, "EIC SiPM Test Dataset: SiPM Irradiation
//! and Annealing Data", JiaJun Huang).
//!
//! The dataset records NO irradiation fluence (ÖLÇÜLMEDİ), so no
//! fluence-dependence fit is possible and none is attempted here. What the
//! data does support — and what these tests pin down — is the DIRECTION of
//! the effects the df-radiation model must reproduce:
//!   * irradiated devices show larger dark current than non-irradiated ones
//!     at matched bias (S14_3015, S14_1315, S14_6050 families);
//!   * 120 °C annealing recovers the dark current (every Post_Annealing
//!     device family ends its series below its own series median);
//!   * file integrity: every raw I-V file parses, and raw/SHA256SUMS.txt
//!     matches the bytes on disk (pure-Rust SHA-256, no new dependency).

use df_radiation::annealing::{anneal_fraction, damage_profile, IrradiationStep};
use df_radiation::damage::SipmDamageModel;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

fn dataset_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../calibration/datasets/eic_sipm_irradiation_14520936")
}

/// Minimal self-contained SHA-256 (FIPS 180-4) so the checksum regression
/// test needs no new crate dependency. Self-checked against "abc" below.
fn sha256_hex(bytes: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut msg = bytes.to_vec();
    let bit_len = (bytes.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[4 * i],
                chunk[4 * i + 1],
                chunk[4 * i + 2],
                chunk[4 * i + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    h.iter().map(|v| format!("{v:08x}")).collect()
}

/// Parse one raw I-V file: a single line of comma-separated V,I pairs.
fn parse_iv(path: &Path) -> Vec<(f64, f64)> {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let nums: Vec<f64> = text
        .trim()
        .split(',')
        .map(|s| {
            s.trim()
                .parse::<f64>()
                .unwrap_or_else(|e| panic!("float in {}: {e}", path.display()))
        })
        .collect();
    assert_eq!(nums.len() % 2, 0, "odd token count in {}", path.display());
    nums.chunks(2).map(|c| (c[0], c[1])).collect()
}

fn all_raw_files() -> Vec<PathBuf> {
    let root = dataset_root().join("raw");
    let mut out = Vec::new();
    for dir in ["S13_6050", "S14_1315", "S14_3015", "S14_6015", "S14_6050"] {
        let base = root.join(dir);
        assert!(base.is_dir(), "missing raw group {dir}");
        for group in fs::read_dir(&base).unwrap() {
            let group = group.unwrap();
            if !group.file_type().unwrap().is_dir() {
                continue;
            }
            for f in fs::read_dir(group.path()).unwrap() {
                let f = f.unwrap();
                if f.path().extension().map(|e| e == "txt").unwrap_or(false) {
                    out.push(f.path());
                }
            }
        }
    }
    out.sort();
    out
}

fn median(vals: &mut [f64]) -> f64 {
    vals.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = vals.len();
    if n % 2 == 1 {
        vals[n / 2]
    } else {
        0.5 * (vals[n / 2 - 1] + vals[n / 2])
    }
}

/// Dark current at the highest bias point of each file (matched-bias proxy:
/// every S14_3015 sweep ends at V≈45 V).
fn current_at_vmax(path: &Path) -> f64 {
    let pts = parse_iv(path);
    let (v_max, i_at_v_max) = pts
        .iter()
        .fold((f64::NEG_INFINITY, 0.0), |(bv, bi), (v, i)| {
            if *v > bv {
                (*v, *i)
            } else {
                (bv, bi)
            }
        });
    debug_assert!(v_max.is_finite());
    i_at_v_max
}

#[test]
fn sha256_impl_matches_known_vector() {
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn data1_dataset_metadata_is_verified_and_honest() {
    let ds: Value = serde_json::from_str(
        &fs::read_to_string(dataset_root().join("dataset.json")).expect("missing dataset.json"),
    )
    .expect("invalid dataset.json");

    assert_eq!(
        ds["schema"].as_str(),
        Some("detforge.calibration.dataset/v1")
    );
    assert_eq!(ds["id"].as_str(), Some("eic_sipm_irradiation_14520936"));
    assert_eq!(ds["number"].as_u64(), Some(31));
    assert_eq!(ds["doi"].as_str(), Some("10.5281/zenodo.14520936"));
    assert_eq!(ds["license"]["id"].as_str(), Some("CC-BY-4.0"));
    assert_eq!(ds["license"]["verified"].as_bool(), Some(true));
    assert_eq!(ds["record_verified"].as_bool(), Some(true));
    // No fluence and no measurement temperature => not fittable, and the
    // entry must not pretend otherwise.
    assert_eq!(ds["role"].as_str(), Some("qualitative"));

    // The Data.zip checksums recorded here match the live-verified archive.
    let zip = &ds["files"][0];
    assert_eq!(zip["name"].as_str(), Some("Data.zip"));
    assert_eq!(zip["size_bytes"].as_u64(), Some(110426));
    assert_eq!(
        zip["sha256"].as_str(),
        Some("d14919ae74ec7c2ce5524dd01ab66d54d7ee28e860ecc9e3c6e4f1e48f94160f")
    );
    assert_eq!(
        zip["md5"].as_str(),
        Some("fbeb77d5e5ddbcdae950472610fe5235")
    );

    // Setup must be honest about what the record does NOT state.
    let setup = ds["setup"].as_object().expect("setup object");
    for key in ["crystal", "sensor", "bias", "temperature", "electronics"] {
        assert!(setup.contains_key(key), "missing setup.{key}");
    }
    assert_eq!(
        setup["temperature"]["hint"].as_bool(),
        Some(true),
        "measurement temperature is ÖLÇÜLMEDİ and must stay hint=true"
    );
    assert!(
        !setup.contains_key("fluence"),
        "fluence is not recorded; setup must not fabricate one"
    );

    // The alias-with-#24 fact must be documented, not hidden.
    let notes = ds["notes"].as_array().expect("notes array");
    assert!(
        notes
            .iter()
            .any(|n| n.as_str().unwrap_or("").contains("#24")),
        "notes must document that this is the same Zenodo record as #24"
    );
}

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn data1_raw_files_match_sha256_manifest() {
    let root = dataset_root();
    let manifest = fs::read_to_string(root.join("raw/SHA256SUMS.txt")).expect("missing SHA256SUMS");
    let lines: Vec<&str> = manifest.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(lines.len(), 97, "manifest must cover all 97 raw I-V files");

    let raw_files = all_raw_files();
    assert_eq!(raw_files.len(), 97, "raw tree must contain 97 .txt files");

    for line in &lines {
        let (hex, rel) = line.split_once("  ").expect("'<sha256>  <path>' format");
        let bytes = fs::read(root.join("raw").join(rel))
            .unwrap_or_else(|e| panic!("missing raw file {rel}: {e}"));
        // The manifest stores hashes of LF-normalised content (repo policy:
        // .gitattributes forces LF), so normalise here too — this keeps the
        // test green on a CRLF working tree and on a fresh LF checkout.
        assert_eq!(
            sha256_hex(&normalize_lf(&bytes)),
            hex,
            "SHA-256 mismatch for {rel}"
        );
    }
}

/// Replace every CRLF pair with a single LF (repo .gitattributes forces LF).
fn normalize_lf(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
            out.push(b'\n');
            i += 2;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn data1_raw_iv_files_are_well_formed() {
    let files = all_raw_files();
    for f in &files {
        let pts = parse_iv(f);
        assert!(
            matches!(pts.len(), 50 | 100),
            "{}: unexpected point count {}",
            f.display(),
            pts.len()
        );
        for (v, i) in &pts {
            assert!(
                v.is_finite() && *v > 0.0,
                "{}: non-positive bias {v}",
                f.display()
            );
            assert!(i.is_finite(), "{}: non-finite current {i}", f.display());
        }
    }
}

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn data1_irradiation_increases_dark_current_vs_nonirradiated() {
    let root = dataset_root().join("raw");

    // S14_3015 (hex): irradiated vs non-irradiated, matched 35-45 V sweeps.
    let mut irr: Vec<f64> = fs::read_dir(root.join("S14_3015/New_Irradiated"))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| current_at_vmax(&e.path()))
        .collect();
    let mut non: Vec<f64> = fs::read_dir(root.join("S14_3015/New_Nonirradiated"))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| current_at_vmax(&e.path()))
        .collect();
    assert_eq!(irr.len(), 17);
    assert_eq!(non.len(), 4);
    let med_irr = median(&mut irr);
    let med_non = median(&mut non);
    assert!(
        med_irr > 10.0 * med_non,
        "S14_3015: irradiated median {med_irr:.3e} A must exceed non-irradiated {med_non:.3e} A"
    );

    // S14_1315: irradiated vs the single pre-irradiated file.
    let pre = fs::read_dir(root.join("S14_1315/New_Preirradiated"))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| current_at_vmax(&e.path()))
        .collect::<Vec<f64>>();
    let irr1315: Vec<f64> = fs::read_dir(root.join("S14_1315/New_Irradiated"))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| current_at_vmax(&e.path()))
        .collect();
    assert_eq!(pre.len(), 1);
    assert_eq!(irr1315.len(), 15);
    let mut sorted = irr1315.clone();
    assert!(median(&mut sorted) > pre[0]);

    // S14_6050: irradiated vs the single non-irradiated file.
    let non6050 = fs::read_dir(root.join("S14_6050/New_Nonirradiated"))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| current_at_vmax(&e.path()))
        .collect::<Vec<f64>>();
    let irr6050: Vec<f64> = fs::read_dir(root.join("S14_6050/New_Irradiated"))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| current_at_vmax(&e.path()))
        .collect();
    assert_eq!(non6050.len(), 1);
    assert_eq!(irr6050.len(), 18);
    let mut sorted = irr6050;
    assert!(median(&mut sorted) > non6050[0]);

    // Model side of the same directional claim: with any positive alpha_ref
    // the damage model reproduces "irradiation increases dark current" and is
    // linear in fluence. The coefficients themselves stay ÖLÇÜLMEDİ because
    // the dataset records no fluence — nothing here fits them to data.
    let mut m = SipmDamageModel::new(1e-3, 293.0);
    m.alpha_ref = 1e-12;
    m.validate().unwrap();
    let phi = 1e9_f64;
    let di1 = m.dark_current_increase_hz(phi, 293.0, 1.0).unwrap();
    let di2 = m.dark_current_increase_hz(2.0 * phi, 293.0, 1.0).unwrap();
    assert!(di1 > 0.0);
    assert!((di2 - 2.0 * di1).abs() <= 1e-12 * di2.max(1.0));
    // Annealing (A < 1) can only reduce the increase, matching the data trend.
    let di_annealed = m.dark_current_increase_hz(phi, 293.0, 0.5).unwrap();
    assert!(di_annealed < di1);
}

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn data1_annealing_recovers_dark_current() {
    let root = dataset_root().join("raw/S14_3015/Post_Annealing");

    // device family -> (anneal hours, current at max bias)
    let mut series: std::collections::BTreeMap<String, Vec<(u32, f64)>> = Default::default();
    for e in fs::read_dir(&root).unwrap() {
        let path = e.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        // e.g. "3015B09_120C96hr_IV_UTC_....txt"; source data spells device
        // B9 inconsistently as "B9" and "B09" — normalise leading zeros.
        let first = name.split('_').next().expect("device token");
        let mut chars = first.chars().skip(4); // strip the "3015" prefix
        let prefix: String = chars.by_ref().take(1).collect(); // "B"
        let num: String = chars.collect();
        let dev = format!("{prefix}{}", num.trim_start_matches('0'));
        let second = name.split('_').nth(1).expect("anneal token");
        let hours: u32 = second
            .trim_start_matches("120C")
            .trim_end_matches("hr")
            .parse()
            .unwrap_or_else(|e| panic!("bad anneal token '{second}': {e}"));
        series
            .entry(dev)
            .or_default()
            .push((hours, current_at_vmax(&path)));
    }

    assert_eq!(series.len(), 4, "expected device families B9,B10,B11,B12");
    for dev in ["B9", "B10", "B11", "B12"] {
        let mut pts = series
            .get(dev)
            .unwrap_or_else(|| panic!("missing family {dev}"))
            .clone();
        pts.sort_by_key(|p| p.0);
        let hours: Vec<u32> = pts.iter().map(|p| p.0).collect();
        let time_ordered: Vec<f64> = pts.iter().map(|p| p.1).collect();
        let mut by_value = time_ordered.clone();
        let med = median(&mut by_value);
        let last = pts.last().unwrap().1;
        assert!(
            last < med,
            "{dev}: final current {last:.3e} A must sit below the series median {med:.3e} A"
        );
        assert!(
            hours.windows(2).all(|w| w[0] < w[1]),
            "{dev}: duplicate hours"
        );
        if dev == "B9" {
            // The B9 series is strictly monotonic in the source data.
            assert!(
                time_ordered.windows(2).all(|w| w[0] > w[1]),
                "B9 strictly decreasing"
            );
        }
    }

    // Model side: Arrhenius annealing is monotonic in time and the damage
    // profile accumulates with saturation, i.e. recovery is bounded — the same
    // qualitative direction as the data (no quantitative fit: fluence/temperature
    // of the measurement are not recorded).
    let tau0 = 3600.0_f64;
    let ea = 1.0_f64;
    let t_k = 393.15;
    let a1 = anneal_fraction(tau0, ea, t_k, 12.0 * 3600.0).unwrap();
    let a2 = anneal_fraction(tau0, ea, t_k, 132.0 * 3600.0).unwrap();
    assert!(a2 < a1 && a1 > 0.0 && a1 <= 1.0);

    let steps = vec![
        IrradiationStep {
            dt_s: 3600.0,
            flux_eq_cm2_s: 1e6,
            t_k,
        },
        IrradiationStep {
            dt_s: 3600.0,
            flux_eq_cm2_s: 1e6,
            t_k,
        },
    ];
    let profile = damage_profile(&steps, tau0, ea).unwrap();
    assert_eq!(profile.len(), 2);
    assert!(profile[0] > 0.0 && profile[1] > 0.0);
}
