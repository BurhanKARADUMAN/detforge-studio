//! Safe network layer: a `curl` child process (no shell, argument array), https only,
//! fixed host allow-list, manually followed redirects (every hop re-validated),
//! 15 s timeout, 20 MB size cap, at most 2 requests per second, in-memory response cache.

use crate::error::{PartsError, Result};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Hosts the engine may talk to. Providers added later extend this list explicitly.
pub const ALLOWED_HOSTS: &[&str] = &["gitlab.com"];
pub const MAX_BYTES: usize = 20 * 1024 * 1024;
pub const TIMEOUT_SECS: u64 = 15;
pub const MAX_REDIRECTS: usize = 5;
pub const MIN_INTERVAL: Duration = Duration::from_millis(500);
const CACHE_TTL: Duration = Duration::from_secs(600);
const CACHE_MAX_BYTES: usize = 64 * 1024 * 1024;
const HEADER_ALLOWANCE: usize = 64 * 1024;
const MAX_URL_LEN: usize = 2048;

#[derive(Debug, Clone)]
pub struct NetPolicy {
    pub allowed_hosts: Vec<String>,
    pub timeout_secs: u64,
    pub max_bytes: usize,
    pub max_redirects: usize,
    pub min_interval: Duration,
}

/// Hosts of the community JLCSearch service (search only).
pub const JLCSEARCH_HOSTS: &[&str] = &["jlcsearch.tscircuit.com"];
/// Hosts of the unofficial EasyEDA interface (part JSON and 3D model files).
pub const EASYEDA_HOSTS: &[&str] = &["easyeda.com", "modules.easyeda.com"];

/// Official distributor / aggregator APIs, used only when the user configured a key.
pub const MOUSER_HOSTS: &[&str] = &["api.mouser.com"];
pub const DIGIKEY_HOSTS: &[&str] = &["api.digikey.com"];
pub const NEXAR_HOSTS: &[&str] = &["identity.nexar.com", "api.nexar.com"];

impl NetPolicy {
    /// Default limits with a provider-specific fixed host list.
    pub fn with_hosts(hosts: &[&str]) -> Self {
        Self {
            allowed_hosts: hosts.iter().map(|s| s.to_string()).collect(),
            ..Self::default()
        }
    }
}

impl Default for NetPolicy {
    fn default() -> Self {
        Self {
            allowed_hosts: ALLOWED_HOSTS.iter().map(|s| s.to_string()).collect(),
            timeout_secs: TIMEOUT_SECS,
            max_bytes: MAX_BYTES,
            max_redirects: MAX_REDIRECTS,
            min_interval: MIN_INTERVAL,
        }
    }
}

/// An https URL that passed the allow-list check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpsUrl {
    pub host: String,
    pub url: String,
}

/// Validates scheme (https only), authority (no userinfo, no foreign port), characters and host.
pub fn validate_url(url: &str, policy: &NetPolicy) -> Result<HttpsUrl> {
    if url.len() > MAX_URL_LEN {
        return Err(PartsError::BadRequest("URL çok uzun".into()));
    }
    if url
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || c == '\\' || !c.is_ascii() || c == '#')
    {
        return Err(PartsError::Blocked(
            "URL geçersiz karakter içeriyor".to_string(),
        ));
    }
    let Some(rest) = url
        .get(..8)
        .filter(|p| p.eq_ignore_ascii_case("https://"))
        .map(|_| &url[8..])
    else {
        return Err(PartsError::Blocked(format!(
            "yalnız https izinli: {}",
            safe_show(url)
        )));
    };
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if authority.contains('@') {
        return Err(PartsError::Blocked(
            "URL içinde kullanıcı bilgisi yasak".into(),
        ));
    }
    let host = match authority.rsplit_once(':') {
        Some((h, "443")) => h,
        Some(_) => {
            return Err(PartsError::Blocked(
                "yalnız 443 numaralı bağlantı noktası izinli".into(),
            ))
        }
        None => authority,
    };
    let host = host.to_ascii_lowercase();
    if host.is_empty()
        || host.ends_with('.')
        || !host
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
    {
        return Err(PartsError::Blocked("ana makine adı geçersiz".into()));
    }
    if !policy.allowed_hosts.contains(&host) {
        return Err(PartsError::Blocked(format!(
            "ana makine izin listesinde değil: {host}"
        )));
    }
    let path = &rest[end..];
    Ok(HttpsUrl {
        url: format!("https://{host}{path}"),
        host,
    })
}

