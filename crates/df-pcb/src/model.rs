use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ComponentKind {
    Resistor,
    Capacitor,
    Inductor,
    VoltageSource,
    CurrentSource,
    Diode,
    Vcvs,
    Vccs,
    Bjt,
    Mosfet,
    Subcircuit,
}

impl ComponentKind {
    /// Kind from the SPICE reference designator's first letter (case-insensitive).
    pub fn from_refdes(refdes: &str) -> Option<Self> {
        Some(match refdes.chars().next()?.to_ascii_uppercase() {
            'R' => Self::Resistor,
            'C' => Self::Capacitor,
            'L' => Self::Inductor,
            'V' => Self::VoltageSource,
            'I' => Self::CurrentSource,
            'D' => Self::Diode,
            'E' => Self::Vcvs,
            'G' => Self::Vccs,
            'Q' => Self::Bjt,
            'M' => Self::Mosfet,
            'X' => Self::Subcircuit,
            _ => return None,
        })
    }

    /// Fixed pin count (`None` for subcircuits).
    pub fn pin_count(self) -> Option<usize> {
        match self {
            Self::Resistor
            | Self::Capacitor
            | Self::Inductor
            | Self::VoltageSource
            | Self::CurrentSource
            | Self::Diode => Some(2),
            Self::Bjt => Some(3),
            Self::Vcvs | Self::Vccs | Self::Mosfet => Some(4),
            Self::Subcircuit => None,
        }
    }

    pub(crate) fn pin_names(self) -> &'static [&'static str] {
        match self {
            Self::Resistor | Self::Capacitor | Self::Inductor => &["1", "2"],
            Self::VoltageSource | Self::CurrentSource => &["+", "-"],
            Self::Diode => &["A", "K"],
            Self::Bjt => &["C", "B", "E"],
            Self::Mosfet => &["D", "G", "S", "B"],
            Self::Vcvs | Self::Vccs => &["+", "-", "c+", "c-"],
            Self::Subcircuit => &[],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pin {
    pub name: String,
    pub net: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Component {
    pub refdes: String,
    pub kind: ComponentKind,
    pub pins: Vec<Pin>,
    /// Value / model / source spec text after the pins (for `X`: `K=V` parameters only).
    pub value: String,
    /// Subcircuit name for `X` components.
    pub subckt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Subckt {
    pub name: String,
    pub ports: Vec<String>,
    /// Default parameters as `(NAME, value)` text pairs.
    pub params: Vec<(String, String)>,
    pub components: Vec<Component>,
    /// Raw `.model` cards.
    pub models: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Schematic {
    pub title: String,
    pub subckts: Vec<Subckt>,
    pub components: Vec<Component>,
    pub models: Vec<String>,
    /// Other dot cards (`.temp`, `.tran`, ...); a `.control` block is one entry with embedded newlines.
    pub directives: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetInfo {
    pub name: String,
    pub is_ground: bool,
    /// `(refdes, pin name)` connections.
    pub pins: Vec<(String, String)>,
}

pub fn is_ground(net: &str) -> bool {
    net == "0" || net.eq_ignore_ascii_case("gnd")
}

/// Nets of one scope, sorted by name.
pub fn nets_of(components: &[Component]) -> Vec<NetInfo> {
    let mut map: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for c in components {
        for p in &c.pins {
            map.entry(p.net.clone())
                .or_default()
                .push((c.refdes.clone(), p.name.clone()));
        }
    }
    map.into_iter()
        .map(|(name, pins)| NetInfo {
            is_ground: is_ground(&name),
            name,
            pins,
        })
        .collect()
}

impl Schematic {
    /// Nets of the top-level scope.
    pub fn nets(&self) -> Vec<NetInfo> {
        nets_of(&self.components)
    }

    pub fn component(&self, refdes: &str) -> Option<&Component> {
        self.components.iter().find(|c| c.refdes == refdes)
    }

    pub fn subckt(&self, name: &str) -> Option<&Subckt> {
        self.subckts
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
    }

    /// Structural checks; returns human-readable issues (empty = clean).
    pub fn validate(&self) -> Vec<String> {
        let mut issues = Vec::new();
        check_scope("top", &self.components, &mut issues);
        for s in &self.subckts {
            let scope = format!("subckt {}", s.name);
            check_scope(&scope, &s.components, &mut issues);
            for p in &s.ports {
                let used = s
                    .components
                    .iter()
                    .any(|c| c.pins.iter().any(|pin| &pin.net == p));
                if !used {
                    issues.push(format!("{scope}: port '{p}' is not connected inside"));
                }
            }
        }
        for c in &self.components {
            if let Some(name) = &c.subckt {
                match self.subckt(name) {
                    None => {
                        issues.push(format!("top: {} uses undefined subckt '{name}'", c.refdes))
                    }
                    Some(s) if s.ports.len() != c.pins.len() => issues.push(format!(
                        "top: {} has {} pins but subckt '{name}' has {} ports",
                        c.refdes,
                        c.pins.len(),
                        s.ports.len()
                    )),
                    _ => {}
                }
            }
        }
        issues
    }
}

fn check_scope(scope: &str, comps: &[Component], issues: &mut Vec<String>) {
    let mut seen = std::collections::BTreeSet::new();
    for c in comps {
        if !seen.insert(c.refdes.to_ascii_uppercase()) {
            issues.push(format!("{scope}: duplicate refdes '{}'", c.refdes));
        }
    }
    let nets = nets_of(comps);
    if !comps.is_empty() && !nets.iter().any(|n| n.is_ground) {
        issues.push(format!("{scope}: no ground net (0/gnd)"));
    }
    for n in &nets {
        if !n.is_ground && n.pins.len() == 1 {
            issues.push(format!(
                "{scope}: net '{}' has a single pin ({}.{})",
                n.name, n.pins[0].0, n.pins[0].1
            ));
        }
    }
}
