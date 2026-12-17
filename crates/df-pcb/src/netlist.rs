use crate::model::{Component, ComponentKind, Pin, Schematic, Subckt};

/// Splits on whitespace outside `()` and `{}`.
fn tokenize(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut depth = 0i32;
    for ch in line.chars() {
        match ch {
            '(' | '{' => {
                depth += 1;
                cur.push(ch);
            }
            ')' | '}' => {
                depth -= 1;
                cur.push(ch);
            }
            c if c.is_whitespace() && depth <= 0 => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn is_param(tok: &str) -> bool {
    tok.contains('=') && !tok.starts_with('=')
}

/// Title plus logical lines (continuations joined, comments dropped) with 1-based start line.
fn logical_lines(text: &str) -> (String, Vec<(usize, String)>) {
    let mut title = String::new();
    let mut lines: Vec<(usize, String)> = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if i == 0 {
            title = line.trim_start_matches('*').trim().to_string();
            continue;
        }
        if line.is_empty() || line.starts_with('*') {
            continue;
        }
        if let Some(rest) = line.strip_prefix('+') {
            match lines.last_mut() {
                Some((_, prev)) => {
                    prev.push(' ');
                    prev.push_str(rest.trim());
                }
                None => lines.push((i + 1, rest.trim().to_string())),
            }
        } else {
            lines.push((i + 1, line.to_string()));
        }
    }
    (title, lines)
}

fn parse_element(line: &str, ln: usize) -> Result<Component, String> {
    let toks = tokenize(line);
    let Some(refdes) = toks.first().cloned() else {
        return Err(format!("line {ln}: empty element card"));
    };
    let kind = ComponentKind::from_refdes(&refdes)
        .ok_or_else(|| format!("line {ln}: unsupported element '{refdes}'"))?;
    let rest = &toks[1..];
    if kind == ComponentKind::Subcircuit {
        let params_start = rest.iter().position(|t| is_param(t)).unwrap_or(rest.len());
        let (head, params) = rest.split_at(params_start);
        let (name, nets) = head
            .split_last()
            .ok_or_else(|| format!("line {ln}: '{refdes}' has no subcircuit name"))?;
        let pins = nets
            .iter()
            .enumerate()
            .map(|(i, n)| Pin {
                name: format!("p{}", i + 1),
                net: n.clone(),
            })
            .collect();
        return Ok(Component {
            refdes,
            kind,
            pins,
            value: params.join(" "),
            subckt: Some(name.clone()),
        });
    }
    let n = kind.pin_count().unwrap_or(0);
    if rest.len() < n {
        return Err(format!(
            "line {ln}: '{refdes}' needs {n} nodes, found {}",
            rest.len()
        ));
    }
    let pins = kind
        .pin_names()
        .iter()
        .zip(rest)
        .map(|(name, net)| Pin {
            name: (*name).to_string(),
            net: net.clone(),
        })
        .collect();
    Ok(Component {
        refdes,
        kind,
        pins,
        value: rest[n..].join(" "),
        subckt: None,
    })
}

/// Parses a SPICE netlist (first line = title). Comments are dropped; `.end` is implicit.
/// Supported: elements R C L V I D E G Q M X, `.subckt/.ends` (no nesting), `.model`,
/// `.control/.endc` blocks and other dot cards (kept verbatim).
pub fn parse_netlist(text: &str) -> Result<Schematic, String> {
    let (title, lines) = logical_lines(text);
    let mut sch = Schematic {
        title,
        ..Default::default()
    };
    let mut cur: Option<Subckt> = None;
    let mut control: Option<Vec<String>> = None;

    for (ln, line) in lines {
        let lower = line.to_ascii_lowercase();
        if let Some(buf) = control.as_mut() {
            if lower.starts_with(".endc") {
                let mut blk = vec![".control".to_string()];
                blk.extend(control.take().unwrap_or_default());
                blk.push(".endc".to_string());
                sch.directives.push(blk.join("\n"));
            } else {
                buf.push(line);
            }
            continue;
        }
        if lower.starts_with(".control") {
            control = Some(Vec::new());
        } else if lower.starts_with(".subckt") {
            if cur.is_some() {
                return Err(format!("line {ln}: nested .subckt is not supported"));
            }
            let toks = tokenize(&line);
            let name = toks
                .get(1)
                .ok_or_else(|| format!("line {ln}: .subckt without name"))?
                .clone();
            let mut sub = Subckt {
                name,
                ..Default::default()
            };
            for t in &toks[2..] {
                match t.split_once('=') {
                    Some((k, v)) if !k.is_empty() => {
                        sub.params.push((k.to_string(), v.to_string()))
                    }
                    _ => sub.ports.push(t.clone()),
                }
            }
            cur = Some(sub);
        } else if lower.starts_with(".ends") {
            let sub = cur
                .take()
                .ok_or_else(|| format!("line {ln}: .ends without .subckt"))?;
            sch.subckts.push(sub);
        } else if lower == ".end" {
            break;
        } else if lower.starts_with(".model") {
            match cur.as_mut() {
                Some(s) => s.models.push(line),
                None => sch.models.push(line),
            }
        } else if line.starts_with('.') {
            if cur.is_some() {
                return Err(format!("line {ln}: directive inside .subckt: '{line}'"));
            }
            sch.directives.push(line);
        } else {
            let comp = parse_element(&line, ln)?;
            match cur.as_mut() {
                Some(s) => s.components.push(comp),
                None => sch.components.push(comp),
            }
        }
    }
    if control.is_some() {
        return Err("unterminated .control block".to_string());
    }
    if let Some(s) = cur {
        return Err(format!("subckt '{}' has no .ends", s.name));
    }
    name_subckt_pins(&mut sch);
    Ok(sch)
}

/// Gives `X` pins the port names of their subcircuit when it is defined in the same file.
fn name_subckt_pins(sch: &mut Schematic) {
    let ports: Vec<(String, Vec<String>)> = sch
        .subckts
        .iter()
        .map(|s| (s.name.to_ascii_lowercase(), s.ports.clone()))
        .collect();
    let rename = |comps: &mut Vec<Component>| {
        for c in comps.iter_mut() {
            let Some(name) = &c.subckt else { continue };
            let key = name.to_ascii_lowercase();
            if let Some((_, p)) = ports.iter().find(|(n, _)| *n == key) {
                if p.len() == c.pins.len() {
                    for (pin, port) in c.pins.iter_mut().zip(p) {
                        pin.name = port.clone();
                    }
                }
            }
        }
    };
    rename(&mut sch.components);
    for s in &mut sch.subckts {
        rename(&mut s.components);
    }
}

fn write_component(out: &mut String, c: &Component) {
    out.push_str(&c.refdes);
    for p in &c.pins {
        out.push(' ');
        out.push_str(&p.net);
    }
    if let Some(name) = &c.subckt {
        out.push(' ');
        out.push_str(name);
    }
    if !c.value.is_empty() {
        out.push(' ');
        out.push_str(&c.value);
    }
    out.push('\n');
}

/// Writes a SPICE netlist (single-line cards, `.end` appended).
pub fn write_netlist(sch: &Schematic) -> String {
    let mut out = format!("* {}\n", sch.title);
    for s in &sch.subckts {
        out.push_str(&format!(".subckt {}", s.name));
        for p in &s.ports {
            out.push(' ');
            out.push_str(p);
        }
        for (k, v) in &s.params {
            out.push_str(&format!(" {k}={v}"));
        }
        out.push('\n');
        for c in &s.components {
            write_component(&mut out, c);
        }
        for m in &s.models {
            out.push_str(m);
            out.push('\n');
        }
        out.push_str(&format!(".ends {}\n", s.name));
    }
    for m in &sch.models {
        out.push_str(m);
        out.push('\n');
    }
    for c in &sch.components {
        write_component(&mut out, c);
    }
    for d in &sch.directives {
        out.push_str(d);
        out.push('\n');
    }
    out.push_str(".end\n");
    out
}
