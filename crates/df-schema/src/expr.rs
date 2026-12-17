use crate::ParameterDef;
use std::collections::BTreeMap;

/// Recursion limit of the parser. Expressions come from project files and `--set`; without a
/// limit, deeply nested input (`((((…`, `----…`, `2^2^2…`) overflows the stack.
/// 64 levels: far beyond any real parameter expression, and within the 1 MB main-thread stack of a
/// Windows debug build (which overflows between 300 and 400 levels).
const MAX_DEPTH: usize = 64;

struct Parser<'a> {
    chars: Vec<char>,
    pos: usize,
    env: &'a BTreeMap<String, f64>,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn new(input: &str, env: &'a BTreeMap<String, f64>) -> Self {
        Self {
            chars: input.chars().collect(),
            pos: 0,
            env,
            depth: 0,
        }
    }

    /// Runs `f` one recursion level deeper, failing instead of recursing past `MAX_DEPTH`.
    fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T, String>) -> Result<T, String> {
        if self.depth >= MAX_DEPTH {
            return Err(format!(
                "Expression is too deeply nested (more than {MAX_DEPTH} levels)"
            ));
        }
        self.depth += 1;
        let r = f(self);
        self.depth -= 1;
        r
    }

    fn skip_ws(&mut self) {
        while self.pos < self.chars.len() && self.chars[self.pos].is_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<char> {
        self.skip_ws();
        self.chars.get(self.pos).copied()
    }

    fn parse_add_sub(&mut self) -> Result<f64, String> {
        let mut lhs = self.parse_mul_div()?;
        while let Some(op) = self.peek() {
            if op == '+' || op == '-' {
                self.pos += 1;
                let rhs = self.parse_mul_div()?;
                lhs = if op == '+' { lhs + rhs } else { lhs - rhs };
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_mul_div(&mut self) -> Result<f64, String> {
        let mut lhs = self.parse_pow()?;
        while let Some(op) = self.peek() {
            if op == '*' || op == '/' {
                self.pos += 1;
                let rhs = self.parse_pow()?;
                if op == '/' {
                    if rhs.abs() < 1e-30 {
                        return Err("Division by zero in parameter expression".to_string());
                    }
                    lhs /= rhs;
                } else {
                    lhs *= rhs;
                }
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_pow(&mut self) -> Result<f64, String> {
        let base = self.parse_unary()?;
        if self.peek() == Some('^') {
            self.pos += 1;
            let exp = self.nested(|p| p.parse_pow())?;
            return Ok(base.powf(exp));
        }
        Ok(base)
    }

    fn parse_unary(&mut self) -> Result<f64, String> {
        if let Some(op) = self.peek() {
            if op == '+' {
                self.pos += 1;
                return self.nested(|p| p.parse_unary());
            }
            if op == '-' {
                self.pos += 1;
                return Ok(-self.nested(|p| p.parse_unary())?);
            }
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<f64, String> {
        let ch = self
            .peek()
            .ok_or_else(|| "Unexpected end of expression".to_string())?;

        if ch == '(' {
            self.pos += 1;
            let val = self.nested(|p| p.parse_add_sub())?;
            if self.peek() != Some(')') {
                return Err("Unclosed parenthesis in expression".to_string());
            }
            self.pos += 1;
            return Ok(val);
        }

        if ch.is_ascii_digit() || ch == '.' {
            let start = self.pos;
            while self.pos < self.chars.len()
                && (self.chars[self.pos].is_ascii_digit() || self.chars[self.pos] == '.')
            {
                self.pos += 1;
            }
            if self.pos < self.chars.len()
                && (self.chars[self.pos] == 'e' || self.chars[self.pos] == 'E')
            {
                self.pos += 1;
                if self.pos < self.chars.len()
                    && (self.chars[self.pos] == '+' || self.chars[self.pos] == '-')
                {
                    self.pos += 1;
                }
                while self.pos < self.chars.len() && self.chars[self.pos].is_ascii_digit() {
                    self.pos += 1;
                }
            }
            let num_str: String = self.chars[start..self.pos].iter().collect();
            return num_str
                .parse::<f64>()
                .map_err(|e| format!("Invalid numeric literal '{num_str}': {e}"));
        }

        if ch.is_ascii_alphabetic() || ch == '_' {
            let start = self.pos;
            while self.pos < self.chars.len()
                && (self.chars[self.pos].is_ascii_alphanumeric() || self.chars[self.pos] == '_')
            {
                self.pos += 1;
            }
            let ident: String = self.chars[start..self.pos].iter().collect();
            if let Some(&val) = self.env.get(&ident) {
                return Ok(val);
            }
            return Err(format!("Unknown parameter '{ident}'"));
        }

        Err(format!("Unexpected character '{ch}' in expression"))
    }
}

pub fn eval_expression(expr: &str, env: &BTreeMap<String, f64>) -> Result<f64, String> {
    let mut parser = Parser::new(expr, env);
    let val = parser.parse_add_sub()?;
    if let Some(rem) = parser.peek() {
        return Err(format!("Unexpected trailing token '{rem}' in '{expr}'"));
    }
    if !val.is_finite() {
        return Err(format!("Expression '{expr}' evaluated to non-finite value"));
    }
    Ok(val)
}

pub fn resolve_parameters(
    defs: &BTreeMap<String, ParameterDef>,
) -> Result<BTreeMap<String, f64>, String> {
    let (resolved, issues) = crate::validate::resolve_parameters_detailed(defs);
    if issues.is_empty() {
        Ok(resolved)
    } else {
        Err(crate::validate::join_issues(&issues))
    }
}

/// Names referenced by an expression, in order of first appearance (numeric exponents like
/// `1e3` are not names).
pub fn expression_identifiers(expr: &str) -> Vec<String> {
    let chars: Vec<char> = expr.chars().collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_digit() || c == '.' {
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
                i += 1;
                if i < chars.len() && (chars[i] == '+' || chars[i] == '-') {
                    i += 1;
                }
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
            }
        } else if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let ident: String = chars[start..i].iter().collect();
            if !out.contains(&ident) {
                out.push(ident);
            }
        } else {
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_chained_parameter_expressions() {
        let mut defs = BTreeMap::new();
        defs.insert(
            "R_f".to_string(),
            ParameterDef {
                expr: "1000".into(),
                unit: "Ohm".into(),
                description: String::new(),
            },
        );
        defs.insert(
            "R_double".to_string(),
            ParameterDef {
                expr: "2 * R_f + 500".into(),
                unit: "Ohm".into(),
                description: String::new(),
            },
        );
        let env = resolve_parameters(&defs).unwrap();
        assert!((env["R_double"] - 2500.0).abs() < 1e-12);
    }

    #[test]
    fn identifiers_skip_numeric_exponents() {
        assert_eq!(
            expression_identifiers("2.5e-3 * R_f + (L1 - R_f) / E"),
            vec!["R_f", "L1", "E"]
        );
    }
}
