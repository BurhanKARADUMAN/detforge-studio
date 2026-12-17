//! Project validation that reports every problem with the JSON path of the offending field.

use crate::expr::{eval_expression, expression_identifiers};
use crate::{ComponentCategory, GeometryShape, ParameterDef, ProjectFile};
use df_core::{join_errors, DfError};
use std::collections::{BTreeMap, BTreeSet};

/// One validation problem: a [`DfError`] of kind `invalid` whose `path` uses dotted
/// JSON-path notation, e.g. `geometry[1].shape.z_mm`.
pub type ValidationIssue = DfError;

/// Joins issues into one human-readable line (legacy `Result<_, String>` APIs).
pub fn join_issues(issues: &[ValidationIssue]) -> String {
    join_errors(issues)
}

/// Resolves parameters and explains every one that fails: syntax error, unknown name,
/// dependency on a broken parameter, or a reference cycle (`A -> B -> A`).
pub fn resolve_parameters_detailed(
    defs: &BTreeMap<String, ParameterDef>,
) -> (BTreeMap<String, f64>, Vec<ValidationIssue>) {
    let mut resolved = BTreeMap::new();
    loop {
        let mut progressed = false;
        for (name, def) in defs {
            if !resolved.contains_key(name) {
                if let Ok(v) = eval_expression(&def.expr, &resolved) {
                    resolved.insert(name.clone(), v);
                    progressed = true;
                }
            }
        }
        if !progressed {
            break;
        }
    }
    if resolved.len() == defs.len() {
        return (resolved, Vec::new());
    }

    // Errors that are the parameter's own fault: evaluate with every defined name bound.
    let all_bound: BTreeMap<String, f64> = defs.keys().map(|k| (k.clone(), 1.0)).collect();
    let mut own_error: BTreeMap<&str, String> = BTreeMap::new();
    for (name, def) in defs {
        if resolved.contains_key(name) {
            continue;
        }
        if let Err(e) = eval_expression(&def.expr, &all_bound) {
            // A dependency-free failure that isn't syntax (e.g. 1/0) also lands here.
            own_error.insert(name, e);
        } else if let Err(e) = eval_expression(&def.expr, &resolved) {
            let deps = expression_identifiers(&def.expr);
            if deps.iter().all(|d| resolved.contains_key(d)) {
                own_error.insert(name, e);
            }
        }
    }

    let mut issues = Vec::new();
    for (name, def) in defs {
        if resolved.contains_key(name) {
            continue;
        }
        let path = format!("parameters.{name}.expr");
        if let Some(e) = own_error.get(name.as_str()) {
            issues.push(DfError::invalid(path, e.clone()));
            continue;
        }
        let unresolved_deps: Vec<String> = expression_identifiers(&def.expr)
            .into_iter()
            .filter(|d| !resolved.contains_key(d))
            .collect();
        let message = match find_cycle(name, defs, &resolved) {
            Some(cycle) => format!("cyclic reference: {}", cycle.join(" -> ")),
            None => format!(
                "depends on unresolved parameter(s): {}",
                unresolved_deps.join(", ")
            ),
        };
        issues.push(DfError::invalid(path, message));
    }
    (resolved, issues)
}

/// Returns a cycle through `start` among unresolved parameters, if one exists.
fn find_cycle(
    start: &str,
    defs: &BTreeMap<String, ParameterDef>,
    resolved: &BTreeMap<String, f64>,
) -> Option<Vec<String>> {
    fn dfs(
        node: &str,
        start: &str,
        defs: &BTreeMap<String, ParameterDef>,
        resolved: &BTreeMap<String, f64>,
        stack: &mut Vec<String>,
        seen: &mut BTreeSet<String>,
    ) -> bool {
        let Some(def) = defs.get(node) else {
            return false;
        };
        for dep in expression_identifiers(&def.expr) {
            if resolved.contains_key(&dep) || !defs.contains_key(&dep) {
                continue;
            }
            if dep == start {
                stack.push(dep);
                return true;
            }
            if seen.insert(dep.clone()) {
                stack.push(dep.clone());
                if dfs(&dep, start, defs, resolved, stack, seen) {
                    return true;
                }
                stack.pop();
            }
        }
        false
    }
    let mut stack = vec![start.to_string()];
    let mut seen = BTreeSet::new();
    dfs(start, start, defs, resolved, &mut stack, &mut seen).then_some(stack)
}

