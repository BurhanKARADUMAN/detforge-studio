//! Embedded schematic of a `detforge.pcb/v2` document: net names from drawn connections, reference
//! designator numbering, and the difference list between schematic and board in both directions.
//!
//! The sheet is Y-down (KiCad convention) and symbol rotation is counter-clockwise on screen. A pin,
//! a wire end or a label is connected to everything it touches within [`SCH_TOUCH_TOL_MM`], also in
//! the middle of a wire; two wires that only cross are not connected. Labels with the same text join
//! their nets. The browser editor (`ui/pcb/sch_model.js`) applies the same rules while drawing.
//!
//! A difference is only reported. Nothing is changed until its id is passed to [`apply_sync`].

use crate::doc::{
    DocFootprint, DocNet, DocPart, DocSchLabel, DocSchPin, DocSchSymbol, DocSchWire, DocSchematic,
    PcbDoc,
};
use crate::doc_library::builtin_doc_footprints;
use crate::footprint::PadKind;
use crate::placement::BoardSide;
use df_core::DfError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Largest distance `[mm]` between two schematic points that count as touching.
pub const SCH_TOUCH_TOL_MM: f64 = 0.05;
/// Upper bound on symbols + pins + wires + labels handled by the schematic functions.
pub const MAX_SCH_ITEMS: usize = 20_000;
/// Key in [`DocPart::extra`] that holds the id of the schematic symbol the part belongs to.
pub const SCH_LINK_KEY: &str = "sch_id";
/// Key in [`DocSchLabel::extra`] that marks a power symbol; its value is the drawn style.
pub const SCH_POWER_KEY: &str = "power";

const PIN_PITCH_MM: f64 = 2.54;
const PIN_X_MM: f64 = 5.08;
const STUB_MM: f64 = 2.54;
/// Part data that has no schematic field of its own and is carried in the symbol's extra fields.
const CARRIED: [&str; 3] = ["mpn", "model3d", "datasheet"];

// ---------------------------------------------------------------------------
// Connectivity
// ---------------------------------------------------------------------------

/// Sheet position of a symbol pin.
pub fn sch_pin_position(sym: &DocSchSymbol, pin: &DocSchPin) -> [f64; 2] {
    let rot = sym.rot.rem_euclid(360.0);
    let (s, c) = if rot == 0.0 {
        (0.0, 1.0)
    } else if rot == 90.0 {
        (1.0, 0.0)
    } else if rot == 180.0 {
        (0.0, -1.0)
    } else if rot == 270.0 {
        (-1.0, 0.0)
    } else {
        rot.to_radians().sin_cos()
    };
    [sym.x + pin.x * c + pin.y * s, sym.y - pin.x * s + pin.y * c]
}

fn dist(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn dist_to_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let d = [b[0] - a[0], b[1] - a[1]];
    let len2 = d[0] * d[0] + d[1] * d[1];
    if len2 <= 0.0 {
        return dist(p, a);
    }
    let t = (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / len2).clamp(0.0, 1.0);
    dist(p, [a[0] + t * d[0], a[1] + t * d[1]])
}

struct Groups(Vec<usize>);

impl Groups {
    fn find(&mut self, mut i: usize) -> usize {
        while self.0[i] != i {
            self.0[i] = self.0[self.0[i]];
            i = self.0[i];
        }
        i
    }
    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        self.0[a.max(b)] = a.min(b);
    }
}

/// Net names resolved from the drawing.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SchematicNets {
    /// Net of every pin, by symbol and pin index. Empty when the pin is not connected.
    pub pins: Vec<Vec<String>>,
    /// Net of every wire. Empty when the wire connects nothing.
    pub wires: Vec<String>,
    /// Label texts that are wired together although they name different nets.
    pub conflicts: Vec<Vec<String>>,
}

/// Resolved nets plus the drawn group (before equal labels are joined) of each item.
struct Trace {
    nets: SchematicNets,
    pin_group: Vec<Vec<usize>>,
    wire_group: Vec<usize>,
    label_group: Vec<usize>,
}

