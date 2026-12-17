//! Muon-telescope counter-run analysis (`muon_kalibrasyon_v1`): dark rates per threshold,
//! accidental coincidences, empty-vs-target coincidence comparison.
//!
//! Input is the table produced by [`crate::import::counter_runs_csv`] (the schema validator), so a
//! real measurement CSV needs no code change. Nothing is invented: a group with no runs is reported
//! as `None` ("ÖLÇÜLMEDİ" in the rendered report). The synthetic generator is explicitly labelled and
//! only exists to test the pipeline end to end.

use crate::measurement::Table;
use serde::Serialize;
use std::collections::BTreeMap;

/// Rate with Poisson uncertainty from pooled counts.
#[derive(Debug, Clone, Serialize)]
pub struct Rate {
    pub counts: f64,
    pub live_s: f64,
    pub rate_hz: f64,
    pub sigma_hz: f64,
}

impl Rate {
    fn new(counts: f64, live_s: f64) -> Self {
        Rate {
            counts,
            live_s,
            rate_hz: counts / live_s,
            sigma_hz: counts.max(1.0).sqrt() / live_s,
        }
    }
}

/// Dark singles per threshold pair.
#[derive(Debug, Clone, Serialize)]
pub struct DarkRow {
    pub threshold1_mv: f64,
    pub threshold2_mv: f64,
    pub runs: usize,
    pub single1: Rate,
    pub single2: Rate,
}

/// Empty-vs-target comparison for one setting (threshold, window, delay).
#[derive(Debug, Clone, Serialize)]
pub struct ContrastRow {
    pub threshold1_mv: f64,
    pub threshold2_mv: f64,
    pub window_half_ns: f64,
    pub delay_ns: f64,
    /// `None` = no run of that mode (not measured).
    pub empty: Option<Rate>,
    pub target: Option<Rate>,
    /// Expected accidental rate 2·τ·R1·R2 from the pooled singles of the same mode.
    pub accidental_empty_hz: Option<f64>,
    pub accidental_target_hz: Option<f64>,
    /// (target − empty) / (empty), with sigma; `None` unless both modes were measured.
    pub relative_change: Option<f64>,
    pub relative_change_sigma: Option<f64>,
}

