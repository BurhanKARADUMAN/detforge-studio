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

/// UTF-8 safe byte window starting at `start` (snapped down to a char boundary)
/// and spanning at most `max_bytes` bytes (snapped down to a char boundary).
fn safe_byte_window(src: &str, start: usize, max_bytes: usize) -> &str {
    let mut s = start.min(src.len());
    while s > 0 && !src.is_char_boundary(s) {
        s -= 1;
    }
    let mut end = s.saturating_add(max_bytes).min(src.len());
    while end > s && !src.is_char_boundary(end) {
        end -= 1;
    }
    &src[s..end]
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
    // (file, key prefix): the key-shaped literal is `<prefix><Upper>...`
    for (f, prefix) in [
        ("fem.js", "fem"),
        ("analysis.js", "an"),
        ("pcb.js", "pcb"),
        ("chain_flow.js", "cf"),
        ("panels.js", "panel"),
        ("pcb/parts.js", "parts"),
        ("pcb/parts_manual.js", "parts"),
    ] {
        let src = ui(f);
        used.extend(quoted_after(&src, "tr(\""));
        used.extend(literals(&src).into_iter().filter(|l| {
            let key_shaped = l.starts_with(prefix)
                && l.chars()
                    .nth(prefix.len())
                    .is_some_and(|c| c.is_ascii_uppercase())
                && l.chars().all(|c| c.is_ascii_alphanumeric());
            key_shaped && !ids.contains(l)
        }));
    }
    // pcb.js also names keys that way for buttons (btnPcb...) and its i18n-title attributes
    for l in literals(&ui("pcb.js")) {
        if l.starts_with("btnPcb")
            && l.chars().all(|c| c.is_ascii_alphanumeric())
            && !ids.contains(&l)
        {
            used.insert(l);
        }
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
        ui("chain_flow.js"),
        ui("pcb/parts.js"),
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
    for file in [
        "analysis.js",
        "fem.js",
        "cad3d.js",
        "pcb.js",
        "chain_flow.js",
        "panels.js",
        "pcb/parts.js",
        "pcb/parts_manual.js",
        "pcb/preview.js",
        "pcb/realistic.js",
        "pcb/view3d.js",
    ] {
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
    let ft_slice = safe_byte_window(&html, ft_start, 500);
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

#[test]
fn dy2_ui_invariants_hold() {
    let html = ui("index.html");
    let app = ui("app.js");

    // (1) Setup inputs must not carry hardcoded default values in index.html.
    for id in [
        "inpUcmpCrystal",
        "inpUcmpSensor",
        "inpUcmpBias",
        "inpUcmpTemp",
    ] {
        let needle = format!("id=\"{id}\"");
        let line = html
            .lines()
            .find(|l| l.contains(&needle))
            .unwrap_or_else(|| panic!("missing setup input {id}"));
        assert!(
            !line.contains("value=\""),
            "setup input {id} must stay empty without a hardcoded value: {line}"
        );
    }

    // (2) T_op unit parsing and 200-400 K range enforcement live in ucmpProjectTempC.
    let temp_start = app
        .find("function ucmpProjectTempC(")
        .expect("ucmpProjectTempC");
    let temp_end = temp_start
        + app[temp_start..]
            .find("\n}\n")
            .expect("ucmpProjectTempC end");
    let temp_slice = &app[temp_start..temp_end];
    assert!(
        temp_slice.contains("warn: \"unit\"")
            && temp_slice.contains("k >= 200 && k <= 400")
            && temp_slice.contains("warn: \"range\""),
        "ucmpProjectTempC must reject ambiguous units and temperatures outside 200-400 K"
    );

    // (3) Demo mode checkbox starts unchecked, export buttons disabled by default, and demo label exists.
    let demo_line = html
        .lines()
        .find(|l| l.contains("id=\"chkUqBudgetDemo\""))
        .expect("chkUqBudgetDemo");
    assert!(
        !demo_line.contains("checked"),
        "chkUqBudgetDemo must not be checked by default: {demo_line}"
    );
    for btn_id in ["btnUqBudgetExportJson", "btnUqBudgetExportPng"] {
        let needle = format!("id=\"{btn_id}\"");
        let line = html
            .lines()
            .find(|l| l.contains(&needle))
            .unwrap_or_else(|| panic!("missing export button {btn_id}"));
        assert!(
            line.contains("disabled"),
            "UQ export button {btn_id} must start disabled: {line}"
        );
    }
    assert!(
        app.contains("detforge_uncertainty_budget${b.demo_input ? \"_DEMO\" : \"\"}.json")
            && app.contains(
                "detforge_uncertainty_budget${lastUqBudget.demo_input ? \"_DEMO\" : \"\"}.png"
            ),
        "demo exports (JSON and PNG) must carry explicit demo labelling"
    );

    // (4) resolution_budget and parameters derive from the same source in buildUqBudgetPayload.
    let payload_start = app
        .find("function buildUqBudgetPayload(")
        .expect("buildUqBudgetPayload");
    let payload_end = payload_start
        + app[payload_start..]
            .find("\n}\n")
            .expect("buildUqBudgetPayload end");
    let payload_slice = &app[payload_start..payload_end];
    assert!(
        payload_slice.contains("const pick = (name, fb) =>")
            && payload_slice.contains("if (demo)")
            && payload_slice.contains("sensor_gain: pick("),
        "buildUqBudgetPayload must align resolution_budget with parameter rows and isolate demo vs run"
    );

    // (5) Synchronization precedes computation, and overlapping requests are queued rather than dropped.
    assert!(
        app.contains("function uqBudgetSyncThenRun(")
            && app.contains("uqBudgetPending = true;")
            && app.contains("uqBudgetPendingSync = true;")
            && app.contains("uqBudgetPendingForceSync = true;")
            && app.contains("if (uqBudgetPending)"),
        "UQ sync-before-run and pending request coalescing must be present"
    );
    let run_uq_start = app
        .find("async function runUqBudgetUi(")
        .expect("runUqBudgetUi");
    let run_uq_end = run_uq_start
        + app[run_uq_start..]
            .find("\n// Open the Opt&UQ tab")
            .expect("runUqBudgetUi end");
    let run_uq_slice = &app[run_uq_start..run_uq_end];
    let in_flight_pos = run_uq_slice
        .find("uqBudgetInFlight = true;")
        .expect("uqBudgetInFlight guard");
    let await_sync_pos = run_uq_slice
        .find("await syncUqBudgetFromActiveRun()")
        .expect("awaited syncUqBudgetFromActiveRun");
    let fetch_pos = run_uq_slice
        .find("fetch(\"/api/uncertainty-budget\"")
        .expect("uncertainty-budget fetch");
    assert!(
        in_flight_pos < await_sync_pos && await_sync_pos < fetch_pos,
        "runUqBudgetUi must lock in-flight state, await syncUqBudgetFromActiveRun(), and only then fetch"
    );
    let mca_btn_start = app
        .find("$(\"btnMcaOpenUqBudget\")?.addEventListener(\"click\"")
        .expect("btnMcaOpenUqBudget handler");
    let mca_btn_end = mca_btn_start
        + app[mca_btn_start..]
            .find("\n  });")
            .expect("btnMcaOpenUqBudget handler end");
    let mca_btn_slice = &app[mca_btn_start..mca_btn_end];
    assert!(
        mca_btn_slice.contains("uqBudgetSyncThenRun(")
            && !mca_btn_slice.contains("syncUqBudgetFromActiveRun(")
            && !mca_btn_slice.contains("runUqBudgetUi("),
        "btnMcaOpenUqBudget must route through uqBudgetSyncThenRun() instead of bypassing the queue: {mca_btn_slice}"
    );

    // (6) Strict validation without silent clipping and null-safe toFixed helpers.
    assert!(
        app.contains("function validateUqInputs(")
            && app.contains("function uqFx(")
            && app.contains("function ucmpFx("),
        "strict UQ validator and null-safe formatters must be present"
    );

    // (7) Single sign rule (Meas - Sim / Olcum - Sim), no 'adet'/'cnt' on log axis, and empty charts without axes.
    let extract_val = |block: &str, key: &str| -> String {
        let pat = format!("    {key}: \"");
        let i = block
            .find(&pat)
            .unwrap_or_else(|| panic!("missing key {key}"));
        let rest = &block[i + pat.len()..];
        let end = rest.find('"').expect("closing quote");
        rest[..end].to_string()
    };
    let tr_start = app.find("\n  tr: {\n").expect("tr block");
    let tr_end = tr_start + app[tr_start..].find("\n  },").expect("tr end");
    let tr_block = &app[tr_start..tr_end];
    let en_start = app.find("\n  en: {\n").expect("en block");
    let en_end = en_start + app[en_start..].find("\n  },").expect("en end");
    let en_block = &app[en_start..en_end];

    let log_tr = extract_val(tr_block, "ucmpAxisLogCounts");
    let log_en = extract_val(en_block, "ucmpAxisLogCounts");
    assert!(
        !log_tr.to_lowercase().contains("adet") && !log_tr.to_lowercase().contains("cnt"),
        "TR log Y-axis label must not include count units: {log_tr}"
    );
    assert!(
        !log_en.to_lowercase().contains("adet") && !log_en.to_lowercase().contains("cnt"),
        "EN log Y-axis label must not include count units: {log_en}"
    );
    for key in [
        "ucmpMetricPeak",
        "ucmpMetricFwhm",
        "ucmpResidTitle",
        "ucmpAxisPull",
    ] {
        let v_tr = extract_val(tr_block, key);
        let v_en = extract_val(en_block, key);
        assert!(
            v_tr.contains("Ölçüm") && !v_tr.contains("Sim − Ölçüm") && !v_tr.contains("Sim−Ölçüm"),
            "TR {key} must use consistent Olcum - Sim sign rule: {v_tr}"
        );
        assert!(
            (v_en.contains("Meas") || v_en.contains("Measured"))
                && !v_en.contains("Sim − Meas")
                && !v_en.contains("Sim−Meas"),
            "EN {key} must use consistent Meas - Sim sign rule: {v_en}"
        );
    }

    let empty_ucmp_start = app
        .find("function drawUserCompareEmpty(")
        .expect("drawUserCompareEmpty");
    let empty_ucmp_end = empty_ucmp_start
        + app[empty_ucmp_start..]
            .find("\n}\n")
            .expect("drawUserCompareEmpty end");
    let empty_ucmp = &app[empty_ucmp_start..empty_ucmp_end];
    assert!(
        empty_ucmp.contains("canvas.dataset.empty = \"1\"")
            && !empty_ucmp.contains("drawGrid(")
            && !empty_ucmp.contains("drawNiceXAxis(")
            && !empty_ucmp.contains("drawNiceYAxis("),
        "drawUserCompareEmpty must not draw grid or axes that look like data"
    );

    let uq_chart_start = app
        .find("function drawUqBudgetBarChart(")
        .expect("drawUqBudgetBarChart");
    let uq_empty_end = uq_chart_start
        + app[uq_chart_start..]
            .find("c.dataset.empty = \"0\"")
            .expect("uq empty branch end");
    let uq_empty = &app[uq_chart_start..uq_empty_end];
    assert!(
        uq_empty.contains("c.dataset.empty = \"1\"")
            && !uq_empty.contains("drawGrid(")
            && !uq_empty.contains("drawNiceXAxis("),
        "drawUqBudgetBarChart empty state must not draw grid or axes"
    );
}

#[test]
fn gd0_ui_bias_unit_and_null_number_guards_hold() {
    let app = ui("app.js");

    // (1) ucmpProjectBiasV must check and convert biasR.unit (V / kV / mV / uV) and reject unknown/ambiguous units.
    let bias_start = app
        .find("function ucmpProjectBiasV(")
        .expect("ucmpProjectBiasV");
    let bias_end = bias_start
        + app[bias_start..]
            .find("\n}\n")
            .expect("ucmpProjectBiasV end");
    let bias_slice = &app[bias_start..bias_end];
    assert!(
        bias_slice.contains("r.unit")
            && bias_slice.contains("u === \"kv\"")
            && bias_slice.contains("u === \"mv\"")
            && bias_slice.contains("rawUnit === \"MV\"")
            && bias_slice.contains("warn: \"unit\""),
        "ucmpProjectBiasV must validate/convert bias parameter units and reject unsupported units"
    );

    let setup_start = app
        .find("function ucmpComputeActiveSetup(")
        .expect("ucmpComputeActiveSetup");
    let setup_end = setup_start
        + app[setup_start..]
            .find("\n}\n")
            .expect("ucmpComputeActiveSetup end");
    let setup_slice = &app[setup_start..setup_end];
    assert!(
        setup_slice.contains("ucmpProjectBiasV(proj)")
            && !setup_slice.contains("strictProjectNumber(proj?.sensor?.bias_v"),
        "ucmpComputeActiveSetup must route bias reading through ucmpProjectBiasV(proj)"
    );

    // (2) strictFiniteNumber must guard against JS Number(null) === 0 and Number(\"\") === 0.
    let num_start = app
        .find("function strictFiniteNumber(")
        .expect("strictFiniteNumber");
    let num_end = num_start
        + app[num_start..]
            .find("\n}\n")
            .expect("strictFiniteNumber end");
    let num_slice = &app[num_start..num_end];
    assert!(
        num_slice.contains("v == null")
            && num_slice.contains("v.trim() === \"\"")
            && num_slice.contains("Number.isFinite("),
        "strictFiniteNumber must reject null and blank strings before Number()"
    );

    // Match a bare JS call like `Number(...)` without false-matching `strictFiniteNumber(...)`.
    let contains_bare_call = |src: &str, call: &str| -> bool {
        src.match_indices(call).any(|(idx, _)| {
            idx == 0
                || (!src.as_bytes()[idx - 1].is_ascii_alphanumeric()
                    && src.as_bytes()[idx - 1] != b'_'
                    && src.as_bytes()[idx - 1] != b'$')
        })
    };
    assert!(!contains_bare_call("strictFiniteNumber(x)", "Number(x)"));
    assert!(contains_bare_call("const q = Number(x);", "Number(x)"));
    assert!(contains_bare_call(
        "Number.isFinite(Number(x))",
        "Number(x)"
    ));

    let rows_start = app
        .find("function uqRowsFromActiveRun(")
        .expect("uqRowsFromActiveRun");
    let rows_end = rows_start
        + app[rows_start..]
            .find("\n}\n")
            .expect("uqRowsFromActiveRun end");
    let rows_slice = &app[rows_start..rows_end];
    assert!(
        rows_slice.contains("strictFiniteNumber(a.mean_charge_pc)")
            && rows_slice.contains("strictFiniteNumber(a.baseline_noise_rms_mv)")
            && !contains_bare_call(rows_slice, "Number(a.mean_charge_pc)")
            && !contains_bare_call(rows_slice, "Number(a.baseline_noise_rms_mv)"),
        "uqRowsFromActiveRun must use strictFiniteNumber for mean_charge_pc and baseline_noise_rms_mv"
    );

    let render_start = app
        .find("function renderUqBudgetParamRows(")
        .expect("renderUqBudgetParamRows");
    let render_end = render_start
        + app[render_start..]
            .find("\n}\n")
            .expect("renderUqBudgetParamRows end");
    let render_slice = &app[render_start..render_end];
    assert!(
        render_slice.contains("strictFiniteNumber(r.nominal)")
            && render_slice.contains("strictFiniteNumber(r.unc)")
            && !render_slice.contains("Number.isFinite(Number(r.nominal))")
            && !render_slice.contains("Number.isFinite(Number(r.unc))")
            && !contains_bare_call(render_slice, "Number(r.nominal)")
            && !contains_bare_call(render_slice, "Number(r.unc)"),
        "renderUqBudgetParamRows must use strictFiniteNumber for r.nominal and r.unc"
    );
}

#[test]
fn yn2_optuq_sobol_naming_and_docs_match() {
    let html = ui("index.html");
    let app = ui("app.js");

    // 1. UI #numOptuqRho defaults to 0 (independent) and allows 0..0.95.
    assert!(
        html.contains(r#"id="numOptuqRho" min="0" max="0.95" step="0.05" value="0""#),
        "#numOptuqRho must default to 0 with min=0 so independent Sobol runs from the UI"
    );

    // 2. UI TR/EN dictionaries and HTML fallback share exact Saltelli/Jansen Sobol naming.
    let mode_label = "MC UQ (Sobol · Saltelli/Jansen)";
    let kpi_label = "Sobol S₁ / S_T (Saltelli/Jansen)";
    assert!(
        html.contains(mode_label),
        "index.html optuqModeUq fallback must use '{mode_label}'"
    );
    assert!(
        app.matches(&format!(r#"optuqModeUq: "{mode_label}""#))
            .count()
            == 2,
        "both TR and EN dictionaries must define optuqModeUq as '{mode_label}'"
    );
    assert!(
        app.matches(&format!(r#"optuqKpiSobol: "{kpi_label}""#))
            .count()
            == 2,
        "both TR and EN dictionaries must define optuqKpiSobol as '{kpi_label}'"
    );

    // 3. renderOptuqSummary reads sobol_first, sobol_total, sobol_estimator, and warnings.
    let sum_start = app
        .find("function renderOptuqSummary(")
        .expect("renderOptuqSummary");
    let sum_end = sum_start
        + app[sum_start..]
            .find("\n}\n")
            .expect("renderOptuqSummary end");
    let sum_slice = &app[sum_start..sum_end];
    for needle in [
        "r.sobol_first",
        "r.sobol_total",
        "r.sobol_estimator",
        "r.warnings",
    ] {
        assert!(
            sum_slice.contains(needle),
            "renderOptuqSummary must read {needle}"
        );
    }

    // 4. Both TR and EN manuals document the same API/UI names and deprecated mean_fix_ratio.
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    for rel in [
        "docs/manual/optimizasyon-uq.md",
        "docs/manual/en/optimization-uq.md",
    ] {
        let p = root.join(rel);
        let doc = fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
        for needle in [
            mode_label,
            kpi_label,
            "saltelli_jansen",
            "sobol_first",
            "sobol_total",
            "mean_fix_ratio",
            "deprecated",
        ] {
            assert!(
                doc.contains(needle),
                "{rel} must document '{needle}' consistently with API and UI"
            );
        }
    }
}

#[test]
fn yn3_validation_status_ui_invariants_hold() {
    let html = ui("index.html");
    let app = ui("app.js");

    // 1. Validation status card lives inside #tab-calib (no new tab added).
    // Each panel opens with `<div id="tab-NAME" class="tab-panel">`. The calib slice therefore
    // stops at the opening tag of the following panel; looking for `class="tab-panel"` directly
    // after the id would match the calib panel's own attribute and give an empty slice.
    let calib_marker = r#"id="tab-calib""#;
    let calib_start = html.find(calib_marker).expect("tab-calib panel");
    let after_marker = calib_start + calib_marker.len();
    let next_tab = html[after_marker..]
        .find(r#"<div id="tab-"#)
        .map(|off| after_marker + off)
        .unwrap_or(html.len());
    let calib_slice = &html[calib_start..next_tab];
    for id in [
        "validationStatusCard",
        "valStatusTitle",
        "valStatusSummary",
        "valStatusFileBanner",
        "valStatusTable",
        "valStatusBody",
        "btnValSplitAll",
        "btnValSplitIndep",
        "btnValSplitCalib",
        "btnValSplitCode",
        "btnValStatusRefresh",
    ] {
        assert!(
            calib_slice.contains(&format!(r#"id="{id}""#)),
            "expected #{id} inside #tab-calib"
        );
    }

    // 2. Render logic must never compute or display a total pass percentage, and must sort
    //    FAIL / NOT_EVALUATED / UNREADABLE before PASS.
    let val_start = app
        .find("function valStatusVerdictRank(")
        .expect("valStatusVerdictRank");
    let val_end = app
        .find("function setupValidationStatusInteractions(")
        .expect("setupValidationStatusInteractions");
    let val_slice = &app[val_start..val_end];
    for forbidden in ["pass_pct", "pass_rate", "success_pct", "success_rate"] {
        assert!(
            !val_slice.to_ascii_lowercase().contains(forbidden),
            "validation status UI must not compute or render {forbidden}"
        );
    }
    assert!(
        val_slice.contains(r#"fetch("/api/validation-status")"#),
        "validation status UI must load from read-only GET /api/validation-status"
    );
    assert!(
        val_slice.contains(r#"if (verdict === "FAIL") return 0;"#)
            && val_slice.contains(r#"if (verdict === "NOT_EVALUATED") return 1;"#)
            && val_slice.contains(r#"if (verdict === "UNREADABLE") return 2;"#),
        "validation status UI must sort FAIL, NOT_EVALUATED, and UNREADABLE above PASS"
    );

    // 3. TR and EN unreadable labels must exist explicitly.
    assert!(
        app.contains(r#"valStUnreadable: "okunamadı""#),
        "TR dictionary must include okunamadı label"
    );
    assert!(
        app.contains(r#"valStUnreadable: "unreadable""#),
        "EN dictionary must include unreadable label"
    );
}

#[test]
fn gz1_ui_contrast_axis_and_sync_hook_invariants_hold() {
    let app = ui("app.js");
    let css = ui("styles.css");
    let panels = ui("panels.js");

    // 1. Late-bound window.syncUqBudgetFromActiveRun hook stays wired and exception-safe.
    let sync_start = app
        .find("function syncUqBudgetFromActiveRun()")
        .expect("syncUqBudgetFromActiveRun");
    let sync_end = app
        .find("function syncUqBudgetFromActiveRunImpl()")
        .expect("syncUqBudgetFromActiveRunImpl");
    let sync_slice = &app[sync_start..sync_end];
    assert!(
        sync_slice.contains("window.syncUqBudgetFromActiveRun")
            && sync_slice.contains("syncUqHookBusy")
            && sync_slice.contains("try {")
            && sync_slice.contains("window.syncUqBudgetFromActiveRun = syncUqBudgetFromActiveRun;"),
        "syncUqBudgetFromActiveRun must keep late-binding through window with try/catch cleanup"
    );

    // 2. Light-theme contrast overrides cover engine cards, assistant boxes, and summaries.
    let light_start = css
        .find("COMSOL-Inspired Clean & Calm")
        .expect("light theme section");
    let light_css = &css[light_start..];
    for selector in [
        ".engine-card {",
        ".asst-guide-out {",
        ".param-name {",
        ".deck-box summary {",
        ".metrics-row {",
    ] {
        assert!(
            light_css.contains(selector),
            "light theme in ui/styles.css missing override for {selector}"
        );
    }

    // 3. Single-canvas enlarge wrapper absorbs a preceding .canvas-toolbar.
    assert!(
        panels.contains(r#"classList.contains("canvas-toolbar")"#)
            && panels.contains("box.appendChild(prev)"),
        "ui/panels.js must keep preceding .canvas-toolbar inside .df-max-wrap"
    );

    // 4. optuqDrawLine uses drawNiceYAxis instead of inverted min/max labels.
    let optuq_start = app.find("function optuqDrawLine(").expect("optuqDrawLine");
    let optuq_end = app
        .find("function optuqDrawScatter(")
        .expect("optuqDrawScatter");
    let optuq_slice = &app[optuq_start..optuq_end];
    assert!(
        optuq_slice.contains("drawNiceYAxis(") && !optuq_slice.contains("`min ${yMin"),
        "optuqDrawLine must draw a proper ascending Y axis via drawNiceYAxis"
    );
}

#[test]
fn dz_gz1_optics_histogram_axis_and_spectro_label_placement_hold() {
    let app = ui("app.js");

    // 1. Optics arrival_hist derives real bin edges from bin centers (no half-bin shift or forced 0 origin).
    let geom_start = app
        .find("function opticsHistBinGeometry(")
        .expect("opticsHistBinGeometry");
    let draw_start = app
        .find("function drawOpticsPlots(")
        .expect("drawOpticsPlots");
    let draw_end = app
        .find("function drawOpticsArrayMap(")
        .expect("drawOpticsArrayMap");
    let geom_slice = &app[geom_start..draw_start];
    let draw_slice = &app[draw_start..draw_end];

    assert!(
        geom_slice.contains("0.5 * (centers[i - 1] + centers[i])")
            && geom_slice.contains("centers[0] - 0.5 * (centers[1] - centers[0])")
            && geom_slice.contains("centers[n - 1] + 0.5 * (centers[n - 1] - centers[n - 2])"),
        "opticsHistBinGeometry must compute bin edges from bin centers"
    );
    assert!(
        draw_slice.contains("opticsHistBinGeometry(pts)")
            && draw_slice.contains("drawNiceXAxis(ctx, pad, plotW, plotH, xMin, xMax, \"ns\", 5)")
            && draw_slice.contains("(edges[i] - xMin) / xSpan")
            && draw_slice.contains("(edges[i + 1] - xMin) / xSpan")
            && !draw_slice.contains("drawNiceXAxis(ctx, pad, plotW, plotH, 0, tMax")
            && !draw_slice.contains("const bw = plotW / pts.length;"),
        "drawOpticsPlots must align bars and X-axis ticks to true bin edges [xMin, xMax]"
    );

    // 2. Spectroscopy peak label placement searches monotonically up/down without ping-pong oscillation.
    let place_start = app
        .find("function spectroPlacePeakLabelY(")
        .expect("spectroPlacePeakLabelY");
    let spec_start = app
        .find("function drawSpectroSpectrum(")
        .expect("drawSpectroSpectrum");
    let spec_end = app
        .find("function drawSpectroConfidence(")
        .expect("drawSpectroConfidence");
    let place_slice = &app[place_start..spec_start];
    let spec_slice = &app[spec_start..spec_end];

    assert!(
        place_slice.contains("clampedBase - k * stepY")
            && place_slice.contains("clampedBase + k * stepY"),
        "spectroPlacePeakLabelY must explore non-oscillating up/down offsets from clampedBase"
    );
    assert!(
        spec_slice.contains("spectroPlacePeakLabelY(")
            && !spec_slice.contains("else ty = Math.min("),
        "drawSpectroSpectrum must delegate peak label placement to spectroPlacePeakLabelY"
    );
}

#[test]
fn av4_bias_warning_and_eval_param_never_emit_infinity() {
    let app = ui("app.js");
    let html = ui("index.html");
    let cad3d = ui("cad3d.js");

    // 1. evalSimpleParam must validate finiteness on parameter lookups and return null (never
    //    fabricating 10) on invalid input; invalid 3D geometry reports "geçersiz değer" / "invalid value".
    let eval_start = app
        .find("function evalSimpleParam(")
        .expect("evalSimpleParam");
    let eval_end = eval_start
        + app[eval_start..]
            .find("\n}\n")
            .expect("evalSimpleParam end");
    let eval_slice = &app[eval_start..eval_end];
    assert!(
        eval_slice.contains("strictProjectNumber(")
            && eval_slice.contains("Number.isFinite(")
            && eval_slice.contains(": null")
            && !eval_slice.contains(": 10")
            && !eval_slice.contains("parseFloat("),
        "evalSimpleParam must reject invalid/non-finite inputs with null instead of fabricating 10: {eval_slice}"
    );

    let geo_msg_start = app
        .find("function getInvalidGeometryParamMsg(")
        .expect("getInvalidGeometryParamMsg");
    let geo_msg_end = geo_msg_start
        + app[geo_msg_start..]
            .find("\n}\n")
            .expect("getInvalidGeometryParamMsg end");
    let geo_msg_slice = &app[geo_msg_start..geo_msg_end];
    assert!(
        geo_msg_slice.contains("geçersiz değer") && geo_msg_slice.contains("invalid value"),
        "getInvalidGeometryParamMsg must report invalid geometry dimensions in TR and EN: {geo_msg_slice}"
    );
    assert!(
        html.contains(r#"id="geo3dWarn""#),
        "ui/index.html #tab-3d must include #geo3dWarn banner for invalid 3D geometry values"
    );
    let draw3d_start = app.find("function draw3D()").expect("draw3D");
    let draw3d_end = draw3d_start
        + app[draw3d_start..]
            .find("\n// Shared Heckbert")
            .expect("draw3D end");
    let draw3d_slice = &app[draw3d_start..draw3d_end];
    assert!(
        draw3d_slice.contains("refreshGeometryParamWarning();")
            && draw3d_slice.contains("if (dx != null && dy != null && dz != null)"),
        "draw3D must refresh #geo3dWarn and skip drawing invalid geometry shapes"
    );
    assert!(
        cad3d.contains("if (r != null && len != null)")
            && cad3d.contains("if (af != null && len != null)")
            && cad3d.contains("if (dx != null && dy != null && dz != null)"),
        "ui/cad3d.js must guard WebGL scene primitives against null evalParam results"
    );

    // 2. parseSensorBiasV strictly parses bias in Volts and classifies unresolved reasons (empty/expr/unit).
    let parse_start = app
        .find("function parseSensorBiasV(")
        .expect("parseSensorBiasV");
    let parse_end = parse_start
        + app[parse_start..]
            .find("\n}\n")
            .expect("parseSensorBiasV end");
    let parse_slice = &app[parse_start..parse_end];
    assert!(
        parse_slice.contains("isNonFiniteNumericLiteral(raw)")
            && parse_slice.contains("strictFiniteNumber(raw)")
            && parse_slice.contains("kind: \"nonfinite\"")
            && parse_slice.contains("reason: \"empty\"")
            && parse_slice.contains("reason: \"expr\"")
            && parse_slice.contains("reason: \"unit\"")
            && parse_slice.contains("!Number.isFinite(volts)"),
        "parseSensorBiasV must reject non-finite literals and classify unresolved empty/expr/unit cases: {parse_slice}"
    );

    // 3. getSensorBiasMismatchMsg must use parseSensorBiasV + formatBiasV, never evalSimpleParam,
    //    and explicitly inform the user in TR/EN when bias could not be verified.
    let msg_start = app
        .find("function getSensorBiasMismatchMsg(")
        .expect("getSensorBiasMismatchMsg");
    let msg_end = msg_start
        + app[msg_start..]
            .find("\n}\n")
            .expect("getSensorBiasMismatchMsg end");
    let msg_slice = &app[msg_start..msg_end];
    assert!(
        msg_slice.contains("parseSensorBiasV(proj)")
            && msg_slice.contains("formatBiasV(vBias)")
            && msg_slice.contains("parsed.kind === \"nonfinite\"")
            && msg_slice.contains("parsed.kind === \"unresolved\"")
            && msg_slice.contains("Besleme doğrulanamadı")
            && msg_slice.contains("Bias could not be verified")
            && !msg_slice.contains("evalSimpleParam(")
            && !msg_slice.contains("${vBias.toFixed("),
        "getSensorBiasMismatchMsg must route through parseSensorBiasV/formatBiasV and report unresolved bias in TR/EN: {msg_slice}"
    );

    // 4. Sweep 1D/2D value list parsing must reject invalid/non-finite entries with field-named
    //    errors instead of silently dropping them via `.filter((v) => v != null)`.
    let sweep_parse_start = app
        .find("function parseSweepValueList(")
        .expect("parseSweepValueList");
    let sweep_parse_end = sweep_parse_start
        + app[sweep_parse_start..]
            .find("\n}\n")
            .expect("parseSweepValueList end");
    let sweep_parse_slice = &app[sweep_parse_start..sweep_parse_end];
    assert!(
        sweep_parse_slice.contains("strictFiniteNumber(")
            && sweep_parse_slice.contains("throw new Error(")
            && sweep_parse_slice.contains("`${field}[${i}]`")
            && !sweep_parse_slice.contains(".filter("),
        "parseSweepValueList must validate every entry with strictFiniteNumber and throw a field-named error: {sweep_parse_slice}"
    );

    let sweep_cases: [(&str, &[&str]); 2] = [
        (
            "async function runSweep2dStudy(",
            &[
                r#"parseSweepValueList($("inpSweep2dXVals").value, "values_x", 2)"#,
                r#"parseSweepValueList($("inpSweep2dYVals").value, "values_y", 2)"#,
            ],
        ),
        (
            "async function runSweepStudy(",
            &[r#"parseSweepValueList($("inpSweepVals").value, "values", 1)"#],
        ),
    ];
    for (fn_name, expected_calls) in sweep_cases {
        let s = app
            .find(fn_name)
            .unwrap_or_else(|| panic!("missing {fn_name}"));
        let e = s + app[s..].find("fetch(").expect("sweep fetch");
        let slice = &app[s..e];
        for call in expected_calls {
            assert!(
                slice.contains(call),
                "{fn_name} must call `{call}`: {slice}"
            );
        }
        assert!(
            !slice.contains(".filter((v) => v != null)")
                && !slice.contains(".map((s) => Number(s.trim()))"),
            "{fn_name} must not silently filter out invalid sweep values: {slice}"
        );
    }

    // 5. Parameter inspector edits refresh bias warnings live (UTF-8 char-boundary safe slice).
    let param_edit_start = app
        .find("project.parameters[key].expr = e.target.value;")
        .expect("parameter input handler");
    let param_edit_slice = safe_byte_window(&app, param_edit_start, 160);
    assert!(
        param_edit_slice.contains("refreshSensorBiasWarnings();"),
        "parameter input edits must refresh sensor bias warnings live: {param_edit_slice}"
    );

    // 6. Test hooks expose the pure bias/param/geometry/sweep helpers for Playwright verification.
    for hook in [
        "parseSweepValueList,",
        "evalSimpleParam,",
        "collectInvalidGeometryDims,",
        "getInvalidGeometryParamMsg,",
        "refreshGeometryParamWarning,",
        "parseSensorBiasV,",
        "formatBiasV,",
        "getSensorBiasMismatchMsg,",
        "refreshSensorBiasWarnings,",
    ] {
        assert!(
            app.contains(hook),
            "window.__dfUi missing AV.4 test hook {hook}"
        );
    }
}

#[test]
fn safe_byte_window_never_panics_on_multibyte_utf8() {
    // Mix 1-byte ASCII, 2-byte Turkish letters, 3-byte punctuation (—), and 4-byte emoji (🌳).
    let sample = "aÖzellik Ağacı — ğüşiöçĞÜŞİÖÇ · 🌳 end";
    for start in 0..=sample.len() + 3 {
        for max_bytes in 0..=sample.len() + 3 {
            let win = safe_byte_window(sample, start, max_bytes);
            assert!(
                win.len() <= max_bytes,
                "window exceeded max_bytes={max_bytes} at start={start}: {win:?}"
            );
            assert!(sample.contains(win));
        }
    }
    // Byte 2 lands inside 'Ö' (bytes 1..3), so max_bytes=2 from start=0 snaps back to "a".
    assert_eq!(safe_byte_window(sample, 0, 2), "a");
    // Byte 3 ends 'Ö' cleanly.
    assert_eq!(safe_byte_window(sample, 0, 3), "aÖ");
    // Inside the 4-byte tree emoji, slicing mid-character never panics and drops the partial char.
    let tree_pos = sample.find('🌳').expect("emoji");
    assert_eq!(safe_byte_window(sample, tree_pos, 1), "");
    assert_eq!(safe_byte_window(sample, tree_pos, 3), "");
    assert_eq!(safe_byte_window(sample, tree_pos, 4), "🌳");
}

#[test]
fn av5_pcb_ribbon_no_sticky_overlap_and_preview_hides_covered_editor_panes() {
    let editor_css = ui("pcb/editor.css");
    let pcb_index = ui("pcb/index.js");

    // 1. Finding 1 (fb680c0d7f): `.cat-all-btn` on the PCB tab must not use `position: sticky`,
    //    which pins it on top of `.cat-btn` siblings (`catBtnStudy`) when `.cat-ribbon` scrolls
    //    horizontally at narrow viewports (e.g. 1024x700).
    let cat_all_pos = editor_css
        .find(".cat-ribbon > .cat-all-btn")
        .expect("cat-all-btn rule in ui/pcb/editor.css");
    let cat_all_end = cat_all_pos
        + editor_css[cat_all_pos..]
            .find('}')
            .expect("cat-all-btn closing brace");
    let cat_all_rule = &editor_css[cat_all_pos..cat_all_end];
    assert!(
        !cat_all_rule.contains("sticky"),
        ".cat-all-btn must not use position: sticky (overlaps catBtnStudy at 1024x700): {cat_all_rule}"
    );

    // 2. Findings 2-6 (7ad555f59c, eb62c61d13, 22c10a3f37, c15be87e0a, de6b843e3e):
    //    When the 2D/3D board preview covers `.pcb-ed-main` (`.pcb-pv-open`), the underlying
    //    left toolbar (`pcbToolSelect`, `pcbToolPan`, `pcbToolHighlight`, `pcbToolRoute`,
    //    `pcbToolMeasure`), stage, and right dock must be hidden (`display: none`) so covered
    //    controls cannot stay visible/focusable underneath `#pcbEdPreview`.
    let pv_open_pos = editor_css
        .find(".pcb-pv-open #pcbEdZoomOutBtn")
        .expect(".pcb-pv-open hide rule in ui/pcb/editor.css");
    let pv_open_end = pv_open_pos
        + editor_css[pv_open_pos..]
            .find('}')
            .expect(".pcb-pv-open closing brace");
    let pv_open_rule = &editor_css[pv_open_pos..pv_open_end];
    for needed in [
        ".pcb-pv-open .pcb-ed-leftbar",
        ".pcb-pv-open .pcb-ed-stage",
        ".pcb-pv-open .pcb-ed-right",
        "display: none",
    ] {
        assert!(
            pv_open_rule.contains(needed),
            ".pcb-pv-open rule must hide covered editor panes ({needed}): {pv_open_rule}"
        );
    }

    // 3. Stage forms and help dialog also hide covered stage overlays (route bar, net badge).
    assert!(
        editor_css.contains(".pcb-ed-stage:has(> .pcb-ed-help:not(.hidden)) > .pcb-ed-routebar")
            && editor_css
                .contains(".pcb-ed-stage:has(> .pcb-ed-help:not(.hidden)) > .pcb-ed-net-overlay")
            && editor_css
                .contains(".pcb-ed-stage:has(> .pcb-ed-form:not(.hidden)) > .pcb-ed-net-overlay"),
        "ui/pcb/editor.css must hide stage overlays covered by help modal or forms"
    );

    // 4. Closing preview resizes the restored 2D canvas and returns focus to it.
    let pv_cb_pos = pcb_index
        .find("preview = new PcbPreview(")
        .expect("PcbPreview construction in ui/pcb/index.js");
    let pv_cb_end = pv_cb_pos
        + pcb_index[pv_cb_pos..]
            .find("  });")
            .expect("PcbPreview callback end");
    let pv_cb = &pcb_index[pv_cb_pos..pv_cb_end];
    assert!(
        pv_cb.contains("view.resize();")
            && pv_cb.contains("canvas.focus({ preventScroll: true });"),
        "PcbPreview close callback must resize and refocus the 2D canvas: {pv_cb}"
    );
}

#[test]
fn kl1_usability_and_css_variable_dark_theme_invariants_hold() {
    let html = ui("index.html");
    let css = ui("styles.css");
    let app = ui("app.js");

    // (1) Guided first-open tour: <= 5 steps, skippable, reopenable from Help, storage-safe.
    for id in [
        "id=\"tourCard\"",
        "id=\"btnTourSkip\"",
        "id=\"btnTourPrev\"",
        "id=\"btnTourNext\"",
        "id=\"btnHelpMenu\"",
        "id=\"btnStartTour\"",
    ] {
        assert!(html.contains(id), "KL.1 missing tour/help element {id}");
    }
    let tour_start = app
        .find("const TOUR_STEPS = [")
        .expect("TOUR_STEPS array in ui/app.js");
    let tour_end = tour_start + app[tour_start..].find("];").expect("TOUR_STEPS end");
    let tour_block = &app[tour_start..tour_end];
    let step_count = tour_block.matches("titleKey:").count();
    assert!(
        (1..=5).contains(&step_count),
        "KL.1 guided tour must have 1..=5 steps, found {step_count}"
    );
    assert!(
        app.contains("function safeStorageGet(") && app.contains("function safeStorageSet("),
        "KL.1 storage access must use safeStorageGet/safeStorageSet helpers"
    );

    // (2) Tabs: all 22 preserved, Basic & All views, recent on top, Ctrl+K search.
    let tab_count = html.matches("data-tab=\"").count();
    assert_eq!(
        tab_count, 22,
        "KL.1 must preserve all 22 tabs without deletion"
    );
    for id in [
        "id=\"catBtnBasic\"",
        "id=\"catBtnAll\"",
        "id=\"recentTabsBar\"",
        "id=\"btnTabSearch\"",
        "id=\"tabSearchModal\"",
        "id=\"inpTabSearch\"",
    ] {
        assert!(html.contains(id), "KL.1 missing tab/search element {id}");
    }
    assert!(
        app.contains("const BASIC_TABS = [")
            && app.contains("function openTabSearch()")
            && app.contains("ev.key.toLowerCase() === \"k\""),
        "KL.1 missing Basic tabs or Ctrl+K tab search wiring in ui/app.js"
    );

    // (3) Optional dark theme: controlled exclusively by CSS custom properties (--*).
    assert!(
        html.contains("id=\"btnThemeToggle\""),
        "KL.1 missing theme toggle button"
    );
    let dark_marker = ":root[data-theme=\"dark\"] {";
    let dark_occurrences: Vec<_> = css.match_indices("data-theme=\"dark\"").collect();
    assert_eq!(
        dark_occurrences.len(),
        1,
        "KL.1 dark theme must only appear as a single :root[data-theme=\"dark\"] CSS-variable block, found {}",
        dark_occurrences.len()
    );
    let dark_start = css.find(dark_marker).expect("dark theme :root block");
    let body_start = dark_start + dark_marker.len();
    let dark_end = body_start + css[body_start..].find('}').expect("dark block end");
    let mut var_count = 0usize;
    for raw_line in css[body_start..dark_end].lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with("/*") {
            continue;
        }
        assert!(
            line.starts_with("--"),
            "KL.1 :root[data-theme=\"dark\"] must only declare CSS custom properties (--*), found: {line}"
        );
        var_count += 1;
    }
    assert!(
        var_count >= 40,
        "KL.1 :root[data-theme=\"dark\"] should define full theme variable set, found {var_count}"
    );
    assert!(
        !ui("pcb/editor.css").contains("data-theme"),
        "PCB EDA editor must keep its fixed dark EDA_THEME independent of page theme"
    );
    assert!(
        !ui("pcb.js").contains("style=\"color:${pass")
            && ui("pcb.js").contains("<span class=\"${pass ? \"ok\" : \"bad\"}\">"),
        "ui/pcb.js DRC metric must use theme-aware .ok/.bad classes instead of hardcoded inline colors"
    );
}

#[test]
fn zn2_chain_flow_ui_invariants_hold() {
    let html = ui("index.html");
    let flow = ui("chain_flow.js");
    let pcb_panels = ui("pcb/panels.js");
    let pcb_index = ui("pcb/index.js");

    // 1. Existing 22 tabs are not duplicated; flow strip sits in viewport-pane.
    assert_eq!(
        html.matches("data-tab=\"").count(),
        22,
        "ZN.2 must not duplicate or add tabs"
    );
    for id in [
        "id=\"chainFlowStrip\"",
        "id=\"btnCfStepDetector\"",
        "id=\"btnCfStepPreamp\"",
        "id=\"btnCfStepBoard\"",
        "id=\"btnCfStepResult\"",
        "id=\"cfStaleBadge\"",
        "id=\"btnCfRun\"",
        "id=\"cfBoardBar\"",
        "id=\"chainFlowPanel\"",
        "id=\"cfCompareTable\"",
        "id=\"cfBlindWarningCard\"",
    ] {
        assert!(html.contains(id), "ZN.2 missing required element {id}");
    }

    // 2. Blind-test warning card sits beside the result and has no dismiss button.
    let warn_start = html
        .find("id=\"cfBlindWarningCard\"")
        .expect("cfBlindWarningCard");
    let warn_end = warn_start
        + html[warn_start..]
            .find("</aside>")
            .expect("cfBlindWarningCard end");
    let warn_slice = &html[warn_start..warn_end];
    assert!(
        !warn_slice.contains("<button"),
        "ZN.2 blind-test warning must not have a dismiss/close button"
    );

    // 3. Flow module calls POST /api/chain/v1, listens to board edits, and renders statistical uncertainty.
    for needle in [
        "fetch(\"/api/chain/v1\"",
        "detforge:pcb-doc-changed",
        "ctr_leading_edge_stat_sigma",
        "ctr_cfd_stat_sigma",
        "Math.hypot(",
    ] {
        assert!(
            flow.contains(needle),
            "ui/chain_flow.js missing required wiring: {needle}"
        );
    }

    // 4. PCB editor allows editing track width and dispatches document-changed events.
    assert!(
        pcb_panels.contains("edit(\"inspWidth\", \"width\"")
            && pcb_panels.contains("if (f === \"width\")"),
        "ui/pcb/panels.js must allow editing copper track width in the inspector"
    );
    assert!(
        pcb_index.contains("detforge:pcb-doc-changed"),
        "ui/pcb/index.js must dispatch detforge:pcb-doc-changed on load and edits"
    );
}

#[test]
fn dz_zn2_cross_review_invariants_hold() {
    let html = ui("index.html");
    let app = ui("app.js");
    let flow = ui("chain_flow.js");

    // 1. Finding (3): #cfBlindWarningCard must not hardcode stale KS.1/KS.4 FAIL outcomes in
    //    static HTML or fallback strings; the pill is derived from warning.blind_tests.
    let warn_start = html
        .find("id=\"cfBlindWarningCard\"")
        .expect("cfBlindWarningCard");
    let warn_end = warn_start
        + html[warn_start..]
            .find("</aside>")
            .expect("cfBlindWarningCard end");
    let warn_slice = &html[warn_start..warn_end];
    assert!(
        warn_slice.contains(r#"id="cfBlindStatusPill""#)
            && warn_slice.contains("cf-fail-pill hidden"),
        "cfBlindWarningCard must keep #cfBlindStatusPill empty/hidden until data loads: {warn_slice}"
    );
    for forbidden in ["KS.1", "KS.4", "FAIL"] {
        assert!(
            !warn_slice.contains(forbidden),
            "cfBlindWarningCard must not hardcode '{forbidden}' in static HTML: {warn_slice}"
        );
    }

    for (lang, block_pat) in [("tr", "\n  tr: {\n"), ("en", "\n  en: {\n")] {
        let start = app.find(block_pat).expect("lang block");
        let body = &app[start..];
        let end = body.find("\n  },").expect("lang block end");
        let block = &body[..end];
        let key_pat = "    cfWarnFallback: \"";
        let ki = block.find(key_pat).expect("cfWarnFallback key");
        let rest = &block[ki + key_pat.len()..];
        let val = &rest[..rest.find('"').expect("closing quote")];
        for forbidden in ["KS.1", "KS.4", "FAIL"] {
            assert!(
                !val.contains(forbidden),
                "{lang} cfWarnFallback must not hardcode '{forbidden}': {val}"
            );
        }
    }

    for needle in [
        "function formatBlindStatusPill(",
        "$(\"cfBlindStatusPill\")",
        "formatBlindStatusPill(tests)",
        "pillEl.classList.toggle(\"hidden\", !pillTxt)",
        "pillEl.classList.toggle(\"cf-pill-ok\", allPass)",
    ] {
        assert!(
            flow.contains(needle),
            "ui/chain_flow.js must derive #cfBlindStatusPill from blind_tests ({needle})"
        );
    }

    // 2. Finding (2): tools/playwright_preview.py must not call blocking r.text() or leave debug
    //    print() inside a synchronous page.on("response", ...) handler.
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let preview_path = root.join("tools/playwright_preview.py");
    let preview_py = fs::read_to_string(&preview_path)
        .unwrap_or_else(|e| panic!("{}: {e}", preview_path.display()));
    assert!(
        preview_py.contains("def _record_http_error("),
        "tools/playwright_preview.py must route response errors through _record_http_error"
    );
    let resp_line = preview_py
        .lines()
        .find(|l| l.contains(r#"page.on("response""#))
        .expect("page.on response line in tools/playwright_preview.py");
    assert!(
        !resp_line.contains(".text(") && !resp_line.contains("print("),
        "page.on(response) handler must not call .text() or print(): {resp_line}"
    );
    assert!(
        !preview_py.contains("r.text()"),
        "tools/playwright_preview.py must not call r.text() in sync response handlers"
    );
}

#[test]
fn av6_parts_modal_closes_on_tab_change_backdrop_and_inerts_background() {
    let parts = ui("pcb/parts.js");
    let panels = ui("panels.js");
    let app = ui("app.js");

    // 1. Findings 1, 3, 4 (b1d643d521, 4b873c3dc9, 1691a86ce5):
    //    `#dlgPartsDialog` must close automatically when switching tabs (`detforge:tab-changed`)
    //    so it never remains stuck on top of another tab (e.g. `daq`) blocking `⤢`, `btnRunDaq`,
    //    or `btnDaqPng`.
    assert!(
        parts.contains(r#"document.addEventListener("detforge:tab-changed", () => closeParts({ restoreFocus: false }))"#),
        "ui/pcb/parts.js must close #dlgPartsDialog on detforge:tab-changed"
    );

    // 2. Modal hygiene (Finding 2 / d1ea6bb844 context):
    //    - `.hidden` class stays synchronized with `root.hidden` like every other `.modal-backdrop`.
    //    - Background landmarks are marked `inert` + `aria-hidden="true"` while the modal is open
    //      and restored before refocusing the opener on close.
    //    - Clicking the backdrop outside `.parts-card` closes the modal (without closing on card drags).
    for needle in [
        r#"class: "modal-backdrop parts-backdrop hidden""#,
        "ui.root.classList.add(\"hidden\")",
        "ui.root.classList.remove(\"hidden\")",
        "function setPageInert(on)",
        "el.inert = true;",
        r#"el.setAttribute("aria-hidden", "true");"#,
        "setPageInert(true);",
        "setPageInert(false);",
        "downInsideCard = card.contains(e.target)",
        "if (!inside && e.target === root) closeParts();",
    ] {
        assert!(
            parts.contains(needle),
            "ui/pcb/parts.js missing AV.6 modal invariant: {needle}"
        );
    }

    let close_start = parts
        .find("export function closeParts(")
        .expect("closeParts");
    let close_end = close_start + parts[close_start..].find("\n}\n").expect("closeParts end");
    let close_slice = &parts[close_start..close_end];
    let inert_pos = close_slice
        .find("setPageInert(false);")
        .expect("setPageInert(false) in closeParts");
    let focus_pos = close_slice
        .find("opener.focus?.")
        .expect("opener.focus in closeParts");
    assert!(
        inert_pos < focus_pos,
        "closeParts must clear page inert state before restoring focus to the opener"
    );

    // 3. Enlarged `⤢` panels (`ui/panels.js`) also close on `detforge:tab-changed` and `.cat-btn`
    //    (fixing the stale `.cat-tab` selector).
    assert!(
        panels.contains(r#"document.addEventListener("detforge:tab-changed""#)
            && panels.contains(r#"button.tab, .cat-btn"#)
            && !panels.contains(".cat-tab"),
        "ui/panels.js must close enlarged panels on detforge:tab-changed and .cat-btn"
    );

    // 4. `activateTab` in `ui/app.js` closes open page modals and dispatches `detforge:tab-changed`.
    let act_start = app.find("function activateTab(").expect("activateTab");
    let act_end = act_start + app[act_start..].find("\n}\n").expect("activateTab end");
    let act_slice = &app[act_start..act_end];
    assert!(
        act_slice.contains("closeOpenPageModals();")
            && act_slice.contains(r#"new CustomEvent("detforge:tab-changed""#),
        "activateTab must close open page modals and dispatch detforge:tab-changed: {act_slice}"
    );
}

#[test]
fn dz_kl1_cross_review_invariants_hold() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");

    // 1. Finding (1): tools/playwright_smoke.py keeps exactly one call each to run_parts_step (PC.3)
    //    and run_place_step (PC.5), and defines shot_dir / kl1_shots before run_contrast_step.
    let smoke_path = root.join("tools/playwright_smoke.py");
    let smoke_py =
        fs::read_to_string(&smoke_path).unwrap_or_else(|e| panic!("{}: {e}", smoke_path.display()));
    assert_eq!(
        smoke_py.matches("run_parts_step(").count(),
        1,
        "tools/playwright_smoke.py must call run_parts_step exactly once"
    );
    assert_eq!(
        smoke_py.matches("run_place_step(").count(),
        1,
        "tools/playwright_smoke.py must call run_place_step exactly once"
    );
    let tail_start = smoke_py
        .find("# 2l) PC.3")
        .expect("# 2l) PC.3 workflow block in tools/playwright_smoke.py");
    let tail_end = tail_start
        + smoke_py[tail_start..]
            .find("browser.close()")
            .expect("browser.close() in tools/playwright_smoke.py");
    let tail = &smoke_py[tail_start..tail_end];
    let shot_pos = tail
        .find("shot_dir = os.path.join(")
        .expect("shot_dir assignment before PC.5 / PE.8 / RK.1");
    let place_pos = tail
        .find("run_place_step(")
        .expect("run_place_step call in workflow tail");
    let preview_pos = tail
        .find("run_preview_step(")
        .expect("run_preview_step call in workflow tail");
    let kl1_shot_pos = tail
        .find("kl1_shots = os.path.join(")
        .expect("kl1_shots assignment before KL.1 / RK.1 dark");
    let kl1_pos = tail
        .find("run_kl1_step(")
        .expect("run_kl1_step call in workflow tail");
    let contrast_light_pos = tail
        .find(r#"run_contrast_step(browser, base_url, shot_dir, theme="light")"#)
        .expect("light-theme run_contrast_step call");
    let contrast_dark_pos = tail
        .find(r#"run_contrast_step(browser, base_url, kl1_shots, theme="dark")"#)
        .expect("dark-theme run_contrast_step call");
    assert!(
        shot_pos < place_pos && shot_pos < preview_pos && shot_pos < contrast_light_pos,
        "shot_dir must be assigned before run_place_step, run_preview_step, and light run_contrast_step"
    );
    assert!(
        kl1_shot_pos < kl1_pos && kl1_shot_pos < contrast_dark_pos,
        "kl1_shots must be assigned before run_kl1_step and dark run_contrast_step"
    );

    // 2. Finding (2): tools/playwright_kl1.py (1b) must execute its localStorage blocker as an IIFE
    //    (not an uninvoked arrow function) and assert that window.localStorage throws SecurityError.
    let kl1_path = root.join("tools/playwright_kl1.py");
    let kl1_py =
        fs::read_to_string(&kl1_path).unwrap_or_else(|e| panic!("{}: {e}", kl1_path.display()));
    let s1b_start = kl1_py
        .find("# (1b) Storage unavailable")
        .expect("(1b) section in tools/playwright_kl1.py");
    let s1b_end = s1b_start
        + kl1_py[s1b_start..]
            .find("ctx_nostore.close()")
            .expect("ctx_nostore.close() in tools/playwright_kl1.py");
    let s1b = &kl1_py[s1b_start..s1b_end];
    let init_start = s1b
        .find("ctx_nostore.add_init_script(")
        .expect("ctx_nostore.add_init_script call in (1b)");
    let init_end = init_start
        + s1b[init_start..]
            .find("page = ctx_nostore.new_page()")
            .expect("ctx_nostore.new_page() after add_init_script in (1b)");
    let init_call = &s1b[init_start..init_end];
    let q_start = init_call
        .find("\"\"\"")
        .expect("triple-quoted JS script in ctx_nostore.add_init_script")
        + 3;
    let q_end = q_start
        + init_call[q_start..]
            .find("\"\"\"")
            .expect("closing triple quotes in ctx_nostore.add_init_script");
    let script_body = init_call[q_start..q_end].trim();
    assert!(
        !script_body.starts_with("() =>"),
        "tools/playwright_kl1.py (1b) must not pass an uninvoked arrow function to add_init_script"
    );
    assert!(
        script_body.starts_with("(() => {")
            && script_body.ends_with("})();")
            && script_body.contains("Object.defineProperty(window, 'localStorage'"),
        "tools/playwright_kl1.py (1b) must wrap add_init_script in an IIFE that defines a throwing localStorage getter"
    );
    assert!(
        s1b.contains("window.localStorage.getItem(")
            && s1b.contains(r#"!= "SecurityError""#),
        "tools/playwright_kl1.py (1b) must explicitly assert that localStorage access throws SecurityError"
    );
}

#[test]
fn sm7_sim_ui_dictionaries_and_scripts_are_bilingual_and_use_eda_theme() {
    let sim_i18n = ui("pcb/sim_i18n.js");
    let (tr, dup_tr) = dict_keys(&sim_i18n, "tr");
    let (en, dup_en) = dict_keys(&sim_i18n, "en");
    assert!(
        tr.len() >= 140,
        "expected SIM_TEXTS.tr keys, found {}",
        tr.len()
    );
    assert!(dup_tr.is_empty(), "duplicate SIM_TEXTS.tr keys: {dup_tr:?}");
    assert!(dup_en.is_empty(), "duplicate SIM_TEXTS.en keys: {dup_en:?}");
    let only_tr: Vec<_> = tr.difference(&en).collect();
    let only_en: Vec<_> = en.difference(&tr).collect();
    assert!(
        only_tr.is_empty() && only_en.is_empty(),
        "SIM_TEXTS key mismatch — only TR: {only_tr:?}; only EN: {only_en:?}"
    );
    let en_start = sim_i18n.find("\n  en: {\n").expect("SIM_TEXTS.en block");
    let en_body = &sim_i18n[en_start..];
    let en_end = en_body.find("\n  },").expect("SIM_TEXTS.en end");
    for (idx, line) in en_body[..en_end].lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with("//") {
            continue;
        }
        assert!(
            !has_turkish_char(trimmed),
            "Turkish character in SIM_TEXTS.en +{idx}: {trimmed}"
        );
    }
    for file in ["pcb/sim.js", "pcb/sim_map.js", "pcb/sim_inputs.js"] {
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
    let sim_map = ui("pcb/sim_map.js");
    let sim_js = ui("pcb/sim.js");
    assert!(
        sim_map.contains("EDA_THEME") && sim_js.contains("EDA_THEME"),
        "simulation map rendering must source colors from EDA_THEME"
    );
}

#[test]
fn mt2_assembly_ui_is_bilingual_uses_eda_theme_and_the_existing_3d_view() {
    let i18n = ui("pcb/assembly_i18n.js");
    let (tr, dup_tr) = dict_keys(&i18n, "tr");
    let (en, dup_en) = dict_keys(&i18n, "en");
    assert!(
        tr.len() >= 140,
        "expected ASM_TEXTS keys, found {}",
        tr.len()
    );
    assert!(
        dup_tr.is_empty() && dup_en.is_empty(),
        "duplicate keys: {dup_tr:?} {dup_en:?}"
    );
    assert_eq!(tr, en, "ASM_TEXTS key mismatch");
    let en_body = &i18n[i18n.find("\n  en: {\n").expect("ASM_TEXTS.en block")..];
    assert!(
        !has_turkish_char(en_body),
        "Turkish character in ASM_TEXTS.en"
    );

    let hex_color = |line: &str| {
        line.split('#').skip(1).any(|t| {
            let n = t.bytes().take_while(u8::is_ascii_hexdigit).count();
            matches!(n, 3 | 6 | 8)
        })
    };
    for file in [
        "pcb/assembly.js",
        "pcb/assembly3d.js",
        "pcb/assembly_model.js",
    ] {
        for (i, line) in ui(file).lines().enumerate() {
            let t = line.trim();
            if t.starts_with("//") || t.starts_with('*') || t.starts_with("/*") {
                continue;
            }
            assert!(
                !has_turkish_char(t),
                "Turkish character in ui/{file} line {}: {t}",
                i + 1
            );
            assert!(
                !hex_color(t),
                "colour outside EDA_THEME in ui/{file} line {}: {t}",
                i + 1
            );
        }
    }
    for file in ["pcb/assembly.js", "pcb/assembly3d.js"] {
        assert!(
            ui(file).contains("EDA_THEME.asm"),
            "ui/{file} takes its colours from EDA_THEME"
        );
    }
    // One 3D engine: the assembly extends the board view and uses the shared WebGL helpers
    let view = ui("pcb/assembly3d.js");
    assert!(view.contains("extends Board3D") && view.contains(r#"from "../cad3d.js""#));
}

#[test]
fn dz_sm7_thermal_case_meta_checks_both_emissivity_faces() {
    let sim_js = ui("pcb/sim.js");
    let fn_start = sim_js
        .find("_thermalCaseMeta(r, which) {")
        .expect("_thermalCaseMeta in ui/pcb/sim.js");
    let fn_end = fn_start
        + sim_js[fn_start..]
            .find("\n  _rebuildMap() {")
            .expect("_rebuildMap after _thermalCaseMeta in ui/pcb/sim.js");
    let body = &sim_js[fn_start..fn_end];
    let eps_start = body
        .find("} else if (epsVaries) {")
        .expect("epsVaries branch in _thermalCaseMeta");
    let eps_end = eps_start
        + body[eps_start..]
            .find("} else if (kVaries) {")
            .expect("kVaries branch after epsVaries in _thermalCaseMeta");
    let eps_branch = &body[eps_start..eps_end];
    assert!(
        eps_branch.contains("c.emissivity_top <= etLo + 1e-12")
            && eps_branch.contains("c.emissivity_bottom <= ebLo + 1e-12")
            && eps_branch.contains("simBoundEpsLo"),
        "epsVaries lower-bound check must test both top and bottom faces: {eps_branch}"
    );
    assert!(
        eps_branch.contains("c.emissivity_top >= etHi - 1e-12")
            && eps_branch.contains("c.emissivity_bottom >= ebHi - 1e-12")
            && eps_branch.contains("simBoundEpsHi"),
        "epsVaries upper-bound check must test both top and bottom faces: {eps_branch}"
    );
    assert!(
        !eps_branch.contains(r#"c.emissivity_top <= etLo + 1e-12 ? "simBoundEpsLo""#),
        "epsVaries must not decide the bound from emissivity_top alone: {eps_branch}"
    );
}
