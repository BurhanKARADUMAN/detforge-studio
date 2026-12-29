//! EasyEDA/LCSC provider (UNOFFICIAL interface): symbol + footprint + 3D body reference +
//! datasheet link for one LCSC `C` number.
//!
//! OFF by default: every call first checks the user's recorded acceptance of the EasyEDA terms
//! ([`ConsentStore`]). Downloaded content only ever goes to the local library
//! (`library/user_parts/`), which is git-ignored; it is never part of the repository,
//! examples, tests or share packages.

use crate::consent::ConsentStore;
use crate::easyeda_conv::{convert_footprint, convert_symbol, SymbolProps};
use crate::error::{PartsError, Result};
use crate::jlcsearch::normalize_lcsc;
use crate::net::Fetcher;
use crate::provider::{
    ComponentProvider, FetchedPart, Model3d, SearchHit, SearchOutcome, SearchQuery, SourceFile,
};
use crate::schema_hint::{describe, keys, links};
use df_core::sha256_bytes;
use serde_json::{json, Value};
use std::sync::Arc;

pub const API_BASE: &str = "https://easyeda.com/api/products";
pub const API_VERSION: &str = "6.4.19.5";
pub const MODEL_BASE: &str = "https://modules.easyeda.com/3dmodel";
pub const LICENSE: &str = "EasyEDA/LCSC içeriği: yalnız kişisel, ticari olmayan, yerel kullanım; yeniden dağıtım yasak (EasyEDA koşulları). Depoya, örneklere, testlere ve paylaşım paketine konmaz.";

pub struct EasyedaProvider {
    fetcher: Arc<dyn Fetcher>,
    consent: ConsentStore,
    /// Download the 3D model file too (install); previews only reference it.
    with_model: bool,
}

/// A plain ASCII https link without blanks, unchanged; anything else is `None`.
fn https_link(s: &str) -> Option<String> {
    (s.len() > 8
        && s.len() <= 2048
        && s.get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
        && s.bytes().all(|b| b.is_ascii_graphic()))
    .then(|| s.to_string())
}

fn text(v: &Value) -> Option<String> {
    v.as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "-")
        .map(str::to_string)
}

impl EasyedaProvider {
    pub fn new(fetcher: Arc<dyn Fetcher>, consent: ConsentStore) -> Self {
        Self {
            fetcher,
            consent,
            with_model: false,
        }
    }

    pub fn with_model(mut self, yes: bool) -> Self {
        self.with_model = yes;
        self
    }

    fn gate(&self) -> Result<()> {
        if self.consent.is_accepted() {
            Ok(())
        } else {
            Err(ConsentStore::required_error())
        }
    }

    fn component_url(c: &str) -> String {
        format!("{API_BASE}/{c}/components?version={API_VERSION}")
    }

