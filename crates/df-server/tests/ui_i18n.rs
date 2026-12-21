//! UI language check: every translation key used by `ui/` exists in both the TR and EN
//! dictionaries of `ui/app.js`, the two dictionaries have the same keys, and no visible text
//! or title/placeholder in `ui/index.html` bypasses the dictionary.
//!
//! Text that is the same in every language (units, product names, file formats) is marked
//! `translate="no"`; static text the app rewrites later uses `data-i18n-init`.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

fn ui(name: &str) -> String {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../ui")
        .join(name);
    fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// Keys of one language block (`  tr: {` … `  },`) of the I18N object, with duplicates.
fn dict_keys(app: &str, lang: &str) -> (BTreeSet<String>, Vec<String>) {
    let start = app
        .find(&format!("\n  {lang}: {{\n"))
        .unwrap_or_else(|| panic!("no {lang} block"));
    let body = &app[start..];
    let end = body.find("\n  },").expect("block end");
    let mut keys = BTreeSet::new();
    let mut dups = Vec::new();
    for line in body[..end].lines().skip(2) {
        let Some(rest) = line.strip_prefix("    ") else {
            continue;
        };
        let key: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if !key.is_empty() && rest[key.len()..].starts_with(':') && !keys.insert(key.clone()) {
            dups.push(key);
        }
    }
    (keys, dups)
}

/// Double-quoted string literals that directly follow `prefix` (e.g. `t("`).
fn quoted_after(src: &str, prefix: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = src;
    while let Some(i) = rest.find(prefix) {
        let before = rest[..i].chars().next_back();
        rest = &rest[i + prefix.len()..];
        // `foo.t("x")` / `art("x")` are other functions
        if before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.') {
            continue;
        }
        if let Some(end) = rest.find('"') {
            out.push(rest[..end].to_string());
        }
    }
    out
}

/// All double-quoted literals of a JS source.
fn literals(src: &str) -> Vec<String> {
    src.split('"')
        .skip(1)
        .step_by(2)
        .map(str::to_string)
        .collect()
}

#[derive(Debug)]
struct Tag {
    name: String,
    attrs: BTreeMap<String, String>,
    closing: bool,
}

