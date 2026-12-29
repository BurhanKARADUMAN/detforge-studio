//! PCB footprint library (`0402`, `0603`, `0805`, `SOT-23`, `SOIC-8`, `SiPM` single & `N×M` pad
//! arrays) and KiCad `.kicad_mod` S-expression importer/exporter.
//!
//! Supports both legacy KiCad 5 `(module <name> ...)` and modern KiCad 6/7/8
//! `(footprint "<name>" ...)` files, converts any [`Footprint`] into [`ComponentFootprint`] for
//! placement, routing, DRC, and parasitic extraction, and
//! validates all geometric inputs with structured [`DfError`] diagnostics (never panicking).

use crate::placement::{ComponentFootprint, PinOffset};
use df_core::DfError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// Schema version tag for standalone `.dffp.json` footprint library files.
pub const PCB_FOOTPRINT_SCHEMA_VERSION: &str = "detforge.studio.pcb-footprint/v1";

/// Copper/mechanical pad mounting type matching KiCad `.kicad_mod` pad types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PadKind {
    #[default]
    Smd,
    ThruHole,
    NpThruHole,
}

impl PadKind {
    pub fn as_kicad_str(self) -> &'static str {
        match self {
            Self::Smd => "smd",
            Self::ThruHole => "thru_hole",
            Self::NpThruHole => "np_thru_hole",
        }
    }

    pub fn from_kicad_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "smd" => Some(Self::Smd),
            "thru_hole" => Some(Self::ThruHole),
            "np_thru_hole" => Some(Self::NpThruHole),
            _ => None,
        }
    }
}

/// Pad aperture shape matching KiCad `.kicad_mod` primitives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PadShape {
    #[default]
    Rect,
    RoundRect,
    Circle,
    Oval,
}

impl PadShape {
    pub fn as_kicad_str(self) -> &'static str {
        match self {
            Self::Rect => "rect",
            Self::RoundRect => "roundrect",
            Self::Circle => "circle",
            Self::Oval => "oval",
        }
    }

    pub fn from_kicad_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "rect" => Some(Self::Rect),
            "roundrect" => Some(Self::RoundRect),
            "circle" => Some(Self::Circle),
            "oval" => Some(Self::Oval),
            _ => None,
        }
    }
}

/// One electrical or mechanical pad inside a PCB [`Footprint`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FootprintPad {
    /// Pin / pad identifier (e.g. `"1"`, `"2"`, `"A"`, `"K"`, or `""` for NPTH).
    pub number: String,
    pub kind: PadKind,
    pub shape: PadShape,
    /// Pad center `[x, y]` in footprint-local coordinates `[mm]`.
    pub position_mm: [f64; 2],
    /// Pad rotation `[deg]` counter-clockwise (default `0.0`).
    #[serde(default)]
    pub rotation_deg: f64,
    /// Pad width & height `[w, h]` `[mm]` (both `> 0`).
    pub size_mm: [f64; 2],
    /// Drill diameter `[mm]` (`Some(d > 0)` for `ThruHole` / `NpThruHole`, `None` for `Smd`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drill_mm: Option<f64>,
    /// Corner radius ratio `(0.0..=0.5)` for `PadShape::RoundRect`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roundrect_ratio: Option<f64>,
    /// KiCad layer names (e.g. `["F.Cu", "F.Paste", "F.Mask"]` or `["*.Cu", "*.Mask"]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<String>,
}

/// Axis-aligned bounding rectangle `[min_x, min_y, max_x, max_y]` in footprint-local `[mm]`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FootprintBounds {
    pub min_x_mm: f64,
    pub min_y_mm: f64,
    pub max_x_mm: f64,
    pub max_y_mm: f64,
}

impl FootprintBounds {
    pub fn width_mm(self) -> f64 {
        (self.max_x_mm - self.min_x_mm).max(0.0)
    }

    pub fn height_mm(self) -> f64 {
        (self.max_y_mm - self.min_y_mm).max(0.0)
    }
}

/// Complete PCB footprint definition with pads, courtyard bounds, and KiCad metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Footprint {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default = "default_top_layer")]
    pub layer: String,
    #[serde(default)]
    pub pads: Vec<FootprintPad>,
    /// Explicit courtyard rectangle (`F.CrtYd`); if `None`, derived from pad extents + `0.25 mm` margin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub courtyard: Option<FootprintBounds>,
}

fn default_top_layer() -> String {
    "F.Cu".to_string()
}

