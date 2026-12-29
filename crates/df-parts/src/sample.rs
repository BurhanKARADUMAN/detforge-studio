//! Local sample provider (`ornek`) for tests and demonstrations without network access.
//!
//! It exists only when `DETFORGE_PARTS_SAMPLE_DIR` names a folder holding an `index.json`
//! (`detforge.parts/ornek/v1`) and its hand-written KiCad files; a normal installation never
//! offers it. Every part is labelled synthetic in the license text and in the notes. The index
//! may list `faults` (`{"<query>": "offline" | "rate_limited"}`) to show the error states.

use crate::error::{PartsError, Result};
use crate::provider::{
    ComponentProvider, FetchedPart, Kind, Model3d, SearchHit, SearchOutcome, SearchQuery,
    SourceFile,
};
use df_core::sha256_bytes;
use serde_json::Value;
use std::path::{Path, PathBuf};

pub const SAMPLE_ENV: &str = "DETFORGE_PARTS_SAMPLE_DIR";
pub const SCHEMA: &str = "detforge.parts/ornek/v1";
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;

pub struct SampleProvider {
    dir: PathBuf,
}

/// Sample folder named by the environment, if any.
pub fn dir_from_env() -> Option<PathBuf> {
    std::env::var_os(SAMPLE_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn text(v: &Value) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(str::to_string)
}

impl SampleProvider {
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_path_buf(),
        }
    }

    /// Reads one file directly inside the sample folder (no separators, no parent references).
    fn read(&self, name: &str) -> Result<Vec<u8>> {
        let plain = !name.starts_with('.')
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
        if !plain || name.is_empty() {
            return Err(PartsError::BadRequest(format!(
                "örnek dosya adı geçersiz: {name}"
            )));
        }
        let p = self.dir.join(name);
        let io = |e: std::io::Error| PartsError::Io(format!("örnek dosya okunamadı ({name}): {e}"));
        if std::fs::metadata(&p).map_err(io)?.len() > MAX_FILE_BYTES {
            return Err(PartsError::TooLarge(format!("örnek dosya büyük: {name}")));
        }
        std::fs::read(&p).map_err(io)
    }

    fn index(&self) -> Result<Value> {
        let v: Value = serde_json::from_slice(&self.read("index.json")?)
            .map_err(|e| PartsError::Io(format!("örnek index.json bozuk: {e}")))?;
        if v["schema"] != SCHEMA || !v["parts"].is_array() {
            return Err(PartsError::Io(format!(
                "örnek index.json şeması {SCHEMA} değil"
            )));
        }
        Ok(v)
    }
}

