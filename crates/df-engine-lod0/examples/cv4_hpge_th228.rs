//! CV.4: CV1-A HPGe (GD00B / B00000B) Th-228 validation, single run against EK CV.4 of
//! validation/PRE_REGISTERED_CRITERIA_R3.md. Prints one JSON object on stdout.
//!
//!   cargo run --release -p df-engine-lod0 --example cv4_hpge_th228                -> model only, NO count column is read
//!   cargo run --release -p df-engine-lod0 --example cv4_hpge_th228 -- --with-data -> A1/A2 against the measured spectrum
//!
//! Run from the repository root. Nothing is tuned after a result: thresholds, windows and the exclusion
//! rules are the locked ones (A1 15 %, A2 25 %, window k-2..k+2, side bands k-4..k-3 / k+3..k+4,
//! relative uncertainty 20 %, background share 30 %).

use df_engine_lod0::hpge_cascade::{
    peak_window, th228_outcomes, HpgeGeometry, HpgeModel, Outcome, Spectrum,
};
use serde_json::{json, Value};
use std::fs;

const NUC: &str = "validation/r3/nuclear_data_th228.json";
const SRC: &str = "validation/data/zenodo_22799602/hades-th228-source-run.csv";
const BKG: &str = "validation/data/zenodo_22799602/hades-background-run.csv";
const T_SRC_S: f64 = 61_200.0;
const T_BKG_S: f64 = 190_800.0;
const ACTIVITY_BQ: f64 = 6_300.0;
const A1_TOL: f64 = 0.15;
const A2_TOL: f64 = 0.25;
const EVENTS_PER_OUTCOME: u64 = 50_000_000;
const SEED: u64 = 20_261_224;
const BRANCH: f64 = 0.3594;

/// (name, line energy used to find the bin, gamma yield per Th-228 decay without the Tl branch, uses the Tl branch)
const PEAKS: [(&str, f64, f64, bool); 4] = [
    ("238.6", 238.632, 0.436, false),
    ("583.2", 583.187, 0.85, true),
    ("860.6", 860.56, 0.125, true),
    ("2614.5", 2614.511, 0.9979, true),
];

struct Variant {
    name: String,
    geom: HpgeGeometry,
    branch: f64,
}

fn variants() -> Vec<Variant> {
    let c = HpgeGeometry::gd00b_centre();
    let mut v = vec![Variant {
        name: "centre".into(),
        geom: c,
        branch: BRANCH,
    }];
    for p in [1.0, 3.0] {
        v.push(Variant {
            name: format!("plate {p} mm"),
            geom: HpgeGeometry { plate_mm: p, ..c },
            branch: BRANCH,
        });
    }
    for g in [3.0, 10.0] {
        v.push(Variant {
            name: format!("gap {g} mm"),
            geom: HpgeGeometry { gap_mm: g, ..c },
            branch: BRANCH,
        });
    }
    for f in [0.89, 1.19] {
        v.push(Variant {
            name: format!("fccd {f} mm"),
            geom: HpgeGeometry { fccd_mm: f, ..c },
            branch: BRANCH,
        });
    }
    for b in [BRANCH - 0.001, BRANCH + 0.001] {
        v.push(Variant {
            name: format!("tl branch {b:.4}"),
            geom: c,
            branch: b,
        });
    }
    v
}

struct Table {
    lo: Vec<f64>,
    hi: Vec<f64>,
    cols: Vec<Vec<f64>>,
}

fn read_csv(path: &str) -> Result<Table, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    parse_csv(path, &text)
}