impl Footprint {
    /// Validates geometry and returns structured field errors without panicking.
    pub fn issues(&self) -> Vec<DfError> {
        let mut out = Vec::new();
        if self.name.trim().is_empty() {
            out.push(DfError::invalid("footprint.name", "must not be empty"));
        }
        if self.pads.is_empty() {
            out.push(DfError::invalid(
                "footprint.pads",
                "must contain at least one pad",
            ));
        }
        for (idx, p) in self.pads.iter().enumerate() {
            let base = format!("footprint.pads[{idx}]");
            if !p.position_mm[0].is_finite() || !p.position_mm[1].is_finite() {
                out.push(DfError::invalid(
                    format!("{base}.position_mm"),
                    "pad position must be finite",
                ));
            }
            if !p.rotation_deg.is_finite() {
                out.push(DfError::invalid(
                    format!("{base}.rotation_deg"),
                    "pad rotation must be finite",
                ));
            }
            if !p.size_mm[0].is_finite()
                || !p.size_mm[1].is_finite()
                || p.size_mm[0] <= 0.0
                || p.size_mm[1] <= 0.0
            {
                out.push(DfError::invalid(
                    format!("{base}.size_mm"),
                    format!("pad size must be finite and > 0 mm (got {:?})", p.size_mm),
                ));
            }
            match p.kind {
                PadKind::Smd => {
                    if let Some(d) = p.drill_mm {
                        if !d.is_finite() || d < 0.0 {
                            out.push(DfError::invalid(
                                format!("{base}.drill_mm"),
                                "SMD pad drill must be None or >= 0",
                            ));
                        }
                    }
                }
                PadKind::ThruHole | PadKind::NpThruHole => match p.drill_mm {
                    Some(d) if d.is_finite() && d > 0.0 => {
                        let min_dim = p.size_mm[0].min(p.size_mm[1]);
                        if p.kind == PadKind::ThruHole && d >= min_dim + 1e-9 {
                            out.push(DfError::invalid(
                                format!("{base}.drill_mm"),
                                format!(
                                    "thru_hole drill ({d} mm) must be smaller than pad size ({min_dim} mm)"
                                ),
                            ));
                        }
                    }
                    _ => {
                        out.push(DfError::invalid(
                            format!("{base}.drill_mm"),
                            "thru_hole / np_thru_hole pad requires finite drill_mm > 0",
                        ));
                    }
                },
            }
            if let Some(rr) = p.roundrect_ratio {
                if !rr.is_finite() || !(0.0..=0.5).contains(&rr) {
                    out.push(DfError::invalid(
                        format!("{base}.roundrect_ratio"),
                        format!("must be in [0.0, 0.5] (got {rr})"),
                    ));
                }
            }
        }
        if let Some(c) = self.courtyard {
            if !c.min_x_mm.is_finite()
                || !c.min_y_mm.is_finite()
                || !c.max_x_mm.is_finite()
                || !c.max_y_mm.is_finite()
                || c.max_x_mm <= c.min_x_mm
                || c.max_y_mm <= c.min_y_mm
            {
                out.push(DfError::invalid(
                    "footprint.courtyard",
                    "courtyard must have finite min < max on both X and Y",
                ));
            }
        }
        out
    }

    /// Returns the explicit courtyard bounds, or derives one from pad extents + `0.25 mm` margin.
    pub fn effective_courtyard(&self) -> FootprintBounds {
        if let Some(c) = self.courtyard {
            return c;
        }
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for p in &self.pads {
            let rad = p.rotation_deg.to_radians();
            let (s, c) = rad.sin_cos();
            let hw = 0.5 * p.size_mm[0];
            let hh = 0.5 * p.size_mm[1];
            let ex = hw * c.abs() + hh * s.abs();
            let ey = hw * s.abs() + hh * c.abs();
            min_x = min_x.min(p.position_mm[0] - ex);
            max_x = max_x.max(p.position_mm[0] + ex);
            min_y = min_y.min(p.position_mm[1] - ey);
            max_y = max_y.max(p.position_mm[1] + ey);
        }
        if !min_x.is_finite() {
            return FootprintBounds {
                min_x_mm: -0.5,
                min_y_mm: -0.5,
                max_x_mm: 0.5,
                max_y_mm: 0.5,
            };
        }
        const MARGIN_MM: f64 = 0.25;
        FootprintBounds {
            min_x_mm: min_x - MARGIN_MM,
            min_y_mm: min_y - MARGIN_MM,
            max_x_mm: max_x + MARGIN_MM,
            max_y_mm: max_y + MARGIN_MM,
        }
    }

    /// Converts this footprint into a [`ComponentFootprint`] for placement, routing
    ///, and DRC. Note: KiCad Y-down coordinates are mapped to board Y-up by
    /// keeping pad centers centered relative to the courtyard center.
    pub fn to_component_footprint(&self) -> ComponentFootprint {
        let cy = self.effective_courtyard();
        let cx = 0.5 * (cy.min_x_mm + cy.max_x_mm);
        let cy_mid = 0.5 * (cy.min_y_mm + cy.max_y_mm);
        let mut pins = Vec::new();
        for p in &self.pads {
            if p.kind == PadKind::NpThruHole || p.number.trim().is_empty() {
                continue;
            }
            pins.push(PinOffset {
                name: p.number.clone(),
                offset_mm: [p.position_mm[0] - cx, p.position_mm[1] - cy_mid],
            });
        }
        ComponentFootprint {
            package: self.name.clone(),
            width_mm: cy.width_mm().max(0.5),
            height_mm: cy.height_mm().max(0.5),
            pins,
        }
    }
}

/// Versioned `.dffp.json` footprint library envelope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FootprintLibrary {
    pub schema_version: String,
    pub footprints: BTreeMap<String, Footprint>,
}

impl FootprintLibrary {
    /// Returns the built-in standard footprint library (`0402`, `0603`, `0805`, `SOT-23`,
    /// `SOIC-8`, `SiPM_3x3mm`, `SiPM_Array_2x2`, `SiPM_Array_4x4`, `PinHeader_1x02_P2.54mm`,
    /// `Trimmer_3Pin_P2.54mm`, `SMA_EdgeLaunch_50Ohm`).
    pub fn builtin() -> Self {
        let mut footprints = BTreeMap::new();
        for fp in [
            lib_smd_0402(),
            lib_smd_0603(),
            lib_smd_0805(),
            lib_sot23_3(),
            lib_soic8(),
            lib_sipm_3mm(),
            lib_hdr_2p(),
            lib_trimmer_3p(),
            lib_sma_edge(),
            sipm_array_footprint("SiPM_Array_2x2", 2, 2, 3.20, 0.90, 0.90)
                .expect("valid built-in 2x2 SiPM array"),
            sipm_array_footprint("SiPM_Array_4x4", 4, 4, 3.20, 0.90, 0.90)
                .expect("valid built-in 4x4 SiPM array"),
        ] {
            footprints.insert(fp.name.clone(), fp);
        }
        Self {
            schema_version: PCB_FOOTPRINT_SCHEMA_VERSION.to_string(),
            footprints,
        }
    }