fn trace(sch: &DocSchematic) -> Trace {
    let mut points: Vec<[f64; 2]> = Vec::new();
    let mut pin_ids: Vec<(usize, usize)> = Vec::new();
    for (si, sym) in sch.symbols.iter().enumerate() {
        for (pi, pin) in sym.pins.iter().enumerate() {
            points.push(sch_pin_position(sym, pin));
            pin_ids.push((si, pi));
        }
    }
    let wire0 = points.len();
    for w in &sch.wires {
        points.push(w.a);
        points.push(w.b);
    }
    let label0 = points.len();
    points.extend(sch.labels.iter().map(|l| [l.x, l.y]));

    let mut groups = Groups((0..points.len()).collect());
    let mut by_x: Vec<usize> = (0..points.len()).collect();
    by_x.sort_by(|&a, &b| points[a][0].total_cmp(&points[b][0]));
    for (k, &i) in by_x.iter().enumerate() {
        for &j in &by_x[k + 1..] {
            if points[j][0] - points[i][0] > SCH_TOUCH_TOL_MM {
                break;
            }
            if dist(points[i], points[j]) <= SCH_TOUCH_TOL_MM {
                groups.join(i, j);
            }
        }
    }
    for (wi, w) in sch.wires.iter().enumerate() {
        let own = wire0 + 2 * wi;
        groups.join(own, own + 1);
        let lo = w.a[0].min(w.b[0]) - SCH_TOUCH_TOL_MM;
        let hi = w.a[0].max(w.b[0]) + SCH_TOUCH_TOL_MM;
        let start = by_x.partition_point(|&i| points[i][0] < lo);
        for &i in by_x[start..].iter().take_while(|&&i| points[i][0] <= hi) {
            if dist_to_segment(points[i], w.a, w.b) <= SCH_TOUCH_TOL_MM {
                groups.join(own, i);
            }
        }
    }
    let drawn: Vec<usize> = (0..points.len()).map(|i| groups.find(i)).collect();

    // Labels with the same text name one net
    let mut first_label: BTreeMap<&str, usize> = BTreeMap::new();
    for (li, l) in sch.labels.iter().enumerate() {
        let text = l.text.trim();
        if text.is_empty() {
            continue;
        }
        let first = *first_label.entry(text).or_insert(label0 + li);
        groups.join(first, label0 + li);
    }

    // A power symbol names its net before a label does; then the alphabetically first text
    let mut texts: BTreeMap<usize, BTreeSet<(bool, &str)>> = BTreeMap::new();
    for (li, l) in sch.labels.iter().enumerate() {
        let text = l.text.trim();
        if !text.is_empty() {
            let root = groups.find(label0 + li);
            let is_label = !l.extra.contains_key(SCH_POWER_KEY);
            texts.entry(root).or_default().insert((is_label, text));
        }
    }
    let mut conflicts = Vec::new();
    let mut names: BTreeMap<usize, String> = BTreeMap::new();
    for (root, set) in &texts {
        let distinct: BTreeSet<&str> = set.iter().map(|t| t.1).collect();
        if distinct.len() > 1 {
            conflicts.push(distinct.into_iter().map(str::to_string).collect());
        }
        if let Some((_, text)) = set.first() {
            names.insert(*root, (*text).to_string());
        }
    }
    conflicts.sort();

    // Nets without a label are named after their first pin
    let mut members: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..pin_ids.len() {
        members.entry(groups.find(i)).or_default().push(i);
    }
    let mut unnamed: Vec<(&str, &str, usize, usize)> = Vec::new();
    for (root, pins) in &members {
        if names.contains_key(root) || pins.len() < 2 {
            continue;
        }
        let first = pins.iter().map(|&i| {
            let (si, pi) = pin_ids[i];
            let sym = &sch.symbols[si];
            (sym.refdes.as_str(), sym.pins[pi].num.as_str(), i, *root)
        });
        unnamed.extend(first.min());
    }
    unnamed.sort_unstable();
    let mut used: BTreeSet<String> = names.values().cloned().collect();
    used.extend(first_label.keys().map(|t| (*t).to_string()));
    for (refdes, num, _, root) in unnamed {
        let base = format!("Net-({refdes}-{num})");
        let mut name = base.clone();
        let mut n = 2;
        while !used.insert(name.clone()) {
            name = format!("{base}_{n}");
            n += 1;
        }
        names.insert(root, name);
    }

    let mut name_of = |i: usize| names.get(&groups.find(i)).cloned().unwrap_or_default();
    let mut pins: Vec<Vec<String>> = Vec::with_capacity(sch.symbols.len());
    let mut pin_group: Vec<Vec<usize>> = Vec::with_capacity(sch.symbols.len());
    let mut at = 0;
    for sym in &sch.symbols {
        let range = at..at + sym.pins.len();
        at = range.end;
        pins.push(range.clone().map(&mut name_of).collect());
        pin_group.push(drawn[range].to_vec());
    }
    let wires = (0..sch.wires.len())
        .map(|w| name_of(wire0 + 2 * w))
        .collect();
    Trace {
        nets: SchematicNets {
            pins,
            wires,
            conflicts,
        },
        pin_group,
        wire_group: (0..sch.wires.len()).map(|w| drawn[wire0 + 2 * w]).collect(),
        label_group: drawn[label0..].to_vec(),
    }
}

/// Net names given by the wires, labels and power symbols that are drawn.
pub fn resolve_schematic_nets(sch: &DocSchematic) -> SchematicNets {
    trace(sch).nets
}

/// Writes the resolved net names into the pins and wires.
pub fn write_schematic_nets(sch: &mut DocSchematic) {
    let nets = resolve_schematic_nets(sch);
    for (sym, names) in sch.symbols.iter_mut().zip(nets.pins) {
        for (pin, name) in sym.pins.iter_mut().zip(names) {
            pin.net = name;
        }
    }
    for (w, name) in sch.wires.iter_mut().zip(nets.wires) {
        w.net = name;
    }
}