impl ComponentProvider for SampleProvider {
    fn id(&self) -> &'static str {
        "ornek"
    }

    fn search(&self, q: &SearchQuery) -> Result<SearchOutcome> {
        let idx = self.index()?;
        let query = q.text.trim().to_lowercase();
        match idx["faults"][&query].as_str() {
            Some("offline") => {
                return Err(PartsError::Offline(
                    "örnek: ağ erişimi yok; yerel kütüphane çalışmaya devam eder".into(),
                ))
            }
            Some("rate_limited") => {
                return Err(PartsError::RateLimited("örnek: hız sınırı".into()))
            }
            _ => {}
        }
        let mut out = SearchOutcome::default();
        for p in idx["parts"].as_array().into_iter().flatten() {
            let (has_sym, has_fp) = (p["symbol"].is_string(), p["footprint"].is_string());
            let kind = match (has_sym, has_fp) {
                (true, false) => "symbol",
                (false, true) => "footprint",
                _ => "part",
            };
            let wanted = match q.kind {
                Kind::Any => true,
                Kind::Footprint => has_fp,
                Kind::Symbol => has_sym,
            };
            let hay = ["id", "name", "description", "category", "package"]
                .map(|k| p[k].as_str().unwrap_or("").to_lowercase())
                .join(" ");
            let Some(id) = text(&p["id"]) else { continue };
            if !wanted || !query.split_whitespace().all(|t| hay.contains(t)) {
                continue;
            }
            out.hits.push(SearchHit {
                provider: "ornek".into(),
                name: text(&p["name"]).unwrap_or_else(|| id.clone()),
                id,
                kind,
                library: None,
                category: text(&p["category"]),
                description: text(&p["description"]),
                footprint: text(&p["package"]),
                extra: p.get("meta").filter(|m| m.is_object()).cloned(),
            });
            if out.hits.len() >= q.limit {
                break;
            }
        }
        Ok(out)
    }

    fn fetch(&self, part_id: &str) -> Result<FetchedPart> {
        let idx = self.index()?;
        let p = idx["parts"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["id"] == part_id)
            .ok_or_else(|| PartsError::NotFound(format!("örnek kaynakta yok: {part_id}")))?;
        let mut sources = Vec::new();
        let mut load = |key: &str| -> Result<Option<String>> {
            let Some(name) = p[key].as_str() else {
                return Ok(None);
            };
            let bytes = self.read(name)?;
            sources.push(SourceFile {
                role: key.into(),
                url: format!("ornek:{name}"),
                source_sha256: sha256_bytes(&bytes),
            });
            String::from_utf8(bytes)
                .map(Some)
                .map_err(|_| PartsError::Io(format!("{name} UTF-8 değil")))
        };
        let symbol_text = load("symbol")?;
        let footprint_text = load("footprint")?;
        let model = load("model")?;
        Ok(FetchedPart {
            provider: "ornek".into(),
            id: part_id.to_string(),
            name: text(&p["name"]).unwrap_or_else(|| part_id.to_string()),
            description: text(&p["description"]),
            symbol_name: symbol_text.as_ref().and_then(|_| text(&p["symbol_name"])),
            footprint_name: footprint_text.as_ref().and_then(|_| text(&p["package"])),
            symbol_text,
            footprint_text,
            sources,
            license: "Elle yazılmış sentetik örnek; gerçek bir parça değildir".into(),
            notes: vec!["sentetik örnek: üretimde kullanılmaz".into()],
            datasheet_url: text(&p["datasheet_url"]),
            model3d: model.map(|m| Model3d {
                url: format!("ornek:{}", p["model"].as_str().unwrap_or("")),
                format: "obj".into(),
                bytes: Some(m.into_bytes()),
                placement: Value::Null,
            }),
            meta: p.get("meta").filter(|m| m.is_object()).cloned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::analyze;

    fn provider() -> SampleProvider {
        SampleProvider::new(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/parts_ornek_sentetik"),
        )
    }

    #[test]
    fn every_sample_part_loads_and_matches_its_declared_consistency() {
        let p = provider();
        let idx = p.index().unwrap();
        for e in idx["parts"].as_array().unwrap() {
            let part = p.fetch(e["id"].as_str().unwrap()).unwrap();
            let a = analyze(&part).unwrap();
            assert_eq!(
                a.consistency.ok, e["expect_ok"],
                "{}: {:?}",
                e["id"], a.consistency.issues
            );
            assert!(part.license.contains("sentetik"));
        }
    }

    #[test]
    fn search_filters_faults_and_missing_parts() {
        let p = provider();
        let mut q = SearchQuery::new("SYN");
        let all = p.search(&q).unwrap().hits.len();
        assert_eq!(all, p.index().unwrap()["parts"].as_array().unwrap().len());
        q.kind = Kind::Symbol;
        assert!(p.search(&q).unwrap().hits.len() < all);
        assert!(p.search(&SearchQuery::new("zzz")).unwrap().hits.is_empty());
        let fault = |t: &str| p.search(&SearchQuery::new(t)).unwrap_err().status();
        assert_eq!(fault("test-cevrimdisi"), 503);
        assert_eq!(fault("test-hiz-siniri"), 429);
        assert_eq!(p.fetch("yok").unwrap_err().status(), 404);
    }

    #[test]
    fn files_outside_the_folder_are_not_reachable() {
        for bad in ["../Cargo.toml", "a/b", "C:\\x", "", ".."] {
            assert!(
                matches!(provider().read(bad), Err(PartsError::BadRequest(_))),
                "{bad}"
            );
        }
    }
}