    /// Case-insensitive lookup by footprint name.
    pub fn get(&self, name: &str) -> Option<&Footprint> {
        if let Some(fp) = self.footprints.get(name) {
            return Some(fp);
        }
        let needle = name.trim();
        self.footprints
            .values()
            .find(|fp| fp.name.eq_ignore_ascii_case(needle))
    }

    /// Inserts a validated footprint into the library.
    pub fn insert(&mut self, fp: Footprint) -> Result<(), Vec<DfError>> {
        let issues = fp.issues();
        if !issues.is_empty() {
            return Err(issues);
        }
        self.footprints.insert(fp.name.clone(), fp);
        Ok(())
    }

    /// Parses a KiCad `.kicad_mod` string, validates it, and inserts it into the library.
    pub fn import_kicad_mod(&mut self, src: &str) -> Result<String, Vec<DfError>> {
        let fp = parse_kicad_mod(src)?;
        let name = fp.name.clone();
        self.insert(fp)?;
        Ok(name)
    }
}

fn smd_layers() -> Vec<String> {
    vec![
        "F.Cu".to_string(),
        "F.Paste".to_string(),
        "F.Mask".to_string(),
    ]
}

fn smd_pad(number: &str, x: f64, y: f64, w: f64, h: f64) -> FootprintPad {
    FootprintPad {
        number: number.to_string(),
        kind: PadKind::Smd,
        shape: PadShape::RoundRect,
        position_mm: [x, y],
        rotation_deg: 0.0,
        size_mm: [w, h],
        drill_mm: None,
        roundrect_ratio: Some(0.25),
        layers: smd_layers(),
    }
}

/// IPC-7351 SMD 0402 (1005 metric) 2-pad footprint.
pub fn lib_smd_0402() -> Footprint {
    Footprint {
        name: "R_0402_1005Metric".to_string(),
        description: "IPC-7351 SMD 0402 (1.0 x 0.5 mm body)".to_string(),
        tags: vec!["0402".to_string(), "smd".to_string(), "passive".to_string()],
        layer: "F.Cu".to_string(),
        pads: vec![
            smd_pad("1", -0.48, 0.0, 0.56, 0.62),
            smd_pad("2", 0.48, 0.0, 0.56, 0.62),
        ],
        courtyard: Some(FootprintBounds {
            min_x_mm: -0.91,
            min_y_mm: -0.46,
            max_x_mm: 0.91,
            max_y_mm: 0.46,
        }),
    }
}

/// IPC-7351 SMD 0603 (1608 metric) 2-pad footprint.
pub fn lib_smd_0603() -> Footprint {
    Footprint {
        name: "R_0603_1608Metric".to_string(),
        description: "IPC-7351 SMD 0603 (1.6 x 0.8 mm body)".to_string(),
        tags: vec!["0603".to_string(), "smd".to_string(), "passive".to_string()],
        layer: "F.Cu".to_string(),
        pads: vec![
            smd_pad("1", -0.825, 0.0, 0.80, 0.95),
            smd_pad("2", 0.825, 0.0, 0.80, 0.95),
        ],
        courtyard: Some(FootprintBounds {
            min_x_mm: -1.48,
            min_y_mm: -0.73,
            max_x_mm: 1.48,
            max_y_mm: 0.73,
        }),
    }
}

/// IPC-7351 SMD 0805 (2012 metric) 2-pad footprint.
pub fn lib_smd_0805() -> Footprint {
    Footprint {
        name: "R_0805_2012Metric".to_string(),
        description: "IPC-7351 SMD 0805 (2.0 x 1.25 mm body)".to_string(),
        tags: vec!["0805".to_string(), "smd".to_string(), "passive".to_string()],
        layer: "F.Cu".to_string(),
        pads: vec![
            smd_pad("1", -0.95, 0.0, 1.00, 1.45),
            smd_pad("2", 0.95, 0.0, 1.00, 1.45),
        ],
        courtyard: Some(FootprintBounds {
            min_x_mm: -1.70,
            min_y_mm: -0.98,
            max_x_mm: 1.70,
            max_y_mm: 0.98,
        }),
    }
}

/// JEDEC TO-236AB / SOT-23 3-pin SMD footprint.
pub fn lib_sot23_3() -> Footprint {
    Footprint {
        name: "SOT-23".to_string(),
        description: "JEDEC TO-236AB SOT-23 3-pin transistor/diode package".to_string(),
        tags: vec!["sot-23".to_string(), "smd".to_string(), "3-pin".to_string()],
        layer: "F.Cu".to_string(),
        pads: vec![
            smd_pad("1", -0.93, -0.95, 1.00, 0.60),
            smd_pad("2", -0.93, 0.95, 1.00, 0.60),
            smd_pad("3", 0.93, 0.0, 1.00, 0.60),
        ],
        courtyard: Some(FootprintBounds {
            min_x_mm: -1.70,
            min_y_mm: -1.75,
            max_x_mm: 1.70,
            max_y_mm: 1.75,
        }),
    }
}

