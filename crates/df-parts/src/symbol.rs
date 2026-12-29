//! KiCad `.kicad_sym` reader: library listing, `extends` resolution, pin and property
//! extraction, and self-contained symbol extraction (parent chain included).

use crate::error::{PartsError, Result};
use crate::sexpr::{self, Node};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

const MAX_EXTENDS_DEPTH: usize = 16;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SymbolPin {
    pub number: String,
    pub name: String,
    pub electrical: String,
    pub hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ResolvedSymbol {
    pub name: String,
    /// `[child, parent, grandparent, ..]`; length 1 when the symbol does not use `extends`.
    pub extends_chain: Vec<String>,
    /// Properties merged parent -> child (child wins).
    pub properties: BTreeMap<String, String>,
    pub pins: Vec<SymbolPin>,
    /// Symbol of the chain that actually carries the pins.
    pub pins_from: String,
}

pub struct SymbolLib {
    pub version: Option<String>,
    pub entries: Vec<Node>,
}

fn symbol_name(n: &Node) -> Option<&str> {
    n.list()?.get(1)?.atom()
}

impl SymbolLib {
    pub fn parse(text: &str) -> Result<Self> {
        let root = sexpr::parse(text)
            .map_err(|e| PartsError::Upstream(format!("kicad_sym çözülemedi: {e}")))?;
        if root.head() != Some("kicad_symbol_lib") {
            return Err(PartsError::Upstream(
                "kicad_sym kökü (kicad_symbol_lib ...) değil".into(),
            ));
        }
        let version = root
            .child("version")
            .and_then(|v| v.get(1))
            .and_then(Node::atom)
            .map(str::to_string);
        let entries = root
            .list()
            .unwrap_or(&[])
            .iter()
            .skip(1)
            .filter(|n| n.head() == Some("symbol"))
            .cloned()
            .collect();
        Ok(Self { version, entries })
    }

    pub fn names(&self) -> Vec<&str> {
        self.entries.iter().filter_map(symbol_name).collect()
    }

    pub fn find(&self, name: &str) -> Option<&Node> {
        self.entries.iter().find(|n| symbol_name(n) == Some(name))
    }

    /// Adds the symbols of `other` that are not present yet (unpacked libraries: one file each).
    pub fn merge(&mut self, other: SymbolLib) {
        for n in other.entries {
            if symbol_name(&n).is_some_and(|x| self.find(x).is_none()) {
                self.entries.push(n);
            }
        }
    }

    /// First `extends` target in the chain of `name` that this library does not hold.
    pub fn missing_parent(&self, name: &str) -> Option<String> {
        let mut node = self.find(name)?;
        for _ in 0..MAX_EXTENDS_DEPTH {
            let parent = node.child("extends")?.get(1)?.atom()?;
            match self.find(parent) {
                Some(p) => node = p,
                None => return Some(parent.to_string()),
            }
        }
        None
    }

    /// `[child, parent, ...]` nodes following `extends`; errors on missing parent or cycle.
    fn chain(&self, name: &str) -> Result<Vec<&Node>> {
        let mut out: Vec<&Node> = Vec::new();
        let mut seen = BTreeSet::new();
        let mut cur = name.to_string();
        loop {
            if out.len() >= MAX_EXTENDS_DEPTH || !seen.insert(cur.clone()) {
                return Err(PartsError::Upstream(format!(
                    "extends döngüsü ya da derinlik aşımı: {name}"
                )));
            }
            let node = self.find(&cur).ok_or_else(|| {
                if out.is_empty() {
                    PartsError::NotFound(format!("sembol kütüphanede yok: {cur}"))
                } else {
                    PartsError::Upstream(format!(
                        "extends hedefi kütüphanede yok: {cur} ({name} için)"
                    ))
                }
            })?;
            out.push(node);
            match node
                .child("extends")
                .and_then(|e| e.get(1))
                .and_then(Node::atom)
            {
                Some(parent) => cur = parent.to_string(),
                None => return Ok(out),
            }
        }
    }

    pub fn resolve(&self, name: &str) -> Result<ResolvedSymbol> {
        let chain = self.chain(name)?;
        let mut properties = BTreeMap::new();
        for node in chain.iter().rev() {
            for p in node.children("property") {
                let l = p.list().unwrap_or(&[]);
                if let (Some(k), Some(v)) =
                    (l.get(1).and_then(Node::atom), l.get(2).and_then(Node::atom))
                {
                    properties.insert(k.to_string(), v.to_string());
                }
            }
        }
        let mut pins = Vec::new();
        let mut pins_from = name.to_string();
        for node in &chain {
            let mut found = Vec::new();
            collect_pins(node, &mut found);
            if !found.is_empty() {
                pins = found;
                pins_from = symbol_name(node).unwrap_or(name).to_string();
                break;
            }
        }
        // De Morgan / unit duplicates carry the same number: keep the first.
        let mut seen = BTreeSet::new();
        pins.retain(|p| seen.insert(p.number.clone()));
        Ok(ResolvedSymbol {
            name: name.to_string(),
            extends_chain: chain
                .iter()
                .filter_map(|n| symbol_name(n).map(str::to_string))
                .collect(),
            properties,
            pins,
            pins_from,
        })
    }

    /// Self-contained `.kicad_sym` text holding the symbol and its `extends` parents.
    pub fn extract_text(&self, name: &str) -> Result<String> {
        let chain = self.chain(name)?;
        let mut items = vec![
            Node::a("kicad_symbol_lib"),
            Node::List(vec![
                Node::a("version"),
                Node::a(self.version.as_deref().unwrap_or("20231120")),
            ]),
            Node::List(vec![Node::a("generator"), Node::q("detforge_parts")]),
        ];
        for n in chain.into_iter().rev() {
            items.push(n.clone());
        }
        Ok(sexpr::write(&Node::List(items)))
    }
}

fn collect_pins(node: &Node, out: &mut Vec<SymbolPin>) {
    for c in node.list().unwrap_or(&[]).iter().skip(2) {
        match c.head() {
            Some("pin") => {
                let l = c.list().unwrap_or(&[]);
                let electrical = l.get(1).and_then(Node::atom).unwrap_or("").to_string();
                let hidden = l.iter().any(|x| x.atom() == Some("hide"))
                    || c.child("hide")
                        .is_some_and(|h| h.get(1).and_then(Node::atom) != Some("no"));
                let name = c
                    .child("name")
                    .and_then(|n| n.get(1))
                    .and_then(Node::atom)
                    .unwrap_or("")
                    .to_string();
                let number = c
                    .child("number")
                    .and_then(|n| n.get(1))
                    .and_then(Node::atom)
                    .unwrap_or("")
                    .to_string();
                out.push(SymbolPin {
                    number,
                    name,
                    electrical,
                    hidden,
                });
            }
            Some("symbol") => collect_pins(c, out),
            _ => {}
        }
    }
}

#[cfg(test)]
pub(crate) fn tests_lib() -> &'static str {
    tests::LIB
}

