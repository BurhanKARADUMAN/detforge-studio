//! behaviour of the parameter-expression evaluator (grammar, precedence, error paths) and
//! its robustness against hostile input (the expressions come from project files and `--set`).

use crate::expr::{eval_expression, expression_identifiers};
use std::collections::BTreeMap;

fn ev(s: &str) -> Result<f64, String> {
    let env: BTreeMap<String, f64> = [("a".to_string(), 2.0), ("b_1".to_string(), 3.0)].into();
    eval_expression(s, &env)
}

#[test]
fn precedence_associativity_and_literals() {
    assert_eq!(ev("1 + 2 * 3").unwrap(), 7.0);
    assert_eq!(ev("(1 + 2) * 3").unwrap(), 9.0);
    assert_eq!(ev("8 / 4 / 2").unwrap(), 1.0); // left-associative
    assert_eq!(ev("10 - 4 - 3").unwrap(), 3.0);
    assert_eq!(ev("2 ^ 3 ^ 2").unwrap(), 512.0); // right-associative
    assert_eq!(ev("a * b_1 + 1").unwrap(), 7.0);
    assert_eq!(ev("1.5e3").unwrap(), 1500.0);
    assert_eq!(ev("2.5E-1").unwrap(), 0.25);
    assert_eq!(ev(".5").unwrap(), 0.5);
    assert_eq!(ev("  +a  ").unwrap(), 2.0);
    assert_eq!(ev("--a").unwrap(), 2.0);
    // unary minus binds tighter than '^' (documented current behaviour, unlike the maths convention)
    assert_eq!(ev("-2 ^ 2").unwrap(), 4.0);
    assert_eq!(ev("-(2 ^ 2)").unwrap(), -4.0);
}

#[test]
fn error_paths_are_errors_not_panics() {
    let cases = [
        ("", "Unexpected end"),
        ("1 +", "Unexpected end"),
        ("(1 + 2", "Unclosed parenthesis"),
        ("1 + 2)", "trailing token"),
        ("1 / 0", "Division by zero"),
        ("a / (b_1 - 3)", "Division by zero"),
        ("1.2.3", "Invalid numeric literal"),
        ("x + 1", "Unknown parameter 'x'"),
        ("1 # 2", "trailing token"),
        ("$", "Unexpected character"),
        ("10 ^ 400", "non-finite"),
        ("(-8) ^ 0.5", "non-finite"),
        ("1 2", "trailing token"),
    ];
    for (input, want) in cases {
        let e = ev(input).expect_err(input);
        assert!(e.contains(want), "{input:?}: {e}");
    }
}

#[test]
fn deep_nesting_is_rejected_without_stack_overflow() {
    // Each of these would recurse once per character; a project file or `--set` value must not be
    // able to overflow the stack of the server thread.
    let n = 200_000;
    for s in [
        format!("{}1{}", "(".repeat(n), ")".repeat(n)),
        format!("{}1", "-".repeat(n)),
        format!("2{}", "^2".repeat(n)),
    ] {
        let e = ev(&s).expect_err("deep nesting");
        assert!(e.contains("too deeply nested"), "{e}");
    }
    // moderate nesting still works
    assert_eq!(
        ev(&format!("{}1{}", "(".repeat(50), ")".repeat(50))).unwrap(),
        1.0
    );
}

#[test]
fn identifiers_are_listed_once_in_order() {
    assert_eq!(
        expression_identifiers("b_1 * a + b_1 - 1e3 + c2"),
        vec!["b_1", "a", "c2"]
    );
    assert!(expression_identifiers("1.5e-3 * 2").is_empty());
}
