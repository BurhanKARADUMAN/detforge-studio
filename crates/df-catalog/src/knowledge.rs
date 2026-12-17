//! Local BM25 knowledge-base index over `docs/manual`, `examples/`, and `library/`.
//!
//! Uses only standard-library data structures (no external search crate dependencies).
//! Every returned hit reports its relative `source_file` and `section` identifier.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// One indexed chunk from `docs/manual`, `examples/`, or `library/`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KnowledgeDocument {
    pub source_file: String,
    pub section: String,
    pub title: String,
    pub body: String,
}

/// Ranked BM25 search result returning source file, section, and excerpt.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SearchHit {
    pub source_file: String,
    pub section: String,
    pub title: String,
    pub score: f64,
    pub snippet: String,
}

/// In-memory Okapi BM25 index over DetForge manuals, gallery/examples, and component catalog.
#[derive(Debug, Clone)]
pub struct KnowledgeIndex {
    docs: Vec<KnowledgeDocument>,
    doc_lens: Vec<usize>,
    avg_doc_len: f64,
    term_freqs: Vec<BTreeMap<String, usize>>,
    doc_freqs: BTreeMap<String, usize>,
    heading_tokens: Vec<BTreeSet<String>>,
}

impl KnowledgeIndex {
    /// Builds a local BM25 index from `<root>/docs/manual`, `<root>/examples`, and `<root>/library`.
    pub fn build_from_root(root: &Path) -> Result<Self, String> {
        let mut docs = Vec::new();
        collect_manual_docs(root, &mut docs)?;
        collect_example_docs(root, &mut docs)?;
        collect_library_docs(root, &mut docs)?;
        Ok(Self::from_documents(docs))
    }

    /// Builds an index directly from pre-parsed [`KnowledgeDocument`] entries.
    pub fn from_documents(docs: Vec<KnowledgeDocument>) -> Self {
        let mut term_freqs = Vec::with_capacity(docs.len());
        let mut doc_freqs: BTreeMap<String, usize> = BTreeMap::new();
        let mut doc_lens = Vec::with_capacity(docs.len());
        let mut heading_tokens = Vec::with_capacity(docs.len());
        let mut total_len = 0usize;

        for doc in &docs {
            let mut tf: BTreeMap<String, usize> = BTreeMap::new();
            let mut seen = BTreeSet::new();
            let combined = format!(
                "{} {} {} {}",
                doc.source_file, doc.section, doc.title, doc.body
            );
            let tokens = tokenize(&combined);
            doc_lens.push(tokens.len());
            total_len += tokens.len();

            for tok in tokens {
                *tf.entry(tok.clone()).or_insert(0) += 1;
                if seen.insert(tok.clone()) {
                    *doc_freqs.entry(tok).or_insert(0) += 1;
                }
            }

            let h_tokens: BTreeSet<String> = tokenize(&format!(
                "{} {} {}",
                doc.source_file, doc.section, doc.title
            ))
            .into_iter()
            .collect();
            heading_tokens.push(h_tokens);
            term_freqs.push(tf);
        }

        let avg_doc_len = if docs.is_empty() {
            1.0
        } else {
            (total_len as f64 / docs.len() as f64).max(1.0)
        };

        Self {
            docs,
            doc_lens,
            avg_doc_len,
            term_freqs,
            doc_freqs,
            heading_tokens,
        }
    }

    /// Number of indexed `(source_file, section)` chunks.
    pub fn len(&self) -> usize {
        self.docs.len()
    }

    /// Returns `true` if no documents are indexed.
    pub fn is_empty(&self) -> bool {
        self.docs.is_empty()
    }

    /// Queries the index with Okapi BM25 (`k1 = 1.5`, `b = 0.75`) and returns up to `limit` hits.
    pub fn search(&self, query: &str, limit: usize) -> Vec<SearchHit> {
        if self.docs.is_empty() || limit == 0 {
            return Vec::new();
        }
        let q_tokens: Vec<String> = tokenize(query)
            .into_iter()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if q_tokens.is_empty() {
            return Vec::new();
        }

        let n_docs = self.docs.len() as f64;
        let k1 = 1.5_f64;
        let b = 0.75_f64;

        let mut scored: Vec<(usize, f64)> = Vec::new();
        for (idx, tf_map) in self.term_freqs.iter().enumerate() {
            let dl = self.doc_lens[idx] as f64;
            let mut score = 0.0_f64;
            for term in &q_tokens {
                let tf = *tf_map.get(term).unwrap_or(&0) as f64;
                if tf <= 0.0 {
                    continue;
                }
                let df = *self.doc_freqs.get(term).unwrap_or(&0) as f64;
                let idf = (((n_docs - df + 0.5) / (df + 0.5)) + 1.0).ln();
                let denom = tf + k1 * (1.0 - b + b * (dl / self.avg_doc_len));
                score += idf * ((tf * (k1 + 1.0)) / denom);
                if self.heading_tokens[idx].contains(term) {
                    score += 0.65 * idf;
                }
            }
            if score > 0.0 {
                scored.push((idx, score));
            }
        }

        scored.sort_by(|a, b_item| {
            b_item
                .1
                .total_cmp(&a.1)
                .then_with(|| {
                    self.docs[a.0]
                        .source_file
                        .cmp(&self.docs[b_item.0].source_file)
                })
                .then_with(|| self.docs[a.0].section.cmp(&self.docs[b_item.0].section))
        });

        scored
            .into_iter()
            .take(limit)
            .map(|(idx, score)| {
                let doc = &self.docs[idx];
                SearchHit {
                    source_file: doc.source_file.clone(),
                    section: doc.section.clone(),
                    title: doc.title.clone(),
                    score,
                    snippet: make_snippet(&doc.body, 200),
                }
            })
            .collect()
    }
}