    /// Parses the component JSON (`{success, code, result:{...}}`) into a part.
    /// The shape actually received is reported when it differs from what is expected.
    pub fn parse_component(c: &str, body: &[u8], url: &str) -> Result<FetchedPart> {
        let v: Value = serde_json::from_slice(body)
            .map_err(|e| PartsError::Upstream(format!("EasyEDA yanıtı JSON değil: {e}")))?;
        if v["success"] == false || v["result"].is_null() && v.get("result").is_some() {
            return Err(PartsError::NotFound(format!(
                "LCSC numarası EasyEDA'da bulunamadı: {c}"
            )));
        }
        let r = v.get("result").filter(|r| r.is_object()).ok_or_else(|| {
            PartsError::Upstream(format!(
                "EasyEDA yanıtında 'result' nesnesi yok ({})",
                describe(&v)
            ))
        })?;
        let head = &r["dataStr"]["head"];
        let cpara = &head["c_para"];
        let title = text(&r["title"])
            .or_else(|| text(&cpara["name"]))
            .unwrap_or_else(|| c.to_string());
        let mut notes = vec![
            "EasyEDA resmî olmayan arayüzdür; veri doğrulanmamıştır, üretimden önce datasheet ile karşılaştırın".to_string(),
        ];
        // Only the symbol's own link counts. `packageDetail...c_para.link` is a shop page (often of
        // another part) and JLCSearch records carry no datasheet field: neither is used.
        let datasheet = match text(&cpara["link"]) {
            Some(l) => match https_link(&l) {
                Some(u) => Some(u),
                None => {
                    notes.push(
                        "kaynaktaki datasheet bağlantısı https değil/geçersiz: yok sayıldı".into(),
                    );
                    None
                }
            },
            None => {
                notes.push(format!(
                    "datasheet bağlantısı kaynakta yok (dataStr.head.c_para anahtarları: {:?}; yanıttaki bağlantılar: {:?})",
                    keys(cpara),
                    links(r, 8)
                ));
                None
            }
        };
        let mpn =
            text(&cpara["Manufacturer Part"]).or_else(|| text(&cpara["BOM_Manufacturer Part"]));
        let manufacturer =
            text(&cpara["Manufacturer"]).or_else(|| text(&cpara["BOM_Manufacturer"]));
        let package = text(&cpara["package"]);
        let product_url = text(&r["lcsc"]["url"]).and_then(|u| https_link(&u));
        let description = text(&r["description"]);
        let reference = text(&cpara["pre"])
            .map(|p| p.trim_end_matches('?').to_string())
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| "U".into());
        let mut part = FetchedPart {
            provider: "easyeda".into(),
            id: c.to_string(),
            name: title.clone(),
            description: description.clone(),
            sources: vec![SourceFile {
                role: "easyeda_json".into(),
                url: url.to_string(),
                source_sha256: sha256_bytes(body),
            }],
            license: LICENSE.into(),
            datasheet_url: datasheet.clone(),
            meta: Some(json!({
                "lcsc": c, "mpn": mpn, "manufacturer": manufacturer, "package": package,
                "product_url": product_url,
            })),
            ..Default::default()
        };
        // symbol (an error here is reported as a note: the footprint may still be usable)
        if r["dataStr"]["shape"].is_array() {
            let props = SymbolProps {
                reference,
                value: mpn.clone().unwrap_or_else(|| title.clone()),
                datasheet,
                description,
                extra: [
                    ("LCSC Part", Some(c.to_string())),
                    ("Manufacturer", manufacturer),
                    ("MPN", mpn),
                ]
                .into_iter()
                .filter_map(|(k, v)| v.map(|v| (k.to_string(), v)))
                .collect(),
            };
            match convert_symbol(&r["dataStr"], &title, &props) {
                Ok(s) => {
                    part.symbol_name = Some(s.name);
                    part.symbol_text = Some(s.text);
                    notes.extend(s.notes);
                }
                Err(e) => notes.push(format!("sembol dönüştürülemedi: {e}")),
            }
        } else {
            notes.push(format!(
                "sembol kaynakta yok: dataStr.shape dizisi yok (result anahtarları: {:?}; dataStr: {})",
                keys(r),
                describe(&r["dataStr"])
            ));
        }
        // footprint + 3D
        if r["packageDetail"]["dataStr"]["shape"].is_array() {
            match convert_footprint(&r["packageDetail"], package.as_deref().unwrap_or(c)) {
                Ok(fp) => {
                    part.footprint_name = Some(fp.name);
                    part.footprint_text = Some(fp.text);
                    notes.extend(fp.notes);
                    if let Some(m) = fp.model {
                        part.model3d = Some(Model3d {
                            url: format!("{MODEL_BASE}/{}", m.uuid),
                            format: "obj".into(),
                            bytes: None,
                            placement: m.placement,
                        });
                    }
                }
                Err(e) => notes.push(format!("kılıf dönüştürülemedi: {e}")),
            }
        } else {
            notes.push(format!(
                "kılıf kaynakta yok: packageDetail.dataStr.shape dizisi yok (packageDetail: {})",
                describe(&r["packageDetail"])
            ));
        }
        if part.symbol_text.is_none() && part.footprint_text.is_none() {
            return Err(PartsError::Upstream(format!(
                "EasyEDA yanıtından sembol ya da kılıf çıkarılamadı: {}",
                notes[1..].join(" | ")
            )));
        }
        part.notes = notes;
        Ok(part)
    }
}

