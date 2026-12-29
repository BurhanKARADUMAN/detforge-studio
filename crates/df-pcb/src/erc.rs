//! Electrical Rules Check (ERC) engine for unified `detforge.pcb/v2` documents.
//!
//! Checks electrical pin connectivity and driver conflicts across both embedded schematic
//! symbols (`doc.schematic.symbols`) and PCB component pad declarations (`doc.parts`):
//! - **Unconnected pins** (`ERC-UNCONN-PIN`): electrical pins without a net assignment or
//!   stranded as single-pin nets (excluding explicit `no_connect` pins, mechanical NPTH pads,
//!   and `NC*` guard/no-connect pads).
//! - **Output-to-output conflicts** (`ERC-OUT-CONFLICT`): two or more driving pins (`output`
//!   or `power_out`) shorted onto the same electrical net (checked on both schematic and PCB
//!   pad net assignments).
//! - **Schematic-to-PCB net mismatches** (`ERC-NET-MISMATCH`): a pin present in both the
//!   embedded schematic and a placed PCB footprint whose PCB `pad_nets` entry is missing or
//!   assigned to a different net than the schematic.
//!
//! Coordinates are mapped to the corresponding PCB pad's world `[x, y]` position whenever
//! a matching `(refdes, pin)` exists on the board so clicking an ERC finding in the editor
//! pans directly to the affected pin.

use crate::doc::PcbDoc;
use crate::drc::DrcSeverity;
use crate::footprint::PadKind;
use crate::placement::BoardSide;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Electrical direction/role of a schematic or component pin for ERC auditing.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ErcPinType {
    Input,
    Output,
    Bidirectional,
    TriState,
    Passive,
    PowerIn,
    PowerOut,
    OpenCollector,
    NoConnect,
    #[default]
    Unspecified,
}

impl ErcPinType {
    /// Returns `true` when this pin actively drives a net voltage/signal.
    pub fn is_driver(self) -> bool {
        matches!(self, Self::Output | Self::PowerOut)
    }

    pub fn label_tr(self) -> &'static str {
        match self {
            Self::Input => "Giriş",
            Self::Output => "Çıkış",
            Self::Bidirectional => "Çift yönlü",
            Self::TriState => "Üç durumlu",
            Self::Passive => "Pasif",
            Self::PowerIn => "Güç girişi",
            Self::PowerOut => "Güç çıkışı",
            Self::OpenCollector => "Açık kollektör",
            Self::NoConnect => "Bağlantısız (NC)",
            Self::Unspecified => "Belirtilmemiş",
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            Self::Input => "Input",
            Self::Output => "Output",
            Self::Bidirectional => "Bidirectional",
            Self::TriState => "Tri-state",
            Self::Passive => "Passive",
            Self::PowerIn => "Power in",
            Self::PowerOut => "Power out",
            Self::OpenCollector => "Open collector",
            Self::NoConnect => "No connect",
            Self::Unspecified => "Unspecified",
        }
    }
}

/// ERC defect category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ErcViolationKind {
    UnconnectedPin,
    OutputOutputConflict,
    NetMismatch,
}

impl ErcViolationKind {
    pub fn code(self) -> &'static str {
        match self {
            Self::UnconnectedPin => "ERC-UNCONN-PIN",
            Self::OutputOutputConflict => "ERC-OUT-CONFLICT",
            Self::NetMismatch => "ERC-NET-MISMATCH",
        }
    }

    pub fn label_tr(self) -> &'static str {
        match self {
            Self::UnconnectedPin => "Bağlanmamış pin",
            Self::OutputOutputConflict => "Çıkış–çıkış çakışması",
            Self::NetMismatch => "Şema–PCB net uyuşmazlığı",
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            Self::UnconnectedPin => "Unconnected pin",
            Self::OutputOutputConflict => "Output-to-output conflict",
            Self::NetMismatch => "Schematic-to-PCB net mismatch",
        }
    }
}

/// One deterministic ERC violation or warning.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErcViolation {
    pub code: String,
    pub severity: DrcSeverity,
    pub kind: ErcViolationKind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub net: String,
    pub refdes: String,
    pub pin: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_refdes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_pin: Option<String>,
    pub position_mm: [f64; 2],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_position_mm: Option<[f64; 2]>,
    pub message: String,
    pub recommendation: String,
    pub recommendation_tr: String,
    pub fingerprint: String,
}

