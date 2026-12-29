//! Tests for the `tm3_ctr_bound` example (run by default `cargo test`; unit tests inside examples
//! are not run). The example source is included as a module.
#![allow(dead_code)]

#[path = "../examples/tm3_ctr_bound.rs"]
mod ex;

use serde_json::json;

#[test]
fn infinite_nan_zero_and_trivial_bounds_are_not_informative() {
    assert!(ex::is_informative("closed_form", 123.0));
    assert!(!ex::is_informative("closed_form", f64::INFINITY));
    assert!(!ex::is_informative("closed_form", f64::NEG_INFINITY));
    assert!(!ex::is_informative("closed_form", f64::NAN));
    assert!(!ex::is_informative("closed_form", 0.0));
    assert!(!ex::is_informative("closed_form", -1.0));
    assert!(!ex::is_informative("trivial", 50.0));
}

#[test]
fn non_informative_bound_is_written_as_null() {
    assert_eq!(ex::bound_json("trivial", 0.0), json!(null));
    assert_eq!(ex::bound_json("closed_form", f64::INFINITY), json!(null));
    assert_eq!(ex::bound_json("closed_form", 0.0), json!(null));
    assert_eq!(ex::bound_json("closed_form", 12.5), json!(12.5));
}

/// A bare name ("out.json") has an empty parent: write_result must write into the cwd, not panic.
/// This is the only test in this binary that touches the cwd.
#[test]
fn write_result_handles_bare_and_nested_names() {
    let base = std::env::temp_dir().join(format!("tm3_out_{}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();
    let nested = base.join("a").join("b.json");
    ex::write_result(nested.to_str().unwrap(), "{\"n\":1}");
    assert_eq!(std::fs::read_to_string(&nested).unwrap(), "{\"n\":1}");

    std::env::set_current_dir(&base).unwrap();
    ex::write_result("out.json", "{\"bare\":1}");
    assert_eq!(
        std::fs::read_to_string(base.join("out.json")).unwrap(),
        "{\"bare\":1}"
    );
    std::env::set_current_dir(std::env::temp_dir()).unwrap();
    std::fs::remove_dir_all(&base).unwrap();
}
