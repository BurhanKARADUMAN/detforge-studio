//! Minimal KiCad S-expression reader/writer (symbols and footprints).
//! Keeps the quoted/unquoted distinction so extracted symbols re-serialise losslessly.

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Atom { text: String, quoted: bool },
    List(Vec<Node>),
}

pub const MAX_DEPTH: usize = 128;

impl Node {
    pub fn atom(&self) -> Option<&str> {
        match self {
            Self::Atom { text, .. } => Some(text),
            Self::List(_) => None,
        }
    }
    pub fn list(&self) -> Option<&[Node]> {
        match self {
            Self::List(v) => Some(v),
            Self::Atom { .. } => None,
        }
    }
    pub fn head(&self) -> Option<&str> {
        self.list()?.first()?.atom()
    }
    /// First child list whose head is `tag`.
    pub fn child(&self, tag: &str) -> Option<&[Node]> {
        self.list()?
            .iter()
            .skip(1)
            .find(|n| n.head() == Some(tag))
            .and_then(Node::list)
    }
    pub fn children<'a>(&'a self, tag: &'a str) -> impl Iterator<Item = &'a Node> + 'a {
        self.list()
            .unwrap_or(&[])
            .iter()
            .skip(1)
            .filter(move |n| n.head() == Some(tag))
    }
    pub fn q(s: &str) -> Node {
        Node::Atom {
            text: s.to_string(),
            quoted: true,
        }
    }
    pub fn a(s: &str) -> Node {
        Node::Atom {
            text: s.to_string(),
            quoted: false,
        }
    }
}

pub fn parse(src: &str) -> Result<Node, String> {
    let b = src.as_bytes();
    let mut i = 0usize;
    let mut stack: Vec<Vec<Node>> = Vec::new();
    let mut root: Option<Node> = None;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if c == b'(' {
            if stack.len() >= MAX_DEPTH {
                return Err(format!("iç içe derinlik {MAX_DEPTH} sınırını aşıyor"));
            }
            if stack.is_empty() && root.is_some() {
                return Err("birden çok üst düzey ifade".into());
            }
            stack.push(Vec::new());
            i += 1;
        } else if c == b')' {
            let list = stack
                .pop()
                .ok_or_else(|| format!("beklenmeyen ')' (bayt {i})"))?;
            let node = Node::List(list);
            match stack.last_mut() {
                Some(p) => p.push(node),
                None => root = Some(node),
            }
            i += 1;
        } else if c == b'"' {
            i += 1;
            let mut buf: Vec<u8> = Vec::new();
            let mut closed = false;
            while i < b.len() {
                let ch = b[i];
                i += 1;
                if ch == b'\\' {
                    let e = *b.get(i).ok_or("kapanmamış kaçış dizisi")?;
                    i += 1;
                    buf.push(match e {
                        b'n' => b'\n',
                        b'r' => b'\r',
                        b't' => b'\t',
                        o => o,
                    });
                } else if ch == b'"' {
                    closed = true;
                    break;
                } else {
                    buf.push(ch);
                }
            }
            if !closed {
                return Err("kapanmamış tırnaklı dize".into());
            }
            let text = String::from_utf8(buf).map_err(|_| "geçersiz UTF-8".to_string())?;
            stack
                .last_mut()
                .ok_or("üst düzeyde dize")?
                .push(Node::Atom { text, quoted: true });
        } else {
            let s = i;
            while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'(' | b')' | b'"')
            {
                i += 1;
            }
            let text = src[s..i].to_string();
            stack
                .last_mut()
                .ok_or("üst düzeyde simge")?
                .push(Node::Atom {
                    text,
                    quoted: false,
                });
        }
    }
    if !stack.is_empty() {
        return Err(format!("kapanmamış '(' ({} adet)", stack.len()));
    }
    root.ok_or_else(|| "boş girdi".to_string())
}

fn esc(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn write_node(n: &Node, depth: usize, out: &mut String) {
    match n {
        Node::Atom { text, quoted } => {
            if *quoted || text.is_empty() {
                esc(text, out);
            } else {
                out.push_str(text);
            }
        }
        Node::List(items) => {
            out.push('(');
            let multi = items.iter().skip(1).any(|c| matches!(c, Node::List(_)));
            for (k, c) in items.iter().enumerate() {
                let is_list = matches!(c, Node::List(_));
                if k > 0 {
                    if multi && is_list {
                        out.push('\n');
                        for _ in 0..=depth {
                            out.push_str("  ");
                        }
                    } else {
                        out.push(' ');
                    }
                }
                write_node(c, depth + 1, out);
            }
            out.push(')');
        }
    }
}

pub fn write(n: &Node) -> String {
    let mut s = String::new();
    write_node(n, 0, &mut s);
    s.push('\n');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_preserves_structure() {
        let src = "(a \"x y\" (b 1 2) (c \"q\\\"z\" ()))";
        let n = parse(src).unwrap();
        let again = parse(&write(&n)).unwrap();
        assert_eq!(n, again);
    }

    #[test]
    fn rejects_bad_input() {
        assert!(parse("").is_err());
        assert!(parse("(a").is_err());
        assert!(parse("a)").is_err());
        assert!(parse("(a)(b)").is_err());
        assert!(parse("(a \"x)").is_err());
        let deep = "(".repeat(MAX_DEPTH + 1) + &")".repeat(MAX_DEPTH + 1);
        assert!(parse(&deep).is_err());
    }
}
