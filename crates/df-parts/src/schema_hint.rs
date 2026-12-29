//! Short, bounded description of a JSON value that did not have the expected shape: the keys
//! actually received plus a clipped sample. Used in error texts and notes so the parser can
//! be corrected against the REAL schema instead of a guessed one.

use serde_json::Value;

const MAX_KEYS: usize = 24;
const MAX_SAMPLE_CHARS: usize = 300;

/// First `max` characters, control characters replaced, `…` when something was cut.
pub fn clip(s: &str, max: usize) -> String {
    let mut o: String = s
        .chars()
        .take(max)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if s.chars().nth(max).is_some() {
        o.push('…');
    }
    o
}

/// Object keys (clipped, at most 24); empty for anything that is not an object.
pub fn keys(v: &Value) -> Vec<String> {
    v.as_object()
        .map(|o| o.keys().take(MAX_KEYS).map(|k| clip(k, 40)).collect())
        .unwrap_or_default()
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "sayı",
        Value::String(_) => "metin",
        Value::Array(_) => "dizi",
        Value::Object(_) => "nesne",
    }
}

/// `tür: nesne; gelen anahtarlar: [..]; örnek: {..}`
pub fn describe(v: &Value) -> String {
    format!(
        "tür: {}; gelen anahtarlar: {:?}; örnek: {}",
        type_name(v),
        keys(v),
        clip(&v.to_string(), MAX_SAMPLE_CHARS)
    )
}

/// `yol=değer` for every http(s) text in the value (at most `max`), `shape` arrays skipped.
/// Tells where a link lives when the expected field is empty.
pub fn links(v: &Value, max: usize) -> Vec<String> {
    fn walk(v: &Value, path: &str, max: usize, out: &mut Vec<String>) {
        if out.len() >= max {
            return;
        }
        match v {
            Value::String(s) if s.starts_with("http") || s.starts_with("//") => {
                out.push(format!("{path}={}", clip(s, 120)));
            }
            Value::Object(o) => {
                for (k, x) in o.iter().filter(|(k, _)| *k != "shape") {
                    walk(x, &format!("{path}/{}", clip(k, 40)), max, out);
                }
            }
            Value::Array(a) => {
                for (i, x) in a.iter().enumerate() {
                    walk(x, &format!("{path}/{i}"), max, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(v, "", max, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn describes_keys_and_clips_the_sample() {
        let d = describe(&json!({"foo": "x".repeat(5000), "bar": 1}));
        assert!(d.contains("foo") && d.contains("bar") && d.contains('…'));
        assert!(d.chars().count() < 450, "{}", d.len());
        assert!(describe(&json!([1])).contains("dizi"));
        assert_eq!(clip("a\nb", 10), "a b");
        assert_eq!(clip("şşş", 2), "şş…");
    }

    #[test]
    fn links_report_paths_without_shape_text() {
        let v = json!({"a": {"url": "https://example.org/x"}, "shape": ["https://example.org/no"], "b": ["http://example.org/y"]});
        assert_eq!(
            links(&v, 8),
            ["/a/url=https://example.org/x", "/b/0=http://example.org/y"]
        );
        assert_eq!(links(&v, 1).len(), 1);
    }
}