/// JEDEC MS-012 SOIC-8 (1.27 mm pitch) 8-pin SMD footprint (e.g. fast TIA op-amp).
pub fn lib_soic8() -> Footprint {
    let ys = [-1.905, -0.635, 0.635, 1.905];
    let mut pads = Vec::with_capacity(8);
    for (i, &y) in ys.iter().enumerate() {
        pads.push(smd_pad(&(i + 1).to_string(), -2.475, y, 1.95, 0.60));
    }
    for (i, &y) in ys.iter().rev().enumerate() {
        pads.push(smd_pad(&(i + 5).to_string(), 2.475, y, 1.95, 0.60));
    }
    Footprint {
        name: "SOIC-8_3.9x4.9mm_P1.27mm".to_string(),
        description: "SOIC-8 1.27 mm pitch narrow-body IC package".to_string(),
        tags: vec!["soic-8".to_string(), "tia".to_string(), "smd".to_string()],
        layer: "F.Cu".to_string(),
        pads,
        courtyard: Some(FootprintBounds {
            min_x_mm: -3.70,
            min_y_mm: -2.75,
            max_x_mm: 3.70,
            max_y_mm: 2.75,
        }),
    }
}

/// Single-pixel 3×3 mm SMD SiPM footprint (anode `A`, cathode `K`, thermal/guard `NC1`/`NC2`).
pub fn lib_sipm_3mm() -> Footprint {
    Footprint {
        name: "SiPM_3x3mm_SMD".to_string(),
        description: "3x3 mm surface-mount Silicon Photomultiplier (anode/cathode + guard pads)"
            .to_string(),
        tags: vec![
            "sipm".to_string(),
            "detector".to_string(),
            "smd".to_string(),
        ],
        layer: "F.Cu".to_string(),
        pads: vec![
            smd_pad("A", -1.10, 0.90, 0.85, 0.85),
            smd_pad("K", 1.10, 0.90, 0.85, 0.85),
            smd_pad("NC1", -1.10, -0.90, 0.85, 0.85),
            smd_pad("NC2", 1.10, -0.90, 0.85, 0.85),
        ],
        courtyard: Some(FootprintBounds {
            min_x_mm: -1.85,
            min_y_mm: -1.85,
            max_x_mm: 1.85,
            max_y_mm: 1.85,
        }),
    }
}

/// Standard 2.54 mm pitch 1×2 through-hole pin header (`PinHeader_1x02_P2.54mm`).
/// Pin 1 uses a rounded-square THT pad and pin 2 uses a circular THT pad (`drill 0.90 mm`,
/// `pad 1.60 mm`, annular ring `0.35 mm`).
pub fn lib_hdr_2p() -> Footprint {
    let tht_layers = vec!["*.Cu".to_string(), "*.Mask".to_string()];
    Footprint {
        name: "PinHeader_1x02_P2.54mm".to_string(),
        description: "1x2 2.54 mm pitch through-hole pin header (bias / power)".to_string(),
        tags: vec![
            "header".to_string(),
            "connector".to_string(),
            "tht".to_string(),
        ],
        layer: "F.Cu".to_string(),
        pads: vec![
            FootprintPad {
                number: "1".to_string(),
                kind: PadKind::ThruHole,
                shape: PadShape::RoundRect,
                position_mm: [-1.27, 0.0],
                rotation_deg: 0.0,
                size_mm: [1.60, 1.60],
                drill_mm: Some(0.90),
                roundrect_ratio: Some(0.15),
                layers: tht_layers.clone(),
            },
            FootprintPad {
                number: "2".to_string(),
                kind: PadKind::ThruHole,
                shape: PadShape::Circle,
                position_mm: [1.27, 0.0],
                rotation_deg: 0.0,
                size_mm: [1.60, 1.60],
                drill_mm: Some(0.90),
                roundrect_ratio: None,
                layers: tht_layers,
            },
        ],
        courtyard: Some(FootprintBounds {
            min_x_mm: -2.75,
            min_y_mm: -1.55,
            max_x_mm: 2.75,
            max_y_mm: 1.55,
        }),
    }
}

/// Standard 2.54 mm pitch inline 3-pin through-hole trimmer potentiometer (`Trimmer_3Pin_P2.54mm`).
/// Pin 1 uses a rounded-square THT pad and pins 2 (wiper) and 3 use circular THT pads
/// (`drill 0.90 mm`, `pad 1.60 mm`, annular ring `0.35 mm`).
pub fn lib_trimmer_3p() -> Footprint {
    let tht_layers = vec!["*.Cu".to_string(), "*.Mask".to_string()];
    Footprint {
        name: "Trimmer_3Pin_P2.54mm".to_string(),
        description: "3-pin 2.54 mm pitch through-hole trimmer potentiometer".to_string(),
        tags: vec![
            "trimmer".to_string(),
            "potentiometer".to_string(),
            "tht".to_string(),
        ],
        layer: "F.Cu".to_string(),
        pads: vec![
            FootprintPad {
                number: "1".to_string(),
                kind: PadKind::ThruHole,
                shape: PadShape::RoundRect,
                position_mm: [-2.54, 0.0],
                rotation_deg: 0.0,
                size_mm: [1.60, 1.60],
                drill_mm: Some(0.90),
                roundrect_ratio: Some(0.15),
                layers: tht_layers.clone(),
            },
            FootprintPad {
                number: "2".to_string(),
                kind: PadKind::ThruHole,
                shape: PadShape::Circle,
                position_mm: [0.0, 0.0],
                rotation_deg: 0.0,
                size_mm: [1.60, 1.60],
                drill_mm: Some(0.90),
                roundrect_ratio: None,
                layers: tht_layers.clone(),
            },
            FootprintPad {
                number: "3".to_string(),
                kind: PadKind::ThruHole,
                shape: PadShape::Circle,
                position_mm: [2.54, 0.0],
                rotation_deg: 0.0,
                size_mm: [1.60, 1.60],
                drill_mm: Some(0.90),
                roundrect_ratio: None,
                layers: tht_layers,
            },
        ],
        courtyard: Some(FootprintBounds {
            min_x_mm: -4.05,
            min_y_mm: -1.55,
            max_x_mm: 4.05,
            max_y_mm: 1.55,
        }),
    }
}

