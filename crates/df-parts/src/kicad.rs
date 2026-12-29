//! Official KiCad library provider (GitLab `kicad/libraries`): footprint index search,
//! symbol library search, download of `.kicad_mod` / `.kicad_sym` (with `extends`).
//! Symbol libraries come either packed (`Lib.kicad_sym`) or unpacked
//! (`Lib.kicad_symdir/Symbol.kicad_sym`, one symbol per file); both layouts are read.
//!
//! Content is licensed CC-BY-SA 4.0 with the KiCad library exception; the attribution is
//! written to `KAYNAK.json` of every installed part.

use crate::error::{PartsError, Result};
use crate::net::{pct_encode, Fetcher};
use crate::provider::{
    ComponentProvider, FetchedPart, IndexProgress, Kind, SearchHit, SearchOutcome, SearchQuery,
    SourceFile,
};
use crate::symbol::SymbolLib;
use df_core::sha256_bytes;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub const LICENSE: &str = "CC-BY-SA 4.0 (KiCad kütüphane istisnasıyla, https://www.kicad.org/libraries/license/). Atıf: KiCad Library Team, https://gitlab.com/kicad/libraries";
pub const FP_RAW: &str = "https://gitlab.com/kicad/libraries/kicad-footprints/-/raw/master";
pub const SYM_RAW: &str = "https://gitlab.com/kicad/libraries/kicad-symbols/-/raw/master";
pub const FP_TREE: &str =
    "https://gitlab.com/api/v4/projects/kicad%2Flibraries%2Fkicad-footprints/repository/tree";
pub const SYM_TREE: &str =
    "https://gitlab.com/api/v4/projects/kicad%2Flibraries%2Fkicad-symbols/repository/tree";
const MAX_TREE_PAGES: usize = 60;
const MAX_SYMBOL_LIBS_PER_SEARCH: usize = 3;
/// Unpacked libraries need one download per symbol: cap per search.
const MAX_SYMBOL_FILES_PER_SEARCH: usize = 12;
const MAX_PARENT_FILES: usize = 16;

#[derive(Debug, Default, Serialize, Deserialize)]
struct Index {
    /// footprint library -> footprint names (`None` = not indexed yet)
    fp_libs: BTreeMap<String, Option<Vec<String>>>,
    sym_libs: Vec<String>,
    /// unpacked symbol libraries -> symbol file stems (`None` = not listed yet)
    #[serde(default)]
    sym_dirs: BTreeMap<String, Option<Vec<String>>>,
}

pub struct KicadProvider {
    fetcher: Arc<dyn Fetcher>,
    cache_dir: PathBuf,
    index_lock: Mutex<()>,
}

fn valid_component(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && !s.starts_with('.')
        && !s.contains("..")
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | '|' | ':' | '"'))
}

/// `Lib:Name` -> (Lib, Name), both validated.
fn split_ref(s: &str) -> Result<(&str, &str)> {
    let (l, n) = s
        .split_once(':')
        .ok_or_else(|| PartsError::BadRequest(format!("'Kütüphane:Ad' biçimi gerekli: {s}")))?;
    if !valid_component(l) || !valid_component(n) {
        return Err(PartsError::BadRequest(format!(
            "geçersiz kütüphane/ad: {s}"
        )));
    }
    Ok((l, n))
}

