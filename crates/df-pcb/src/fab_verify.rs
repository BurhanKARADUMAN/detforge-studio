//! Independent Gerber X2 and Excellon drill reader & physical geometry verifier (UR.1).
//!
//! Reads exported Gerber X2 (`%TF.*`, `%TA.*`, `%TD*`, `%FS*`, `%MO*`, `%AM*`, `%ADD*`,
//! `D01`/`D02`/`D03`, `G36`/`G37`, `%LP*`, `M02*`) and Excellon drill (`M48`, `METRIC`/`INCH`,
//! `;TYPE=PLATED`/`NON_PLATED`, `T*C*`, `X..Y..`, `G85`, `M30`) files without sharing writer
//! internals, integrates 2D copper union areas `[mm^2]` numerically (exact X intervals per
//! scanline, midpoint rule in Y), and verifies exported fabrication files against the source
//! [`PcbDoc`] ([`verify_fab_readback`]).
//!
//! The readers are strict: a command they do not model is an error, never silently skipped, so a
//! clean read-back means that every drawing command in the file was accounted for.

use crate::doc::{CutoutKind, DocPad, DocPart, PcbDoc};
use crate::footprint::{PadKind, PadShape};
use crate::kicad_io::{pad_drill_offset, pad_drill_oval};
use crate::placement::BoardSide;
use std::collections::BTreeMap;
use std::f64::consts::TAU;

// ---------------------------------------------------------------------------
// Independent Gerber X2 reader
// ---------------------------------------------------------------------------

/// One primitive inside a parsed `%AM` aperture macro.
#[derive(Debug, Clone, PartialEq)]
pub enum MacroPrimitive {
    /// Code 1: Circle; the optional rotation around the macro origin is already applied.
    Circle {
        exposure: bool,
        dia_mm: f64,
        cx_mm: f64,
        cy_mm: f64,
    },
    /// Code 21: Center-line rectangle; the centre is already rotated around the macro origin.
    CenterRect {
        exposure: bool,
        w_mm: f64,
        h_mm: f64,
        cx_mm: f64,
        cy_mm: f64,
        rot_deg: f64,
    },
    /// Code 4: Outline polygon (`exposure`, vertices in mm).
    Outline { exposure: bool, pts: Vec<[f64; 2]> },
}

/// Parsed Gerber aperture geometry.
#[derive(Debug, Clone, PartialEq)]
pub enum GerberApertureShape {
    Circle {
        dia_mm: f64,
    },
    Rect {
        w_mm: f64,
        h_mm: f64,
    },
    Obround {
        w_mm: f64,
        h_mm: f64,
    },
    Macro {
        name: String,
        primitives: Vec<MacroPrimitive>,
    },
}

/// One declared aperture (`%ADD<code>...*%`) with its Gerber X2 `%TA.*` attributes.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedGerberAperture {
    pub code: usize,
    pub shape: GerberApertureShape,
    pub attributes: BTreeMap<String, Vec<String>>,
}

/// One painted copper/tech primitive extracted by the independent Gerber X2 reader.
#[derive(Debug, Clone, PartialEq)]
pub enum ParsedGerberOp {
    Flash {
        center: [f64; 2],
        aperture_code: usize,
        dark: bool,
    },
    Stroke {
        a: [f64; 2],
        b: [f64; 2],
        aperture_code: usize,
        dark: bool,
    },
    Region {
        poly: Vec<[f64; 2]>,
        dark: bool,
    },
}

/// Complete result of independently parsing a Gerber X2 file.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedGerberX2 {
    pub unit_mm: bool,
    pub x_dec: u32,
    pub y_dec: u32,
    pub has_eof: bool,
    pub file_attributes: BTreeMap<String, Vec<String>>,
    pub apertures: BTreeMap<usize, ParsedGerberAperture>,
    pub ops: Vec<ParsedGerberOp>,
}

/// Rotates `p` by `deg` around the origin (Gerber macro primitives rotate around the macro origin).
fn rotate_about_origin(p: [f64; 2], deg: f64) -> [f64; 2] {
    let (s, c) = deg.to_radians().sin_cos();
    [p[0] * c - p[1] * s, p[0] * s + p[1] * c]
}

/// Numeric fields separated by `sep`; a field that is not a finite number is an error.
fn parse_numbers(text: &str, sep: char) -> Result<Vec<f64>, String> {
    text.split(sep)
        .map(|t| {
            t.trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .ok_or_else(|| format!("bad number '{}' in Gerber '{text}'", t.trim()))
        })
        .collect()
}

