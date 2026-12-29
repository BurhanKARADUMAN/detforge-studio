//! `POST /api/parts/search`, `/preview`, `/install` (PC.1/PC.2), `/api/parts/terms` (PC.2) and
//! `/api/parts/model` (PE.8, the 3D model stored with a local part).
//!
//! Network access happens only inside these calls (user-triggered), through the safe curl
//! layer of `df-parts`; every provider has its own fixed host list. The local library
//! (`library/user_parts/`) works offline. The `easyeda` provider is off until the user records
//! the acceptance of the EasyEDA terms (`/api/parts/terms`, stored in the user profile).
//!
//! PC.4: `nexar`, `digikey` and `mouser` (search and parameters only) exist while the user has
//! configured their key; `/terms` lists them by name. Provider `elle` builds a part from the
//! request's own `spec` (datasheet values typed by the user), without any network access.

use df_parts::consent::ConsentStore;
use df_parts::easyeda::EasyedaProvider;
use df_parts::jlcsearch::JlcSearchProvider;
use df_parts::keyed::{ApiClient, KeyedProvider, Keys};
use df_parts::kicad::KicadProvider;
use df_parts::local::LocalLibrary;
use df_parts::manual;
use df_parts::net::{Fetcher, SafeFetcher, EASYEDA_HOSTS, JLCSEARCH_HOSTS};
use df_parts::sample::SampleProvider;
use df_parts::{
    analyze, preview_json, ComponentProvider, FetchedPart, Kind, PartsError, SearchOutcome,
    SearchQuery,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

type ApiErr = (u16, String);

pub const MAX_REQUEST_BYTES: usize = 64 * 1024;
const MAX_BUDGET_S: u64 = 900;

/// Everything a request needs besides the body: one fetcher per provider (each with its own
/// host allow-list) and the consent store (`None` = no user-profile location, easyeda stays off).
pub struct Ctx {
    pub kicad: Arc<dyn Fetcher>,
    pub jlc: Arc<dyn Fetcher>,
    pub easyeda: Arc<dyn Fetcher>,
    pub consent: Option<ConsentStore>,
    /// Folder of the offline sample provider (`ornek`); `None` = the provider does not exist.
    pub sample: Option<PathBuf>,
    /// Configured API keys (never written to an answer) and their client.
    pub keys: Keys,
    pub api: Arc<ApiClient>,
}

impl Ctx {
    fn live() -> Self {
        static K: OnceLock<Arc<SafeFetcher>> = OnceLock::new();
        static J: OnceLock<Arc<SafeFetcher>> = OnceLock::new();
        static E: OnceLock<Arc<SafeFetcher>> = OnceLock::new();
        static A: OnceLock<Arc<ApiClient>> = OnceLock::new();
        Self {
            kicad: K.get_or_init(|| Arc::new(SafeFetcher::curl())).clone(),
            jlc: J
                .get_or_init(|| Arc::new(SafeFetcher::curl_for(JLCSEARCH_HOSTS)))
                .clone(),
            easyeda: E
                .get_or_init(|| Arc::new(SafeFetcher::curl_for(EASYEDA_HOSTS)))
                .clone(),
            consent: ConsentStore::from_env(),
            sample: df_parts::sample::dir_from_env(),
            keys: Keys::from_env(),
            api: A.get_or_init(|| Arc::new(ApiClient::curl())).clone(),
        }
    }

    /// One fetcher for all providers (tests with canned transports); consent from the user profile.
    pub fn single(f: Arc<dyn Fetcher>) -> Self {
        Self {
            kicad: f.clone(),
            jlc: f.clone(),
            easyeda: f,
            consent: ConsentStore::from_env(),
            sample: df_parts::sample::dir_from_env(),
            keys: Keys::default(),
            api: Arc::new(ApiClient::curl()),
        }
    }
}

fn lib_root(root: &Path) -> std::path::PathBuf {
    root.join("library").join("user_parts")
}

fn perr(e: PartsError) -> ApiErr {
    (e.status(), e.message().to_string())
}

fn parse_body(body: &str) -> Result<Value, ApiErr> {
    if body.len() > MAX_REQUEST_BYTES {
        return Err((
            400,
            format!("istek {MAX_REQUEST_BYTES} bayt sınırını aşıyor"),
        ));
    }
    let v: Value = serde_json::from_str(body).map_err(|e| (400, format!("geçersiz JSON: {e}")))?;
    if !v.is_object() {
        return Err((400, "gövde bir JSON nesnesi olmalı".into()));
    }
    Ok(v)
}

fn str_field<'a>(v: &'a Value, k: &str) -> Result<Option<&'a str>, ApiErr> {
    match &v[k] {
        Value::Null => Ok(None),
        Value::String(s) => Ok(Some(s)),
        _ => Err((400, format!("'{k}' metin olmalı"))),
    }
}

