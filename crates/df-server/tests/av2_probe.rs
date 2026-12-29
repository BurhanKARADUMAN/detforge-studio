//! AV.2 (B): the exact hunter request through the workbench router path used by the legacy
//! server must not panic. (`av2_bounds.rs` holds the rest of the AV.2 reproductions.)

#[test]
fn spectro_tiny_kev_per_channel_does_not_panic() {
    let body = br#"{"mode":"analyze","kev_per_channel":1e-300}"#;
    let text = std::str::from_utf8(body).unwrap();
    let (code, msg) = df_server::spectro_api::handle(text).expect_err("must be rejected");
    assert_eq!(code, 400, "{msg}");
    for needle in ["kev_per_channel", "EN:", "TR:", "keV/ch", "["] {
        assert!(msg.contains(needle), "`{needle}` missing in: {msg}");
    }
}
