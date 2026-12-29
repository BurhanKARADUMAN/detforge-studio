//! Local part library: `library/user_parts/<provider>/<id>/{part.json,symbol.kicad_sym,
//! footprint.kicad_mod,KAYNAK.json}`. All writes stay under the library root.

use crate::check::Consistency;
use crate::error::{PartsError, Result};
use crate::provider::{
    ComponentProvider, FetchedPart, Model3d, SearchHit, SearchOutcome, SearchQuery, SourceFile,
};
use df_core::sha256_bytes;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const PART_JSON: &str = "part.json";
pub const SYMBOL_FILE: &str = "symbol.kicad_sym";
pub const FOOTPRINT_FILE: &str = "footprint.kicad_mod";
pub const SOURCE_JSON: &str = "KAYNAK.json";
const MAX_META_BYTES: u64 = 2 * 1024 * 1024;
const MAX_PART_FILE_BYTES: u64 = 20 * 1024 * 1024;
const RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

pub fn valid_provider(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 32
        && !p.starts_with('_')
        && p.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Maps any provider part id to a single safe directory name (`~HH` escapes).
pub fn sanitize_id(s: &str) -> String {
    let mut out = String::new();
    for (i, b) in s.bytes().enumerate() {
        if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || (b == b'.' && i > 0) {
            out.push(b as char);
        } else {
            out.push_str(&format!("~{b:02x}"));
        }
    }
    if out.len() > 150 {
        let h = sha256_bytes(s.as_bytes());
        out.truncate(130);
        out.push_str(&format!("~~{}", &h[..16]));
    }
    if out.is_empty() {
        out.push_str("~empty");
    }
    let stem = out.split('.').next().unwrap_or("").to_ascii_uppercase();
    if RESERVED.contains(&stem.as_str()) || out.ends_with('.') {
        out.insert_str(0, "_p");
        if out.ends_with('.') {
            out.push_str("~2e");
        }
    }
    out
}

pub fn iso8601_utc(secs: u64) -> String {
    let days = (secs / 86400) as i64;
    let rem = secs % 86400;
    // civil-from-days (Howard Hinnant)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

pub fn now_iso() -> String {
    let s = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    iso8601_utc(s)
}

#[derive(Debug, Clone)]
pub struct LocalLibrary {
    root: PathBuf,
}

#[derive(Debug, Clone)]
pub struct Installed {
    pub provider: String,
    pub dir_id: String,
    pub path: PathBuf,
    pub files: Vec<(String, String)>,
}

impl LocalLibrary {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn part_dir(&self, provider: &str, dir_id: &str) -> Result<PathBuf> {
        if !valid_provider(provider) {
            return Err(PartsError::BadRequest(format!(
                "geçersiz sağlayıcı adı: {provider}"
            )));
        }
        let ok = !dir_id.is_empty()
            && dir_id.len() <= 200
            && !dir_id.starts_with('.')
            && dir_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'));
        if !ok {
            return Err(PartsError::BadRequest(format!(
                "geçersiz yerel parça kimliği: {dir_id}"
            )));
        }
        Ok(self.root.join(provider).join(dir_id))
    }

    /// Writes the part; refuses (without `accept_mismatch`) when the consistency check has errors.
    pub fn install(
        &self,
        p: &FetchedPart,
        consistency: &Consistency,
        accept_mismatch: bool,
    ) -> Result<Installed> {
        if !consistency.ok && !accept_mismatch {
            return Err(PartsError::Conflict(format!(
                "tutarlılık denetimi başarısız ({} hata); eklemek için açık onay gerekir",
                consistency
                    .issues
                    .iter()
                    .filter(|i| i.severity == "hata")
                    .count()
            )));
        }
        let dir_id = sanitize_id(&p.id);
        let dir = self.part_dir(&p.provider, &dir_id)?;
        fs::create_dir_all(&self.root).map_err(io)?;
        fs::create_dir_all(&dir).map_err(io)?;
        let canon_root = fs::canonicalize(&self.root).map_err(io)?;
        let canon_dir = fs::canonicalize(&dir).map_err(io)?;
        if !canon_dir.starts_with(&canon_root) {
            return Err(PartsError::BadRequest(
                "hedef klasör kütüphane kökünün dışına çıkıyor".into(),
            ));
        }
        for stale in [
            SYMBOL_FILE,
            FOOTPRINT_FILE,
            PART_JSON,
            SOURCE_JSON,
            "model.obj",
        ] {
            let _ = fs::remove_file(canon_dir.join(stale));
        }
        let mut files: Vec<(String, String)> = Vec::new();
        if let Some(t) = &p.symbol_text {
            fs::write(canon_dir.join(SYMBOL_FILE), t).map_err(io)?;
            files.push((SYMBOL_FILE.into(), sha256_bytes(t.as_bytes())));
        }
        if let Some(t) = &p.footprint_text {
            fs::write(canon_dir.join(FOOTPRINT_FILE), t).map_err(io)?;
            files.push((FOOTPRINT_FILE.into(), sha256_bytes(t.as_bytes())));
        }
        let mut model_meta = Value::Null;
        if let Some(m) = &p.model3d {
            // only a known, fixed file name is ever written (no name from the network)
            let ext_ok = m.format == "obj";
            let mut file = Value::Null;
            if let (true, Some(b)) = (ext_ok, &m.bytes) {
                fs::write(canon_dir.join("model.obj"), b).map_err(io)?;
                files.push(("model.obj".into(), sha256_bytes(b)));
                file = json!("model.obj");
            }
            model_meta = json!({
                "url": m.url, "format": m.format, "file": file, "placement": m.placement,
            });
        }
        let when = now_iso();
        let sha_map: serde_json::Map<String, Value> =
            files.iter().map(|(f, h)| (f.clone(), json!(h))).collect();
        let primary_url = p
            .sources
            .iter()
            .find(|s| s.role == "footprint")
            .or(p.sources.first())
            .map(|s| s.url.clone());
        let kaynak = json!({
            "schema": "detforge.parts/kaynak/v1",
            "provider": p.provider,
            "part_id": p.id,
            "url": primary_url,
            "tarih": when,
            "lisans": p.license,
            "sha256": sha_map,
            "kaynaklar": p.sources,
        });
        let part = json!({
            "schema": "detforge.parts/part/v1",
            "provider": p.provider,
            "id": p.id,
            "dir_id": dir_id,
            "name": p.name,
            "description": p.description,
            "symbol_name": p.symbol_name,
            "footprint_name": p.footprint_name,
            "files": files.iter().map(|(f, _)| f).collect::<Vec<_>>(),
            "consistency": consistency,
            "mismatch_accepted": !consistency.ok && accept_mismatch,
            "installed_at": when,
            "datasheet_url": p.datasheet_url,
            "model3d": model_meta,
            "meta": p.meta,
        });
        fs::write(
            canon_dir.join(SOURCE_JSON),
            serde_json::to_vec_pretty(&kaynak).unwrap(),
        )
        .map_err(io)?;
        fs::write(
            canon_dir.join(PART_JSON),
            serde_json::to_vec_pretty(&part).unwrap(),
        )
        .map_err(io)?;
        Ok(Installed {
            provider: p.provider.clone(),
            dir_id,
            path: canon_dir,
            files,
        })
    }

    fn read_limited(path: &Path, max: u64) -> Result<Vec<u8>> {
        let md = fs::metadata(path).map_err(io)?;
        if md.len() > max {
            return Err(PartsError::TooLarge(format!(
                "yerel dosya çok büyük: {}",
                path.display()
            )));
        }
        fs::read(path).map_err(io)
    }

    /// Reads the stored 3D model (`model.<ext>`), verifying its sha256 against KAYNAK.json.
    fn load_model(
        dir: &Path,
        meta: &Value,
        kaynak: &Value,
        notes: &mut Vec<String>,
    ) -> Option<Model3d> {
        let m = meta.get("model3d").filter(|m| m.is_object())?;
        let file = m["file"].as_str();
        let bytes = match file {
            Some(f) if f == format!("model.{}", m["format"].as_str().unwrap_or("")) => {
                match Self::read_limited(&dir.join(f), MAX_PART_FILE_BYTES) {
                    Ok(b) => {
                        if kaynak["sha256"][f].as_str() != Some(sha256_bytes(&b).as_str()) {
                            notes.push(format!("{f}: sha256 KAYNAK.json ile uyuşmuyor"));
                        }
                        Some(b)
                    }
                    Err(e) => {
                        notes.push(format!("3B model okunamadı: {e}"));
                        None
                    }
                }
            }
            _ => None,
        };
        Some(Model3d {
            url: m["url"].as_str().unwrap_or("").to_string(),
            format: m["format"].as_str().unwrap_or("").to_string(),
            bytes,
            placement: m["placement"].clone(),
        })
    }

    /// `local_id` is `<provider>/<dir_id>`.
    pub fn load(&self, local_id: &str) -> Result<FetchedPart> {
        let (provider, dir_id) = local_id.split_once('/').ok_or_else(|| {
            PartsError::BadRequest("yerel kimlik <sağlayıcı>/<kimlik> olmalı".into())
        })?;
        let dir = self.part_dir(provider, dir_id)?;
        if !dir.is_dir() {
            return Err(PartsError::NotFound(format!(
                "yerel kütüphanede yok: {local_id}"
            )));
        }
        let meta: Value =
            serde_json::from_slice(&Self::read_limited(&dir.join(PART_JSON), MAX_META_BYTES)?)
                .map_err(|e| PartsError::Io(format!("part.json bozuk: {e}")))?;
        let kaynak: Value =
            serde_json::from_slice(&Self::read_limited(&dir.join(SOURCE_JSON), MAX_META_BYTES)?)
                .map_err(|e| PartsError::Io(format!("KAYNAK.json bozuk: {e}")))?;
        let mut notes = Vec::new();
        let mut read_checked = |file: &str| -> Result<Option<String>> {
            let path = dir.join(file);
            if !path.is_file() {
                return Ok(None);
            }
            let bytes = Self::read_limited(&path, MAX_PART_FILE_BYTES)?;
            let want = kaynak["sha256"][file].as_str();
            if want != Some(sha256_bytes(&bytes).as_str()) {
                notes.push(format!("{file}: sha256 KAYNAK.json ile uyuşmuyor"));
            }
            String::from_utf8(bytes)
                .map(Some)
                .map_err(|_| PartsError::Io(format!("{file} UTF-8 değil")))
        };
        let symbol_text = read_checked(SYMBOL_FILE)?;
        let footprint_text = read_checked(FOOTPRINT_FILE)?;
        let sources: Vec<SourceFile> =
            serde_json::from_value(kaynak["kaynaklar"].clone()).unwrap_or_default();
        let s = |k: &str| meta[k].as_str().map(str::to_string);
        let model3d = Self::load_model(&dir, &meta, &kaynak, &mut notes);
        Ok(FetchedPart {
            provider: s("provider").unwrap_or_else(|| provider.to_string()),
            id: s("id").unwrap_or_else(|| dir_id.to_string()),
            name: s("name").unwrap_or_else(|| dir_id.to_string()),
            description: s("description"),
            symbol_text,
            symbol_name: s("symbol_name"),
            footprint_text,
            footprint_name: s("footprint_name"),
            sources,
            license: kaynak["lisans"]
                .as_str()
                .unwrap_or(crate::provider::NOT_IN_SOURCE)
                .to_string(),
            notes,
            datasheet_url: meta["datasheet_url"].as_str().map(str::to_string),
            model3d,
            meta: meta.get("meta").filter(|m| !m.is_null()).cloned(),
        })
    }

    pub fn list(&self) -> Vec<(String, Value)> {
        let mut out = Vec::new();
        let Ok(provs) = fs::read_dir(&self.root) else {
            return out;
        };
        for pd in provs.flatten() {
            let pname = pd.file_name().to_string_lossy().to_string();
            if !valid_provider(&pname) || !pd.path().is_dir() {
                continue;
            }
            let Ok(parts) = fs::read_dir(pd.path()) else {
                continue;
            };
            for d in parts.flatten() {
                let dname = d.file_name().to_string_lossy().to_string();
                let Ok(bytes) = Self::read_limited(&d.path().join(PART_JSON), MAX_META_BYTES)
                else {
                    continue;
                };
                if let Ok(v) = serde_json::from_slice::<Value>(&bytes) {
                    out.push((format!("{pname}/{dname}"), v));
                }
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }
}

fn io(e: std::io::Error) -> PartsError {
    PartsError::Io(e.to_string())
}

/// Category of a stored part: its metadata field, else the KiCad library in its id.
fn local_category(meta: &Value) -> Option<String> {
    if let Some(c) = meta["meta"]["category"].as_str() {
        return Some(c.to_string());
    }
    if meta["provider"] != "kicad" {
        return None;
    }
    let (sym, fp) = meta["id"].as_str()?.split_once('|')?;
    [sym, fp]
        .into_iter()
        .find_map(|r| r.split_once(':'))
        .map(|(lib, _)| lib.to_string())
}

impl ComponentProvider for LocalLibrary {
    fn id(&self) -> &'static str {
        "local"
    }

    fn search(&self, q: &SearchQuery) -> Result<SearchOutcome> {
        let tokens: Vec<String> = q
            .text
            .to_lowercase()
            .split_whitespace()
            .map(str::to_string)
            .collect();
        let mut out = SearchOutcome::default();
        for (lid, meta) in self.list() {
            let hay = format!(
                "{} {} {} {} {}",
                lid,
                meta["name"].as_str().unwrap_or(""),
                meta["description"].as_str().unwrap_or(""),
                meta["symbol_name"].as_str().unwrap_or(""),
                meta["footprint_name"].as_str().unwrap_or("")
            )
            .to_lowercase();
            if tokens.iter().all(|t| hay.contains(t)) {
                out.hits.push(SearchHit {
                    provider: "local".into(),
                    id: lid,
                    kind: "part",
                    name: meta["name"].as_str().unwrap_or("").to_string(),
                    library: meta["provider"].as_str().map(str::to_string),
                    category: local_category(&meta),
                    description: meta["description"].as_str().map(str::to_string),
                    footprint: meta["footprint_name"].as_str().map(str::to_string),
                    extra: meta.get("meta").filter(|m| !m.is_null()).cloned(),
                });
                if out.hits.len() >= q.limit {
                    break;
                }
            }
        }
        Ok(out)
    }

    fn fetch(&self, part_id: &str) -> Result<FetchedPart> {
        self.load(part_id)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::check::{check, parse_footprint, tests::fp5};
    use crate::provider::FetchedPart;

    pub fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "df_parts_{tag}_{}_{}",
            std::process::id(),
            &sha256_bytes(tag.as_bytes())[..8]
        ));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn part(id: &str) -> FetchedPart {
        FetchedPart {
            provider: "kicad".into(),
            id: id.into(),
            name: "synthetic".into(),
            description: None,
            symbol_text: None,
            symbol_name: None,
            footprint_text: Some(fp5("", true)),
            footprint_name: Some("FP5".into()),
            sources: vec![SourceFile {
                role: "footprint".into(),
                url: "https://gitlab.com/x".into(),
                source_sha256: "00".into(),
            }],
            license: "test".into(),
            notes: vec![],
            ..Default::default()
        }
    }

    #[test]
    fn sanitize_blocks_traversal_and_reserved() {
        for evil in [
            "../../x", "..", ".", "a/b", "a\\b", "C:\\x", "x\0y", "", "CON", "nul.txt", "a:b|c",
        ] {
            let s = sanitize_id(evil);
            assert!(
                !s.contains('/') && !s.contains('\\') && !s.contains(':'),
                "{s}"
            );
            assert!(s != "." && s != "..", "{s}");
            assert!(!s.starts_with('.'));
            let stem = s.split('.').next().unwrap().to_ascii_uppercase();
            assert!(!RESERVED.contains(&stem.as_str()), "{s}");
        }
        assert_ne!(sanitize_id("a/b"), sanitize_id("a_b"));
        assert!(sanitize_id(&"x".repeat(1000)).len() <= 160);
    }

    #[test]
    fn provider_names_validated() {
        for bad in ["", "..", "a/b", "A", "_cache", "a.b", &"a".repeat(40)] {
            assert!(!valid_provider(bad), "{bad}");
        }
        assert!(valid_provider("kicad") && valid_provider("jlc_search"));
        let lib = LocalLibrary::new(tmp("prov"));
        let mut p = part("x");
        p.provider = "../evil".into();
        let c = check(None, None);
        assert!(lib.install(&p, &c, false).is_err());
    }

    #[test]
    fn install_stays_under_root_for_hostile_ids() {
        let root = tmp("hostile");
        let lib = LocalLibrary::new(root.join("user_parts"));
        let c = check(None, parse_footprint(&fp5("", true)).ok().as_ref());
        for id in [
            "../../escape",
            "..\\..\\escape",
            "/abs/path",
            "C:\\win",
            "a/../../b",
        ] {
            let inst = lib.install(&part(id), &c, false).unwrap();
            let canon_root = fs::canonicalize(lib.root()).unwrap();
            assert!(inst.path.starts_with(&canon_root), "{:?}", inst.path);
        }
        // nothing escaped next to the library root
        let siblings: Vec<_> = fs::read_dir(&root).unwrap().flatten().collect();
        assert_eq!(siblings.len(), 1);
        assert!(!root.join("escape").exists());
    }

    #[test]
    fn install_load_roundtrip_with_integrity_note() {
        let root = tmp("roundtrip");
        let lib = LocalLibrary::new(root.join("user_parts"));
        let c = check(None, parse_footprint(&fp5("", true)).ok().as_ref());
        let inst = lib.install(&part("Lib:FP5"), &c, false).unwrap();
        assert!(inst.path.join(SOURCE_JSON).is_file());
        let back = lib.load(&format!("kicad/{}", inst.dir_id)).unwrap();
        assert_eq!(back.id, "Lib:FP5");
        assert!(back.notes.is_empty());
        assert_eq!(back.footprint_text.as_deref(), Some(fp5("", true).as_str()));
        let hits = lib.search(&SearchQuery::new("synthetic")).unwrap().hits;
        assert_eq!(hits.len(), 1);
        assert!(lib
            .search(&SearchQuery::new("nonexistent"))
            .unwrap()
            .hits
            .is_empty());
        // tamper -> sha mismatch is reported, not hidden
        fs::write(inst.path.join(FOOTPRINT_FILE), "(footprint \"x\")").unwrap();
        let back = lib.load(&format!("kicad/{}", inst.dir_id)).unwrap();
        assert!(back.notes.iter().any(|n| n.contains("sha256")));
        // traversal in load id
        assert!(lib.load("kicad/../../x").is_err());
        assert!(lib.load("../kicad/x").is_err());
        assert!(lib.load("nope").is_err());
    }

    #[test]
    fn mismatch_needs_explicit_acceptance() {
        let root = tmp("mismatch");
        let lib = LocalLibrary::new(root.join("user_parts"));
        let f = parse_footprint(&fp5("", false)).unwrap(); // no courtyard => error
        let c = check(None, Some(&f));
        assert!(!c.ok);
        let e = lib.install(&part("m"), &c, false).unwrap_err();
        assert!(matches!(e, PartsError::Conflict(_)));
        assert!(!lib.root().join("kicad").exists());
        assert!(lib.install(&part("m"), &c, true).is_ok());
    }

    #[test]
    fn category_comes_from_metadata_or_kicad_library() {
        let c = |v: Value| local_category(&v);
        let k = |id: &str| c(json!({"provider": "kicad", "id": id}));
        assert_eq!(k("Device:R|Resistor_SMD:X").as_deref(), Some("Device"));
        assert_eq!(k("|Resistor_SMD:X").as_deref(), Some("Resistor_SMD"));
        assert_eq!(c(json!({"provider": "easyeda", "id": "C1"})), None);
        let m = json!({"provider": "ornek", "id": "a", "meta": {"category": "Amp"}});
        assert_eq!(c(m).as_deref(), Some("Amp"));
    }

    #[test]
    fn iso_time_known_values() {
        assert_eq!(iso8601_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso8601_utc(1_735_689_600), "2025-01-01T00:00:00Z");
        assert_eq!(iso8601_utc(1_782_259_200), "2026-06-24T00:00:00Z");
    }

    #[test]
    fn user_parts_is_gitignored() {
        let gi = include_str!("../../../.gitignore");
        assert!(
            gi.lines().any(|l| l.trim() == "library/user_parts/"),
            ".gitignore library/user_parts/ satırını içermeli"
        );
    }
}