fn bool_field(v: &Value, k: &str) -> Result<bool, ApiErr> {
    match &v[k] {
        Value::Null => Ok(false),
        Value::Bool(b) => Ok(*b),
        _ => Err((400, format!("'{k}' true/false olmalı"))),
    }
}

fn provider_for(
    name: &str,
    lib: &LocalLibrary,
    ctx: &Ctx,
    root: &Path,
    with_model: bool,
) -> Result<Box<dyn ComponentProvider>, ApiErr> {
    if let ("ornek", Some(dir)) = (name, &ctx.sample) {
        return Ok(Box::new(SampleProvider::new(dir)));
    }
    if let Some(spec) = df_parts::keyed::spec(name) {
        let p = KeyedProvider::new(spec, &ctx.keys, ctx.api.clone()).map_err(perr)?;
        return Ok(Box::new(p));
    }
    match name {
        "local" => Ok(Box::new(lib.clone())),
        "kicad" => Ok(Box::new(KicadProvider::new(
            ctx.kicad.clone(),
            root.join("_cache"),
        ))),
        "jlcsearch" => Ok(Box::new(JlcSearchProvider::new(ctx.jlc.clone()))),
        "easyeda" => {
            let consent = ctx.consent.clone().ok_or_else(|| {
                (
                    403,
                    format!(
                        "{}: kullanıcı profili ayar konumu bulunamadı, onay kaydedilemez",
                        df_parts::consent::REQUIRED_PREFIX
                    ),
                )
            })?;
            Ok(Box::new(
                EasyedaProvider::new(ctx.easyeda.clone(), consent).with_model(with_model),
            ))
        }
        o => Err((
            400,
            format!("desteklenmeyen sağlayıcı: {o} (local, kicad, jlcsearch, easyeda, nexar, digikey, mouser)"),
        )),
    }
}

fn outcome_json(o: &SearchOutcome) -> Value {
    json!({"hits": o.hits, "notes": o.notes, "index": o.index})
}

pub fn search_ctx(body: &str, root: &Path, ctx: &Ctx) -> Result<Value, ApiErr> {
    let v = parse_body(body)?;
    let text = str_field(&v, "query")?.unwrap_or("");
    let provider = str_field(&v, "provider")?.unwrap_or("local");
    let mut q = SearchQuery::new(text);
    q.kind = Kind::parse(str_field(&v, "kind")?.unwrap_or("")).map_err(perr)?;
    if let Some(l) = v["limit"].as_u64() {
        q.limit = (l as usize).clamp(1, 100);
    }
    if let Some(b) = v["budget_s"].as_u64() {
        q.budget = Duration::from_secs(b.min(MAX_BUDGET_S));
    }
    q.refresh = bool_field(&v, "refresh")?;
    q.symbol_lib = str_field(&v, "symbol_lib")?.map(str::to_string);
    let lib = LocalLibrary::new(lib_root(root));
    let names: Vec<&str> = match provider {
        "all" => vec!["local", "kicad"],
        p => vec![p],
    };
    let mut hits: Vec<Value> = Vec::new();
    let mut notes: Vec<Value> = Vec::new();
    let mut errors: Vec<Value> = Vec::new();
    let mut index = Value::Null;
    for n in &names {
        let p = provider_for(n, &lib, ctx, &lib_root(root), false)?;
        match p.search(&q) {
            Ok(o) => {
                let j = outcome_json(&o);
                hits.extend(j["hits"].as_array().cloned().unwrap_or_default());
                notes.extend(j["notes"].as_array().cloned().unwrap_or_default());
                if !j["index"].is_null() {
                    index = j["index"].clone();
                }
            }
            Err(e) if names.len() > 1 => {
                errors.push(json!({"provider": n, "status": e.status(), "message": e.message()}))
            }
            Err(e) => return Err(perr(e)),
        }
    }
    Ok(
        json!({"provider": provider, "hits": hits, "notes": notes, "index": index, "errors": errors}),
    )
}

fn fetch_part(
    v: &Value,
    root: &Path,
    ctx: &Ctx,
    with_model: bool,
) -> Result<(String, FetchedPart), ApiErr> {
    let provider = str_field(v, "provider")?.unwrap_or("local").to_string();
    if provider == manual::PROVIDER {
        let part = manual::build(&v["spec"]).map_err(perr)?;
        return Ok((provider, part));
    }
    let id = str_field(v, "id")?.ok_or((400, "'id' gerekli".to_string()))?;
    let lib = LocalLibrary::new(lib_root(root));
    let p = provider_for(&provider, &lib, ctx, &lib_root(root), with_model)?;
    let part = p.fetch(id).map_err(perr)?;
    Ok((provider, part))
}