fn check_size(sch: &DocSchematic) -> Result<(), Vec<DfError>> {
    let pins: usize = sch.symbols.iter().map(|s| s.pins.len()).sum();
    let n = sch.symbols.len() + pins + sch.wires.len() + sch.labels.len();
    if n > MAX_SCH_ITEMS {
        return Err(vec![DfError::invalid(
            "schematic",
            format!("schematic has {n} items, more than the limit of {MAX_SCH_ITEMS}"),
        )]);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

/// Ids that are new in the whole document.
struct IdGen {
    used: BTreeSet<String>,
    next: BTreeMap<String, usize>,
}

impl IdGen {
    fn new(doc: &PcbDoc) -> Self {
        let mut used = BTreeSet::new();
        let mut add = |id: &str| {
            used.insert(id.trim().to_string());
        };
        doc.nets.iter().for_each(|x| add(&x.id));
        doc.board.cutouts.iter().for_each(|x| add(&x.id));
        doc.parts.iter().for_each(|x| add(&x.id));
        doc.tracks.iter().for_each(|x| add(&x.id));
        doc.vias.iter().for_each(|x| add(&x.id));
        doc.zones.iter().for_each(|x| add(&x.id));
        doc.texts.iter().for_each(|x| add(&x.id));
        doc.dims.iter().for_each(|x| add(&x.id));
        doc.drc_waivers.iter().for_each(|x| add(&x.id));
        doc.schematic.symbols.iter().for_each(|x| add(&x.id));
        doc.schematic.wires.iter().for_each(|x| add(&x.id));
        doc.schematic.labels.iter().for_each(|x| add(&x.id));
        Self {
            used,
            next: BTreeMap::new(),
        }
    }
    fn next(&mut self, prefix: &str) -> String {
        let n = self.next.entry(prefix.to_string()).or_insert(0);
        loop {
            *n += 1;
            let id = format!("{prefix}-{n}");
            if self.used.insert(id.clone()) {
                return id;
            }
        }
    }
}

/// Pin positions of an `n`-pin symbol: numbered down the left side, then up the right side.
pub fn symbol_pin_layout(n: usize) -> Vec<[f64; 2]> {
    let left = n.div_ceil(2);
    let y = |row: usize| (row as f64 - 0.5 * (left as f64 - 1.0)) * PIN_PITCH_MM;
    (0..n)
        .map(|i| {
            if i < left {
                [-PIN_X_MM, y(i)]
            } else {
                [PIN_X_MM, y(n - 1 - i)]
            }
        })
        .collect()
}

/// Arranges symbols in rows below `y0`, far enough apart that pins and labels never meet.
pub(crate) fn arrange_symbols(symbols: &mut [DocSchSymbol], y0: f64) {
    // Symbols are much wider than tall, so there are fewer columns than rows
    let cols = (0.6 * symbols.len() as f64).sqrt().ceil().max(1.0) as usize;
    // Pin, wire and net name on both sides of the widest symbol; a letter takes about 1 mm
    let half_width = symbols
        .iter()
        .flat_map(|s| s.pins.iter())
        .map(|p| p.x.abs() + STUB_MM + p.net.chars().count() as f64)
        .fold(PIN_X_MM + STUB_MM, f64::max);
    let pitch = ((2.0 * half_width + PIN_PITCH_MM) / PIN_PITCH_MM).ceil() * PIN_PITCH_MM;
    let mut y = y0;
    for row in symbols.chunks_mut(cols) {
        let half = row
            .iter()
            .flat_map(|s| s.pins.iter().map(|p| p.y.abs()))
            .fold(PIN_PITCH_MM, f64::max);
        for (c, sym) in row.iter_mut().enumerate() {
            sym.x = 25.4 + pitch * c as f64;
            sym.y = y + half;
        }
        y += 2.0 * half + 12.7;
    }
}

/// A short wire with a net label on every connected pin of `symbols`.
pub(crate) fn draw_stubs(
    symbols: &[DocSchSymbol],
    mut new_id: impl FnMut(&str) -> String,
) -> (Vec<DocSchWire>, Vec<DocSchLabel>) {
    let mut wires = Vec::new();
    let mut labels = Vec::new();
    for sym in symbols {
        for pin in sym.pins.iter().filter(|p| !p.net.trim().is_empty()) {
            let a = sch_pin_position(sym, pin);
            let right = a[0] >= sym.x;
            let b = [a[0] + if right { STUB_MM } else { -STUB_MM }, a[1]];
            wires.push(DocSchWire {
                id: new_id("wire"),
                net: pin.net.clone(),
                a,
                b,
                extra: BTreeMap::new(),
            });
            labels.push(DocSchLabel {
                id: new_id("lbl"),
                text: pin.net.clone(),
                x: b[0],
                y: b[1],
                rot: if right { 0.0 } else { 180.0 },
                extra: BTreeMap::new(),
            });
        }
    }
    (wires, labels)
}

fn refdes_stem(refdes: &str) -> &str {
    refdes
        .trim()
        .trim_end_matches(|c: char| c.is_ascii_digit() || c == '?')
}

fn symbol_kind(refdes: &str, footprint_ref: &str, pins: usize) -> String {
    let named = match (refdes_stem(refdes), pins) {
        ("R", 2) => "Resistor",
        ("C", 2) => "Capacitor",
        ("L", 2) => "Inductor",
        ("D", 2) => "Diode",
        _ => footprint_ref,
    };
    named.to_string()
}

/// Edits wires and labels until every pin has its `target` net. Drawn connections that already
/// agree are kept.
fn redraw_to(
    sch: &mut DocSchematic,
    target: &[Vec<String>],
    ids: &mut IdGen,
) -> Result<(), Vec<DfError>> {
    let mut wrong = String::new();
    for _ in 0..8 {
        let t = trace(sch);
        let mut groups: BTreeMap<usize, Vec<(usize, usize)>> = BTreeMap::new();
        for (si, pins) in t.pin_group.iter().enumerate() {
            for (pi, &g) in pins.iter().enumerate() {
                groups.entry(g).or_default().push((si, pi));
            }
        }
        let mut detach: Vec<[f64; 2]> = Vec::new();
        let mut rename: BTreeMap<usize, &str> = BTreeMap::new();
        let mut label_at: Vec<([f64; 2], bool, &str)> = Vec::new();
        wrong.clear();
        for (group, pins) in &groups {
            let want = |&(si, pi): &(usize, usize)| target[si][pi].as_str();
            let place = |&(si, pi): &(usize, usize)| {
                sch_pin_position(&sch.symbols[si], &sch.symbols[si].pins[pi])
            };
            let Some(bad) = pins
                .iter()
                .find(|&&(s, p)| target[s][p] != t.nets.pins[s][p])
            else {
                continue;
            };
            wrong = format!(
                "{}.{}",
                sch.symbols[bad.0].refdes, sch.symbols[bad.0].pins[bad.1].num
            );
            let mut votes: BTreeMap<&str, usize> = BTreeMap::new();
            for p in pins {
                *votes.entry(want(p)).or_default() += 1;
            }
            // The net most pins of this group belong to stays on the drawing
            let keep = votes
                .iter()
                .filter(|(net, _)| !net.is_empty())
                .max_by_key(|(_, n)| **n)
                .map(|(net, _)| *net);
            if votes.len() > 1 || keep.is_none() {
                detach.extend(pins.iter().filter(|p| Some(want(p)) != keep).map(place));
            } else if let Some(net) = keep {
                if t.label_group.contains(group) {
                    rename.insert(*group, net);
                } else {
                    let at = place(&pins[0]);
                    label_at.push((at, at[0] >= sch.symbols[pins[0].0].x, net));
                }
            }
        }
        if wrong.is_empty() {
            write_schematic_nets(sch);
            return Ok(());
        }
        for (l, g) in sch.labels.iter_mut().zip(&t.label_group) {
            if let Some(net) = rename.get(g) {
                l.text = (*net).to_string();
            }
        }
        for (at, right, net) in label_at {
            sch.labels.push(DocSchLabel {
                id: ids.next("lbl"),
                text: net.to_string(),
                x: at[0],
                y: at[1],
                rot: if right { 0.0 } else { 180.0 },
                extra: BTreeMap::new(),
            });
        }
        let far = |d: f64| d > SCH_TOUCH_TOL_MM;
        sch.wires
            .retain(|w| detach.iter().all(|&p| far(dist_to_segment(p, w.a, w.b))));
        sch.labels
            .retain(|l| detach.iter().all(|&p| far(dist(p, [l.x, l.y]))));
    }
    Err(vec![DfError::invalid(
        "schematic",
        format!("the drawing cannot give pin {wrong} its net; move the symbols that touch it"),
    )])
}

/// Makes the drawing agree with the net names stored in the pins, and names all other nets.
///
/// Documents from older versions store pin nets that their wires do not show. Such pins get a label;
/// a stored name is never lost. Returns `true` when wires or labels were changed.
pub fn normalize_schematic(doc: &mut PcbDoc) -> Result<bool, Vec<DfError>> {
    check_size(&doc.schematic)?;
    let nets = resolve_schematic_nets(&doc.schematic);
    let mut agrees = true;
    let mut target = nets.pins;
    for (sym, names) in doc.schematic.symbols.iter().zip(&mut target) {
        for (pin, name) in sym.pins.iter().zip(names) {
            let stored = pin.net.trim();
            if !stored.is_empty() && stored != name {
                agrees = false;
                *name = stored.to_string();
            }
        }
    }
    if agrees {
        write_schematic_nets(&mut doc.schematic);
        return Ok(false);
    }
    let mut ids = IdGen::new(doc);
    redraw_to(&mut doc.schematic, &target, &mut ids)?;
    Ok(true)
}

// ---------------------------------------------------------------------------
// Numbering
// ---------------------------------------------------------------------------

/// Numbers the symbols from top to bottom, then left to right. Returns how many names changed.
///
/// Only `R?` style names and repeated ones get a number, unless `all` is set. Names of board parts
/// that belong to no symbol are left free, so a new symbol is never taken for an existing part.
pub fn annotate_schematic(doc: &mut PcbDoc, all: bool) -> Result<usize, Vec<DfError>> {
    normalize_schematic(doc)?;
    let mut used: BTreeSet<String> = match_items(doc)
        .iter()
        .filter(|m| m.sym.is_none())
        .filter_map(|m| {
            m.part
                .map(|p| doc.parts[p].refdes.trim().to_ascii_lowercase())
        })
        .collect();
    let sch = &mut doc.schematic;
    let mut order: Vec<usize> = (0..sch.symbols.len()).collect();
    order.sort_by(|&a, &b| {
        let (a, b) = (&sch.symbols[a], &sch.symbols[b]);
        a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x))
    });
    let numbered = |r: &str| r.ends_with(|c: char| c.is_ascii_digit());
    let mut open = Vec::new();
    for i in order {
        let refdes = sch.symbols[i].refdes.trim();
        let renumber = refdes.is_empty() || refdes.contains('?') || (all && numbered(refdes));
        if renumber || !used.insert(refdes.to_ascii_lowercase()) {
            open.push(i);
        }
    }
    let mut changed = 0;
    for i in open {
        let sym = &mut sch.symbols[i];
        let stem = match refdes_stem(&sym.refdes).replace('?', "") {
            s if s.is_empty() => "U".to_string(),
            s => s,
        };
        let mut n = 1;
        while !used.insert(format!("{stem}{n}").to_ascii_lowercase()) {
            n += 1;
        }
        let name = format!("{stem}{n}");
        changed += usize::from(name != sym.refdes);
        sym.refdes = name;
    }
    write_schematic_nets(sch);
    Ok(changed)
}

