use df_core::{sha256_bytes, TabulatedCurve};
use df_schema::{ComponentCategory, ComponentManifest, ProjectFile, ValidationIssue};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub mod assistant;
pub mod knowledge;
pub use assistant::{
    answer_question, call_ollama_chat, guide_start, validate_loopback_ollama_url, AskRequest,
    AskResponse, GuidedApplyPayload, GuidedStartRequest, GuidedStartResponse, OllamaConfig,
};
pub use knowledge::{KnowledgeDocument, KnowledgeIndex, SearchHit};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpiceSubcircuitInfo {
    pub name: String,
    pub pins: Vec<String>,
    pub file_path: String,
    pub sha256: String,
}

#[derive(Debug, Clone)]
pub struct LoadedComponent {
    pub root_dir: PathBuf,
    pub manifest: ComponentManifest,
    pub manifest_hash: String,
    pub curves: BTreeMap<String, TabulatedCurve>,
    pub spice_subcircuits: Vec<SpiceSubcircuitInfo>,
    pub spice_source: Option<String>,
}

#[derive(Debug, Default)]
pub struct Catalog {
    components: BTreeMap<String, LoadedComponent>,
}

pub fn parse_spice_subcircuits(
    text: &str,
    file_path: &str,
    hash: &str,
) -> Vec<SpiceSubcircuitInfo> {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case(".subckt") {
            let tokens: Vec<&str> = trimmed.split_whitespace().collect();
            if tokens.len() >= 3 {
                let name = tokens[1].to_string();
                let pins: Vec<String> = tokens[2..]
                    .iter()
                    .take_while(|t| !t.contains('=') && !t.eq_ignore_ascii_case("params:"))
                    .map(|s| (*s).to_string())
                    .collect();
                out.push(SpiceSubcircuitInfo {
                    name,
                    pins,
                    file_path: file_path.to_string(),
                    sha256: hash.to_string(),
                });
            }
        }
    }
    out
}

fn find_manifests(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    if !dir.exists() {
        return Ok(());
    }
    let entries = fs::read_dir(dir)
        .map_err(|e| format!("Failed to read directory '{}': {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Directory entry error: {e}"))?;
        let path = entry.path();
        if path.is_dir() {
            find_manifests(&path, out)?;
        } else if path.file_name().and_then(|n| n.to_str()) == Some("component.json") {
            out.push(path);
        }
    }
    Ok(())
}

impl Catalog {
    pub fn load_from_dir(library_root: &Path) -> Result<Self, String> {
        let mut manifests = Vec::new();
        find_manifests(library_root, &mut manifests)?;
        manifests.sort();

        let mut components = BTreeMap::new();
        for manifest_path in manifests {
            let root_dir = manifest_path
                .parent()
                .ok_or_else(|| "Invalid component.json path".to_string())?
                .to_path_buf();
            let raw = fs::read(&manifest_path)
                .map_err(|e| format!("Cannot read '{}': {e}", manifest_path.display()))?;
            let manifest_hash = sha256_bytes(&raw);
            let manifest: ComponentManifest = serde_json::from_slice(&raw)
                .map_err(|e| format!("Invalid JSON in '{}': {e}", manifest_path.display()))?;

            let mut curves = BTreeMap::new();
            for (table_key, rel_csv) in &manifest.tables {
                let csv_path = root_dir.join(rel_csv);
                let csv_text = fs::read_to_string(&csv_path).map_err(|e| {
                    format!(
                        "Component '{}' missing table '{}': {e}",
                        manifest.id,
                        csv_path.display()
                    )
                })?;
                let curve = TabulatedCurve::from_csv(&csv_text)?;
                curves.insert(table_key.clone(), curve);
            }

            let mut spice_subcircuits = Vec::new();
            let mut spice_source = None;
            if let Some(rel_spice) = &manifest.spice_file {
                let spice_path = root_dir.join(rel_spice);
                let spice_bytes = fs::read(&spice_path).map_err(|e| {
                    format!(
                        "Component '{}' missing SPICE file '{}': {e}",
                        manifest.id,
                        spice_path.display()
                    )
                })?;
                let spice_hash = sha256_bytes(&spice_bytes);
                let spice_text = String::from_utf8_lossy(&spice_bytes).to_string();
                spice_subcircuits = parse_spice_subcircuits(&spice_text, rel_spice, &spice_hash);
                spice_source = Some(spice_text);
            }

            let id = manifest.id.clone();
            components.insert(
                id,
                LoadedComponent {
                    root_dir,
                    manifest,
                    manifest_hash,
                    curves,
                    spice_subcircuits,
                    spice_source,
                },
            );
        }

        Ok(Self { components })
    }

    pub fn get(&self, id: &str) -> Result<&LoadedComponent, String> {
        self.components
            .get(id)
            .ok_or_else(|| format!("Component '{id}' not found in catalog"))
    }

    pub fn category_of(&self, id: &str) -> Option<ComponentCategory> {
        self.components.get(id).map(|c| c.manifest.category.clone())
    }

    /// Structural validation plus component-reference checks against this catalog.
    pub fn validate_project(
        &self,
        project: &ProjectFile,
    ) -> (BTreeMap<String, f64>, Vec<ValidationIssue>) {
        let (env, mut issues) = project.validate_issues();
        issues.extend(project.check_component_refs(|id| self.category_of(id)));
        if let Ok(sensor) = self.get(&project.sensor.component_id) {
            for name in project.sensor.parameter_overrides.keys() {
                if !sensor.manifest.parameters.contains_key(name)
                    && !df_schema::SENSOR_OPTIONAL_PARAMS.contains(&name.as_str())
                {
                    issues.push(df_core::DfError::invalid(
                        format!("sensor.parameter_overrides.{name}"),
                        format!(
                            "'{name}' is not a parameter of {} (known optional: {})",
                            sensor.manifest.id,
                            df_schema::SENSOR_OPTIONAL_PARAMS.join(", ")
                        ),
                    ));
                }
            }
        }
        (env, issues)
    }

    /// Like [`Catalog::validate_project`], but as a `Result` with all issues joined.
    pub fn validate_project_str(
        &self,
        project: &ProjectFile,
    ) -> Result<BTreeMap<String, f64>, String> {
        let (env, issues) = self.validate_project(project);
        if issues.is_empty() {
            Ok(env)
        } else {
            Err(df_schema::join_issues(&issues))
        }
    }

    pub fn list(&self) -> Vec<&LoadedComponent> {
        self.components.values().collect()
    }
}
