//! Local AI Assistant core for DetForge Studio:
//! - Loopback-only Ollama HTTP client (`127.0.0.1` / `localhost` / `::1`, zero outbound network)
//! - Grounded BM25 RAG answer generator with strict `"belgede yok"` anti-hallucination guard
//! - Rule-based Guided Start wizard recommending gallery examples & target UI tabs

use crate::knowledge::{KnowledgeIndex, SearchHit};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

pub const DEFAULT_OLLAMA_URL: &str = "http://127.0.0.1:11434";
pub const DEFAULT_OLLAMA_MODEL: &str = "qwen2.5:7b";
const DEFAULT_TIMEOUT_MS: u64 = 4_000;
const MAX_OLLAMA_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const MIN_GROUNDING_SCORE: f64 = 1.0;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OllamaConfig {
    pub url: String,
    pub model: String,
    pub timeout_ms: u64,
}

impl Default for OllamaConfig {
    fn default() -> Self {
        Self {
            url: DEFAULT_OLLAMA_URL.to_string(),
            model: DEFAULT_OLLAMA_MODEL.to_string(),
            timeout_ms: DEFAULT_TIMEOUT_MS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoopbackEndpoint {
    pub socket_addr: SocketAddr,
    pub host_header: String,
    pub path: String,
}

/// Parses and enforces a strictly loopback `http://` Ollama endpoint.
///
/// Rejects HTTPS, external hostnames, and non-loopback IP addresses so local
/// telemetry/prompts never leave the workstation.
pub fn validate_loopback_ollama_url(raw_url: &str) -> Result<LoopbackEndpoint, String> {
    let trimmed = raw_url.trim();
    let rest = trimmed
        .strip_prefix("http://")
        .ok_or_else(|| "Ollama URL must start with http:// and target loopback only".to_string())?;
    let (authority, raw_path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    if authority.is_empty() || authority.contains('@') {
        return Err("Ollama URL has an invalid authority".to_string());
    }

    let (host, port) = if let Some(after_open) = authority.strip_prefix('[') {
        let close = after_open
            .find(']')
            .ok_or_else(|| "Ollama IPv6 URL is missing closing ']'".to_string())?;
        let ip_str = &after_open[..close];
        let tail = &after_open[close + 1..];
        let port = if tail.is_empty() {
            11434
        } else if let Some(p) = tail.strip_prefix(':') {
            p.parse::<u16>()
                .map_err(|_| "Ollama URL port is invalid".to_string())?
        } else {
            return Err("Ollama URL has invalid characters after ']'".to_string());
        };
        (ip_str, port)
    } else if let Some(colon) = authority.rfind(':') {
        let h = &authority[..colon];
        let p = &authority[colon + 1..];
        let port = p
            .parse::<u16>()
            .map_err(|_| "Ollama URL port is invalid".to_string())?;
        (h, port)
    } else {
        (authority, 11434)
    };

    let ip: IpAddr = if host.eq_ignore_ascii_case("localhost") {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    } else {
        host.parse::<IpAddr>()
            .map_err(|_| format!("Non-loopback Ollama host rejected: '{host}'"))?
    };
    if !ip.is_loopback() {
        return Err(format!("Non-loopback Ollama address rejected: '{host}'"));
    }

    let clean_path = raw_path.trim_end_matches('/');
    let path = if clean_path.is_empty() {
        "/api/chat".to_string()
    } else if clean_path == "/api/chat" || clean_path == "/api/generate" {
        clean_path.to_string()
    } else {
        return Err(format!(
            "Unsupported Ollama endpoint path '{clean_path}' (expected /api/chat)"
        ));
    };

    let host_header = match ip {
        IpAddr::V6(v6) if v6 == Ipv6Addr::LOCALHOST => format!("[::1]:{port}"),
        _ => format!("127.0.0.1:{port}"),
    };

    Ok(LoopbackEndpoint {
        socket_addr: SocketAddr::new(ip, port),
        host_header,
        path,
    })
}

fn decode_chunked_body(raw: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < raw.len() {
        let Some(rel_end) = raw[pos..].windows(2).position(|w| w == b"\r\n") else {
            return Err("Malformed chunked HTTP response from Ollama".to_string());
        };
        let size_line = std::str::from_utf8(&raw[pos..pos + rel_end])
            .map_err(|_| "Non-UTF8 chunk header from Ollama".to_string())?;
        let hex_part = size_line.split(';').next().unwrap_or("").trim();
        let chunk_len = usize::from_str_radix(hex_part, 16)
            .map_err(|_| format!("Invalid HTTP chunk size '{hex_part}'"))?;
        pos += rel_end + 2;
        if chunk_len == 0 {
            break;
        }
        if pos + chunk_len + 2 > raw.len() {
            return Err("Truncated chunked body from Ollama".to_string());
        }
        out.extend_from_slice(&raw[pos..pos + chunk_len]);
        pos += chunk_len + 2;
    }
    Ok(out)
}

/// Sends a synchronous `/api/chat` request to a strictly loopback Ollama instance.
pub fn call_ollama_chat(
    cfg: &OllamaConfig,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<String, String> {
    let endpoint = validate_loopback_ollama_url(&cfg.url)?;
    let model = if cfg.model.trim().is_empty() {
        DEFAULT_OLLAMA_MODEL
    } else {
        cfg.model.trim()
    };
    let timeout = Duration::from_millis(cfg.timeout_ms.clamp(200, 60_000));

    let mut stream = TcpStream::connect_timeout(&endpoint.socket_addr, timeout)
        .map_err(|e| format!("Local Ollama unreachable at {} ({e})", endpoint.socket_addr))?;
    stream
        .set_read_timeout(Some(timeout))
        .map_err(|e| format!("Failed setting read timeout: {e}"))?;
    stream
        .set_write_timeout(Some(timeout))
        .map_err(|e| format!("Failed setting write timeout: {e}"))?;

    let payload = if endpoint.path == "/api/generate" {
        serde_json::json!({
            "model": model,
            "prompt": format!("{system_prompt}\n\n{user_prompt}"),
            "stream": false,
            "options": { "temperature": 0.1 }
        })
    } else {
        serde_json::json!({
            "model": model,
            "stream": false,
            "options": { "temperature": 0.1 },
            "messages": [
                { "role": "system", "content": system_prompt },
                { "role": "user", "content": user_prompt }
            ]
        })
    };
    let body_bytes = serde_json::to_vec(&payload).map_err(|e| format!("JSON encode error: {e}"))?;

    let req = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nAccept: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        endpoint.path,
        endpoint.host_header,
        body_bytes.len()
    );
    stream
        .write_all(req.as_bytes())
        .and_then(|_| stream.write_all(&body_bytes))
        .map_err(|e| format!("Failed writing request to Ollama: {e}"))?;

    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if raw.len() + n > MAX_OLLAMA_RESPONSE_BYTES {
                    return Err("Ollama response exceeded 2 MiB limit".to_string());
                }
                raw.extend_from_slice(&buf[..n]);
            }
            Err(e) => return Err(format!("Ollama read failed/timed out: {e}")),
        }
    }

    let sep = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| {
            "Malformed HTTP response from Ollama (missing header separator)".to_string()
        })?;
    let head = String::from_utf8_lossy(&raw[..sep]);
    let status_line = head.lines().next().unwrap_or("");
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| format!("Malformed HTTP status from Ollama: '{status_line}'"))?;
    if status_code != 200 {
        return Err(format!("Ollama returned HTTP {status_code}"));
    }

    let is_chunked = head.lines().any(|l| {
        l.to_ascii_lowercase()
            .contains("transfer-encoding: chunked")
    });
    let body_raw = &raw[sep + 4..];
    let body = if is_chunked {
        decode_chunked_body(body_raw)?
    } else {
        body_raw.to_vec()
    };

    let parsed: Value = serde_json::from_slice(&body)
        .map_err(|e| format!("Invalid JSON response from Ollama: {e}"))?;
    let content = parsed
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(Value::as_str)
        .or_else(|| parsed.get("response").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Ollama returned an empty message".to_string())?;

    Ok(content.to_string())
}

