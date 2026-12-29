//! Footprint parsing wrapper and symbol <-> footprint consistency check.

use crate::error::{PartsError, Result};
use crate::sexpr::{self, Node};
use crate::symbol::ResolvedSymbol;
use df_pcb::footprint::{parse_kicad_mod, Footprint, PadKind};
use serde::Serialize;
use std::collections::BTreeSet;

pub struct ParsedFootprint {
    pub fp: Footprint,
    /// Any graphic item on F.CrtYd / B.CrtYd exists in the source (rect, line, poly, circle, arc).
    pub courtyard_graphics: bool,
    /// Polygon (`custom`) pads that were analysed as their bounding box (the stored text keeps the polygon).
    pub custom_pads_as_bbox: usize,
}

pub fn parse_footprint(text: &str) -> Result<ParsedFootprint> {
    let (analysis_text, custom_pads_as_bbox) = crate::easyeda_conv::bbox_custom_pads(text);
    let fp = parse_kicad_mod(&analysis_text).map_err(|errs| {
        PartsError::Upstream(format!(
            "kicad_mod çözülemedi: {}",
            errs.iter()
                .take(5)
                .map(|e| format!("{} {}", e.path.clone().unwrap_or_default(), e.message))
                .collect::<Vec<_>>()
                .join("; ")
        ))
    })?;
    let root = sexpr::parse(text).map_err(|e| PartsError::Upstream(format!("kicad_mod: {e}")))?;
    Ok(ParsedFootprint {
        fp,
        courtyard_graphics: has_courtyard(&root),
        custom_pads_as_bbox,
    })
}