// ---------------------------------------------------------------------------
// Differences
// ---------------------------------------------------------------------------

/// Which side is updated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncDirection {
    ToPcb,
    ToSch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncChangeKind {
    Add,
    Remove,
    Refdes,
    Value,
    Footprint,
    RenameNet,
    PinNet,
}

/// One proposed change of the side that is updated.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncChange {
    /// Names the change including its new value, so an old approval never fits a different change.
    pub id: String,
    pub kind: SyncChangeKind,
    /// Id of the part or symbol the change is about, or the old net name.
    pub target: String,
    /// Name on the updated side (the new name for an added item). Empty for net names.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub refdes: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pin: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub from: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub to: String,
    /// Why the change cannot be made: `no_footprint`, `unknown_footprint`, `locked`, `missing_pad`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked: Option<String>,
}

/// Something the user must know about; `code` selects the text shown.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncNote {
    pub code: String,
    pub items: Vec<String>,
}

/// Difference list for one direction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncReport {
    pub direction: SyncDirection,
    pub changes: Vec<SyncChange>,
    /// Problems that must be solved first (`empty`, `unnumbered`, `duplicate`): no changes are listed.
    pub blockers: Vec<SyncNote>,
    /// `net_conflict`, `pad_without_pin`, `pin_without_pad`.
    pub warnings: Vec<SyncNote>,
}

struct Match {
    sym: Option<usize>,
    part: Option<usize>,
}

/// Pairs symbols and parts: first by the stored link, then by reference designator.
fn match_items(doc: &PcbDoc) -> Vec<Match> {
    let syms = &doc.schematic.symbols;
    let by_id: BTreeMap<&str, usize> = syms
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.as_str(), i))
        .collect();
    let mut part_of: Vec<Option<usize>> = vec![None; syms.len()];
    let mut free: Vec<usize> = Vec::new();
    for (pi, part) in doc.parts.iter().enumerate() {
        let link = part.extra.get(SCH_LINK_KEY).and_then(Value::as_str);
        match link.and_then(|id| by_id.get(id)) {
            Some(&si) if part_of[si].is_none() => part_of[si] = Some(pi),
            _ => free.push(pi),
        }
    }
    let mut by_refdes: BTreeMap<String, usize> = BTreeMap::new();
    for (si, s) in syms.iter().enumerate() {
        if part_of[si].is_none() {
            by_refdes
                .entry(s.refdes.trim().to_ascii_lowercase())
                .or_insert(si);
        }
    }
    let mut extra = Vec::new();
    for pi in free {
        match by_refdes.remove(&doc.parts[pi].refdes.trim().to_ascii_lowercase()) {
            Some(si) => part_of[si] = Some(pi),
            None => extra.push(Match {
                sym: None,
                part: Some(pi),
            }),
        }
    }
    let pairs = part_of.into_iter().enumerate();
    let mut out: Vec<Match> = pairs
        .map(|(si, part)| Match {
            sym: Some(si),
            part,
        })
        .collect();
    out.append(&mut extra);
    out
}