/// 50 Ohm edge-launch SMA coaxial connector footprint (`SMA_EdgeLaunch_50Ohm`) with
/// a center signal launch pad (`SIG`) and wide RF ground pad (`GND`).
pub fn lib_sma_edge() -> Footprint {
    Footprint {
        name: "SMA_EdgeLaunch_50Ohm".to_string(),
        description: "50 Ohm edge-launch SMA RF connector (signal + ground launch pads)"
            .to_string(),
        tags: vec![
            "sma".to_string(),
            "rf".to_string(),
            "connector".to_string(),
            "smd".to_string(),
        ],
        layer: "F.Cu".to_string(),
        pads: vec![
            FootprintPad {
                number: "SIG".to_string(),
                kind: PadKind::Smd,
                shape: PadShape::RoundRect,
                position_mm: [-2.00, 0.0],
                rotation_deg: 0.0,
                size_mm: [1.40, 1.00],
                drill_mm: None,
                roundrect_ratio: Some(0.15),
                layers: smd_layers(),
            },
            FootprintPad {
                number: "GND".to_string(),
                kind: PadKind::Smd,
                shape: PadShape::Rect,
                position_mm: [2.00, 0.0],
                rotation_deg: 0.0,
                size_mm: [1.60, 2.80],
                drill_mm: None,
                roundrect_ratio: None,
                layers: smd_layers(),
            },
        ],
        courtyard: Some(FootprintBounds {
            min_x_mm: -3.00,
            min_y_mm: -2.30,
            max_x_mm: 3.00,
            max_y_mm: 2.30,
        }),
    }
}

/// Parametric `rows × cols` SiPM pad-array footprint generator (e.g. `2×2`, `4×4`, `8×8` arrays).
///
/// Generates one cathode (`K_r_c`) and one anode (`A_r_c`) SMD pad per pixel cell centered around
/// `(0, 0)` with pixel pitch `pitch_mm` and pad dimensions `pad_w_mm × pad_h_mm`.
pub fn sipm_array_footprint(
    name: impl Into<String>,
    rows: usize,
    cols: usize,
    pitch_mm: f64,
    pad_w_mm: f64,
    pad_h_mm: f64,
) -> Result<Footprint, Vec<DfError>> {
    let name = name.into();
    let mut issues = Vec::new();
    if name.trim().is_empty() {
        issues.push(DfError::invalid("sipm_array.name", "must not be empty"));
    }
    if rows == 0 || rows > 16 {
        issues.push(DfError::invalid(
            "sipm_array.rows",
            format!("must be in 1..=16 (got {rows})"),
        ));
    }
    if cols == 0 || cols > 16 {
        issues.push(DfError::invalid(
            "sipm_array.cols",
            format!("must be in 1..=16 (got {cols})"),
        ));
    }
    if !pitch_mm.is_finite() || pitch_mm <= 0.5 {
        issues.push(DfError::invalid(
            "sipm_array.pitch_mm",
            format!("must be finite and > 0.5 mm (got {pitch_mm})"),
        ));
    }
    if !pad_w_mm.is_finite() || pad_w_mm <= 0.1 || pad_w_mm >= 0.48 * pitch_mm {
        issues.push(DfError::invalid(
            "sipm_array.pad_w_mm",
            format!("must be in (0.1, 0.48*pitch) mm (got {pad_w_mm}, pitch={pitch_mm})"),
        ));
    }
    if !pad_h_mm.is_finite() || pad_h_mm <= 0.1 || pad_h_mm >= 0.90 * pitch_mm {
        issues.push(DfError::invalid(
            "sipm_array.pad_h_mm",
            format!("must be in (0.1, 0.90*pitch) mm (got {pad_h_mm}, pitch={pitch_mm})"),
        ));
    }
    if !issues.is_empty() {
        return Err(issues);
    }

    let mut pads = Vec::with_capacity(rows * cols * 2);
    let x0 = -0.5 * ((cols as f64) - 1.0) * pitch_mm;
    let y0 = -0.5 * ((rows as f64) - 1.0) * pitch_mm;
    let dx = 0.25 * pitch_mm;

    for r in 0..rows {
        for c in 0..cols {
            let cx = x0 + (c as f64) * pitch_mm;
            let cy = y0 + (r as f64) * pitch_mm;
            pads.push(smd_pad(
                &format!("A_{}_{}", r + 1, c + 1),
                cx - dx,
                cy,
                pad_w_mm,
                pad_h_mm,
            ));
            pads.push(smd_pad(
                &format!("K_{}_{}", r + 1, c + 1),
                cx + dx,
                cy,
                pad_w_mm,
                pad_h_mm,
            ));
        }
    }

    let half_w = 0.5 * (cols as f64) * pitch_mm + 0.35;
    let half_h = 0.5 * (rows as f64) * pitch_mm + 0.35;
    let fp = Footprint {
        name,
        description: format!(
            "{rows}x{cols} SiPM SMD pad array (pitch {pitch_mm:.2} mm, pad {pad_w_mm:.2}x{pad_h_mm:.2} mm)"
        ),
        tags: vec![
            "sipm".to_string(),
            "array".to_string(),
            format!("{rows}x{cols}"),
        ],
        layer: "F.Cu".to_string(),
        pads,
        courtyard: Some(FootprintBounds {
            min_x_mm: -half_w,
            min_y_mm: -half_h,
            max_x_mm: half_w,
            max_y_mm: half_h,
        }),
    };
    let fp_issues = fp.issues();
    if !fp_issues.is_empty() {
        return Err(fp_issues);
    }
    Ok(fp)
}