#[derive(Debug, Clone, Deserialize)]
pub struct AskRequest {
    pub query: String,
    #[serde(default = "default_lang_tr")]
    pub lang: String,
    #[serde(default)]
    pub ollama_url: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub top_k: Option<usize>,
}

fn default_lang_tr() -> String {
    "tr".to_string()
}

#[derive(Debug, Clone, Serialize)]
pub struct AskResponse {
    pub answer: String,
    pub not_in_docs: bool,
    pub used_llm: bool,
    pub fallback_used: bool,
    pub llm_error: Option<String>,
    pub model: String,
    pub sources: Vec<SearchHit>,
}

fn is_english(lang: &str) -> bool {
    lang.trim().eq_ignore_ascii_case("en")
}

fn response_says_not_in_docs(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("belgede yok")
        || lower.contains("belgelerde yok")
        || lower.contains("not in the documentation")
        || lower.contains("not in the docs")
}

fn build_grounded_prompts(query: &str, hits: &[SearchHit], en: bool) -> (String, String) {
    let mut context = String::new();
    for (idx, h) in hits.iter().enumerate() {
        context.push_str(&format!(
            "[{}] {} ({} — {})\n{}\n\n",
            idx + 1,
            h.source_file,
            h.section,
            h.title,
            h.snippet
        ));
    }

    if en {
        let sys = "You are the local DetForge Studio documentation assistant. Answer ONLY using the provided documentation excerpts. Never invent numbers, benchmarks, or features. If the provided excerpts do not contain the answer, respond strictly with: 'Not in the documentation.' Always cite source_file and section.";
        let usr = format!(
            "Question: {query}\n\nDocumentation excerpts:\n{context}\nProvide a concise, grounded answer with source citations."
        );
        (sys.to_string(), usr)
    } else {
        let sys = "Sen yerel DetForge Studio belge asistanısın. YALNIZCA aşağıda verilen belge alıntılarına dayanarak Türkçe yanıt ver. Asla sayı, benchmark veya özellik uydurma. Sorunun yanıtı verilen belgelerde yoksa kesinlikle 'Belgede yok.' de ve tahmin yürütme. Yanıtta kaynak dosya (source_file) ve bölüm adını belirt.";
        let usr = format!(
            "Soru: {query}\n\nBelge alıntıları:\n{context}\nYalnız bu belgelere dayanarak kısa ve kaynaklı yanıt ver."
        );
        (sys.to_string(), usr)
    }
}

