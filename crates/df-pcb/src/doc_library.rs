//! Built-in footprint library in `detforge.pcb/v2` form, for the editor's "place from library" tool
//! and for the TIA carrier example.
//!
//! Pad geometry comes from [`FootprintLibrary::builtin`]. Silkscreen and fab outlines are derived
//! only from the package body size named by the library entry; a package without a known body size
//! gets no outline.

use crate::doc::{DocFootprint, DocFootprintGraphic};
use crate::footprint::{Footprint, FootprintLibrary};
use crate::placement::{PinOffset, Placement};
use std::collections::BTreeMap;

const SILK_WIDTH_MM: f64 = 0.12;
const FAB_WIDTH_MM: f64 = 0.10;

/// Largest distance `[mm]` between a template pin and the library pad it is taken to be.
const PIN_MATCH_TOL_MM: f64 = 0.35;

/// Nominal package body `[width, height]` in mm, as stated by the library entry's package name.
fn body_size_mm(name: &str) -> Option<[f64; 2]> {
    match name {
        "R_0402_1005Metric" => Some([1.0, 0.5]),
        "R_0603_1608Metric" => Some([1.6, 0.8]),
        "R_0805_2012Metric" => Some([2.0, 1.25]),
        "SOT-23" => Some([1.3, 2.9]),
        "SOIC-8_3.9x4.9mm_P1.27mm" => Some([3.9, 4.9]),
        "SiPM_3x3mm_SMD" => Some([3.0, 3.0]),
        _ => None,
    }
}

fn line(layer: &str, a: [f64; 2], b: [f64; 2], width: f64) -> DocFootprintGraphic {
    DocFootprintGraphic {
        kind: "line".to_string(),
        layer: layer.to_string(),
        a: Some(a),
        b: Some(b),
        center: None,
        radius: None,
        poly: Vec::new(),
        width,
        extra: BTreeMap::new(),
    }
}

/// Body outline on `F.Fab`, silkscreen lines above and below the body, and a pin 1 dot on packages
/// with more than two numbered pins.
fn outline_graphics(fp: &DocFootprint, body: [f64; 2]) -> Vec<DocFootprintGraphic> {
    let (hw, hh) = (0.5 * body[0], 0.5 * body[1]);
    let mut out = vec![DocFootprintGraphic {
        kind: "rect".to_string(),
        a: Some([-hw, -hh]),
        b: Some([hw, hh]),
        ..line("F.Fab", [0.0; 2], [0.0; 2], FAB_WIDTH_MM)
    }];

    // The silk line is shortened where it would run over a pad
    let y = hh + 0.11;
    let gap = 0.5 * SILK_WIDTH_MM + 0.15;
    let mut half = hw;
    for p in &fp.pads {
        if p.y.abs() + 0.5 * p.h + gap > y {
            half = half.min(p.x.abs() - 0.5 * p.w - gap);
        }
    }
    if half > 0.05 {
        for sy in [y, -y] {
            out.push(line("F.SilkS", [-half, sy], [half, sy], SILK_WIDTH_MM));
        }
    }

    let pin1 = fp.pads.iter().find(|p| p.num == "1");
    if let (Some(p1), true) = (pin1, fp.pads.len() > 2) {
        out.push(DocFootprintGraphic {
            kind: "circle".to_string(),
            a: None,
            b: None,
            center: Some([p1.x, p1.y + 0.5 * p1.h + 0.30]),
            radius: Some(0.06),
            ..line("F.SilkS", [0.0; 2], [0.0; 2], SILK_WIDTH_MM)
        });
    }
    out
}