fn rel_forward(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn collect_manual_docs(root: &Path, out: &mut Vec<KnowledgeDocument>) -> Result<(), String> {
    let manual_dir = root.join("docs").join("manual");
    if !manual_dir.is_dir() {
        return Ok(());
    }
    let mut files = Vec::new();
    collect_files_sorted(&manual_dir, &mut files)?;
    for path in files {
        if path.extension().and_then(|s| s.to_str()) != Some("md") {
            continue;
        }
        let text = fs::read_to_string(&path)
            .map_err(|e| format!("Failed reading {}: {e}", path.display()))?;
        let rel = rel_forward(root, &path);
        split_markdown_sections(&rel, &text, out);
    }
    Ok(())
}

fn split_markdown_sections(rel_path: &str, text: &str, out: &mut Vec<KnowledgeDocument>) {
    let mut doc_title = String::new();
    let mut current_section = String::from("overview");
    let mut current_title = String::new();
    let mut buf = String::new();

    let flush = |section: &str, title: &str, body: &str, out: &mut Vec<KnowledgeDocument>| {
        let trimmed = body.trim();
        if !trimmed.is_empty() {
            out.push(KnowledgeDocument {
                source_file: rel_path.to_string(),
                section: section.to_string(),
                title: if title.is_empty() {
                    section.to_string()
                } else {
                    title.to_string()
                },
                body: trimmed.to_string(),
            });
        }
    };

    for line in text.lines() {
        let trimmed = line.trim_start();
        if let Some(heading) = parse_md_heading(trimmed) {
            flush(&current_section, &current_title, &buf, out);
            buf.clear();
            if doc_title.is_empty() {
                doc_title = heading.to_string();
            }
            current_section = heading.to_string();
            current_title = if doc_title == heading {
                heading.to_string()
            } else {
                format!("{doc_title} > {heading}")
            };
        } else {
            buf.push_str(line);
            buf.push('\n');
        }
    }
    flush(&current_section, &current_title, &buf, out);
}

fn parse_md_heading(trimmed: &str) -> Option<&str> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if (1..=3).contains(&hashes) {
        let rest = trimmed[hashes..].trim();
        if !rest.is_empty() {
            return Some(rest);
        }
    }
    None
}

fn collect_example_docs(root: &Path, out: &mut Vec<KnowledgeDocument>) -> Result<(), String> {
    let ex_dir = root.join("examples");
    if !ex_dir.is_dir() {
        return Ok(());
    }

    let gallery_path = ex_dir.join("gallery.json");
    if gallery_path.is_file() {
        let raw = fs::read_to_string(&gallery_path)
            .map_err(|e| format!("Failed reading {}: {e}", gallery_path.display()))?;
        if let Ok(val) = serde_json::from_str::<Value>(&raw) {
            if let Some(entries) = val.get("entries").and_then(|e| e.as_array()) {
                for entry in entries {
                    let id = entry
                        .get("id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("gallery-entry");
                    let title_tr = entry.get("title_tr").and_then(|v| v.as_str()).unwrap_or("");
                    let title_en = entry.get("title_en").and_then(|v| v.as_str()).unwrap_or("");
                    let desc_tr = entry.get("desc_tr").and_then(|v| v.as_str()).unwrap_or("");
                    let desc_en = entry.get("desc_en").and_then(|v| v.as_str()).unwrap_or("");
                    let status = entry.get("status").and_then(|v| v.as_str()).unwrap_or("");
                    let body = format!("{id} {title_tr} {title_en} {desc_tr} {desc_en} {status}");
                    out.push(KnowledgeDocument {
                        source_file: "examples/gallery.json".to_string(),
                        section: id.to_string(),
                        title: if !title_tr.is_empty() {
                            format!("{title_tr} / {title_en}")
                        } else {
                            id.to_string()
                        },
                        body,
                    });
                }
            }
        }
    }

    let mut files = Vec::new();
    collect_files_sorted(&ex_dir, &mut files)?;
    for path in files {
        let rel = rel_forward(root, &path);
        if rel == "examples/gallery.json" {
            continue;
        }
        let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
        if !matches!(ext, "json" | "md" | "txt") {
            continue;
        }
        if let Ok(raw) = fs::read_to_string(&path) {
            let title = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&rel)
                .to_string();
            let snippet = make_snippet(&raw, 1200);
            out.push(KnowledgeDocument {
                source_file: rel,
                section: title.clone(),
                title,
                body: snippet,
            });
        }
    }
    Ok(())
}