fn safe_show(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(80).collect()
}

/// Percent-encodes everything except RFC 3986 unreserved characters.
pub fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawResponse {
    pub status: u16,
    pub location: Option<String>,
    pub body: Vec<u8>,
}

/// One HTTP exchange without redirect following; swappable for tests.
pub trait Transport: Send + Sync {
    fn request(&self, url: &HttpsUrl, policy: &NetPolicy) -> Result<RawResponse>;
}

/// Reads at most `limit` bytes; `Err(TooLarge)` as soon as more would follow.
pub fn read_capped(r: &mut dyn Read, limit: usize) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    r.take(limit as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|e| PartsError::Io(e.to_string()))?;
    if buf.len() > limit {
        return Err(PartsError::TooLarge(format!(
            "yanıt {limit} bayt sınırını aşıyor"
        )));
    }
    Ok(buf)
}

/// Parses `curl --include` output (status line, headers, body).
pub fn parse_http_response(raw: &[u8]) -> Result<RawResponse> {
    let mut rest = raw;
    loop {
        let split = rest
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .map(|p| (p, 4))
            .or_else(|| rest.windows(2).position(|w| w == b"\n\n").map(|p| (p, 2)))
            .ok_or_else(|| PartsError::Upstream("HTTP üstbilgisi çözülemedi".into()))?;
        let head = String::from_utf8_lossy(&rest[..split.0]).to_string();
        let body = &rest[split.0 + split.1..];
        let mut lines = head.lines();
        let status_line = lines.next().unwrap_or("");
        let status: u16 = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| PartsError::Upstream("HTTP durum satırı çözülemedi".into()))?;
        if (100..200).contains(&status) || (status_line.contains("Connection established")) {
            rest = body;
            continue;
        }
        let location = lines.find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case("location")
                .then(|| v.trim().to_string())
        });
        return Ok(RawResponse {
            status,
            location,
            body: body.to_vec(),
        });
    }
}

pub struct CurlTransport {
    pub curl_bin: String,
}

impl Default for CurlTransport {
    fn default() -> Self {
        Self {
            curl_bin: "curl".into(),
        }
    }
}

