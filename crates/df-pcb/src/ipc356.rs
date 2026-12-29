//! IPC-D-356A Bare Board Electrical Test Netlist exporter and independent parser (UR.1).
//!
//! Produces deterministic metric (`P  UNITS CUST 1`, millimetres and degrees) fixed-column
//! IPC-D-356A records covering:
//! - `317`: Plated through-hole (PTH) component pads and vias (`A00`, `DxxxxP`)
//! - `327`: Surface-mount (SMD) pads (`Ann` = copper layer number: `A01` top, `A02` bottom on 2 layers)
//! - `367`: Non-plated through-hole (NPTH) pads and unplated circular board holes (`DxxxxU`)
//! - `NNAME`: Deterministic alias declarations whenever a net name does not fit the 14 printable
//!   ASCII columns unchanged (too long, non-ASCII, or clashing with a reserved token)
//! - `C  NOTE`: every value that a fixed-width field cannot hold (also in [`Ipc356Summary::notes`])
//! - `999`: End-of-file terminator

use crate::doc::{CutoutKind, DocPad, DocPart, PcbDoc};
use crate::footprint::PadKind;
use crate::placement::BoardSide;
use df_core::DfError;
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// Maximum inline net-name width in standard IPC-D-356 columns 4..=17.
const IPC_NET_COL_WIDTH: usize = 14;

/// Sanitizes an arbitrary string to printable ASCII suitable for IPC-D-356 fixed columns.
fn sanitize_ascii(raw: &str) -> String {
    raw.chars()
        .map(|c| if c.is_ascii_graphic() { c } else { '_' })
        .collect()
}

/// ASCII spelling that keeps different names different (a space becomes `_u0020`).
fn escape_ascii(raw: &str) -> String {
    let mut out = String::new();
    for c in raw.chars() {
        if c.is_ascii_graphic() {
            out.push(c);
        } else {
            let _ = write!(out, "_u{:04X}", c as u32);
        }
    }
    out
}

/// `true` when a net name can be written into the 14-column field without changing it.
fn fits_net_column(net: &str) -> bool {
    net != "N/C"
        && net.len() <= IPC_NET_COL_WIDTH
        && net.chars().all(|c| c.is_ascii_graphic())
        && !net.starts_with("NNAME")
}

fn pad_left_trunc(raw: &str, width: usize) -> String {
    let s = sanitize_ascii(raw);
    let mut out: String = s.chars().take(width).collect();
    while out.len() < width {
        out.push(' ');
    }
    out
}

fn format_signed_um(mm: f64) -> String {
    let um = (mm * 1000.0).round() as i64;
    let sign = if um < 0 { '-' } else { '+' };
    let mag = um.unsigned_abs().min(999_999);
    format!("{sign}{mag:06}")
}

fn format_dim_um_4(mm: f64) -> String {
    let um = (mm.max(0.0) * 1000.0).round() as u64;
    format!("{:04}", um.min(9999))
}

fn format_rot_3(deg: f64) -> String {
    let r = (((deg % 360.0) + 360.0) % 360.0).round() as u64 % 360;
    format!("{r:03}")
}

fn part_local_to_world(part: &DocPart, lx: f64, ly: f64) -> [f64; 2] {
    let is_bottom = part.side == BoardSide::Bottom;
    let mx = if is_bottom { -lx } else { lx };
    let rad = part.rot.to_radians();
    let (s, c) = rad.sin_cos();
    [part.x + mx * c - ly * s, part.y + mx * s + ly * c]
}

fn pad_world_rot_deg(part: &DocPart, pad: &DocPad) -> f64 {
    let is_bottom = part.side == BoardSide::Bottom;
    let r = if is_bottom {
        part.rot - pad.rot
    } else {
        part.rot + pad.rot
    };
    ((r % 360.0) + 360.0) % 360.0
}

/// Solder-mask *coverage* code: `S0` none, `S1` primary side covered, `S2` secondary, `S3` both.
/// A pad listed on a mask layer is an opening, so that side is not covered.
fn pad_mask_code(pad: &DocPad, is_bottom: bool) -> &'static str {
    let open = |side: &str, smd_default: bool| {
        if pad.layers.is_empty() {
            pad.kind != PadKind::Smd || smd_default
        } else {
            pad.layers.iter().any(|l| l == "*.Mask" || l == side)
        }
    };
    let (near, far) = (open("F.Mask", true), open("B.Mask", false));
    let (top_open, bottom_open) = if is_bottom { (far, near) } else { (near, far) };
    match (top_open, bottom_open) {
        (true, true) => "S0",
        (false, true) => "S1",
        (true, false) => "S2",
        (false, false) => "S3",
    }
}