/// Independently parses a Gerber X2 / RS-274X text into file attributes, aperture definitions,
/// and exact geometric operations.
pub fn parse_gerber_x2(text: &str) -> Result<ParsedGerberX2, String> {
    let mut unit_scale = 1.0_f64;
    let mut unit_mm = true;
    let mut x_dec = 6u32;
    let mut y_dec = 6u32;
    let mut has_eof = false;
    let mut dark = true;
    let mut saw_format = false;
    let mut saw_unit = false;

    let mut file_attributes: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut active_aper_attrs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut macros: BTreeMap<String, Vec<MacroPrimitive>> = BTreeMap::new();
    let mut apertures: BTreeMap<usize, ParsedGerberAperture> = BTreeMap::new();
    let mut ops: Vec<ParsedGerberOp> = Vec::new();

    // Tokenize extended `%...%` commands (which may span multiple lines, e.g. `%AM...%`)
    // and regular `*`-terminated commands.
    let mut commands: Vec<(bool, String)> = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'%' {
            let start = i + 1;
            let mut end = start;
            while end < bytes.len() && bytes[end] != b'%' {
                end += 1;
            }
            if end >= bytes.len() {
                return Err("unterminated Gerber extended command '%'".to_string());
            }
            commands.push((true, text[start..end].to_string()));
            i = end + 1;
        } else {
            let start = i;
            let mut end = start;
            while end < bytes.len() && bytes[end] != b'*' {
                end += 1;
            }
            let cmd = text[start..end].trim().to_string();
            if !cmd.is_empty() {
                commands.push((false, cmd));
            }
            i = if end < bytes.len() { end + 1 } else { end };
        }
    }

    let mut cur_x = 0.0_f64;
    let mut cur_y = 0.0_f64;
    let mut cur_ap: Option<usize> = None;
    let mut in_region = false;
    let mut cur_region: Vec<[f64; 2]> = Vec::new();

    for (is_ext, raw) in commands {
        if is_ext {
            let trimmed = raw.trim();
            if let Some(rest) = trimmed.strip_prefix("FS") {
                if !rest.starts_with("LA") {
                    return Err(format!("unsupported Gerber coordinate format '{trimmed}'"));
                }
                saw_format = true;
                if let Some(xp) = rest.find('X') {
                    if let Some(d) = rest
                        .as_bytes()
                        .get(xp + 2)
                        .and_then(|b| (*b as char).to_digit(10))
                    {
                        x_dec = d;
                    }
                }
                if let Some(yp) = rest.find('Y') {
                    if let Some(d) = rest
                        .as_bytes()
                        .get(yp + 2)
                        .and_then(|b| (*b as char).to_digit(10))
                    {
                        y_dec = d;
                    }
                }
            } else if trimmed.starts_with("MOMM") {
                saw_unit = true;
                unit_scale = 1.0;
                unit_mm = true;
            } else if trimmed.starts_with("MOIN") {
                saw_unit = true;
                unit_scale = 25.4;
                unit_mm = false;
            } else if trimmed.starts_with("LPD") {
                dark = true;
            } else if trimmed.starts_with("LPC") {
                dark = false;
            } else if let Some(rest) = trimmed.strip_prefix("TF.") {
                let body = rest.trim_end_matches('*');
                let mut parts = body.split(',');
                if let Some(name) = parts.next() {
                    file_attributes.insert(
                        name.trim().to_string(),
                        parts.map(|s| s.trim().to_string()).collect(),
                    );
                }
            } else if let Some(rest) = trimmed.strip_prefix("TA.") {
                let body = rest.trim_end_matches('*');
                let mut parts = body.split(',');
                if let Some(name) = parts.next() {
                    active_aper_attrs.insert(
                        name.trim().to_string(),
                        parts.map(|s| s.trim().to_string()).collect(),
                    );
                }
            } else if let Some(rest) = trimmed.strip_prefix("TD") {
                let key = rest.trim_end_matches('*').trim();
                if key.is_empty() {
                    active_aper_attrs.clear();
                } else {
                    let clean = key.strip_prefix('.').unwrap_or(key);
                    active_aper_attrs.remove(clean);
                }
            } else if let Some(rest) = trimmed.strip_prefix("AM") {
                let blocks: Vec<&str> = rest
                    .split('*')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect();
                if let Some(&name) = blocks.first() {
                    let mut prims = Vec::new();
                    for blk in blocks.iter().skip(1) {
                        if blk.starts_with("0 ") {
                            continue; // macro comment
                        }
                        let nums = parse_numbers(blk, ',')?;
                        let code = nums[0].round() as i32;
                        // Exposure "off" erases only inside its own macro; no writer here uses it.
                        let exposure = nums.get(1).is_some_and(|&e| e >= 0.5);
                        match code {
                            1 if exposure && (nums.len() == 5 || nums.len() == 6) => {
                                let rot = nums.get(5).copied().unwrap_or(0.0);
                                let c = rotate_about_origin([nums[3], nums[4]], rot);
                                prims.push(MacroPrimitive::Circle {
                                    exposure,
                                    dia_mm: nums[2] * unit_scale,
                                    cx_mm: c[0] * unit_scale,
                                    cy_mm: c[1] * unit_scale,
                                });
                            }
                            21 if exposure && nums.len() == 7 => {
                                let c = rotate_about_origin([nums[4], nums[5]], nums[6]);
                                prims.push(MacroPrimitive::CenterRect {
                                    exposure,
                                    w_mm: nums[2] * unit_scale,
                                    h_mm: nums[3] * unit_scale,
                                    cx_mm: c[0] * unit_scale,
                                    cy_mm: c[1] * unit_scale,
                                    rot_deg: nums[6],
                                });
                            }
                            4 if exposure
                                && nums.len() >= 12
                                && nums.len() == 6 + 2 * nums[2].max(0.0).round() as usize =>
                            {
                                let rot = nums[nums.len() - 1];
                                let pts = nums[3..nums.len() - 1]
                                    .as_chunks::<2>()
                                    .0
                                    .iter()
                                    .map(|&p| {
                                        let q = rotate_about_origin(p, rot);
                                        [q[0] * unit_scale, q[1] * unit_scale]
                                    })
                                    .collect();
                                prims.push(MacroPrimitive::Outline { exposure, pts });
                            }
                            _ => {
                                return Err(format!(
                                    "unsupported Gerber macro primitive '{blk}' in '{name}'"
                                ))
                            }
                        }
                    }
                    macros.insert(name.to_string(), prims);
                }
            } else if let Some(rest) = trimmed.strip_prefix("ADD") {
                let body = rest.trim_end_matches('*');
                let code_end = body
                    .find(|c: char| !c.is_ascii_digit())
                    .unwrap_or(body.len());
                let code: usize = body[..code_end]
                    .parse()
                    .map_err(|e| format!("bad aperture code in '{body}': {e}"))?;
                let tail = &body[code_end..];
                let (kind_name, param_str) = tail
                    .split_once(',')
                    .map(|(a, b)| (a.trim(), Some(b)))
                    .unwrap_or((tail.trim(), None));
                let dims: Vec<f64> = match param_str {
                    Some(p) => parse_numbers(p, 'X')?
                        .into_iter()
                        .map(|v| v * unit_scale)
                        .collect(),
                    None => Vec::new(),
                };
                let shape = match (kind_name, dims.as_slice()) {
                    ("C", &[dia_mm]) => GerberApertureShape::Circle { dia_mm },
                    ("R", &[w_mm, h_mm]) => GerberApertureShape::Rect { w_mm, h_mm },
                    ("O", &[w_mm, h_mm]) => GerberApertureShape::Obround { w_mm, h_mm },
                    (other, &[]) if macros.contains_key(other) => GerberApertureShape::Macro {
                        name: other.to_string(),
                        primitives: macros[other].clone(),
                    },
                    _ => return Err(format!("unsupported Gerber aperture '{body}'")),
                };
                apertures.insert(
                    code,
                    ParsedGerberAperture {
                        code,
                        shape,
                        attributes: active_aper_attrs.clone(),
                    },
                );
            } else {
                return Err(format!("unsupported Gerber extended command '%{trimmed}%'"));
            }
            continue;
        }

        // Standard command (not %...%)
        let cmd = raw.trim();
        if cmd.is_empty() || cmd.starts_with("G04") {
            continue;
        }
        if cmd == "M02" || cmd == "M00" {
            has_eof = true;
            break;
        }
        if cmd == "G01" || cmd == "G75" {
            continue;
        }
        if cmd == "G36" {
            in_region = true;
            cur_region.clear();
            continue;
        }
        if cmd == "G37" {
            if cur_region.len() >= 3 {
                ops.push(ParsedGerberOp::Region {
                    poly: std::mem::take(&mut cur_region),
                    dark,
                });
            }
            cur_region.clear();
            in_region = false;
            continue;
        }
        // Pure aperture select: D10..D9999 (or G54D10)
        let ap_sel = cmd.strip_prefix("G54").unwrap_or(cmd);
        if let Some(d_rest) = ap_sel.strip_prefix('D') {
            if d_rest.chars().all(|c| c.is_ascii_digit()) {
                if let Ok(code) = d_rest.parse::<usize>() {
                    if code >= 10 {
                        cur_ap = Some(code);
                        continue;
                    }
                }
            }
        }

        // Parse modal X/Y and D01/D02/D03; anything else (arcs, legacy codes) is rejected.
        let prev = [cur_x, cur_y];
        let b = cmd.as_bytes();
        let mut p = 0usize;
        let mut op_code: Option<u32> = None;
        while p < b.len() {
            let s = p + 1;
            let mut e = s;
            while e < b.len() && (b[e].is_ascii_digit() || matches!(b[e], b'+' | b'-')) {
                e += 1;
            }
            let bad = || format!("unsupported Gerber command '{cmd}'");
            let v: i64 = cmd.get(s..e).and_then(|t| t.parse().ok()).ok_or_else(bad)?;
            match b[p] {
                b'X' => cur_x = (v as f64) / 10_f64.powi(x_dec as i32) * unit_scale,
                b'Y' => cur_y = (v as f64) / 10_f64.powi(y_dec as i32) * unit_scale,
                b'D' if (1..=3).contains(&v) => op_code = Some(v as u32),
                _ => return Err(bad()),
            }
            p = e;
        }
        if op_code.is_none() {
            return Err(format!("Gerber coordinate without D01/D02/D03: '{cmd}'"));
        }
        if op_code != Some(2) && !in_region {
            let ap = cur_ap.and_then(|c| apertures.get(&c));
            match (ap.map(|a| &a.shape), op_code) {
                (None, _) => return Err(format!("no defined aperture selected at '{cmd}'")),
                (Some(GerberApertureShape::Circle { .. }), _) | (Some(_), Some(3)) => {}
                _ => return Err(format!("stroke with a non-circular aperture at '{cmd}'")),
            }
        }
        let next = [cur_x, cur_y];
        if in_region {
            match op_code {
                Some(2) => {
                    if cur_region.len() >= 3 {
                        ops.push(ParsedGerberOp::Region {
                            poly: std::mem::take(&mut cur_region),
                            dark,
                        });
                    }
                    cur_region.clear();
                    cur_region.push(next);
                }
                Some(1) => {
                    if cur_region.is_empty() {
                        cur_region.push(prev);
                    }
                    cur_region.push(next);
                }
                _ => return Err(format!("flash inside a G36 region: '{cmd}'")),
            }
        } else {
            match op_code {
                Some(1) => {
                    if let Some(ap) = cur_ap {
                        ops.push(ParsedGerberOp::Stroke {
                            a: prev,
                            b: next,
                            aperture_code: ap,
                            dark,
                        });
                    }
                }
                Some(3) => {
                    if let Some(ap) = cur_ap {
                        ops.push(ParsedGerberOp::Flash {
                            center: next,
                            aperture_code: ap,
                            dark,
                        });
                    }
                }
                _ => {}
            }
        }
    }

    if !saw_format || !saw_unit {
        return Err("Gerber file lacks its %FS or %MO header".to_string());
    }
    Ok(ParsedGerberX2 {
        unit_mm,
        x_dec,
        y_dec,
        has_eof,
        file_attributes,
        apertures,
        ops,
    })
}

