//! pre-registered benchmark `x_imaging_recon`.
//!
//! Runs the three frozen criterion groups of
//! `validation/benchmarks/x_imaging_recon/benchmark.json` and writes
//! `result.json` next to it:
//!
//! - **x1** FBP/OSEM spatial resolution (point-source FWHM, bins) and
//!   quantitative activity conservation (<= 3%) on the Shepp-Logan phantom;
//! - **x2** Compton camera angular resolution: ARM FWHM measured from
//!   energy-smeared list-mode events vs the closed-form error propagation;
//! - **x3** muon PoCA high-Z contrast ratio (Pb block vs background).
//!
//! Run from the repo root:
//! `cargo run -p df-imaging --release --example pet_osem_phantom`
//!
//! The criteria are fixed in benchmark.json and are not relaxed here; a
//! failing criterion is recorded as FAIL in result.json.

use df_imaging::{
    compton_scatter_angle_rad, fbp2d, forward_project_2d, highland_theta0_rad,
    iterative_reconstruct, muon_scattering_tomography, shepp_logan_2d, FilterKind, IterativeMethod,
    IterativeRequest, MuonTomographyRequest, MuonTrack, Rng, ELECTRON_REST_ENERGY_KEV,
};
use std::path::PathBuf;

/// 2 sqrt(2 ln 2), the Gaussian FWHM/sigma factor.
const TWO_SQRT_2LN2: f64 = 2.354_820_045_030_926;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Full width at half maximum of `profile`: first half-maximum crossing on
/// each side of the global peak, linear interpolation, in samples.
fn fwhm(profile: &[f64]) -> f64 {
    let mut peak = 0usize;
    for (k, &v) in profile.iter().enumerate() {
        if v > profile[peak] {
            peak = k;
        }
    }
    let half = profile[peak] / 2.0;
    let mut left = peak as f64;
    let mut k = peak;
    while k > 0 {
        if profile[k - 1] <= half {
            let (v0, v1) = (profile[k - 1], profile[k]);
            left = (k - 1) as f64 + (half - v0) / (v1 - v0);
            break;
        }
        k -= 1;
    }
    let mut right = peak as f64;
    let mut k = peak;
    while k + 1 < profile.len() {
        if profile[k + 1] <= half {
            let (v0, v1) = (profile[k], profile[k + 1]);
            right = k as f64 + (v0 - half) / (v0 - v1);
            break;
        }
        k += 1;
    }
    right - left
}

fn geom(n_angles: usize, n_det: usize) -> df_imaging::ParallelBeamGeometry {
    df_imaging::ParallelBeamGeometry::uniform(n_angles, n_det).unwrap()
}

// ---------------------------------------------------------------- x1