/// Measured vs expected accidentals for delayed-coincidence runs (delay ≠ 0).
#[derive(Debug, Clone, Serialize)]
pub struct AccidentalRow {
    pub mode: String,
    pub delay_ns: f64,
    pub window_half_ns: f64,
    pub measured: Rate,
    pub expected_hz: f64,
    /// (measured − expected) / sigma.
    pub pull: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct MuonReport {
    pub synthetic: bool,
    pub n_runs: usize,
    pub dark: Vec<DarkRow>,
    pub contrast: Vec<ContrastRow>,
    pub accidentals: Vec<AccidentalRow>,
    pub notes: Vec<String>,
}

const MODES: [&str; 3] = ["dark", "empty", "target"];

#[derive(Default, Clone, Copy)]
struct Acc {
    runs: usize,
    dur: f64,
    s1: f64,
    s2: f64,
    cc: f64,
}

fn key(v: f64) -> String {
    format!("{v}")
}

/// Analyses a validated counter-run table.
pub fn analyze(t: &Table, synthetic: bool) -> Result<MuonReport, String> {
    let col = |n: &str| t.column(n).ok_or_else(|| format!("missing column {n}"));
    let (mode, th1, th2, win, del) = (
        col("mode_code")?,
        col("threshold1_mv")?,
        col("threshold2_mv")?,
        col("window_half_ns")?,
        col("delay_ns")?,
    );
    let (dur, s1, s2, cc) = (
        col("duration_s")?,
        col("single1_count")?,
        col("single2_count")?,
        col("coinc_count")?,
    );
    if mode.is_empty() {
        return Err("no runs".into());
    }
    // (mode, th1, th2, window, delay) → pooled counts.
    type Group = (usize, String, String, String, String);
    let mut groups: BTreeMap<Group, (Acc, [f64; 4])> = BTreeMap::new();
    for i in 0..mode.len() {
        let g = (
            mode[i] as usize,
            key(th1[i]),
            key(th2[i]),
            key(win[i]),
            key(del[i]),
        );
        let e = groups
            .entry(g)
            .or_insert((Acc::default(), [th1[i], th2[i], win[i], del[i]]));
        e.0.runs += 1;
        e.0.dur += dur[i];
        e.0.s1 += s1[i];
        e.0.s2 += s2[i];
        e.0.cc += cc[i];
    }

    let mut dark = Vec::new();
    let mut accidentals = Vec::new();
    // Dark singles pooled per threshold pair (window/delay irrelevant for singles).
    let mut dark_pool: BTreeMap<(String, String), (Acc, f64, f64)> = BTreeMap::new();
    for ((m, a, b, _, _), (acc, p)) in &groups {
        if *m == 0 {
            let e = dark_pool
                .entry((a.clone(), b.clone()))
                .or_insert((Acc::default(), p[0], p[1]));
            e.0.runs += acc.runs;
            e.0.dur += acc.dur;
            e.0.s1 += acc.s1;
            e.0.s2 += acc.s2;
        }
    }
    for (acc, a, b) in dark_pool.values() {
        dark.push(DarkRow {
            threshold1_mv: *a,
            threshold2_mv: *b,
            runs: acc.runs,
            single1: Rate::new(acc.s1, acc.dur),
            single2: Rate::new(acc.s2, acc.dur),
        });
    }
    for ((m, _, _, _, _), (acc, p)) in &groups {
        if p[3] != 0.0 {
            let tau_s = p[2] * 1e-9;
            let expected = 2.0 * tau_s * (acc.s1 / acc.dur) * (acc.s2 / acc.dur);
            let measured = Rate::new(acc.cc, acc.dur);
            accidentals.push(AccidentalRow {
                mode: MODES[*m].to_string(),
                delay_ns: p[3],
                window_half_ns: p[2],
                pull: (measured.rate_hz - expected) / measured.sigma_hz,
                measured,
                expected_hz: expected,
            });
        }
    }

    // Empty vs target at delay 0.
    let mut settings: BTreeMap<(String, String, String, String), [f64; 4]> = BTreeMap::new();
    for ((_, a, b, w, d), (_, p)) in &groups {
        if p[3] == 0.0 {
            settings.insert((a.clone(), b.clone(), w.clone(), d.clone()), *p);
        }
    }
    let mut contrast = Vec::new();
    for ((a, b, w, d), p) in &settings {
        let pick = |m: usize| groups.get(&(m, a.clone(), b.clone(), w.clone(), d.clone()));
        let (e, g) = (pick(1), pick(2));
        let acc_hz = |x: &Acc| 2.0 * p[2] * 1e-9 * (x.s1 / x.dur) * (x.s2 / x.dur);
        let er = e.map(|(x, _)| Rate::new(x.cc, x.dur));
        let tr = g.map(|(x, _)| Rate::new(x.cc, x.dur));
        let (rel, rel_s) = match (&er, &tr) {
            (Some(e), Some(t)) if e.rate_hz > 0.0 => {
                let r = t.rate_hz / e.rate_hz;
                let s = r
                    * ((t.sigma_hz / t.rate_hz.max(1e-300)).powi(2)
                        + (e.sigma_hz / e.rate_hz).powi(2))
                    .sqrt();
                (Some(r - 1.0), Some(s))
            }
            _ => (None, None),
        };
        if er.is_none() && tr.is_none() {
            continue; // dark-only setting
        }
        contrast.push(ContrastRow {
            threshold1_mv: p[0],
            threshold2_mv: p[1],
            window_half_ns: p[2],
            delay_ns: p[3],
            accidental_empty_hz: e.map(|(x, _)| acc_hz(x)),
            accidental_target_hz: g.map(|(x, _)| acc_hz(x)),
            empty: er,
            target: tr,
            relative_change: rel,
            relative_change_sigma: rel_s,
        });
    }

    let mut notes = Vec::new();
    if dark.is_empty() {
        notes.push("no dark runs: dark rate ÖLÇÜLMEDİ".into());
    }
    if contrast.iter().all(|c| c.relative_change.is_none()) {
        notes.push("no empty+target pair at one setting: contrast ÖLÇÜLMEDİ".into());
    }
    if accidentals.is_empty() {
        notes.push(
            "no delayed-coincidence runs (delay_ns ≠ 0): measured accidentals ÖLÇÜLMEDİ".into(),
        );
    }
    Ok(MuonReport {
        synthetic,
        n_runs: mode.len(),
        dark,
        contrast,
        accidentals,
        notes,
    })
}

fn opt(r: &Option<Rate>) -> String {
    r.as_ref().map_or("ÖLÇÜLMEDİ".into(), |r| {
        format!("{:.4} ± {:.4} Hz (N={})", r.rate_hz, r.sigma_hz, r.counts)
    })
}

/// Markdown report. Synthetic input gets an unmistakable banner.
pub fn render_markdown(r: &MuonReport) -> String {
    let mut s = String::from("# Müon sayaç kalibrasyon raporu\n\n");
    if r.synthetic {
        s.push_str("> **SENTETİK VERİ — gerçek ölçüm değildir. Yalnız hattı sınamak için.**\n\n");
    }
    s.push_str(&format!(
        "Koşu sayısı: {}\n\n## Karanlık sayım (eşik başına)\n\n",
        r.n_runs
    ));
    if r.dark.is_empty() {
        s.push_str("ÖLÇÜLMEDİ\n");
    }
    for d in &r.dark {
        s.push_str(&format!(
            "- eşik {} / {} mV ({} koşu): PMT1 {}; PMT2 {}\n",
            d.threshold1_mv,
            d.threshold2_mv,
            d.runs,
            opt(&Some(d.single1.clone())),
            opt(&Some(d.single2.clone()))
        ));
    }
    s.push_str("\n## Boş vs hedef koinsidans (doğrulama, fit değil)\n\n");
    if r.contrast.is_empty() {
        s.push_str("ÖLÇÜLMEDİ\n");
    }
    for c in &r.contrast {
        s.push_str(&format!(
            "- eşik {} / {} mV, pencere ±{} ns: boş {}; hedef {}; ",
            c.threshold1_mv,
            c.threshold2_mv,
            c.window_half_ns,
            opt(&c.empty),
            opt(&c.target)
        ));
        match (c.relative_change, c.relative_change_sigma) {
            (Some(x), Some(sg)) => s.push_str(&format!(
                "bağıl değişim {:+.3} ± {:.3} ({:.1}σ)\n",
                x,
                sg,
                x.abs() / sg
            )),
            _ => s.push_str("bağıl değişim ÖLÇÜLMEDİ\n"),
        }
    }
    s.push_str("\n## Tesadüfi koinsidans (gecikmeli koşular)\n\n");
    if r.accidentals.is_empty() {
        s.push_str("ÖLÇÜLMEDİ\n");
    }
    for a in &r.accidentals {
        s.push_str(&format!(
            "- {} gecikme {} ns: ölçülen {:.5} Hz, beklenen 2τR1R2 = {:.5} Hz, pull {:+.2}\n",
            a.mode, a.delay_ns, a.measured.rate_hz, a.expected_hz, a.pull
        ));
    }
    for n in &r.notes {
        s.push_str(&format!("\nNot: {n}\n"));
    }
    s
}

/// Readiness audit of a muon counter-run dataset (`muon_kalibrasyon_v1`).
#[derive(Debug, Clone, Serialize)]
pub struct MuonDatasetStatus {
    pub dataset_id: String,
    pub dataset_number: u32,
    pub files_frozen: usize,
    pub gate_usable_for_fit: bool,
    pub gate_reasons: Vec<String>,
    /// `"awaiting_data"` when `files` is empty, `"ready_for_fit"` when gate passes, else `"excluded"`.
    pub status: String,
    pub fit_performed: bool,
}

/// Checks whether a muon calibration dataset has frozen measurement files and passes the gate.
pub fn audit_muon_dataset(ds: &crate::Dataset) -> MuonDatasetStatus {
    let gate = ds.gate();
    let status = if ds.files.is_empty() {
        "awaiting_data"
    } else if gate.usable_for_fit {
        "ready_for_fit"
    } else {
        "excluded"
    }
    .to_string();
    MuonDatasetStatus {
        dataset_id: ds.id.clone(),
        dataset_number: ds.number,
        files_frozen: ds.files.len(),
        gate_usable_for_fit: gate.usable_for_fit,
        gate_reasons: gate.reasons,
        status,
        fit_performed: false,
    }
}

/// Deterministic SYNTHETIC counter log (header of the real schema). True rates are chosen here
/// and returned in the doc of the test; never use as a measurement.
pub fn synthetic_log(seed: u64) -> String {
    let mut st = seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    let mut uni = move || {
        st = st
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((st >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    };
    let mut pois = move |mean: f64| {
        let z = (-2.0 * uni().ln()).sqrt() * (2.0 * std::f64::consts::PI * uni()).cos();
        (mean + mean.sqrt() * z).round().max(0.0)
    };
    let mut out = crate::import::COUNTER_HEADER.join(",");
    out.push('\n');
    // (mode, delay_ns, true R1, R2, coinc) with 20 mV thresholds, ±10 ns window, 3600 s runs.
    let plan = [
        ("dark", 0, 2.0, 3.0, 0.0),
        ("empty", 0, 40.0, 45.0, 0.50),
        ("target", 0, 40.0, 45.0, 0.45),
        ("empty", 100, 40.0, 45.0, 2.0 * 10e-9 * 40.0 * 45.0),
    ];
    let mut id = 0;
    for (mode, delay, r1, r2, rc) in plan {
        for _ in 0..3 {
            id += 1;
            let dur = 3600.0;
            let (a, b) = (pois(r1 * dur), pois(r2 * dur));
            let c = pois(rc * dur).min(a.min(b));
            out.push_str(&format!(
                "S{id},2026-01-01T00:00:00+00:00,{mode},none,SYNTHETIC,20,20,10,{delay},{dur},{a},{b},{c},21.0,synthetic\n"
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::{counter_runs_csv, import_file};
    use crate::measurement::Measurement;

    #[test]
    fn synthetic_end_to_end_recovers_truth() {
        // Through the same file importer a real measurements.csv would use.
        let dir = std::env::temp_dir().join(format!("df_muon_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("measurements.csv");
        std::fs::write(&path, synthetic_log(7)).unwrap();
        let ms = import_file(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let Measurement::Table(t) = &ms[0] else {
            panic!()
        };
        let r = analyze(t, true).unwrap();
        assert_eq!(r.n_runs, 12);
        let d = &r.dark[0];
        assert!((d.single1.rate_hz - 2.0).abs() < 5.0 * d.single1.sigma_hz);
        assert!((d.single2.rate_hz - 3.0).abs() < 5.0 * d.single2.sigma_hz);
        let c = &r.contrast[0];
        let rel = c.relative_change.unwrap();
        // truth: 0.45 / 0.50 − 1 = −0.10
        assert!(
            (rel + 0.10).abs() < 5.0 * c.relative_change_sigma.unwrap(),
            "{rel}"
        );
        let a = &r.accidentals[0];
        assert!(a.pull.abs() < 5.0, "pull {}", a.pull);
        let md = render_markdown(&r);
        assert!(md.contains("SENTETİK VERİ"));
        assert!(!md.contains("ÖLÇÜLMEDİ\n\n## "), "{md}");
    }

    #[test]
    fn missing_groups_are_reported_not_invented() {
        let head = crate::import::COUNTER_HEADER.join(",");
        let log = format!(
            "{head}\nD1,2026-01-01T00:00:00+00:00,dark,none,g,20,20,10,0,300,600,900,3,21.5,x\n"
        );
        let t = counter_runs_csv(&log, "m").unwrap();
        let r = analyze(&t, false).unwrap();
        assert_eq!(r.dark.len(), 1);
        assert!(r.contrast.is_empty() && r.accidentals.is_empty());
        let md = render_markdown(&r);
        assert!(!md.contains("SENTETİK"));
        assert!(md.contains("ÖLÇÜLMEDİ"));
        // empty log still refused by the validator
        assert!(counter_runs_csv(&head, "m").is_err());
    }

    #[test]
    #[ignore = "requires local validation/calibration datasets excluded from public release"]
    fn c6_muon_kalibrasyon_v1_awaits_real_data_and_blocks_fit() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let lib = crate::load_library(&root.join("calibration/datasets")).unwrap();
        let ds = crate::find(&lib, "muon_kalibrasyon_v1").unwrap();
        assert_eq!(ds.number, 13);
        assert!(ds.files.is_empty(), "no real measurements.csv frozen yet");

        let st = audit_muon_dataset(ds);
        assert_eq!(st.status, "awaiting_data");
        assert!(!st.gate_usable_for_fit);
        assert!(!st.fit_performed);
        assert!(crate::FitInput::admit(ds).is_err());

        // Empty (header-only) and whitespace-only CSV inputs are refused without panicking.
        let head = crate::import::COUNTER_HEADER.join(",");
        assert!(counter_runs_csv(&head, "measurements.csv").is_err());
        assert!(counter_runs_csv("", "measurements.csv").is_err());

        // calibration_report.json records the muon dataset honestly as awaiting_data with fit_performed = false.
        let rep_txt =
            std::fs::read_to_string(root.join("calibration/calibration_report.json")).unwrap();
        let rep: serde_json::Value = serde_json::from_str(&rep_txt).unwrap();
        let entry = rep["results"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| {
                e["dataset"]
                    .as_str()
                    .is_some_and(|s| s.contains("muon_kalibrasyon_v1"))
            })
            .expect("muon_kalibrasyon_v1 entry in calibration_report.json");
        assert_eq!(entry["status"], "awaiting_data");
        assert_eq!(entry["fit_performed"], false);
        assert_eq!(entry["files_frozen"], 0);
    }
}