/// Access code of a surface-mount pad: number of the copper layer it sits on (1 = top).
fn smd_access_code(pad: &DocPad, is_bottom: bool, n_cu: usize) -> String {
    let on = |layer: &str| pad.layers.iter().any(|l| l == layer);
    let on_back = on("B.Cu") && !on("F.Cu");
    let layer = if on_back != is_bottom { n_cu } else { 1 };
    format!("A{layer:02}")
}

#[derive(Debug, Clone)]
struct RawIpcRecord {
    rec_type: &'static str,
    /// `None` = not connected (`N/C`).
    net: Option<String>,
    refdes: String,
    pin: String,
    drill_mm: Option<f64>,
    plated: Option<bool>,
    access: String,
    x_mm: f64,
    y_mm: f64,
    w_mm: f64,
    h_mm: f64,
    rot_deg: f64,
    mask: &'static str,
}

/// Summary statistics for an exported IPC-D-356A netlist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ipc356Summary {
    pub total_records: usize,
    pub pth_records: usize,
    pub smd_records: usize,
    pub npth_records: usize,
    pub distinct_nets: usize,
    /// Values that did not fit their fixed-width field (also written as `C  NOTE` lines).
    pub notes: Vec<String>,
}

/// Exports a deterministic metric (`P  UNITS CUST 1`) IPC-D-356A netlist from a [`PcbDoc`].
pub fn export_doc_ipc356(doc: &PcbDoc) -> Result<(String, Ipc356Summary), Vec<DfError>> {
    doc.validate()?;

    let n_cu = doc.board.stackup.copper_layer_names().len();
    // Net references are case-insensitive in the document; the netlist must use one spelling.
    let canonical: BTreeMap<String, &str> = doc
        .nets
        .iter()
        .map(|n| (n.name.trim().to_ascii_lowercase(), n.name.trim()))
        .collect();
    let net_name = |raw: &str| -> Option<String> {
        let t = raw.trim();
        if t.is_empty() {
            return None;
        }
        let known = canonical.get(&t.to_ascii_lowercase()).copied();
        Some(known.unwrap_or(t).to_string())
    };
    let mut records: Vec<RawIpcRecord> = Vec::new();

    // 1. Placed component pads (SMD, PTH, NPTH)
    for part in &doc.parts {
        let fp = doc.footprints.get(&part.footprint_ref).ok_or_else(|| {
            vec![DfError::invalid(
                format!("parts.{}.footprint_ref", part.refdes),
                format!("missing footprint '{}'", part.footprint_ref),
            )]
        })?;
        let is_bottom = part.side == BoardSide::Bottom;
        for pad in &fp.pads {
            let world = part_local_to_world(part, pad.x, pad.y);
            let rot = pad_world_rot_deg(part, pad);
            let net = part.pad_nets.get(&pad.num).and_then(|s| net_name(s));
            let mask = pad_mask_code(pad, is_bottom);
            match pad.kind {
                PadKind::Smd => {
                    records.push(RawIpcRecord {
                        rec_type: "327",
                        net,
                        refdes: part.refdes.clone(),
                        pin: pad.num.clone(),
                        drill_mm: None,
                        plated: None,
                        access: smd_access_code(pad, is_bottom, n_cu),
                        x_mm: world[0],
                        y_mm: world[1],
                        w_mm: pad.w,
                        h_mm: pad.h,
                        rot_deg: rot,
                        mask,
                    });
                }
                PadKind::ThruHole => {
                    let drill =
                        pad.drill
                            .filter(|d| d.is_finite() && *d > 0.0)
                            .ok_or_else(|| {
                                vec![DfError::invalid(
                                    format!(
                                        "footprints.{}.pads.{}.drill",
                                        part.footprint_ref, pad.num
                                    ),
                                    "through-hole pad requires finite drill > 0",
                                )]
                            })?;
                    records.push(RawIpcRecord {
                        rec_type: "317",
                        net,
                        refdes: part.refdes.clone(),
                        pin: pad.num.clone(),
                        drill_mm: Some(drill),
                        plated: Some(true),
                        access: "A00".to_string(),
                        x_mm: world[0],
                        y_mm: world[1],
                        w_mm: pad.w,
                        h_mm: pad.h,
                        rot_deg: rot,
                        mask,
                    });
                }
                PadKind::NpThruHole => {
                    let drill =
                        pad.drill
                            .filter(|d| d.is_finite() && *d > 0.0)
                            .ok_or_else(|| {
                                vec![DfError::invalid(
                                    format!(
                                        "footprints.{}.pads.{}.drill",
                                        part.footprint_ref, pad.num
                                    ),
                                    "non-plated through-hole pad requires finite drill > 0",
                                )]
                            })?;
                    records.push(RawIpcRecord {
                        rec_type: "367",
                        net: None,
                        refdes: part.refdes.clone(),
                        pin: pad.num.clone(),
                        drill_mm: Some(drill),
                        plated: Some(false),
                        access: "A00".to_string(),
                        x_mm: world[0],
                        y_mm: world[1],
                        w_mm: pad.w,
                        h_mm: pad.h,
                        rot_deg: rot,
                        mask,
                    });
                }
            }
        }
    }

    // 2. Vias (plated through-hole test points)
    for (idx, via) in doc.vias.iter().enumerate() {
        records.push(RawIpcRecord {
            rec_type: "317",
            net: net_name(&via.net),
            refdes: "VIA".to_string(),
            pin: format!("{}", idx + 1),
            drill_mm: Some(via.drill),
            plated: Some(true),
            access: "A00".to_string(),
            x_mm: via.x,
            y_mm: via.y,
            w_mm: via.dia,
            h_mm: via.dia,
            rot_deg: 0.0,
            mask: "S3", // the mask Gerbers open no via, so both sides are covered
        });
    }

    // 3. Circular board holes (plated -> 317, non-plated -> 367)
    for (idx, cut) in doc.board.cutouts.iter().enumerate() {
        if cut.kind == CutoutKind::Hole {
            if let (Some(c), Some(dia)) = (cut.center, cut.dia) {
                records.push(RawIpcRecord {
                    rec_type: if cut.plated { "317" } else { "367" },
                    net: None,
                    refdes: "MECH".to_string(),
                    pin: format!("{}", idx + 1),
                    drill_mm: Some(dia),
                    plated: Some(cut.plated),
                    access: "A00".to_string(),
                    x_mm: c[0],
                    y_mm: c[1],
                    w_mm: dia,
                    h_mm: dia,
                    rot_deg: 0.0,
                    mask: "S3",
                });
            }
        }
    }

    // Deterministic sort: net, record type, refdes, pin, quantized position
    records.sort_by(|a, b| {
        a.net
            .cmp(&b.net)
            .then_with(|| a.rec_type.cmp(b.rec_type))
            .then_with(|| a.refdes.cmp(&b.refdes))
            .then_with(|| a.pin.cmp(&b.pin))
            .then_with(|| {
                ((a.x_mm * 1000.0).round() as i64).cmp(&((b.x_mm * 1000.0).round() as i64))
            })
            .then_with(|| {
                ((a.y_mm * 1000.0).round() as i64).cmp(&((b.y_mm * 1000.0).round() as i64))
            })
    });

    // Deterministic NNAME aliases for every net name the 14-column field cannot hold unchanged
    let mut aliases: BTreeMap<&str, String> = BTreeMap::new();
    for net in records.iter().filter_map(|r| r.net.as_deref()) {
        if !fits_net_column(net) && !aliases.contains_key(net) {
            let alias = format!("NNAME{:04}", aliases.len() + 1);
            aliases.insert(net, alias);
        }
    }

    let mut notes: Vec<String> = Vec::new();
    for r in &records {
        let who = format!("{}-{}", escape_ascii(&r.refdes), escape_ascii(&r.pin));
        if r.refdes.chars().count() > 6 || r.pin.chars().count() > 4 {
            notes.push(format!("{who}: name truncated to 6+4 columns"));
        }
        for (what, mm) in [
            ("drill", r.drill_mm.unwrap_or(0.0)),
            ("width", r.w_mm),
            ("height", r.h_mm),
        ] {
            if mm > 9.999 {
                notes.push(format!("{who}: {what} {mm:.3} mm written as 9.999 mm"));
            }
        }
        if r.x_mm.abs() > 999.999 || r.y_mm.abs() > 999.999 {
            return Err(vec![DfError::invalid(
                "parts",
                format!("{who}: position is outside the IPC-D-356 range of +-999.999 mm"),
            )]);
        }
    }

    let job_name = sanitize_ascii(&doc.name);
    let job_short = if job_name.is_empty() {
        "DETFORGE_PCB".to_string()
    } else {
        job_name.chars().take(48).collect()
    };

    let mut out = String::new();
    let _ = writeln!(out, "C  DetForge Studio IPC-D-356A Bare Board Netlist");
    let _ = writeln!(out, "C  Board: {}", sanitize_ascii(&doc.name));
    let _ = writeln!(out, "C  Units: Metric (mm, deg)");
    let _ = writeln!(out, "P  JOB   {job_short}");
    let _ = writeln!(out, "P  CODE  00");
    let _ = writeln!(out, "P  UNITS CUST 1");
    let _ = writeln!(out, "P  DIM   N");
    let _ = writeln!(out, "P  VER   IPC-D-356A");
    let _ = writeln!(out, "P  IMAGE PRIMARY");
    for (full, alias) in &aliases {
        let _ = writeln!(out, "P  {alias} {}", escape_ascii(full));
    }
    for note in &notes {
        let _ = writeln!(out, "C  NOTE {note}");
    }

    let mut pth_records = 0usize;
    let mut smd_records = 0usize;
    let mut npth_records = 0usize;
    let mut distinct_nets = std::collections::BTreeSet::new();

    for r in &records {
        match r.rec_type {
            "317" => pth_records += 1,
            "327" => smd_records += 1,
            "367" => npth_records += 1,
            _ => {}
        }
        let net_token = match r.net.as_deref() {
            None => "N/C",
            Some(net) => {
                distinct_nets.insert(net);
                aliases.get(net).map_or(net, String::as_str)
            }
        };
        let net_col = pad_left_trunc(net_token, IPC_NET_COL_WIDTH);
        let ref_col = pad_left_trunc(&r.refdes, 6);
        let pin_col = pad_left_trunc(&r.pin, 4);
        let drill_col = match (r.drill_mm, r.plated) {
            (Some(d), Some(p)) => {
                let flag = if p { 'P' } else { 'U' };
                format!("D{}{flag}", format_dim_um_4(d))
            }
            _ => "      ".to_string(),
        };
        let x_col = format_signed_um(r.x_mm);
        let y_col = format_signed_um(r.y_mm);
        let w_col = format_dim_um_4(r.w_mm);
        let h_col = format_dim_um_4(r.h_mm);
        let rot_col = format_rot_3(r.rot_deg);

        // Standard fixed-column IPC-D-356A line:
        // 1..3: type | 4..17: net | 18..20: spaces | 21..26: refdes | 27: '-' | 28..31: pin | 32: ' '
        // 33..38: DxxxxP/U | 39..41: A00/A01/A02 | 42..49: X+xxxxxx | 50..57: Y+yyyyyy
        // 58..62: Xxxxx | 63..67: Yyyyy | 68..71: Rrrr | 72: ' ' | 73..74: S0..S3
        let _ = writeln!(
            out,
            "{}{}   {}-{} {}{}X{}Y{}X{}Y{}R{} {}",
            r.rec_type,
            net_col,
            ref_col,
            pin_col,
            drill_col,
            r.access,
            x_col,
            y_col,
            w_col,
            h_col,
            rot_col,
            r.mask
        );
    }

    let _ = writeln!(out, "999");

    let distinct_nets = distinct_nets.len();
    Ok((
        out,
        Ipc356Summary {
            total_records: records.len(),
            pth_records,
            smd_records,
            npth_records,
            distinct_nets,
            notes,
        },
    ))
}