/// Bin edges + count columns. Rust's `f64` parser accepts "NaN" and "inf", so non-finite values,
/// negative counts and ragged rows are rejected here instead of reaching the estimator.
fn parse_csv(path: &str, text: &str) -> Result<Table, String> {
    let mut t = Table {
        lo: vec![],
        hi: vec![],
        cols: vec![],
    };
    for line in text.lines().skip(1).filter(|l| !l.trim().is_empty()) {
        let v: Vec<f64> = line
            .split(',')
            .map(|x| x.trim().parse::<f64>().map_err(|e| format!("{path}: {e}")))
            .collect::<Result<_, _>>()?;
        if v.len() < 3 || (!t.cols.is_empty() && v.len() != t.cols.len() + 2) {
            return Err(format!("{path}: wrong number of columns: {line}"));
        }
        if v.iter().any(|x| !x.is_finite()) || v[2..].iter().any(|x| *x < 0.0) {
            return Err(format!(
                "{path}: non-finite value or negative count: {line}"
            ));
        }
        if t.cols.is_empty() {
            t.cols = vec![vec![]; v.len() - 2];
        }
        t.lo.push(v[0]);
        t.hi.push(v[1]);
        for (c, x) in t.cols.iter_mut().zip(&v[2..]) {
            c.push(*x);
        }
    }
    Ok(t)
}

/// Model net area per Th-228 decay and its variance for every peak.
fn model_nets(
    spec: &Spectrum,
    lo: &[f64],
    hi: &[f64],
    scale_tl: f64,
) -> Result<Vec<(f64, f64)>, String> {
    // rebin each outcome separately so the Tl-208 branch can be rescaled without a new run
    let mut mean = vec![0.0; lo.len()];
    let mut var = vec![0.0; lo.len()];
    for r in &spec.results {
        let one = Spectrum {
            results: vec![r.clone()],
        };
        let (m, v) = one.rebin(lo, hi)?;
        let k = if r.outcome.label.starts_with("Tl-208") {
            scale_tl
        } else {
            1.0
        };
        for i in 0..lo.len() {
            mean[i] += k * m[i];
            var[i] += k * k * v[i];
        }
    }
    PEAKS
        .iter()
        .map(|p| {
            let w = peak_window(lo, hi, p.1).ok_or("window outside the spectrum")?;
            Ok(w.net(&mean, &var))
        })
        .collect()
}

fn dev(a: f64, b: f64) -> f64 {
    a / b - 1.0
}

/// Worst |deviation| against `tol`. A NaN/Inf deviation of an evaluated peak is a FAIL, never
/// skipped (`f64::max` would ignore NaN); no evaluated peak is NOT_EVALUATED.
fn verdict(devs: &[f64], tol: f64) -> Value {
    if devs.is_empty() {
        return json!({"status": "NOT_EVALUATED", "reason": "no evaluated peak"});
    }
    if devs.iter().any(|d| !d.is_finite()) {
        return json!({"status": "FAIL", "reason": "non-finite deviation of an evaluated peak", "worst_abs_dev": null, "tolerance": tol});
    }
    let worst = devs.iter().fold(0.0_f64, |m, d| m.max(d.abs()));
    json!({"status": if worst <= tol { "PASS" } else { "FAIL" }, "worst_abs_dev": worst, "tolerance": tol})
}

/// Measured net area of one peak with the locked exclusion rules already applied.
#[derive(Clone, Copy, Debug)]
struct Meas {
    net: f64,
    var: f64,
    bg_sub: f64,
    excluded: Option<&'static str>,
}

impl Meas {
    /// Locked exclusion rules. A non-finite quantity is NOT an exclusion reason: NaN compares false
    /// with every rule and -Inf would look like "net area <= 0", so such a peak stays evaluated and
    /// `judge` turns it into a FAIL.
    fn new(net: f64, var: f64, bg_sub: f64) -> Self {
        let mut m = Meas {
            net,
            var,
            bg_sub,
            excluded: None,
        };
        if m.is_valid() {
            m.excluded = if net <= 0.0 {
                Some("net area <= 0")
            } else if m.rel_unc() > 0.20 {
                Some("relative uncertainty > 20 %")
            } else if bg_sub > 0.30 * net {
                Some("background subtraction > 30 % of net")
            } else {
                None
            };
        }
        m
    }

    fn is_valid(&self) -> bool {
        self.net.is_finite() && self.var.is_finite() && self.var >= 0.0 && self.bg_sub.is_finite()
    }

