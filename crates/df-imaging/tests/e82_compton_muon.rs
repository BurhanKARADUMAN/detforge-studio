//! discrimination tests:
//! - list-mode LM-MLEM Compton cone reconstruction must localise a point source,
//! - multi-angle muon scattering tomography must separate a high-Z block
//!   (PoCA vertices + Poisson EM density concentrate inside the block).

use df_imaging::{
    compton_cone_backprojection, compton_cone_lm_mlem, compton_scatter_angle_rad,
    muon_scattering_tomography, poca_vertex, ComptonConeRequest, ComptonEvent,
    MuonTomographyRequest, MuonTrack, Rng, ELECTRON_REST_ENERGY_KEV,
};

/// Rotate `v` by angle `ang` around unit axis `k` (Rodrigues).
fn rotate(v: &[f64; 3], k: &[f64; 3], ang: f64) -> [f64; 3] {
    let (c, s) = (ang.cos(), ang.sin());
    let kv = [
        k[1] * v[2] - k[2] * v[1],
        k[2] * v[0] - k[0] * v[2],
        k[0] * v[1] - k[1] * v[0],
    ];
    let kd = k[0] * v[0] + k[1] * v[1] + k[2] * v[2];
    [
        v[0] * c + kv[0] * s + k[0] * kd * (1.0 - c),
        v[1] * c + kv[1] * s + k[1] * kd * (1.0 - c),
        v[2] * c + kv[2] * s + k[2] * kd * (1.0 - c),
    ]
}

fn norm(v: &[f64; 3]) -> [f64; 3] {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    [v[0] / n, v[1] / n, v[2] / n]
}

/// Build one physically consistent list-mode Compton event whose cone passes
/// through `source`: the photon travels `source -> s`, scatters at `s` with
/// scatter angle `theta` (fixed by the energies) and is absorbed along a
/// direction making `theta` with the incident direction, so the source lies on
/// the cone surface.
fn compton_event_from_source(rng: &mut Rng, source: &[f64; 3], s: &[f64; 3]) -> ComptonEvent {
    // incident energy and scatter angle
    let e_in = 200.0 + rng.next_f64() * 600.0; // 200..800 keV
    let cos_t = -0.9 + 1.8 * rng.next_f64();
    // cos(theta) = 1 - m_e c^2 (1/e_out - 1/e_in)  =>  1/e_out = (1-cos)/m + 1/e_in
    let e_out = 1.0 / ((1.0 - cos_t) / ELECTRON_REST_ENERGY_KEV + 1.0 / e_in);
    // the incident photon travels source -> s; the scattered photon leaves s
    // at angle theta to that direction and is absorbed downstream
    let v = norm(&[s[0] - source[0], s[1] - source[1], s[2] - source[2]]);
    // random rotation axis perpendicular to v, then rotate v by theta
    let w = [v[1], v[2] + 0.37, v[0] + 0.71]; // generic non-parallel vector
    let axis = norm(&[
        v[1] * w[2] - v[2] * w[1],
        v[2] * w[0] - v[0] * w[2],
        v[0] * w[1] - v[1] * w[0],
    ]);
    let theta = compton_scatter_angle_rad(e_in, e_out).unwrap();
    let dir = rotate(&v, &axis, theta);
    let len = 10.0 + 40.0 * rng.next_f64();
    let absorber = [
        s[0] + len * dir[0],
        s[1] + len * dir[1],
        s[2] + len * dir[2],
    ];
    ComptonEvent {
        scatter: *s,
        absorber,
        e_in_kev: e_in,
        e_out_kev: e_out,
        weight: 1.0,
    }
}