fn format_rule_fallback_answer(hits: &[SearchHit], err: &str, en: bool) -> String {
    let mut out = if en {
        format!("Local Ollama unavailable ({err}); showing grounded excerpts from documentation:\n")
    } else {
        format!("Yerel Ollama erişilemedi ({err}); belgelerden doğrudan bulunan ilgili kayıtlar:\n")
    };
    for (idx, h) in hits.iter().enumerate() {
        out.push_str(&format!(
            "\n{}. [{} · {}] {}\n   {}",
            idx + 1,
            h.source_file,
            h.section,
            h.title,
            h.snippet
        ));
    }
    out
}

/// Answers a user query strictly grounded in [`KnowledgeIndex`] (`ML.1` + `ML.2` + `ML.3`).
pub fn answer_question(root: &Path, req: &AskRequest) -> Result<AskResponse, String> {
    let en = is_english(&req.lang);
    let query = req.query.trim();
    let cfg = OllamaConfig {
        url: req
            .ollama_url
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_OLLAMA_URL.to_string()),
        model: req
            .model
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_OLLAMA_MODEL.to_string()),
        timeout_ms: req.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS),
    };

    // Validate loopback even if query yields no hits when an explicit custom URL was passed,
    // so non-loopback SSRF attempts are always rejected immediately.
    if let Some(custom_url) = req.ollama_url.as_deref().filter(|s| !s.trim().is_empty()) {
        validate_loopback_ollama_url(custom_url)?;
    }

    if query.is_empty() {
        return Ok(AskResponse {
            answer: if en {
                "Not in the documentation: please enter a non-empty question.".to_string()
            } else {
                "Belgede yok: lütfen boş olmayan bir soru girin.".to_string()
            },
            not_in_docs: true,
            used_llm: false,
            fallback_used: true,
            llm_error: None,
            model: cfg.model,
            sources: Vec::new(),
        });
    }

    let index = KnowledgeIndex::build_from_root(root)?;
    let top_k = req.top_k.unwrap_or(4).clamp(1, 8);
    let hits: Vec<SearchHit> = index
        .search(query, top_k)
        .into_iter()
        .filter(|h| h.score >= MIN_GROUNDING_SCORE)
        .collect();

    if hits.is_empty() {
        return Ok(AskResponse {
            answer: if en {
                "Not in the documentation: no matching manual, example, or library entry was found for this question.".to_string()
            } else {
                "Belgede yok: bu soru için docs/manual, examples veya library belgelerinde eşleşen kayıt bulunamadı.".to_string()
            },
            not_in_docs: true,
            used_llm: false,
            fallback_used: true,
            llm_error: None,
            model: cfg.model,
            sources: Vec::new(),
        });
    }

    let (sys_prompt, user_prompt) = build_grounded_prompts(query, &hits, en);
    match call_ollama_chat(&cfg, &sys_prompt, &user_prompt) {
        Ok(answer) => {
            let not_in_docs = response_says_not_in_docs(&answer);
            Ok(AskResponse {
                answer,
                not_in_docs,
                used_llm: true,
                fallback_used: false,
                llm_error: None,
                model: cfg.model,
                sources: hits,
            })
        }
        Err(err) => Ok(AskResponse {
            answer: format_rule_fallback_answer(&hits, &err, en),
            not_in_docs: false,
            used_llm: false,
            fallback_used: true,
            llm_error: Some(err),
            model: cfg.model,
            sources: hits,
        }),
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct GuidedStartRequest {
    #[serde(default)]
    pub measurement: String,
    #[serde(default)]
    pub crystal: String,
    #[serde(default)]
    pub sensor: String,
    #[serde(default)]
    pub electronics: String,
    #[serde(default = "default_lang_tr")]
    pub lang: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct GuidedApplyPayload {
    pub kind: String,
    pub gallery_id: String,
    pub target_tab: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct GuidedStartResponse {
    pub gallery_id: String,
    pub title: String,
    pub status: String,
    pub blocked_reason: Option<String>,
    pub target_tab: String,
    pub summary: String,
    pub can_apply: bool,
    pub apply_payload: Option<GuidedApplyPayload>,
    pub fallback_gallery_id: Option<String>,
    pub sources: Vec<SearchHit>,
}

fn find_gallery_entry<'a>(entries: &'a [Value], id: &str) -> Option<&'a Value> {
    entries
        .iter()
        .find(|e| e.get("id").and_then(Value::as_str) == Some(id))
}

/// Rule-based Guided Start wizard (`ML.4`): works offline without Ollama and never
/// mutates the active project — the client applies only on explicit user click.
pub fn guide_start(root: &Path, req: &GuidedStartRequest) -> Result<GuidedStartResponse, String> {
    let en = is_english(&req.lang);
    let gallery_raw = fs::read_to_string(root.join("examples").join("gallery.json"))
        .map_err(|e| format!("Failed reading examples/gallery.json: {e}"))?;
    let gallery_val: Value = serde_json::from_str(&gallery_raw)
        .map_err(|e| format!("Invalid examples/gallery.json: {e}"))?;
    let entries = gallery_val
        .get("entries")
        .and_then(Value::as_array)
        .ok_or_else(|| "examples/gallery.json missing 'entries' array".to_string())?;

    let meas = req.measurement.trim().to_ascii_lowercase();
    let crys = req.crystal.trim().to_ascii_lowercase();
    let sens = req.sensor.trim().to_ascii_lowercase();
    let elec = req.electronics.trim().to_ascii_lowercase();

    let is_nai = crys.contains("nai") || meas.contains("nai");
    let is_labr3 = crys.contains("labr") || meas.contains("labr");
    let is_muon = meas.contains("muon")
        || meas.contains("coinc")
        || crys.contains("ej200")
        || crys.contains("plastic")
        || (sens.contains("pmt") && !crys.contains("lyso") && !is_nai && !is_labr3);

    let chosen_id = if is_nai {
        "nai_cs137"
    } else if is_labr3 {
        "labr3_cs137"
    } else if is_muon {
        "muon_telescope"
    } else {
        "lyso_sipm_tia"
    };

    let entry = find_gallery_entry(entries, chosen_id)
        .ok_or_else(|| format!("Gallery entry '{chosen_id}' missing from examples/gallery.json"))?;
    let status = entry
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("ok")
        .to_string();
    let kind = entry
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("dfproj")
        .to_string();
    let title = entry
        .get(if en { "title_en" } else { "title_tr" })
        .and_then(Value::as_str)
        .unwrap_or(chosen_id)
        .to_string();
    let desc = entry
        .get(if en { "desc_en" } else { "desc_tr" })
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let target_tab = if status == "blocked" {
        "mca".to_string()
    } else if chosen_id == "muon_telescope" || meas.contains("tof") || elec.contains("coinc") {
        "coinc".to_string()
    } else if elec.contains("tia") || elec.contains("spice") {
        "spice".to_string()
    } else if meas.contains("gamma") || meas.contains("spec") || meas.contains("mca") {
        "mca".to_string()
    } else {
        "3d".to_string()
    };

    let blocked_reason = if status == "blocked" {
        entry
            .get(if en {
                "blocked_reason_en"
            } else {
                "blocked_reason_tr"
            })
            .and_then(Value::as_str)
            .map(str::to_string)
    } else {
        None
    };

    let can_apply = status == "ok";
    let apply_payload = if can_apply {
        Some(GuidedApplyPayload {
            kind,
            gallery_id: chosen_id.to_string(),
            target_tab: target_tab.clone(),
        })
    } else {
        None
    };

    let fallback_gallery_id = if !can_apply {
        Some("lyso_sipm_tia".to_string())
    } else {
        None
    };

    let summary = if let Some(ref reason) = blocked_reason {
        if en {
            format!(
                "Matched gallery entry '{title}' is currently blocked ({reason}). Open the Validation tab ('{target_tab}') to inspect dataset/benchmark status, or run 'lyso_sipm_tia' instead."
            )
        } else {
            format!(
                "Eşleşen galeri örneği '{title}' şu anda engelli ({reason}). Durumu görmek için Doğrulama ('{target_tab}') sekmesine geçebilir veya çalışan örnek olarak 'lyso_sipm_tia'yı seçebilirsiniz."
            )
        }
    } else if en {
        format!(
            "Recommended gallery example: '{title}' ({desc}). Target panel: '{target_tab}'. Click Apply to load and run this recommendation."
        )
    } else {
        format!(
            "Önerilen galeri örneği: '{title}' ({desc}). Hedef sekme: '{target_tab}'. Öneriyi uygulamak için 'Uygula' düğmesine tıklayın."
        )
    };

    let search_q = format!("{chosen_id} {meas} {crys} {sens} {elec}");
    let sources = KnowledgeIndex::build_from_root(root)
        .map(|idx| idx.search(&search_q, 3))
        .unwrap_or_default();

    Ok(GuidedStartResponse {
        gallery_id: chosen_id.to_string(),
        title,
        status,
        blocked_reason,
        target_tab,
        summary,
        can_apply,
        apply_payload,
        fallback_gallery_id,
        sources,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::thread;

    fn repo_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn spawn_mock_ollama(reply_content: &str) -> (String, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback mock");
        let port = listener.local_addr().unwrap().port();
        let reply = reply_content.to_string();
        let handle = thread::spawn(move || {
            let (mut conn, _) = listener.accept().expect("accept mock conn");
            let mut req_buf = Vec::new();
            let mut chunk = [0u8; 2048];
            let mut header_end = None;
            let mut content_len = 0usize;
            while let Ok(n) = conn.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                req_buf.extend_from_slice(&chunk[..n]);
                if header_end.is_none() {
                    if let Some(pos) = req_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        header_end = Some(pos + 4);
                        let head = String::from_utf8_lossy(&req_buf[..pos]);
                        for line in head.lines() {
                            if let Some((k, v)) = line.split_once(':') {
                                if k.trim().eq_ignore_ascii_case("content-length") {
                                    content_len = v.trim().parse::<usize>().unwrap_or(0);
                                }
                            }
                        }
                    }
                }
                if let Some(hend) = header_end {
                    if req_buf.len() >= hend + content_len {
                        break;
                    }
                }
            }
            let req_text = String::from_utf8_lossy(&req_buf).to_string();
            let body = serde_json::json!({
                "model": "qwen2.5:7b",
                "message": { "role": "assistant", "content": reply },
                "done": true
            })
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = conn.write_all(resp.as_bytes());
            let _ = conn.flush();
            let _ = conn.shutdown(std::net::Shutdown::Both);
            req_text
        });
        (format!("http://127.0.0.1:{port}"), handle)
    }

    #[test]
    fn loopback_validation_accepts_local_and_rejects_external_hosts() {
        assert!(validate_loopback_ollama_url("http://127.0.0.1:11434").is_ok());
        assert!(validate_loopback_ollama_url("http://localhost:11434/api/chat").is_ok());
        assert!(validate_loopback_ollama_url("http://[::1]:11434").is_ok());

        assert!(validate_loopback_ollama_url("https://127.0.0.1:11434").is_err());
        assert!(validate_loopback_ollama_url("http://example.com:11434").is_err());
        assert!(validate_loopback_ollama_url("http://8.8.8.8:11434").is_err());
        assert!(validate_loopback_ollama_url("http://192.168.1.10:11434").is_err());
    }

    #[test]
    fn ollama_client_works_with_mock_server_and_reports_unreachable_error() {
        let (url, handle) = spawn_mock_ollama("Yanıt: [docs/manual/diagnostics.md] üzerinden.");
        let cfg = OllamaConfig {
            url,
            model: "qwen2.5:7b".to_string(),
            timeout_ms: 2000,
        };
        let out = call_ollama_chat(&cfg, "system test", "user test").expect("mock ollama ok");
        assert!(out.contains("diagnostics.md"));
        let raw_req = handle.join().unwrap();
        assert!(raw_req.starts_with("POST /api/chat HTTP/1.1"));
        assert!(raw_req.contains("qwen2.5:7b"));

        // Closed ephemeral port -> explicit error
        let closed = TcpListener::bind("127.0.0.1:0").unwrap();
        let closed_port = closed.local_addr().unwrap().port();
        drop(closed);
        let err_cfg = OllamaConfig {
            url: format!("http://127.0.0.1:{closed_port}"),
            model: "qwen2.5:7b".to_string(),
            timeout_ms: 500,
        };
        let err = call_ollama_chat(&err_cfg, "s", "u").unwrap_err();
        assert!(err.contains("unreachable") || err.contains("failed"));
    }

    #[test]
    fn answer_question_grounds_sources_falls_back_and_blocks_hallucinations() {
        let root = repo_root();
        let closed = TcpListener::bind("127.0.0.1:0").unwrap();
        let closed_port = closed.local_addr().unwrap().port();
        drop(closed);

        // 1. Known question with offline Ollama -> grounded sources + rule fallback
        let known = answer_question(
            &root,
            &AskRequest {
                query: "SiPM saturation diagnostics bias_mismatch".to_string(),
                lang: "tr".to_string(),
                ollama_url: Some(format!("http://127.0.0.1:{closed_port}")),
                model: None,
                timeout_ms: Some(500),
                top_k: Some(3),
            },
        )
        .expect("known query succeeds with fallback");
        assert!(!known.not_in_docs);
        assert!(!known.used_llm);
        assert!(known.fallback_used);
        assert!(known.llm_error.is_some());
        assert!(!known.sources.is_empty());
        assert!(known.answer.contains("Yerel Ollama erişilemedi"));

        // 2. Out-of-scope query -> strictly "Belgede yok" without calling LLM
        let missing = answer_question(
            &root,
            &AskRequest {
                query: "mars rover espresso kahve tarifi".to_string(),
                lang: "tr".to_string(),
                ollama_url: Some(format!("http://127.0.0.1:{closed_port}")),
                model: None,
                timeout_ms: Some(500),
                top_k: Some(3),
            },
        )
        .expect("missing query handled");
        assert!(missing.not_in_docs);
        assert!(missing.sources.is_empty());
        assert!(missing.answer.contains("Belgede yok"));

        // 3. Mock Ollama receives grounded excerpts & prompt rule
        let (mock_url, handle) = spawn_mock_ollama(
            "Belgeye göre (docs/manual/diagnostics.md) SiPM satürasyonu izlenir.",
        );
        let with_llm = answer_question(
            &root,
            &AskRequest {
                query: "SiPM saturation diagnostics".to_string(),
                lang: "tr".to_string(),
                ollama_url: Some(mock_url),
                model: Some("qwen2.5:7b".to_string()),
                timeout_ms: Some(2000),
                top_k: Some(3),
            },
        )
        .expect("mock llm grounded answer");
        assert!(with_llm.used_llm);
        assert!(!with_llm.fallback_used);
        assert!(!with_llm.not_in_docs);
        assert!(!with_llm.sources.is_empty());
        let raw_req = handle.join().unwrap();
        assert!(raw_req.contains("Belgede yok"));
    }

    #[test]
    fn guided_start_recommends_expected_gallery_and_panels() {
        let root = repo_root();

        let lyso = guide_start(
            &root,
            &GuidedStartRequest {
                measurement: "gamma_spec".to_string(),
                crystal: "lyso".to_string(),
                sensor: "sipm".to_string(),
                electronics: "tia".to_string(),
                lang: "tr".to_string(),
            },
        )
        .expect("lyso guide");
        assert_eq!(lyso.gallery_id, "lyso_sipm_tia");
        assert_eq!(lyso.status, "ok");
        assert_eq!(lyso.target_tab, "spice");
        assert!(lyso.can_apply);
        assert_eq!(lyso.apply_payload.unwrap().gallery_id, "lyso_sipm_tia");

        let muon = guide_start(
            &root,
            &GuidedStartRequest {
                measurement: "muon_coinc".to_string(),
                crystal: "ej200".to_string(),
                sensor: "pmt".to_string(),
                electronics: "coinc".to_string(),
                lang: "en".to_string(),
            },
        )
        .expect("muon guide");
        assert_eq!(muon.gallery_id, "muon_telescope");
        assert_eq!(muon.status, "ok");
        assert_eq!(muon.target_tab, "coinc");
        assert!(muon.can_apply);

        let nai = guide_start(
            &root,
            &GuidedStartRequest {
                measurement: "gamma_spec".to_string(),
                crystal: "nai".to_string(),
                sensor: "pmt".to_string(),
                electronics: "behavioral".to_string(),
                lang: "tr".to_string(),
            },
        )
        .expect("nai guide");
        assert_eq!(nai.gallery_id, "nai_cs137");
        assert_eq!(nai.status, "ok");
        assert!(nai.can_apply);
        assert!(nai.apply_payload.is_some());
        assert!(nai.fallback_gallery_id.is_none());

        let labr3 = guide_start(
            &root,
            &GuidedStartRequest {
                measurement: "gamma_spec".to_string(),
                crystal: "labr3".to_string(),
                sensor: "sipm".to_string(),
                electronics: "behavioral".to_string(),
                lang: "en".to_string(),
            },
        )
        .expect("labr3 guide");
        assert_eq!(labr3.gallery_id, "labr3_cs137");
        assert_eq!(labr3.status, "ok");
        assert!(labr3.can_apply);
    }

    #[test]
    fn guided_start_blocks_entries_marked_blocked() {
        let tmp = std::env::temp_dir().join(format!("df_guide_blocked_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("examples")).unwrap();
        std::fs::write(
            tmp.join("examples").join("gallery.json"),
            r#"{
              "schema": 1,
              "entries": [{
                "id": "nai_cs137",
                "title_tr": "Test Blocked",
                "title_en": "Test Blocked",
                "desc_tr": "Eksik bileşen",
                "desc_en": "Missing component",
                "kind": "dfproj",
                "status": "blocked",
                "blocked_reason_tr": "ENGELLİ: test",
                "blocked_reason_en": "BLOCKED: test"
              }]
            }"#,
        )
        .unwrap();
        let res = guide_start(
            &tmp,
            &GuidedStartRequest {
                measurement: "gamma_spec".to_string(),
                crystal: "nai".to_string(),
                sensor: "pmt".to_string(),
                electronics: "behavioral".to_string(),
                lang: "en".to_string(),
            },
        )
        .expect("blocked guide");
        assert_eq!(res.status, "blocked");
        assert!(!res.can_apply);
        assert!(res.apply_payload.is_none());
        assert_eq!(res.fallback_gallery_id.as_deref(), Some("lyso_sipm_tia"));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