/// One authenticated POST. URL, headers and body may hold credentials, so the type has no
/// `Debug` and the transport hands all of it to curl over stdin, never on the command line.
pub struct ApiRequest {
    pub url: HttpsUrl,
    pub headers: Vec<(&'static str, String)>,
    pub body: String,
}

/// One authenticated HTTP exchange; redirects are reported to the caller, never followed.
pub trait ApiTransport: Send + Sync {
    fn post(&self, req: &ApiRequest, policy: &NetPolicy) -> Result<RawResponse>;
}

/// Quoted value of a curl config file; control characters cannot start a new option.
fn config_value(s: &str) -> Result<String> {
    if s.chars().any(char::is_control) {
        return Err(PartsError::BadRequest(
            "istekte denetim karakteri var".into(),
        ));
    }
    Ok(format!(
        "\"{}\"",
        s.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

/// The curl config (`--config -`) of an authenticated request.
pub fn api_config(req: &ApiRequest) -> Result<String> {
    let mut c = format!("url = {}\n", config_value(&req.url.url)?);
    for (k, v) in &req.headers {
        c.push_str(&format!(
            "header = {}\n",
            config_value(&format!("{k}: {v}"))?
        ));
    }
    c.push_str(&format!("data-raw = {}\n", config_value(&req.body)?));
    Ok(c)
}

impl ApiTransport for CurlTransport {
    fn post(&self, req: &ApiRequest, policy: &NetPolicy) -> Result<RawResponse> {
        self.run(policy, &["--config", "-"], Some(api_config(req)?))
    }
}

impl Transport for CurlTransport {
    fn request(&self, url: &HttpsUrl, policy: &NetPolicy) -> Result<RawResponse> {
        self.run(policy, &["--", &url.url], None)
    }
}

impl CurlTransport {
    fn run(&self, policy: &NetPolicy, tail: &[&str], input: Option<String>) -> Result<RawResponse> {
        let mut child = Command::new(&self.curl_bin)
            .arg("-q") // must be first: ignore any curlrc
            .args(["--silent", "--show-error", "--include"])
            .args(["--proto", "=https", "--proto-redir", "=https", "--tlsv1.2"])
            .args(["--max-redirs", "0"])
            .args(["--connect-timeout", "10"])
            .args(["--max-time", &policy.timeout_secs.to_string()])
            .args(["--max-filesize", &policy.max_bytes.to_string()])
            .args(["-A", "DetForge-Parts/1"])
            .args(tail)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                PartsError::Offline(format!(
                    "curl başlatılamadı ({e}); yerel kütüphane çalışmaya devam eder"
                ))
            })?;
        if let (Some(text), Some(mut pipe)) = (input, child.stdin.take()) {
            // a curl that exits early closes the pipe; its exit code is reported below
            let _ = pipe.write_all(text.as_bytes());
        }
        let mut stderr = child.stderr.take().expect("piped");
        let err_thread = std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = (&mut stderr).take(4096).read_to_end(&mut b);
            // drain the rest so curl never blocks on a full pipe
            let _ = std::io::copy(&mut stderr, &mut std::io::sink());
            String::from_utf8_lossy(&b).to_string()
        });
        let mut stdout = child.stdout.take().expect("piped");
        let read = read_capped(&mut stdout, policy.max_bytes + HEADER_ALLOWANCE);
        let raw = match read {
            Ok(v) => v,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = err_thread.join();
                return Err(e);
            }
        };
        let status = child
            .wait()
            .map_err(|e| PartsError::Io(format!("curl beklenirken hata: {e}")))?;
        let err_text = err_thread.join().unwrap_or_default();
        match status.code() {
            Some(0) => {}
            Some(63) => {
                return Err(PartsError::TooLarge(format!(
                    "yanıt {} bayt sınırını aşıyor",
                    policy.max_bytes
                )))
            }
            Some(c @ (5 | 6 | 7 | 28 | 35 | 52 | 55 | 56)) => {
                return Err(PartsError::Offline(format!(
                    "ağ erişimi başarısız (curl {c}): {}; yerel kütüphane çalışmaya devam eder",
                    err_text.lines().next().unwrap_or("").trim()
                )))
            }
            c => {
                return Err(PartsError::Upstream(format!(
                    "curl hatası ({c:?}): {}",
                    err_text.lines().next().unwrap_or("").trim()
                )))
            }
        }
        let resp = parse_http_response(&raw)?;
        if resp.body.len() > policy.max_bytes {
            return Err(PartsError::TooLarge(format!(
                "yanıt {} bayt sınırını aşıyor",
                policy.max_bytes
            )));
        }
        Ok(resp)
    }
}

/// Anything that can download a URL under the safety policy.
pub trait Fetcher: Send + Sync {
    fn get(&self, url: &str) -> Result<Arc<Vec<u8>>>;
}

/// Resolves a `Location` header against the current URL. Only https absolute URLs,
/// protocol-relative (`//host/..`) and host-relative (`/path`) forms are accepted.
pub fn resolve_location(current: &HttpsUrl, loc: &str) -> Result<String> {
    if loc.starts_with("//") {
        Ok(format!("https:{loc}"))
    } else if loc.starts_with('/') {
        Ok(format!("https://{}{loc}", current.host))
    } else if loc.len() >= 8 && loc[..8].eq_ignore_ascii_case("https://") {
        Ok(loc.to_string())
    } else {
        Err(PartsError::Blocked(format!(
            "desteklenmeyen yönlendirme: {}",
            safe_show(loc)
        )))
    }
}

struct State {
    last_request: Option<Instant>,
    cache: HashMap<String, (Instant, Arc<Vec<u8>>)>,
    cache_bytes: usize,
}

pub struct SafeFetcher {
    pub policy: NetPolicy,
    transport: Box<dyn Transport>,
    state: Mutex<State>,
    /// Number of transport requests actually issued (cache hits excluded).
    requests: std::sync::atomic::AtomicUsize,
}

