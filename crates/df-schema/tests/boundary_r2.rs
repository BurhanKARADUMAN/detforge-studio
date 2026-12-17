//! R2: hostile-input sweep for the schema layer. Seeded, no panics, errors carry a reason.
use df_core::Rng;
use df_schema::migrate::parse_project;
use df_schema::{eval_expression, expression_identifiers};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::panic::catch_unwind;

fn example() -> String {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/lyso_sipm_tia.dfproj.json");
    std::fs::read_to_string(p).expect("example present")
}

fn pick(rng: &mut Rng, n: usize) -> usize {
    (rng.next_u64() % n as u64) as usize
}

#[test]
fn expressions_never_panic_and_errors_are_nonempty() {
    let mut env: BTreeMap<String, f64> = BTreeMap::new();
    env.insert("a".into(), 2.0);
    env.insert("z".into(), 0.0);
    let mut cases: Vec<String> = [
        "",
        " ",
        "0",
        "-0",
        "1/0",
        "0/0",
        "-1/z",
        "1e999",
        "-1e999",
        "1e-999",
        "NaN",
        "inf",
        "Infinity",
        "a^1e999",
        "(",
        ")",
        "()",
        "1+",
        "*2",
        "1..2",
        "1e",
        "a b",
        "\u{0}",
        "é",
        "1,5",
        "--1",
        "+-+1",
        "a/z",
        "9e307*9e307",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    cases.push("1+".repeat(50_000) + "1");
    cases.push("(".repeat(100_000) + "1" + &")".repeat(100_000));
    cases.push("x".repeat(1_000_000));
    let mut rng = Rng::new(20261209);
    let alphabet: Vec<char> = "0123456789+-*/^().eEaz _".chars().collect();
    for _ in 0..3000 {
        let n = pick(&mut rng, 40);
        cases.push(
            (0..n)
                .map(|_| alphabet[pick(&mut rng, alphabet.len())])
                .collect(),
        );
    }
    for c in &cases {
        let c2 = c.clone();
        let e2 = env.clone();
        let joined = std::thread::Builder::new()
            .stack_size(8 << 20)
            .spawn(move || catch_unwind(|| eval_expression(&c2, &e2)))
            .unwrap()
            .join();
        let r = joined.unwrap_or_else(|_| panic!("thread died for expr len {}", c.len()));
        let r =
            r.unwrap_or_else(|_| panic!("panic for {:?}", c.chars().take(60).collect::<String>()));
        match r {
            Ok(v) => assert!(v.is_finite(), "non-finite Ok for {c:?}"),
            Err(m) => assert!(!m.is_empty()),
        }
        let _ = expression_identifiers(c);
    }
}

#[test]
fn malformed_project_text_gives_error_with_reason() {
    let deep = "[".repeat(10_000);
    for t in [
        "",
        "   ",
        "null",
        "[]",
        "{}",
        "{\"schema_version\":",
        "\u{feff}{}",
        "{\"a\":NaN}",
        &deep,
    ] {
        let r = catch_unwind(|| parse_project(t)).expect("no panic");
        let e = r.expect_err("must be rejected");
        assert!(!e.message.is_empty());
        assert!(e.path.as_deref().is_some_and(|p| !p.is_empty()), "{t:?}");
    }
}

fn leaves(v: &Value, p: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    match v {
        Value::Object(m) => {
            for (k, c) in m {
                p.push(k.clone());
                leaves(c, p, out);
                p.pop();
            }
        }
        Value::Array(a) => {
            for (i, c) in a.iter().enumerate() {
                p.push(i.to_string());
                leaves(c, p, out);
                p.pop();
            }
        }
        _ => out.push(p.clone()),
    }
}

#[test]
fn mutated_example_never_panics() {
    let base: Value = serde_json::from_str(&example()).unwrap();
    let hostile = [
        json!(0),
        json!(-1),
        json!(-1e308),
        json!(1e308),
        json!(null),
        json!([]),
        json!({}),
        json!(""),
        json!("x".repeat(200_000)),
        json!("1/0"),
        json!(true),
    ];
    let mut paths = Vec::new();
    leaves(&base, &mut Vec::new(), &mut paths);
    assert!(!paths.is_empty());
    let mut rng = Rng::new(42);
    for _ in 0..600 {
        let path = paths[pick(&mut rng, paths.len())].clone();
        let h = hostile[pick(&mut rng, hostile.len())].clone();
        let mut v = base.clone();
        let mut cur = &mut v;
        for k in &path {
            cur = match cur {
                Value::Object(m) => m.get_mut(k).unwrap(),
                Value::Array(a) => &mut a[k.parse::<usize>().unwrap()],
                _ => unreachable!(),
            };
        }
        *cur = h;
        let text = v.to_string();
        let r = catch_unwind(|| match parse_project(&text) {
            Ok((p, _)) => {
                for i in p.validate_issues().1 {
                    assert!(!i.message.is_empty());
                    assert!(i.path.as_deref().is_some_and(|s| !s.is_empty()), "{i}");
                }
            }
            Err(e) => {
                assert!(!e.message.is_empty());
                assert!(e.path.as_deref().is_some_and(|s| !s.is_empty()));
            }
        });
        assert!(r.is_ok(), "panic mutating {}", path.join("/"));
    }
}

#[test]
fn missing_top_level_field_gives_reason_not_panic() {
    let v: Value = serde_json::from_str(&example()).unwrap();
    for k in v.as_object().unwrap().keys() {
        let mut w = v.clone();
        w.as_object_mut().unwrap().remove(k);
        let r = catch_unwind(|| parse_project(&w.to_string())).expect("no panic");
        if let Err(e) = r {
            assert!(!e.message.is_empty(), "{k}");
            if e.message.contains("missing field") {
                assert_eq!(e.path.as_deref(), Some(k.as_str()), "{e}");
            }
        }
    }
    let mut w = v.clone();
    w["schema_version"] = json!("dfproj/999");
    assert!(parse_project(&w.to_string()).is_err());
}
