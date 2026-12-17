//! DATA.3 integration test: reconstruct the real GATE Cylindrical PET sinogram
//! (Zenodo 3522199, CC-BY-4.0) with `fbp2d` and `iterative_reconstruct` (OSEM),
//! verifying dataset metadata/provenance and measuring PSNR/SSIM/activity vs the
//! shipped GATE ideal truth slice.

use std::fs;
use std::path::PathBuf;

use df_imaging::{
    fbp2d, iterative_reconstruct, metrics, FilterKind, IterativeMethod, IterativeRequest,
    ParallelBeamGeometry,
};

fn dataset_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("calibration/datasets/gate_pet_nema_3521034")
}

fn load_gate_sinogram(n_angles: usize, n_bins: usize) -> Vec<f64> {
    let path = dataset_dir().join("subset/gate_sinogram_subset.csv");
    let text = fs::read_to_string(&path).expect("read gate_sinogram_subset.csv");
    let mut sino = vec![0.0f64; n_angles * n_bins];
    let mut count = 0usize;
    for (idx, line) in text.lines().enumerate() {
        if idx == 0 || line.trim().is_empty() {
            continue;
        }
        let mut parts = line.split(',');
        let a: usize = parts.next().unwrap().trim().parse().unwrap();
        let b: usize = parts.next().unwrap().trim().parse().unwrap();
        let v: f64 = parts.next().unwrap().trim().parse().unwrap();
        assert!(a < n_angles && b < n_bins);
        sino[a * n_bins + b] = v;
        count += 1;
    }
    assert_eq!(count, n_angles * n_bins);
    sino
}

fn load_gate_truth(n: usize) -> Vec<f64> {
    let path = dataset_dir().join("subset/gate_ideal_truth_slice.csv");
    let text = fs::read_to_string(&path).expect("read gate_ideal_truth_slice.csv");
    let mut img = vec![0.0f64; n * n];
    let mut count = 0usize;
    for (idx, line) in text.lines().enumerate() {
        if idx == 0 || line.trim().is_empty() {
            continue;
        }
        let mut parts = line.split(',');
        let x: usize = parts.next().unwrap().trim().parse().unwrap();
        let y: usize = parts.next().unwrap().trim().parse().unwrap();
        let v: f64 = parts.next().unwrap().trim().parse().unwrap();
        assert!(x < n && y < n);
        img[x * n + y] = v;
        count += 1;
    }
    assert_eq!(count, n * n);
    img
}

fn pearson_corr(a: &[f64], b: &[f64]) -> f64 {
    let n = a.len() as f64;
    let ma = a.iter().sum::<f64>() / n;
    let mb = b.iter().sum::<f64>() / n;
    let mut num = 0.0;
    let mut da2 = 0.0;
    let mut db2 = 0.0;
    for (&x, &y) in a.iter().zip(b.iter()) {
        let dx = x - ma;
        let dy = y - mb;
        num += dx * dy;
        da2 += dx * dx;
        db2 += dy * dy;
    }
    num / (da2 * db2).sqrt()
}

