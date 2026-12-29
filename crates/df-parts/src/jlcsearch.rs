//! JLCSearch provider (community service, `https://jlcsearch.tscircuit.com`): part search by
//! text or LCSC number. Search only: the service carries no symbol/footprint/3D data, so
//! `fetch` returns the metadata of one part and says what is missing.
//!
//! Every field that the response does not carry stays `null` ("kaynakta yok").

use crate::error::{PartsError, Result};
use crate::net::{pct_encode, Fetcher};
use crate::provider::{
    ComponentProvider, FetchedPart, SearchHit, SearchOutcome, SearchQuery, SourceFile,
};
use crate::schema_hint::describe;
use df_core::sha256_bytes;
use serde_json::{json, Value};
use std::sync::Arc;

pub const SEARCH_URL: &str = "https://jlcsearch.tscircuit.com/api/search";
pub const LICENSE: &str = "JLCSearch topluluk hizmeti (tscircuit); veri JLCPCB/LCSC kataloğundan türetilmiştir, kullanım koşulları hizmet sahibine aittir";
const MAX_QUERY_CHARS: usize = 200;

pub struct JlcSearchProvider {
    fetcher: Arc<dyn Fetcher>,
}

/// `C2040`, `c2040` or `2040` -> `C2040`.
pub fn normalize_lcsc(s: &str) -> Option<String> {
    let t = s.trim();
    let digits = t.strip_prefix(['C', 'c']).unwrap_or(t);
    (!digits.is_empty() && digits.len() <= 10 && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| format!("C{digits}"))
}

fn text_of(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        _ => None,
    }
}

