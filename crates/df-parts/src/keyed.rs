//! Optional key-based catalogue providers: Mouser, DigiKey, Nexar (Octopart). Search and
//! parameters only: these services give no symbol or footprint, so nothing can be installed.
//!
//! A provider is enabled only when the user configured its key, either in the environment
//! ([`ProviderSpec::env`]) or in the user-profile settings file (`api_keys.<provider>.<field>`,
//! see `consent::default_settings_path`). Keys never enter the repository, a log, an error text
//! or an answer: [`Secret`] prints as `***`, curl gets the request over stdin, and every text
//! that comes back is redacted before it is parsed or reported.
//!
//! The request and response shapes follow the public API descriptions of the three services;
//! they have not been checked against live answers. An unexpected shape is an error naming the
//! received keys, and an absent field stays `null`.

use crate::error::{PartsError, Result};
use crate::net::{
    pct_encode, validate_url, ApiRequest, ApiTransport, CurlTransport, NetPolicy, RawResponse,
    DIGIKEY_HOSTS, MOUSER_HOSTS, NEXAR_HOSTS,
};
use crate::provider::{ComponentProvider, FetchedPart, SearchHit, SearchOutcome, SearchQuery};
use crate::schema_hint::{clip, describe};
use df_core::sha256_bytes;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const MISSING_PREFIX: &str = "api_anahtari_gerekli";
pub const REJECTED_PREFIX: &str = "api_anahtari_reddedildi";
const REDACTED: &str = "***";
const CACHE_TTL: Duration = Duration::from_secs(600);
const CACHE_MAX: usize = 64;
const MAX_QUERY_CHARS: usize = 200;
const MAX_PARAMETERS: usize = 200;

/// A credential. No `Display`/`Serialize`; `Debug` hides the value.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REDACTED)
    }
}

impl Secret {
    /// Printable ASCII without spaces, 8..=8192 characters (shorter values could not be redacted
    /// safely); anything else is `None`.
    pub fn new(s: &str) -> Option<Self> {
        let t = s.trim();
        ((8..=8192).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_graphic()))
            .then(|| Self(t.to_string()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Service {
    Mouser,
    Digikey,
    Nexar,
}

/// Static description of a key-based provider.
pub struct ProviderSpec {
    pub service: Service,
    pub id: &'static str,
    /// Settings-file field names, in the order of `env`.
    pub fields: &'static [&'static str],
    pub env: &'static [&'static str],
    hosts: &'static [&'static str],
    /// Largest page requested in one search.
    max_limit: usize,
}

pub const PROVIDERS: &[ProviderSpec] = &[
    ProviderSpec {
        service: Service::Nexar,
        id: "nexar",
        fields: &["client_id", "client_secret"],
        env: &["DETFORGE_NEXAR_CLIENT_ID", "DETFORGE_NEXAR_CLIENT_SECRET"],
        hosts: NEXAR_HOSTS,
        // the service counts every returned part against the user's quota
        max_limit: 10,
    },
    ProviderSpec {
        service: Service::Digikey,
        id: "digikey",
        fields: &["client_id", "client_secret"],
        env: &[
            "DETFORGE_DIGIKEY_CLIENT_ID",
            "DETFORGE_DIGIKEY_CLIENT_SECRET",
        ],
        hosts: DIGIKEY_HOSTS,
        max_limit: 50,
    },
    ProviderSpec {
        service: Service::Mouser,
        id: "mouser",
        fields: &["api_key"],
        env: &["DETFORGE_MOUSER_API_KEY"],
        hosts: MOUSER_HOSTS,
        max_limit: 50,
    },
];

pub fn spec(id: &str) -> Option<&'static ProviderSpec> {
    PROVIDERS.iter().find(|p| p.id == id)
}