fn parse_tag(raw: &str) -> Tag {
    let closing = raw.starts_with('/');
    let raw = raw.trim_start_matches('/').trim_end_matches('/');
    let name: String = raw
        .chars()
        .take_while(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    let mut attrs = BTreeMap::new();
    let mut s = raw[name.len()..].trim_start();
    while !s.is_empty() {
        let key: String = s
            .chars()
            .take_while(|c| !c.is_whitespace() && *c != '=')
            .collect();
        s = s[key.len()..].trim_start();
        let mut val = String::new();
        if let Some(r) = s.strip_prefix('=') {
            let r = r.trim_start();
            if let Some(q @ ('"' | '\'')) = r.chars().next() {
                let end = r[1..].find(q).map_or(r.len(), |e| e + 1);
                val = r[1..end].to_string();
                s = r.get(end + 1..).unwrap_or("").trim_start();
            } else {
                let end = r.find(char::is_whitespace).unwrap_or(r.len());
                val = r[..end].to_string();
                s = r[end..].trim_start();
            }
        }
        if key.is_empty() {
            break;
        }
        attrs.insert(key.to_ascii_lowercase(), val);
    }
    Tag {
        name,
        attrs,
        closing,
    }
}

const VOID: [&str; 7] = ["input", "br", "img", "meta", "link", "hr", "source"];
const RAW: [&str; 3] = ["script", "style", "svg"];

/// Visible text and title/placeholder attributes of `html` that are neither translated nor
/// marked language-neutral; also every key the markup references.
fn untranslated(html: &str) -> (Vec<String>, BTreeSet<String>) {
    let mut bad = Vec::new();
    let mut used = BTreeSet::new();
    // stack of (tag, exempt)
    let mut stack: Vec<(String, bool)> = Vec::new();
    let mut i = 0;
    let has_word = |s: &str| {
        let mut run = 0;
        s.chars().any(|c| {
            run = if c.is_alphabetic() { run + 1 } else { 0 };
            run >= 3
        })
    };
    let line = |pos: usize| html[..pos].matches('\n').count() + 1;
    while i < html.len() {
        let rest = &html[i..];
        if rest.starts_with("<!--") {
            i += rest.find("-->").map_or(rest.len(), |e| e + 3);
            continue;
        }
        if rest.starts_with("<!") {
            i += rest.find('>').map_or(rest.len(), |e| e + 1);
            continue;
        }
        if let Some(r) = rest.strip_prefix('<') {
            let end = r.find('>').expect("unclosed tag");
            let tag = parse_tag(&r[..end]);
            i += end + 2;
            if tag.closing {
                while let Some((n, _)) = stack.pop() {
                    if n == tag.name {
                        break;
                    }
                }
                continue;
            }
            for k in [
                "data-i18n",
                "data-i18n-init",
                "data-i18n-title",
                "data-i18n-placeholder",
            ] {
                if let Some(v) = tag.attrs.get(k) {
                    used.insert(v.clone());
                }
            }
            let parent_exempt = stack.last().is_some_and(|s| s.1);
            let no_translate = tag.attrs.get("translate").is_some_and(|v| v == "no");
            for (attr, marker) in [
                ("title", "data-i18n-title"),
                ("placeholder", "data-i18n-placeholder"),
            ] {
                if let Some(v) = tag.attrs.get(attr) {
                    let in_head = stack.iter().any(|s| s.0 == "head");
                    if has_word(v)
                        && !tag.attrs.contains_key(marker)
                        && !no_translate
                        && !parent_exempt
                        && !in_head
                    {
                        bad.push(format!("line {}: <{}> {attr}=\"{v}\"", line(i), tag.name));
                    }
                }
            }
            if RAW.contains(&tag.name.as_str()) {
                let close = format!("</{}", tag.name);
                i += html[i..].find(&close).unwrap_or(html.len() - i);
                continue;
            }
            if VOID.contains(&tag.name.as_str()) || r[..end].ends_with('/') {
                continue;
            }
            let exempt = parent_exempt
                || no_translate
                || tag.attrs.contains_key("data-i18n")
                || tag.attrs.contains_key("data-i18n-init")
                || matches!(tag.name.as_str(), "code" | "head" | "title");
            stack.push((tag.name, exempt));
            continue;
        }
        let end = rest.find('<').unwrap_or(rest.len());
        let text = rest[..end].trim();
        if !text.is_empty() && has_word(text) && !stack.last().is_some_and(|s| s.1) {
            bad.push(format!(
                "line {}: <{}> \"{text}\"",
                line(i),
                stack.last().map_or("", |s| s.0.as_str())
            ));
        }
        i += end;
    }
    (bad, used)
}

#[test]
fn tr_and_en_dictionaries_have_the_same_keys() {
    let app = ui("app.js");
    let (tr, dup_tr) = dict_keys(&app, "tr");
    let (en, dup_en) = dict_keys(&app, "en");
    assert!(
        tr.len() > 300,
        "TR dictionary not found ({} keys)",
        tr.len()
    );
    assert!(dup_tr.is_empty(), "duplicate TR keys: {dup_tr:?}");
    assert!(dup_en.is_empty(), "duplicate EN keys: {dup_en:?}");
    let only_tr: Vec<_> = tr.difference(&en).collect();
    let only_en: Vec<_> = en.difference(&tr).collect();
    assert!(
        only_tr.is_empty() && only_en.is_empty(),
        "missing in EN: {only_tr:?}; missing in TR: {only_en:?}"
    );
}

#[test]
fn every_used_key_exists() {
    let app = ui("app.js");
    let html = ui("index.html");
    let (keys, _) = dict_keys(&app, "tr");
    let (_, mut used) = untranslated(&html);
    for p in ["t(\"", "tf(\""] {
        used.extend(quoted_after(&app, p));
    }
    // fem.js / analysis.js: tr("key") and key-shaped literals (femX / anX) that are no element id
    let ids: BTreeSet<String> = html
        .split(" id=\"")
        .skip(1)
        .filter_map(|s| s.split('"').next())
        .map(str::to_string)
        .collect();
    for f in ["fem.js", "analysis.js"] {
        let src = ui(f);
        used.extend(quoted_after(&src, "tr(\""));
        used.extend(literals(&src).into_iter().filter(|l| {
            let key_shaped = (l.starts_with("fem") || l.starts_with("an"))
                && l.chars()
                    .nth(if l.starts_with("fem") { 3 } else { 2 })
                    .is_some_and(|c| c.is_ascii_uppercase())
                && l.chars().all(|c| c.is_ascii_alphanumeric());
            key_shaped && !ids.contains(l)
        }));
    }
    used.extend(quoted_after(&ui("cad3d.js"), "tr(\""));
    let missing: Vec<_> = used.iter().filter(|k| !keys.contains(*k)).collect();
    assert!(
        missing.is_empty(),
        "keys used by ui/ but not in I18N: {missing:?}"
    );
}

#[test]
fn index_html_has_no_untranslated_text() {
    let (bad, _) = untranslated(&ui("index.html"));
    assert!(
        bad.is_empty(),
        "{} untranslated node(s) in ui/index.html (add data-i18n, data-i18n-title/-placeholder, \
         or translate=\"no\" for language-neutral text):\n{}",
        bad.len(),
        bad.join("\n")
    );
}

#[test]
fn checker_flags_plain_text_and_accepts_marked_text() {
    let (bad, used) = untranslated(
        r#"<div><span>Hello</span><b data-i18n="k1">Merhaba</b><i translate="no">PNG <u>CSV</u></i>
           <input placeholder="auto"><input placeholder="x" data-i18n-placeholder="k2">
           <script>const a = "<p>not text</p>";</script><code>raw</code> 1.5 mV</div>"#,
    );
    assert_eq!(bad.len(), 2, "{bad:?}");
    assert!(bad[0].contains("Hello") && bad[1].contains("placeholder=\"auto\""));
    assert_eq!(used, ["k1", "k2"].iter().map(|s| s.to_string()).collect());
}

#[test]
fn no_dead_buttons_and_every_tab_has_panel() {
    let html = ui("index.html");
    let js_bundle = [
        ui("app.js"),
        ui("fem.js"),
        ui("analysis.js"),
        ui("cad3d.js"),
        ui("pcb.js"),
    ]
    .join("\n");

    let mut all_ids = BTreeSet::new();
    let mut dup_ids = Vec::new();
    let mut dead_buttons = Vec::new();
    let mut tab_names = Vec::new();
    let mut sub_names = Vec::new();
    let mut button_count = 0usize;

    let mut i = 0usize;
    while i < html.len() {
        let rest = &html[i..];
        if rest.starts_with("<!--") {
            i += rest.find("-->").map_or(rest.len(), |e| e + 3);
            continue;
        }
        if let Some(r) = rest.strip_prefix('<') {
            let end = r.find('>').expect("unclosed tag");
            let tag = parse_tag(&r[..end]);
            i += end + 2;
            if tag.closing {
                continue;
            }
            if let Some(id) = tag.attrs.get("id") {
                if !all_ids.insert(id.clone()) {
                    dup_ids.push(id.clone());
                }
            }
            if tag.name == "button" {
                button_count += 1;
                if let Some(id) = tag.attrs.get("id") {
                    let wired_dollar = js_bundle.contains(&format!("$(\"{id}\")"));
                    let wired_get_el = js_bundle.contains(&format!("getElementById(\"{id}\")"));
                    if !(wired_dollar || wired_get_el) {
                        dead_buttons.push(format!("button#{id} has no JS handler reference"));
                    }
                } else if let Some(tab) = tag.attrs.get("data-tab") {
                    tab_names.push(tab.clone());
                } else if let Some(sub) = tag.attrs.get("data-sub") {
                    sub_names.push(sub.clone());
                } else if tag.attrs.contains_key("data-comp-preset") {
                    // Wired via document.querySelectorAll("[data-comp-preset]").
                } else {
                    dead_buttons.push(format!("unidentified <button> with attrs {:?}", tag.attrs));
                }
            }
            continue;
        }
        i += rest.find('<').unwrap_or(rest.len());
    }

    assert!(
        button_count >= 50,
        "expected >= 50 buttons, found {button_count}"
    );
    assert!(dup_ids.is_empty(), "duplicate HTML ids: {dup_ids:?}");
    assert!(
        dead_buttons.is_empty(),
        "dead or unwired buttons in ui/index.html:\n{}",
        dead_buttons.join("\n")
    );
    assert!(
        tab_names.contains(&"daq".to_string()),
        "missing daq tab button"
    );
    assert!(
        tab_names.contains(&"radiation".to_string()),
        "missing radiation tab button"
    );
    assert!(
        tab_names.contains(&"neutron".to_string()),
        "missing neutron tab button"
    );
    assert!(
        tab_names.contains(&"spectro".to_string()),
        "missing spectro tab button"
    );
    for tab in &tab_names {
        let panel_id = format!("tab-{tab}");
        assert!(
            all_ids.contains(&panel_id),
            "tab button data-tab=\"{tab}\" missing panel id=\"{panel_id}\""
        );
    }
    for sub in &sub_names {
        let panel_id = format!("anSub-{sub}");
        assert!(
            all_ids.contains(&panel_id),
            "subtab data-sub=\"{sub}\" missing panel id=\"{panel_id}\""
        );
    }
}

fn has_turkish_char(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(
            c,
            'ı' | 'İ' | 'ş' | 'Ş' | 'ğ' | 'Ğ' | 'ü' | 'Ü' | 'ö' | 'Ö' | 'ç' | 'Ç'
        )
    })
}