// ---------------------------------------------------------------------------
// Independent Excellon NC drill reader
// ---------------------------------------------------------------------------

/// One tool declared in an Excellon drill file.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedDrillTool {
    pub tool_num: usize,
    pub diameter_mm: f64,
    pub plated: Option<bool>,
    pub aper_function: Option<String>,
}

/// One drill hit (circular hole or `G85` oval slot) parsed from an Excellon file.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedDrillHit {
    pub tool_num: usize,
    pub diameter_mm: f64,
    pub plated: Option<bool>,
    pub pos_mm: [f64; 2],
    pub slot_end_mm: Option<[f64; 2]>,
}

/// Complete result of independently parsing an Excellon drill file.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedExcellonDrill {
    pub has_m48: bool,
    pub has_m30: bool,
    pub unit_mm: bool,
    pub file_function: Option<String>,
    pub tools: BTreeMap<usize, ParsedDrillTool>,
    pub hits: Vec<ParsedDrillHit>,
}

fn parse_excellon_xy(token: &str, scale: f64) -> Option<[f64; 2]> {
    let x_pos = token.find('X')?;
    let y_pos = token.find('Y')?;
    if y_pos <= x_pos {
        return None;
    }
    // Without a decimal point the value depends on the zero-suppression mode: refuse to guess.
    let num = |t: &str| -> Option<f64> {
        if t.contains('.') {
            t.trim().parse().ok()
        } else {
            None
        }
    };
    let x = num(&token[x_pos + 1..y_pos])?;
    let y = num(&token[y_pos + 1..])?;
    if x.is_finite() && y.is_finite() {
        Some([x * scale, y * scale])
    } else {
        None
    }
}

/// Independently parses an Excellon NC drill file (`M48` .. `%` .. `M30`).
pub fn parse_excellon_drill(text: &str) -> Result<ParsedExcellonDrill, String> {
    let mut has_m48 = false;
    let mut has_m30 = false;
    let mut in_header = true;
    let mut unit_scale = 1.0_f64;
    let mut unit_mm = true;
    let mut file_function = None;
    let mut cur_plated: Option<bool> = None;
    let mut pending_aper_fn: Option<String> = None;
    let mut tools: BTreeMap<usize, ParsedDrillTool> = BTreeMap::new();
    let mut hits: Vec<ParsedDrillHit> = Vec::new();
    let mut active_tool: Option<usize> = None;

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(comment) = line.strip_prefix(';') {
            let c = comment.trim();
            if let Some(t) = c.strip_prefix("TYPE=") {
                cur_plated = match t.trim().to_ascii_uppercase().as_str() {
                    "PLATED" => Some(true),
                    "NON_PLATED" | "NONPLATED" => Some(false),
                    _ => None,
                };
            } else if let Some(attr) = c.strip_prefix("#@!") {
                let a = attr.trim();
                if let Some(ff) = a.strip_prefix("TF.FileFunction,") {
                    file_function = Some(ff.trim().to_string());
                } else if let Some(af) = a.strip_prefix("TA.AperFunction,") {
                    pending_aper_fn = Some(af.trim().to_string());
                }
            }
            continue;
        }
        if line == "M48" {
            has_m48 = true;
            in_header = true;
            continue;
        }
        if line == "%" {
            in_header = false;
            continue;
        }
        if line == "M30" {
            has_m30 = true;
            break;
        }
        if in_header {
            if line.starts_with("METRIC") {
                unit_scale = 1.0;
                unit_mm = true;
            } else if line.starts_with("INCH") {
                unit_scale = 25.4;
                unit_mm = false;
            } else if let Some(rest) = line.strip_prefix('T') {
                if let Some((num_s, dia_s)) = rest.split_once('C') {
                    let tool_num: usize = num_s
                        .trim()
                        .parse()
                        .map_err(|e| format!("bad Excellon tool number '{line}': {e}"))?;
                    let dia: f64 = dia_s
                        .trim()
                        .parse::<f64>()
                        .map_err(|e| format!("bad Excellon tool dia '{line}': {e}"))?
                        * unit_scale;
                    tools.insert(
                        tool_num,
                        ParsedDrillTool {
                            tool_num,
                            diameter_mm: dia,
                            plated: cur_plated,
                            aper_function: pending_aper_fn.take(),
                        },
                    );
                }
            }
            continue;
        }

        // Body
        if line == "G90" || line == "G05" {
            continue;
        }
        if let Some(rest) = line.strip_prefix('T') {
            if rest.chars().all(|c| c.is_ascii_digit()) {
                active_tool = rest.parse::<usize>().ok();
                continue;
            }
        }
        if line.starts_with('X') {
            let tool_num = active_tool.ok_or_else(|| format!("drill hit before tool: '{line}'"))?;
            let tool = tools
                .get(&tool_num)
                .ok_or_else(|| format!("unknown tool T{tool_num} in '{line}'"))?;
            if let Some((start_s, end_s)) = line.split_once("G85") {
                let a = parse_excellon_xy(start_s, unit_scale)
                    .ok_or_else(|| format!("bad G85 start coord '{line}'"))?;
                let b = parse_excellon_xy(end_s, unit_scale)
                    .ok_or_else(|| format!("bad G85 end coord '{line}'"))?;
                hits.push(ParsedDrillHit {
                    tool_num,
                    diameter_mm: tool.diameter_mm,
                    plated: tool.plated,
                    pos_mm: a,
                    slot_end_mm: Some(b),
                });
            } else {
                let a = parse_excellon_xy(line, unit_scale)
                    .ok_or_else(|| format!("bad drill coord '{line}'"))?;
                hits.push(ParsedDrillHit {
                    tool_num,
                    diameter_mm: tool.diameter_mm,
                    plated: tool.plated,
                    pos_mm: a,
                    slot_end_mm: None,
                });
            }
            continue;
        }
        return Err(format!("unsupported Excellon command '{line}'"));
    }

    Ok(ParsedExcellonDrill {
        has_m48,
        has_m30,
        unit_mm,
        file_function,
        tools,
        hits,
    })
}

