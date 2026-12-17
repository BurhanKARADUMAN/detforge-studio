//! Q2: seeded hostile-input sweep for the CSV / xlsx / NPES importers. No panics allowed.
use df_calib::import::{counter_runs_csv, csv_table, npes_json, npes_preview, xlsx_table};
use df_core::Rng;
use std::panic::catch_unwind;

const SEED: u64 = 0x5132;
const N: usize = 400;

fn rand_text(rng: &mut Rng, alphabet: &[&str], max_tokens: usize) -> String {
    let n = (rng.next_u64() % max_tokens as u64) as usize;
    (0..n)
        .map(|_| alphabet[(rng.next_u64() % alphabet.len() as u64) as usize])
        .collect()
}

fn text_alphabet() -> Vec<&'static str> {
    vec![
        "1",
        "2.5",
        "-3e9",
        "NaN",
        "inf",
        "-inf",
        "1e999",
        ",",
        ";",
        "\t",
        "\n",
        "\r\n",
        " ",
        "\"",
        "time",
        "ns",
        "V",
        "# c\n",
        "µ",
        "é",
        "\u{0}",
        "{",
        "}",
        "[",
        "]",
        ":",
        "null",
        "true",
        "\"x\"",
        "\"channels\"",
        "\"counts\"",
        "\"data\"",
        "0x",
        "--",
        "..",
        "9999999999999999999",
    ]
}

fn no_panic<F: FnOnce() + std::panic::UnwindSafe>(what: &str, i: usize, f: F) {
    assert!(catch_unwind(f).is_ok(), "{what} panicked on case {i}");
}

#[test]
fn csv_and_counter_runs_never_panic() {
    let mut rng = Rng::new(SEED);
    let alpha = text_alphabet();
    for i in 0..N {
        let t = rand_text(&mut rng, &alpha, 200);
        let t2 = t.clone();
        no_panic("csv_table", i, move || {
            if let Err(e) = csv_table(&t2, "f") {
                assert!(!e.is_empty());
            }
        });
        no_panic("counter_runs_csv", i, move || {
            let _ = counter_runs_csv(&t, "f");
        });
    }
}

#[test]
fn npes_never_panics() {
    let mut rng = Rng::new(SEED + 1);
    let alpha = text_alphabet();
    for i in 0..N {
        let t = rand_text(&mut rng, &alpha, 120);
        let t2 = t.clone();
        no_panic("npes_json", i, move || {
            let _ = npes_json(&t2, "f");
        });
        no_panic("npes_preview", i, move || {
            let _ = npes_preview(&t);
        });
    }
    for t in [
        "",
        "{}",
        "[]",
        "null",
        "{\"spectrum\":null}",
        "{\"channels\":[1e999,-1]}",
    ] {
        let _ = npes_json(t, "f");
        let _ = npes_preview(t);
    }
}

#[test]
fn xlsx_garbage_never_panics() {
    let mut rng = Rng::new(SEED + 2);
    for i in 0..N {
        let n = (rng.next_u64() % 400) as usize;
        let mut b: Vec<u8> = (0..n).map(|_| rng.next_u64() as u8).collect();
        // Half the cases start like a real zip to reach deeper parsing.
        if i % 2 == 0 {
            let mut p = b"PK\x03\x04".to_vec();
            p.append(&mut b);
            b = p;
        }
        no_panic("xlsx_table", i, move || {
            let _ = xlsx_table(&b, None, "f");
            let _ = xlsx_table(&b, Some("Sheet1"), "f");
        });
    }
    assert!(xlsx_table(&[], None, "f").is_err());
}
