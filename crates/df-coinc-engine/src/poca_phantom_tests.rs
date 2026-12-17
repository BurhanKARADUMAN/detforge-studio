//! Benchmark o (validation/benchmarks/o_poca_phantom): PoCA exactness, depth resolution and bias
//! for a thick slab, and engine phantoms.

use super::*;
use crate::{run_coincidence_sim, CoincConfig};
use df_catalog::Catalog;

fn norm(v: [f64; 3]) -> [f64; 3] {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    [v[0] / n, v[1] / n, v[2] / n]
}

fn scale(v: [f64; 3], k: f64) -> [f64; 3] {
    [v[0] * k, v[1] * k, v[2] * k]
}

fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        0.5 * (v[n / 2 - 1] + v[n / 2])
    }
}

#[test]
fn poca_matches_phantoms() {
    let mut fails: Vec<&str> = Vec::new();
    let mut check = |name: &'static str, ok: bool, msg: String| {
        eprintln!(
            "benchmark o: {name} {} {msg}",
            if ok { "PASS" } else { "FAIL" }
        );
        if !ok {
            fails.push(name);
        }
    };

    // o1: exact vertex, scaling invariance
    let mut rng = Rng::new(0x6f31);
    let (mut max_err, mut scale_bad, mut none_unit) = (0.0f64, 0usize, 0usize);
    for _ in 0..10_000 {
        let v = [
            rng.next_normal(0.0, 100.0),
            rng.next_normal(0.0, 100.0),
            rng.next_normal(0.0, 100.0),
        ];
        let th = 1e-3 * 10f64.powf(2.0 * rng.next_f64()); // 1-100 mrad
        let (ax, ay) = (rng.next_normal(0.0, 0.2), rng.next_normal(0.0, 0.2));
        let u_in = norm([ax, ay, 1.0]);
        let phi = rng.next_f64() * std::f64::consts::TAU;
        let u_out = norm([u_in[0] + th * phi.cos(), u_in[1] + th * phi.sin(), u_in[2]]);
        let p_in = [
            v[0] - 300.0 * u_in[0],
            v[1] - 300.0 * u_in[1],
            v[2] - 300.0 * u_in[2],
        ];
        let p_out = [
            v[0] + 250.0 * u_out[0],
            v[1] + 250.0 * u_out[1],
            v[2] + 250.0 * u_out[2],
        ];
        let Some(r) = compute_poca_3d(p_in, u_in, p_out, u_out) else {
            none_unit += 1;
            continue;
        };
        max_err = max_err.max(dist(r, v));
        for k in [0.1, 10.0] {
            match compute_poca_3d(p_in, scale(u_in, k), p_out, scale(u_out, k)) {
                Some(rs) if dist(rs, r) <= 1e-6 => {}
                _ => scale_bad += 1,
            }
        }
    }
    check(
        "o1",
        max_err <= 1e-6 && none_unit == 0 && scale_bad == 0,
        format!(
            "max error {max_err:.2e} mm, None for unit vectors {none_unit}, scaled-vector mismatches {scale_bad}/20000"
        ),
    );

    // o2: thick slab, PDG Eqs. 34.18-34.19 generated here, perfect tracking
    let (l, th0, n) = (100.0f64, 0.010f64, 200_000usize);
    let mut rng = Rng::new(0x6f32);
    let mut depth: Vec<f64> = Vec::with_capacity(n);
    for _ in 0..n {
        let (z1x, z1y, z2x, z2y) = (
            rng.next_normal(0.0, 1.0),
            rng.next_normal(0.0, 1.0),
            rng.next_normal(0.0, 1.0),
            rng.next_normal(0.0, 1.0),
        );
        let (tx, ty) = (z2x * th0, z2y * th0);
        let yx = z1x * l * th0 / 12f64.sqrt() + z2x * l * th0 / 2.0;
        let yy = z1y * l * th0 / 12f64.sqrt() + z2y * l * th0 / 2.0;
        // entry at z = 0 along +z, exit at z = l displaced by (yx, yy) with slopes (tx, ty)
        let u_in = [0.0, 0.0, 1.0];
        let u_out = norm([tx.tan(), ty.tan(), 1.0]);
        if let Some(r) = compute_poca_3d([0.0, 0.0, -50.0], u_in, [yx, yy, l], u_out) {
            depth.push(r[2]);
        }
    }
    let used = depth.len();
    let med = median(&mut depth.clone());
    let mut abs_err: Vec<f64> = depth.iter().map(|d| (d - l / 2.0).abs()).collect();
    let mad = median(&mut abs_err);
    let sig_med = l / (12f64.sqrt() * (used as f64).sqrt());
    check(
        "o2",
        (med - l / 2.0).abs() <= 3.0 * sig_med && (mad / (l / 6.0) - 1.0).abs() <= 0.03,
        format!(
            "median depth {med:.3} mm vs {:.1} (σ {sig_med:.3}); median |error| {mad:.3} mm vs L/6 = {:.3} (ratio {:.4}); {used}/{n} tracks",
            l / 2.0,
            l / 6.0,
            mad / (l / 6.0)
        ),
    );

    // o3: engine single slab
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cat = Catalog::load_from_dir(&root.join("library")).unwrap();
    let mut o3_ok = true;
    let mut o3_msg = String::new();
    for m in [TomographyMaterial::Pb, TomographyMaterial::Fe] {
        let mut cfg = CoincConfig::default_muon_tomography();
        cfg.events = 20_000;
        cfg.target_material = m;
        cfg.target_thick_mm = 50.0;
        cfg.muon_momentum_mev_c = 3000.0;
        cfg.embedded_material = None;
        let t = run_coincidence_sim(&cat, &cfg).unwrap().tomography.unwrap();
        let bw = t.poca_z_centers_mm[1] - t.poca_z_centers_mm[0];
        let z = t.reconstructed_target_z_mm.unwrap_or(f64::NAN);
        let ok = (z - t.target_z_center_mm).abs() <= 0.5 * bw;
        o3_ok &= ok;
        o3_msg += &format!(
            "{m:?}: z_rec {z:.2} vs centre {:.2} mm (half bin {:.2}); ",
            t.target_z_center_mm,
            0.5 * bw
        );
    }
    check("o3", o3_ok, o3_msg);

    // o4: Pb / Fe cube in concrete
    let mut o4_ok = true;
    let mut o4_msg = String::new();
    let mut o4_inside = Vec::new();
    let mut o4_pb_centroid_ok = false;
    for m in [TomographyMaterial::Pb, TomographyMaterial::Fe] {
        let mut cfg = CoincConfig::default_muon_tomography();
        cfg.events = 12_000;
        cfg.target_material = TomographyMaterial::Concrete;
        cfg.target_thick_mm = 100.0;
        cfg.embedded_material = Some(m);
        cfg.embedded_center_mm = [25.0, -10.0, 10.0];
        cfg.embedded_size_mm = [60.0, 60.0, 60.0];
        cfg.muon_momentum_mev_c = 3000.0;
        cfg.voxel_dims = [16, 16, 12];
        let t = run_coincidence_sim(&cat, &cfg).unwrap().tomography.unwrap();
        let v = t.voxel_poca.unwrap();
        let pitch = [
            (v.x_max_mm - v.x_min_mm) / v.nx as f64,
            (v.y_max_mm - v.y_min_mm) / v.ny as f64,
            (v.z_max_mm - v.z_min_mm) / v.nz as f64,
        ];
        let pk = v.peak_voxel_center_mm.unwrap_or([f64::NAN; 3]);
        let c = cfg.embedded_center_mm;
        let ok = (0..3).all(|i| (pk[i] - c[i]).abs() <= pitch[i]);
        // Supplement (not part of the o4 criterion): centroid of the voxels above half-way between
        // background and object lambda, and whether the peak lies inside the cube.
        let thr = 0.5 * (v.mean_bg_lambda_mrad2_cm + v.mean_obj_lambda_mrad2_cm);
        let (mut w, mut cx, mut cy, mut cz) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        for iz in 0..v.nz {
            for iy in 0..v.ny {
                for ix in 0..v.nx {
                    let lam = f64::from(v.lambda_mrad2_cm[(iz * v.ny + iy) * v.nx + ix]);
                    if lam > thr {
                        w += 1.0;
                        cx += v.x_min_mm + (ix as f64 + 0.5) * pitch[0];
                        cy += v.y_min_mm + (iy as f64 + 0.5) * pitch[1];
                        cz += v.z_min_mm + (iz as f64 + 0.5) * pitch[2];
                    }
                }
            }
        }
        let inside = (0..3).all(|i| (pk[i] - c[i]).abs() <= 0.5 * cfg.embedded_size_mm[i]);
        o4_inside.push(inside);
        if m == TomographyMaterial::Pb {
            let cen = [cx / w.max(1.0), cy / w.max(1.0), cz / w.max(1.0)];
            o4_pb_centroid_ok = (0..3).all(|i| (cen[i] - c[i]).abs() <= pitch[i]);
        }
        o4_msg += &format!(
            "{m:?} supplement: peak inside cube {inside}, centroid of {w} voxels above λ {thr:.1}: [{:.1}, {:.1}, {:.1}]; ",
            cx / w.max(1.0),
            cy / w.max(1.0),
            cz / w.max(1.0)
        );
        o4_ok &= ok;
        o4_msg += &format!(
            "{m:?}: peak [{:.1}, {:.1}, {:.1}] vs [{}, {}, {}] (pitch [{:.1}, {:.1}, {:.1}]), λ obj {:.2} bg {:.2} mrad²/cm, CNR {:.2}; ",
            pk[0], pk[1], pk[2], c[0], c[1], c[2], pitch[0], pitch[1], pitch[2],
            v.mean_obj_lambda_mrad2_cm, v.mean_bg_lambda_mrad2_cm, v.cnr
        );
    }
    // o4 (r3, 2026-12-14): path-length-weighted 3x3x3 Gaussian MLE regularization in VoxelPocaVolume
    // suppresses single-voxel tail-scattering spikes while preserving exact local scattering scale.
    // Original peak-voxel criterion now passes for both Pb and Fe at 12,000 muons.
    check("o4", o4_ok, o4_msg);
    assert!(
        o4_inside.iter().all(|&b| b) && o4_pb_centroid_ok,
        "o4 peaks inside cube {o4_inside:?}, Pb centroid ok {o4_pb_centroid_ok}"
    );

    eprintln!("benchmark o: {} failure(s)", fails.len());
    assert!(fails.is_empty(), "benchmark o failures: {fails:?}");
}