// ---------------------------------------------------------------------------
// Analytic X-interval scanline 2D copper union area engine
// ---------------------------------------------------------------------------

/// One elementary 2D shape used by the scanline union area integrator.
#[derive(Debug, Clone)]
enum AreaShape {
    Circle {
        cx: f64,
        cy: f64,
        r: f64,
        dark: bool,
    },
    AxisRect {
        min_x: f64,
        max_x: f64,
        min_y: f64,
        max_y: f64,
        dark: bool,
    },
    Polygon {
        pts: Vec<[f64; 2]>,
        min_y: f64,
        max_y: f64,
        dark: bool,
    },
}

impl AreaShape {
    fn y_bounds(&self) -> (f64, f64) {
        match *self {
            Self::Circle { cy, r, .. } => (cy - r, cy + r),
            Self::AxisRect { min_y, max_y, .. } => (min_y, max_y),
            Self::Polygon { min_y, max_y, .. } => (min_y, max_y),
        }
    }

    fn is_dark(&self) -> bool {
        match *self {
            Self::Circle { dark, .. }
            | Self::AxisRect { dark, .. }
            | Self::Polygon { dark, .. } => dark,
        }
    }

    fn push_x_intervals(&self, y: f64, out: &mut Vec<(f64, f64)>) {
        match self {
            Self::Circle { cx, cy, r, .. } => {
                let dy = y - *cy;
                let d2 = *r * *r - dy * dy;
                if d2 > 0.0 {
                    let dx = d2.sqrt();
                    out.push((*cx - dx, *cx + dx));
                }
            }
            Self::AxisRect {
                min_x,
                max_x,
                min_y,
                max_y,
                ..
            } => {
                if y >= *min_y && y <= *max_y && *max_x > *min_x {
                    out.push((*min_x, *max_x));
                }
            }
            Self::Polygon {
                pts, min_y, max_y, ..
            } => {
                if y < *min_y || y > *max_y || pts.len() < 3 {
                    return;
                }
                let mut xs: Vec<f64> = Vec::new();
                let n = pts.len();
                for k in 0..n {
                    let a = pts[k];
                    let b = pts[(k + 1) % n];
                    if (a[1] > y) != (b[1] > y) {
                        let t = (y - a[1]) / (b[1] - a[1]);
                        xs.push(a[0] + t * (b[0] - a[0]));
                    }
                }
                if xs.len() < 2 {
                    return;
                }
                xs.sort_by(|u, v| u.total_cmp(v));
                for &[x0, x1] in xs.as_chunks::<2>().0 {
                    if x1 > x0 {
                        out.push((x0, x1));
                    }
                }
            }
        }
    }
}

fn push_polygon(shapes: &mut Vec<AreaShape>, pts: Vec<[f64; 2]>, dark: bool) {
    if pts.len() < 3 {
        return;
    }
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for &p in &pts {
        min_y = min_y.min(p[1]);
        max_y = max_y.max(p[1]);
    }
    if max_y > min_y {
        shapes.push(AreaShape::Polygon {
            pts,
            min_y,
            max_y,
            dark,
        });
    }
}

fn push_rotated_rect(
    shapes: &mut Vec<AreaShape>,
    center: [f64; 2],
    w: f64,
    h: f64,
    rot_deg: f64,
    dark: bool,
) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let r_mod = ((rot_deg % 180.0) + 180.0) % 180.0;
    if r_mod < 1e-6 || (180.0 - r_mod) < 1e-6 {
        shapes.push(AreaShape::AxisRect {
            min_x: center[0] - 0.5 * w,
            max_x: center[0] + 0.5 * w,
            min_y: center[1] - 0.5 * h,
            max_y: center[1] + 0.5 * h,
            dark,
        });
        return;
    }
    if (r_mod - 90.0).abs() < 1e-6 {
        shapes.push(AreaShape::AxisRect {
            min_x: center[0] - 0.5 * h,
            max_x: center[0] + 0.5 * h,
            min_y: center[1] - 0.5 * w,
            max_y: center[1] + 0.5 * w,
            dark,
        });
        return;
    }
    let hw = 0.5 * w;
    let hh = 0.5 * h;
    let (s, c) = rot_deg.to_radians().sin_cos();
    let pts: Vec<[f64; 2]> = [[-hw, -hh], [hw, -hh], [hw, hh], [-hw, hh]]
        .iter()
        .map(|&[lx, ly]| [center[0] + lx * c - ly * s, center[1] + lx * s + ly * c])
        .collect();
    push_polygon(shapes, pts, dark);
}