pub fn preview_ctx(body: &str, root: &Path, ctx: &Ctx) -> Result<Value, ApiErr> {
    let v = parse_body(body)?;
    let (_, part) = fetch_part(&v, root, ctx, false)?;
    let a = analyze(&part).map_err(perr)?;
    Ok(preview_json(&part, &a))
}

pub fn install_ctx(body: &str, root: &Path, ctx: &Ctx) -> Result<Value, ApiErr> {
    let v = parse_body(body)?;
    let accept = bool_field(&v, "accept_mismatch")?;
    match str_field(&v, "provider")?.unwrap_or("local") {
        "local" => return Err((400, "parça zaten yerel kütüphanede".into())),
        "jlcsearch" => {
            return Err((
                400,
                "JLCSearch yalnız arama sonucu verir (sembol/kılıf yok); eklemek için aynı C numarasıyla easyeda sağlayıcısını kullanın".into(),
            ))
        }
        _ => {}
    }
    let (_, part) = fetch_part(&v, root, ctx, true)?;
    let a = analyze(&part).map_err(perr)?;
    let lib = LocalLibrary::new(lib_root(root));
    if part.provider == manual::PROVIDER && !bool_field(&v, "overwrite")? {
        // the user chose the name: do not silently replace an earlier hand-made part
        let id = manual::local_id(&part);
        if lib_root(root).join(&id).exists() {
            return Err((
                409,
                format!(
                    "elle_zaten_var: yerel kütüphanede aynı adlı elle girilmiş parça var ({id})"
                ),
            ));
        }
    }
    let inst = lib
        .install(&part, &a.consistency, accept)
        .map_err(|e| match e {
            PartsError::Conflict(m) => {
                let detail: Vec<String> = a
                    .consistency
                    .issues
                    .iter()
                    .filter(|i| i.severity == "hata")
                    .map(|i| i.message.clone())
                    .collect();
                (409, format!("{m}: {}", detail.join(" | ")))
            }
            o => perr(o),
        })?;
    let mut out = preview_json(&part, &a);
    out["installed"] = json!({
        "local_id": format!("{}/{}", inst.provider, inst.dir_id),
        "relative_path": format!("library/user_parts/{}/{}", inst.provider, inst.dir_id),
        "files": inst.files.iter().map(|(f, h)| json!({"file": f, "sha256": h})).collect::<Vec<_>>(),
        "mismatch_accepted": !a.consistency.ok && accept,
    });
    Ok(out)
}

/// `{"action":"status"|"accept"|"revoke"}` (default `status`): EasyEDA terms notice and the
/// consent record. Only an explicit `accept` records anything; the file is in the user profile.
pub fn terms_ctx(body: &str, ctx: &Ctx) -> Result<Value, ApiErr> {
    let v = parse_body(body)?;
    let action = str_field(&v, "action")?.unwrap_or("status");
    let Some(store) = &ctx.consent else {
        return Ok(json!({
            "available": false,
            "message": "kullanıcı profili ayar konumu bulunamadı: easyeda sağlayıcısı kapalı kalır",
            "terms_tr": df_parts::consent::TERMS_TR,
            "terms_en": df_parts::consent::TERMS_EN,
            "accepted": false,
            "sample_provider": ctx.sample.is_some(),
            "keyed_providers": ctx.keys.status_json(),
        }));
    };
    let st = match action {
        "status" => store.status(),
        "accept" => store.accept().map_err(perr)?,
        "revoke" => store.revoke().map_err(perr)?,
        o => {
            return Err((
                400,
                format!("bilinmeyen eylem: {o} (status, accept, revoke)"),
            ))
        }
    };
    let mut out = serde_json::to_value(&st).unwrap();
    out["available"] = json!(true);
    out["sample_provider"] = json!(ctx.sample.is_some());
    out["keyed_providers"] = ctx.keys.status_json();
    out["settings_location"] = json!("kullanıcı profili (depoda değil)");
    Ok(out)
}

/// `{"id":"<provider>/<dir_id>"}`: the 3D model stored with a local part, as OBJ text, with the
/// placement data of its source. Reads only the local library, never the network.
pub fn handle_model(body: &str, root: &Path) -> Result<Value, ApiErr> {
    let v = parse_body(body)?;
    let id = str_field(&v, "id")?.ok_or((400, "'id' gerekli".to_string()))?;
    let part = LocalLibrary::new(lib_root(root)).load(id).map_err(perr)?;
    let model = part.model3d.filter(|m| m.format == "obj");
    let Some((m, bytes)) = model.and_then(|mut m| m.bytes.take().map(|b| (m, b))) else {
        return Err((404, format!("bu parçanın indirilmiş OBJ modeli yok: {id}")));
    };
    let notes: Vec<&String> = part
        .notes
        .iter()
        .filter(|n| n.starts_with("model."))
        .collect();
    Ok(json!({
        "id": id,
        "provider": part.provider,
        "format": m.format,
        "license": part.license,
        "placement": m.placement,
        "notes": notes,
        "obj": String::from_utf8_lossy(&bytes),
    }))
}

