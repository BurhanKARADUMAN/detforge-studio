//! `df-server` imaging API: request validation never panics, hostile bodies get a
//! structured error, and the three modes (fbp2d / osem2d / muon3d) return well-formed results.

use df_server::imaging_api::handle;

#[test]
fn hostile_bodies_are_rejected_not_panicking() {
    for bad in [
        "",
        "{",
        "null",
        r#"{"mode":"zz"}"#,
        r#"{"n":0}"#,
        r#"{"n":100000}"#,
        r#"{"n_angles":0}"#,
        r#"{"n_angles":100000}"#,
        r#"{"filter":"zz"}"#,
        r#"{"method":"zz"}"#,
        r#"{"iterations":0}"#,
        r#"{"iterations":100000}"#,
        r#"{"n_subsets":0}"#,
        r#"{"n":4}"#,
        r#"{"n_angles":1}"#,
        r#"{"mode":"osem2d","n":32,"n_angles":48,"n_subsets":7}"#,
    ] {
        let r = handle(bad);
        assert!(r.is_err(), "body {bad:?} must be rejected");
        let (code, msg) = r.unwrap_err();
        assert!((400..=499).contains(&code), "body {bad:?} -> code {code}");
        assert!(!msg.is_empty());
    }
}

#[test]
fn empty_body_gets_sane_defaults_and_runs() {
    let v = handle("{}").expect("default request must succeed");
    assert_eq!(v["mode"].as_str(), Some("osem2d"));
    let dims = v["dims"].as_array().expect("dims");
    assert_eq!(dims.len(), 2);
    let n = dims[0].as_u64().expect("n") as usize;
    assert_eq!(v["image"].as_array().expect("image").len(), n * n);
    assert!(v["metrics"]["psnr_db"].as_f64().expect("psnr").is_finite());
    assert!(v["metrics"]["ssim"].as_f64().expect("ssim").is_finite());
    let stats = &v["stats"];
    assert!(stats["min"].as_f64().expect("min") <= stats["mean"].as_f64().expect("mean"));
    assert!(stats["mean"].as_f64().expect("mean") <= stats["max"].as_f64().expect("max"));
}

#[test]
fn fbp2d_mode_returns_image_and_metrics() {
    let body = r#"{"mode":"fbp2d","n":32,"n_angles":48,"filter":"shepp_logan"}"#;
    let v = handle(body).expect("fbp2d must succeed");
    assert_eq!(v["mode"].as_str(), Some("fbp2d"));
    assert_eq!(v["dims"].as_array().expect("dims").len(), 2);
    assert!(!v["sinogram"].as_array().expect("sinogram").is_empty());
    assert!(v["metrics"]["psnr_db"].as_f64().expect("psnr").is_finite());
}

#[test]
fn osem_and_mlem_2d_modes_return_finite_metrics() {
    // PSNR vs the Shepp-Logan truth is NOT monotone in OSEM iterations (the ML solution
    // gains variance as it converges: measured 24.89 dB at 1 iter vs 23.89 dB at 40),
    // so only finiteness/plausibility is asserted here.
    for body in [
        r#"{"mode":"osem2d","n":32,"n_angles":48,"iterations":1,"n_subsets":8,"seed":7}"#,
        r#"{"mode":"osem2d","n":32,"n_angles":48,"iterations":40,"n_subsets":8,"seed":7}"#,
        r#"{"mode":"osem2d","n":32,"n_angles":48,"method":"mlem","iterations":40,"seed":7}"#,
    ] {
        let v = handle(body).unwrap_or_else(|(c, m)| panic!("{body} -> {c}: {m}"));
        let p = v["metrics"]["psnr_db"].as_f64().expect("psnr");
        let s = v["metrics"]["ssim"].as_f64().expect("ssim");
        assert!(p.is_finite() && p > 0.0, "{body} -> psnr {p}");
        assert!(s.is_finite() && s > 0.0, "{body} -> ssim {s}");
    }
}

#[test]
fn muon3d_specific_fields_are_validated() {
    for bad in [
        r#"{"mode":"muon3d","voxel_mm":0.0}"#,
        r#"{"mode":"muon3d","muon_momentum_mev_c":0.0}"#,
        r#"{"mode":"muon3d","muon_momentum_mev_c":1e7}"#,
        r#"{"mode":"muon3d","tracks":0}"#,
        r#"{"mode":"muon3d","tracks":100000}"#,
    ] {
        let r = handle(bad);
        assert!(r.is_err(), "body {bad:?} must be rejected");
        let (code, _) = r.unwrap_err();
        assert_eq!(code, 422);
    }
}

#[test]
fn muon3d_mode_returns_cube_and_vertices() {
    let body = r#"{"mode":"muon3d","n":24,"voxel_mm":5.0,"muon_momentum_mev_c":3000.0,"tracks":2000,"seed":11,"iterations":20}"#;
    let v = handle(body).expect("muon3d must succeed");
    assert_eq!(v["mode"].as_str(), Some("muon3d"));
    let dims = v["dims"].as_array().expect("dims");
    assert_eq!(dims.len(), 3);
    let n = dims[0].as_u64().expect("n") as usize;
    assert_eq!(v["density"].as_array().expect("density").len(), n * n * n);
    assert!(v["vertices"].as_u64().expect("vertices") > 0);
    assert!(
        v["metrics"]["psnr_db"].is_null(),
        "muon3d has no reference phantom: PSNR must stay null"
    );
}

#[test]
fn muon3d_n_cap_is_enforced() {
    let r = handle(r#"{"mode":"muon3d","n":256}"#);
    assert!(r.is_err(), "muon3d must reject n > 40");
    let (code, _) = r.unwrap_err();
    assert_eq!(code, 422);
}
