//! Benchmark j (validation/benchmarks/j_line_library_ensdf): the built-in line library vs ENSDF
//! decay radiation from IAEA LiveChart (reference CSV produced by tools/extract_livechart_lines.py).

use crate::{builtin_isotopes, lookup_isotope, NUCLIDES};

struct RefLine {
    nuclide: String,
    kind: String,
    energy: f64,
    unc_e: f64,
    intensity: f64,
    unc_i: f64,
    shell: String,
}

fn load_reference() -> Vec<RefLine> {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../validation/benchmarks/j_line_library_ensdf/lines_ensdf.csv");
    let text = std::fs::read_to_string(&p).expect("lines_ensdf.csv");
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.starts_with("nuclide,"))
        .map(|l| {
            let f: Vec<&str> = l.split(',').collect();
            let num = |s: &str| s.parse::<f64>().unwrap_or(0.0);
            RefLine {
                nuclide: f[0].to_string(),
                kind: f[1].to_string(),
                energy: num(f[2]),
                unc_e: num(f[3]),
                intensity: num(f[4]),
                unc_i: num(f[5]),
                shell: f[6].to_string(),
            }
        })
        .collect()
}

/// X-ray group named by a library label, with the LiveChart shells it sums.
fn group_of(label: &str) -> Option<(&'static str, &'static [&'static str])> {
    if label.contains("Kα") {
        Some(("K-alpha", &["KA1", "KA2"]))
    } else if label.contains("Kβ") {
        Some(("K-beta", &["KB", "KpB1", "KpB2"]))
    } else if label.contains(" L X") {
        Some(("L", &["L"]))
    } else {
        None
    }
}

const GROUPS: &[(&str, &[&str])] = &[
    ("K-alpha", &["KA1", "KA2"]),
    ("K-beta", &["KB", "KpB1", "KpB2"]),
    ("L", &["L"]),
];

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn line_library_matches_ensdf() {
    let refs = load_reference();
    assert!(refs.len() > 100);
    let mut fails: Vec<String> = Vec::new();
    for iso in builtin_isotopes().iter().filter(|s| s.particle == "gamma") {
        let mine: Vec<&RefLine> = refs.iter().filter(|r| r.nuclide == iso.id).collect();
        assert!(!mine.is_empty(), "no ENSDF rows for {}", iso.id);
        let gam: Vec<&&RefLine> = mine.iter().filter(|r| r.kind == "g").collect();
        for line in iso.lines {
            let tag = format!("{} {:.3} keV '{}'", iso.id, line.energy_kev, line.label);
            if line.label.contains("X-ray") {
                // j3: X-ray group sum
                let Some((gname, shells)) = group_of(line.label) else {
                    fails.push(format!(
                        "j3 {tag}: X-ray label does not name a group (Kα, Kβ, L)"
                    ));
                    continue;
                };
                let rows: Vec<&&RefLine> = mine
                    .iter()
                    .filter(|r| r.kind == "x" && shells.contains(&r.shell.as_str()))
                    .collect();
                let sum: f64 = rows.iter().map(|r| r.intensity).sum();
                let lo = rows.iter().map(|r| r.energy).fold(f64::INFINITY, f64::min);
                let hi = rows
                    .iter()
                    .map(|r| r.energy)
                    .fold(f64::NEG_INFINITY, f64::max);
                if sum <= 0.0 || (line.intensity / sum - 1.0).abs() > 0.03 {
                    fails.push(format!(
                        "j3 {tag}: {gname} intensity {} vs ENSDF group sum {sum:.5}",
                        line.intensity
                    ));
                }
                if line.energy_kev < lo - 0.01 || line.energy_kev > hi + 0.01 {
                    fails.push(format!(
                        "j3 {tag}: energy outside {gname} span [{lo}, {hi}]"
                    ));
                }
            } else if line.label.contains("Annihilation") {
                // j4
                let ann = gam.iter().find(|r| (r.energy - 511.0).abs() < 1e-6);
                match ann {
                    Some(r) if (line.intensity / r.intensity - 1.0).abs() <= 0.005 => {}
                    Some(r) => fails.push(format!(
                        "j4 {tag}: {} vs ENSDF {}",
                        line.intensity, r.intensity
                    )),
                    None => fails.push(format!("j4 {tag}: no ENSDF annihilation entry")),
                }
            } else {
                // j1, j2: nearest gamma line
                let Some(r) = gam.iter().min_by(|a, b| {
                    (a.energy - line.energy_kev)
                        .abs()
                        .total_cmp(&(b.energy - line.energy_kev).abs())
                }) else {
                    fails.push(format!("j1 {tag}: no ENSDF gamma lines"));
                    continue;
                };
                let de = (line.energy_kev - r.energy).abs();
                if de > 0.01 + 2.0 * r.unc_e {
                    fails.push(format!("j1 {tag}: ENSDF {} ± {} keV", r.energy, r.unc_e));
                }
                let di = (line.intensity - r.intensity).abs();
                if di > (2.0 * r.unc_i).max(0.005 * r.intensity) {
                    fails.push(format!(
                        "j2 {tag}: intensity {} vs ENSDF {} ± {}",
                        line.intensity, r.intensity, r.unc_i
                    ));
                }
            }
        }
        // j5: completeness for E >= 10 keV, I >= 5 %
        for r in gam
            .iter()
            .filter(|r| r.energy >= 10.0 && r.intensity >= 0.05)
        {
            let present = iso.lines.iter().any(|l| {
                !l.label.contains("X-ray")
                    && (l.energy_kev - r.energy).abs() <= 0.01 + 2.0 * r.unc_e
            });
            if !present {
                fails.push(format!(
                    "j5 {}: missing gamma {} keV (I = {:.4})",
                    iso.id, r.energy, r.intensity
                ));
            }
        }
        for (gname, shells) in GROUPS {
            let rows: Vec<&&RefLine> = mine
                .iter()
                .filter(|r| r.kind == "x" && shells.contains(&r.shell.as_str()))
                .collect();
            let sum: f64 = rows.iter().map(|r| r.intensity).sum();
            let lo = rows.iter().map(|r| r.energy).fold(f64::INFINITY, f64::min);
            if sum >= 0.05 && lo >= 10.0 {
                let present = iso
                    .lines
                    .iter()
                    .any(|l| group_of(l.label).is_some_and(|(g, _)| g == *gname));
                if !present {
                    fails.push(format!(
                        "j5 {}: missing {gname} X-ray group (sum {sum:.4})",
                        iso.id
                    ));
                }
            }
        }
    }
    // j7: NUCLIDES resolve to library isotopes
    for n in NUCLIDES {
        if crate::nuclide_isotope_id(n)
            .and_then(lookup_isotope)
            .is_none()
        {
            fails.push(format!(
                "j7 NUCLIDES entry '{n}' does not resolve to a library isotope"
            ));
        }
    }
    for f in &fails {
        eprintln!("benchmark j: {f}");
    }
    eprintln!("benchmark j: {} failure(s)", fails.len());
    assert!(fails.is_empty(), "{} line-library failures", fails.len());
}