pub fn search_with(body: &str, root: &Path, fetcher: Arc<dyn Fetcher>) -> Result<Value, ApiErr> {
    search_ctx(body, root, &Ctx::single(fetcher))
}
pub fn preview_with(body: &str, root: &Path, fetcher: Arc<dyn Fetcher>) -> Result<Value, ApiErr> {
    preview_ctx(body, root, &Ctx::single(fetcher))
}
pub fn install_with(body: &str, root: &Path, fetcher: Arc<dyn Fetcher>) -> Result<Value, ApiErr> {
    install_ctx(body, root, &Ctx::single(fetcher))
}

pub fn handle_search(body: &str, root: &Path) -> Result<Value, ApiErr> {
    search_ctx(body, root, &Ctx::live())
}
pub fn handle_preview(body: &str, root: &Path) -> Result<Value, ApiErr> {
    preview_ctx(body, root, &Ctx::live())
}
pub fn handle_install(body: &str, root: &Path) -> Result<Value, ApiErr> {
    install_ctx(body, root, &Ctx::live())
}
pub fn handle_terms(body: &str) -> Result<Value, ApiErr> {
    terms_ctx(body, &Ctx::live())
}

#[cfg(test)]
mod tests {
    use super::*;
    use df_parts::net::{HttpsUrl, NetPolicy, RawResponse, SafeFetcher, Transport};
    use std::collections::HashMap;

    struct Canned(HashMap<String, Vec<u8>>);
    impl Transport for Canned {
        fn request(&self, u: &HttpsUrl, _: &NetPolicy) -> df_parts::Result<RawResponse> {
            match self.0.get(&u.url) {
                Some(b) => Ok(RawResponse {
                    status: 200,
                    location: None,
                    body: b.clone(),
                }),
                None => Ok(RawResponse {
                    status: 404,
                    location: None,
                    body: vec![],
                }),
            }
        }
    }

    // Hand-written synthetic 5-pad footprint and 5-pin symbol (not KiCad data).
    const FP: &str = "(footprint \"SYN5\" (layer \"F.Cu\") (descr \"synthetic\")\n\
      (pad \"1\" smd rect (at -1 0.9) (size 0.6 1) (layers \"F.Cu\"))\n\
      (pad \"2\" smd rect (at 0 0.9) (size 0.6 1) (layers \"F.Cu\"))\n\
      (pad \"3\" smd rect (at 1 0.9) (size 0.6 1) (layers \"F.Cu\"))\n\
      (pad \"4\" smd rect (at 1 -0.9) (size 0.6 1) (layers \"F.Cu\"))\n\
      (pad \"5\" smd rect (at -1 -0.9) (size 0.6 1) (layers \"F.Cu\"))\n\
      (fp_rect (start -1.8 -1.5) (end 1.8 1.5) (layer \"F.CrtYd\")))";

    fn sym(pins: usize) -> String {
        let mut s = String::from("(kicad_symbol_lib (version 20231120)\n (symbol \"SYN\" (property \"Footprint\" \"\" (at 0 0 0))\n  (symbol \"SYN_1_1\"\n");
        for i in 1..=pins {
            s.push_str(&format!(
                "   (pin passive line (at 0 0 0) (length 1) (name \"P{i}\") (number \"{i}\"))\n"
            ));
        }
        s.push_str("  )))\n");
        s
    }

    fn fetcher(pins: usize) -> Arc<dyn Fetcher> {
        let mut m = HashMap::new();
        m.insert(
            "https://gitlab.com/kicad/libraries/kicad-footprints/-/raw/master/Syn.pretty/SYN5.kicad_mod".to_string(),
            FP.as_bytes().to_vec(),
        );
        m.insert(
            "https://gitlab.com/kicad/libraries/kicad-symbols/-/raw/master/Syn.kicad_sym"
                .to_string(),
            sym(pins).into_bytes(),
        );
        Arc::new(SafeFetcher::new(
            NetPolicy {
                min_interval: Duration::ZERO,
                ..NetPolicy::default()
            },
            Box::new(Canned(m)),
        ))
    }