// ---------------------------------------------------------------------------
// KiCad `.kicad_mod` S-expression parser & writer
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum SExpr {
    Atom(String),
    List(Vec<SExpr>),
}

impl SExpr {
    fn as_atom(&self) -> Option<&str> {
        match self {
            Self::Atom(s) => Some(s.as_str()),
            Self::List(_) => None,
        }
    }

    fn as_list(&self) -> Option<&[SExpr]> {
        match self {
            Self::List(items) => Some(items.as_slice()),
            Self::Atom(_) => None,
        }
    }

    fn head(&self) -> Option<&str> {
        self.as_list()?.first()?.as_atom()
    }
}

fn parse_sexpr(input: &str) -> Result<SExpr, DfError> {
    let bytes = input.as_bytes();
    let mut i = 0usize;
    let mut stack: Vec<Vec<SExpr>> = Vec::new();
    let mut root: Option<SExpr> = None;

    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b';' || b == b'#' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'(' {
            if stack.len() >= 128 {
                return Err(DfError::invalid(
                    "kicad_mod",
                    "S-expression nesting exceeds maximum depth (128)",
                ));
            }
            stack.push(Vec::new());
            i += 1;
            continue;
        }
        if b == b')' {
            let list = stack.pop().ok_or_else(|| {
                DfError::invalid("kicad_mod", format!("unexpected ')' at byte offset {i}"))
            })?;
            let node = SExpr::List(list);
            if let Some(parent) = stack.last_mut() {
                parent.push(node);
            } else if root.is_none() {
                root = Some(node);
            } else {
                return Err(DfError::invalid(
                    "kicad_mod",
                    "multiple top-level S-expressions found",
                ));
            }
            i += 1;
            continue;
        }
        if b == b'"' {
            i += 1;
            let mut s = String::new();
            let mut closed = false;
            while i < bytes.len() {
                let ch = input[i..].chars().next().unwrap();
                i += ch.len_utf8();
                if ch == '\\' {
                    if i >= bytes.len() {
                        return Err(DfError::invalid(
                            "kicad_mod",
                            "unterminated escape sequence in quoted string",
                        ));
                    }
                    let esc = input[i..].chars().next().unwrap();
                    i += esc.len_utf8();
                    match esc {
                        'n' => s.push('\n'),
                        'r' => s.push('\r'),
                        't' => s.push('\t'),
                        '"' => s.push('"'),
                        '\\' => s.push('\\'),
                        other => s.push(other),
                    }
                } else if ch == '"' {
                    closed = true;
                    break;
                } else {
                    s.push(ch);
                }
            }
            if !closed {
                return Err(DfError::invalid(
                    "kicad_mod",
                    "unterminated quoted string in S-expression",
                ));
            }
            if let Some(parent) = stack.last_mut() {
                parent.push(SExpr::Atom(s));
            } else {
                return Err(DfError::invalid(
                    "kicad_mod",
                    "top-level string outside '(footprint ...)' / '(module ...)'",
                ));
            }
            continue;
        }
        // Unquoted atom
        let start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'('
            && bytes[i] != b')'
            && bytes[i] != b'"'
        {
            i += 1;
        }
        let atom = input[start..i].to_string();
        if let Some(parent) = stack.last_mut() {
            parent.push(SExpr::Atom(atom));
        } else {
            return Err(DfError::invalid(
                "kicad_mod",
                format!("unexpected top-level token '{atom}'"),
            ));
        }
    }

    if !stack.is_empty() {
        return Err(DfError::invalid(
            "kicad_mod",
            format!("unclosed '(' ({} open list(s) remaining)", stack.len()),
        ));
    }
    root.ok_or_else(|| DfError::invalid("kicad_mod", "empty KiCad footprint input"))
}

fn parse_f64_atom(expr: &SExpr, path: &str) -> Result<f64, DfError> {
    let raw = expr
        .as_atom()
        .ok_or_else(|| DfError::invalid(path, "expected numeric token"))?;
    let val: f64 = raw
        .parse()
        .map_err(|_| DfError::invalid(path, format!("invalid number '{raw}'")))?;
    if !val.is_finite() {
        return Err(DfError::invalid(path, format!("non-finite number '{raw}'")));
    }
    Ok(val)
}

fn find_child<'a>(items: &'a [SExpr], tag: &str) -> Option<&'a [SExpr]> {
    items
        .iter()
        .find(|e| e.head() == Some(tag))
        .and_then(SExpr::as_list)
}