#[test]
fn en_dictionary_has_no_turkish_characters() {
    let app = ui("app.js");
    let start = app.find("\n  en: {\n").expect("en block");
    let body = &app[start..];
    let end = body.find("\n  },").expect("en block end");
    let mut bad = Vec::new();
    for (idx, line) in body[..end].lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with("//") {
            continue;
        }
        if has_turkish_char(trimmed) {
            bad.push(format!("en block +{idx}: {trimmed}"));
        }
    }
    assert!(
        bad.is_empty(),
        "Turkish characters found inside I18N.en:\n{}",
        bad.join("\n")
    );
}

#[test]
fn builtin_analysis_templates_have_en_translations() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let tpl_dir = root.join("analysis/templates");
    let analysis_js = ui("analysis.js");
    let app = ui("app.js");
    let (en_keys, _) = dict_keys(&app, "en");
    let mut checked_templates = 0usize;
    let mut checked_settings = 0usize;
    for entry in fs::read_dir(&tpl_dir).expect("analysis/templates dir") {
        let dir = entry.unwrap().path();
        if !dir.is_dir() {
            continue;
        }
        let meta_path = dir.join("template.json");
        let raw = fs::read_to_string(&meta_path).unwrap();
        let meta: serde_json::Value = serde_json::from_str(&raw).unwrap();
        let id = meta["id"].as_str().unwrap();
        assert!(
            analysis_js.contains(&format!("{id}:")) || analysis_js.contains(&format!("\"{id}\":")),
            "built-in template '{id}' missing from BUILTIN_TPL_I18N in ui/analysis.js"
        );
        checked_templates += 1;
        if let Some(settings) = meta["settings"].as_object() {
            for k in settings.keys() {
                assert!(
                    analysis_js.contains(&format!("{k}:")),
                    "setting '{k}' of template '{id}' missing from BUILTIN_SETTING_I18N in ui/analysis.js"
                );
                checked_settings += 1;
            }
        }
    }
    assert!(checked_templates >= 5, "expected >= 5 built-in templates");
    assert!(checked_settings >= 10, "expected >= 10 template settings");
    // Every anTpl* key referenced in ui/analysis.js must exist in I18N.en.
    for lit in literals(&analysis_js) {
        if lit.starts_with("anTpl") {
            assert!(
                en_keys.contains(&lit),
                "analysis template key '{lit}' missing from I18N.en"
            );
        }
    }
}