    fn tmp(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("df_parts_api_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn preview_install_and_offline_reopen() {
        let root = tmp("flow");
        let body = r#"{"provider":"kicad","id":"Syn:SYN|Syn:SYN5"}"#;
        let pv = preview_with(body, &root, fetcher(5)).unwrap();
        assert_eq!(pv["consistency"]["ok"], true);
        assert_eq!(pv["footprint"]["pads"].as_array().unwrap().len(), 5);
        assert!(pv["footprint"]["svg"].as_str().unwrap().starts_with("<svg"));
        assert!(!root.join("library").exists(), "önizleme diske yazmamalı");

        let inst = install_with(body, &root, fetcher(5)).unwrap();
        let local_id = inst["installed"]["local_id"].as_str().unwrap().to_string();
        assert!(!inst["installed"]["relative_path"]
            .as_str()
            .unwrap()
            .contains(':'));

        // offline: a fetcher that fails on everything; local library still opens
        struct Dead;
        impl Fetcher for Dead {
            fn get(&self, _: &str) -> df_parts::Result<Arc<Vec<u8>>> {
                Err(PartsError::Offline("ağ yok".into()))
            }
        }
        let reopen = format!(r#"{{"provider":"local","id":"{local_id}"}}"#);
        let pv2 = preview_with(&reopen, &root, Arc::new(Dead)).unwrap();
        assert_eq!(pv2["consistency"]["ok"], true);
        assert_eq!(pv2["footprint"]["pads"].as_array().unwrap().len(), 5);
        let s = search_with(r#"{"query":"syn5"}"#, &root, Arc::new(Dead)).unwrap();
        assert_eq!(s["hits"].as_array().unwrap().len(), 1);
        // network provider offline => clear 503, local untouched
        let e =
            search_with(r#"{"provider":"kicad","query":"x"}"#, &root, Arc::new(Dead)).unwrap_err();
        assert_eq!(e.0, 503);
        assert!(e.1.contains("ağ yok"));
    }

    #[test]
    fn mismatch_blocks_install_until_accepted() {
        let root = tmp("mismatch");
        let body = r#"{"provider":"kicad","id":"Syn:SYN|Syn:SYN5"}"#;
        let (code, msg) = install_with(body, &root, fetcher(3)).unwrap_err();
        assert_eq!(code, 409);
        assert!(msg.contains("4") && msg.contains("5"), "{msg}");
        assert!(!root
            .join("library")
            .join("user_parts")
            .join("kicad")
            .exists());
        let ok = install_with(
            r#"{"provider":"kicad","id":"Syn:SYN|Syn:SYN5","accept_mismatch":true}"#,
            &root,
            fetcher(3),
        )
        .unwrap();
        assert_eq!(ok["installed"]["mismatch_accepted"], true);
    }

    fn syn_easyeda() -> Vec<u8> {
        json!({"success": true, "result": {
          "title": "SYN-CMP", "description": "synthetic",
          "dataStr": {"head": {"x": "400", "y": "300", "c_para": {"pre": "U?", "package": "SYN-PKG",
              "Manufacturer Part": "SYN-1", "link": "https://example.org/syn.pdf"}},
            "shape": [
              "P~show~1~1~370~295~180~p1~0^^370~295^^M 370 295 h 20~#000^^1~0~0~0~A~end^^1~0~0~0~1~start",
              "P~show~2~2~430~295~0~p2~0^^430~295^^M 430 295 h -20~#000^^1~0~0~0~B~start^^1~0~0~0~2~end"]},
          "packageDetail": {"title": "SYN-PKG", "dataStr": {"head": {"x": "4000", "y": "3000"},
            "shape": [
              "PAD~RECT~3990~3000~10~6~1~~1~0~~0~a~0~~Y~0",
              "PAD~RECT~4010~3000~10~6~1~~2~0~~0~b~0~~Y~0",
              "SVGNODE~{\"attrs\":{\"c_etype\":\"3dModel\",\"uuid\":\"u1u2u3u4\"}}"]}}}})
        .to_string()
        .into_bytes()
    }

    fn easyeda_ctx(tag: &str) -> Ctx {
        let mut m = HashMap::new();
        m.insert(
            "https://easyeda.com/api/products/C42/components?version=6.4.19.5".to_string(),
            syn_easyeda(),
        );
        m.insert(
            "https://modules.easyeda.com/3dmodel/u1u2u3u4".to_string(),
            b"# synthetic obj\n".to_vec(),
        );
        m.insert(
            "https://jlcsearch.tscircuit.com/api/search?q=syn&limit=25".to_string(),
            br#"{"components":[{"lcsc":42,"mfr":"SYN-1","package":"SYN-PKG","stock":7,"price":0.1,"description":"d"}]}"#.to_vec(),
        );
        let f: Arc<dyn Fetcher> = Arc::new(SafeFetcher::new(
            NetPolicy {
                allowed_hosts: [
                    "easyeda.com",
                    "modules.easyeda.com",
                    "jlcsearch.tscircuit.com",
                ]
                .iter()
                .map(|s| s.to_string())
                .collect(),
                min_interval: Duration::ZERO,
                ..NetPolicy::default()
            },
            Box::new(Canned(m)),
        ));
        let mut c = Ctx::single(f);
        c.consent = Some(df_parts::consent::ConsentStore::new(
            tmp(tag).join("settings").join("s.json"),
        ));
        c
    }

    #[test]
    fn easyeda_is_off_until_accepted_and_terms_flow_works() {
        let root = tmp("ee_off");
        let ctx = easyeda_ctx("ee_off_c");
        let body = r#"{"provider":"easyeda","id":"C42"}"#;
        let e = preview_ctx(body, &root, &ctx).unwrap_err();
        assert_eq!(e.0, 403);
        assert!(e.1.starts_with("easyeda_onay_gerekli"), "{}", e.1);
        assert_eq!(install_ctx(body, &root, &ctx).unwrap_err().0, 403);
        // status shows the notice and does not record anything
        let st = terms_ctx("{}", &ctx).unwrap();
        assert_eq!(st["accepted"], false);
        assert!(st["terms_tr"].as_str().unwrap().contains("ticari olmayan"));
        assert!(!ctx.consent.as_ref().unwrap().path().exists());
        assert_eq!(terms_ctx(r#"{"action":"bogus"}"#, &ctx).unwrap_err().0, 400);
        assert_eq!(terms_ctx(r#"{"action":5}"#, &ctx).unwrap_err().0, 400);
        assert_eq!(
            terms_ctx(
                "{}",
                &Ctx {
                    consent: None,
                    ..easyeda_ctx("ee_off_n")
                }
            )
            .unwrap()["available"],
            false
        );
        // explicit accept turns it on; revoke turns it off again
        assert_eq!(
            terms_ctx(r#"{"action":"accept"}"#, &ctx).unwrap()["accepted"],
            true
        );
        let pv = preview_ctx(body, &root, &ctx).unwrap();
        assert_eq!(pv["consistency"]["pad_count"], 2);
        assert_eq!(pv["datasheet_url"], "https://example.org/syn.pdf");
        assert_eq!(pv["model3d"]["downloaded_bytes"], Value::Null);
        assert!(!root.join("library").exists(), "önizleme diske yazmaz");
        assert_eq!(
            terms_ctx(r#"{"action":"revoke"}"#, &ctx).unwrap()["accepted"],
            false
        );
        assert_eq!(preview_ctx(body, &root, &ctx).unwrap_err().0, 403);
    }

    #[test]
    fn easyeda_install_stays_in_library_root_and_keeps_model_and_meta() {
        let root = tmp("ee_install");
        let ctx = easyeda_ctx("ee_install_c");
        terms_ctx(r#"{"action":"accept"}"#, &ctx).unwrap();
        let body = r#"{"provider":"easyeda","id":"C42"}"#;
        // no courtyard in the source: install needs the explicit acceptance
        let (code, msg) = install_ctx(body, &root, &ctx).unwrap_err();
        assert_eq!(code, 409, "{msg}");
        assert!(msg.contains("CrtYd"), "{msg}");
        let ok = install_ctx(
            r#"{"provider":"easyeda","id":"C42","accept_mismatch":true}"#,
            &root,
            &ctx,
        )
        .unwrap();
        assert_eq!(ok["installed"]["mismatch_accepted"], true);
        let rel = ok["installed"]["relative_path"].as_str().unwrap();
        assert!(rel.starts_with("library/user_parts/easyeda/"), "{rel}");
        let dir = root.join(rel);
        assert!(dir.join("model.obj").is_file() && dir.join("footprint.kicad_mod").is_file());
        assert!(dir.join("symbol.kicad_sym").is_file() && dir.join("KAYNAK.json").is_file());
        // everything written is under library/user_parts
        let mut stack = vec![root.clone()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    assert!(
                        p.starts_with(root.join("library").join("user_parts")),
                        "{p:?}"
                    );
                }
            }
        }
        // offline reopen keeps datasheet, 3D file and metadata; the sha256 of model.obj is checked
        struct Dead;
        impl Fetcher for Dead {
            fn get(&self, _: &str) -> df_parts::Result<Arc<Vec<u8>>> {
                Err(PartsError::Offline("ağ yok".into()))
            }
        }
        let local_id = ok["installed"]["local_id"].as_str().unwrap();
        let re = preview_with(
            &format!(r#"{{"provider":"local","id":"{local_id}"}}"#),
            &root,
            Arc::new(Dead),
        )
        .unwrap();
        assert_eq!(re["datasheet_url"], "https://example.org/syn.pdf");
        assert_eq!(re["model3d"]["downloaded_bytes"], 16);
        assert_eq!(re["meta"]["mpn"], "SYN-1");
        assert_eq!(
            re["notes"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|n| n.as_str().unwrap().contains("sha256"))
                .count(),
            0
        );
        // tampering with the stored model is reported
        std::fs::write(dir.join("model.obj"), "x").unwrap();
        let t = preview_with(
            &format!(r#"{{"provider":"local","id":"{local_id}"}}"#),
            &root,
            Arc::new(Dead),
        )
        .unwrap();
        assert!(t["notes"].to_string().contains("model.obj"));
    }

    #[test]
    fn jlcsearch_searches_but_cannot_be_installed() {
        let root = tmp("jlc");
        let ctx = easyeda_ctx("jlc_c");
        let r = search_ctx(r#"{"provider":"jlcsearch","query":"syn"}"#, &root, &ctx).unwrap();
        let h = &r["hits"][0];
        assert_eq!(h["id"], "C42");
        assert_eq!(h["extra"]["mpn"], "SYN-1");
        assert_eq!(h["extra"]["stock"], 7);
        assert_eq!(h["extra"]["manufacturer"], Value::Null);
        assert_eq!(
            install_ctx(r#"{"provider":"jlcsearch","id":"C42"}"#, &root, &ctx)
                .unwrap_err()
                .0,
            400
        );
    }

    #[test]
    fn sample_provider_exists_only_when_configured_and_installs() {
        let root = tmp("sample");
        let search = r#"{"provider":"ornek","query":"syn"}"#;
        let mut ctx = easyeda_ctx("sample_c");
        ctx.sample = None;
        assert_eq!(search_ctx(search, &root, &ctx).unwrap_err().0, 400);
        assert_eq!(terms_ctx("{}", &ctx).unwrap()["sample_provider"], false);
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/parts_ornek_sentetik");
        ctx.sample = Some(dir);
        assert_eq!(terms_ctx("{}", &ctx).unwrap()["sample_provider"], true);
        assert!(!search_ctx(search, &root, &ctx).unwrap()["hits"]
            .as_array()
            .unwrap()
            .is_empty());
        let limited = r#"{"provider":"ornek","query":"test-hiz-siniri"}"#;
        assert_eq!(search_ctx(limited, &root, &ctx).unwrap_err().0, 429);
        let body = r#"{"provider":"ornek","id":"syn-opamp5"}"#;
        let pv = preview_ctx(body, &root, &ctx).unwrap();
        assert_eq!(
            pv["symbol"]["graphics"]["pins"].as_array().unwrap().len(),
            5
        );
        let layers = pv["footprint"]["graphics"]["items"].to_string();
        assert!(layers.contains("F.SilkS") && layers.contains("F.CrtYd"));
        let ins = install_ctx(body, &root, &ctx).unwrap();
        assert_eq!(ins["installed"]["local_id"], "ornek/syn-opamp5");
        let local = search_ctx(r#"{"provider":"local","query":"syn"}"#, &root, &ctx).unwrap();
        assert_eq!(local["hits"][0]["category"], "Amplifier");
    }

    #[test]
    fn keyed_providers_need_a_key_and_never_leak_it() {
        use df_parts::keyed::testing::{assert_clean, client, keys, Mode};
        let root = tmp("keyed");
        let mut ctx = easyeda_ctx("keyed_c");
        let ids = ["nexar", "digikey", "mouser"];
        for id in ids {
            let body = format!(r#"{{"provider":"{id}","query":"syn"}}"#);
            let e = search_ctx(&body, &root, &ctx).unwrap_err();
            assert_eq!(e.0, 403);
            assert!(e.1.starts_with("api_anahtari_gerekli"), "{}", e.1);
        }
        let st = terms_ctx("{}", &ctx).unwrap();
        assert_eq!(st["keyed_providers"][0]["enabled"], false);

        ctx.keys = keys();
        ctx.api = client(Mode::Echo);
        let st = terms_ctx("{}", &ctx).unwrap();
        assert_eq!(st["keyed_providers"][2]["enabled"], true);
        assert_clean(&st.to_string());
        for id in ids {
            let body = format!(r#"{{"provider":"{id}","query":"syn","id":"SYN-1"}}"#);
            ctx.api = client(Mode::Echo);
            let r = search_ctx(&body, &root, &ctx).unwrap();
            assert_eq!(r["hits"][0]["extra"]["mpn"], "SYN-1");
            assert_clean(&r.to_string());
            for f in [preview_ctx, install_ctx] {
                let e = f(&body, &root, &ctx).unwrap_err();
                assert_eq!(e.0, 400);
                assert_clean(&e.1);
            }
            for m in [
                Mode::TransportError,
                Mode::LateError,
                Mode::Status(403),
                Mode::BadShape,
            ] {
                ctx.api = client(m);
                assert_clean(&search_ctx(&body, &root, &ctx).unwrap_err().1);
            }
        }
        assert!(!root.join("library").exists(), "arama diske yazmaz");
    }

    #[test]
    fn manual_part_previews_installs_and_is_not_overwritten_silently() {
        let root = tmp("manual");
        let ctx = easyeda_ctx("manual_c");
        let body = |overwrite: bool| {
            json!({"provider": "elle", "overwrite": overwrite, "spec": {"name": "SYN-R",
                "pins": [{"number": "1"}, {"number": "2"}],
                "package": {"kind": "chip", "span": {"min": 1.9, "max": 2.1},
                    "lead_length": {"min": 0.3, "max": 0.6}, "lead_width": {"min": 1.2, "max": 1.3}}}})
            .to_string()
        };
        let pv = preview_ctx(&body(false), &root, &ctx).unwrap();
        assert_eq!(pv["consistency"]["ok"], true);
        assert_eq!(pv["meta"]["verification"], "elle doğrulanmalı");
        assert!(!root.join("library").exists(), "önizleme diske yazmamalı");
        let ins = install_ctx(&body(false), &root, &ctx).unwrap();
        assert_eq!(ins["installed"]["local_id"], "elle/SYN-R");
        let e = install_ctx(&body(false), &root, &ctx).unwrap_err();
        assert!(e.0 == 409 && e.1.starts_with("elle_zaten_var"), "{e:?}");
        assert!(install_ctx(&body(true), &root, &ctx).is_ok());
        // the label survives in the library
        let re = r#"{"provider":"local","id":"elle/SYN-R"}"#;
        let back = preview_ctx(re, &root, &ctx).unwrap();
        assert_eq!(back["meta"]["verification"], "elle doğrulanmalı");
        assert_eq!(back["notes"].as_array().unwrap().len(), 0);
        for bad in [r#"{"provider":"elle"}"#, r#"{"provider":"elle","spec":7}"#] {
            assert_eq!(preview_ctx(bad, &root, &ctx).unwrap_err().0, 400);
        }
    }

    #[test]
    fn model_route_reads_only_stored_obj_files() {
        let root = tmp("model");
        let mut ctx = easyeda_ctx("model_c");
        ctx.sample =
            Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/parts_ornek_sentetik"));
        for id in ["syn-opamp5", "syn-r"] {
            let body = json!({"provider": "ornek", "id": id}).to_string();
            install_ctx(&body, &root, &ctx).unwrap();
        }
        let get = |id: &str| handle_model(&json!({ "id": id }).to_string(), &root);
        let m = get("ornek/syn-opamp5").unwrap();
        assert!(m["obj"].as_str().unwrap().contains("v -0.8 -1.5 0"));
        assert_eq!(m["notes"], json!([]));
        assert_eq!(get("ornek/syn-r").unwrap_err().0, 404, "no model stored");
        assert_eq!(get("ornek/none").unwrap_err().0, 404);
        for bad in ["../../x", "ornek/../syn-opamp5", "x", "C:/x"] {
            assert_eq!(get(bad).unwrap_err().0, 400, "{bad}");
        }
        assert_eq!(handle_model("{}", &root).unwrap_err().0, 400);
        // a file changed after the download is returned together with the note that says so
        let file = lib_root(&root).join("ornek/syn-opamp5/model.obj");
        std::fs::write(file, "v 0 0 0\n").unwrap();
        let t = get("ornek/syn-opamp5").unwrap();
        assert!(t["notes"].to_string().contains("sha256"), "{t}");
    }

    #[test]
    fn bad_requests_are_rejected() {
        let root = tmp("bad");
        let f = || fetcher(5);
        assert_eq!(search_with("not json", &root, f()).unwrap_err().0, 400);
        assert_eq!(search_with("[]", &root, f()).unwrap_err().0, 400);
        assert_eq!(
            search_with(r#"{"provider":"nonexistent","query":"x"}"#, &root, f())
                .unwrap_err()
                .0,
            400
        );
        assert_eq!(
            search_with(r#"{"query":5}"#, &root, f()).unwrap_err().0,
            400
        );
        let big = format!(r#"{{"query":"{}"}}"#, "a".repeat(MAX_REQUEST_BYTES));
        assert_eq!(search_with(&big, &root, f()).unwrap_err().0, 400);
        assert_eq!(preview_with("{}", &root, f()).unwrap_err().0, 400);
        assert_eq!(
            preview_with(r#"{"provider":"local","id":"../../x"}"#, &root, f())
                .unwrap_err()
                .0,
            400
        );
        assert_eq!(
            preview_with(r#"{"provider":"kicad","id":"|A:..%2f..%2fb"}"#, &root, f())
                .unwrap_err()
                .0,
            400
        );
        assert_eq!(
            install_with(r#"{"provider":"local","id":"kicad/x"}"#, &root, f())
                .unwrap_err()
                .0,
            400
        );
        assert_eq!(
            preview_with(r#"{"provider":"kicad","id":"|Syn:NOPE"}"#, &root, f())
                .unwrap_err()
                .0,
            404
        );
    }
}