fn push_capsule(shapes: &mut Vec<AreaShape>, a: [f64; 2], b: [f64; 2], dia: f64, dark: bool) {
    let r = 0.5 * dia;
    if r <= 0.0 {
        return;
    }
    shapes.push(AreaShape::Circle {
        cx: a[0],
        cy: a[1],
        r,
        dark,
    });
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let len = dx.hypot(dy);
    if len <= 1e-9 {
        return;
    }
    shapes.push(AreaShape::Circle {
        cx: b[0],
        cy: b[1],
        r,
        dark,
    });
    let nx = -dy / len * r;
    let ny = dx / len * r;
    push_polygon(
        shapes,
        vec![
            [a[0] + nx, a[1] + ny],
            [b[0] + nx, b[1] + ny],
            [b[0] - nx, b[1] - ny],
            [a[0] - nx, a[1] - ny],
        ],
        dark,
    );
}

fn push_obround(
    shapes: &mut Vec<AreaShape>,
    center: [f64; 2],
    w: f64,
    h: f64,
    rot_deg: f64,
    dark: bool,
) {
    let dia = w.min(h);
    let half = 0.5 * (w - h).abs();
    if half <= 1e-9 {
        shapes.push(AreaShape::Circle {
            cx: center[0],
            cy: center[1],
            r: 0.5 * dia,
            dark,
        });
        return;
    }
    let ang = if w >= h { rot_deg } else { rot_deg + 90.0 };
    let (s, c) = ang.to_radians().sin_cos();
    let a = [center[0] - half * c, center[1] - half * s];
    let b = [center[0] + half * c, center[1] + half * s];
    push_capsule(shapes, a, b, dia, dark);
}

fn push_round_rect(
    shapes: &mut Vec<AreaShape>,
    center: [f64; 2],
    w: f64,
    h: f64,
    r: f64,
    rot_deg: f64,
    dark: bool,
) {
    let rc = r.min(0.5 * w.min(h)).max(0.0);
    if rc < 1e-6 {
        push_rotated_rect(shapes, center, w, h, rot_deg, dark);
        return;
    }
    push_rotated_rect(shapes, center, w, (h - 2.0 * rc).max(0.0), rot_deg, dark);
    push_rotated_rect(shapes, center, (w - 2.0 * rc).max(0.0), h, rot_deg, dark);
    let cx = (0.5 * w - rc).max(0.0);
    let cy = (0.5 * h - rc).max(0.0);
    let (s, c) = rot_deg.to_radians().sin_cos();
    for (lx, ly) in [(cx, cy), (-cx, cy), (-cx, -cy), (cx, -cy)] {
        shapes.push(AreaShape::Circle {
            cx: center[0] + lx * c - ly * s,
            cy: center[1] + lx * s + ly * c,
            r: rc,
            dark,
        });
    }
}

fn merge_intervals(mut raw: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    if raw.is_empty() {
        return raw;
    }
    raw.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut merged = Vec::with_capacity(raw.len());
    let mut cur = raw[0];
    for &(s, e) in raw.iter().skip(1) {
        if s <= cur.1 {
            if e > cur.1 {
                cur.1 = e;
            }
        } else {
            merged.push(cur);
            cur = (s, e);
        }
    }
    merged.push(cur);
    merged
}

fn subtract_intervals(base: Vec<(f64, f64)>, cuts: &[(f64, f64)]) -> Vec<(f64, f64)> {
    if base.is_empty() || cuts.is_empty() {
        return base;
    }
    let mut cur = base;
    for &(cs, ce) in cuts {
        let mut next = Vec::with_capacity(cur.len());
        for (bs, be) in cur {
            if ce <= bs || cs >= be {
                next.push((bs, be));
            } else {
                if cs > bs {
                    next.push((bs, cs));
                }
                if ce < be {
                    next.push((ce, be));
                }
            }
        }
        cur = next;
    }
    cur
}

/// Painted area `[mm^2]` and its centroid `[mm]`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct PaintedArea {
    area_mm2: f64,
    centroid_mm: [f64; 2],
}

fn integrate_union(shapes: &[AreaShape], dy_mm: f64) -> PaintedArea {
    if shapes.is_empty() {
        return PaintedArea::default();
    }
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut bounds: Vec<(f64, f64)> = Vec::with_capacity(shapes.len());
    for s in shapes {
        let (y0, y1) = s.y_bounds();
        min_y = min_y.min(y0);
        max_y = max_y.max(y1);
        bounds.push((y0, y1));
    }
    if !min_y.is_finite() || max_y <= min_y {
        return PaintedArea::default();
    }
    let span = max_y - min_y;
    let step = dy_mm.clamp(0.005, 0.05).max(span / 8000.0);
    let n_rows = (span / step).ceil().max(1.0) as usize;
    let actual_dy = span / (n_rows as f64);

    let has_clear = shapes.iter().any(|s| !s.is_dark());
    let (mut area, mut mx, mut my) = (0.0_f64, 0.0_f64, 0.0_f64);
    let mut by_start: Vec<usize> = (0..shapes.len()).collect();
    by_start.sort_by(|&i, &j| bounds[i].0.total_cmp(&bounds[j].0));
    let mut next_start = 0usize;
    let mut live: Vec<usize> = Vec::new();

    for row in 0..n_rows {
        let y = min_y + (row as f64 + 0.5) * actual_dy;
        let live_before = live.len();
        while next_start < by_start.len() && bounds[by_start[next_start]].0 <= y {
            live.push(by_start[next_start]);
            next_start += 1;
        }
        let grew = live.len() > live_before;
        live.retain(|&i| bounds[i].1 >= y);

        let mut painted: Vec<(f64, f64)> = Vec::new();
        if has_clear {
            // Clear polarity (%LPC*%) erases only what was painted before it: keep file order.
            if grew {
                live.sort_unstable();
            }
            for &i in &live {
                let mut iv = Vec::new();
                shapes[i].push_x_intervals(y, &mut iv);
                if shapes[i].is_dark() {
                    painted.append(&mut iv);
                    painted = merge_intervals(painted);
                } else {
                    painted = subtract_intervals(painted, &merge_intervals(iv));
                }
            }
        } else {
            for &i in &live {
                shapes[i].push_x_intervals(y, &mut painted);
            }
            painted = merge_intervals(painted);
        }
        for (x0, x1) in painted {
            let da = (x1 - x0) * actual_dy;
            area += da;
            mx += da * 0.5 * (x0 + x1);
            my += da * y;
        }
    }
    if area <= 0.0 {
        return PaintedArea::default();
    }
    PaintedArea {
        area_mm2: area,
        centroid_mm: [mx / area, my / area],
    }
}

/// Scanline pitch `[mm]` of the area integrals.
const AREA_SCANLINE_MM: f64 = 0.015;

/// Computes the 2D painted copper union area `[mm^2]` of a parsed Gerber X2 layer.
pub fn compute_gerber_copper_area_mm2(parsed: &ParsedGerberX2) -> f64 {
    gerber_painted_area(parsed).area_mm2
}