/// Pad numbers of a footprint that take part in nets, in file order and without repeats.
fn pad_numbers(fp: &DocFootprint) -> Vec<String> {
    let mut seen = BTreeSet::new();
    fp.pads
        .iter()
        .filter(|p| p.kind != PadKind::NpThruHole && !p.num.trim().is_empty())
        .filter(|p| seen.insert(p.num.clone()))
        .map(|p| p.num.clone())
        .collect()
}

fn find_footprint(
    doc: &PcbDoc,
    library: &BTreeMap<String, DocFootprint>,
    name: &str,
) -> Option<DocFootprint> {
    doc.footprints
        .get(name)
        .or_else(|| library.get(name))
        .cloned()
}

fn symbol_nets(sym: &DocSchSymbol) -> BTreeMap<&str, &str> {
    let mut out: BTreeMap<&str, &str> = BTreeMap::new();
    for p in &sym.pins {
        let net = out.entry(p.num.as_str()).or_default();
        if net.is_empty() {
            *net = p.net.trim();
        }
    }
    out
}

fn same_net(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// One pin that exists on both sides.
struct Row<'a> {
    sym: usize,
    part: usize,
    num: &'a str,
    old: &'a str,
    new: &'a str,
}

/// Nets that keep exactly their pins and only changed their name.
fn renamed_nets(doc: &PcbDoc, rows: &[Row], dir: SyncDirection) -> BTreeMap<String, String> {
    let mut old_pins: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    let mut new_pins: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, r) in rows.iter().enumerate() {
        old_pins.entry(r.old).or_default().push(i);
        new_pins.entry(r.new).or_default().push(i);
    }
    let taken = |name: &str| match dir {
        SyncDirection::ToPcb => {
            doc.tracks.iter().any(|t| same_net(&t.net, name))
                || doc.vias.iter().any(|v| same_net(&v.net, name))
                || doc.zones.iter().any(|z| same_net(&z.net, name))
                || doc
                    .parts
                    .iter()
                    .any(|p| p.pad_nets.values().any(|n| same_net(n, name)))
        }
        SyncDirection::ToSch => {
            let sch = &doc.schematic;
            sch.labels.iter().any(|l| same_net(l.text.trim(), name))
                || sch
                    .symbols
                    .iter()
                    .any(|s| s.pins.iter().any(|p| same_net(&p.net, name)))
        }
    };
    let mut out = BTreeMap::new();
    for (old, pins) in old_pins {
        let new = rows[pins[0]].new;
        if old.is_empty() || new.is_empty() || same_net(old, new) || taken(new) {
            continue;
        }
        if new_pins.get(new) == Some(&pins) {
            out.insert(old.to_string(), new.to_string());
        }
    }
    out
}

/// Lists what has to change on one side to agree with the other. `doc` is normalised first.
pub fn diff_schematic_pcb(doc: &PcbDoc, dir: SyncDirection) -> Result<SyncReport, Vec<DfError>> {
    let mut doc = doc.clone();
    normalize_schematic(&mut doc)?;
    Ok(diff(&doc, dir))
}