/// Point-source discrimination: every cone of every event passes through the
/// true source, so the single-pass cone back-projection must concentrate there
/// (source voxel value == total list-mode weight). LM-MLEM must stay finite,
/// non-negative and non-collapsing; note that with uniform per-event weights
/// the cone ML manifold also admits near-flat solutions, so LM-MLEM from a
/// uniform init stagnates on the support — source localisation is carried by
/// the back-projection (documented in `compton_cone_lm_mlem`).
#[test]
fn compton_cone_backprojection_localises_point_source() {
    let (n, voxel_mm) = (32, 2.0);
    let origin = [0.0, 0.0, 0.0];
    // true point source at the grid centre: voxel (16, 16, 16)
    let src_vox = (n / 2, n / 2, n / 2);
    let source = [
        origin[0] + (src_vox.0 as f64 + 0.5) * voxel_mm,
        origin[1] + (src_vox.1 as f64 + 0.5) * voxel_mm,
        origin[2] + (src_vox.2 as f64 + 0.5) * voxel_mm,
    ];

    let mut rng = Rng::new(0xE8_2C0);
    let mut events: Vec<ComptonEvent> = Vec::new();
    for _ in 0..300 {
        // random scatter point inside the grid, at least 10 mm from the source
        let s = loop {
            let c = [
                rng.next_f64() * n as f64 * voxel_mm,
                rng.next_f64() * n as f64 * voxel_mm,
                rng.next_f64() * n as f64 * voxel_mm,
            ];
            let d2 = (c[0] - source[0]).powi(2)
                + (c[1] - source[1]).powi(2)
                + (c[2] - source[2]).powi(2);
            if d2.sqrt() >= 10.0 {
                break c;
            }
        };
        events.push(compton_event_from_source(&mut rng, &source, &s));
    }

    let total_weight: f64 = events.iter().map(|e| e.weight).sum();

    // 1) single-pass back-projection concentrates exactly on the source voxel
    let bp = compton_cone_backprojection(&events, &[n, n, n], voxel_mm, &origin, 0.01).unwrap();
    let src_idx = src_vox.2 * n * n + src_vox.1 * n + src_vox.0;
    assert!(
        (bp[src_idx] - total_weight).abs() < 1e-6,
        "source voxel back-projection {} != total weight {}",
        bp[src_idx],
        total_weight
    );
    let mut bbest = 0;
    let mut bbest_v = bp[0];
    for (i, &v) in bp.iter().enumerate() {
        if v > bbest_v {
            bbest_v = v;
            bbest = i;
        }
    }
    let (bi, bj, bk) = (bbest % n, (bbest / n) % n, bbest / (n * n));
    let dist = (((bi as isize - src_vox.0 as isize).pow(2)
        + (bj as isize - src_vox.1 as isize).pow(2)
        + (bk as isize - src_vox.2 as isize).pow(2)) as f64)
        .sqrt();
    assert!(
        dist <= 1.0,
        "back-projection argmax ({},{},{}) is {} voxels from the source",
        bi,
        bj,
        bk,
        dist
    );

    // 2) LM-MLEM localises the point source, stays finite/non-negative, and
    // conserves total list-mode weight.
    let req = ComptonConeRequest {
        dims: [n, n, n],
        voxel_mm,
        origin_mm: origin,
        events,
        iterations: 40,
        angular_sigma_rad: 0.05,
        initial: Vec::new(),
    };
    let rep = compton_cone_lm_mlem(&req).unwrap();
    assert_eq!(rep.image.len(), n * n * n);
    assert!(rep.image.iter().all(|v| v.is_finite() && *v >= 0.0));
    assert!(
        (rep.total_activity - total_weight).abs() < 1e-6,
        "LM-MLEM total_activity {} != total_weight {}",
        rep.total_activity,
        total_weight
    );
    assert!((rep.total_weight - total_weight).abs() < 1e-9);
    let mut mbest = 0;
    let mut mbest_v = rep.image[0];
    for (i, &v) in rep.image.iter().enumerate() {
        if v > mbest_v {
            mbest_v = v;
            mbest = i;
        }
    }
    let (mi, mj, mk) = (mbest % n, (mbest / n) % n, mbest / (n * n));
    let mdist = (((mi as isize - src_vox.0 as isize).pow(2)
        + (mj as isize - src_vox.1 as isize).pow(2)
        + (mk as isize - src_vox.2 as isize).pow(2)) as f64)
        .sqrt();
    assert!(
        mdist <= 1.0,
        "LM-MLEM argmax ({},{},{}) is {} voxels from the source",
        mi,
        mj,
        mk,
        mdist
    );
    let mean_act = rep.total_activity / (n * n * n) as f64;
    assert!(
        mbest_v > 10.0 * mean_act,
        "LM-MLEM peak {} should dominate mean activity {}",
        mbest_v,
        mean_act
    );
}