// ---------------------------------------------------------------------------
// Independent IPC-D-356A parser (used for verification)
// ---------------------------------------------------------------------------

/// One parsed IPC-D-356A test-point record.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedIpc356Record {
    pub record_type: String,
    pub net: String,
    pub refdes: String,
    pub pin: String,
    pub drill_mm: Option<f64>,
    pub plated: Option<bool>,
    pub access: String,
    pub x_mm: f64,
    pub y_mm: f64,
    pub w_mm: f64,
    pub h_mm: f64,
    pub rot_deg: f64,
    pub mask: String,
}

/// Result of independently parsing an IPC-D-356A file.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedIpc356 {
    pub units_metric: bool,
    pub version: Option<String>,
    pub has_eof_999: bool,
    pub aliases: BTreeMap<String, String>,
    pub records: Vec<ParsedIpc356Record>,
}

/// Independently parses an IPC-D-356A netlist back into structured test-point records.
pub fn parse_ipc356(text: &str) -> Result<ParsedIpc356, String> {
    let mut units_metric = false;
    let mut version = None;
    let mut has_eof_999 = false;
    let mut aliases: BTreeMap<String, String> = BTreeMap::new();
    let mut records = Vec::new();

    for raw in text.lines() {
        let line = raw.trim_end_matches('\r');
        if line.is_empty() || line.starts_with('C') {
            continue;
        }
        if line.trim() == "999" {
            has_eof_999 = true;
            break;
        }
        if let Some(rest) = line.strip_prefix("P  ") {
            let trimmed = rest.trim();
            if trimmed == "UNITS CUST 1" {
                units_metric = true;
            } else if let Some(v) = trimmed.strip_prefix("VER") {
                version = Some(v.trim().to_string());
            } else if trimmed.starts_with("NNAME") {
                if let Some((alias, full)) = trimmed.split_once(' ') {
                    aliases.insert(alias.trim().to_string(), full.trim().to_string());
                }
            }
            continue;
        }
        if line.len() < 57 {
            return Err(format!("short IPC-D-356 record: '{line}'"));
        }
        let rec_type = &line[0..3];
        if !matches!(rec_type, "317" | "327" | "367") {
            continue;
        }
        let scale = if units_metric { 1e-3 } else { 25.4e-4 };
        let net_tok = line[3..17].trim();
        let net = aliases
            .get(net_tok)
            .cloned()
            .unwrap_or_else(|| net_tok.to_string());
        let refdes = line[20..26].trim().to_string();
        let pin = line[27..31].trim().to_string();

        let (drill_mm, plated) = if line.as_bytes()[32] == b'D' {
            let d_val: f64 = line[33..37]
                .trim()
                .parse::<i64>()
                .map_err(|e| format!("bad drill field in '{line}': {e}"))?
                as f64
                * scale;
            let p_flag = match line.as_bytes()[37] {
                b'P' => Some(true),
                b'U' => Some(false),
                _ => None,
            };
            (Some(d_val), p_flag)
        } else {
            (None, None)
        };

        let access = line[38..41].trim().to_string();
        let x_mm = line[42..49]
            .trim()
            .parse::<i64>()
            .map_err(|e| format!("bad X coord in '{line}': {e}"))? as f64
            * scale;
        let y_mm = line[50..57]
            .trim()
            .parse::<i64>()
            .map_err(|e| format!("bad Y coord in '{line}': {e}"))? as f64
            * scale;
        let w_mm = if line.len() >= 62 && line.as_bytes()[57] == b'X' {
            line[58..62].trim().parse::<i64>().unwrap_or(0) as f64 * scale
        } else {
            0.0
        };
        let h_mm = if line.len() >= 67 && line.as_bytes()[62] == b'Y' {
            line[63..67].trim().parse::<i64>().unwrap_or(0) as f64 * scale
        } else {
            0.0
        };
        let rot_deg = if line.len() >= 71 && line.as_bytes()[67] == b'R' {
            line[68..71].trim().parse::<f64>().unwrap_or(0.0)
        } else {
            0.0
        };
        let mask = if line.len() >= 74 {
            line[72..74].trim().to_string()
        } else {
            String::new()
        };

        records.push(ParsedIpc356Record {
            record_type: rec_type.to_string(),
            net,
            refdes,
            pin,
            drill_mm,
            plated,
            access,
            x_mm,
            y_mm,
            w_mm,
            h_mm,
            rot_deg,
            mask,
        });
    }

    Ok(ParsedIpc356 {
        units_metric,
        version,
        has_eof_999,
        aliases,
        records,
    })
}