/// Parses a KiCad `.kicad_mod` footprint (KiCad 5 `(module ...)` or KiCad 6/7/8 `(footprint ...)`)
/// into a validated [`Footprint`].
pub fn parse_kicad_mod(src: &str) -> Result<Footprint, Vec<DfError>> {
    let root = parse_sexpr(src).map_err(|e| vec![e])?;
    let items = root.as_list().ok_or_else(|| {
        vec![DfError::invalid(
            "kicad_mod",
            "root must be an S-expression list",
        )]
    })?;
    let head = items
        .first()
        .and_then(SExpr::as_atom)
        .ok_or_else(|| vec![DfError::invalid("kicad_mod", "empty root list")])?;
    if head != "footprint" && head != "module" {
        return Err(vec![DfError::invalid(
            "kicad_mod",
            format!("expected '(footprint ...)' or '(module ...)', found '({head} ...)'"),
        )]);
    }
    let name = items
        .get(1)
        .and_then(SExpr::as_atom)
        .unwrap_or("")
        .trim()
        .to_string();

    let mut description = String::new();
    let mut tags: Vec<String> = Vec::new();
    let mut layer = "F.Cu".to_string();
    let mut pads: Vec<FootprintPad> = Vec::new();
    let mut errors: Vec<DfError> = Vec::new();

    let mut crtyd_min_x = f64::INFINITY;
    let mut crtyd_min_y = f64::INFINITY;
    let mut crtyd_max_x = f64::NEG_INFINITY;
    let mut crtyd_max_y = f64::NEG_INFINITY;

    let mut record_crtyd = |x: f64, y: f64| {
        crtyd_min_x = crtyd_min_x.min(x);
        crtyd_max_x = crtyd_max_x.max(x);
        crtyd_min_y = crtyd_min_y.min(y);
        crtyd_max_y = crtyd_max_y.max(y);
    };

    for child in items.iter().skip(2) {
        let Some(sub) = child.as_list() else {
            continue;
        };
        let Some(tag) = sub.first().and_then(SExpr::as_atom) else {
            continue;
        };
        match tag {
            "layer" => {
                if let Some(l) = sub.get(1).and_then(SExpr::as_atom) {
                    layer = l.to_string();
                }
            }
            "descr" => {
                if let Some(d) = sub.get(1).and_then(SExpr::as_atom) {
                    description = d.to_string();
                }
            }
            "tags" => {
                if let Some(t) = sub.get(1).and_then(SExpr::as_atom) {
                    tags = t.split_whitespace().map(str::to_string).collect();
                }
            }
            "fp_rect" | "fp_line" => {
                let is_crtyd = find_child(sub, "layer")
                    .and_then(|l| l.get(1))
                    .and_then(SExpr::as_atom)
                    .is_some_and(|l| {
                        l.eq_ignore_ascii_case("F.CrtYd") || l.eq_ignore_ascii_case("B.CrtYd")
                    });
                if is_crtyd {
                    if let (Some(st), Some(en)) = (find_child(sub, "start"), find_child(sub, "end"))
                    {
                        if let (Some(x0), Some(y0), Some(x1), Some(y1)) = (
                            st.get(1)
                                .and_then(|e| parse_f64_atom(e, "crtyd.start.x").ok()),
                            st.get(2)
                                .and_then(|e| parse_f64_atom(e, "crtyd.start.y").ok()),
                            en.get(1)
                                .and_then(|e| parse_f64_atom(e, "crtyd.end.x").ok()),
                            en.get(2)
                                .and_then(|e| parse_f64_atom(e, "crtyd.end.y").ok()),
                        ) {
                            record_crtyd(x0, y0);
                            record_crtyd(x1, y1);
                        }
                    }
                }
            }
            "pad" => {
                let pad_idx = pads.len();
                let path = format!("kicad_mod.pad[{pad_idx}]");
                if sub.len() < 4 {
                    errors.push(DfError::invalid(
                        &path,
                        "pad requires at least (pad <num> <type> <shape> ...)",
                    ));
                    continue;
                }
                let number = sub[1].as_atom().unwrap_or("").to_string();
                let Some(kind) = sub[2].as_atom().and_then(PadKind::from_kicad_str) else {
                    errors.push(DfError::invalid(
                        format!("{path}.kind"),
                        format!("unsupported pad type {:?}", sub[2].as_atom()),
                    ));
                    continue;
                };
                let Some(shape) = sub[3].as_atom().and_then(PadShape::from_kicad_str) else {
                    errors.push(DfError::invalid(
                        format!("{path}.shape"),
                        format!("unsupported pad shape {:?}", sub[3].as_atom()),
                    ));
                    continue;
                };

                let (pos, rot) = match find_child(sub, "at") {
                    Some(at) if at.len() >= 3 => {
                        let x = parse_f64_atom(&at[1], &format!("{path}.at.x"));
                        let y = parse_f64_atom(&at[2], &format!("{path}.at.y"));
                        let r = if at.len() >= 4 {
                            parse_f64_atom(&at[3], &format!("{path}.at.rot"))
                        } else {
                            Ok(0.0)
                        };
                        match (x, y, r) {
                            (Ok(xv), Ok(yv), Ok(rv)) => ([xv, yv], rv),
                            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => {
                                errors.push(e);
                                continue;
                            }
                        }
                    }
                    _ => {
                        errors.push(DfError::invalid(
                            format!("{path}.at"),
                            "pad missing (at <x> <y> [rot])",
                        ));
                        continue;
                    }
                };

                let size = match find_child(sub, "size") {
                    Some(sz) if sz.len() >= 3 => {
                        let w = parse_f64_atom(&sz[1], &format!("{path}.size.w"));
                        let h = parse_f64_atom(&sz[2], &format!("{path}.size.h"));
                        match (w, h) {
                            (Ok(wv), Ok(hv)) => [wv, hv],
                            (Err(e), _) | (_, Err(e)) => {
                                errors.push(e);
                                continue;
                            }
                        }
                    }
                    _ => {
                        errors.push(DfError::invalid(
                            format!("{path}.size"),
                            "pad missing (size <w> <h>)",
                        ));
                        continue;
                    }
                };

                let drill = if let Some(dr) = find_child(sub, "drill") {
                    // Supports `(drill <d>)` and `(drill oval <dx> <dy>)` (uses first numeric token).
                    let num_tok = dr
                        .iter()
                        .skip(1)
                        .find(|e| e.as_atom().is_some_and(|a| a.parse::<f64>().is_ok()));
                    match num_tok {
                        Some(tok) => match parse_f64_atom(tok, &format!("{path}.drill")) {
                            Ok(d) => Some(d),
                            Err(e) => {
                                errors.push(e);
                                continue;
                            }
                        },
                        None => {
                            errors.push(DfError::invalid(
                                format!("{path}.drill"),
                                "drill clause missing numeric diameter",
                            ));
                            continue;
                        }
                    }
                } else {
                    None
                };

                let roundrect_ratio = if let Some(rr) = find_child(sub, "roundrect_rratio") {
                    match rr.get(1) {
                        Some(tok) => match parse_f64_atom(tok, &format!("{path}.roundrect_rratio"))
                        {
                            Ok(v) => Some(v),
                            Err(e) => {
                                errors.push(e);
                                continue;
                            }
                        },
                        None => None,
                    }
                } else {
                    None
                };

                let layers = find_child(sub, "layers")
                    .map(|ls| {
                        ls.iter()
                            .skip(1)
                            .filter_map(SExpr::as_atom)
                            .map(str::to_string)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();

                pads.push(FootprintPad {
                    number,
                    kind,
                    shape,
                    position_mm: pos,
                    rotation_deg: rot,
                    size_mm: size,
                    drill_mm: drill,
                    roundrect_ratio,
                    layers,
                });
            }
            _ => {}
        }
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    let courtyard =
        if crtyd_min_x.is_finite() && crtyd_max_x > crtyd_min_x && crtyd_max_y > crtyd_min_y {
            Some(FootprintBounds {
                min_x_mm: crtyd_min_x,
                min_y_mm: crtyd_min_y,
                max_x_mm: crtyd_max_x,
                max_y_mm: crtyd_max_y,
            })
        } else {
            None
        };

    let fp = Footprint {
        name,
        description,
        tags,
        layer,
        pads,
        courtyard,
    };
    let issues = fp.issues();
    if !issues.is_empty() {
        return Err(issues);
    }
    Ok(fp)
}

fn escape_kicad_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

/// Serializes a [`Footprint`] into a clean KiCad 6/7/8 `.kicad_mod` S-expression string.
pub fn write_kicad_mod(fp: &Footprint) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "(footprint {}", escape_kicad_str(&fp.name));
    let _ = writeln!(out, "  (layer {})", escape_kicad_str(&fp.layer));
    if !fp.description.is_empty() {
        let _ = writeln!(out, "  (descr {})", escape_kicad_str(&fp.description));
    }
    if !fp.tags.is_empty() {
        let _ = writeln!(out, "  (tags {})", escape_kicad_str(&fp.tags.join(" ")));
    }
    let has_th = fp
        .pads
        .iter()
        .any(|p| matches!(p.kind, PadKind::ThruHole | PadKind::NpThruHole));
    let _ = writeln!(
        out,
        "  (attr {})",
        if has_th { "through_hole" } else { "smd" }
    );

    let cy = fp.effective_courtyard();
    let _ = writeln!(
        out,
        "  (fp_rect (start {:.4} {:.4}) (end {:.4} {:.4}) (layer \"F.CrtYd\") (width 0.05))",
        cy.min_x_mm, cy.min_y_mm, cy.max_x_mm, cy.max_y_mm
    );

    for p in &fp.pads {
        let _ = write!(
            out,
            "  (pad {} {} {} (at {:.4} {:.4}",
            escape_kicad_str(&p.number),
            p.kind.as_kicad_str(),
            p.shape.as_kicad_str(),
            p.position_mm[0],
            p.position_mm[1]
        );
        if p.rotation_deg.abs() > 1e-9 {
            let _ = write!(out, " {:.4}", p.rotation_deg);
        }
        let _ = write!(out, ") (size {:.4} {:.4})", p.size_mm[0], p.size_mm[1]);
        if let Some(d) = p.drill_mm {
            let _ = write!(out, " (drill {:.4})", d);
        }
        if let Some(rr) = p.roundrect_ratio {
            let _ = write!(out, " (roundrect_rratio {:.4})", rr);
        }
        if !p.layers.is_empty() {
            let _ = write!(out, " (layers");
            for l in &p.layers {
                let _ = write!(out, " {}", escape_kicad_str(l));
            }
            let _ = write!(out, ")");
        }
        let _ = writeln!(out, ")");
    }
    let _ = writeln!(out, ")");
    out
}