/// Aggregate ERC counters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErcSummary {
    /// True iff `error_count == 0`.
    pub passed: bool,
    pub total_violations: usize,
    pub error_count: usize,
    pub warning_count: usize,
    pub unconnected_pin_violations: usize,
    pub output_conflict_violations: usize,
    #[serde(default)]
    pub net_mismatch_violations: usize,
    pub checked_pins: usize,
    pub checked_nets: usize,
}

/// Deterministic Electrical Rules Check report for a [`PcbDoc`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErcReport {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub board_name: String,
    pub summary: ErcSummary,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub violations: Vec<ErcViolation>,
}

impl ErcReport {
    pub fn passed(&self) -> bool {
        self.summary.passed
    }

    pub fn violations_by_kind(&self, kind: ErcViolationKind) -> Vec<&ErcViolation> {
        self.violations.iter().filter(|v| v.kind == kind).collect()
    }
}

fn is_nc_pin_name(name: &str) -> bool {
    let t = name.trim().to_ascii_uppercase();
    if t == "NC" || t == "DNC" || t == "N/C" {
        return true;
    }
    if let Some(rest) = t.strip_prefix("NC") {
        return !rest.is_empty()
            && rest
                .chars()
                .all(|c| c.is_ascii_digit() || c == '_' || c == '-');
    }
    false
}

fn finite_pt(p: [f64; 2]) -> [f64; 2] {
    [
        if p[0].is_finite() { p[0] } else { 0.0 },
        if p[1].is_finite() { p[1] } else { 0.0 },
    ]
}

fn canonical_erc_fingerprint(
    kind: ErcViolationKind,
    net: &str,
    refdes: &str,
    pin: &str,
    other_refdes: Option<&str>,
    other_pin: Option<&str>,
) -> String {
    let mut parts = vec![
        kind.code().to_string(),
        net.trim().to_ascii_lowercase(),
        refdes.trim().to_ascii_lowercase(),
        pin.trim().to_ascii_lowercase(),
    ];
    if let Some(or) = other_refdes {
        parts.push(or.trim().to_ascii_lowercase());
    }
    if let Some(op) = other_pin {
        parts.push(op.trim().to_ascii_lowercase());
    }
    parts.join("|")
}

/// Computes world coordinates of all placed PCB pads keyed by `(refdes_lc, pad_num_lc)`.
fn pcb_pad_world_positions(doc: &PcbDoc) -> BTreeMap<(String, String), [f64; 2]> {
    let mut map = BTreeMap::new();
    for part in &doc.parts {
        let Some(fp) = doc.footprints.get(&part.footprint_ref) else {
            continue;
        };
        let is_bottom = part.side == BoardSide::Bottom;
        let (s, c) = part.rot.to_radians().sin_cos();
        let r_lc = part.refdes.trim().to_ascii_lowercase();
        for pad in &fp.pads {
            let mx = if is_bottom { -pad.x } else { pad.x };
            let wx = part.x + mx * c - pad.y * s;
            let wy = part.y + mx * s + pad.y * c;
            map.insert(
                (r_lc.clone(), pad.num.trim().to_ascii_lowercase()),
                finite_pt([wx, wy]),
            );
        }
    }
    map
}

#[derive(Debug, Clone)]
struct CheckedPin {
    refdes: String,
    pin: String,
    net: String,
    net_lc: String,
    pin_type: Option<ErcPinType>,
    pos_mm: [f64; 2],
    from_schematic: bool,
}

fn pad_net_for_part(part: &crate::doc::DocPart, pad_num: &str) -> String {
    if let Some(s) = part.pad_nets.get(pad_num) {
        return s.trim().to_string();
    }
    let needle = pad_num.trim();
    part.pad_nets
        .iter()
        .find(|(k, _)| k.trim().eq_ignore_ascii_case(needle))
        .map(|(_, v)| v.trim().to_string())
        .unwrap_or_default()
}