/// Evaluates `expr` at `path`; records an issue and returns `None` on failure.
fn eval_at(
    path: &str,
    expr: &str,
    env: &BTreeMap<String, f64>,
    params_ok: bool,
    issues: &mut Vec<ValidationIssue>,
) -> Option<f64> {
    match eval_expression(expr, env) {
        Ok(v) => Some(v),
        Err(e) => {
            // Unknown-name errors are noise when a parameter already failed to resolve.
            if params_ok || !e.starts_with("Unknown parameter") {
                issues.push(DfError::invalid(path, e));
            }
            None
        }
    }
}

fn positive(
    path: &str,
    expr: &str,
    env: &BTreeMap<String, f64>,
    params_ok: bool,
    issues: &mut Vec<ValidationIssue>,
) -> Option<f64> {
    let v = eval_at(path, expr, env, params_ok, issues)?;
    if v <= 0.0 {
        issues.push(DfError::invalid(
            path,
            format!("must evaluate to > 0 (got {v})"),
        ));
        return None;
    }
    Some(v)
}

const CAD_FORMATS: [&str; 3] = ["stl", "step", "stp"];
const CAD_UNITS: [&str; 7] = ["", "mm", "cm", "m", "um", "µm", "in"];

impl ProjectFile {
    /// Full structural validation. Returns resolved parameters (possibly partial) and all issues.
    pub fn validate_issues(&self) -> (BTreeMap<String, f64>, Vec<ValidationIssue>) {
        let mut issues = Vec::new();
        if !self.schema_version.starts_with("detforge.studio.project/") {
            issues.push(DfError::invalid(
                "schema_version",
                format!("unsupported schema_version '{}'", self.schema_version),
            ));
        }

        let (env, param_issues) = resolve_parameters_detailed(&self.parameters);
        let params_ok = param_issues.is_empty();
        issues.extend(param_issues);

        if self.geometry.is_empty() {
            issues.push(DfError::invalid(
                "geometry",
                "project must define at least one geometry node",
            ));
        }
        let mut ids = BTreeSet::new();
        let mut scint_nodes = 0usize;
        for (i, node) in self.geometry.iter().enumerate() {
            let base = format!("geometry[{i}]");
            if node.id.trim().is_empty() {
                issues.push(DfError::invalid(format!("{base}.id"), "must not be empty"));
            } else if !ids.insert(node.id.as_str()) {
                issues.push(DfError::invalid(
                    format!("{base}.id"),
                    format!("duplicate geometry id '{}'", node.id),
                ));
            }
            if node.role == "scintillator" {
                scint_nodes += 1;
            }
            let p = |f: &str| format!("{base}.shape.{f}");
            match &node.shape {
                GeometryShape::Box { x_mm, y_mm, z_mm } => {
                    for (f, e) in [("x_mm", x_mm), ("y_mm", y_mm), ("z_mm", z_mm)] {
                        positive(&p(f), e, &env, params_ok, &mut issues);
                    }
                }
                GeometryShape::Cylinder {
                    radius_mm,
                    length_mm,
                } => {
                    positive(&p("radius_mm"), radius_mm, &env, params_ok, &mut issues);
                    positive(&p("length_mm"), length_mm, &env, params_ok, &mut issues);
                }
                GeometryShape::HexPrism {
                    across_flats_mm,
                    length_mm,
                } => {
                    positive(
                        &p("across_flats_mm"),
                        across_flats_mm,
                        &env,
                        params_ok,
                        &mut issues,
                    );
                    positive(&p("length_mm"), length_mm, &env, params_ok, &mut issues);
                }
                GeometryShape::ExternalCad { format, path, unit } => {
                    if !CAD_FORMATS.contains(&format.trim().to_ascii_lowercase().as_str()) {
                        issues.push(DfError::invalid(
                            p("format"),
                            format!("unsupported CAD format '{format}' (use stl|step|stp)"),
                        ));
                    }
                    if path.trim().is_empty() {
                        issues.push(DfError::invalid(p("path"), "must not be empty"));
                    }
                    if !CAD_UNITS.contains(&unit.trim().to_ascii_lowercase().as_str()) {
                        issues.push(DfError::invalid(
                            p("unit"),
                            format!("unsupported length unit '{unit}' (use mm|cm|m|um|in)"),
                        ));
                    }
                }
            }
        }
        if !self.geometry.is_empty() && scint_nodes != 1 {
            issues.push(DfError::invalid(
                "geometry",
                format!("exactly one node must have role 'scintillator' (found {scint_nodes})"),
            ));
        }

        if self.source.particle.trim().is_empty() {
            issues.push(DfError::invalid("source.particle", "must not be empty"));
        }
        positive(
            "source.energy_kev",
            &self.source.energy_kev,
            &env,
            params_ok,
            &mut issues,
        );
        if let Some(n) = &self.source.nuclide {
            if !crate::NUCLIDES.contains(&n.as_str()) {
                issues.push(DfError::invalid(
                    "source.nuclide",
                    format!("unknown nuclide '{n}' (use {})", crate::NUCLIDES.join("|")),
                ));
            }
        }
        {
            use crate::SourceGeometry as G;
            let (r, d) = match &self.source.geometry {
                G::Pencil => (None, None),
                G::Point { distance_mm } => (None, Some(*distance_mm)),
                G::Disk {
                    radius_mm,
                    distance_mm,
                } => (Some(*radius_mm), Some(*distance_mm)),
                G::Beam { radius_mm } => (Some(*radius_mm), None),
            };
            if r.is_some_and(|r| !(r.is_finite() && r > 0.0)) {
                issues.push(DfError::invalid("source.geometry.radius_mm", "must be > 0"));
            }
            if d.is_some_and(|d| !(d.is_finite() && d > 0.0)) {
                issues.push(DfError::invalid(
                    "source.geometry.distance_mm",
                    "must be > 0",
                ));
            }
        }
        if self.source.events == 0 {
            issues.push(DfError::invalid("source.events", "must be > 0"));
        }
        let non_negative = [
            ("source.activity_bq", self.source.activity_bq),
            ("source.dead_time_ns", self.source.dead_time_ns),
            (
                "source.pileup_resolving_ns",
                self.source.pileup_resolving_ns,
            ),
        ];
        for (path, v) in non_negative {
            if let Some(v) = v {
                if !v.is_finite() || v < 0.0 {
                    issues.push(DfError::invalid(path, "must be finite and >= 0"));
                }
            }
        }
        if let Some(d) = self.source.distance_mm {
            if !d.is_finite() || d <= 0.0 {
                issues.push(DfError::invalid(
                    "source.distance_mm",
                    "must be finite and > 0",
                ));
            }
        }
        if !self.source.isotope_mix.is_empty() {
            let mut total_w = 0.0;
            for (i, entry) in self.source.isotope_mix.iter().enumerate() {
                if crate::lookup_isotope(&entry.isotope).is_none() {
                    issues.push(DfError::invalid(
                        format!("source.isotope_mix[{i}].isotope"),
                        format!("unknown isotope '{}'", entry.isotope),
                    ));
                }
                if !entry.weight.is_finite() || entry.weight < 0.0 {
                    issues.push(DfError::invalid(
                        format!("source.isotope_mix[{i}].weight"),
                        "must be finite and >= 0",
                    ));
                } else {
                    total_w += entry.weight;
                }
            }
            if total_w <= 0.0 {
                issues.push(DfError::invalid(
                    "source.isotope_mix",
                    "total weight must be > 0",
                ));
            }
        }
        for (i, layer) in self.shielding_layers.iter().enumerate() {
            if let Err(e) = layer.validate() {
                issues.push(DfError::invalid(format!("shielding_layers[{i}]"), e));
            }
        }

        positive(
            "sensor.bias_v",
            &self.sensor.bias_v,
            &env,
            params_ok,
            &mut issues,
        );
        if let Some(t) = &self.sensor.temperature_k {
            positive("sensor.temperature_k", t, &env, params_ok, &mut issues);
        }
        for (name, expr) in &self.sensor.parameter_overrides {
            let path = format!("sensor.parameter_overrides.{name}");
            if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                issues.push(DfError::invalid(
                    &path,
                    "parameter names are letters, digits and _",
                ));
                continue;
            }
            if let Some(v) = eval_at(&path, expr, &env, params_ok, &mut issues) {
                if !v.is_finite() || v < 0.0 {
                    issues.push(DfError::invalid(
                        &path,
                        format!("must be finite and >= 0 (got {v})"),
                    ));
                }
            }
        }
        let eff = self.sensor.optical_collection_eff;
        if !(eff > 0.0 && eff <= 1.0) {
            issues.push(DfError::invalid(
                "sensor.optical_collection_eff",
                format!("must be in (0, 1] (got {eff})"),
            ));
        }