impl SafeFetcher {
    pub fn new(policy: NetPolicy, transport: Box<dyn Transport>) -> Self {
        Self {
            policy,
            transport,
            state: Mutex::new(State {
                last_request: None,
                cache: HashMap::new(),
                cache_bytes: 0,
            }),
            requests: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    pub fn curl() -> Self {
        Self::new(NetPolicy::default(), Box::new(CurlTransport::default()))
    }

    /// curl transport restricted to the given host list.
    pub fn curl_for(hosts: &[&str]) -> Self {
        Self::new(
            NetPolicy::with_hosts(hosts),
            Box::new(CurlTransport::default()),
        )
    }

    pub fn request_count(&self) -> usize {
        self.requests.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn throttle(&self) {
        let wait = {
            let mut st = self.state.lock().unwrap();
            let now = Instant::now();
            let wait = match st.last_request {
                Some(t) => self
                    .policy
                    .min_interval
                    .saturating_sub(now.duration_since(t)),
                None => Duration::ZERO,
            };
            st.last_request = Some(now + wait);
            wait
        };
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
    }
}

impl Fetcher for SafeFetcher {
    fn get(&self, url: &str) -> Result<Arc<Vec<u8>>> {
        let mut cur = validate_url(url, &self.policy)?;
        let key = cur.url.clone();
        {
            let st = self.state.lock().unwrap();
            if let Some((t, b)) = st.cache.get(&key) {
                if t.elapsed() < CACHE_TTL {
                    return Ok(b.clone());
                }
            }
        }
        for _hop in 0..=self.policy.max_redirects {
            self.throttle();
            self.requests
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let resp = self.transport.request(&cur, &self.policy)?;
            match resp.status {
                200 => {
                    if resp.body.len() > self.policy.max_bytes {
                        return Err(PartsError::TooLarge(format!(
                            "yanıt {} bayt sınırını aşıyor",
                            self.policy.max_bytes
                        )));
                    }
                    let body = Arc::new(resp.body);
                    let mut st = self.state.lock().unwrap();
                    if st.cache_bytes + body.len() > CACHE_MAX_BYTES {
                        st.cache.clear();
                        st.cache_bytes = 0;
                    }
                    st.cache_bytes += body.len();
                    st.cache.insert(key, (Instant::now(), body.clone()));
                    return Ok(body);
                }
                301 | 302 | 303 | 307 | 308 => {
                    let loc = resp.location.ok_or_else(|| {
                        PartsError::Upstream("yönlendirme Location üstbilgisi olmadan geldi".into())
                    })?;
                    let next = resolve_location(&cur, &loc)?;
                    cur = validate_url(&next, &self.policy)?;
                }
                404 | 410 => {
                    return Err(PartsError::NotFound(format!(
                        "kaynak bulunamadı: {}",
                        cur.url
                    )))
                }
                429 => {
                    return Err(PartsError::RateLimited(format!(
                        "uzak sunucu hız sınırı uyguladı (429), biraz bekleyip yeniden deneyin: {}",
                        cur.host
                    )))
                }
                s => {
                    return Err(PartsError::Upstream(format!(
                        "uzak sunucu {s} döndürdü: {}",
                        cur.url
                    )))
                }
            }
        }
        Err(PartsError::Blocked(format!(
            "en çok {} yönlendirme izinli",
            self.policy.max_redirects
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn p() -> NetPolicy {
        NetPolicy::default()
    }

    #[test]
    fn url_allow_list() {
        assert!(validate_url("https://gitlab.com/kicad/x", &p()).is_ok());
        assert!(validate_url("HTTPS://GitLab.com/a", &p()).is_ok());
        assert!(validate_url("https://gitlab.com:443/a", &p()).is_ok());
        for bad in [
            "http://gitlab.com/a",
            "ftp://gitlab.com/a",
            "file:///etc/passwd",
            "https://evil.example/a",
            "https://gitlab.com.evil.example/a",
            "https://evilgitlab.com/a",
            "https://sub.gitlab.com/a",
            "https://gitlab.com@evil.example/a",
            "https://evil.example@gitlab.com/a",
            "https://gitlab.com:8443/a",
            "https://gitlab.com./a",
            "https://gitlab.com\\@evil.example/a",
            "https://gitlab.com/a b",
            "https://gitlab.com/a\r\nHost: x",
            "https://127.0.0.1/a",
            "https://localhost/a",
            "https://gitlab.com/a#frag",
            "//gitlab.com/a",
            "",
        ] {
            assert!(validate_url(bad, &p()).is_err(), "kabul edilmemeli: {bad}");
        }
    }

    #[test]
    fn location_resolution() {
        let cur = validate_url("https://gitlab.com/a", &p()).unwrap();
        assert_eq!(
            resolve_location(&cur, "/b").unwrap(),
            "https://gitlab.com/b"
        );
        assert!(resolve_location(&cur, "http://gitlab.com/b").is_err());
        assert!(resolve_location(&cur, "b/c").is_err());
        assert!(resolve_location(&cur, "javascript:alert(1)").is_err());
        let off = resolve_location(&cur, "//evil.example/x").unwrap();
        assert!(validate_url(&off, &p()).is_err());
    }

    #[test]
    fn pct_encoding() {
        assert_eq!(pct_encode("SOT-23-5"), "SOT-23-5");
        assert_eq!(pct_encode("a/b c+"), "a%2Fb%20c%2B");
        assert_eq!(pct_encode("../x"), "..%2Fx");
    }

    #[test]
    fn response_parsing() {
        let raw =
            b"HTTP/1.1 100 Continue\r\n\r\nHTTP/2 302\r\nLocation: /x\r\nServer: a\r\n\r\nbody";
        let r = parse_http_response(raw).unwrap();
        assert_eq!(r.status, 302);
        assert_eq!(r.location.as_deref(), Some("/x"));
        assert_eq!(r.body, b"body");
        assert!(parse_http_response(b"garbage").is_err());
    }

    #[test]
    fn size_cap_stops_endless_stream() {
        let mut endless = std::io::repeat(b'a');
        assert!(matches!(
            read_capped(&mut endless, 1024),
            Err(PartsError::TooLarge(_))
        ));
        let mut ok: &[u8] = b"12345";
        assert_eq!(read_capped(&mut ok, 5).unwrap().len(), 5);
        let mut over: &[u8] = b"123456";
        assert!(read_capped(&mut over, 5).is_err());
    }

    struct Script {
        steps: Mutex<Vec<RawResponse>>,
        seen: Mutex<Vec<String>>,
        calls: AtomicUsize,
    }
    impl Transport for Script {
        fn request(&self, url: &HttpsUrl, _: &NetPolicy) -> Result<RawResponse> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.seen.lock().unwrap().push(url.url.clone());
            let mut s = self.steps.lock().unwrap();
            if s.is_empty() {
                return Err(PartsError::Upstream("senaryo bitti".into()));
            }
            Ok(s.remove(0))
        }
    }
    fn redir(loc: &str) -> RawResponse {
        RawResponse {
            status: 302,
            location: Some(loc.into()),
            body: vec![],
        }
    }
    fn ok(b: &[u8]) -> RawResponse {
        RawResponse {
            status: 200,
            location: None,
            body: b.to_vec(),
        }
    }
    fn fast() -> NetPolicy {
        NetPolicy {
            min_interval: Duration::ZERO,
            ..NetPolicy::default()
        }
    }
    fn fetcher(steps: Vec<RawResponse>) -> (SafeFetcher, Arc<Script>) {
        struct Wrap(Arc<Script>);
        impl Transport for Wrap {
            fn request(&self, u: &HttpsUrl, p: &NetPolicy) -> Result<RawResponse> {
                self.0.request(u, p)
            }
        }
        let s = Arc::new(Script {
            steps: Mutex::new(steps),
            seen: Mutex::new(vec![]),
            calls: AtomicUsize::new(0),
        });
        (SafeFetcher::new(fast(), Box::new(Wrap(s.clone()))), s)
    }

    #[test]
    fn follows_allowed_redirect_and_caches() {
        let (f, s) = fetcher(vec![redir("/final"), ok(b"data")]);
        assert_eq!(&**f.get("https://gitlab.com/start").unwrap(), b"data");
        assert_eq!(
            s.seen.lock().unwrap().as_slice(),
            ["https://gitlab.com/start", "https://gitlab.com/final"]
        );
        // second call served from cache
        assert_eq!(&**f.get("https://gitlab.com/start").unwrap(), b"data");
        assert_eq!(s.calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn blocks_redirect_to_foreign_host_and_downgrade() {
        for loc in [
            "https://evil.example/x",
            "http://gitlab.com/x",
            "//evil.example/x",
            "https://gitlab.com.evil.example/x",
            "https://gitlab.com@evil.example/x",
            "https://127.0.0.1/x",
        ] {
            let (f, s) = fetcher(vec![redir(loc), ok(b"secret")]);
            let e = f.get("https://gitlab.com/start").unwrap_err();
            assert!(matches!(e, PartsError::Blocked(_)), "{loc}: {e:?}");
            assert_eq!(
                s.calls.load(Ordering::SeqCst),
                1,
                "ikinci istek atılmamalı: {loc}"
            );
        }
    }

    #[test]
    fn redirect_loop_and_hop_limit() {
        let steps: Vec<_> = (0..20).map(|_| redir("/again")).collect();
        let (f, s) = fetcher(steps);
        assert!(matches!(
            f.get("https://gitlab.com/start").unwrap_err(),
            PartsError::Blocked(_)
        ));
        assert_eq!(s.calls.load(Ordering::SeqCst), MAX_REDIRECTS + 1);
    }

    #[test]
    fn missing_location_and_statuses() {
        let (f, _) = fetcher(vec![RawResponse {
            status: 301,
            location: None,
            body: vec![],
        }]);
        assert!(matches!(
            f.get("https://gitlab.com/a").unwrap_err(),
            PartsError::Upstream(_)
        ));
        let (f, _) = fetcher(vec![RawResponse {
            status: 404,
            location: None,
            body: vec![],
        }]);
        assert!(matches!(
            f.get("https://gitlab.com/a").unwrap_err(),
            PartsError::NotFound(_)
        ));
        let (f, _) = fetcher(vec![RawResponse {
            status: 500,
            location: None,
            body: vec![],
        }]);
        assert!(matches!(
            f.get("https://gitlab.com/a").unwrap_err(),
            PartsError::Upstream(_)
        ));
    }

    #[test]
    fn remote_429_is_a_rate_limit_error() {
        let (f, s) = fetcher(vec![RawResponse {
            status: 429,
            location: None,
            body: vec![],
        }]);
        let e = f.get("https://gitlab.com/a").unwrap_err();
        assert!(matches!(e, PartsError::RateLimited(_)), "{e:?}");
        assert_eq!(e.status(), 429);
        assert_eq!(
            s.calls.load(Ordering::SeqCst),
            1,
            "kendiliğinden yeniden denenmez"
        );
    }

    #[test]
    fn oversize_body_rejected() {
        let (mut f, _) = fetcher(vec![ok(&[0u8; 2048])]);
        f.policy.max_bytes = 1024;
        assert!(matches!(
            f.get("https://gitlab.com/a").unwrap_err(),
            PartsError::TooLarge(_)
        ));
    }

    #[test]
    fn rate_limit_spaces_requests() {
        let s = Arc::new(Script {
            steps: Mutex::new(vec![ok(b"a"), ok(b"b"), ok(b"c")]),
            seen: Mutex::new(vec![]),
            calls: AtomicUsize::new(0),
        });
        struct W(Arc<Script>);
        impl Transport for W {
            fn request(&self, u: &HttpsUrl, p: &NetPolicy) -> Result<RawResponse> {
                self.0.request(u, p)
            }
        }
        let pol = NetPolicy {
            min_interval: Duration::from_millis(500),
            ..NetPolicy::default()
        };
        let f = SafeFetcher::new(pol, Box::new(W(s)));
        let t = Instant::now();
        f.get("https://gitlab.com/1").unwrap();
        f.get("https://gitlab.com/2").unwrap();
        f.get("https://gitlab.com/3").unwrap();
        // 3 requests => at least 2 gaps of 500 ms => <= 2 requests per second
        assert!(
            t.elapsed() >= Duration::from_millis(990),
            "{:?}",
            t.elapsed()
        );
    }

    #[test]
    fn api_request_goes_to_the_config_and_cannot_inject_options() {
        let req = |body: &str| ApiRequest {
            url: validate_url("https://gitlab.com/a?k=1", &p()).unwrap(),
            headers: vec![("X-Id", r#"a"b\c"#.into())],
            body: body.into(),
        };
        let want = r#"url = "https://gitlab.com/a?k=1"
header = "X-Id: a\"b\\c"
data-raw = "@file"
"#;
        assert_eq!(api_config(&req("@file")).unwrap(), want);
        assert!(api_config(&req("x\noutput = y")).is_err());
    }

    #[test]
    fn curl_missing_binary_is_clear_offline_error() {
        let t = CurlTransport {
            curl_bin: "df-parts-no-such-curl-binary".into(),
        };
        let u = validate_url("https://gitlab.com/a", &p()).unwrap();
        match t.request(&u, &p()).unwrap_err() {
            PartsError::Offline(m) => assert!(m.contains("yerel kütüphane")),
            e => panic!("{e:?}"),
        }
    }
}