fn diff(doc: &PcbDoc, dir: SyncDirection) -> SyncReport {
    let to_pcb = dir == SyncDirection::ToPcb;
    let mut report = SyncReport {
        direction: dir,
        changes: Vec::new(),
        blockers: Vec::new(),
        warnings: Vec::new(),
    };
    let note = |code: &str, items: Vec<String>| SyncNote {
        code: code.to_string(),
        items,
    };
    let syms = &doc.schematic.symbols;
    if (to_pcb && syms.is_empty()) || (!to_pcb && doc.parts.is_empty()) {
        report.blockers.push(note("empty", Vec::new()));
        return report;
    }
    let mut seen = BTreeSet::new();
    let (mut open, mut twice) = (Vec::new(), Vec::new());
    for s in syms {
        let r = s.refdes.trim();
        if r.is_empty() || r.contains('?') {
            open.push(r.to_string());
        } else if !seen.insert(r.to_ascii_lowercase()) {
            twice.push(r.to_string());
        }
    }
    for (code, items) in [("unnumbered", open), ("duplicate", twice)] {
        if !items.is_empty() {
            report.blockers.push(note(code, items));
        }
    }
    if !report.blockers.is_empty() {
        return report;
    }
    for c in resolve_schematic_nets(&doc.schematic).conflicts {
        report.warnings.push(note("net_conflict", c));
    }

    let library = builtin_doc_footprints();
    let matches = match_items(doc);
    let mut changes: Vec<SyncChange> = Vec::new();
    let mut push = |kind, target: &str, refdes: &str, pin: &str, from: &str, to: &str| {
        let what = match kind {
            SyncChangeKind::Add => "add",
            SyncChangeKind::Remove => "remove",
            SyncChangeKind::Refdes => "refdes",
            SyncChangeKind::Value => "value",
            SyncChangeKind::Footprint => "footprint",
            SyncChangeKind::RenameNet => "rename_net",
            SyncChangeKind::PinNet => "pin_net",
        };
        changes.push(SyncChange {
            id: format!("{what}|{target}|{pin}|{to}"),
            kind,
            target: target.to_string(),
            refdes: refdes.to_string(),
            pin: pin.to_string(),
            from: from.to_string(),
            to: to.to_string(),
            blocked: None,
        });
        changes.len() - 1
    };
    let mut blocked: Vec<(usize, &str)> = Vec::new();
    let mut rows: Vec<Row> = Vec::new();
    for m in &matches {
        match (m.sym, m.part) {
            (Some(si), None) if to_pcb => {
                let s = &syms[si];
                let fp = s.footprint_ref.trim();
                let k = push(SyncChangeKind::Add, &s.id, &s.refdes, "", "", fp);
                if fp.is_empty() {
                    blocked.push((k, "no_footprint"));
                } else if find_footprint(doc, &library, fp).is_none() {
                    blocked.push((k, "unknown_footprint"));
                }
            }
            (Some(si), None) => {
                let s = &syms[si];
                push(SyncChangeKind::Remove, &s.id, &s.refdes, "", &s.value, "");
            }
            (None, Some(pi)) => {
                let p = &doc.parts[pi];
                if to_pcb {
                    let k = push(SyncChangeKind::Remove, &p.id, &p.refdes, "", &p.value, "");
                    if p.locked {
                        blocked.push((k, "locked"));
                    }
                } else {
                    let fp = &p.footprint_ref;
                    push(SyncChangeKind::Add, &p.id, &p.refdes, "", "", fp);
                }
            }
            (Some(si), Some(pi)) => {
                let (s, p) = (&syms[si], &doc.parts[pi]);
                let (id, refdes) = if to_pcb {
                    (&p.id, &p.refdes)
                } else {
                    (&s.id, &s.refdes)
                };
                let turn = |sch: &'_ str, pcb: &'_ str| {
                    let pair = if to_pcb { (pcb, sch) } else { (sch, pcb) };
                    (pair.0.to_string(), pair.1.to_string())
                };
                for (kind, a, b) in [
                    (SyncChangeKind::Refdes, &s.refdes, &p.refdes),
                    (SyncChangeKind::Value, &s.value, &p.value),
                    (
                        SyncChangeKind::Footprint,
                        &s.footprint_ref,
                        &p.footprint_ref,
                    ),
                ] {
                    let (from, to) = turn(a.trim(), b.trim());
                    if from == to {
                        continue;
                    }
                    let k = push(kind, id, refdes, "", &from, &to);
                    if kind != SyncChangeKind::Footprint {
                        continue;
                    }
                    match find_footprint(doc, &library, &to) {
                        _ if to.is_empty() => blocked.push((k, "no_footprint")),
                        None => blocked.push((k, "unknown_footprint")),
                        Some(fp) => {
                            let pads = pad_numbers(&fp);
                            let has = |num: &str| pads.iter().any(|n| n == num);
                            if symbol_nets(s)
                                .iter()
                                .any(|(n, net)| !net.is_empty() && !has(n))
                            {
                                blocked.push((k, "missing_pad"));
                            }
                        }
                    }
                }
                let nets = symbol_nets(s);
                let pads = doc.footprints.get(&p.footprint_ref).map(pad_numbers);
                let pads = pads.unwrap_or_default();
                let mut no_pad = Vec::new();
                for (num, sch_net) in nets.iter() {
                    if !pads.iter().any(|n| n == num) {
                        if !sch_net.is_empty() {
                            no_pad.push(format!("{}.{num}", p.refdes));
                        }
                        continue;
                    }
                    let pcb_net = p.pad_nets.get(*num).map_or("", |n| n.trim());
                    let (old, new) = if to_pcb {
                        (pcb_net, *sch_net)
                    } else {
                        (*sch_net, pcb_net)
                    };
                    rows.push(Row {
                        sym: si,
                        part: pi,
                        num,
                        old,
                        new,
                    });
                }
                let no_pin: Vec<String> = p
                    .pad_nets
                    .iter()
                    .filter(|(n, net)| !net.trim().is_empty() && !nets.contains_key(n.as_str()))
                    .map(|(n, _)| format!("{}.{n}", p.refdes))
                    .collect();
                if !no_pad.is_empty() {
                    report.warnings.push(note("pin_without_pad", no_pad));
                }
                if !no_pin.is_empty() {
                    report.warnings.push(note("pad_without_pin", no_pin));
                }
            }
            (None, None) => {}
        }
    }
    let renamed = renamed_nets(doc, &rows, dir);
    for (from, to) in &renamed {
        push(SyncChangeKind::RenameNet, from, "", "", from, to);
    }
    for r in &rows {
        if same_net(r.old, r.new) || renamed.contains_key(r.old) {
            continue;
        }
        let (id, refdes) = if to_pcb {
            (&doc.parts[r.part].id, &doc.parts[r.part].refdes)
        } else {
            (&syms[r.sym].id, &syms[r.sym].refdes)
        };
        push(SyncChangeKind::PinNet, id, refdes, r.num, r.old, r.new);
    }
    for (k, why) in blocked {
        changes[k].blocked = Some(why.to_string());
    }
    changes.sort_by_key(|c| c.kind);
    report.changes = changes;
    report
}