#[test]
fn compton_cone_lm_mlem_rejects_invalid_events() {
    let base = ComptonEvent {
        scatter: [0.0, 0.0, 0.0],
        absorber: [10.0, 0.0, 0.0],
        e_in_kev: 511.0,
        e_out_kev: 255.5,
        weight: 1.0,
    };
    let req = |events: Vec<ComptonEvent>| ComptonConeRequest {
        dims: [8, 8, 8],
        voxel_mm: 5.0,
        origin_mm: [0.0, 0.0, 0.0],
        events,
        iterations: 5,
        angular_sigma_rad: 0.5,
        initial: Vec::new(),
    };

    // scattered energy above incident energy (cos theta > 1)
    let mut e = base;
    e.e_out_kev = 600.0;
    assert!(compton_cone_lm_mlem(&req(vec![e])).is_err());
    // scattered energy below 180-deg Compton edge (cos theta < -1)
    let mut e = base;
    e.e_out_kev = 100.0;
    assert!(compton_cone_lm_mlem(&req(vec![e])).is_err());
    // NaN energy
    let mut e = base;
    e.e_in_kev = f64::NAN;
    assert!(compton_cone_lm_mlem(&req(vec![e])).is_err());
    // degenerate cone axis (scatter == absorber)
    let mut e = base;
    e.absorber = e.scatter;
    assert!(compton_cone_lm_mlem(&req(vec![e])).is_err());
    // empty list
    assert!(compton_cone_lm_mlem(&req(Vec::new())).is_err());

    // valid request reconstructs
    let rep = compton_cone_lm_mlem(&req(vec![base])).unwrap();
    assert_eq!(rep.image.len(), 8 * 8 * 8);
    assert!(rep.total_activity > 0.0);
}

#[test]
fn muon_scattering_tomography_separates_high_z_block() {
    let (n, voxel_mm) = (24, 5.0);
    let origin = [-60.0, -60.0, -60.0];
    // high-Z block = central voxels [8..16) on every axis -> [-20, 20] mm
    let lo = 8usize;
    let hi = 16usize;

    let mut rng = Rng::new(0xE8_2A0);
    let mut tracks: Vec<MuonTrack> = Vec::new();
    for _ in 0..400 {
        // true scattering point inside the block
        let i = lo + (rng.next_f64() * (hi - lo) as f64) as usize;
        let j = lo + (rng.next_f64() * (hi - lo) as f64) as usize;
        let k = lo + (rng.next_f64() * (hi - lo) as f64) as usize;
        let i = i.min(hi - 1);
        let j = j.min(hi - 1);
        let k = k.min(hi - 1);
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
        // outgoing ray deflected by a few degrees around a random axis
        let axis = norm(&[
            rng.next_f64() - 0.5,
            rng.next_f64() - 0.5,
            rng.next_f64() - 0.5,
        ]);
        let ang = (2.0 + 8.0 * rng.next_f64()).to_radians();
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

    let req = MuonTomographyRequest {
        dims: [n, n, n],
        voxel_mm,
        origin_mm: origin,
        tracks,
        iterations: 20,
        blur_sigma_vox: 0.0,
        initial: Vec::new(),
    };
    let rep = muon_scattering_tomography(&req).unwrap();
    assert_eq!(rep.density.len(), n * n * n);
    assert_eq!(
        rep.vertices.len(),
        400,
        "every PoCA vertex must fall in the block"
    );

    // mean EM density inside the block must dominate the outside
    let mut in_sum = 0.0;
    let mut in_n = 0usize;
    let mut out_sum = 0.0;
    let mut out_n = 0usize;
    for k in 0..n {
        for j in 0..n {
            for i in 0..n {
                let idx = k * n * n + j * n + i;
                let inside =
                    (lo..hi).contains(&i) && (lo..hi).contains(&j) && (lo..hi).contains(&k);
                if inside {
                    in_sum += rep.density[idx];
                    in_n += 1;
                } else {
                    out_sum += rep.density[idx];
                    out_n += 1;
                }
            }
        }
    }
    let in_mean = in_sum / in_n as f64;
    let out_mean = out_sum / out_n as f64;
    assert!(
        in_mean > 2.0 * out_mean,
        "block mean density {} must exceed the outside mean {} by 2x",
        in_mean,
        out_mean
    );
}

#[test]
fn poca_vertex_is_none_for_parallel_rays_and_hits_both_lines() {
    // parallel rays: no well-defined vertex
    assert!(poca_vertex(
        &[0.0, 0.0, 0.0],
        &[1.0, 0.0, 0.0],
        &[0.0, 1.0, 0.0],
        &[2.0, 0.0, 0.0],
    )
    .is_none());

    // crossing rays: vertex must lie on both lines
    let v = poca_vertex(
        &[-10.0, 0.0, 0.0],
        &[1.0, 0.0, 0.0],
        &[0.0, -10.0, 0.0],
        &[0.0, 1.0, 0.0],
    )
    .unwrap();
    assert!(v.iter().all(|c| c.abs() < 1e-9), "vertex {:?}", v);

    // NaN input must not panic
    assert!(poca_vertex(
        &[f64::NAN, 0.0, 0.0],
        &[1.0, 0.0, 0.0],
        &[0.0, 0.0, 0.0],
        &[0.0, 1.0, 0.0],
    )
    .is_none());
}