/// Converts one library footprint, adding outline graphics when its body size is known.
pub fn doc_footprint_from_library(fp: &Footprint) -> DocFootprint {
    let mut doc = DocFootprint::from_footprint(fp);
    if let Some(body) = body_size_mm(&fp.name) {
        doc.graphics = outline_graphics(&doc, body);
    } else if fp.name == "PinHeader_1x02_P2.54mm" {
        doc.graphics = vec![
            DocFootprintGraphic {
                kind: "rect".to_string(),
                a: Some([-2.54, -1.27]),
                b: Some([2.54, 1.27]),
                ..line("F.Fab", [0.0; 2], [0.0; 2], FAB_WIDTH_MM)
            },
            // Silkscreen rails above and below the 1.60 mm pads (gap = 1.16 - 0.80 - 0.06 = 0.30 mm)
            line("F.SilkS", [-2.35, 1.16], [2.35, 1.16], SILK_WIDTH_MM),
            line("F.SilkS", [-2.35, -1.16], [2.35, -1.16], SILK_WIDTH_MM),
            // Pin 1 marker left of pad 1 (-1.27 - 0.80 = -2.07; dot at -2.38 -> gap = 0.31 - 0.12 = 0.19 mm)
            DocFootprintGraphic {
                kind: "circle".to_string(),
                a: None,
                b: None,
                center: Some([-2.38, 0.0]),
                radius: Some(0.06),
                ..line("F.SilkS", [0.0; 2], [0.0; 2], SILK_WIDTH_MM)
            },
        ];
    } else if fp.name == "Trimmer_3Pin_P2.54mm" {
        doc.graphics = vec![
            DocFootprintGraphic {
                kind: "rect".to_string(),
                a: Some([-3.81, -1.27]),
                b: Some([3.81, 1.27]),
                ..line("F.Fab", [0.0; 2], [0.0; 2], FAB_WIDTH_MM)
            },
            // Silkscreen rails above and below the 1.60 mm pads (gap = 1.18 - 0.80 - 0.06 = 0.32 mm)
            line("F.SilkS", [-3.65, 1.18], [3.65, 1.18], SILK_WIDTH_MM),
            line("F.SilkS", [-3.65, -1.18], [3.65, -1.18], SILK_WIDTH_MM),
            // Pin 1 marker left of pad 1 (-2.54 - 0.80 = -3.34; dot at -3.72 -> gap = 0.38 - 0.12 = 0.26 mm)
            DocFootprintGraphic {
                kind: "circle".to_string(),
                a: None,
                b: None,
                center: Some([-3.72, 0.0]),
                radius: Some(0.06),
                ..line("F.SilkS", [0.0; 2], [0.0; 2], SILK_WIDTH_MM)
            },
        ];
    } else if fp.name == "SMA_EdgeLaunch_50Ohm" {
        doc.graphics = vec![
            DocFootprintGraphic {
                kind: "rect".to_string(),
                a: Some([-2.85, -2.10]),
                b: Some([2.85, 2.10]),
                ..line("F.Fab", [0.0; 2], [0.0; 2], FAB_WIDTH_MM)
            },
            // Silkscreen rails above and below the 2.80 mm GND pad (gap = 1.88 - 1.40 - 0.06 = 0.42 mm)
            line("F.SilkS", [-2.75, 1.88], [2.75, 1.88], SILK_WIDTH_MM),
            line("F.SilkS", [-2.75, -1.88], [2.75, -1.88], SILK_WIDTH_MM),
            // Pin 1 (SIG) marker above SIG pad (y = 0.50 + 0.32 = 0.82 -> gap = 0.32 - 0.12 = 0.20 mm)
            DocFootprintGraphic {
                kind: "circle".to_string(),
                a: None,
                b: None,
                center: Some([-2.00, 0.82]),
                radius: Some(0.06),
                ..line("F.SilkS", [0.0; 2], [0.0; 2], SILK_WIDTH_MM)
            },
        ];
    }
    doc
}

/// Every built-in library footprint, keyed by its library name.
pub fn builtin_doc_footprints() -> BTreeMap<String, DocFootprint> {
    FootprintLibrary::builtin()
        .footprints
        .iter()
        .map(|(k, fp)| (k.clone(), doc_footprint_from_library(fp)))
        .collect()
}

/// Library name of a placement-template package.
fn library_name_for_package(package: &str) -> Option<&'static str> {
    match package {
        "SMD-0402" => Some("R_0402_1005Metric"),
        "SMD-0603" => Some("R_0603_1608Metric"),
        "SMD-0805" => Some("R_0805_2012Metric"),
        "SOT-23-3" => Some("SOT-23"),
        "SOIC-8" => Some("SOIC-8_3.9x4.9mm_P1.27mm"),
        "SIPM-3x3" => Some("SiPM_3x3mm_SMD"),
        "HDR-2P" => Some("PinHeader_1x02_P2.54mm"),
        "SMA-EDGE" => Some("SMA_EdgeLaunch_50Ohm"),
        _ => None,
    }
}

/// Replaces simplified template footprints by library footprints with their full pad list.
///
/// A template pin takes over the library pad with the same number, or else the nearest pad within
/// [`PIN_MATCH_TOL_MM`], and keeps its own name so nets stay valid. Pads without a template pin
/// keep their library number and carry no net. A component with an unmatched pin is left as it is.
/// Returns the footprint bodies by reference designator.
pub(crate) fn apply_library_geometry(placement: &mut Placement) -> BTreeMap<String, DocFootprint> {
    let library = builtin_doc_footprints();
    let mut bodies = BTreeMap::new();
    for comp in &mut placement.components {
        let Some(mut body) = library_name_for_package(&comp.footprint.package)
            .and_then(|name| library.get(name))
            .cloned()
        else {
            continue;
        };
        let mut names: Vec<Option<String>> = vec![None; body.pads.len()];
        let all_matched = comp.footprint.pins.iter().all(|pin| {
            let by_num = body.pads.iter().position(|p| p.num == pin.name);
            let by_pos = || {
                body.pads
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        let d = (p.x - pin.offset_mm[0]).hypot(p.y - pin.offset_mm[1]);
                        (i, d)
                    })
                    .filter(|&(_, d)| d <= PIN_MATCH_TOL_MM)
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(i, _)| i)
            };
            match by_num.or_else(by_pos) {
                Some(i) if names[i].is_none() => {
                    names[i] = Some(pin.name.clone());
                    true
                }
                _ => false,
            }
        });
        if !all_matched {
            continue;
        }
        for (pad, name) in body.pads.iter_mut().zip(names) {
            if let Some(name) = name {
                pad.num = name;
            }
        }
        if let Some(c) = &body.courtyard {
            comp.footprint.width_mm = c.max_x - c.min_x;
            comp.footprint.height_mm = c.max_y - c.min_y;
        }
        comp.footprint.package = body.name.clone();
        comp.footprint.pins = body
            .pads
            .iter()
            .map(|p| PinOffset {
                name: p.num.clone(),
                offset_mm: [p.x, p.y],
            })
            .collect();
        bodies.insert(comp.refdes.clone(), body);
    }
    bodies
}