fn collect_library_docs(root: &Path, out: &mut Vec<KnowledgeDocument>) -> Result<(), String> {
    let lib_dir = root.join("library");
    if !lib_dir.is_dir() {
        return Ok(());
    }
    let mut files = Vec::new();
    collect_files_sorted(&lib_dir, &mut files)?;
    for path in files {
        if path.file_name().and_then(|s| s.to_str()) != Some("component.json") {
            continue;
        }
        let rel = rel_forward(root, &path);
        if rel.starts_with("library/user_projects/") {
            continue;
        }
        let raw = fs::read_to_string(&path)
            .map_err(|e| format!("Failed reading {}: {e}", path.display()))?;
        if let Ok(val) = serde_json::from_str::<Value>(&raw) {
            let id = val
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("component")
                .to_string();
            let name = val
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or(&id)
                .to_string();
            let cat = val.get("category").and_then(|v| v.as_str()).unwrap_or("");
            let notes = val.get("notes").and_then(|v| v.as_str()).unwrap_or("");
            let source = val.get("source").and_then(|v| v.as_str()).unwrap_or("");
            let params = val
                .get("parameters")
                .map(|p| p.to_string())
                .unwrap_or_default();
            out.push(KnowledgeDocument {
                source_file: rel,
                section: id.clone(),
                title: format!("{id} — {name} ({cat})"),
                body: format!("{id} {name} {cat} {notes} {source} {params}"),
            });
        }
    }
    Ok(())
}

fn collect_files_sorted(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| format!("Failed reading {}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_files_sorted(&path, out)?;
        } else if path.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

fn fold_turkish(ch: char) -> char {
    match ch {
        'ç' | 'Ç' => 'c',
        'ğ' | 'Ğ' => 'g',
        'ı' | 'İ' => 'i',
        'ö' | 'Ö' => 'o',
        'ş' | 'Ş' => 's',
        'ü' | 'Ü' => 'u',
        other => other,
    }
}

/// Tokenizes text into normalized lowercase words, adding ASCII-folded variants for Turkish text.
pub fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() || ch == '_' {
            for lc in ch.to_lowercase() {
                cur.push(lc);
            }
        } else if !cur.is_empty() {
            push_token_variants(&cur, &mut tokens);
            cur.clear();
        }
    }
    if !cur.is_empty() {
        push_token_variants(&cur, &mut tokens);
    }
    tokens
}

fn push_token_variants(tok: &str, out: &mut Vec<String>) {
    if tok.chars().count() < 2 {
        return;
    }
    let folded: String = tok.chars().map(fold_turkish).collect();
    out.push(tok.to_string());
    if folded != tok {
        out.push(folded);
    }
}

fn make_snippet(body: &str, max_chars: usize) -> String {
    let collapsed: String = body.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = collapsed.chars().take(max_chars).collect();
    if collapsed.chars().count() > max_chars {
        out.push_str("...");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    #[test]
    fn bm25_finds_expected_manual_example_and_library_entries() {
        let idx = KnowledgeIndex::build_from_root(&workspace_root())
            .expect("knowledge index build should succeed");
        assert!(
            idx.len() >= 25,
            "expected at least 25 indexed chunks, got {}",
            idx.len()
        );

        let gerber_hits = idx.search("RS-274X Gerber Excellon delik", 3);
        assert!(!gerber_hits.is_empty(), "expected hits for Gerber query");
        assert_eq!(gerber_hits[0].source_file, "docs/manual/pcb-gerber.md");
        assert!(!gerber_hits[0].section.is_empty());

        let filetype_hits = idx.search("kicad_mod gdml desteklenen dosya turleri", 3);
        assert!(
            !filetype_hits.is_empty(),
            "expected hits for file-types query"
        );
        assert_eq!(filetype_hits[0].source_file, "docs/manual/dosya-turleri.md");

        let gallery_hits = idx.search("Kozmik muon teleskopu EJ-200 hodoscope", 5);
        assert!(
            gallery_hits
                .iter()
                .any(|h| h.source_file == "examples/gallery.json" && h.section == "muon_telescope"),
            "expected muon_telescope gallery hit, got {gallery_hits:?}"
        );

        let lib_hits = idx.search("s14160_3050hs Hamamatsu SiPM", 5);
        assert!(
            lib_hits
                .iter()
                .any(|h| h.source_file.starts_with("library/sensors/")
                    && h.section == "hamamatsu.s14160_3050hs"),
            "expected s14160_3050hs catalog hit, got {lib_hits:?}"
        );
    }

    #[test]
    fn empty_and_missing_queries_are_safe() {
        let idx = KnowledgeIndex::build_from_root(&workspace_root()).unwrap();
        assert!(idx.search("   ", 5).is_empty());
        assert!(idx.search("zxqwkjhgfd_nonexistent_token", 5).is_empty());

        let missing = KnowledgeIndex::build_from_root(Path::new("nonexistent_root_path_12345"))
            .expect("missing root should return empty index without panic");
        assert!(missing.is_empty());
        assert!(missing.search("lyso", 3).is_empty());
    }
}
