//! End-to-end reconstruction tests on the Shepp-Logan phantom:
//! FBP (2D/3D, three filters), PSNR/SSIM quality gates and quantitative
//! activity conservation for MLEM/OSEM.

use df_imaging::{
    fbp2d, fbp3d, forward_project_2d, iterative_reconstruct, metrics, phantom, system_matrix_dense,
    FilterKind, IterativeMethod, IterativeRequest, ParallelBeamGeometry,
};

fn geom(n_angles: usize, n_det: usize) -> ParallelBeamGeometry {
    ParallelBeamGeometry::uniform(n_angles, n_det).unwrap()
}

#[test]
fn fbp2d_reconstructs_shepp_logan_with_all_filters() {
    let n = 64;
    let n_angles = 90;
    let g = geom(n_angles, n);
    let truth = phantom::shepp_logan_2d(n);
    let sino = forward_project_2d(&truth, &g, n).unwrap();

    for kind in [FilterKind::RamLak, FilterKind::SheppLogan, FilterKind::Hann] {
        let rec = fbp2d(&sino, &g, kind).unwrap();
        assert_eq!(rec.len(), n * n);
        assert!(rec.iter().all(|v| v.is_finite()));

        // quality gate: compare against the truth rescaled to the same total
        // activity (FBP scale is exact only up to the discrete sampling)
        let total_rec: f64 = rec.iter().sum();
        let total_truth: f64 = truth.iter().sum();
        assert!(total_rec > 0.0, "{:?} collapsed to zero", kind);
        let ratio = total_rec / total_truth;
        assert!(
            (0.8..=1.25).contains(&ratio),
            "{:?} total activity ratio {} outside [0.8, 1.25]",
            kind,
            ratio
        );

        let scale = total_truth / total_rec;
        let scaled: Vec<f64> = rec.iter().map(|v| v * scale).collect();
        let p = metrics::psnr(&scaled, &truth).unwrap();
        let s = metrics::ssim(&scaled, &truth).unwrap();
        assert!(p > 15.0, "{:?} PSNR {} dB too low", kind, p);
        assert!(s > 0.75, "{:?} SSIM {} too low", kind, s);
    }
}

#[test]
fn fbp3d_reconstructs_slice_stack() {
    let (n, ns, n_angles) = (32, 6, 60);
    let g = geom(n_angles, n);
    let vol_truth = phantom::shepp_logan_3d(n, ns);
    assert_eq!(vol_truth.len(), ns * n * n);

    // project each slice, stack into [n_angles][n_slices][n_det]
    let mut sino = vec![0.0f64; n_angles * ns * n];
    for k in 0..ns {
        let slice_img = &vol_truth[k * n * n..(k + 1) * n * n];
        let slice_sino = forward_project_2d(slice_img, &g, n).unwrap();
        for m in 0..n_angles {
            let base = (m * ns + k) * n;
            sino[base..base + n].copy_from_slice(&slice_sino[m * n..(m + 1) * n]);
        }
    }

    for kind in [FilterKind::RamLak, FilterKind::Hann] {
        let rec = fbp3d(&sino, &g, ns, kind).unwrap();
        assert_eq!(rec.len(), ns * n * n);
        // middle slice (strongest signal) quality gate
        let mid_truth = &vol_truth[(ns / 2) * n * n..((ns / 2) + 1) * n * n];
        let mid_rec = &rec[(ns / 2) * n * n..((ns / 2) + 1) * n * n];
        let total_rec: f64 = mid_rec.iter().sum();
        let total_truth: f64 = mid_truth.iter().sum();
        assert!(total_rec > 0.0);
        let scale = total_truth / total_rec;
        let scaled: Vec<f64> = mid_rec.iter().map(|v| v * scale).collect();
        let p = metrics::psnr(&scaled, mid_truth).unwrap();
        let s = metrics::ssim(&scaled, mid_truth).unwrap();
        assert!(p > 12.0, "{:?} 3D PSNR {} too low", kind, p);
        assert!(s > 0.6, "{:?} 3D SSIM {} too low", kind, s);
    }
}

#[test]
fn fbp3d_rejects_bad_shapes() {
    let g = geom(4, 8);
    assert!(fbp3d(&[0.0; 3], &g, 2, FilterKind::RamLak).is_err());
    assert!(fbp3d(&[0.0; 32], &g, 0, FilterKind::RamLak).is_err());
}

#[test]
fn mlem_osem_conserve_total_activity() {
    // emission-style consistency: y = A x_true, MLEM/OSEM must recover the
    // phantom up to a quantitative activity budget
    let n = 32;
    let n_angles = 48;
    let n_det = 48;
    let g = geom(n_angles, n_det);
    let truth = phantom::shepp_logan_2d(n);
    let a = system_matrix_dense(&g, n).unwrap();

    // synthetic emission data y_r = sum_j A_rj x_j
    let n_pix = n * n;
    let mut y = vec![0.0f64; n_angles * n_det];
    for (r, row) in a.chunks(n_pix).enumerate() {
        let mut s = 0.0;
        for (k, v) in row.iter().enumerate() {
            if *v != 0.0 {
                s += v * truth[k];
            }
        }
        y[r] = s;
    }

    let truth_total: f64 = truth.iter().sum();
    for (method, subsets) in [(IterativeMethod::Mlem, 1usize), (IterativeMethod::Osem, 4)] {
        let rep = iterative_reconstruct(&IterativeRequest {
            n,
            geom: g.clone(),
            data: y.clone(),
            method,
            iterations: 60,
            n_subsets: subsets,
            initial: Vec::new(),
        })
        .unwrap();
        assert!(rep.image.iter().all(|v| v.is_finite() && *v >= 0.0));
        let ratio = rep.total_activity / truth_total;
        assert!(
            (0.85..=1.15).contains(&ratio),
            "{:?} activity ratio {} outside [0.85, 1.15]",
            method,
            ratio
        );
    }
}

#[test]
fn iterative_rejects_nan_data() {
    let g = geom(4, 4);
    let mut r = IterativeRequest {
        n: 8,
        geom: g,
        data: vec![f64::NAN; 16],
        method: IterativeMethod::Mlem,
        iterations: 1,
        n_subsets: 1,
        initial: Vec::new(),
    };
    assert!(iterative_reconstruct(&r).is_err());
    r.data = vec![0.0; 16];
    assert!(iterative_reconstruct(&r).is_ok());
}