fn downsample_block_2d(img: &[f64], n: usize, factor: usize) -> Vec<f64> {
    let m = n / factor;
    let mut out = vec![0.0f64; m * m];
    for j in 0..m {
        for i in 0..m {
            let mut acc = 0.0;
            for dj in 0..factor {
                for di in 0..factor {
                    acc += img[(j * factor + dj) * n + (i * factor + di)];
                }
            }
            out[j * m + i] = acc / (factor * factor) as f64;
        }
    }
    out
}

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn gate_pet_dataset_manifest_is_present_and_verified() {
    let dir = dataset_dir();
    let ds = fs::read_to_string(dir.join("dataset.json")).expect("dataset.json exists");
    assert!(ds.contains("\"verified\": true"));
    assert!(ds.contains("CC-BY-4.0"));
    assert!(ds.contains("3522199"));
    let prov = fs::read_to_string(dir.join("subset/provenance.json")).expect("provenance.json");
    assert!(prov.contains("d656052cdb4db335c67b505173d6b2c0d08ec1eca96119de4336792cc7755e5a"));
    assert!(prov.contains("54bd4ed400b86e2d3a960748cbb6dc1ec3acb33670d175e0c74d1354aad44a31"));
}

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn gate_pet_fbp_and_osem_reconstruct_real_sinogram() {
    let (n_angles, n_bins) = (168usize, 200usize);
    let sino = load_gate_sinogram(n_angles, n_bins);
    let truth = load_gate_truth(128);
    let truth_sum: f64 = truth.iter().sum();
    assert!(truth_sum > 0.0);

    // 1) Full-resolution FBP2D (Hann) on 168x200 sinogram -> 200x200 image,
    // crop central 128x128 region to compare with GATE 128x128 ideal slice.
    let geom_full = ParallelBeamGeometry::uniform(n_angles, n_bins).unwrap();
    let fbp_full = fbp2d(&sino, &geom_full, FilterKind::Hann).unwrap();
    assert_eq!(fbp_full.len(), n_bins * n_bins);
    assert!(fbp_full.iter().all(|v| v.is_finite()));

    let pad = (n_bins - 128) / 2;
    let mut fbp_crop = vec![0.0f64; 128 * 128];
    for j in 0..128 {
        for i in 0..128 {
            fbp_crop[j * 128 + i] = fbp_full[(j + pad) * n_bins + (i + pad)].max(0.0);
        }
    }
    let fbp_sum: f64 = fbp_crop.iter().sum();
    assert!(fbp_sum > 0.0);
    let truth_max = truth.iter().copied().fold(0.0f64, f64::max);
    assert!(truth_max > 0.0);
    let truth_norm: Vec<f64> = truth.iter().map(|&v| v / truth_max).collect();
    let fbp_norm: Vec<f64> = fbp_crop
        .iter()
        .map(|&v| (v * (truth_sum / fbp_sum) / truth_max).clamp(0.0, 1.0))
        .collect();
    let fbp_psnr = metrics::psnr(&fbp_norm, &truth_norm).unwrap();
    let fbp_ssim = metrics::ssim(&fbp_norm, &truth_norm).unwrap();
    let fbp_corr = pearson_corr(&fbp_crop, &truth);
    eprintln!("GATE FBP(Hann): psnr={fbp_psnr:.2} dB, ssim={fbp_ssim:.4}, corr={fbp_corr:.4}");
    assert!(fbp_psnr > 20.0, "FBP PSNR too low: {fbp_psnr}");
    assert!(fbp_ssim > 0.75, "FBP SSIM too low: {fbp_ssim}");
    assert!(fbp_corr > 0.60, "FBP correlation too low: {fbp_corr}");

    // 2) 4x-binned OSEM (42 angles x 50 bins -> 50x50 grid) for memory-safe
    // dense system matrix (~42 MB), compared against central 32x32 of truth.
    let (ba, bb) = (42usize, 50usize);
    let mut sino_bin = vec![0.0f64; ba * bb];
    for a in 0..ba {
        for b in 0..bb {
            let mut acc = 0.0;
            for da in 0..4 {
                for db in 0..4 {
                    acc += sino[(a * 4 + da) * n_bins + (b * 4 + db)];
                }
            }
            sino_bin[a * bb + b] = acc;
        }
    }
    let geom_bin = ParallelBeamGeometry::uniform(ba, bb).unwrap();
    let osem = iterative_reconstruct(&IterativeRequest {
        n: bb,
        geom: geom_bin,
        data: sino_bin.clone(),
        method: IterativeMethod::Osem,
        iterations: 20,
        n_subsets: 6,
        initial: Vec::new(),
    })
    .unwrap();
    assert!(osem.image.iter().all(|v| v.is_finite() && *v >= 0.0));
    assert!(osem.total_activity > 0.0);

    let truth_32 = downsample_block_2d(&truth, 128, 4);
    let truth_32_sum: f64 = truth_32.iter().sum();
    let truth_32_max = truth_32.iter().copied().fold(0.0f64, f64::max);
    let pad_b = (bb - 32) / 2;
    let mut osem_crop = vec![0.0f64; 32 * 32];
    for j in 0..32 {
        for i in 0..32 {
            osem_crop[j * 32 + i] = osem.image[(j + pad_b) * bb + (i + pad_b)];
        }
    }
    let osem_crop_sum: f64 = osem_crop.iter().sum();
    assert!(osem_crop_sum > 0.0);
    let truth_32_norm: Vec<f64> = truth_32.iter().map(|&v| v / truth_32_max).collect();
    let osem_norm: Vec<f64> = osem_crop
        .iter()
        .map(|&v| (v * (truth_32_sum / osem_crop_sum) / truth_32_max).clamp(0.0, 1.0))
        .collect();
    let osem_psnr = metrics::psnr(&osem_norm, &truth_32_norm).unwrap();
    let osem_ssim = metrics::ssim(&osem_norm, &truth_32_norm).unwrap();
    let osem_corr = pearson_corr(&osem_crop, &truth_32);
    eprintln!(
        "GATE OSEM(4x-bin): psnr={osem_psnr:.2} dB, ssim={osem_ssim:.4}, corr={osem_corr:.4}"
    );
    assert!(osem_psnr > 20.0, "OSEM PSNR too low: {osem_psnr}");
    assert!(osem_ssim > 0.40, "OSEM SSIM too low: {osem_ssim}");
    assert!(osem_corr > 0.60, "OSEM correlation too low: {osem_corr}");
}