fn pin_type_for_part(part: &crate::doc::DocPart, pad_num: &str) -> Option<ErcPinType> {
    if let Some(&t) = part.pin_types.get(pad_num) {
        return Some(t);
    }
    let needle = pad_num.trim();
    part.pin_types
        .iter()
        .find(|(k, _)| k.trim().eq_ignore_ascii_case(needle))
        .map(|(_, &v)| v)
}

/// Runs a deterministic Electrical Rules Check (ERC) over `doc`.
pub fn run_erc(doc: &PcbDoc) -> ErcReport {
    let pad_pos = pcb_pad_world_positions(doc);
    let mut checked_pins: Vec<CheckedPin> = Vec::new();
    let mut sch_pin_by_key: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut seen_pcb_keys: BTreeSet<(String, String)> = BTreeSet::new();
    let mut pcb_drivers_by_net: BTreeMap<String, Vec<CheckedPin>> = BTreeMap::new();
    let mut violations: Vec<ErcViolation> = Vec::new();

    // 1. Collect schematic symbol pins first
    for sym in &doc.schematic.symbols {
        let r_lc = sym.refdes.trim().to_ascii_lowercase();
        let part_pin_types = doc
            .parts
            .iter()
            .find(|p| p.refdes.trim().eq_ignore_ascii_case(sym.refdes.trim()))
            .map(|p| &p.pin_types);
        for sp in &sym.pins {
            let p_lc = sp.num.trim().to_ascii_lowercase();
            let key = (r_lc.clone(), p_lc);
            let pos = pad_pos
                .get(&key)
                .copied()
                .unwrap_or_else(|| finite_pt([sym.x + sp.x, sym.y + sp.y]));
            let pin_type = sp.pin_type.or_else(|| {
                part_pin_types.and_then(|pt| pt.get(&sp.num).or_else(|| pt.get(&sp.name)).copied())
            });
            let net = sp.net.trim().to_string();
            let net_lc = net.to_ascii_lowercase();
            let idx = checked_pins.len();
            sch_pin_by_key.entry(key).or_insert(idx);
            checked_pins.push(CheckedPin {
                refdes: sym.refdes.clone(),
                pin: sp.num.clone(),
                net,
                net_lc,
                pin_type,
                pos_mm: pos,
                from_schematic: true,
            });
        }
    }

    // 2. Inspect every placed PCB pad:
    //    - If the (refdes, pin) also exists in the schematic, cross-check PCB `pad_nets` against
    //      the schematic net (reporting `ERC-NET-MISMATCH`) and still register PCB-side drivers
    //      so PCB-only output-to-output conflicts cannot be hidden by a clean schematic.
    //    - Otherwise, register the PCB-only pad into `checked_pins`.
    for part in &doc.parts {
        let Some(fp) = doc.footprints.get(&part.footprint_ref) else {
            continue;
        };
        let r_lc = part.refdes.trim().to_ascii_lowercase();
        for pad in &fp.pads {
            if pad.kind == PadKind::NpThruHole || pad.num.trim().is_empty() {
                continue;
            }
            let p_lc = pad.num.trim().to_ascii_lowercase();
            let key = (r_lc.clone(), p_lc);
            if !seen_pcb_keys.insert(key.clone()) {
                continue;
            }
            let pos = pad_pos
                .get(&key)
                .copied()
                .unwrap_or_else(|| finite_pt([part.x, part.y]));
            let pcb_net = pad_net_for_part(part, &pad.num);
            let pcb_net_lc = pcb_net.to_ascii_lowercase();
            let pcb_pin_type = pin_type_for_part(part, &pad.num);

            if let Some(&sch_idx) = sch_pin_by_key.get(&key) {
                let sch_pin = &checked_pins[sch_idx];
                let eff_pin_type = sch_pin.pin_type.or(pcb_pin_type);
                if sch_pin.net_lc != pcb_net_lc {
                    let net_label = if !sch_pin.net.is_empty() {
                        sch_pin.net.clone()
                    } else {
                        pcb_net.clone()
                    };
                    let fp = canonical_erc_fingerprint(
                        ErcViolationKind::NetMismatch,
                        &sch_pin.net,
                        &part.refdes,
                        &pad.num,
                        None,
                        Some(&pcb_net),
                    );
                    let (message, recommendation, recommendation_tr) = if !sch_pin.net.is_empty()
                        && pcb_net.is_empty()
                    {
                        (
                            format!(
                                "schematic-to-PCB net mismatch on {}.{}: schematic net is '{}', but PCB pad has no assigned net",
                                part.refdes, pad.num, sch_pin.net
                            ),
                            format!(
                                "Assign PCB pad {}.{} to net '{}' to match the schematic (or disconnect it in the schematic).",
                                part.refdes, pad.num, sch_pin.net
                            ),
                            format!(
                                "'{}.{}' PCB pad'ini şemayla eşleşecek şekilde '{}' net'ine atayın (veya şema bağlantısını güncelleyin).",
                                part.refdes, pad.num, sch_pin.net
                            ),
                        )
                    } else if sch_pin.net.is_empty() && !pcb_net.is_empty() {
                        (
                            format!(
                                "schematic-to-PCB net mismatch on {}.{}: schematic pin has no net, but PCB pad is assigned to '{}'",
                                part.refdes, pad.num, pcb_net
                            ),
                            format!(
                                "Connect schematic pin {}.{} to net '{}' or clear the PCB pad net assignment.",
                                part.refdes, pad.num, pcb_net
                            ),
                            format!(
                                "Şemadaki '{}.{}' pinini '{}' net'ine bağlayın veya PCB pad net atamasını kaldırın.",
                                part.refdes, pad.num, pcb_net
                            ),
                        )
                    } else {
                        (
                            format!(
                                "schematic-to-PCB net mismatch on {}.{}: schematic net is '{}', but PCB pad is assigned to '{}'",
                                part.refdes, pad.num, sch_pin.net, pcb_net
                            ),
                            format!(
                                "Reconcile net assignment for {}.{}: update PCB pad_nets to '{}' or update the schematic net to '{}'.",
                                part.refdes, pad.num, sch_pin.net, pcb_net
                            ),
                            format!(
                                "'{}.{}' için şema ('{}') ve PCB ('{}') net atamalarını eşitleyin.",
                                part.refdes, pad.num, sch_pin.net, pcb_net
                            ),
                        )
                    };
                    violations.push(ErcViolation {
                        code: ErcViolationKind::NetMismatch.code().to_string(),
                        severity: DrcSeverity::Error,
                        kind: ErcViolationKind::NetMismatch,
                        net: net_label,
                        refdes: part.refdes.clone(),
                        pin: pad.num.clone(),
                        other_refdes: None,
                        other_pin: None,
                        position_mm: pos,
                        secondary_position_mm: None,
                        message,
                        recommendation,
                        recommendation_tr,
                        fingerprint: fp,
                    });
                }
                if !pcb_net_lc.is_empty() && eff_pin_type.is_some_and(ErcPinType::is_driver) {
                    pcb_drivers_by_net
                        .entry(pcb_net_lc)
                        .or_default()
                        .push(CheckedPin {
                            refdes: part.refdes.clone(),
                            pin: pad.num.clone(),
                            net: pcb_net,
                            net_lc: String::new(),
                            pin_type: eff_pin_type,
                            pos_mm: pos,
                            from_schematic: false,
                        });
                }
                continue;
            }

            if !pcb_net_lc.is_empty() && pcb_pin_type.is_some_and(ErcPinType::is_driver) {
                pcb_drivers_by_net
                    .entry(pcb_net_lc.clone())
                    .or_default()
                    .push(CheckedPin {
                        refdes: part.refdes.clone(),
                        pin: pad.num.clone(),
                        net: pcb_net.clone(),
                        net_lc: pcb_net_lc.clone(),
                        pin_type: pcb_pin_type,
                        pos_mm: pos,
                        from_schematic: false,
                    });
            }
            checked_pins.push(CheckedPin {
                refdes: part.refdes.clone(),
                pin: pad.num.clone(),
                net: pcb_net,
                net_lc: pcb_net_lc,
                pin_type: pcb_pin_type,
                pos_mm: pos,
                from_schematic: false,
            });
        }
    }

    // Group pins by net (case-insensitive)
    let mut pins_by_net: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (idx, cp) in checked_pins.iter().enumerate() {
        if !cp.net_lc.is_empty() {
            pins_by_net.entry(cp.net_lc.clone()).or_default().push(idx);
        }
    }

    // 3. Unconnected pins (missing net, or single-pin stranded net on schematic/typed pins)
    for cp in &checked_pins {
        if cp.pin_type == Some(ErcPinType::NoConnect) || is_nc_pin_name(&cp.pin) {
            continue;
        }
        let has_explicit_type = cp.pin_type.is_some();
        if cp.net_lc.is_empty() {
            let severity = if cp.from_schematic || has_explicit_type {
                DrcSeverity::Error
            } else {
                DrcSeverity::Warning
            };
            let fp = canonical_erc_fingerprint(
                ErcViolationKind::UnconnectedPin,
                "",
                &cp.refdes,
                &cp.pin,
                None,
                None,
            );
            violations.push(ErcViolation {
                code: ErcViolationKind::UnconnectedPin.code().to_string(),
                severity,
                kind: ErcViolationKind::UnconnectedPin,
                net: String::new(),
                refdes: cp.refdes.clone(),
                pin: cp.pin.clone(),
                other_refdes: None,
                other_pin: None,
                position_mm: cp.pos_mm,
                secondary_position_mm: None,
                message: format!(
                    "unconnected pin {}.{} has no assigned electrical net",
                    cp.refdes, cp.pin
                ),
                recommendation: format!(
                    "Connect pin {}.{} to a valid net, or explicitly mark it as no_connect if intentionally unused.",
                    cp.refdes, cp.pin
                ),
                recommendation_tr: format!(
                    "'{}.{}' pinini geçerli bir net'e bağlayın; kasıtlı olarak kullanılmıyorsa no_connect olarak işaretleyin veya gerekçeli istisna verin.",
                    cp.refdes, cp.pin
                ),
                fingerprint: fp,
            });
        } else if (cp.from_schematic || has_explicit_type)
            && pins_by_net
                .get(&cp.net_lc)
                .is_some_and(|list| list.len() == 1)
        {
            let fp = canonical_erc_fingerprint(
                ErcViolationKind::UnconnectedPin,
                &cp.net,
                &cp.refdes,
                &cp.pin,
                None,
                None,
            );
            violations.push(ErcViolation {
                code: ErcViolationKind::UnconnectedPin.code().to_string(),
                severity: DrcSeverity::Error,
                kind: ErcViolationKind::UnconnectedPin,
                net: cp.net.clone(),
                refdes: cp.refdes.clone(),
                pin: cp.pin.clone(),
                other_refdes: None,
                other_pin: None,
                position_mm: cp.pos_mm,
                secondary_position_mm: None,
                message: format!(
                    "pin {}.{} is the only pin on net '{}' (unconnected / dangling single-pin net)",
                    cp.refdes, cp.pin, cp.net
                ),
                recommendation: format!(
                    "Connect at least one peer pin to net '{}', or mark pin {}.{} as no_connect.",
                    cp.net, cp.refdes, cp.pin
                ),
                recommendation_tr: format!(
                    "'{}' net'i yalnızca '{}.{}' pinine bağlı (tek pinli asılı bağlantı). Hedef pine bağlayın veya no_connect işaretleyin.",
                    cp.net, cp.refdes, cp.pin
                ),
                fingerprint: fp,
            });
        }
    }

    // 4. Output-to-output driver conflicts on the same net (both schematic/merged and PCB-side nets)
    let mut seen_conflict_fps: BTreeSet<String> = BTreeSet::new();
    let mut emit_driver_conflicts = |mut drivers: Vec<&CheckedPin>, source_note: &str| {
        if drivers.len() < 2 {
            return;
        }
        drivers.sort_by(|a, b| {
            a.refdes
                .to_ascii_lowercase()
                .cmp(&b.refdes.to_ascii_lowercase())
                .then_with(|| a.pin.to_ascii_lowercase().cmp(&b.pin.to_ascii_lowercase()))
        });
        for (i, a) in drivers.iter().enumerate() {
            for b in drivers.iter().skip(i + 1) {
                // Same refdes + same pin number (e.g. dual pads of one terminal) is not a conflict
                if a.refdes.eq_ignore_ascii_case(&b.refdes) && a.pin.eq_ignore_ascii_case(&b.pin) {
                    continue;
                }
                let fp = canonical_erc_fingerprint(
                    ErcViolationKind::OutputOutputConflict,
                    &a.net,
                    &a.refdes,
                    &a.pin,
                    Some(&b.refdes),
                    Some(&b.pin),
                );
                if !seen_conflict_fps.insert(fp.clone()) {
                    continue;
                }
                let ta = a.pin_type.unwrap_or(ErcPinType::Output);
                let tb = b.pin_type.unwrap_or(ErcPinType::Output);
                violations.push(ErcViolation {
                    code: ErcViolationKind::OutputOutputConflict.code().to_string(),
                    severity: DrcSeverity::Error,
                    kind: ErcViolationKind::OutputOutputConflict,
                    net: a.net.clone(),
                    refdes: a.refdes.clone(),
                    pin: a.pin.clone(),
                    other_refdes: Some(b.refdes.clone()),
                    other_pin: Some(b.pin.clone()),
                    position_mm: a.pos_mm,
                    secondary_position_mm: Some(b.pos_mm),
                    message: format!(
                        "output-to-output conflict{source_note} on net '{}': {}.{} ({}) and {}.{} ({}) both drive the same net",
                        a.net,
                        a.refdes,
                        a.pin,
                        ta.label_en(),
                        b.refdes,
                        b.pin,
                        tb.label_en()
                    ),
                    recommendation: format!(
                        "Separate {}.{} and {}.{} onto distinct nets, use tri-state / open-collector outputs, or insert a multiplexer / summing resistor.",
                        a.refdes, a.pin, b.refdes, b.pin
                    ),
                    recommendation_tr: format!(
                        "'{}' net'inde '{}.{}' ({}) ile '{}.{}' ({}) çıkışları çakışıyor. Çıkışları ayrı net'lere ayırın veya uygun sürücü/direnç izolasyonu ekleyin.",
                        a.net,
                        a.refdes,
                        a.pin,
                        ta.label_tr(),
                        b.refdes,
                        b.pin,
                        tb.label_tr()
                    ),
                    fingerprint: fp,
                });
            }
        }
    };

    for indices in pins_by_net.values() {
        let drivers: Vec<&CheckedPin> = indices
            .iter()
            .map(|&i| &checked_pins[i])
            .filter(|cp| cp.pin_type.is_some_and(ErcPinType::is_driver))
            .collect();
        emit_driver_conflicts(drivers, "");
    }
    for pcb_drivers in pcb_drivers_by_net.values() {
        let drivers: Vec<&CheckedPin> = pcb_drivers.iter().collect();
        emit_driver_conflicts(drivers, " (PCB pad assignment)");
    }

    // Deterministic sort
    violations.sort_by(|a, b| {
        a.severity
            .cmp(&b.severity)
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.net.to_ascii_lowercase().cmp(&b.net.to_ascii_lowercase()))
            .then_with(|| {
                a.refdes
                    .to_ascii_lowercase()
                    .cmp(&b.refdes.to_ascii_lowercase())
            })
            .then_with(|| a.pin.to_ascii_lowercase().cmp(&b.pin.to_ascii_lowercase()))
            .then_with(|| a.fingerprint.cmp(&b.fingerprint))
    });

    let mut error_count = 0usize;
    let mut warning_count = 0usize;
    let mut unconnected_pin_violations = 0usize;
    let mut output_conflict_violations = 0usize;
    let mut net_mismatch_violations = 0usize;
    for v in &violations {
        match v.severity {
            DrcSeverity::Error => error_count += 1,
            DrcSeverity::Warning => warning_count += 1,
        }
        match v.kind {
            ErcViolationKind::UnconnectedPin => unconnected_pin_violations += 1,
            ErcViolationKind::OutputOutputConflict => output_conflict_violations += 1,
            ErcViolationKind::NetMismatch => net_mismatch_violations += 1,
        }
    }

    ErcReport {
        board_name: doc.name.clone(),
        summary: ErcSummary {
            passed: error_count == 0,
            total_violations: violations.len(),
            error_count,
            warning_count,
            unconnected_pin_violations,
            output_conflict_violations,
            net_mismatch_violations,
            checked_pins: checked_pins.len(),
            checked_nets: pins_by_net.len(),
        },
        violations,
    }
}
