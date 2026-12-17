//! end-to-end tests of the `df-studio` binary (exit codes, error contract, `--set`).
//! Exit codes: 0 ok, 2 usage / invalid input, 1 other failures (see `main`).

use std::path::PathBuf;
use std::process::{Command, Output};

const EXAMPLE: &str = "examples/lyso_sipm_tia.dfproj.json";

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn studio(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_df-studio"))
        .args(args)
        .current_dir(repo())
        .output()
        .expect("df-studio runs")
}

fn json_err(o: &Output) -> serde_json::Value {
    let s = String::from_utf8_lossy(&o.stderr);
    let line = s
        .lines()
        .find(|l| l.starts_with('{'))
        .unwrap_or_else(|| panic!("no JSON on stderr: {s}"));
    serde_json::from_str(line).unwrap()
}

#[test]
fn help_and_valid_project() {
    assert_eq!(studio(&["--help"]).status.code(), Some(0));
    let o = studio(&["validate", EXAMPLE]);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(String::from_utf8_lossy(&o.stdout).starts_with("VALID:"));
    let o = studio(&["validate", EXAMPLE, "--set", "L_scint = 2*10 + 5"]);
    assert_eq!(o.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&o.stdout).contains("L_scint = 25"));
    let o = studio(&["plan", EXAMPLE, "--lod", "0", "--spice", "behavioral"]);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
}

#[test]
fn usage_errors_exit_2_with_the_error_contract() {
    for args in [
        vec!["bogus-command"],
        vec!["validate"],
        vec!["validate", EXAMPLE, "--lod", "9"],
        vec!["validate", EXAMPLE, "--set"],
        vec!["validate", EXAMPLE, "--set", "no_equals_sign"],
        vec!["validate", EXAMPLE, "--frobnicate"],
        vec!["validate", EXAMPLE, "--set", "Nope=1"],
        vec!["validate", EXAMPLE, "--set", "L_scint=1/0"],
    ] {
        let mut a = args.clone();
        a.extend(["--error-format", "json"]);
        let o = studio(&a);
        assert_eq!(
            o.status.code(),
            Some(2),
            "{args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        let b = json_err(&o);
        assert_eq!(b["ok"], false, "{args:?}");
        assert!(
            b["error"].as_str().is_some_and(|s| !s.is_empty()),
            "{args:?}"
        );
    }
    let b = json_err(&studio(&[
        "validate",
        EXAMPLE,
        "--set",
        "Nope=1",
        "--error-format",
        "json",
    ]));
    assert_eq!(b["kind"], "invalid");
    assert_eq!(b["issues"][0]["path"], "parameters.Nope");
}

#[test]
fn missing_file_is_a_failure_not_a_usage_error() {
    let o = studio(&[
        "validate",
        "does/not/exist.dfproj.json",
        "--error-format",
        "json",
    ]);
    assert_eq!(o.status.code(), Some(1));
    assert_ne!(json_err(&o)["kind"], "invalid");
}

#[test]
fn hostile_expression_is_rejected_without_crashing() {
    // 20 k characters: under the Windows command-line limit (32 767), far over the parser depth limit
    let deep = format!("L_scint={}1{}", "(".repeat(10_000), ")".repeat(10_000));
    let o = studio(&[
        "validate",
        EXAMPLE,
        "--set",
        &deep,
        "--error-format",
        "json",
    ]);
    assert_eq!(
        o.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(json_err(&o)["error"]
        .as_str()
        .unwrap()
        .contains("too deeply nested"));
}

#[test]
fn version_flag_prints_version_and_build() {
    for f in ["--version", "-V", "version"] {
        let o = studio(&[f]);
        assert!(o.status.success());
        let out = String::from_utf8_lossy(&o.stdout);
        assert!(out.contains(env!("CARGO_PKG_VERSION")), "{out}");
        assert!(out.contains("(build "), "{out}");
    }
}