fn has_courtyard(n: &Node) -> bool {
    let Some(items) = n.list() else { return false };
    if matches!(
        n.head(),
        Some("fp_line" | "fp_rect" | "fp_poly" | "fp_circle" | "fp_arc")
    ) {
        if let Some(l) = n.child("layer").and_then(|l| l.get(1)).and_then(Node::atom) {
            if l.ends_with(".CrtYd") {
                return true;
            }
        }
    }
    items.iter().any(has_courtyard)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Issue {
    /// `hata` | `uyari` | `bilgi`
    pub severity: &'static str,
    pub code: &'static str,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Consistency {
    /// No `hata` level issue.
    pub ok: bool,
    pub symbol_present: bool,
    pub footprint_present: bool,
    pub pin_count: usize,
    /// Distinct electrical pad numbers (thermal and mechanical excluded).
    pub pad_count: usize,
    /// Symbol pins without a footprint pad.
    pub missing_pads: Vec<String>,
    /// Footprint pads without a symbol pin.
    pub extra_pads: Vec<String>,
    pub thermal_pads: Vec<String>,
    pub mechanical_pads: usize,
    pub issues: Vec<Issue>,
}

fn is_thermal_name(n: &str) -> bool {
    matches!(n.to_ascii_uppercase().as_str(), "EP" | "TAB" | "PAD" | "0")
}

fn issue(severity: &'static str, code: &'static str, message: String) -> Issue {
    Issue {
        severity,
        code,
        message,
    }
}

pub fn check(symbol: Option<&ResolvedSymbol>, fp: Option<&ParsedFootprint>) -> Consistency {
    let mut issues = Vec::new();
    let mut missing = Vec::new();
    let mut extra = Vec::new();
    let mut thermal = Vec::new();
    let mut mech = 0usize;
    let mut elec: BTreeSet<String> = BTreeSet::new();
    let sym_nums: BTreeSet<String> = symbol
        .map(|s| s.pins.iter().map(|p| p.number.clone()).collect())
        .unwrap_or_default();

    match symbol {
        None => issues.push(issue(
            "bilgi",
            "sembol_yok",
            "sembol kaynakta yok: pin/pad karşılaştırması yapılamadı".into(),
        )),
        Some(s) => {
            if s.pins.is_empty() {
                issues.push(issue(
                    "hata",
                    "pin_yok",
                    format!("sembol {} hiç pin içermiyor (kaynakta yok)", s.name),
                ));
            }
            if s.pins.iter().any(|p| p.number.trim().is_empty()) {
                issues.push(issue(
                    "hata",
                    "pin_numarasi_bos",
                    "numarasız sembol pini var".into(),
                ));
            }
        }
    }

    match fp {
        None => issues.push(issue(
            "bilgi",
            "kilif_yok",
            "kılıf kaynakta yok: pad denetimi yapılamadı".into(),
        )),
        Some(pf) => {
            let f = &pf.fp;
            let mut thermal_set = BTreeSet::new();
            for (i, p) in f.pads.iter().enumerate() {
                let n = p.number.trim();
                if p.kind == PadKind::NpThruHole || n.is_empty() {
                    mech += 1;
                } else if is_thermal_name(n) && !sym_nums.contains(n) {
                    thermal_set.insert(n.to_string());
                } else {
                    elec.insert(n.to_string());
                }
                if !(p.size_mm[0] > 0.0 && p.size_mm[1] > 0.0) {
                    issues.push(issue(
                        "hata",
                        "pad_olcusu",
                        format!("pad[{i}] ({n}) ölçüsü > 0 değil: {:?}", p.size_mm),
                    ));
                }
                if p.size_mm[0] > 100.0
                    || p.size_mm[1] > 100.0
                    || p.position_mm[0].abs() > 500.0
                    || p.position_mm[1].abs() > 500.0
                {
                    issues.push(issue(
                        "uyari",
                        "birim_suphesi",
                        format!(
                            "pad[{i}] ({n}) ölçüsü mm için şüpheli büyük (birim mm olmayabilir)"
                        ),
                    ));
                }
                if let Some(d) = p.drill_mm {
                    let min_dim = p.size_mm[0].min(p.size_mm[1]);
                    if p.kind == PadKind::ThruHole && d >= min_dim {
                        issues.push(issue(
                            "hata",
                            "delik_pad",
                            format!("pad[{i}] ({n}) deliği ({d} mm) pad ölçüsünden ({min_dim} mm) küçük değil"),
                        ));
                    }
                }
            }
            thermal = thermal_set.into_iter().collect();
            if !pf.courtyard_graphics {
                issues.push(issue(
                    "hata",
                    "courtyard_yok",
                    "kılıfta F.CrtYd/B.CrtYd çizimi yok".into(),
                ));
            }
        }
    }

    if symbol.is_some() && fp.is_some() {
        missing = sym_nums.difference(&elec).cloned().collect();
        // a thermal-named symbol pin matched by a thermal pad is not "missing"
        missing.retain(|n| !thermal.contains(n));
        extra = elec.difference(&sym_nums).cloned().collect();
        if !missing.is_empty() {
            issues.push(issue(
                "hata",
                "pin_padsiz",
                format!("padi olmayan sembol pinleri: {}", missing.join(", ")),
            ));
        }
        if !extra.is_empty() {
            issues.push(issue(
                "hata",
                "pad_pinsiz",
                format!(
                    "sembolde karşılığı olmayan pad numaraları: {}",
                    extra.join(", ")
                ),
            ));
        }
        if !thermal.is_empty() {
            issues.push(issue(
                "bilgi",
                "isil_pad",
                format!("ısıl pad (pin eşleşmesi dışı): {}", thermal.join(", ")),
            ));
        }
    }

    let ok = !issues.iter().any(|i| i.severity == "hata");
    Consistency {
        ok,
        symbol_present: symbol.is_some(),
        footprint_present: fp.is_some(),
        pin_count: symbol.map_or(0, |s| s.pins.len()),
        pad_count: elec.len(),
        missing_pads: missing,
        extra_pads: extra,
        thermal_pads: thermal,
        mechanical_pads: mech,
        issues,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::symbol::SymbolLib;

    /// Hand-written synthetic 5-pad footprint (not copied from any library).
    pub fn fp5(extra: &str, crtyd: bool) -> String {
        let mut s = String::from("(footprint \"FP5\" (layer \"F.Cu\") (descr \"synthetic five pad\") (tags \"synthetic\")\n");
        for (n, x, y) in [
            ("1", -1.0, 0.95),
            ("2", 0.0, 0.95),
            ("3", 1.0, 0.95),
            ("4", 1.0, -0.95),
            ("5", -1.0, -0.95),
        ] {
            s.push_str(&format!(
                "  (pad \"{n}\" smd roundrect (at {x} {y}) (size 0.6 1.0) (layers \"F.Cu\" \"F.Paste\" \"F.Mask\") (roundrect_rratio 0.25))\n"
            ));
        }
        if crtyd {
            s.push_str("  (fp_rect (start -1.8 -1.5) (end 1.8 1.5) (stroke (width 0.05) (type solid)) (fill none) (layer \"F.CrtYd\"))\n");
        }
        s.push_str(extra);
        s.push_str(")\n");
        s
    }

    fn sym() -> ResolvedSymbol {
        SymbolLib::parse(crate::symbol::tests_lib())
            .unwrap()
            .resolve("BASE")
            .unwrap()
    }

    fn sym_n(n: usize) -> ResolvedSymbol {
        let mut r = sym();
        r.pins = (1..=n)
            .map(|i| crate::symbol::SymbolPin {
                number: i.to_string(),
                name: format!("P{i}"),
                electrical: "passive".into(),
                hidden: false,
            })
            .collect();
        r
    }

    #[test]
    fn matching_pins_and_pads_pass() {
        let f = parse_footprint(&fp5("", true)).unwrap();
        let c = check(Some(&sym_n(5)), Some(&f));
        assert!(c.ok, "{:?}", c.issues);
        assert_eq!(c.pad_count, 5);
        assert!(c.missing_pads.is_empty() && c.extra_pads.is_empty());
    }

    #[test]
    fn missing_and_extra_are_listed() {
        let f = parse_footprint(&fp5("", true)).unwrap();
        let c = check(Some(&sym_n(3)), Some(&f));
        assert!(!c.ok);
        assert_eq!(c.extra_pads, ["4", "5"]);
        let c = check(Some(&sym_n(7)), Some(&f));
        assert!(!c.ok);
        assert_eq!(c.missing_pads, ["6", "7"]);
    }

    #[test]
    fn thermal_and_mechanical_are_separate() {
        let extra = "(pad \"EP\" smd rect (at 0 0) (size 1.0 1.0) (layers \"F.Cu\"))\n(pad \"\" np_thru_hole circle (at 3 0) (size 1.0 1.0) (drill 1.0) (layers \"*.Cu\"))\n";
        let f = parse_footprint(&fp5(extra, true)).unwrap();
        let c = check(Some(&sym_n(5)), Some(&f));
        assert!(c.ok, "{:?}", c.issues);
        assert_eq!(c.thermal_pads, ["EP"]);
        assert_eq!(c.mechanical_pads, 1);
        assert_eq!(c.pad_count, 5);
    }

    #[test]
    fn missing_courtyard_is_an_error() {
        let f = parse_footprint(&fp5("", false)).unwrap();
        let c = check(Some(&sym_n(5)), Some(&f));
        assert!(!c.ok);
        assert!(c.issues.iter().any(|i| i.code == "courtyard_yok"));
    }

    #[test]
    fn zero_size_pad_and_oversized_drill_rejected() {
        let bad = "(footprint \"X\" (pad \"1\" smd rect (at 0 0) (size 0 1) (layers \"F.Cu\")))";
        assert!(parse_footprint(bad).is_err());
        let bad = "(footprint \"X\" (pad \"1\" thru_hole circle (at 0 0) (size 1 1) (drill 1.2) (layers \"*.Cu\")))";
        assert!(parse_footprint(bad).is_err());
    }

    #[test]
    fn symbol_only_and_footprint_only_are_not_mismatches() {
        let c = check(Some(&sym_n(2)), None);
        assert!(c.ok && !c.footprint_present);
        let f = parse_footprint(&fp5("", true)).unwrap();
        let c = check(None, Some(&f));
        assert!(c.ok && !c.symbol_present);
    }
}