/// Keys of the configured providers, one `Secret` per field.
#[derive(Debug, Clone, Default)]
pub struct Keys(HashMap<&'static str, Vec<Secret>>);

impl Keys {
    /// `lookup(env_name)` first, then the settings file. A provider with a missing or malformed
    /// field stays disabled.
    pub fn load(lookup: impl Fn(&str) -> Option<String>, settings: Option<&Path>) -> Self {
        let file = settings
            .and_then(|p| std::fs::read(p).ok())
            .filter(|b| b.len() <= 1_000_000)
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .unwrap_or(Value::Null);
        let mut out = HashMap::new();
        for p in PROVIDERS {
            let from_env: Option<Vec<Secret>> = p
                .env
                .iter()
                .map(|k| lookup(k).as_deref().and_then(Secret::new))
                .collect();
            let from_file = || -> Option<Vec<Secret>> {
                p.fields
                    .iter()
                    .map(|k| file["api_keys"][p.id][k].as_str().and_then(Secret::new))
                    .collect()
            };
            if let Some(v) = from_env.or_else(from_file) {
                out.insert(p.id, v);
            }
        }
        Self(out)
    }

    pub fn from_env() -> Self {
        Self::load(
            |k| std::env::var(k).ok(),
            crate::consent::default_settings_path().as_deref(),
        )
    }

    pub fn enabled(&self, id: &str) -> bool {
        self.0.contains_key(id)
    }

    /// `[{id, enabled, env}]`: names only, never a value.
    pub fn status_json(&self) -> Value {
        PROVIDERS
            .iter()
            .map(|p| json!({"id": p.id, "enabled": self.enabled(p.id), "env": p.env}))
            .collect()
    }
}

fn redact(text: &str, secrets: &[Secret]) -> String {
    let mut out = text.to_string();
    for s in secrets {
        out = out.replace(&s.0, REDACTED);
        out = out.replace(&pct_encode(&s.0), REDACTED);
    }
    out
}

/// Redacts every string and object key (after JSON unescaping, so escapes cannot hide a key).
fn redact_value(v: Value, secrets: &[Secret]) -> Value {
    match v {
        Value::String(s) => Value::String(redact(&s, secrets)),
        Value::Array(a) => a.into_iter().map(|x| redact_value(x, secrets)).collect(),
        Value::Object(o) => Value::Object(
            o.into_iter()
                .map(|(k, x)| (redact(&k, secrets), redact_value(x, secrets)))
                .collect::<Map<_, _>>(),
        ),
        o => o,
    }
}

fn redact_error(e: PartsError, secrets: &[Secret]) -> PartsError {
    let m = redact(e.message(), secrets);
    match e {
        PartsError::BadRequest(_) => PartsError::BadRequest(m),
        PartsError::NotFound(_) => PartsError::NotFound(m),
        PartsError::Offline(_) => PartsError::Offline(m),
        PartsError::RateLimited(_) => PartsError::RateLimited(m),
        PartsError::TooLarge(_) => PartsError::TooLarge(m),
        PartsError::Blocked(_) => PartsError::Blocked(m),
        PartsError::Upstream(_) => PartsError::Upstream(m),
        PartsError::Conflict(_) => PartsError::Conflict(m),
        PartsError::Io(_) => PartsError::Io(m),
    }
}

#[derive(Default)]
struct State {
    last_request: Option<Instant>,
    /// Access tokens by credential hash.
    tokens: HashMap<String, (Instant, Secret)>,
    cache: HashMap<String, (Instant, Arc<Value>)>,
}

/// Shared client: transport, request spacing, access tokens and answer cache (memory only).
pub struct ApiClient {
    transport: Box<dyn ApiTransport>,
    min_interval: Duration,
    state: Mutex<State>,
}

impl ApiClient {
    pub fn new(transport: Box<dyn ApiTransport>, min_interval: Duration) -> Self {
        Self {
            transport,
            min_interval,
            state: Mutex::new(State::default()),
        }
    }

    pub fn curl() -> Self {
        Self::new(Box::new(CurlTransport::default()), crate::net::MIN_INTERVAL)
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn throttle(&self) {
        let wait = {
            let mut st = self.state();
            let now = Instant::now();
            let wait = st.last_request.map_or(Duration::ZERO, |t| {
                (t + self.min_interval).saturating_duration_since(now)
            });
            st.last_request = Some(now + wait);
            wait
        };
        std::thread::sleep(wait);
    }
}

pub struct KeyedProvider {
    spec: &'static ProviderSpec,
    keys: Vec<Secret>,
    client: Arc<ApiClient>,
}

fn text_of(v: &Value) -> Option<String> {
    v.as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn link_of(v: &Value) -> Option<String> {
    let s = text_of(v)?;
    Some(if s.starts_with("//") {
        format!("https:{s}")
    } else {
        s
    })
}

fn params<'a>(items: &'a Value, get: impl Fn(&'a Value) -> (&'a Value, &'a Value)) -> Vec<Value> {
    items
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let (n, v) = get(p);
            Some(json!({"name": text_of(n)?, "value": text_of(v)?}))
        })
        .take(MAX_PARAMETERS)
        .collect()
}

fn param_value(list: &[Value], names: &[&str]) -> Option<String> {
    names.iter().find_map(|n| {
        list.iter()
            .find(|p| {
                p["name"]
                    .as_str()
                    .is_some_and(|x| x.eq_ignore_ascii_case(n))
            })
            .and_then(|p| text_of(&p["value"]))
    })
}

/// Fields of one catalogue record as the source gives them.
#[derive(Default)]
struct Record {
    id: Option<String>,
    mpn: Option<String>,
    manufacturer: Option<String>,
    package: Option<String>,
    category: Option<String>,
    description: Option<String>,
    datasheet: Option<String>,
    product_url: Option<String>,
    stock: Option<i64>,
    /// Number or text exactly as reported (`$0.50`).
    price: Value,
    currency: Option<String>,
    price_quantity: Option<i64>,
    lifecycle: Option<String>,
    parameters: Vec<Value>,
}

impl Record {
    fn into_hit(self, provider: &str) -> Option<SearchHit> {
        let id = self.id.or_else(|| self.mpn.clone())?;
        Some(SearchHit {
            provider: provider.into(),
            name: self.mpn.clone().unwrap_or_else(|| id.clone()),
            kind: "part",
            library: self.manufacturer.clone(),
            category: self.category,
            description: self.description,
            footprint: self.package.clone(),
            extra: Some(json!({
                "source_id": id, "mpn": self.mpn, "manufacturer": self.manufacturer,
                "package": self.package, "stock": self.stock, "price": self.price,
                "currency": self.currency, "price_quantity": self.price_quantity,
                "lifecycle": self.lifecycle, "datasheet": self.datasheet,
                "product_url": self.product_url, "parameters": self.parameters,
            })),
            id,
        })
    }
}

fn shape_error(id: &str, want: &str, v: &Value) -> PartsError {
    PartsError::Upstream(format!("{id} yanıtında {want} yok ({})", describe(v)))
}

fn rejected(id: &str) -> PartsError {
    PartsError::Blocked(format!(
        "{REJECTED_PREFIX}: {id} anahtarı kabul etmedi (geçersiz, süresi dolmuş ya da yetkisiz)"
    ))
}

fn mouser_records(v: &Value) -> Result<Vec<Record>> {
    if let Some(e) = v["Errors"].as_array().and_then(|a| a.first()) {
        let about_key = ["PropertyName", "ResourceKey", "Message"].iter().any(|k| {
            let t = e[k].as_str().unwrap_or("").to_ascii_lowercase();
            t.contains("api key") || t.contains("apikey") || t.contains("invalid unique identifier")
        });
        return Err(if about_key {
            rejected("mouser")
        } else {
            PartsError::Upstream(format!(
                "mouser hata bildirdi: {}",
                clip(&e.to_string(), 300)
            ))
        });
    }
    let parts = v["SearchResults"]["Parts"]
        .as_array()
        .ok_or_else(|| shape_error("mouser", "'SearchResults.Parts' dizisi", v))?;
    Ok(parts
        .iter()
        .map(|p| {
            let parameters = params(&p["ProductAttributes"], |a| {
                (&a["AttributeName"], &a["AttributeValue"])
            });
            let tier = &p["PriceBreaks"][0];
            Record {
                id: text_of(&p["MouserPartNumber"]),
                mpn: text_of(&p["ManufacturerPartNumber"]),
                manufacturer: text_of(&p["Manufacturer"]),
                package: param_value(&parameters, &["Package / Case", "Package/Case"]),
                category: text_of(&p["Category"]),
                description: text_of(&p["Description"]),
                datasheet: link_of(&p["DataSheetUrl"]),
                product_url: link_of(&p["ProductDetailUrl"]),
                stock: text_of(&p["AvailabilityInStock"])
                    .and_then(|s| s.replace(',', "").parse().ok()),
                price: tier["Price"].clone(),
                currency: text_of(&tier["Currency"]),
                price_quantity: tier["Quantity"].as_i64(),
                lifecycle: text_of(&p["LifecycleStatus"]),
                parameters,
            }
        })
        .collect())
}

fn digikey_records(v: &Value) -> Result<Vec<Record>> {
    let products = v["Products"]
        .as_array()
        .ok_or_else(|| shape_error("digikey", "'Products' dizisi", v))?;
    Ok(products
        .iter()
        .map(|p| {
            let parameters = params(&p["Parameters"], |a| (&a["ParameterText"], &a["ValueText"]));
            Record {
                id: text_of(&p["ProductVariations"][0]["DigiKeyProductNumber"]),
                mpn: text_of(&p["ManufacturerProductNumber"]),
                manufacturer: text_of(&p["Manufacturer"]["Name"]),
                package: param_value(&parameters, &["Supplier Device Package", "Package / Case"]),
                category: text_of(&p["Category"]["Name"]),
                description: text_of(&p["Description"]["DetailedDescription"])
                    .or_else(|| text_of(&p["Description"]["ProductDescription"])),
                datasheet: link_of(&p["DatasheetUrl"]),
                product_url: link_of(&p["ProductUrl"]),
                stock: p["QuantityAvailable"].as_f64().map(|q| q as i64),
                price: p["UnitPrice"].clone(),
                currency: text_of(&v["SearchLocaleUsed"]["Currency"]),
                price_quantity: None,
                lifecycle: text_of(&p["ProductStatus"]["Status"]),
                parameters,
            }
        })
        .collect())
}

const NEXAR_QUERY: &str = "query S($q: String!, $n: Int!) { supSearch(q: $q, limit: $n) { hits results { part { mpn manufacturer { name } shortDescription category { name } totalAvail medianPrice1000 { price currency } bestDatasheet { url } octopartUrl specs { attribute { name shortname } displayValue } } } } }";

fn nexar_records(v: &Value) -> Result<Vec<Record>> {
    let found = &v["data"]["supSearch"];
    if !found.is_object() {
        if let Some(m) = v["errors"][0]["message"].as_str() {
            return Err(PartsError::Upstream(format!(
                "nexar hata bildirdi: {}",
                clip(m, 300)
            )));
        }
        return Err(shape_error("nexar", "'data.supSearch'", v));
    }
    // `results: null` is how the service reports zero hits
    Ok(found["results"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| {
            let p = &r["part"];
            let parameters = params(&p["specs"], |a| {
                (&a["attribute"]["name"], &a["displayValue"])
            });
            let price = &p["medianPrice1000"];
            Record {
                id: None,
                mpn: text_of(&p["mpn"]),
                manufacturer: text_of(&p["manufacturer"]["name"]),
                package: param_value(&parameters, &["Case/Package", "Case / Package"]),
                category: text_of(&p["category"]["name"]),
                description: text_of(&p["shortDescription"]),
                datasheet: link_of(&p["bestDatasheet"]["url"]),
                product_url: link_of(&p["octopartUrl"]),
                stock: p["totalAvail"].as_i64(),
                price: price["price"].clone(),
                currency: text_of(&price["currency"]),
                price_quantity: price["price"].is_number().then_some(1000),
                lifecycle: None,
                parameters,
            }
        })
        .collect())
}

impl KeyedProvider {
    /// 403 with [`MISSING_PREFIX`] when the user has not configured the key.
    pub fn new(spec: &'static ProviderSpec, keys: &Keys, client: Arc<ApiClient>) -> Result<Self> {
        let keys = keys.0.get(spec.id).cloned().ok_or_else(|| {
            PartsError::Blocked(format!(
                "{MISSING_PREFIX}: {} için anahtar tanımlı değil; ortam değişkeni: {} (ya da kullanıcı profilindeki ayar dosyasında api_keys.{})",
                spec.id,
                spec.env.join(", "),
                spec.id
            ))
        })?;
        Ok(Self { spec, keys, client })
    }

    fn credential_hash(&self) -> String {
        let all: Vec<&str> = self.keys.iter().map(|s| s.0.as_str()).collect();
        sha256_bytes(format!("{}\n{}", self.spec.id, all.join("\n")).as_bytes())
    }

    /// One POST; every message and value handed on is free of `self.keys` and `extra`.
    fn post(
        &self,
        url: &str,
        headers: Vec<(&'static str, String)>,
        body: String,
        extra: Option<&Secret>,
    ) -> Result<RawResponse> {
        let mut secrets = self.keys.clone();
        secrets.extend(extra.cloned());
        let id = self.spec.id;
        let policy = NetPolicy::with_hosts(self.spec.hosts);
        let run = || {
            let req = ApiRequest {
                url: validate_url(url, &policy)?,
                headers,
                body,
            };
            self.client.throttle();
            self.client.transport.post(&req, &policy)
        };
        let resp = run().map_err(|e| redact_error(e, &secrets))?;
        match resp.status {
            200 => Ok(resp),
            401 | 403 => Err(rejected(id)),
            429 => Err(PartsError::RateLimited(format!(
                "{id} hız ya da kota sınırı uyguladı (429)"
            ))),
            // following a redirect could carry the key to another host
            300..=399 => Err(PartsError::Blocked(format!(
                "{id} yönlendirme döndürdü; anahtarlı istekte yönlendirme izlenmez"
            ))),
            s => Err(PartsError::Upstream(format!("{id} {s} döndürdü"))),
        }
    }

    fn json(&self, resp: &RawResponse, extra: Option<&Secret>) -> Result<Value> {
        let v: Value = serde_json::from_slice(&resp.body)
            .map_err(|_| PartsError::Upstream(format!("{} yanıtı JSON değil", self.spec.id)))?;
        let mut secrets = self.keys.clone();
        secrets.extend(extra.cloned());
        Ok(redact_value(v, &secrets))
    }

    /// OAuth2 client-credentials token, kept in memory until shortly before it expires.
    fn token(&self, url: &str, scope: Option<&str>) -> Result<Secret> {
        let cache_key = self.credential_hash();
        if let Some((until, t)) = self.client.state().tokens.get(&cache_key) {
            if Instant::now() < *until {
                return Ok(t.clone());
            }
        }
        let mut form = format!(
            "grant_type=client_credentials&client_id={}&client_secret={}",
            pct_encode(&self.keys[0].0),
            pct_encode(&self.keys[1].0)
        );
        if let Some(s) = scope {
            form.push_str(&format!("&scope={}", pct_encode(s)));
        }
        let resp = self
            .post(
                url,
                vec![("Content-Type", "application/x-www-form-urlencoded".into())],
                form,
                None,
            )
            .map_err(|e| match e {
                // OAuth2 answers 400 `invalid_client` for a wrong id or secret
                PartsError::Upstream(m) if m.ends_with(" 400 döndürdü") => {
                    rejected(self.spec.id)
                }
                o => o,
            })?;
        // the token itself must not appear in a message, so the body is never described here
        let bad = || {
            PartsError::Upstream(format!(
                "{} belirteç yanıtında 'access_token' okunamadı",
                self.spec.id
            ))
        };
        let v: Value = serde_json::from_slice(&resp.body).map_err(|_| bad())?;
        let token = v["access_token"]
            .as_str()
            .and_then(Secret::new)
            .ok_or_else(bad)?;
        let life = v["expires_in"].as_u64().unwrap_or(0).min(86_400);
        if let Some(until) = life.checked_sub(60) {
            self.client.state().tokens.insert(
                cache_key,
                (Instant::now() + Duration::from_secs(until), token.clone()),
            );
        }
        Ok(token)
    }

    fn ask(&self, text: &str, limit: usize) -> Result<Value> {
        let json_type = ("Content-Type", "application/json".to_string());
        if self.spec.service == Service::Mouser {
            let url = format!(
                "https://api.mouser.com/api/v1/search/keyword?apiKey={}",
                pct_encode(&self.keys[0].0)
            );
            let body = json!({"SearchByKeywordRequest": {
                "keyword": text, "records": limit, "startingRecord": 0,
                "searchOptions": "", "searchWithYourSignUpLanguage": "",
            }});
            let accept = ("Accept", "application/json".to_string());
            let r = self.post(&url, vec![json_type, accept], body.to_string(), None)?;
            return self.json(&r, None);
        }
        let nexar = self.spec.service == Service::Nexar;
        let token = if nexar {
            self.token(
                "https://identity.nexar.com/connect/token",
                Some("supply.domain"),
            )?
        } else {
            self.token("https://api.digikey.com/v1/oauth2/token", None)?
        };
        let mut headers = vec![json_type, ("Authorization", format!("Bearer {}", token.0))];
        let (url, body) = if nexar {
            (
                "https://api.nexar.com/graphql/",
                json!({"query": NEXAR_QUERY, "variables": {"q": text, "n": limit}}),
            )
        } else {
            headers.push(("X-DIGIKEY-Client-Id", self.keys[0].0.clone()));
            headers.push(("X-DIGIKEY-Locale-Site", "US".into()));
            headers.push(("X-DIGIKEY-Locale-Language", "en".into()));
            headers.push(("X-DIGIKEY-Locale-Currency", "USD".into()));
            (
                "https://api.digikey.com/products/v4/search/keyword",
                json!({"Keywords": text, "Limit": limit, "Offset": 0}),
            )
        };
        let r = self
            .post(url, headers, body.to_string(), Some(&token))
            .inspect_err(|e| {
                if e.message().starts_with(REJECTED_PREFIX) {
                    self.client.state().tokens.remove(&self.credential_hash());
                }
            })?;
        self.json(&r, Some(&token))
    }
}

impl ComponentProvider for KeyedProvider {
    fn id(&self) -> &'static str {
        self.spec.id
    }

    fn search(&self, q: &SearchQuery) -> Result<SearchOutcome> {
        let text = q.text.trim();
        if text.is_empty() {
            return Err(PartsError::BadRequest("boş arama".into()));
        }
        if text.chars().count() > MAX_QUERY_CHARS || text.chars().any(char::is_control) {
            return Err(PartsError::BadRequest("arama metni geçersiz".into()));
        }
        let limit = q.limit.clamp(1, self.spec.max_limit);
        let key = format!("{}\n{limit}\n{text}", self.credential_hash());
        let cached = self
            .client
            .state()
            .cache
            .get(&key)
            .filter(|(t, _)| t.elapsed() < CACHE_TTL)
            .map(|(_, v)| v.clone());
        let fresh = cached.is_none();
        let v = match cached {
            Some(v) => v,
            None => Arc::new(self.ask(text, limit)?),
        };
        let records = match self.spec.service {
            Service::Mouser => mouser_records(&v),
            Service::Digikey => digikey_records(&v),
            Service::Nexar => nexar_records(&v),
        }?;
        if fresh {
            let mut st = self.client.state();
            if st.cache.len() >= CACHE_MAX {
                st.cache.clear();
            }
            st.cache.insert(key, (Instant::now(), v.clone()));
        }
        let received = records.len();
        let hits: Vec<SearchHit> = records
            .into_iter()
            .filter_map(|r| r.into_hit(self.spec.id))
            .collect();
        if hits.is_empty() && received > 0 {
            return Err(shape_error(self.spec.id, "okunabilir parça numarası", &v));
        }
        let mut notes = vec![format!(
            "{} yalnız arama ve parametre verir; sembol ve kılıf taşımaz",
            self.spec.id
        )];
        if limit < q.limit {
            notes.push(format!(
                "{} için en çok {limit} sonuç istenir",
                self.spec.id
            ));
        }
        // GraphQL can answer partly: say what the service refused
        if let Some(m) = v["errors"][0]["message"].as_str() {
            notes.push(format!("{} uyarısı: {}", self.spec.id, clip(m, 300)));
        }
        Ok(SearchOutcome {
            hits,
            notes,
            index: None,
        })
    }

    fn fetch(&self, _part_id: &str) -> Result<FetchedPart> {
        Err(PartsError::BadRequest(format!(
            "{} yalnız arama ve parametre verir (sembol/kılıf yok); önizlenemez ve kurulamaz",
            self.spec.id
        )))
    }
}

/// Test support: synthetic credentials and a transport that echoes them back everywhere.
#[doc(hidden)]
pub mod testing {
    use super::*;

    pub const KEY: &str = "SENTETIK+gizli/anahtar=1234";
    pub const ID: &str = "SENTETIK-kimlik-5678";
    pub const TOKEN: &str = "SENTETIK.belirtec.9012";

    pub fn keys() -> Keys {
        Keys::load(
            |k| Some(if k.ends_with("_ID") { ID } else { KEY }.to_string()),
            None,
        )
    }

    /// No secret in any spelling.
    pub fn assert_clean(text: &str) {
        for s in [KEY, ID, TOKEN] {
            for form in [s.to_string(), pct_encode(s), s.replace('/', "\\/")] {
                assert!(!text.contains(&form), "gizli değer sızdı: {text}");
            }
        }
    }

    #[derive(Clone, Copy, PartialEq)]
    pub enum Mode {
        /// Valid answers whose fields contain the credentials.
        Echo,
        /// Transport error text containing the whole request.
        TransportError,
        /// The same, but only after the access token was issued.
        LateError,
        Status(u16),
        /// 200 with an unknown shape containing the credentials.
        BadShape,
        NotJson,
    }

    pub struct EchoTransport(pub Mode);

    impl ApiTransport for EchoTransport {
        fn post(&self, req: &ApiRequest, _: &NetPolicy) -> Result<RawResponse> {
            let all = crate::net::api_config(req)?;
            // a service can echo only the credentials that this request carried
            let sent = [KEY, ID, TOKEN].map(|s| {
                let has = all.contains(s) || all.contains(&pct_encode(s));
                if has {
                    s
                } else {
                    "-"
                }
            });
            assert!(sent != ["-"; 3]);
            let leak = format!("{} {} {all}", sent.join(" "), pct_encode(&sent.join(" ")));
            let is_token = req.url.url.ends_with("/token");
            let answer = |status: u16, body: String| {
                Ok(RawResponse {
                    status,
                    location: Some(format!("https://example.org/{}", pct_encode(KEY))),
                    body: body.into_bytes(),
                })
            };
            match self.0 {
                Mode::TransportError => return Err(PartsError::Offline(leak)),
                Mode::Status(s) => return answer(s, leak),
                _ if is_token => {
                    return answer(
                        200,
                        json!({"access_token": TOKEN, "expires_in": 600}).to_string(),
                    )
                }
                Mode::LateError => return Err(PartsError::Offline(leak)),
                Mode::NotJson => return answer(200, leak),
                Mode::BadShape => return answer(200, json!({&leak: &leak}).to_string()),
                Mode::Echo => {}
            }
            let body = match req.url.host.as_str() {
                "api.mouser.com" => json!({"Errors": [], "SearchResults": {"Parts": [
                    {"MouserPartNumber": "000-SYN1", "ManufacturerPartNumber": "SYN-1", "Manufacturer": "Synth Co",
                     "Description": leak, "DataSheetUrl": format!("https://example.org/d?k={}", pct_encode(KEY)),
                     "AvailabilityInStock": "1,200", "PriceBreaks": [{"Quantity": 1, "Price": "$0.50", "Currency": "USD"}],
                     "ProductAttributes": [{"AttributeName": "Packaging", "AttributeValue": "Reel"}]}]}}),
                "api.digikey.com" => json!({"SearchLocaleUsed": {"Currency": "USD"}, "Products": [
                    {"ManufacturerProductNumber": "SYN-1", "Manufacturer": {"Name": "Synth Co"},
                     "Description": {"ProductDescription": leak}, "DatasheetUrl": "//example.org/d.pdf",
                     "QuantityAvailable": 7, "UnitPrice": 0.5, "Category": {"Name": "Synthetic"},
                     "ProductVariations": [{"DigiKeyProductNumber": "SYN-1-ND"}],
                     "Parameters": [{"ParameterText": "Package / Case", "ValueText": "SYN-8"},
                                    {"ParameterText": "Supplier Device Package", "ValueText": "8-SYN"}]}]}),
                _ => {
                    json!({"errors": [{"message": leak}], "data": {"supSearch": {"hits": 1, "results": [{"part":
                    {"mpn": "SYN-1", "manufacturer": {"name": "Synth Co"}, "shortDescription": leak, "totalAvail": 9,
                     "medianPrice1000": {"price": 0.25, "currency": "USD"}, "bestDatasheet": null,
                     "specs": [{"attribute": {"name": "Case/Package", "shortname": "case_package"}, "displayValue": "SYN-8"}]}}]}}})
                }
            };
            // `\/` is a legal JSON spelling of `/`: redaction must see through it
            answer(200, body.to_string().replace('/', "\\/"))
        }
    }

    pub fn client(mode: Mode) -> Arc<ApiClient> {
        Arc::new(ApiClient::new(
            Box::new(EchoTransport(mode)),
            Duration::ZERO,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn provider(id: &str, mode: Mode) -> KeyedProvider {
        KeyedProvider::new(spec(id).unwrap(), &keys(), client(mode)).unwrap()
    }

    #[test]
    fn answers_are_parsed_and_free_of_credentials() {
        for (id, pkg, stock) in [
            ("mouser", None, 1200),
            ("digikey", Some("8-SYN"), 7),
            ("nexar", Some("SYN-8"), 9),
        ] {
            let o = provider(id, Mode::Echo)
                .search(&SearchQuery::new("syn"))
                .unwrap();
            assert_eq!(o.hits.len(), 1, "{id}");
            let e = o.hits[0].extra.as_ref().unwrap();
            assert_eq!(e["mpn"], "SYN-1");
            assert_eq!(e["manufacturer"], "Synth Co");
            assert_eq!(e["package"].as_str(), pkg, "{id}: yoksa null kalır");
            assert_eq!(e["stock"], stock);
            assert!(!e["parameters"].as_array().unwrap().is_empty());
            assert!(o.hits[0].description.as_ref().unwrap().contains(REDACTED));
            assert_clean(&serde_json::to_string(&o).unwrap());
            assert_clean(&format!("{o:?}"));
        }
    }

    #[test]
    fn every_failure_message_is_free_of_credentials() {
        for id in ["mouser", "digikey", "nexar"] {
            for (mode, status) in [
                (Mode::TransportError, 503),
                (Mode::LateError, 503),
                (Mode::Status(302), 403),
                (Mode::Status(401), 403),
                (Mode::Status(429), 429),
                (Mode::Status(500), 502),
                (Mode::BadShape, 502),
                (Mode::NotJson, 502),
            ] {
                let e = provider(id, mode)
                    .search(&SearchQuery::new("syn"))
                    .unwrap_err();
                assert_eq!(e.status(), status, "{id}: {e}");
                assert_clean(e.message());
                assert_clean(&format!("{e:?}"));
            }
            let e = provider(id, Mode::Status(401))
                .search(&SearchQuery::new("syn"))
                .unwrap_err();
            assert!(e.message().starts_with(REJECTED_PREFIX));
        }
    }

    #[test]
    fn keys_do_not_print_and_status_names_only() {
        let k = keys();
        assert_clean(&format!("{k:?}"));
        assert_clean(&k.status_json().to_string());
        assert_eq!(k.status_json()[0]["enabled"], true);
        assert_eq!(Keys::default().status_json()[0]["enabled"], false);
    }

    #[test]
    fn disabled_without_a_complete_key() {
        let half = Keys::load(
            |k| k.ends_with("NEXAR_CLIENT_ID").then(|| ID.to_string()),
            None,
        );
        for p in PROVIDERS {
            let e = KeyedProvider::new(p, &half, client(Mode::Echo))
                .err()
                .expect("anahtarsız kapalı");
            assert_eq!(e.status(), 403);
            assert!(e.message().starts_with(MISSING_PREFIX) && e.message().contains(p.env[0]));
            assert_clean(e.message());
        }
        for bad in [
            "",
            "short",
            "has space inside",
            "line\nbreak-long",
            "ünicode-anahtar",
        ] {
            assert!(Secret::new(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn settings_file_supplies_keys_and_environment_wins() {
        let d = crate::local::tests::tmp("keyed_settings");
        let f = d.join("s.json");
        std::fs::write(
            &f,
            json!({"api_keys": {"mouser": {"api_key": "from-file-1"}, "digikey": {"client_id": "only-id-12"}}})
                .to_string(),
        )
        .unwrap();
        let k = Keys::load(|_| None, Some(&f));
        assert_eq!(k.0["mouser"][0].0, "from-file-1");
        assert!(!k.enabled("digikey") && !k.enabled("nexar"));
        let k = Keys::load(|_| Some("from-environment".into()), Some(&f));
        assert_eq!(k.0["mouser"][0].0, "from-environment");
    }

    struct Counting(EchoTransport, Arc<AtomicUsize>);
    impl ApiTransport for Counting {
        fn post(&self, r: &ApiRequest, p: &NetPolicy) -> Result<RawResponse> {
            self.1.fetch_add(1, Ordering::SeqCst);
            assert!(p.allowed_hosts.contains(&r.url.host));
            self.0.post(r, p)
        }
    }

    #[test]
    fn token_and_answers_are_cached_and_empty_search_sends_nothing() {
        let n = Arc::new(AtomicUsize::new(0));
        let c = Arc::new(ApiClient::new(
            Box::new(Counting(EchoTransport(Mode::Echo), n.clone())),
            Duration::ZERO,
        ));
        let p = KeyedProvider::new(spec("digikey").unwrap(), &keys(), c).unwrap();
        assert!(p.search(&SearchQuery::new("  ")).is_err());
        assert_eq!(n.load(Ordering::SeqCst), 0);
        p.search(&SearchQuery::new("a")).unwrap();
        p.search(&SearchQuery::new("a")).unwrap();
        assert_eq!(
            n.load(Ordering::SeqCst),
            2,
            "belirteç + arama; ikincisi önbellek"
        );
        p.search(&SearchQuery::new("b")).unwrap();
        assert_eq!(n.load(Ordering::SeqCst), 3, "belirteç yeniden istenmez");
    }

    #[test]
    fn service_reported_errors() {
        let v = json!({"Errors": [{"Message": "Invalid unique identifier.", "PropertyName": "API Key"}]});
        assert!(mouser_records(&v)
            .err()
            .unwrap()
            .message()
            .starts_with(REJECTED_PREFIX));
        let v = json!({"Errors": [{"Message": "syn failure"}], "SearchResults": null});
        assert!(mouser_records(&v)
            .err()
            .unwrap()
            .message()
            .contains("syn failure"));
        let v = json!({"errors": [{"message": "syn quota"}], "data": null});
        assert!(nexar_records(&v)
            .err()
            .unwrap()
            .message()
            .contains("syn quota"));
        let none = json!({"data": {"supSearch": {"hits": 0, "results": null}}});
        assert!(nexar_records(&none).unwrap().is_empty());
    }

    #[test]
    fn nothing_can_be_fetched() {
        let e = provider("mouser", Mode::Echo).fetch("SYN-1").unwrap_err();
        assert_eq!(e.status(), 400);
    }
}