/// Makes the approved changes and returns the new document. An id that is not in the present
/// difference list, or a change that is blocked, is an error and nothing is changed.
pub fn apply_sync(
    doc: &PcbDoc,
    dir: SyncDirection,
    approved: &[String],
) -> Result<PcbDoc, Vec<DfError>> {
    let mut doc = doc.clone();
    normalize_schematic(&mut doc)?;
    let report = diff(&doc, dir);
    let mut todo = Vec::new();
    let mut errors = Vec::new();
    let approved: BTreeSet<&str> = approved.iter().map(String::as_str).collect();
    for id in approved {
        match report.changes.iter().find(|c| c.id == id) {
            Some(c) if c.blocked.is_none() => todo.push(c.clone()),
            Some(_) => errors.push(DfError::invalid(
                "approved",
                format!("change '{id}' cannot be made"),
            )),
            None => errors.push(DfError::invalid(
                "approved",
                format!("change '{id}' is not in the difference list any more"),
            )),
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    if todo.is_empty() {
        return Ok(doc);
    }
    let matches = match_items(&doc);
    match dir {
        SyncDirection::ToPcb => apply_to_pcb(&mut doc, &todo)?,
        SyncDirection::ToSch => apply_to_sch(&mut doc, &todo)?,
    }
    // Remember the pairs, so a later change of a name is seen as such
    for m in matches {
        if let (Some(si), Some(pi)) = (m.sym, m.part) {
            let id = doc.schematic.symbols[si].id.clone();
            doc.parts[pi]
                .extra
                .insert(SCH_LINK_KEY.to_string(), Value::String(id));
        }
    }
    let gone: BTreeSet<&str> = todo
        .iter()
        .filter(|c| c.kind == SyncChangeKind::Remove)
        .map(|c| c.target.as_str())
        .collect();
    match dir {
        SyncDirection::ToPcb => doc.parts.retain(|p| !gone.contains(p.id.as_str())),
        SyncDirection::ToSch => remove_symbols(&mut doc.schematic, &gone),
    }
    doc.validate()?;
    Ok(doc)
}

/// Declares a net unless it exists, and returns the name the board uses for it.
fn board_net(doc: &mut PcbDoc, ids: &mut IdGen, name: &str) -> String {
    if name.is_empty() {
        return String::new();
    }
    if let Some(n) = doc.nets.iter().find(|n| same_net(n.name.trim(), name)) {
        return n.name.clone();
    }
    let net = DocNet {
        id: ids.next("net"),
        name: name.to_string(),
        class: "Default".to_string(),
        extra: BTreeMap::new(),
    };
    doc.nets.push(net);
    name.to_string()
}

/// Largest distance of copper or courtyard from the footprint origin.
fn footprint_radius(fp: &DocFootprint) -> f64 {
    let pads = fp
        .pads
        .iter()
        .map(|p| p.x.hypot(p.y) + 0.5 * p.w.hypot(p.h));
    let yard = fp.courtyard.iter().map(|c| {
        let x = c.min_x.abs().max(c.max_x.abs());
        x.hypot(c.min_y.abs().max(c.max_y.abs()))
    });
    pads.chain(yard).fold(0.5, f64::max)
}

fn apply_to_pcb(doc: &mut PcbDoc, todo: &[SyncChange]) -> Result<(), Vec<DfError>> {
    let library = builtin_doc_footprints();
    let mut ids = IdGen::new(doc);
    for c in todo.iter().filter(|c| c.kind == SyncChangeKind::RenameNet) {
        let swap = |net: &mut String| {
            if same_net(net.trim(), &c.from) {
                net.clone_from(&c.to);
            }
        };
        let declared = doc.nets.iter().any(|n| same_net(n.name.trim(), &c.to));
        if declared {
            doc.nets.retain(|n| !same_net(n.name.trim(), &c.from));
        }
        doc.nets.iter_mut().for_each(|n| swap(&mut n.name));
        doc.tracks.iter_mut().for_each(|t| swap(&mut t.net));
        doc.vias.iter_mut().for_each(|v| swap(&mut v.net));
        doc.zones.iter_mut().for_each(|z| swap(&mut z.net));
        for p in &mut doc.parts {
            p.pad_nets.values_mut().for_each(swap);
        }
    }

    let edges = doc.board.outline.iter().flat_map(|s| [s.a, s.b]);
    let (mut x0, mut top, mut bottom) = (0.0_f64, f64::NEG_INFINITY, f64::INFINITY);
    for p in edges {
        x0 = x0.max(p[0]);
        top = top.max(p[1]);
        bottom = bottom.min(p[1]);
    }
    for p in &doc.parts {
        let r = doc
            .footprints
            .get(&p.footprint_ref)
            .map_or(0.0, footprint_radius);
        x0 = x0.max(p.x + r);
    }
    if !top.is_finite() || !bottom.is_finite() {
        (top, bottom) = (0.0, 0.0);
    }
    // New parts wait in columns to the right of the board
    let (mut x, mut y, mut col) = (x0 + 3.0, top, 0.0_f64);
    for c in todo {
        let target = c.target.as_str();
        let part = doc.parts.iter().position(|p| p.id == target);
        match (c.kind, part) {
            (SyncChangeKind::Refdes, Some(i)) => doc.parts[i].refdes.clone_from(&c.to),
            (SyncChangeKind::Value, Some(i)) => doc.parts[i].value.clone_from(&c.to),
            (SyncChangeKind::Footprint, Some(i)) => {
                if let Some(fp) = find_footprint(doc, &library, &c.to) {
                    doc.footprints.entry(c.to.clone()).or_insert(fp);
                    doc.parts[i].footprint_ref.clone_from(&c.to);
                }
            }
            (SyncChangeKind::PinNet, Some(i)) => {
                let net = board_net(doc, &mut ids, &c.to);
                if net.is_empty() {
                    doc.parts[i].pad_nets.remove(&c.pin);
                } else {
                    doc.parts[i].pad_nets.insert(c.pin.clone(), net);
                }
            }
            (SyncChangeKind::Add, _) => {
                let sym = doc.schematic.symbols.iter().find(|s| s.id == target);
                let (Some(sym), Some(fp)) = (sym.cloned(), find_footprint(doc, &library, &c.to))
                else {
                    continue;
                };
                let r = footprint_radius(&fp);
                if y < top && y - 2.0 * r < bottom {
                    x += 2.0 * col + 2.0;
                    (y, col) = (top, 0.0);
                }
                col = col.max(r);
                let pads = pad_numbers(&fp);
                doc.footprints.entry(c.to.clone()).or_insert(fp);
                let mut pad_nets = BTreeMap::new();
                for (num, net) in symbol_nets(&sym) {
                    if !net.is_empty() && pads.iter().any(|n| n == num) {
                        pad_nets.insert(num.to_string(), board_net(doc, &mut ids, net));
                    }
                }
                let text = |k: &str| sym.extra.get(k).and_then(Value::as_str).map(str::to_string);
                let link = Value::String(sym.id.clone());
                doc.parts.push(DocPart {
                    id: ids.next("part"),
                    refdes: sym.refdes.clone(),
                    value: sym.value.clone(),
                    mpn: text("mpn").unwrap_or_default(),
                    footprint_ref: c.to.clone(),
                    x: x + r,
                    y: y - r,
                    rot: 0.0,
                    side: BoardSide::Top,
                    locked: false,
                    model3d: text("model3d"),
                    datasheet: text("datasheet"),
                    pad_nets,
                    pin_types: sym
                        .pins
                        .iter()
                        .filter_map(|p| p.pin_type.map(|t| (p.num.clone(), t)))
                        .collect(),
                    extra: carried_source(&sym.extra, Some(link)),
                });
                y -= 2.0 * r + 1.0;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Extra fields that go along with a new part or symbol: origin and licence notes, and the link.
fn carried_source(extra: &BTreeMap<String, Value>, link: Option<Value>) -> BTreeMap<String, Value> {
    let mut out: BTreeMap<String, Value> = extra
        .iter()
        .filter(|(k, _)| !CARRIED.contains(&k.as_str()) && k.as_str() != SCH_LINK_KEY)
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    out.extend(link.map(|l| (SCH_LINK_KEY.to_string(), l)));
    out
}

fn apply_to_sch(doc: &mut PcbDoc, todo: &[SyncChange]) -> Result<(), Vec<DfError>> {
    let mut ids = IdGen::new(doc);
    let old = resolve_schematic_nets(&doc.schematic).pins;
    let mut wanted: BTreeMap<(usize, String), String> = BTreeMap::new();
    for c in todo {
        let target = c.target.as_str();
        let syms = &mut doc.schematic.symbols;
        let Some(i) = syms.iter().position(|s| s.id == target) else {
            continue;
        };
        match c.kind {
            SyncChangeKind::Refdes => syms[i].refdes.clone_from(&c.to),
            SyncChangeKind::Value => syms[i].value.clone_from(&c.to),
            SyncChangeKind::Footprint => syms[i].footprint_ref.clone_from(&c.to),
            SyncChangeKind::PinNet => {
                wanted.insert((i, c.pin.clone()), c.to.clone());
            }
            _ => {}
        }
    }
    let renamed: BTreeMap<&str, &str> = todo
        .iter()
        .filter(|c| c.kind == SyncChangeKind::RenameNet)
        .map(|c| (c.from.as_str(), c.to.as_str()))
        .collect();
    let mut target = resolve_schematic_nets(&doc.schematic).pins;
    for (si, names) in target.iter_mut().enumerate() {
        for (pi, name) in names.iter_mut().enumerate() {
            let num = &doc.schematic.symbols[si].pins[pi].num;
            if let Some(net) = wanted.get(&(si, num.clone())) {
                name.clone_from(net);
            } else if let Some(net) = renamed.get(old[si][pi].as_str()) {
                *name = (*net).to_string();
            }
        }
    }
    redraw_to(&mut doc.schematic, &target, &mut ids)?;

    let mut added: Vec<DocSchSymbol> = Vec::new();
    for c in todo.iter().filter(|c| c.kind == SyncChangeKind::Add) {
        let part = doc.parts.iter().position(|p| p.id == c.target);
        let Some(pi) = part else { continue };
        let id = ids.next("sym");
        let part = &mut doc.parts[pi];
        let pads = doc.footprints.get(&part.footprint_ref).map(pad_numbers);
        let pads = pads.unwrap_or_default();
        let layout = symbol_pin_layout(pads.len());
        let pins = pads.iter().zip(layout).map(|(num, at)| DocSchPin {
            num: num.clone(),
            name: num.clone(),
            x: at[0],
            y: at[1],
            net: part.pad_nets.get(num).cloned().unwrap_or_default(),
            pin_type: part.pin_types.get(num).copied(),
            extra: BTreeMap::new(),
        });
        let mut extra = carried_source(&part.extra, None);
        let carried = [
            Some(part.mpn.clone()).filter(|m| !m.is_empty()),
            part.model3d.clone(),
            part.datasheet.clone(),
        ];
        for (key, value) in CARRIED.iter().zip(carried) {
            extra.extend(value.map(|v| ((*key).to_string(), Value::String(v))));
        }
        added.push(DocSchSymbol {
            id: id.clone(),
            refdes: part.refdes.clone(),
            value: part.value.clone(),
            kind: symbol_kind(&part.refdes, &part.footprint_ref, pads.len()),
            footprint_ref: part.footprint_ref.clone(),
            x: 0.0,
            y: 0.0,
            rot: 0.0,
            pins: pins.collect(),
            extra,
        });
        part.extra
            .insert(SCH_LINK_KEY.to_string(), Value::String(id));
    }
    if !added.is_empty() {
        let y0 = sheet_bottom(&doc.schematic)
            .map_or(25.4, |y| (y / PIN_PITCH_MM).ceil() * PIN_PITCH_MM + 15.24);
        arrange_symbols(&mut added, y0);
        let (wires, labels) = draw_stubs(&added, |prefix| ids.next(prefix));
        doc.schematic.symbols.append(&mut added);
        doc.schematic.wires.extend(wires);
        doc.schematic.labels.extend(labels);
        check_size(&doc.schematic)?;
        write_schematic_nets(&mut doc.schematic);
    }
    Ok(())
}

fn sheet_bottom(sch: &DocSchematic) -> Option<f64> {
    let pins = sch.symbols.iter().flat_map(|s| {
        s.pins
            .iter()
            .map(|p| sch_pin_position(s, p)[1])
            .chain([s.y])
    });
    let wires = sch.wires.iter().flat_map(|w| [w.a[1], w.b[1]]);
    let labels = sch.labels.iter().map(|l| l.y);
    pins.chain(wires).chain(labels).reduce(f64::max)
}

/// Removes symbols together with the wires and labels that then hang on no pin.
fn remove_symbols(sch: &mut DocSchematic, gone: &BTreeSet<&str>) {
    if gone.is_empty() {
        return;
    }
    let t = trace(sch);
    let mut before: BTreeSet<usize> = BTreeSet::new();
    let mut after: BTreeSet<usize> = BTreeSet::new();
    for (sym, groups) in sch.symbols.iter().zip(&t.pin_group) {
        before.extend(groups);
        if !gone.contains(sym.id.as_str()) {
            after.extend(groups);
        }
    }
    let loose = |g: &usize| before.contains(g) && !after.contains(g);
    let mut wires = t.wire_group.iter();
    sch.wires.retain(|_| !wires.next().is_some_and(loose));
    let mut labels = t.label_group.iter();
    sch.labels.retain(|_| !labels.next().is_some_and(loose));
    sch.symbols.retain(|s| !gone.contains(s.id.as_str()));
    write_schematic_nets(sch);
}