    fn rel_unc(&self) -> f64 {
        self.var.sqrt() / self.net.abs().max(1e-300)
    }

    fn json(&self, peak: &str) -> Value {
        json!({"peak": peak, "net": self.net, "sigma": self.var.sqrt(), "rel_unc": self.rel_unc(), "bg_subtracted": self.bg_sub, "excluded": self.excluded})
    }
}

/// Background-subtracted net area of every peak; `f` = live-time ratio source / background.
fn analyse(lo: &[f64], hi: &[f64], s: &[f64], b: &[f64], f: f64) -> Result<Vec<Meas>, String> {
    let d: Vec<f64> = s.iter().zip(b).map(|(s, b)| s - f * b).collect();
    let v: Vec<f64> = s.iter().zip(b).map(|(s, b)| s + f * f * b).collect();
    PEAKS
        .iter()
        .map(|p| {
            let w = peak_window(lo, hi, p.1).ok_or("window outside the spectrum")?;
            let (net, var) = w.net(&d, &v);
            let bg_sub = f * w.window.iter().map(|&j| b[j]).sum::<f64>()
                + (w.window.iter().map(|&j| d[j]).sum::<f64>() - net);
            Ok(Meas::new(net, var, bg_sub))
        })
        .collect()
}

fn meas_json(meas: &[Meas]) -> Vec<Value> {
    meas.iter().zip(PEAKS).map(|(m, p)| m.json(p.0)).collect()
}

/// A1 / A2 verdicts and the per-peak rows. The deviations are judged as f64, before any JSON
/// conversion (JSON turns NaN and Inf into null).
fn judge(meas: &[Meas], nets: &[(f64, f64)]) -> (Value, Value, Vec<Value>) {
    let ok: Vec<bool> = meas.iter().map(|m| m.excluded.is_none()).collect();
    let n_ex = ok.iter().filter(|x| !**x).count();
    // an invalid measurement must not give a finite deviation (e.g. finite net, NaN uncertainty)
    let net = |i: usize| {
        if meas[i].is_valid() {
            meas[i].net
        } else {
            f64::NAN
        }
    };
    // A1 needs a positive finite reference on both sides; otherwise every ratio is undefined
    // (two negative model nets would give a plausible positive ratio)
    let ref_ok = net(0) > 0.0 && nets[0].0.is_finite() && nets[0].0 > 0.0;
    let devs: Vec<(f64, f64)> = (0..PEAKS.len())
        .map(|i| {
            let a1 = if ref_ok {
                dev(nets[i].0 / nets[0].0, net(i) / net(0))
            } else {
                f64::NAN
            };
            (a1, dev(nets[i].0 * ACTIVITY_BQ * T_SRC_S, net(i)))
        })
        .collect();
    let rows: Vec<Value> = (0..PEAKS.len())
        .map(|i| {
            json!({"peak": PEAKS[i].0, "evaluated": ok[i], "A1_dev": devs[i].0, "A2_dev": devs[i].1, "net_meas": meas[i].net, "net_model_per_decay": nets[i].0})
        })
        .collect();
    let a1 = if n_ex >= 3 || !ok[0] {
        json!({"status": "NOT_EVALUATED", "reason": if !ok[0] { "reference peak 238.6 excluded" } else { ">= 3 of 4 peaks excluded" }})
    } else {
        let d: Vec<f64> = (1..PEAKS.len())
            .filter(|&i| ok[i])
            .map(|i| devs[i].0)
            .collect();
        verdict(&d, A1_TOL)
    };
    let a2 = if n_ex >= 3 {
        json!({"status": "NOT_EVALUATED", "reason": ">= 3 of 4 peaks excluded"})
    } else {
        let d: Vec<f64> = (0..PEAKS.len())
            .filter(|&i| ok[i])
            .map(|i| devs[i].1)
            .collect();
        verdict(&d, A2_TOL)
    };
    (a1, a2, rows)
}