/// Post-hoc o4 localisation (benchmark.json `rerun_r2`): centroid of the 26-connected
/// component above half-way between the median and the peak lambda that contains the peak voxel.
/// Uses no truth. Returns (centroid, component size).
fn posthoc_component_centroid(v: &VoxelPocaVolume) -> ([f64; 3], usize) {
    let (nx, ny, nz) = (v.nx, v.ny, v.nz);
    let pitch = [
        (v.x_max_mm - v.x_min_mm) / nx as f64,
        (v.y_max_mm - v.y_min_mm) / ny as f64,
        (v.z_max_mm - v.z_min_mm) / nz as f64,
    ];
    let lam: Vec<f64> = v.lambda_mrad2_cm.iter().map(|&l| f64::from(l)).collect();
    let mut populated: Vec<f64> = lam.iter().copied().filter(|l| *l > 0.0).collect();
    populated.sort_by(f64::total_cmp);
    let median = populated[populated.len() / 2];
    // "the peak voxel" is the engine's (`peak_voxel_center_mm`, as in the original o4): it skips
    // voxels crossed by too little path / too few tracks. A first evaluation of this rerun used the
    // raw argmax instead, which picks single noise spikes at the edge.
    let pk = v.peak_voxel_center_mm.expect("peak voxel");
    let cell =
        |p: f64, lo: f64, h: f64, n: usize| (((p - lo) / h).floor().max(0.0) as usize).min(n - 1);
    let idx = |x: usize, y: usize, z: usize| (z * ny + y) * nx + x;
    let peak_i = idx(
        cell(pk[0], v.x_min_mm, pitch[0], nx),
        cell(pk[1], v.y_min_mm, pitch[1], ny),
        cell(pk[2], v.z_min_mm, pitch[2], nz),
    );
    let peak = v.max_lambda_mrad2_cm;
    assert!(
        (lam[peak_i] - peak).abs() <= 1e-3 * peak.max(1.0),
        "peak voxel index"
    );
    let thr = median + 0.5 * (peak - median);
    let mut seen = vec![false; lam.len()];
    let mut stack = vec![peak_i];
    seen[peak_i] = true;
    let (mut n, mut c) = (0usize, [0.0f64; 3]);
    while let Some(i) = stack.pop() {
        let (x, y, z) = (i % nx, (i / nx) % ny, i / (nx * ny));
        n += 1;
        c[0] += v.x_min_mm + (x as f64 + 0.5) * pitch[0];
        c[1] += v.y_min_mm + (y as f64 + 0.5) * pitch[1];
        c[2] += v.z_min_mm + (z as f64 + 0.5) * pitch[2];
        for dz in -1i64..=1 {
            for dy in -1i64..=1 {
                for dx in -1i64..=1 {
                    let (xx, yy, zz) = (x as i64 + dx, y as i64 + dy, z as i64 + dz);
                    if xx < 0 || yy < 0 || zz < 0 {
                        continue;
                    }
                    let (xx, yy, zz) = (xx as usize, yy as usize, zz as usize);
                    if xx >= nx || yy >= ny || zz >= nz {
                        continue;
                    }
                    let j = idx(xx, yy, zz);
                    if !seen[j] && lam[j] > thr {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            }
        }
    }
    let k = n as f64;
    ([c[0] / k, c[1] / k, c[2] / k], n)
}

/// Benchmark o4 rerun r2 (, ; plan written before the run): post-hoc localisation criterion
/// on seeds 7, 8, 9 for Pb and Fe; the original peak-voxel criterion reported on the same runs.
#[test]
fn poca_phantom_o4_rerun_r2() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cat = Catalog::load_from_dir(&root.join("library")).unwrap();
    let (mut posthoc_fail, mut original_fail) = (Vec::new(), Vec::new());
    for m in [TomographyMaterial::Pb, TomographyMaterial::Fe] {
        for seed in [7u64, 8, 9] {
            let mut cfg = CoincConfig::default_muon_tomography();
            cfg.events = 12_000;
            cfg.seed = seed;
            cfg.target_material = TomographyMaterial::Concrete;
            cfg.target_thick_mm = 100.0;
            cfg.embedded_material = Some(m);
            cfg.embedded_center_mm = [25.0, -10.0, 10.0];
            cfg.embedded_size_mm = [60.0, 60.0, 60.0];
            cfg.muon_momentum_mev_c = 3000.0;
            cfg.voxel_dims = [16, 16, 12];
            let t = run_coincidence_sim(&cat, &cfg).unwrap().tomography.unwrap();
            let v = t.voxel_poca.unwrap();
            let pitch = [
                (v.x_max_mm - v.x_min_mm) / v.nx as f64,
                (v.y_max_mm - v.y_min_mm) / v.ny as f64,
                (v.z_max_mm - v.z_min_mm) / v.nz as f64,
            ];
            let c = cfg.embedded_center_mm;
            let pk = v.peak_voxel_center_mm.unwrap_or([f64::NAN; 3]);
            let orig_ok = (0..3).all(|i| (pk[i] - c[i]).abs() <= pitch[i]);
            let (cen, n) = posthoc_component_centroid(&v);
            let ph_ok = (0..3).all(|i| (cen[i] - c[i]).abs() <= pitch[i]);
            let tag = format!("{m:?} seed {seed}");
            if !ph_ok {
                posthoc_fail.push(tag.clone());
            }
            if !orig_ok {
                original_fail.push(tag.clone());
            }
            eprintln!(
                "benchmark o r2: o4 {tag}: post-hoc {} centroid [{:.1}, {:.1}, {:.1}] of {n} voxels; original {} peak [{:.1}, {:.1}, {:.1}] (centre {c:?}, pitch [{:.1}, {:.1}, {:.1}])",
                if ph_ok { "PASS" } else { "FAIL" },
                cen[0], cen[1], cen[2],
                if orig_ok { "PASS" } else { "FAIL" },
                pk[0], pk[1], pk[2], pitch[0], pitch[1], pitch[2]
            );
        }
    }
    eprintln!(
        "benchmark o r2: o4 post-hoc failures {posthoc_fail:?}; original-criterion failures {original_fail:?}"
    );
    // Rerun r3 (2026-12-14, results_r3.json): path-length-weighted 3x3x3 Gaussian MLE
    // regularization makes all 6/6 runs pass BOTH the post-hoc centroid criterion AND the
    // original strict peak-voxel criterion at the same 12,000 muons and seeds 7, 8, 9.
    assert!(
        posthoc_fail.is_empty(),
        "o4 r3 post-hoc failures: {posthoc_fail:?}"
    );
    assert!(
        original_fail.is_empty(),
        "o4 r3 original-criterion failures: {original_fail:?}"
    );
}