fn gerber_painted_area(parsed: &ParsedGerberX2) -> PaintedArea {
    let mut shapes: Vec<AreaShape> = Vec::new();
    for op in &parsed.ops {
        match op {
            ParsedGerberOp::Flash {
                center,
                aperture_code,
                dark,
            } => {
                let Some(ap) = parsed.apertures.get(aperture_code) else {
                    continue;
                };
                match &ap.shape {
                    GerberApertureShape::Circle { dia_mm } => {
                        shapes.push(AreaShape::Circle {
                            cx: center[0],
                            cy: center[1],
                            r: 0.5 * dia_mm,
                            dark: *dark,
                        });
                    }
                    GerberApertureShape::Rect { w_mm, h_mm } => {
                        push_rotated_rect(&mut shapes, *center, *w_mm, *h_mm, 0.0, *dark);
                    }
                    GerberApertureShape::Obround { w_mm, h_mm } => {
                        push_obround(&mut shapes, *center, *w_mm, *h_mm, 0.0, *dark);
                    }
                    GerberApertureShape::Macro { primitives, .. } => {
                        for prim in primitives {
                            match prim {
                                MacroPrimitive::Circle {
                                    exposure,
                                    dia_mm,
                                    cx_mm,
                                    cy_mm,
                                } => {
                                    shapes.push(AreaShape::Circle {
                                        cx: center[0] + cx_mm,
                                        cy: center[1] + cy_mm,
                                        r: 0.5 * dia_mm,
                                        dark: *dark && *exposure,
                                    });
                                }
                                MacroPrimitive::CenterRect {
                                    exposure,
                                    w_mm,
                                    h_mm,
                                    cx_mm,
                                    cy_mm,
                                    rot_deg,
                                } => {
                                    push_rotated_rect(
                                        &mut shapes,
                                        [center[0] + cx_mm, center[1] + cy_mm],
                                        *w_mm,
                                        *h_mm,
                                        *rot_deg,
                                        *dark && *exposure,
                                    );
                                }
                                MacroPrimitive::Outline { exposure, pts } => {
                                    let shifted: Vec<[f64; 2]> = pts
                                        .iter()
                                        .map(|p| [center[0] + p[0], center[1] + p[1]])
                                        .collect();
                                    push_polygon(&mut shapes, shifted, *dark && *exposure);
                                }
                            }
                        }
                    }
                }
            }
            ParsedGerberOp::Stroke {
                a,
                b,
                aperture_code,
                dark,
            } => {
                let Some(ap) = parsed.apertures.get(aperture_code) else {
                    continue;
                };
                if let GerberApertureShape::Circle { dia_mm } = ap.shape {
                    push_capsule(&mut shapes, *a, *b, dia_mm, *dark);
                }
            }
            ParsedGerberOp::Region { poly, dark } => {
                push_polygon(&mut shapes, poly.clone(), *dark);
            }
        }
    }
    integrate_union(&shapes, AREA_SCANLINE_MM)
}

// ---------------------------------------------------------------------------
// Reference copper area & drill counts computed directly from PcbDoc
// ---------------------------------------------------------------------------

fn doc_flip_layer(layer: &str, is_bottom: bool) -> String {
    if !is_bottom {
        return layer.to_string();
    }
    if let Some(rest) = layer.strip_prefix("F.") {
        format!("B.{rest}")
    } else if let Some(rest) = layer.strip_prefix("B.") {
        format!("F.{rest}")
    } else {
        layer.to_string()
    }
}

fn doc_pad_on_copper_layer(
    pad: &DocPad,
    is_bottom: bool,
    target_layer: &str,
    cu_layers: &[String],
) -> bool {
    if pad.kind == PadKind::NpThruHole {
        return false;
    }
    let defaults: &[&str] = match pad.kind {
        PadKind::Smd => &["F.Cu"],
        PadKind::ThruHole => &["*.Cu"],
        PadKind::NpThruHole => &[],
    };
    let check = |raw: &str| -> bool {
        if raw == "*.Cu" {
            cu_layers.iter().any(|l| l == target_layer)
        } else {
            doc_flip_layer(raw, is_bottom) == target_layer
        }
    };
    if pad.layers.is_empty() {
        defaults.iter().any(|l| check(l))
    } else {
        pad.layers.iter().any(|l| check(l))
    }
}

fn doc_part_local_to_world(part: &DocPart, lx: f64, ly: f64) -> [f64; 2] {
    let is_bottom = part.side == BoardSide::Bottom;
    let mx = if is_bottom { -lx } else { lx };
    let (s, c) = part.rot.to_radians().sin_cos();
    [part.x + mx * c - ly * s, part.y + mx * s + ly * c]
}

fn doc_pad_copper_center(part: &DocPart, pad: &DocPad) -> [f64; 2] {
    let [ox, oy] = pad_drill_offset(pad).unwrap_or([0.0, 0.0]);
    let (s, c) = pad.rot.to_radians().sin_cos();
    doc_part_local_to_world(part, pad.x + ox * c - oy * s, pad.y + ox * s + oy * c)
}

fn doc_pad_rot_deg(part: &DocPart, pad: &DocPad) -> f64 {
    let is_bottom = part.side == BoardSide::Bottom;
    let r = if is_bottom {
        part.rot - pad.rot
    } else {
        part.rot + pad.rot
    };
    ((r % 360.0) + 360.0) % 360.0
}

/// Points on the true arc `a -> mid -> b` with a chord error of at most 1 um, computed here so the
/// reference does not inherit the arc tessellation of the Gerber writer.
fn reference_arc_points(a: [f64; 2], mid: [f64; 2], b: [f64; 2]) -> Option<Vec<[f64; 2]>> {
    let (bx, by) = (mid[0] - a[0], mid[1] - a[1]);
    let (cx, cy) = (b[0] - a[0], b[1] - a[1]);
    let d = 2.0 * (bx * cy - by * cx);
    if d.abs() < 1e-10 {
        return None;
    }
    let (b2, c2) = (bx * bx + by * by, cx * cx + cy * cy);
    let (ux, uy) = ((cy * b2 - by * c2) / d, (bx * c2 - cx * b2) / d);
    let r = ux.hypot(uy);
    let centre = [a[0] + ux, a[1] + uy];
    let angle = |p: [f64; 2]| (p[1] - centre[1]).atan2(p[0] - centre[0]);
    let t0 = angle(a);
    // `d > 0` means a -> mid -> b turns left, i.e. the arc runs counter-clockwise.
    let ccw = (angle(b) - t0).rem_euclid(TAU);
    let sweep = if d > 0.0 { ccw } else { ccw - TAU };
    let max_step = 2.0 * (1.0 - (1e-3 / r).min(1.0)).acos();
    let n = (sweep.abs() / max_step).ceil().clamp(8.0, 4096.0) as usize;
    Some(
        (0..=n)
            .map(|k| {
                let t = t0 + sweep * (k as f64) / (n as f64);
                [centre[0] + r * t.cos(), centre[1] + r * t.sin()]
            })
            .collect(),
    )
}