#[test]
fn ui_scripts_have_no_unguarded_turkish_strings() {
    for file in ["analysis.js", "fem.js", "cad3d.js"] {
        let src = ui(file);
        for (i, line) in src.lines().enumerate() {
            let t = line.trim();
            if t.starts_with("//") || t.starts_with('*') || t.starts_with("/*") {
                continue;
            }
            assert!(
                !has_turkish_char(t),
                "Turkish character in ui/{file} line {}: {t}",
                i + 1
            );
        }
    }
    // In ui/app.js, outside the I18N.tr block and localizeDiagnosticItem() TR branch,
    // verify known previously-leaked Turkish phrases are gone.
    let app = ui("app.js");
    let tr_start = app.find("\n  tr: {\n").expect("tr block");
    let tr_end = tr_start + app[tr_start..].find("\n  },").expect("tr block end");
    let after_tr = &app[tr_end..];
    for forbidden in [
        "Desteklenen dosya türleri",
        "Shape / Şekil",
        "Unit / Birim",
        "Donanım CSV yüklendi",
        "Kataloğa eklendi",
        "HV Plato CSV",
        "CHANGELOG.md bulunamadı",
        "Sürüm bilgisi alınamadı",
    ] {
        assert!(
            !after_tr.contains(forbidden),
            "hardcoded Turkish string '{forbidden}' still present in ui/app.js outside I18N.tr"
        );
    }
}