impl ComponentProvider for EasyedaProvider {
    fn id(&self) -> &'static str {
        "easyeda"
    }

    /// EasyEDA has no text search: the query must be an LCSC number (use jlcsearch for names).
    fn search(&self, q: &SearchQuery) -> Result<SearchOutcome> {
        self.gate()?;
        let Some(c) = normalize_lcsc(&q.text) else {
            return Err(PartsError::BadRequest(
                "easyeda araması yalnız LCSC C numarasıyla yapılır; ad/MPN için jlcsearch kullanın"
                    .into(),
            ));
        };
        let p = self.fetch(&c)?;
        Ok(SearchOutcome {
            hits: vec![SearchHit {
                provider: "easyeda".into(),
                id: c,
                kind: "part",
                name: p.name,
                library: p
                    .meta
                    .as_ref()
                    .and_then(|m| m["manufacturer"].as_str().map(str::to_string)),
                category: None,
                description: p.description,
                footprint: p.footprint_name,
                extra: p.meta,
            }],
            notes: p.notes,
            index: None,
        })
    }

    fn fetch(&self, part_id: &str) -> Result<FetchedPart> {
        self.gate()?;
        let c = normalize_lcsc(part_id)
            .ok_or_else(|| PartsError::BadRequest(format!("geçersiz LCSC numarası: {part_id}")))?;
        let url = Self::component_url(&c);
        let body = self.fetcher.get(&url)?;
        let mut part = Self::parse_component(&c, &body, &url)?;
        if self.with_model {
            if let Some(m) = part.model3d.as_mut() {
                match self.fetcher.get(&m.url) {
                    Ok(b) if !b.is_empty() => {
                        part.sources.push(SourceFile {
                            role: "model3d".into(),
                            url: m.url.clone(),
                            source_sha256: sha256_bytes(&b),
                        });
                        m.bytes = Some(b.as_ref().clone());
                    }
                    Ok(_) => part.notes.push("3B model boş geldi".into()),
                    Err(e) => part.notes.push(format!("3B model indirilemedi: {e}")),
                }
            }
        }
        Ok(part)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{HttpsUrl, NetPolicy, RawResponse, SafeFetcher, Transport};
    use std::collections::HashMap;
    use std::time::Duration;

    // Hand-written synthetic component JSON in the interface's shape (not downloaded content).
    fn syn_json() -> String {
        json!({
          "success": true, "code": 200,
          "result": {
            "title": "SYN-CMP", "description": "synthetic comparator",
            "lcsc": {"number": "C0", "url": "https://example.org/product/C0"},
            "dataStr": {
              "head": {"x": "400", "y": "300", "c_para": {"pre": "U?", "name": "SYN-CMP",
                 "package": "SYN-PKG", "Manufacturer": "Synth Co", "Manufacturer Part": "SYN-CMP-1",
                 "link": "https://example.org/syn.pdf"}},
              "shape": [
                "R~390~290~~~20~30~#880000~1~0~none~r1~0",
                "P~show~1~1~370~295~180~p1~0^^370~295^^M 370 295 h 20~#880000^^1~375~299~0~A~end^^1~395~294~0~1~start",
                "P~show~2~2~430~295~0~p2~0^^430~295^^M 430 295 h -20~#880000^^1~425~299~0~B~start^^1~405~294~0~2~end"
              ]
            },
            "packageDetail": {"title": "SYN-PKG", "dataStr": {
              "head": {"x": "4000", "y": "3000", "c_para": {"package": "SYN-PKG"}},
              "shape": [
                "PAD~RECT~3990~3000~10~6~1~~1~0~~0~a~0~~Y~0",
                "PAD~RECT~4010~3000~10~6~1~~2~0~~0~b~0~~Y~0",
                "SVGNODE~{\"attrs\":{\"c_etype\":\"3dModel\",\"uuid\":\"u1u2u3u4\",\"z\":\"0\",\"c_origin\":\"4000,3000\"}}"
              ]}}
          }
        })
        .to_string()
    }

    struct Canned(HashMap<String, Vec<u8>>);
    impl Transport for Canned {
        fn request(&self, u: &HttpsUrl, _: &NetPolicy) -> Result<RawResponse> {
            Ok(match self.0.get(&u.url) {
                Some(b) => RawResponse {
                    status: 200,
                    location: None,
                    body: b.clone(),
                },
                None => RawResponse {
                    status: 404,
                    location: None,
                    body: vec![],
                },
            })
        }
    }

    fn fetcher() -> Arc<dyn Fetcher> {
        let mut m = HashMap::new();
        m.insert(
            "https://easyeda.com/api/products/C42/components?version=6.4.19.5".to_string(),
            syn_json().into_bytes(),
        );
        m.insert(
            "https://easyeda.com/api/products/C43/components?version=6.4.19.5".to_string(),
            br#"{"success":false,"code":404,"message":"not found"}"#.to_vec(),
        );
        m.insert(
            "https://easyeda.com/api/products/C44/components?version=6.4.19.5".to_string(),
            br#"{"foo":1}"#.to_vec(),
        );
        m.insert(
            "https://modules.easyeda.com/3dmodel/u1u2u3u4".to_string(),
            b"# synthetic obj\nv 0 0 0\n".to_vec(),
        );
        let pol = NetPolicy {
            min_interval: Duration::ZERO,
            ..NetPolicy::with_hosts(crate::net::EASYEDA_HOSTS)
        };
        Arc::new(SafeFetcher::new(pol, Box::new(Canned(m))))
    }

    fn store(tag: &str, accepted: bool) -> ConsentStore {
        let p = std::env::temp_dir()
            .join(format!("df_parts_ee_{tag}_{}", std::process::id()))
            .join("s.json");
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
        let s = ConsentStore::new(p);
        if accepted {
            s.accept().unwrap();
        }
        s
    }

    #[test]
    fn off_by_default_makes_no_request() {
        let p = EasyedaProvider::new(fetcher(), store("off", false));
        for r in [
            p.fetch("C42").map(|_| ()),
            p.search(&SearchQuery::new("C42")).map(|_| ()),
        ] {
            let e = r.unwrap_err();
            assert_eq!(e.status(), 403);
            assert!(
                e.message().starts_with(crate::consent::REQUIRED_PREFIX),
                "{e}"
            );
        }
    }

    #[test]
    fn fetch_converts_symbol_footprint_3d_datasheet_and_meta() {
        let p = EasyedaProvider::new(fetcher(), store("on", true));
        let part = p.fetch("c42").unwrap();
        assert_eq!(part.id, "C42");
        assert_eq!(part.footprint_name.as_deref(), Some("SYN-PKG"));
        assert_eq!(
            part.datasheet_url.as_deref(),
            Some("https://example.org/syn.pdf")
        );
        assert_eq!(part.meta.as_ref().unwrap()["mpn"], "SYN-CMP-1");
        assert_eq!(part.meta.as_ref().unwrap()["manufacturer"], "Synth Co");
        let m = part.model3d.as_ref().unwrap();
        assert_eq!(m.url, "https://modules.easyeda.com/3dmodel/u1u2u3u4");
        assert!(m.bytes.is_none(), "önizleme 3B dosyayı indirmez");
        let a = crate::provider::analyze(&part).unwrap();
        assert_eq!(a.consistency.pad_count, 2);
        assert!(a.consistency.missing_pads.is_empty() && a.consistency.extra_pads.is_empty());
        // no courtyard in the source: the check flags it, nothing is made up
        assert!(a
            .consistency
            .issues
            .iter()
            .any(|i| i.code == "courtyard_yok"));
        assert!(!a.consistency.ok);
        assert!(!a.missing_fields.contains(&"datasheet") && !a.missing_fields.contains(&"model3d"));
        let pv = crate::provider::preview_json(&part, &a);
        assert_eq!(pv["model3d"]["format"], "obj");
        assert_eq!(
            pv["sources"][0]["source_sha256"].as_str().unwrap().len(),
            64
        );
        // the search is by LCSC number only
        let o = p.search(&SearchQuery::new("C42")).unwrap();
        assert_eq!(o.hits[0].name, "SYN-CMP");
        assert!(matches!(
            p.search(&SearchQuery::new("TLV3501")),
            Err(PartsError::BadRequest(_))
        ));
    }

    #[test]
    fn model_is_downloaded_only_when_asked() {
        let p = EasyedaProvider::new(fetcher(), store("model", true)).with_model(true);
        let part = p.fetch("C42").unwrap();
        let m = part.model3d.unwrap();
        assert!(m.bytes.as_ref().unwrap().starts_with(b"# synthetic obj"));
        assert!(part
            .sources
            .iter()
            .any(|s| s.role == "model3d" && s.source_sha256.len() == 64));
    }

    #[test]
    fn not_found_unexpected_shape_and_bad_ids() {
        let p = EasyedaProvider::new(fetcher(), store("err", true));
        assert!(matches!(p.fetch("C43"), Err(PartsError::NotFound(_))));
        let e = p.fetch("C44").unwrap_err();
        assert!(
            matches!(e, PartsError::Upstream(_)) && e.message().contains("foo"),
            "{e}"
        );
        assert!(
            matches!(p.fetch("C99"), Err(PartsError::NotFound(_))),
            "ağ 404"
        );
        for bad in ["", "../C1", "C1/../x", "C1?x=1", "x"] {
            assert!(
                matches!(p.fetch(bad), Err(PartsError::BadRequest(_))),
                "{bad}"
            );
        }
    }

    #[test]
    fn foreign_hosts_stay_blocked_by_the_provider_policy() {
        let f = fetcher();
        assert!(f.get("https://gitlab.com/x").is_err());
        assert!(f
            .get("https://jlcsearch.tscircuit.com/api/search?q=x")
            .is_err());
    }

    #[test]
    fn non_https_datasheet_is_dropped_with_a_note() {
        let body = syn_json().replace("https://example.org/syn.pdf", "http://example.org/syn.pdf");
        let part = EasyedaProvider::parse_component("C42", body.as_bytes(), "u").unwrap();
        assert!(part.datasheet_url.is_none());
        assert!(part
            .notes
            .iter()
            .any(|n| n.contains("datasheet bağlantısı")));
    }

    #[test]
    fn missing_datasheet_stays_missing_and_is_reported() {
        // as received live: c_para has no link; the packageDetail link is a shop page and must
        // not be presented as the datasheet
        let mut v: Value = serde_json::from_str(&syn_json()).unwrap();
        let r = &mut v["result"];
        r["dataStr"]["head"]["c_para"]
            .as_object_mut()
            .unwrap()
            .remove("link");
        r["packageDetail"]["dataStr"]["head"]["c_para"]["link"] =
            json!("https://example.org/shop/1.html");
        let body = v.to_string().into_bytes();
        let part = EasyedaProvider::parse_component("C42", &body, "u").unwrap();
        assert!(part.datasheet_url.is_none() && part.symbol_text.is_some());
        assert!(!part.symbol_text.as_ref().unwrap().contains("/shop/"));
        assert!(part
            .notes
            .iter()
            .any(|n| n.contains("datasheet bağlantısı kaynakta yok")));
        let a = crate::provider::analyze(&part).unwrap();
        assert!(a.missing_fields.contains(&"datasheet"));
    }

    #[test]
    fn schema_differences_name_what_was_received() {
        // the datasheet field has another name: not guessed, but the note says what came
        let body = syn_json().replace("\"link\"", "\"sheet\"");
        let part = EasyedaProvider::parse_component("C42", body.as_bytes(), "u").unwrap();
        assert!(part.datasheet_url.is_none());
        let n = part
            .notes
            .iter()
            .find(|n| n.contains("datasheet bağlantısı kaynakta yok"))
            .unwrap();
        assert!(
            n.contains("/dataStr/head/c_para/sheet=https://example.org"),
            "{n}"
        );
        // neither symbol nor footprint where expected: both reasons are in the error
        let e = EasyedaProvider::parse_component(
            "C42",
            br#"{"success":true,"result":{"title":"SYN","canvas":1,"packageDetail":{"other":2}}}"#,
            "u",
        )
        .unwrap_err();
        assert!(matches!(e, PartsError::Upstream(_)));
        assert!(
            e.message().contains("canvas") && e.message().contains("other"),
            "{e}"
        );
    }
}
