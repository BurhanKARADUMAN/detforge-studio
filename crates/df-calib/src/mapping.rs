//! Data set → DetForge project mapping.
//!
//! `calibration/datasets/<id>/mapping.json` names a template project and dotted-path
//! replacements taken from the data set's setup metadata. [`generate_project`] applies them,
//! parses the result as a [`ProjectFile`] and validates it against the component catalog, so a
//! mapping that refers to a component the library lacks fails loudly (and lists it).

use df_catalog::Catalog;
use df_schema::ProjectFile;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

pub const MAPPING_SCHEMA: &str = "detforge.calibration.mapping/v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MappingKind {
    /// Full chain: source → crystal → sensor → electronics → spectrum.
    SpectrumChain,
    /// Bare sensor illuminated by a light source: only the sensor block of the project is used.
    SensorBench,
    /// Timing (CTR) measurement: full chain plus the timing stage.
    Timing,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MissingComponent {
    pub id: String,
    pub why: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mapping {
    pub schema: String,
    pub dataset: String,
    pub kind: MappingKind,
    /// Template project, relative to the repository root.
    pub template: String,
    /// Project name of the generated project.
    pub name: String,
    /// Dotted path → JSON value (e.g. `"sensor.component_id": "x"`, `"parameters.V_bias.expr": "40.7"`).
    #[serde(default)]
    pub set: BTreeMap<String, Value>,
    /// Which setup field each replacement comes from (documentation and review).
    #[serde(default)]
    pub provenance: BTreeMap<String, String>,
    /// Components the library still lacks for this data set.
    #[serde(default)]
    pub missing_components: Vec<MissingComponent>,
    #[serde(default)]
    pub notes: Vec<String>,
}

pub fn load_mapping(path: &Path) -> Result<Mapping, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let m: Mapping = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    if m.schema != MAPPING_SCHEMA {
        return Err(format!(
            "{}: schema must be {MAPPING_SCHEMA}",
            path.display()
        ));
    }
    Ok(m)
}

/// Sets `value` at a dotted path; every intermediate object must already exist (typos fail).
fn set_path(root: &mut Value, path: &str, value: Value) -> Result<(), String> {
    let mut cur = root;
    let parts: Vec<&str> = path.split('.').collect();
    for (i, p) in parts.iter().enumerate() {
        let last = i + 1 == parts.len();
        cur = match cur {
            Value::Object(map) => {
                if last {
                    map.insert(p.to_string(), value);
                    return Ok(());
                }
                map.get_mut(*p)
                    .ok_or_else(|| format!("'{path}': '{p}' does not exist in the template"))?
            }
            Value::Array(arr) => {
                let idx: usize = p
                    .parse()
                    .map_err(|_| format!("'{path}': '{p}' is not an array index"))?;
                let len = arr.len();
                let slot = arr
                    .get_mut(idx)
                    .ok_or_else(|| format!("'{path}': index {idx} out of range ({len})"))?;
                if last {
                    *slot = value;
                    return Ok(());
                }
                slot
            }
            _ => return Err(format!("'{path}': '{p}' is not an object or array")),
        };
    }
    Ok(())
}

/// Builds and validates the project of a mapping. Errors list every catalog/validation issue
/// together with the components the mapping declares missing.
pub fn generate_project(
    m: &Mapping,
    repo_root: &Path,
    catalog: &Catalog,
) -> Result<ProjectFile, String> {
    let tpl = repo_root.join(&m.template);
    let text = std::fs::read_to_string(&tpl).map_err(|e| format!("{}: {e}", tpl.display()))?;
    // round-trip through ProjectFile so defaulted sections (e.g. study.timing) exist
    let tpl_project: ProjectFile =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", tpl.display()))?;
    let mut v = serde_json::to_value(&tpl_project).map_err(|e| e.to_string())?;
    set_path(&mut v, "name", Value::String(m.name.clone()))?;
    for (path, value) in &m.set {
        set_path(&mut v, path, value.clone())?;
    }
    let project: ProjectFile =
        serde_json::from_value(v).map_err(|e| format!("generated project: {e}"))?;
    let (_, issues) = catalog.validate_project(&project);
    if !issues.is_empty() || !m.missing_components.is_empty() {
        let mut msg: Vec<String> = issues
            .iter()
            .map(|i| format!("{}: {}", i.path.as_deref().unwrap_or("-"), i.message))
            .collect();
        msg.extend(
            m.missing_components
                .iter()
                .map(|c| format!("missing component {}: {}", c.id, c.why)),
        );
        return Err(msg.join("; "));
    }
    Ok(project)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn repo() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn mapping(set: &[(&str, Value)]) -> Mapping {
        Mapping {
            schema: MAPPING_SCHEMA.into(),
            dataset: "t".into(),
            kind: MappingKind::SpectrumChain,
            template: "examples/lyso_sipm_tia.dfproj.json".into(),
            name: "mapped".into(),
            set: set
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
            provenance: BTreeMap::new(),
            missing_components: vec![],
            notes: vec![],
        }
    }

    #[test]
    fn applies_replacements_and_validates_against_the_catalog() {
        let cat = Catalog::load_from_dir(&repo().join("library")).unwrap();
        let m = mapping(&[
            ("source.energy_kev", Value::String("661.657".into())),
            ("sensor.temperature_k", Value::String("293.15".into())),
            ("parameters.V_bias.expr", Value::String("41.0".into())),
            ("study.timing.cfd_fraction", serde_json::json!(0.1)),
        ]);
        let p = generate_project(&m, &repo(), &cat).unwrap();
        assert_eq!(p.name, "mapped");
        assert_eq!(p.source.energy_kev, "661.657");
        assert_eq!(p.sensor.temperature_k.as_deref(), Some("293.15"));
        assert_eq!(p.parameters["V_bias"].expr, "41.0");
        assert_eq!(p.study.timing.cfd_fraction, 0.1);
    }

    #[test]
    fn typos_unknown_components_and_missing_parts_fail() {
        let cat = Catalog::load_from_dir(&repo().join("library")).unwrap();
        let e =
            generate_project(&mapping(&[("sensr.bias_v", "1".into())]), &repo(), &cat).unwrap_err();
        assert!(e.contains("'sensr' does not exist"), "{e}");
        let e = generate_project(
            &mapping(&[("sensor.component_id", "ketek.pm1125".into())]),
            &repo(),
            &cat,
        )
        .unwrap_err();
        assert!(e.contains("unknown component 'ketek.pm1125'"), "{e}");
        let mut m = mapping(&[]);
        m.missing_components.push(MissingComponent {
            id: "scint.clyc".into(),
            why: "no datasheet yet".into(),
        });
        assert!(generate_project(&m, &repo(), &cat)
            .unwrap_err()
            .contains("missing component scint.clyc"));
    }

    #[test]
    #[ignore = "requires local validation/calibration datasets excluded from public release"]
    fn every_library_mapping_parses_and_names_its_dataset() {
        let dir = repo().join("calibration/datasets");
        let lib = crate::load_library(&dir).unwrap();
        let cat = Catalog::load_from_dir(&repo().join("library")).unwrap();
        let mut n = 0;
        for d in &lib {
            let p = dir.join(&d.id).join("mapping.json");
            if !p.is_file() {
                continue;
            }
            n += 1;
            let m = load_mapping(&p).unwrap();
            assert_eq!(m.dataset, d.id);
            // either it generates, or it says which components are missing
            if let Err(e) = generate_project(&m, &repo(), &cat) {
                assert!(!m.missing_components.is_empty(), "{}: {e}", d.id);
            }
        }
        assert!(n >= 1);
    }
}
