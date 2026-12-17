//! ANSI N42.42 tarzı XML içe/dışa aktarma — minimal alt küme.
//!
//! Tam N42.42 şeması (MCA head, ROI, kalibrasyon blokları) desteklenmez;
//! bu modül yalnız tanıma sonucu taşıyan sade bir belgeler kümesi üretir/tüketir:
//!
//! ```xml
//! <?xml version="1.0" encoding="UTF-8"?>
//! <N42_42_Spectra source="...">
//!   <IsotopeIdentification name="Cs-137" posterior="1" matched_lines="1" missed_strong="0">
//!     <GammaLine energy_kev="661.657" area="1234" intensity="0.851"/>
//!   </IsotopeIdentification>
//!   <AmbientDose H10_Sv_per_h="1.2e-05"/>
//!   <CurrieMda Mda_Bq="4.2"/>
//! </N42_42_Spectra>
//! ```
//!
//! XML ayrıntı kaçışları (`&`, `<`, `>`, `"` `'`) dışa aktarımda yazılır,
//! içe aktarımda çözülür. Bozuk XML'de `Err` döner (sessiz yutma yok).

use std::fmt::Write as _;

/// Bir γ çizgisi kaydı.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct N4242Line {
    pub energy_kev: f64,
    pub area: f64,
    pub intensity: f64,
}

/// Bir izotop tanıma kaydı.
#[derive(Debug, Clone, PartialEq)]
pub struct N4242Identification {
    pub name: String,
    pub posterior: f64,
    pub matched_lines: usize,
    pub missed_strong: usize,
    pub lines: Vec<N4242Line>,
}

/// Taşınabilir belge.
#[derive(Debug, Clone, PartialEq)]
pub struct N4242Document {
    /// Kaynak açıklaması (ör. örnek adı / dedektör).
    pub source: String,
    pub identifications: Vec<N4242Identification>,
    /// Ortam doz eşdeğeri H*(10) hızı (Sv/sa) — yoksa `None`.
    pub h10_svh: Option<f64>,
    /// Currie MDA (Bq) — yoksa `None`.
    pub mda_bq: Option<f64>,
}

fn escape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

fn unescape_text(s: &str) -> String {
    if s.contains('&') {
        s.replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&")
    } else {
        s.to_string()
    }
}

/// Belgeyi N42.42-tarzı XML metnine çevirir.
pub fn export_n4242(doc: &N4242Document) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    let _ = writeln!(
        out,
        "<N42_42_Spectra source=\"{}\">",
        escape_text(&doc.source)
    );
    for ident in &doc.identifications {
        let _ = writeln!(
            out,
            "  <IsotopeIdentification name=\"{}\" posterior=\"{}\" matched_lines=\"{}\" missed_strong=\"{}\">",
            escape_text(&ident.name),
            ident.posterior,
            ident.matched_lines,
            ident.missed_strong
        );
        for line in &ident.lines {
            let _ = writeln!(
                out,
                "    <GammaLine energy_kev=\"{}\" area=\"{}\" intensity=\"{}\"/>",
                line.energy_kev, line.area, line.intensity
            );
        }
        out.push_str("  </IsotopeIdentification>\n");
    }
    if let Some(h) = doc.h10_svh {
        let _ = writeln!(out, "  <AmbientDose H10_Sv_per_h=\"{}\"/>", h);
    }
    if let Some(m) = doc.mda_bq {
        let _ = writeln!(out, "  <CurrieMda Mda_Bq=\"{}\"/>", m);
    }
    out.push_str("</N42_42_Spectra>\n");
    out
}

/// Bir etiket içi içerikten `ad="değer"` çiftlerini çıkarır (basit durum makinesi).
fn parse_attrs(inner: &str) -> Result<Vec<(String, String)>, String> {
    let b = inner.as_bytes();
    let mut attrs = Vec::new();
    let mut i = 0;
    while i < b.len() {
        // Ad başlangıcı: harf/alt çizgi
        if !(b[i].is_ascii_alphabetic() || b[i] == b'_') {
            i += 1;
            continue;
        }
        let name_start = i;
        while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'-') {
            i += 1;
        }
        let name = &inner[name_start..i];
        // beyazlık boşlukları atla
        while i < b.len() && (b[i] as char).is_whitespace() {
            i += 1;
        }
        if i < b.len() && b[i] == b'=' {
            i += 1;
            while i < b.len() && (b[i] as char).is_whitespace() {
                i += 1;
            }
            if i >= b.len() || (b[i] != b'"' && b[i] != b'\'') {
                return Err(format!("attribute value expected for '{name}'"));
            }
            let quote = b[i];
            i += 1;
            let val_start = i;
            while i < b.len() && b[i] != quote {
                i += 1;
            }
            if i >= b.len() {
                return Err(format!("unterminated value for attribute '{name}'"));
            }
            attrs.push((name.to_string(), unescape_text(&inner[val_start..i])));
            i += 1; // kapatıcı tırnak
        }
        // '=' yok: yalnızca ad (bilinmeyen nitelik) — atla
    }
    Ok(attrs)
}

fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Result<&'a str, String> {
    attrs
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
        .ok_or_else(|| format!("missing attribute '{name}'"))
}

fn parse_f64(attrs: &[(String, String)], name: &str) -> Result<f64, String> {
    let v = attr(attrs, name)?
        .parse::<f64>()
        .map_err(|e| format!("attribute '{name}' is not a float: {e}"))?;
    if !v.is_finite() {
        return Err(format!("attribute '{name}' must be finite"));
    }
    Ok(v)
}

fn parse_usize(attrs: &[(String, String)], name: &str) -> Result<usize, String> {
    attr(attrs, name)?
        .parse::<usize>()
        .map_err(|e| format!("attribute '{name}' is not an integer: {e}"))
}

/// XML metnini belgeye çevirir; bozuk içerikte `Err`.
pub fn import_n4242(xml: &str) -> Result<N4242Document, String> {
    let root_open = xml
        .find("<N42_42_Spectra")
        .ok_or_else(|| "missing <N42_42_Spectra> root".to_string())?;
    let root_end = xml[root_open..]
        .find('>')
        .ok_or_else(|| "unterminated <N42_42_Spectra> tag".to_string())?;
    let root_attrs = parse_attrs(&xml[root_open + "<N42_42_Spectra".len()..root_open + root_end])?;
    let source = attr(&root_attrs, "source")?.to_string();

    let mut identifications = Vec::new();
    let mut search_from = 0;
    while let Some(rel) = xml[search_from..].find("<IsotopeIdentification") {
        let start = search_from + rel;
        let tag_end = xml[start..]
            .find('>')
            .ok_or_else(|| "unterminated <IsotopeIdentification> tag".to_string())?;
        let attrs = parse_attrs(&xml[start + "<IsotopeIdentification".len()..start + tag_end])?;
        let after_open = start + tag_end + 1;
        let close_rel = xml[after_open..]
            .find("</IsotopeIdentification>")
            .ok_or_else(|| "missing </IsotopeIdentification>".to_string())?;
        let body = &xml[after_open..after_open + close_rel];
        let mut lines = Vec::new();
        let mut lsearch = 0;
        while let Some(lrel) = body[lsearch..].find("<GammaLine") {
            let lst = lsearch + lrel;
            let lend = body[lst..]
                .find("/>")
                .or_else(|| body[lst..].find('>'))
                .ok_or_else(|| "unterminated <GammaLine>".to_string())?;
            let lattrs = parse_attrs(&body[lst + "<GammaLine".len()..lst + lend])?;
            lines.push(N4242Line {
                energy_kev: parse_f64(&lattrs, "energy_kev")?,
                area: parse_f64(&lattrs, "area")?,
                intensity: parse_f64(&lattrs, "intensity")?,
            });
            lsearch = lst + 1;
        }
        identifications.push(N4242Identification {
            name: attr(&attrs, "name")?.to_string(),
            posterior: parse_f64(&attrs, "posterior")?,
            matched_lines: parse_usize(&attrs, "matched_lines")?,
            missed_strong: parse_usize(&attrs, "missed_strong")?,
            lines,
        });
        search_from = after_open + close_rel + "</IsotopeIdentification>".len();
    }

    let h10_svh = if let Some(rel) = xml.find("<AmbientDose") {
        let end = xml[rel..]
            .find('>')
            .ok_or_else(|| "unterminated <AmbientDose>".to_string())?;
        let attrs = parse_attrs(&xml[rel + "<AmbientDose".len()..rel + end])?;
        Some(parse_f64(&attrs, "H10_Sv_per_h")?)
    } else {
        None
    };
    let mda_bq = if let Some(rel) = xml.find("<CurrieMda") {
        let end = xml[rel..]
            .find('>')
            .ok_or_else(|| "unterminated <CurrieMda>".to_string())?;
        let attrs = parse_attrs(&xml[rel + "<CurrieMda".len()..rel + end])?;
        Some(parse_f64(&attrs, "Mda_Bq")?)
    } else {
        None
    };

    Ok(N4242Document {
        source,
        identifications,
        h10_svh,
        mda_bq,
    })
}