fn number_of(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// Unit price: a plain number/string, or the first tier of a price-break list.
fn price_of(c: &Value) -> Option<f64> {
    if let Some(p) = number_of(&c["price"]) {
        return Some(p);
    }
    let tiers = c["price"].as_array().or_else(|| c["prices"].as_array())?;
    tiers.first().and_then(|t| {
        number_of(&t["price"])
            .or_else(|| number_of(&t["unit_price"]))
            .or_else(|| number_of(t))
    })
}

/// Parses the JLCSearch `components` array. A different top-level shape is an error that
/// names the keys actually received (so the parser can be corrected against the real schema).
pub fn parse_search(bytes: &[u8]) -> Result<Vec<SearchHit>> {
    let v: Value = serde_json::from_slice(bytes)
        .map_err(|e| PartsError::Upstream(format!("JLCSearch yanıtı JSON değil: {e}")))?;
    let arr = v["components"].as_array().ok_or_else(|| {
        PartsError::Upstream(format!(
            "JLCSearch yanıtında 'components' dizisi yok ({})",
            describe(&v)
        ))
    })?;
    let mut hits = Vec::new();
    for c in arr {
        let Some(lcsc) = record_lcsc(c) else {
            continue;
        };
        let mpn = text_of(&c["mfr"]).or_else(|| text_of(&c["mpn"]));
        let manufacturer = text_of(&c["manufacturer"]).or_else(|| text_of(&c["brand"]));
        let package = text_of(&c["package"]);
        let description = text_of(&c["description"]);
        let stock = number_of(&c["stock"]).map(|s| s as i64);
        let price = price_of(c);
        hits.push(SearchHit {
            provider: "jlcsearch".into(),
            id: lcsc.clone(),
            kind: "part",
            name: mpn.clone().unwrap_or_else(|| lcsc.clone()),
            library: manufacturer.clone(),
            category: text_of(&c["subcategory"]).or_else(|| text_of(&c["category"])),
            description: description.clone(),
            footprint: package.clone(),
            extra: Some(json!({
                "lcsc": lcsc,
                "mpn": mpn,
                "manufacturer": manufacturer,
                "package": package,
                "stock": stock,
                "price": price,
                "price_note": if price.is_some() { "birim fiyat, JLCSearch'ün bildirdiği para birimi/ölçekle" } else { "kaynakta yok" },
                "description": description,
                "is_basic": c["is_basic"].as_bool(),
                "is_preferred": c["is_preferred"].as_bool(),
            })),
        });
    }
    if let (true, Some(first)) = (hits.is_empty(), arr.first()) {
        return Err(PartsError::Upstream(format!(
            "JLCSearch {} kayıt döndürdü ama hiçbirinde 'lcsc' numarası okunamadı ({})",
            arr.len(),
            describe(first)
        )));
    }
    Ok(hits)
}

const REPORTED_FIELDS: [&str; 6] = [
    "mpn",
    "manufacturer",
    "package",
    "stock",
    "price",
    "description",
];

/// Names the fields that no returned record carries, with the first record as received.
fn absent_fields_note(bytes: &[u8], hits: &[SearchHit]) -> Option<String> {
    let absent: Vec<&str> = REPORTED_FIELDS
        .into_iter()
        .filter(|k| {
            hits.iter()
                .all(|h| h.extra.as_ref().is_none_or(|e| e[*k].is_null()))
        })
        .collect();
    if hits.is_empty() || absent.is_empty() {
        return None;
    }
    let v: Value = serde_json::from_slice(bytes).ok()?;
    Some(format!(
        "kaynakta yok: {} (ilk kayıt: {})",
        absent.join(", "),
        describe(&v["components"][0])
    ))
}

fn record_lcsc(c: &Value) -> Option<String> {
    match &c["lcsc"] {
        Value::Number(n) => n.as_u64().map(|n| format!("C{n}")),
        Value::String(s) => normalize_lcsc(s),
        _ => None,
    }
}

struct Answer {
    hits: Vec<SearchHit>,
    url: String,
    sha256: String,
    absent: Option<String>,
}

impl JlcSearchProvider {
    pub fn new(fetcher: Arc<dyn Fetcher>) -> Self {
        Self { fetcher }
    }

    fn query(&self, text: &str, limit: usize) -> Result<Answer> {
        let t = text.trim();
        if t.is_empty() {
            return Err(PartsError::BadRequest("boş arama".into()));
        }
        if t.chars().count() > MAX_QUERY_CHARS || t.chars().any(char::is_control) {
            return Err(PartsError::BadRequest("arama metni geçersiz".into()));
        }
        let url = format!(
            "{SEARCH_URL}?q={}&limit={}",
            pct_encode(t),
            limit.clamp(1, 100)
        );
        let bytes = self.fetcher.get(&url)?;
        let hits = parse_search(&bytes)?;
        Ok(Answer {
            absent: absent_fields_note(&bytes, &hits),
            sha256: sha256_bytes(&bytes),
            hits,
            url,
        })
    }
}

impl ComponentProvider for JlcSearchProvider {
    fn id(&self) -> &'static str {
        "jlcsearch"
    }

    fn search(&self, q: &SearchQuery) -> Result<SearchOutcome> {
        let Answer { hits, absent, .. } = self.query(&q.text, q.limit)?;
        let mut out = SearchOutcome {
            hits,
            ..Default::default()
        };
        out.notes.push(
            "JLCSearch yalnız arama sonucu verir; sembol, kılıf ve 3B için C numarasıyla easyeda sağlayıcısı (onay gerekir) kullanılır".into(),
        );
        out.notes.extend(absent);
        if out.hits.is_empty() {
            out.notes
                .push("JLCSearch bu aramada sonuç döndürmedi".into());
        }
        Ok(out)
    }

    /// `part_id` is an LCSC number; returns the metadata of that exact part only.
    fn fetch(&self, part_id: &str) -> Result<FetchedPart> {
        let c = normalize_lcsc(part_id)
            .ok_or_else(|| PartsError::BadRequest(format!("geçersiz LCSC numarası: {part_id}")))?;
        let ans = self.query(&c, 10)?;
        let hit = ans
            .hits
            .into_iter()
            .find(|h| h.id == c)
            .ok_or_else(|| PartsError::NotFound(format!("JLCSearch'te yok: {c}")))?;
        Ok(FetchedPart {
            provider: "jlcsearch".into(),
            id: c,
            name: hit.name,
            description: hit.description,
            sources: vec![SourceFile {
                role: "search".into(),
                url: ans.url,
                source_sha256: ans.sha256,
            }],
            license: LICENSE.into(),
            notes: std::iter::once(
                "JLCSearch sembol/kılıf/3B taşımaz; easyeda sağlayıcısıyla aynı C numarası kullanılabilir".to_string(),
            )
            .chain(ans.absent)
            .collect(),
            meta: hit.extra,
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{HttpsUrl, NetPolicy, RawResponse, SafeFetcher, Transport};
    use std::sync::Mutex;
    use std::time::Duration;

    // Hand-written synthetic response (not a copy of any service output).
    const SYN: &str = r#"{"components":[
      {"lcsc":123456,"mfr":"SYN-PART-1","package":"SOT-23-5","description":"synthetic comparator","stock":4200,"price":0.5,"is_basic":false,"manufacturer":"Synth Co"},
      {"lcsc":"C777","mfr":"","package":null,"stock":"12","price":[{"qFrom":1,"price":"0.25"}]},
      {"mfr":"NO-LCSC"}]}"#;

    #[test]
    fn parses_fields_and_keeps_missing_as_null() {
        let h = parse_search(SYN.as_bytes()).unwrap();
        assert_eq!(h.len(), 2, "LCSC numarasız kayıt atlanır");
        let e = h[0].extra.as_ref().unwrap();
        assert_eq!(h[0].id, "C123456");
        assert_eq!(e["mpn"], "SYN-PART-1");
        assert_eq!(e["manufacturer"], "Synth Co");
        assert_eq!(e["package"], "SOT-23-5");
        assert_eq!(e["stock"], 4200);
        assert_eq!(e["price"], 0.5);
        let e2 = h[1].extra.as_ref().unwrap();
        assert_eq!(h[1].id, "C777");
        assert!(e2["mpn"].is_null() && e2["package"].is_null() && e2["manufacturer"].is_null());
        assert_eq!(e2["stock"], 12);
        assert_eq!(e2["price"], 0.25);
        assert_eq!(h[1].name, "C777");
    }

    #[test]
    fn unexpected_shape_names_received_keys() {
        let e = parse_search(br#"{"foo":1,"bar":[]}"#).unwrap_err();
        assert!(matches!(e, PartsError::Upstream(_)));
        assert!(e.message().contains("foo"), "{e}");
        assert!(parse_search(b"<html>").is_err());
        assert!(parse_search(b"[]").is_err());
        // records without a readable LCSC number are a schema mismatch, not "no results"
        let e = parse_search(br#"{"components":[{"part_no":"X1"}]}"#).unwrap_err();
        assert!(
            matches!(e, PartsError::Upstream(_)) && e.message().contains("part_no"),
            "{e}"
        );
        assert!(parse_search(br#"{"components":[]}"#).unwrap().is_empty());
    }

    #[test]
    fn fields_absent_in_every_record_are_named_with_received_keys() {
        let b = br#"{"components":[{"lcsc":1,"mfr":"SYN","cost":2}]}"#;
        let n = absent_fields_note(b, &parse_search(b).unwrap()).unwrap();
        for w in ["manufacturer", "stock", "price", "cost"] {
            assert!(n.contains(w), "{n}");
        }
        assert!(!n.contains("mpn"), "{n}");
        let full = SYN.as_bytes();
        assert!(absent_fields_note(full, &parse_search(full).unwrap()).is_none());
    }

    #[test]
    fn lcsc_normalization() {
        assert_eq!(normalize_lcsc("c2040").as_deref(), Some("C2040"));
        assert_eq!(normalize_lcsc(" 2040 ").as_deref(), Some("C2040"));
        for bad in ["", "C", "C20x", "../1", "C12345678901", "C-1"] {
            assert!(normalize_lcsc(bad).is_none(), "{bad}");
        }
    }

    struct Rec(Mutex<Vec<String>>);
    impl Transport for Arc<Rec> {
        fn request(&self, u: &HttpsUrl, _: &NetPolicy) -> Result<RawResponse> {
            self.0.lock().unwrap().push(u.url.clone());
            Ok(RawResponse {
                status: 200,
                location: None,
                body: SYN.as_bytes().to_vec(),
            })
        }
    }

    fn provider() -> (JlcSearchProvider, Arc<Rec>) {
        let rec = Arc::new(Rec(Mutex::new(vec![])));
        let pol = NetPolicy {
            min_interval: Duration::ZERO,
            ..NetPolicy::with_hosts(crate::net::JLCSEARCH_HOSTS)
        };
        let f = SafeFetcher::new(pol, Box::new(rec.clone()));
        (JlcSearchProvider::new(Arc::new(f)), rec)
    }

    #[test]
    fn search_url_is_encoded_and_fetch_picks_exact_part() {
        let (p, rec) = provider();
        let o = p.search(&SearchQuery::new("100 nF & 0805/x")).unwrap();
        assert_eq!(o.hits.len(), 2);
        let seen = rec.0.lock().unwrap()[0].clone();
        assert_eq!(
            seen,
            "https://jlcsearch.tscircuit.com/api/search?q=100%20nF%20%26%200805%2Fx&limit=25"
        );
        let f = p.fetch("c777").unwrap();
        assert_eq!(f.id, "C777");
        assert!(f.symbol_text.is_none() && f.footprint_text.is_none());
        assert!(matches!(p.fetch("C999"), Err(PartsError::NotFound(_))));
        assert!(matches!(p.fetch("../x"), Err(PartsError::BadRequest(_))));
        assert!(matches!(
            p.search(&SearchQuery::new("  ")),
            Err(PartsError::BadRequest(_))
        ));
    }

    #[test]
    fn foreign_host_is_not_reachable_through_this_policy() {
        let (p, _) = provider();
        assert!(p.fetcher.get("https://gitlab.com/x").is_err());
    }
}