#[test]
fn default_language_uses_navigator_and_safe_local_storage() {
    let app = ui("app.js");
    assert!(
        app.contains("function detectInitialLang()"),
        "expected detectInitialLang() helper in ui/app.js"
    );
    assert!(
        app.contains("navigator.language") && app.contains("startsWith(\"tr\")"),
        "default language must follow navigator.language.startsWith(\"tr\")"
    );
    // Every localStorage access must be inside a try block (embedded preview safety).
    for (idx, line) in app.lines().enumerate() {
        if line.contains("localStorage.") {
            let start = idx.saturating_sub(3);
            let window: String = app
                .lines()
                .skip(start)
                .take(idx - start + 1)
                .collect::<Vec<_>>()
                .join("\n");
            assert!(
                window.contains("try {"),
                "localStorage call on line {} must be guarded by try/catch",
                idx + 1
            );
        }
    }
}

#[test]
fn experimental_badges_and_hidden_validation_tab_match_maturity_policy() {
    let html = ui("index.html");
    // Validation ("bench") tab is hidden in the public UI.
    assert!(
        !html.contains("data-tab=\"bench\"") && !html.contains("id=\"tab-bench\""),
        "bench (Validation) tab must be hidden in the public UI"
    );

    // 3D tab stays core (only its CAD feature tree carries an inline experimental badge).
    let tab3d_line = html
        .lines()
        .find(|l| l.contains("data-tab=\"3d\""))
        .expect("3d tab button");
    assert!(
        !tab3d_line.contains("tab-exp-badge"),
        "3d tab must stay core without a tab-level experimental badge"
    );
    let ft_start = html
        .find("id=\"featureTreePanel\"")
        .expect("featureTreePanel");
    let ft_slice = &html[ft_start..(ft_start + 500).min(html.len())];
    assert!(
        ft_slice.contains("tab-exp-badge") && ft_slice.contains("cadExpNote"),
        "CAD feature tree panel must include inline experimental badge and note"
    );

    // Approved experimental tabs carry the experimental badge and tooltip key.
    for tab in [
        "field",
        "chain",
        "suite",
        "fem",
        "optuq",
        "imaging",
        "radiation",
        "neutron",
        "spectro",
        "pcb",
    ] {
        let needle = format!("data-tab=\"{tab}\"");
        let line = html
            .lines()
            .find(|l| l.contains(&needle))
            .unwrap_or_else(|| panic!("missing tab button {tab}"));
        assert!(
            line.contains("tab-exp-badge")
                && line.contains("ttlExpModel")
                && line.contains(">experimental<"),
            "experimental tab '{tab}' missing badge or tooltip: {line}"
        );
    }
}