fn tokens(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

impl KicadProvider {
    pub fn new(fetcher: Arc<dyn Fetcher>, cache_dir: impl Into<PathBuf>) -> Self {
        Self {
            fetcher,
            cache_dir: cache_dir.into(),
            index_lock: Mutex::new(()),
        }
    }

    fn index_path(&self) -> PathBuf {
        self.cache_dir.join("kicad_index.json")
    }

    fn load_index(&self, refresh: bool) -> Index {
        let _g = self.index_lock.lock().unwrap();
        if refresh {
            return Index::default();
        }
        std::fs::read(self.index_path())
            .ok()
            .and_then(|b| serde_json::from_slice::<Index>(&b).ok())
            .unwrap_or_default()
    }

    fn store_index(&self, idx: Index) {
        let _g = self.index_lock.lock().unwrap();
        let _ = std::fs::create_dir_all(&self.cache_dir);
        if let Ok(b) = serde_json::to_vec(&idx) {
            let _ = std::fs::write(self.index_path(), b);
        }
    }

    fn get_text(&self, url: &str) -> Result<(String, String)> {
        let bytes = self.fetcher.get(url)?;
        let sha = sha256_bytes(&bytes);
        let text = String::from_utf8(bytes.as_ref().clone())
            .map_err(|_| PartsError::Upstream(format!("UTF-8 olmayan yanıt: {url}")))?;
        Ok((text, sha))
    }

    fn tree(&self, base: &str, path: Option<&str>) -> Result<Vec<(String, bool)>> {
        let mut out = Vec::new();
        for page in 1..=MAX_TREE_PAGES {
            let mut url = format!("{base}?per_page=100&page={page}");
            if let Some(p) = path {
                url.push_str(&format!("&path={}", pct_encode(p)));
            }
            let bytes = self.fetcher.get(&url)?;
            let v: Value = serde_json::from_slice(&bytes)
                .map_err(|e| PartsError::Upstream(format!("GitLab ağaç yanıtı çözülemedi: {e}")))?;
            let arr = v
                .as_array()
                .ok_or_else(|| PartsError::Upstream("GitLab ağaç yanıtı dizi değil".into()))?;
            for e in arr {
                if let (Some(n), Some(t)) = (e["name"].as_str(), e["type"].as_str()) {
                    out.push((n.to_string(), t == "tree"));
                }
            }
            if arr.len() < 100 {
                return Ok(out);
            }
        }
        Err(PartsError::Upstream(format!(
            "ağaç {MAX_TREE_PAGES} sayfayı aşıyor"
        )))
    }

    fn symdir_url(lib: &str, name: &str) -> String {
        format!(
            "{SYM_RAW}/{}.kicad_symdir/{}.kicad_sym",
            pct_encode(lib),
            pct_encode(name)
        )
    }

    /// One symbol of an unpacked library together with its `extends` parents.
    fn load_unpacked(&self, lib: &str, name: &str) -> Result<(SymbolLib, Vec<SourceFile>)> {
        let url = Self::symdir_url(lib, name);
        let (text, sha) = self.get_text(&url)?;
        let mut sl = SymbolLib::parse(&text)?;
        let mut sources = vec![SourceFile {
            role: "symbol".into(),
            url,
            source_sha256: sha,
        }];
        for _ in 0..MAX_PARENT_FILES {
            let Some(parent) = sl.missing_parent(name) else {
                break;
            };
            if !valid_component(&parent) {
                return Err(PartsError::Upstream(format!(
                    "extends hedefinin adı geçersiz ({lib}:{name})"
                )));
            }
            let url = Self::symdir_url(lib, &parent);
            let (text, sha) = self.get_text(&url).map_err(|e| match e {
                PartsError::NotFound(m) => PartsError::Upstream(format!(
                    "extends hedefi '{parent}' kaynakta yok ({lib}:{name} için): {m}"
                )),
                e => e,
            })?;
            let more = SymbolLib::parse(&text)?;
            if more.find(&parent).is_none() {
                return Err(PartsError::Upstream(format!(
                    "{url} dosyasında '{parent}' sembolü yok; gelen semboller: {:?}",
                    more.names().into_iter().take(8).collect::<Vec<_>>()
                )));
            }
            sl.merge(more);
            sources.push(SourceFile {
                role: "symbol_parent".into(),
                url,
                source_sha256: sha,
            });
        }
        Ok((sl, sources))
    }

    /// Unpacked layout first, then the packed `Lib.kicad_sym`.
    fn load_symbol(&self, lib: &str, name: &str) -> Result<(SymbolLib, Vec<SourceFile>)> {
        match self.load_unpacked(lib, name) {
            Err(PartsError::NotFound(first)) => {
                let url = format!("{SYM_RAW}/{}.kicad_sym", pct_encode(lib));
                match self.get_text(&url) {
                    Ok((text, sha)) => Ok((
                        SymbolLib::parse(&text)?,
                        vec![SourceFile {
                            role: "symbol".into(),
                            url,
                            source_sha256: sha,
                        }],
                    )),
                    Err(PartsError::NotFound(second)) => {
                        Err(PartsError::NotFound(format!("{first} | {second}")))
                    }
                    Err(e) => Err(e),
                }
            }
            r => r,
        }
    }

    fn symbol_hit(lib: &str, name: &str, sl: &SymbolLib) -> SearchHit {
        let prop = |r: &crate::symbol::ResolvedSymbol, k: &str| {
            r.properties
                .get(k)
                .filter(|d| !d.trim().is_empty())
                .cloned()
        };
        let (description, footprint) = match sl.resolve(name) {
            Ok(r) => (prop(&r, "Description"), prop(&r, "Footprint")),
            Err(_) => (None, None),
        };
        SearchHit {
            provider: "kicad".into(),
            id: format!("{lib}:{name}|{}", footprint.clone().unwrap_or_default()),
            kind: "symbol",
            name: name.to_string(),
            library: Some(lib.to_string()),
            category: Some(lib.to_string()),
            description,
            footprint,
            extra: None,
        }
    }

    fn rank(name: &str, toks: &[String]) -> (u8, usize) {
        let n = name.to_lowercase();
        let joined: String = toks.join("");
        let class = if n == joined {
            0
        } else if toks.first().is_some_and(|t| n.starts_with(t.as_str())) {
            1
        } else {
            2
        };
        (class, n.len())
    }

    fn search_footprints(
        &self,
        q: &SearchQuery,
        lib_filter: Option<&str>,
        toks: &[String],
        out: &mut SearchOutcome,
    ) -> Result<()> {
        let deadline = Instant::now() + q.budget;
        let mut idx = self.load_index(q.refresh);
        if idx.fp_libs.is_empty() {
            let root = self.tree(FP_TREE, None)?;
            for (n, is_dir) in root {
                if is_dir {
                    if let Some(l) = n.strip_suffix(".pretty") {
                        idx.fp_libs.insert(l.to_string(), None);
                    }
                }
            }
            if idx.fp_libs.is_empty() {
                return Err(PartsError::Upstream(
                    "kılıf kütüphanesi listesi boş geldi".into(),
                ));
            }
        }
        let lib_filter_exact = match lib_filter {
            Some(f) => Some(
                idx.fp_libs
                    .keys()
                    .find(|k| k.eq_ignore_ascii_case(f))
                    .cloned()
                    .ok_or_else(|| PartsError::NotFound(format!("kılıf kütüphanesi yok: {f}")))?,
            ),
            None => None,
        };
        let mut todo: Vec<String> = idx
            .fp_libs
            .iter()
            .filter(|(k, v)| v.is_none() && lib_filter_exact.as_ref().is_none_or(|f| f == *k))
            .map(|(k, _)| k.clone())
            .collect();
        todo.sort_by_key(|k| {
            let kl = k.to_lowercase();
            (
                std::cmp::Reverse(toks.iter().filter(|t| kl.contains(t.as_str())).count()),
                k.clone(),
            )
        });
        let mut net_err: Option<PartsError> = None;
        for lib in todo {
            if Instant::now() >= deadline {
                break;
            }
            match self.tree(FP_TREE, Some(&format!("{lib}.pretty"))) {
                Ok(entries) => {
                    let mut names: Vec<String> = entries
                        .into_iter()
                        .filter(|(_, d)| !d)
                        .filter_map(|(n, _)| n.strip_suffix(".kicad_mod").map(str::to_string))
                        .collect();
                    names.sort();
                    idx.fp_libs.insert(lib, Some(names));
                }
                Err(e) => {
                    net_err = Some(e);
                    break;
                }
            }
        }
        let indexed = idx.fp_libs.values().filter(|v| v.is_some()).count();
        let total = idx.fp_libs.len();
        let scoped_done = idx
            .fp_libs
            .iter()
            .filter(|(k, _)| lib_filter_exact.as_ref().is_none_or(|f| f == *k))
            .all(|(_, v)| v.is_some());
        let mut hits: Vec<(String, String)> = Vec::new();
        for (lib, names) in &idx.fp_libs {
            if lib_filter_exact.as_ref().is_some_and(|f| f != lib) {
                continue;
            }
            for n in names.iter().flatten() {
                let hay = format!("{} {}", lib.to_lowercase(), n.to_lowercase());
                if toks.iter().all(|t| hay.contains(t.as_str())) {
                    hits.push((lib.clone(), n.clone()));
                }
            }
        }
        hits.sort_by_key(|(l, n)| (Self::rank(n, toks), l.clone(), n.clone()));
        for (l, n) in hits.into_iter().take(q.limit) {
            out.hits.push(SearchHit {
                provider: "kicad".into(),
                id: format!("|{l}:{n}"),
                kind: "footprint",
                name: n,
                category: Some(l.clone()),
                library: Some(l),
                description: None,
                footprint: None,
                extra: None,
            });
        }
        out.index = Some(IndexProgress {
            libraries_total: total,
            libraries_indexed: indexed,
            complete: indexed == total,
        });
        if !scoped_done {
            out.notes.push(format!(
                "kılıf dizini kısmi ({indexed}/{total} kütüphane): süre bütçesi bitti, aynı aramayı tekrarlayınca dizin tamamlanır; sonuçlar eksik olabilir"
            ));
        }
        let had_indexed = indexed > 0;
        self.store_index(idx);
        if let Some(e) = net_err {
            if !had_indexed {
                return Err(e);
            }
            out.notes.push(format!("dizin oluşturma yarıda kaldı: {e}"));
        }
        Ok(())
    }

    fn search_symbols(
        &self,
        q: &SearchQuery,
        lib_filter: Option<&str>,
        toks: &[String],
        out: &mut SearchOutcome,
    ) -> Result<()> {
        let mut idx = self.load_index(false);
        if idx.sym_libs.is_empty() || q.refresh {
            let root = self.tree(SYM_TREE, None)?;
            idx.sym_libs.clear();
            idx.sym_dirs.clear();
            for (n, is_dir) in &root {
                if *is_dir {
                    if let Some(l) = n.strip_suffix(".kicad_symdir") {
                        idx.sym_dirs.insert(l.to_string(), None);
                        idx.sym_libs.push(l.to_string());
                    }
                } else if let Some(l) = n.strip_suffix(".kicad_sym") {
                    idx.sym_libs.push(l.to_string());
                }
            }
            idx.sym_libs.sort();
            idx.sym_libs.dedup();
            if idx.sym_libs.is_empty() {
                return Err(PartsError::Upstream(format!(
                    "sembol deposunda .kicad_sym dosyası ya da .kicad_symdir klasörü yok; gelen adlar: {:?}",
                    root.iter().take(20).map(|(n, _)| n).collect::<Vec<_>>()
                )));
            }
        }
        let libs: Vec<String> = match lib_filter {
            Some(f) => vec![idx
                .sym_libs
                .iter()
                .find(|l| l.eq_ignore_ascii_case(f))
                .cloned()
                .ok_or_else(|| PartsError::NotFound(format!("sembol kütüphanesi yok: {f}")))?],
            None => idx
                .sym_libs
                .iter()
                .filter(|l| {
                    let ll = l.to_lowercase();
                    toks.iter().any(|t| ll.contains(t.as_str()))
                })
                .take(MAX_SYMBOL_LIBS_PER_SEARCH)
                .cloned()
                .collect(),
        };
        for lib in &libs {
            if idx.sym_dirs.get(lib).is_some_and(Option::is_none) {
                let mut names: Vec<String> = self
                    .tree(SYM_TREE, Some(&format!("{lib}.kicad_symdir")))?
                    .into_iter()
                    .filter(|(_, d)| !d)
                    .filter_map(|(n, _)| n.strip_suffix(".kicad_sym").map(str::to_string))
                    .collect();
                names.sort();
                idx.sym_dirs.insert(lib.clone(), Some(names));
            }
        }
        let sym_dirs = idx.sym_dirs.clone();
        self.store_index(idx);
        if libs.is_empty() {
            out.notes.push(
                "sembol araması kütüphane adına göre yapılır (örn. 'Device:R' ya da symbol_lib=Device); eşleşen sembol kütüphanesi yok".into(),
            );
            return Ok(());
        }
        let mut found: Vec<SearchHit> = Vec::new();
        let mut unpacked: Vec<(String, String)> = Vec::new();
        for lib in libs {
            let matches = |name: &str| {
                let hay = format!("{} {}", lib.to_lowercase(), name.to_lowercase());
                toks.iter().all(|t| hay.contains(t.as_str()))
            };
            if let Some(Some(names)) = sym_dirs.get(&lib) {
                let hits = names.iter().filter(|n| matches(n) && valid_component(n));
                unpacked.extend(hits.map(|n| (lib.clone(), n.clone())));
                continue;
            }
            let (text, _) = self.get_text(&format!("{SYM_RAW}/{}.kicad_sym", pct_encode(&lib)))?;
            let sl = SymbolLib::parse(&text)?;
            for name in sl.names() {
                if matches(name) {
                    found.push(Self::symbol_hit(&lib, name, &sl));
                }
            }
        }
        unpacked.sort_by_key(|(l, n)| (Self::rank(n, toks), l.clone(), n.clone()));
        let cap = q.limit.min(MAX_SYMBOL_FILES_PER_SEARCH);
        if unpacked.len() > cap {
            out.notes.push(format!(
                "{} sembol eşleşti, ilk {cap} tanesi indirildi; aramayı daraltın",
                unpacked.len()
            ));
        }
        for (lib, name) in unpacked.into_iter().take(cap) {
            let (sl, _) = self.load_unpacked(&lib, &name)?;
            found.push(Self::symbol_hit(&lib, &name, &sl));
        }
        found.sort_by_key(|h| (Self::rank(&h.name, toks), h.id.clone()));
        out.hits.extend(found.into_iter().take(q.limit));
        Ok(())
    }
}

impl ComponentProvider for KicadProvider {
    fn id(&self) -> &'static str {
        "kicad"
    }

    fn search(&self, q: &SearchQuery) -> Result<SearchOutcome> {
        let (lib_from_text, rest) = match q.text.split_once(':') {
            Some((l, r)) if !l.trim().is_empty() => (Some(l.trim().to_string()), r.to_string()),
            _ => (None, q.text.clone()),
        };
        let toks = tokens(&rest);
        let lib_filter = q.symbol_lib.clone().or(lib_from_text);
        if toks.is_empty() && lib_filter.is_none() {
            return Err(PartsError::BadRequest("boş arama".into()));
        }
        let mut out = SearchOutcome::default();
        // `Device:R` names a symbol library only: with both kinds wanted, one side may be absent.
        let mut no_footprint_lib = false;
        if matches!(q.kind, Kind::Any | Kind::Footprint) {
            match self.search_footprints(q, lib_filter.as_deref(), &toks, &mut out) {
                Err(PartsError::NotFound(_)) if q.kind == Kind::Any => no_footprint_lib = true,
                r => r?,
            }
        }
        if matches!(q.kind, Kind::Any | Kind::Symbol) {
            match self.search_symbols(q, lib_filter.as_deref(), &toks, &mut out) {
                Err(PartsError::NotFound(_)) if q.kind == Kind::Any && !no_footprint_lib => {}
                r => r?,
            }
        }
        Ok(out)
    }

    /// `part_id` = `SymLib:SymName|FpLib:FpName`; either side may be empty.
    fn fetch(&self, part_id: &str) -> Result<FetchedPart> {
        let (sym_ref, fp_ref) = part_id.split_once('|').ok_or_else(|| {
            PartsError::BadRequest(
                "kimlik 'Sembol|Kılıf' biçiminde olmalı (biri boş olabilir)".into(),
            )
        })?;
        if sym_ref.is_empty() && fp_ref.is_empty() {
            return Err(PartsError::BadRequest(
                "sembol ya da kılıf belirtilmeli".into(),
            ));
        }
        let mut sources = Vec::new();
        let mut notes = Vec::new();
        let (mut symbol_text, mut symbol_name, mut description) = (None, None, None);
        let mut sym_fp_prop: Option<String> = None;
        if !sym_ref.is_empty() {
            let (lib, name) = split_ref(sym_ref)?;
            let (sl, sym_sources) = self.load_symbol(lib, name)?;
            let r = sl.resolve(name)?;
            description = r
                .properties
                .get("Description")
                .filter(|d| !d.trim().is_empty())
                .cloned();
            sym_fp_prop = r
                .properties
                .get("Footprint")
                .filter(|d| !d.trim().is_empty())
                .cloned();
            symbol_text = Some(sl.extract_text(name)?);
            symbol_name = Some(name.to_string());
            sources.extend(sym_sources);
        }
        let mut fp_ref_owned = fp_ref.to_string();
        if fp_ref_owned.is_empty() {
            if let Some(p) = &sym_fp_prop {
                if split_ref(p).is_ok() {
                    notes.push(format!(
                        "kılıf, sembolün Footprint özelliğinden alındı: {p}"
                    ));
                    fp_ref_owned = p.clone();
                }
            }
        }
        let (mut footprint_text, mut footprint_name) = (None, None);
        if !fp_ref_owned.is_empty() {
            let (lib, name) = split_ref(&fp_ref_owned)?;
            let url = format!(
                "{FP_RAW}/{}.pretty/{}.kicad_mod",
                pct_encode(lib),
                pct_encode(name)
            );
            let (text, sha) = self.get_text(&url)?;
            footprint_text = Some(text);
            footprint_name = Some(name.to_string());
            sources.push(SourceFile {
                role: "footprint".into(),
                url,
                source_sha256: sha,
            });
        }
        let name = footprint_name
            .clone()
            .or_else(|| symbol_name.clone())
            .unwrap_or_default();
        Ok(FetchedPart {
            provider: "kicad".into(),
            id: format!(
                "{sym_ref}|{}",
                if footprint_name.is_some() {
                    fp_ref_owned.as_str()
                } else {
                    ""
                }
            ),
            name,
            description,
            symbol_text,
            symbol_name,
            footprint_text,
            footprint_name,
            sources,
            license: LICENSE.into(),
            notes,
            ..Default::default()
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::check::tests::fp5;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Canned-response fetcher; the URLs are the real endpoints, the contents are synthetic.
    pub struct Mock {
        pub map: HashMap<String, Vec<u8>>,
        pub hits: AtomicUsize,
    }
    impl Fetcher for Mock {
        fn get(&self, url: &str) -> Result<Arc<Vec<u8>>> {
            self.hits.fetch_add(1, Ordering::SeqCst);
            self.map
                .get(url)
                .map(|b| Arc::new(b.clone()))
                .ok_or_else(|| PartsError::NotFound(url.to_string()))
        }
    }

    fn tree_json(items: &[(&str, &str)]) -> Vec<u8> {
        let v: Vec<Value> = items
            .iter()
            .map(|(n, t)| serde_json::json!({"name": n, "type": t}))
            .collect();
        serde_json::to_vec(&v).unwrap()
    }

    pub fn mock() -> Mock {
        let mut map = HashMap::new();
        map.insert(
            format!("{FP_TREE}?per_page=100&page=1"),
            tree_json(&[
                ("Pkg_Syn.pretty", "tree"),
                ("Res_Syn.pretty", "tree"),
                ("README.md", "blob"),
            ]),
        );
        map.insert(
            format!("{FP_TREE}?per_page=100&page=1&path=Pkg_Syn.pretty"),
            tree_json(&[("FP5.kicad_mod", "blob"), ("FP5_WIDE.kicad_mod", "blob")]),
        );
        map.insert(
            format!("{FP_TREE}?per_page=100&page=1&path=Res_Syn.pretty"),
            tree_json(&[("R_SYN_0805.kicad_mod", "blob")]),
        );
        map.insert(
            format!("{SYM_TREE}?per_page=100&page=1"),
            tree_json(&[("Dev_Syn.kicad_sym", "blob"), ("README.md", "blob")]),
        );
        map.insert(
            format!("{SYM_RAW}/Dev_Syn.kicad_sym"),
            crate::symbol::tests_lib().as_bytes().to_vec(),
        );
        map.insert(
            format!("{FP_RAW}/Pkg_Syn.pretty/FP5.kicad_mod"),
            fp5("", true).into_bytes(),
        );
        Mock {
            map,
            hits: AtomicUsize::new(0),
        }
    }

    fn provider(tag: &str) -> (KicadProvider, Arc<Mock>) {
        let m = Arc::new(mock());
        struct W(Arc<Mock>);
        impl Fetcher for W {
            fn get(&self, u: &str) -> Result<Arc<Vec<u8>>> {
                self.0.get(u)
            }
        }
        let dir = crate::local::tests::tmp(tag);
        (KicadProvider::new(Arc::new(W(m.clone())), dir), m)
    }

    #[test]
    fn footprint_search_builds_index_and_ranks_exact_first() {
        let (p, m) = provider("kfp");
        let mut q = SearchQuery::new("fp5");
        q.kind = Kind::Footprint;
        let o = p.search(&q).unwrap();
        assert_eq!(o.hits[0].name, "FP5");
        assert_eq!(o.hits[0].id, "|Pkg_Syn:FP5");
        assert_eq!(o.hits.len(), 2);
        assert!(o.index.as_ref().unwrap().complete);
        // second search is served from the persisted index: no listing requests
        let before = m.hits.load(Ordering::SeqCst);
        let o2 = p.search(&q).unwrap();
        assert_eq!(o2.hits.len(), 2);
        assert_eq!(m.hits.load(Ordering::SeqCst), before);
    }

    #[test]
    fn lib_prefix_restricts_search_and_unknown_lib_errors() {
        let (p, _) = provider("klib");
        let mut q = SearchQuery::new("Res_Syn:0805");
        q.kind = Kind::Footprint;
        let o = p.search(&q).unwrap();
        assert_eq!(o.hits.len(), 1);
        assert_eq!(o.hits[0].name, "R_SYN_0805");
        let mut q = SearchQuery::new("Nope:x");
        q.kind = Kind::Footprint;
        assert!(matches!(p.search(&q).unwrap_err(), PartsError::NotFound(_)));
        assert!(matches!(
            p.search(&SearchQuery::new("  ")).unwrap_err(),
            PartsError::BadRequest(_)
        ));
    }

    #[test]
    fn lib_prefix_of_one_kind_works_when_both_kinds_are_wanted() {
        let (p, _) = provider("kany");
        let o = p.search(&SearchQuery::new("Dev_Syn:base")).unwrap();
        assert!(o.hits.iter().any(|h| h.kind == "symbol"));
        assert_eq!(o.hits[0].category.as_deref(), Some("Dev_Syn"));
        let o = p.search(&SearchQuery::new("Res_Syn:0805")).unwrap();
        assert_eq!((o.hits.len(), o.hits[0].kind), (1, "footprint"));
        let e = p.search(&SearchQuery::new("Nope:x")).unwrap_err();
        assert!(matches!(e, PartsError::NotFound(_)));
    }

    #[test]
    fn zero_budget_gives_partial_index_with_explicit_note() {
        let (p, _) = provider("kbudget");
        let mut q = SearchQuery::new("fp5");
        q.kind = Kind::Footprint;
        q.budget = std::time::Duration::ZERO;
        let o = p.search(&q).unwrap();
        assert!(o.hits.is_empty());
        assert!(o.notes.iter().any(|n| n.contains("kısmi")));
        assert!(!o.index.unwrap().complete);
    }

    #[test]
    fn symbol_search_reports_default_footprint() {
        let (p, _) = provider("ksym");
        let mut q = SearchQuery::new("Dev_Syn:base");
        q.kind = Kind::Symbol;
        let o = p.search(&q).unwrap();
        let h = o.hits.iter().find(|h| h.name == "BASE").unwrap();
        assert_eq!(h.footprint.as_deref(), Some("Pkg:FP5"));
        assert_eq!(h.id, "Dev_Syn:BASE|Pkg:FP5");
        // BASE_ALT overrides Footprint with "" => no default
        let alt = o.hits.iter().find(|h| h.name == "BASE_ALT").unwrap();
        assert_eq!(alt.footprint, None);
    }

    #[test]
    fn fetch_symbol_with_extends_and_footprint() {
        let (p, _) = provider("kfetch");
        let f = p.fetch("Dev_Syn:BASE_ALT|Pkg_Syn:FP5").unwrap();
        assert_eq!(f.symbol_name.as_deref(), Some("BASE_ALT"));
        assert!(f.symbol_text.as_ref().unwrap().contains("(extends"));
        assert!(f.symbol_text.as_ref().unwrap().contains("\"BASE\""));
        assert_eq!(f.sources.len(), 2);
        assert!(f.sources.iter().all(|s| s.source_sha256.len() == 64));
        let a = crate::provider::analyze(&f).unwrap();
        // BASE has 3 pins, FP5 has 5 pads -> mismatch is detected
        assert!(!a.consistency.ok);
        assert_eq!(a.consistency.extra_pads, ["4", "5"]);
    }

    /// Unpacked layout (`Lib.kicad_symdir/Name.kicad_sym`), hand-written synthetic symbols.
    fn unpacked_provider(tag: &str, with_parent: bool) -> (KicadProvider, Arc<Mock>) {
        let mut m = mock();
        m.map.insert(
            format!("{SYM_TREE}?per_page=100&page=1"),
            tree_json(&[("Dir_Syn.kicad_symdir", "tree"), ("README.md", "blob")]),
        );
        m.map.insert(
            format!("{SYM_TREE}?per_page=100&page=1&path=Dir_Syn.kicad_symdir"),
            tree_json(&[
                ("SYN_P.kicad_sym", "blob"),
                ("SYN_K.kicad_sym", "blob"),
                ("OTHER.kicad_sym", "blob"),
            ]),
        );
        m.map.insert(
            format!("{SYM_RAW}/Dir_Syn.kicad_symdir/SYN_K.kicad_sym"),
            br#"(kicad_symbol_lib (version 20231120) (symbol "SYN_K" (extends "SYN_P") (property "Value" "K")))"#.to_vec(),
        );
        if with_parent {
            m.map.insert(
                format!("{SYM_RAW}/Dir_Syn.kicad_symdir/SYN_P.kicad_sym"),
                br#"(kicad_symbol_lib (version 20231120) (symbol "SYN_P" (property "Footprint" "Pkg_Syn:FP5")
                  (symbol "SYN_P_1_1" (pin input line (name "A") (number "1")) (pin output line (name "B") (number "2")))))"#
                    .to_vec(),
            );
        }
        let m = Arc::new(m);
        struct W(Arc<Mock>);
        impl Fetcher for W {
            fn get(&self, u: &str) -> Result<Arc<Vec<u8>>> {
                self.0.get(u)
            }
        }
        let dir = crate::local::tests::tmp(tag);
        (KicadProvider::new(Arc::new(W(m.clone())), dir), m)
    }

    #[test]
    fn unpacked_symbol_library_is_searched_and_fetched_with_parent_file() {
        let (p, m) = unpacked_provider("kdir", true);
        let mut q = SearchQuery::new("syn_k");
        q.kind = Kind::Symbol;
        q.symbol_lib = Some("Dir_Syn".into());
        let o = p.search(&q).unwrap();
        assert_eq!(o.hits.len(), 1, "yalnız eşleşen sembol indirilir");
        assert_eq!(o.hits[0].id, "Dir_Syn:SYN_K|Pkg_Syn:FP5");
        // tree root + directory + child + parent
        assert_eq!(m.hits.load(Ordering::SeqCst), 4);
        let f = p.fetch("Dir_Syn:SYN_K|").unwrap();
        assert_eq!(f.footprint_name.as_deref(), Some("FP5"));
        let roles: Vec<&str> = f.sources.iter().map(|s| s.role.as_str()).collect();
        assert_eq!(roles, ["symbol", "symbol_parent", "footprint"]);
        let s = crate::provider::analyze(&f).unwrap().symbol.unwrap();
        assert_eq!(s.pins_from, "SYN_P");
        assert_eq!(s.pins.len(), 2);
        // more matches than the limit: explicit note, not silently shortened
        q.limit = 1;
        q.text = "syn_".into();
        let o = p.search(&q).unwrap();
        assert_eq!(o.hits.len(), 1);
        assert!(o.notes.iter().any(|n| n.contains("2 sembol eşleşti")));
    }

    #[test]
    fn unpacked_symbol_with_absent_parent_and_unknown_layout_are_errors() {
        let (p, _) = unpacked_provider("kdirbad", false);
        let e = p.fetch("Dir_Syn:SYN_K|").unwrap_err();
        assert!(
            matches!(e, PartsError::Upstream(_)) && e.message().contains("SYN_P"),
            "{e}"
        );
        let mut m = mock();
        m.map.insert(
            format!("{SYM_TREE}?per_page=100&page=1"),
            tree_json(&[("Yeni.bicim", "tree")]),
        );
        let p = KicadProvider::new(Arc::new(m), crate::local::tests::tmp("klayout"));
        let mut q = SearchQuery::new("x");
        q.kind = Kind::Symbol;
        let e = p.search(&q).unwrap_err();
        assert!(
            matches!(e, PartsError::Upstream(_)) && e.message().contains("Yeni.bicim"),
            "{e}"
        );
    }

    #[test]
    fn fetch_rejects_bad_ids_and_reports_missing() {
        let (p, _) = provider("kbad");
        for bad in [
            "",
            "|",
            "noseparator",
            "A:B../..|",
            "|Lib:../x",
            "|Lib/x:y",
            "|:x",
            "|x:",
            "|Lib:Na|me",
        ] {
            assert!(
                matches!(p.fetch(bad), Err(PartsError::BadRequest(_))),
                "{bad}"
            );
        }
        assert!(matches!(
            p.fetch("|Pkg_Syn:DOES_NOT_EXIST").unwrap_err(),
            PartsError::NotFound(_)
        ));
        assert!(matches!(
            p.fetch("Dev_Syn:NOPE|").unwrap_err(),
            PartsError::NotFound(_)
        ));
    }

    #[test]
    fn auto_pairs_footprint_from_symbol_property_and_notes_it() {
        let (p, _) = provider("kauto");
        // BASE's Footprint property is "Pkg:FP5" (library Pkg is absent in the mock): clear error
        let e = p.fetch("Dev_Syn:BASE|").unwrap_err();
        assert!(matches!(e, PartsError::NotFound(_)), "{e:?}");
    }
}