        let el = &self.electronics;
        positive(
            "electronics.feedback_r_ohm",
            &el.feedback_r_ohm,
            &env,
            params_ok,
            &mut issues,
        );
        positive(
            "electronics.bandwidth_mhz",
            &el.bandwidth_mhz,
            &env,
            params_ok,
            &mut issues,
        );
        positive(
            "electronics.temperature_k",
            &el.temperature_k,
            &env,
            params_ok,
            &mut issues,
        );
        if el.spice_event_subset == 0 {
            issues.push(DfError::invalid(
                "electronics.spice_event_subset",
                "must be > 0",
            ));
        }
        if !(el.rail_v.is_finite() && el.rail_v > 0.0) {
            issues.push(DfError::invalid(
                "electronics.rail_v",
                format!("must be > 0 (got {})", el.rail_v),
            ));
        }
        let tc = &self.study.timing;
        if !(tc.cfd_fraction > 0.0 && tc.cfd_fraction < 1.0) {
            issues.push(DfError::invalid(
                "study.timing.cfd_fraction",
                format!("must be in (0, 1) (got {})", tc.cfd_fraction),
            ));
        }
        if tc.max_events == 0 || tc.max_events > 100_000 {
            issues.push(DfError::invalid(
                "study.timing.max_events",
                format!("must be in 1..=100000 (got {})", tc.max_events),
            ));
        }
        if !(1e-4..=1.0).contains(&tc.dt_ns) {
            issues.push(DfError::invalid(
                "study.timing.dt_ns",
                format!("must be in [0.0001, 1] ns (got {})", tc.dt_ns),
            ));
        }
        if let Some(t) = tc.le_threshold_mv {
            if !(t > 0.0 && t.is_finite()) {
                issues.push(DfError::invalid(
                    "study.timing.le_threshold_mv",
                    format!("must be > 0 (got {t})"),
                ));
            }
        }
        if self.study.mca_bins < 4 {
            issues.push(DfError::invalid(
                "study.mca_bins",
                format!("must be >= 4 (got {})", self.study.mca_bins),
            ));
        }
        if let Some(ph) = &self.physics {
            issues.extend(ph.issues());
        }
        if let Some(pcb) = &self.pcb {
            issues.extend(pcb.issues());
        }
        (env, issues)
    }

    /// Checks that every referenced component exists and has a fitting category.
    /// `lookup` returns the category of a library component, or `None` if unknown.
    pub fn check_component_refs(
        &self,
        lookup: impl Fn(&str) -> Option<ComponentCategory>,
    ) -> Vec<ValidationIssue> {
        use ComponentCategory as C;
        let mut issues = Vec::new();
        let mut check = |path: String, id: &str, allowed: &[C], what: &str| match lookup(id) {
            None => issues.push(DfError::invalid(path, format!("unknown component '{id}'"))),
            Some(cat) if !allowed.is_empty() && !allowed.contains(&cat) => {
                issues.push(DfError::invalid(
                    path,
                    format!("component '{id}' is {cat:?}, expected {what}"),
                ))
            }
            Some(_) => {}
        };
        check(
            "scintillator_component_id".into(),
            &self.scintillator_component_id,
            &[C::Scintillator],
            "a scintillator",
        );
        check(
            "sensor.component_id".into(),
            &self.sensor.component_id,
            &[C::Sipm, C::Pmt, C::Semiconductor],
            "a sensor (sipm|pmt|semiconductor)",
        );
        check(
            "electronics.circuit_component_id".into(),
            &self.electronics.circuit_component_id,
            &[C::Circuit],
            "a circuit",
        );
        for (i, node) in self.geometry.iter().enumerate() {
            if let Some(r) = &node.component_ref {
                let allowed: &[C] = if node.role == "scintillator" {
                    &[C::Scintillator]
                } else {
                    &[]
                };
                check(
                    format!("geometry[{i}].component_ref"),
                    r,
                    allowed,
                    "a scintillator",
                );
            }
        }
        issues
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> ProjectFile {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let text =
            std::fs::read_to_string(root.join("examples/lyso_sipm_tia.dfproj.json")).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    fn paths(issues: &[ValidationIssue]) -> Vec<&str> {
        issues
            .iter()
            .map(|i| i.path.as_deref().unwrap_or(""))
            .collect()
    }

    fn def(expr: &str) -> ParameterDef {
        ParameterDef {
            expr: expr.into(),
            unit: String::new(),
            description: String::new(),
        }
    }

    #[test]
    fn example_project_has_no_issues() {
        let (env, issues) = example().validate_issues();
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(env["L_scint"], 20.0);
    }

    #[test]
    fn reports_all_bad_fields_with_paths() {
        let mut p = example();
        p.parameters.insert("L_scint".into(), def("-5"));
        p.geometry[1].id = "lyso_crystal".into();
        p.sensor.optical_collection_eff = 1.5;
        p.study.mca_bins = 0;
        p.source.events = 0;
        let (_, issues) = p.validate_issues();
        let ps = paths(&issues);
        for want in [
            "geometry[0].shape.z_mm",
            "geometry[1].id",
            "sensor.optical_collection_eff",
            "study.mca_bins",
            "source.events",
        ] {
            assert!(ps.contains(&want), "missing {want} in {ps:?}");
        }
        assert!(issues[0].message.contains("> 0"), "{}", issues[0]);
    }

    #[test]
    fn source_geometry_nuclide_and_hex_prism_are_checked() {
        let mut p = example();
        p.source.nuclide = Some("am241".into());
        p.source.geometry = crate::SourceGeometry::Disk {
            radius_mm: 0.0,
            distance_mm: -1.0,
        };
        p.geometry[0].shape = GeometryShape::HexPrism {
            across_flats_mm: "0".into(),
            length_mm: "10".into(),
        };
        let (_, issues) = p.validate_issues();
        let ps = paths(&issues);
        for want in [
            "source.nuclide",
            "source.geometry.radius_mm",
            "source.geometry.distance_mm",
            "geometry[0].shape.across_flats_mm",
        ] {
            assert!(ps.contains(&want), "missing {want} in {ps:?}");
        }
        // JSON round trip: the default pencil source is not written out
        let mut ok = example();
        ok.source.nuclide = Some("co60".into());
        ok.source.geometry = crate::SourceGeometry::Point { distance_mm: 25.0 };
        assert!(ok.validate_issues().1.is_empty());
        let v = serde_json::to_value(&example().source).unwrap();
        assert!(v.get("geometry").is_none() && v.get("nuclide").is_none());
        let back: crate::SourceConfig =
            serde_json::from_value(serde_json::json!({"particle": "gamma", "energy_kev": "511",
                "events": 10, "geometry": {"kind": "beam", "radius_mm": 1.0}}))
            .unwrap();
        assert_eq!(
            back.geometry,
            crate::SourceGeometry::Beam { radius_mm: 1.0 }
        );
    }

    #[test]
    fn distinguishes_cycle_unknown_syntax_and_dependent() {
        let mut defs = BTreeMap::new();
        defs.insert("A".into(), def("B + 1"));
        defs.insert("B".into(), def("2 * A"));
        defs.insert("C".into(), def("nope * 3"));
        defs.insert("D".into(), def("(1 + 2"));
        defs.insert("E".into(), def("C + 1"));
        defs.insert("F".into(), def("1e3 + 2"));
        let (env, issues) = resolve_parameters_detailed(&defs);
        assert_eq!(env["F"], 1002.0);
        let msg = |n: &str| {
            issues
                .iter()
                .find(|i| i.path.as_deref() == Some(format!("parameters.{n}.expr").as_str()))
                .map(|i| i.message.clone())
                .unwrap_or_default()
        };
        assert_eq!(msg("A"), "cyclic reference: A -> B -> A");
        assert_eq!(msg("B"), "cyclic reference: B -> A -> B");
        assert!(
            msg("C").contains("Unknown parameter 'nope'"),
            "{}",
            msg("C")
        );
        assert!(msg("D").contains("parenthesis"), "{}", msg("D"));
        assert!(
            msg("E").contains("unresolved parameter(s): C"),
            "{}",
            msg("E")
        );
        assert_eq!(issues.len(), 5);
    }

    #[test]
    fn broken_parameter_does_not_cascade_unknown_name_errors() {
        let mut p = example();
        p.parameters.insert("L_scint".into(), def("L_scint * 2"));
        let (_, issues) = p.validate_issues();
        assert_eq!(
            paths(&issues),
            vec!["parameters.L_scint.expr"],
            "{issues:?}"
        );
    }

    #[test]
    fn requires_exactly_one_scintillator_and_valid_cad_fields() {
        let mut p = example();
        p.geometry[1].role = "scintillator".into();
        p.geometry[0].shape = GeometryShape::ExternalCad {
            format: "obj".into(),
            path: " ".into(),
            unit: "furlong".into(),
        };
        let (_, issues) = p.validate_issues();
        let ps = paths(&issues);
        for want in [
            "geometry",
            "geometry[0].shape.format",
            "geometry[0].shape.path",
            "geometry[0].shape.unit",
        ] {
            assert!(ps.contains(&want), "missing {want} in {ps:?}");
        }
    }

    #[test]
    fn component_refs_check_existence_and_category() {
        let p = example();
        let sensor_id = p.sensor.component_id.clone();
        let lookup = |id: &str| {
            if id == "scint.lyso_ce" {
                Some(ComponentCategory::Scintillator)
            } else if id == sensor_id {
                Some(ComponentCategory::Circuit)
            } else {
                None
            }
        };
        let issues = p.check_component_refs(lookup);
        let ps = paths(&issues);
        assert_eq!(
            ps,
            vec!["sensor.component_id", "electronics.circuit_component_id"],
            "{issues:?}"
        );
        assert!(issues[0].message.contains("expected a sensor"));
        assert!(issues[1].message.contains("unknown component"));
    }

    #[test]
    fn project_validates_optional_pcb_block_with_dotted_paths() {
        let mut p = example();
        let pcb: crate::pcb::PcbBoardConfig = serde_json::from_value(serde_json::json!({
            "name": "Bad Test Board",
            "stackup": {
                "layers": [
                    {"name": "F.Cu", "kind": "copper", "thickness_mm": 0.035, "role": "signal"},
                    {"name": "B.Cu", "kind": "copper", "thickness_mm": 0.035, "role": "plane"}
                ]
            },
            "outline": {
                "kind": "rectangle",
                "width_mm": 20.0,
                "height_mm": 15.0
            },
            "design_rules": {
                "min_trace_width_mm": 0.20,
                "default_trace_width_mm": 0.15
            }
        }))
        .unwrap();
        p.pcb = Some(pcb);
        let (_, issues) = p.validate_issues();
        let ps = paths(&issues);
        for want in [
            "pcb.stackup.layers[1]",
            "pcb.design_rules.default_trace_width_mm",
        ] {
            assert!(ps.contains(&want), "missing {want} in {ps:?}");
        }
    }
}