struct X1Result {
    fwhm: Vec<(&'static str, f64)>,
    act_err: Vec<(&'static str, f64)>,
}

fn run_x1() -> X1Result {
    // Frozen experiment (benchmark.json input.x1_geometry):
    // n = 32, 48 angles, 48 detector bins; OSEM 8 subsets x 300 iterations.
    let (n, n_angles, n_det) = (32usize, 48usize, 48usize);
    let g = geom(n_angles, n_det);

    // --- FWHM: single central-pixel point source ---
    let mut point = vec![0.0f64; n * n];
    point[(n / 2) * n + n / 2] = 1.0;
    let point_sino = forward_project_2d(&point, &g, n).unwrap();

    let mut fwhms = Vec::new();
    for (name, kind) in [
        ("fbp_ramlak", FilterKind::RamLak),
        ("fbp_shepp_logan", FilterKind::SheppLogan),
        ("fbp_hann", FilterKind::Hann),
    ] {
        let rec = fbp2d(&point_sino, &g, kind).unwrap();
        // fbp2d returns an n_det x n_det image (row-major); find the peak row
        // using the actual n_det stride rather than n.
        let mut peak_row = 0usize;
        let mut best = f64::NEG_INFINITY;
        for j in 0..n_det {
            for i in 0..n_det {
                let v = rec[j * n_det + i];
                if v > best {
                    best = v;
                    peak_row = j;
                }
            }
        }
        let row: Vec<f64> = rec[peak_row * n_det..(peak_row + 1) * n_det].to_vec();
        fwhms.push((name, fwhm(&row)));
    }
    // OSEM on the consistent emission data of the point source
    let a = df_imaging::system_matrix_dense(&g, n).unwrap();
    let mut y_point = vec![0.0f64; n_angles * n_det];
    for (r, row) in a.chunks(n * n).enumerate() {
        let mut s = 0.0;
        for (k, &v) in row.iter().enumerate() {
            if v != 0.0 {
                s += v * point[k];
            }
        }
        y_point[r] = s;
    }
    let osem_point = iterative_reconstruct(&IterativeRequest {
        n,
        geom: g.clone(),
        data: y_point,
        method: IterativeMethod::Osem,
        iterations: 300,
        n_subsets: 8,
        initial: Vec::new(),
    })
    .unwrap();
    let mut peak_row = 0usize;
    let mut best = f64::NEG_INFINITY;
    for j in 0..n {
        let v = osem_point.image[j * n + n / 2];
        if v > best {
            best = v;
            peak_row = j;
        }
    }
    let row: Vec<f64> = osem_point.image[peak_row * n..(peak_row + 1) * n].to_vec();
    fwhms.push(("osem", fwhm(&row)));

    // --- activity conservation on the Shepp-Logan phantom ---
    let truth = shepp_logan_2d(n);
    let total_truth: f64 = truth.iter().sum();
    let sino = forward_project_2d(&truth, &g, n).unwrap();

    let mut act_err = Vec::new();
    for (name, kind) in [
        ("fbp_ramlak", FilterKind::RamLak),
        ("fbp_shepp_logan", FilterKind::SheppLogan),
        ("fbp_hann", FilterKind::Hann),
    ] {
        let rec = fbp2d(&sino, &g, kind).unwrap();
        let total_rec: f64 = rec.iter().sum();
        act_err.push((name, (total_rec / total_truth - 1.0).abs()));
    }
    // OSEM on consistent emission data y = A x
    let mut y = vec![0.0f64; n_angles * n_det];
    for (r, row) in a.chunks(n * n).enumerate() {
        let mut s = 0.0;
        for (k, &v) in row.iter().enumerate() {
            if v != 0.0 {
                s += v * truth[k];
            }
        }
        y[r] = s;
    }
    let osem = iterative_reconstruct(&IterativeRequest {
        n,
        geom: g,
        data: y,
        method: IterativeMethod::Osem,
        iterations: 300,
        n_subsets: 8,
        initial: Vec::new(),
    })
    .unwrap();
    act_err.push(("osem", (osem.total_activity / total_truth - 1.0).abs()));

    X1Result {
        fwhm: fwhms,
        act_err,
    }
}

// ---------------------------------------------------------------- x2

struct X2Result {
    arm_fwhm_measured: f64,
    arm_fwhm_analytic: f64,
    rel_diff: f64,
    bias_rad: f64,
}

fn rotate(v: &[f64; 3], k: &[f64; 3], ang: f64) -> [f64; 3] {
    // Rodrigues rotation of v around unit axis k by ang
    let (c, s) = (ang.cos(), ang.sin());
    let dot: f64 = v.iter().zip(k).map(|(a, b)| a * b).sum();
    let cross = [
        k[1] * v[2] - k[2] * v[1],
        k[2] * v[0] - k[0] * v[2],
        k[0] * v[1] - k[1] * v[0],
    ];
    [
        v[0] * c + cross[0] * s + k[0] * dot * (1.0 - c),
        v[1] * c + cross[1] * s + k[1] * dot * (1.0 - c),
        v[2] * c + cross[2] * s + k[2] * dot * (1.0 - c),
    ]
}

fn norm(v: &[f64; 3]) -> [f64; 3] {
    let n: f64 = v.iter().map(|x| x * x).sum::<f64>().sqrt();
    [v[0] / n, v[1] / n, v[2] / n]
}

fn run_x2() -> X2Result {
    // Frozen setup (benchmark.json input.x2_setup): 20000 events, seed
    // 0xE8_3B0, e_in ~ U(200, 800) keV, cos(theta) ~ U(-0.9, 0.9),
    // relative energy resolution f = 3% on both energies.
    let mut rng = Rng::new(0xE8_3B0);
    let f = 0.03f64;
    let mut sq_meas = 0.0f64;
    let mut sq_anal = 0.0f64;
    let mut bias_sum = 0.0f64;
    let n_events = 20000usize;
    for _ in 0..n_events {
        let e_in = 200.0 + 600.0 * rng.next_f64();
        let cos_t = -0.9 + 1.8 * rng.next_f64();
        // exact Compton formula: 1/e_out = (1 - cos)/m_e c^2 + 1/e_in
        let e_out = 1.0 / ((1.0 - cos_t) / ELECTRON_REST_ENERGY_KEV + 1.0 / e_in);
        let theta_true = compton_scatter_angle_rad(e_in, e_out).unwrap();
        // detector energy resolution: independent Gaussian smearing; smeared
        // events outside the physical Compton kinematic range (|cos(theta)| > 1,
        // i.e. e_out_m > e_in_m or below the 180-deg Compton edge) are rejected
        // by the engine's compton_scatter_angle_rad, so rejection sampling keeps
        // the 20000-event count and the physical conditional distribution
        let theta_meas = loop {
            let a = e_in * (1.0 + f * rng.next_normal(0.0, 1.0));
            let b = e_out * (1.0 + f * rng.next_normal(0.0, 1.0));
            if let Ok(th) = compton_scatter_angle_rad(a, b) {
                break th;
            }
        };
        let d = theta_meas - theta_true;
        bias_sum += d;
        sq_meas += d * d;
        // analytic per-event sigma (error propagation, see benchmark.json)
        let sin_t = theta_true.sin();
        let sig = (ELECTRON_REST_ENERGY_KEV * f / sin_t)
            * ((1.0 / (e_out * e_out) + 1.0 / (e_in * e_in)).sqrt());
        sq_anal += sig * sig;
    }
    let sigma_meas = (sq_meas / n_events as f64).sqrt();
    let sigma_anal = (sq_anal / n_events as f64).sqrt();
    X2Result {
        arm_fwhm_measured: TWO_SQRT_2LN2 * sigma_meas,
        arm_fwhm_analytic: TWO_SQRT_2LN2 * sigma_anal,
        rel_diff: (sigma_meas / sigma_anal - 1.0).abs(),
        bias_rad: bias_sum / n_events as f64,
    }
}

// ---------------------------------------------------------------- x3

fn run_x3() -> f64 {
    // Frozen setup (benchmark.json input.x3_setup): 2000 block + 2000
    // background tracks, seed 0xE8_3C0, 24^3 grid, 5 mm voxels.
    let (n, voxel_mm) = (24usize, 5.0);
    let origin = [-60.0, -60.0, -60.0];
    let lo = 8usize;
    let hi = 16usize;
    let momentum = 3000.0;
    let x0_pb = 18.21;
    let thickness_mm = (hi - lo) as f64 * voxel_mm; // 40 mm Pb
    let theta0 = highland_theta0_rad(thickness_mm, x0_pb, momentum, 1.0);

    let mut rng = Rng::new(0xE8_3C0);
    let mut tracks: Vec<MuonTrack> = Vec::with_capacity(4000);

    // block tracks: scattering vertex uniform inside the Pb cube, deflection
    // angle Gaussian with the Highland projected angle sigma
    for _ in 0..2000 {
        let pick = |rng: &mut Rng| (rng.next_f64() * (hi - lo) as f64) as usize;
        let i = (lo + pick(&mut rng)).min(hi - 1);
        let j = (lo + pick(&mut rng)).min(hi - 1);
        let k = (lo + pick(&mut rng)).min(hi - 1);
        let b = [
            origin[0] + (i as f64 + 0.5) * voxel_mm,
            origin[1] + (j as f64 + 0.5) * voxel_mm,
            origin[2] + (k as f64 + 0.5) * voxel_mm,
        ];
        let u_in = norm(&[
            rng.next_f64() - 0.5,
            rng.next_f64() - 0.5,
            rng.next_f64() - 0.5,
        ]);
        let axis = norm(&[
            rng.next_f64() - 0.5,
            rng.next_f64() - 0.5,
            rng.next_f64() - 0.5,
        ]);
        let ang = rng.next_normal(0.0, theta0);
        let u_out = rotate(&u_in, &axis, ang);
        tracks.push(MuonTrack {
            p_in: [
                b[0] - 200.0 * u_in[0],
                b[1] - 200.0 * u_in[1],
                b[2] - 200.0 * u_in[2],
            ],
            u_in,
            p_out: [
                b[0] - 200.0 * u_out[0],
                b[1] - 200.0 * u_out[1],
                b[2] - 200.0 * u_out[2],
            ],
            u_out,
        });
    }
    // background tracks: straight lines with an isotropic 10 mrad deflection
    for _ in 0..2000 {
        let u_in = norm(&[
            rng.next_f64() - 0.5,
            rng.next_f64() - 0.5,
            rng.next_f64() - 0.5,
        ]);
        let p = [
            origin[0] + 300.0 * (rng.next_f64() - 0.5),
            origin[1] + 300.0 * (rng.next_f64() - 0.5),
            origin[2] + 300.0 * (rng.next_f64() - 0.5),
        ];
        let axis = norm(&[
            rng.next_f64() - 0.5,
            rng.next_f64() - 0.5,
            rng.next_f64() - 0.5,
        ]);
        let ang = rng.next_normal(0.0, 0.01);
        let u_out = rotate(&u_in, &axis, ang);
        tracks.push(MuonTrack {
            p_in: [
                p[0] - 200.0 * u_in[0],
                p[1] - 200.0 * u_in[1],
                p[2] - 200.0 * u_in[2],
            ],
            u_in,
            p_out: [
                p[0] - 200.0 * u_out[0],
                p[1] - 200.0 * u_out[1],
                p[2] - 200.0 * u_out[2],
            ],
            u_out,
        });
    }

    let rep = muon_scattering_tomography(&MuonTomographyRequest {
        dims: [n, n, n],
        voxel_mm,
        origin_mm: origin,
        tracks,
        iterations: 20,
        blur_sigma_vox: 0.0,
        initial: Vec::new(),
    })
    .unwrap();

    let mut in_sum = 0.0f64;
    let mut in_n = 0usize;
    let mut out_sum = 0.0f64;
    let mut out_n = 0usize;
    for k in 0..n {
        for j in 0..n {
            for i in 0..n {
                let idx = k * n * n + j * n + i;
                if (lo..hi).contains(&i) && (lo..hi).contains(&j) && (lo..hi).contains(&k) {
                    in_sum += rep.density[idx];
                    in_n += 1;
                } else {
                    out_sum += rep.density[idx];
                    out_n += 1;
                }
            }
        }
    }
    in_sum / in_n as f64 / (out_sum / out_n as f64)
}

// ---------------------------------------------------------------- main

fn main() {
    let x1 = run_x1();
    let x2 = run_x2();
    let x3 = run_x3();

    let fwhm_pass = x1.fwhm.iter().all(|&(_, v)| v <= 3.0);
    let act_pass = x1.act_err.iter().all(|&(_, v)| v <= 0.03);
    let x1_pass = fwhm_pass && act_pass;
    let x2_pass = x2.rel_diff <= 0.05;
    let x3_pass = x3 >= 2.0;
    let overall = x1_pass && x2_pass && x3_pass;

    println!("x1 FWHM (bins, <= 3.0):");
    for (name, v) in &x1.fwhm {
        println!("  {name}: {v:.4}");
    }
    println!("x1 activity rel. err (<= 0.03):");
    for (name, v) in &x1.act_err {
        println!("  {name}: {:.6}", v);
    }
    println!(
        "x2 ARM FWHM measured {:.6} rad, analytic {:.6} rad, rel diff {:.6}",
        x2.arm_fwhm_measured, x2.arm_fwhm_analytic, x2.rel_diff
    );
    println!("x3 PoCA contrast ratio: {:.4}", x3);
    println!(
        "verdict: x1={} x2={} x3={} overall={}",
        if x1_pass { "PASS" } else { "FAIL" },
        if x2_pass { "PASS" } else { "FAIL" },
        if x3_pass { "PASS" } else { "FAIL" },
        if overall { "PASS" } else { "FAIL" }
    );

    let dir = repo_root().join("validation/benchmarks/x_imaging_recon");
    std::fs::create_dir_all(&dir).expect("create benchmark dir");
    let result = format!(
        r#"{{
  "schema": "detforge.benchmark.result/v1",
  "id": "x_imaging_recon",
  "generated_by": "crates/df-imaging/examples/pet_osem_phantom.rs",
  "benchmark": "validation/benchmarks/x_imaging_recon/benchmark.json",
  "x1": {{
    "fwhm_bins": [{}],
    "activity_rel_err": [{}],
    "fwhm_criterion": "<= 3.0 bins",
    "activity_criterion": "<= 0.03",
    "verdict": "{}"
  }},
  "x2": {{
    "arm_fwhm_rad_measured": {:.9},
    "arm_fwhm_rad_analytic": {:.9},
    "arm_fwhm_rel_diff": {:.9},
    "mean_bias_rad": {:.9},
    "criterion": "|measured/analytic - 1| <= 0.05",
    "verdict": "{}"
  }},
  "x3": {{
    "poca_contrast_ratio": {:.9},
    "criterion": ">= 2.0",
    "verdict": "{}"
  }},
  "verdict": "{}"
}}
"#,
        x1.fwhm
            .iter()
            .map(|(n, v)| format!(r#"{{"engine": "{n}", "fwhm_bins": {v}}}"#))
            .collect::<Vec<_>>()
            .join(",\n    "),
        x1.act_err
            .iter()
            .map(|(n, v)| format!(r#"{{"engine": "{n}", "rel_err": {v}}}"#))
            .collect::<Vec<_>>()
            .join(",\n    "),
        if x1_pass { "PASS" } else { "FAIL" },
        x2.arm_fwhm_measured,
        x2.arm_fwhm_analytic,
        x2.rel_diff,
        x2.bias_rad,
        if x2_pass { "PASS" } else { "FAIL" },
        x3,
        if x3_pass { "PASS" } else { "FAIL" },
        if overall { "PASS" } else { "FAIL" }
    );
    std::fs::write(dir.join("result.json"), result).expect("write result.json");
    println!("wrote {}", dir.join("result.json").display());
}