/// Computes the reference 2D copper union area `[mm^2]` of one copper layer directly
/// from the source [`PcbDoc`] (pads, vias, tracks, and filled copper pour zones).
pub fn compute_doc_copper_area_mm2(doc: &PcbDoc, layer_name: &str) -> f64 {
    doc_painted_area(doc, layer_name).area_mm2
}

fn doc_painted_area(doc: &PcbDoc, layer_name: &str) -> PaintedArea {
    let cu_layers = doc.board.stackup.copper_layer_names();
    let Some(layer_idx) = cu_layers.iter().position(|l| l == layer_name) else {
        return PaintedArea::default();
    };
    let mut shapes: Vec<AreaShape> = Vec::new();

    for part in &doc.parts {
        let Some(fp) = doc.footprints.get(&part.footprint_ref) else {
            continue;
        };
        let is_bottom = part.side == BoardSide::Bottom;
        for pad in &fp.pads {
            if !doc_pad_on_copper_layer(pad, is_bottom, layer_name, &cu_layers) {
                continue;
            }
            let center = doc_pad_copper_center(part, pad);
            let rot = doc_pad_rot_deg(part, pad);
            match pad.shape {
                PadShape::Circle => {
                    shapes.push(AreaShape::Circle {
                        cx: center[0],
                        cy: center[1],
                        r: 0.5 * pad.w.max(pad.h),
                        dark: true,
                    });
                }
                PadShape::Rect => {
                    push_rotated_rect(&mut shapes, center, pad.w, pad.h, rot, true);
                }
                PadShape::RoundRect => {
                    let w = pad.w;
                    let h = pad.h;
                    let rc = pad.roundrect_ratio.unwrap_or(0.25) * w.min(h);
                    push_round_rect(&mut shapes, center, w, h, rc, rot, true);
                }
                PadShape::Oval => {
                    push_obround(&mut shapes, center, pad.w, pad.h, rot, true);
                }
            }
        }
    }

    for via in &doc.vias {
        let fi = cu_layers.iter().position(|l| l == &via.from).unwrap_or(0);
        let ti = cu_layers
            .iter()
            .position(|l| l == &via.to)
            .unwrap_or(cu_layers.len().saturating_sub(1));
        let (lo, hi) = (fi.min(ti), fi.max(ti));
        if layer_idx >= lo && layer_idx <= hi {
            shapes.push(AreaShape::Circle {
                cx: via.x,
                cy: via.y,
                r: 0.5 * via.dia,
                dark: true,
            });
        }
    }

    for tr in &doc.tracks {
        if tr.layer != layer_name {
            continue;
        }
        let w = tr.width;
        if let Some(mid) = tr.arc_mid {
            if let Some(pts) = reference_arc_points(tr.a, mid, tr.b) {
                for seg in pts.windows(2) {
                    push_capsule(&mut shapes, seg[0], seg[1], w, true);
                }
                continue;
            }
        }
        push_capsule(&mut shapes, tr.a, tr.b, w, true);
    }

    for z in &doc.zones {
        if z.layer != layer_name {
            continue;
        }
        if let Some(fills) = &z.fill {
            for poly in fills {
                push_polygon(&mut shapes, poly.clone(), true);
            }
        }
    }

    integrate_union(&shapes, AREA_SCANLINE_MM)
}

/// Expected plated (PTH) and non-plated (NPTH) drill hole counts in a [`PcbDoc`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DocDrillCounts {
    pub pth: usize,
    pub npth: usize,
    pub oval_slots: usize,
}

/// Counts plated (PTH) and non-plated (NPTH) drill hits directly from [`PcbDoc`].
pub fn count_doc_drills(doc: &PcbDoc) -> DocDrillCounts {
    let mut pth = doc.vias.len();
    let mut npth = 0usize;
    let mut oval_slots = 0usize;

    for part in &doc.parts {
        if let Some(fp) = doc.footprints.get(&part.footprint_ref) {
            for pad in &fp.pads {
                match pad.kind {
                    PadKind::Smd => {}
                    PadKind::ThruHole => {
                        pth += 1;
                        if pad_drill_oval(pad).is_some() {
                            oval_slots += 1;
                        }
                    }
                    PadKind::NpThruHole => {
                        npth += 1;
                        if pad_drill_oval(pad).is_some() {
                            oval_slots += 1;
                        }
                    }
                }
            }
        }
    }
    for cut in &doc.board.cutouts {
        if cut.kind == CutoutKind::Hole && cut.center.is_some() && cut.dia.is_some() {
            if cut.plated {
                pth += 1;
            } else {
                npth += 1;
            }
        }
    }

    DocDrillCounts {
        pth,
        npth,
        oval_slots,
    }
}

/// Relative copper-area mismatch `[%]` between two values (`0.0` if both are effectively zero).
pub fn relative_area_diff_pct(gerber_mm2: f64, doc_mm2: f64) -> f64 {
    let denom = doc_mm2.max(gerber_mm2);
    if denom <= 1e-9 {
        0.0
    } else {
        (gerber_mm2 - doc_mm2).abs() / denom * 100.0
    }
}

// ---------------------------------------------------------------------------
// Read-back verification of a generated fabrication package
// ---------------------------------------------------------------------------

/// Largest accepted copper-area difference between a written Gerber layer and the document `[%]`.
pub const MAX_COPPER_AREA_DIFF_PCT: f64 = 0.5;
/// Largest accepted copper-centroid shift `[mm]`; catches mirrored or shifted layers, whose area
/// alone would still match.
const MAX_CENTROID_SHIFT_MM: f64 = 0.05;
/// Excellon coordinates carry 4 decimals and tool diameters are rounded to 1 um.
const DRILL_POS_TOL_MM: f64 = 2e-4;
const DRILL_DIA_TOL_MM: f64 = 6e-4;

/// Copper area of one layer: read back from the Gerber text vs computed from the document.
#[derive(Debug, Clone, PartialEq)]
pub struct CopperAreaCheck {
    pub layer: String,
    pub file: String,
    pub gerber_mm2: f64,
    pub doc_mm2: f64,
    pub diff_pct: f64,
}

/// Successful result of [`verify_fab_readback`].
#[derive(Debug, Clone, PartialEq)]
pub struct FabReadback {
    pub copper: Vec<CopperAreaCheck>,
    pub gerber_files_read: usize,
    pub pth_read: usize,
    pub npth_read: usize,
    pub doc_drills: DocDrillCounts,
}

struct ExpectedDrill {
    a: [f64; 2],
    b: [f64; 2],
    dia: f64,
}