fn main() -> Result<(), String> {
    let with_data = std::env::args().any(|a| a == "--with-data");
    let nuc = fs::read_to_string(NUC).map_err(|e| format!("{NUC}: {e}"))?;
    let outcomes: Vec<Outcome> = th228_outcomes(&nuc, BRANCH, true)?;
    let energies: Vec<f64> = outcomes.iter().flat_map(|o| o.gammas_kev.clone()).collect();
    // data bin edges (header + edges only are needed for the model; counts are read later, if at all)
    let edges_src = fs::read_to_string(SRC).map_err(|e| format!("{SRC}: {e}"))?;
    let mut lo = vec![];
    let mut hi = vec![];
    for line in edges_src.lines().skip(1).filter(|l| !l.trim().is_empty()) {
        let mut it = line.split(',');
        lo.push(
            it.next()
                .and_then(|x| x.trim().parse::<f64>().ok())
                .ok_or("bad bin edge")?,
        );
        hi.push(
            it.next()
                .and_then(|x| x.trim().parse::<f64>().ok())
                .ok_or("bad bin edge")?,
        );
    }
    drop(edges_src);

    let mut model_rows = vec![];
    let mut centre_nets: Vec<(f64, f64)> = vec![];
    let mut centre_diag = Value::Null;
    let mut per_variant: Vec<(String, Vec<(f64, f64)>)> = vec![];
    for var in variants() {
        let model = HpgeModel::new(var.geom, &energies);
        let spec = model.run_outcomes(&outcomes, EVENTS_PER_OUTCOME, SEED);
        let nets = model_nets(&spec, &lo, &hi, var.branch / BRANCH)?;
        if var.name == "centre" {
            centre_nets = nets.clone();
            centre_diag = json!({"active_volume_fraction": var.geom.active_volume_fraction(), "events_per_outcome": EVENTS_PER_OUTCOME, "seed": SEED});
        }
        model_rows.push(json!({
            "variant": var.name,
            "net_per_decay": nets.iter().zip(PEAKS).map(|(n, p)| json!({"peak": p.0, "net": n.0, "sigma": n.1.sqrt()})).collect::<Vec<_>>(),
        }));
        per_variant.push((var.name, nets));
    }

    let mut out = json!({
        "detector": "GD00B (B00000B)",
        "model": "df_engine_lod0::hpge_cascade (event-wise cascade summing)",
        "thresholds": {"A1": A1_TOL, "A2": A2_TOL},
        "centre_diagnostics": centre_diag,
        "model_variants": model_rows,
        "status": "NOT_EVALUATED",
        "reasons": ["model-only run: count columns not read (--with-data not given)"],
    });
    if !with_data {
        println!(
            "{}",
            serde_json::to_string_pretty(&out).map_err(|e| e.to_string())?
        );
        return Ok(());
    }

    // ---- measured spectrum (first and only place the count columns are read) ----
    let src = read_csv(SRC)?;
    let bkg = read_csv(BKG)?;
    if src.lo != lo || bkg.lo != lo || bkg.hi != hi {
        return Err("source/background bin edges differ".into());
    }
    let f = T_SRC_S / T_BKG_S;
    let meas_after = analyse(&lo, &hi, &src.cols[0], &bkg.cols[0], f)?;
    let (a1, a2, rows) = judge(&meas_after, &centre_nets);
    let mut scan = vec![];
    for (name, nets) in &per_variant {
        let (s1, s2, _) = judge(&meas_after, nets);
        scan.push(json!({"variant": name, "A1": s1, "A2": s2}));
    }
    let meas_before = analyse(&lo, &hi, &src.cols[1], &bkg.cols[0], f)?;
    let (b1, b2, _) = judge(&meas_before, &centre_nets);
    let st = |v: &Value| v["status"].as_str().unwrap_or("").to_string();
    let overall = if st(&a1) == "FAIL" || st(&a2) == "FAIL" {
        "FAIL"
    } else if st(&a1) == "PASS" && st(&a2) == "PASS" {
        "PASS"
    } else {
        "NOT_EVALUATED"
    };
    out["status"] = json!(overall);
    out["reasons"] = json!([]);
    out["A1"] = a1;
    out["A2"] = a2;
    out["peaks_centre"] = json!(rows);
    out["measured_after_qc"] = json!(meas_json(&meas_after));
    out["scan_verdicts"] = json!(scan);
    out["sensitivity_before_qc"] = json!({"A1": b1, "A2": b2, "measured": meas_json(&meas_before)});
    println!(
        "{}",
        serde_json::to_string_pretty(&out).map_err(|e| e.to_string())?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nan_or_inf_deviation_fails_not_passes() {
        assert_eq!(verdict(&[0.01, f64::NAN], 0.1)["status"], "FAIL");
        assert_eq!(verdict(&[f64::INFINITY], 0.1)["status"], "FAIL");
        assert_eq!(verdict(&[f64::NAN, f64::NAN], 0.1)["status"], "FAIL");
        // zero reference: dev() yields non-finite, which must not become PASS
        assert_eq!(verdict(&[dev(1.0, 0.0)], 0.1)["status"], "FAIL");
        assert_eq!(verdict(&[dev(0.0, 0.0)], 0.1)["status"], "FAIL");
    }

    #[test]
    fn finite_deviations_judged_by_tolerance() {
        assert_eq!(verdict(&[0.05, -0.08], 0.1)["status"], "PASS");
        assert_eq!(verdict(&[0.05, -0.15], 0.1)["status"], "FAIL");
        assert_eq!(verdict(&[], 0.1)["status"], "NOT_EVALUATED");
    }

    const MODEL: [(f64, f64); 4] = [(4e-3, 0.0), (3e-3, 0.0), (2e-3, 0.0), (1e-3, 0.0)];

    /// Measurement that agrees exactly with `MODEL`.
    fn matching() -> Vec<Meas> {
        MODEL
            .iter()
            .map(|m| {
                let n = m.0 * ACTIVITY_BQ * T_SRC_S;
                Meas::new(n, n, 0.0)
            })
            .collect()
    }

    #[test]
    fn matching_model_passes() {
        let (a1, a2, _) = judge(&matching(), &MODEL);
        assert_eq!(a1["status"], "PASS");
        assert_eq!(a2["status"], "PASS");
    }

    #[test]
    fn unusable_model_reference_fails() {
        for r in [0.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut nets = MODEL;
            nets[0].0 = r;
            let (a1, a2, _) = judge(&matching(), &nets);
            assert_eq!(a1["status"], "FAIL", "reference {r}");
            assert_eq!(a2["status"], "FAIL", "reference {r}");
        }
        // all model nets negative: the ratios alone would agree with the data exactly
        let (a1, a2, _) = judge(&matching(), &MODEL.map(|m| (-m.0, m.1)));
        assert_eq!(a1["status"], "FAIL");
        assert_eq!(a2["status"], "FAIL");
    }

    #[test]
    fn non_finite_model_peak_fails() {
        for x in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut nets = MODEL;
            nets[2].0 = x;
            let (a1, a2, _) = judge(&matching(), &nets);
            assert_eq!(a1["status"], "FAIL", "{x}");
            assert_eq!(a2["status"], "FAIL", "{x}");
        }
    }

    #[test]
    fn non_finite_measurement_is_not_excluded_and_fails() {
        for i in [0, 1] {
            let n = matching()[i].net;
            for bad in [
                Meas::new(f64::NAN, n, 0.0),
                Meas::new(f64::INFINITY, n, 0.0),
                Meas::new(f64::NEG_INFINITY, n, 0.0),
                // net equal to the model, but unusable uncertainty / background share
                Meas::new(n, f64::NAN, 0.0),
                Meas::new(n, -1.0, 0.0),
                Meas::new(n, n, f64::NAN),
            ] {
                assert!(bad.excluded.is_none(), "{bad:?}");
                let mut meas = matching();
                meas[i] = bad;
                let (a1, a2, _) = judge(&meas, &MODEL);
                assert_eq!(a1["status"], "FAIL", "peak {i} {bad:?}");
                assert_eq!(a2["status"], "FAIL", "peak {i} {bad:?}");
            }
        }
    }

    #[test]
    fn locked_exclusion_rules_are_unchanged() {
        assert_eq!(Meas::new(0.0, 1.0, 0.0).excluded, Some("net area <= 0"));
        assert_eq!(
            Meas::new(100.0, 21.0 * 21.0, 0.0).excluded,
            Some("relative uncertainty > 20 %")
        );
        assert_eq!(
            Meas::new(100.0, 1.0, 31.0).excluded,
            Some("background subtraction > 30 % of net")
        );
        assert_eq!(Meas::new(100.0, 19.0 * 19.0, 29.0).excluded, None);
    }

    #[test]
    fn analyse_keeps_a_nan_bin_visible() {
        let lo: Vec<f64> = (0..400).map(|i| 8.0 * i as f64).collect();
        let hi: Vec<f64> = lo.iter().map(|x| x + 8.0).collect();
        let mut s = vec![10.0; 400];
        for p in PEAKS {
            s[(p.1 / 8.0) as usize] += 1e6;
        }
        let b = vec![1.0; 400];
        let good = analyse(&lo, &hi, &s, &b, 0.5).unwrap();
        for m in &good {
            assert!(m.excluded.is_none() && (m.net - 1e6).abs() < 1e-3, "{m:?}");
        }
        s[(PEAKS[1].1 / 8.0) as usize] = f64::NAN;
        let bad = analyse(&lo, &hi, &s, &b, 0.5).unwrap();
        assert!(!bad[1].is_valid() && bad[1].excluded.is_none());
    }

    #[test]
    fn csv_rejects_values_that_would_poison_the_estimator() {
        let ok = parse_csv("t", "lo,hi,n\n0,8,5\n8,16,7\n").unwrap();
        assert_eq!(ok.cols, vec![vec![5.0, 7.0]]);
        for bad in ["0,8,NaN", "0,8,inf", "0,NaN,5", "0,8,-1", "0,8", "0"] {
            assert!(
                parse_csv("t", &format!("lo,hi,n\n{bad}\n")).is_err(),
                "{bad}"
            );
        }
        assert!(parse_csv("t", "lo,hi,n\n0,8,5\n8,16,7,9\n").is_err());
    }

    /// The recorded single run (results_r3.json; no new model run, no raw data needed) keeps its
    /// exclusions, deviations and verdicts.
    #[test]
    fn recorded_run_is_reproduced() {
        let all: Value =
            serde_json::from_str(include_str!("../../../validation/r3/results_r3.json")).unwrap();
        let results = all["results"].as_array().unwrap();
        let rec = results.iter().find(|r| r["id"] == "CV1-A").unwrap();
        let num = |v: &Value| v.as_f64().unwrap();
        let load = |v: &Value| -> Vec<Meas> {
            let rows = v.as_array().unwrap();
            rows.iter()
                .map(|m| {
                    let got = Meas::new(
                        num(&m["net"]),
                        num(&m["sigma"]).powi(2),
                        num(&m["bg_subtracted"]),
                    );
                    assert_eq!(json!(got.excluded), m["excluded"]);
                    got
                })
                .collect()
        };
        let nets: Vec<(f64, f64)> = rec["model_variants"][0]["net_per_decay"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| (num(&n["net"]), 0.0))
            .collect();
        let (a1, a2, rows) = judge(&load(&rec["measured_after_qc"]), &nets);
        assert_eq!(a1, rec["A1"]);
        assert_eq!(a2["status"], rec["A2"]["status"]);
        for (row, old) in rows.iter().zip(rec["peaks_centre"].as_array().unwrap()) {
            assert_eq!(row["evaluated"], old["evaluated"]);
            for k in ["A1_dev", "A2_dev"] {
                assert!((num(&row[k]) - num(&old[k])).abs() < 1e-9, "{k}: {row}");
            }
        }
        let before = &rec["sensitivity_before_qc"];
        let (b1, b2, _) = judge(&load(&before["measured"]), &nets);
        assert_eq!(b1, before["A1"]);
        assert_eq!(b2, before["A2"]);
    }
}