#[cfg(test)]
mod tests {
    use super::*;

    // Hand-written synthetic library (not KiCad data).
    pub const LIB: &str = r#"(kicad_symbol_lib (version 20231120) (generator "t")
  (symbol "BASE" (pin_names (offset 0)) (in_bom yes)
    (property "Reference" "U" (at 0 0 0))
    (property "Value" "BASE" (at 0 0 0))
    (property "Footprint" "Pkg:FP5" (at 0 0 0))
    (property "Description" "base part" (at 0 0 0))
    (symbol "BASE_0_1" (rectangle (start 0 0) (end 1 1)))
    (symbol "BASE_1_1"
      (pin input line (at 0 0 0) (length 2) (name "IN" (effects)) (number "1" (effects)))
      (pin power_in line (at 0 1 0) (length 2) (name "GND" (effects)) (number "2" (effects)))
      (pin output line (at 0 2 0) (length 2) (hide) (name "OUT" (effects)) (number "3" (effects)))))
  (symbol "BASE_ALT" (extends "BASE")
    (property "Value" "ALT" (at 0 0 0))
    (property "Footprint" "" (at 0 0 0)))
  (symbol "LOOP_A" (extends "LOOP_B"))
  (symbol "LOOP_B" (extends "LOOP_A"))
  (symbol "ORPHAN" (extends "NOPE"))
)"#;

    #[test]
    fn resolves_extends_with_inherited_pins() {
        let lib = SymbolLib::parse(LIB).unwrap();
        let alt = lib.resolve("BASE_ALT").unwrap();
        assert_eq!(alt.extends_chain, ["BASE_ALT", "BASE"]);
        assert_eq!(alt.pins_from, "BASE");
        assert_eq!(alt.pins.len(), 3);
        assert_eq!(alt.properties["Value"], "ALT");
        assert_eq!(alt.properties["Footprint"], "");
        assert_eq!(alt.properties["Description"], "base part");
        assert!(alt.pins.iter().find(|p| p.number == "3").unwrap().hidden);
        assert!(!alt.pins.iter().find(|p| p.number == "1").unwrap().hidden);
        let base = lib.resolve("BASE").unwrap();
        assert_eq!(base.properties["Footprint"], "Pkg:FP5");
    }

    #[test]
    fn extends_cycle_and_missing_parent_are_errors() {
        let lib = SymbolLib::parse(LIB).unwrap();
        assert!(matches!(
            lib.resolve("LOOP_A"),
            Err(PartsError::Upstream(_))
        ));
        assert!(matches!(
            lib.resolve("ORPHAN"),
            Err(PartsError::Upstream(_))
        ));
        assert!(matches!(lib.resolve("NONE"), Err(PartsError::NotFound(_))));
    }

    #[test]
    fn extracted_text_is_self_contained() {
        let lib = SymbolLib::parse(LIB).unwrap();
        let text = lib.extract_text("BASE_ALT").unwrap();
        let again = SymbolLib::parse(&text).unwrap();
        assert_eq!(again.names(), ["BASE", "BASE_ALT"]);
        assert_eq!(
            again.resolve("BASE_ALT").unwrap(),
            lib.resolve("BASE_ALT").unwrap()
        );
    }

    #[test]
    fn rejects_non_symbol_lib() {
        assert!(SymbolLib::parse("(footprint \"x\")").is_err());
        assert!(SymbolLib::parse("nonsense").is_err());
    }
}