fn expected_drills(doc: &PcbDoc, plated: bool) -> Vec<ExpectedDrill> {
    let round = |p: [f64; 2], dia: f64| ExpectedDrill { a: p, b: p, dia };
    let mut out = Vec::new();
    if plated {
        out.extend(doc.vias.iter().map(|v| round([v.x, v.y], v.drill)));
    }
    let kind = if plated {
        PadKind::ThruHole
    } else {
        PadKind::NpThruHole
    };
    for part in &doc.parts {
        let Some(fp) = doc.footprints.get(&part.footprint_ref) else {
            continue;
        };
        for pad in fp.pads.iter().filter(|p| p.kind == kind) {
            let c = doc_part_local_to_world(part, pad.x, pad.y);
            if let Some([w, h]) = pad_drill_oval(pad) {
                let half = if w >= h {
                    [0.5 * (w - h), 0.0]
                } else {
                    [0.0, 0.5 * (h - w)]
                };
                let d = rotate_about_origin(half, doc_pad_rot_deg(part, pad));
                out.push(ExpectedDrill {
                    a: [c[0] - d[0], c[1] - d[1]],
                    b: [c[0] + d[0], c[1] + d[1]],
                    dia: w.min(h),
                });
            } else {
                out.push(round(c, pad.drill.unwrap_or(0.0)));
            }
        }
    }
    for cut in &doc.board.cutouts {
        if let (CutoutKind::Hole, Some(c), Some(dia)) = (cut.kind, cut.center, cut.dia) {
            if cut.plated == plated {
                out.push(round(c, dia));
            }
        }
    }
    out
}

/// Pairs every expected hole with exactly one read hit (position, slot end, diameter, plating).
fn check_drill_file(doc: &PcbDoc, text: &str, plated: bool, errors: &mut Vec<String>) -> usize {
    let label = if plated { "PTH" } else { "NPTH" };
    let parsed = match parse_excellon_drill(text) {
        Ok(p) => p,
        Err(e) => {
            errors.push(format!("{label} drill file: {e}"));
            return 0;
        }
    };
    if !(parsed.has_m48 && parsed.has_m30) {
        errors.push(format!("{label} drill file: missing M48 or M30"));
    }
    let expected = expected_drills(doc, plated);
    if parsed.hits.len() != expected.len() {
        errors.push(format!(
            "{label} drill file: {} hole(s) read back, {} in the document",
            parsed.hits.len(),
            expected.len()
        ));
    }
    let cell = |p: [f64; 2]| ((p[0] * 100.0).floor() as i64, (p[1] * 100.0).floor() as i64);
    let mut grid: BTreeMap<(i64, i64), Vec<ParsedDrillHit>> = BTreeMap::new();
    for h in &parsed.hits {
        let end = h.slot_end_mm.unwrap_or(h.pos_mm);
        let mid = [0.5 * (h.pos_mm[0] + end[0]), 0.5 * (h.pos_mm[1] + end[1])];
        grid.entry(cell(mid)).or_default().push(h.clone());
    }
    let near = |p: [f64; 2], q: [f64; 2]| {
        (p[0] - q[0]).abs() <= DRILL_POS_TOL_MM && (p[1] - q[1]).abs() <= DRILL_POS_TOL_MM
    };
    let mut unmatched = 0usize;
    for e in &expected {
        let (ci, cj) = cell([0.5 * (e.a[0] + e.b[0]), 0.5 * (e.a[1] + e.b[1])]);
        let mut found = false;
        'cells: for i in ci - 1..=ci + 1 {
            for j in cj - 1..=cj + 1 {
                let Some(hits) = grid.get_mut(&(i, j)) else {
                    continue;
                };
                let pos = hits.iter().position(|h| {
                    let end = h.slot_end_mm.unwrap_or(h.pos_mm);
                    h.plated == Some(plated)
                        && (h.diameter_mm - e.dia).abs() <= DRILL_DIA_TOL_MM
                        && ((near(h.pos_mm, e.a) && near(end, e.b))
                            || (near(h.pos_mm, e.b) && near(end, e.a)))
                });
                if let Some(k) = pos {
                    hits.swap_remove(k);
                    found = true;
                    break 'cells;
                }
            }
        }
        unmatched += usize::from(!found);
    }
    if unmatched > 0 {
        errors.push(format!(
            "{label} drill file: {unmatched} document hole(s) without a matching hit"
        ));
    }
    parsed.hits.len()
}

/// Reads the written Gerber and Excellon texts back and compares them with the document: copper
/// area per layer (at most [`MAX_COPPER_AREA_DIFF_PCT`]), copper centroid, and every drill hole.
/// Returns every discrepancy when the files do not represent the document.
pub fn verify_fab_readback(
    doc: &PcbDoc,
    gerber_layers: &BTreeMap<String, String>,
    pth_drill: &str,
    npth_drill: &str,
) -> Result<FabReadback, Vec<String>> {
    let mut errors = Vec::new();
    let mut parsed: Vec<(&String, ParsedGerberX2)> = Vec::new();
    for (file, text) in gerber_layers {
        match parse_gerber_x2(text) {
            Ok(p) if p.has_eof => parsed.push((file, p)),
            Ok(_) => errors.push(format!("{file}: missing M02")),
            Err(e) => errors.push(format!("{file}: {e}")),
        }
    }

    let mut copper = Vec::new();
    for (idx, layer) in doc.board.stackup.copper_layer_names().iter().enumerate() {
        // The layer is identified by what the file says about itself, not by its name.
        let tag = format!("L{}", idx + 1);
        let mut matching = parsed.iter().filter(|(_, p)| {
            p.file_attributes
                .get("FileFunction")
                .is_some_and(|f| f.len() >= 2 && f[0] == "Copper" && f[1] == tag)
        });
        let (Some((file, p)), None) = (matching.next(), matching.next()) else {
            errors.push(format!("{layer}: expected exactly one Copper,{tag} file"));
            continue;
        };
        let (got, want) = (gerber_painted_area(p), doc_painted_area(doc, layer));
        let diff_pct = relative_area_diff_pct(got.area_mm2, want.area_mm2);
        if diff_pct > MAX_COPPER_AREA_DIFF_PCT {
            errors.push(format!(
                "{layer} ({file}): copper area {:.4} mm2 read back, {:.4} mm2 in the document ({diff_pct:.3} %)",
                got.area_mm2, want.area_mm2
            ));
        }
        let shift = (got.centroid_mm[0] - want.centroid_mm[0])
            .hypot(got.centroid_mm[1] - want.centroid_mm[1]);
        if shift > MAX_CENTROID_SHIFT_MM {
            errors.push(format!(
                "{layer} ({file}): copper centroid is shifted by {shift:.3} mm"
            ));
        }
        copper.push(CopperAreaCheck {
            layer: layer.clone(),
            file: (*file).clone(),
            gerber_mm2: got.area_mm2,
            doc_mm2: want.area_mm2,
            diff_pct,
        });
    }

    let pth_read = check_drill_file(doc, pth_drill, true, &mut errors);
    let npth_read = check_drill_file(doc, npth_drill, false, &mut errors);
    if errors.is_empty() {
        Ok(FabReadback {
            copper,
            gerber_files_read: parsed.len(),
            pth_read,
            npth_read,
            doc_drills: count_doc_drills(doc),
        })
    } else {
        Err(errors)
    }
}
