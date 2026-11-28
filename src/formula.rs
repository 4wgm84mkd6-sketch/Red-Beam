//! Formulas for custom quantity columns, e.g. `SF * (1 + waste/100)` or
//! `ROUNDUP(SF * hours_per_sf / (crew * 8), 0)`. Parsed once, evaluated
//! per group, and written to Excel as live formulas with cell references.
//! Pure logic, testable anywhere.
//!
//! Grammar: numbers, names (letters, digits, `_`), `+ - * / ^`, unary
//! minus, parentheses, and functions MIN, MAX, ROUND, ROUNDUP, ROUNDDOWN,
//! ABS (case-insensitive).

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Num(f64),
    Var(String),
    Neg(Box<Expr>),
    Bin(char, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
}

const FUNCS: [&str; 6] = ["MIN", "MAX", "ROUND", "ROUNDUP", "ROUNDDOWN", "ABS"];

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(f64),
    Name(String),
    Op(char),
}

fn lex(s: &str) -> Result<Vec<Tok>, String> {
    let mut out = Vec::new();
    let cs: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        if c.is_whitespace() {
            i += 1;
        } else if c.is_ascii_digit() || c == '.' {
            let st = i;
            while i < cs.len() && (cs[i].is_ascii_digit() || cs[i] == '.') {
                i += 1;
            }
            let t: String = cs[st..i].iter().collect();
            out.push(Tok::Num(t.parse().map_err(|_| format!("bad number \u{201C}{t}\u{201D}"))?));
        } else if c.is_alphabetic() || c == '_' {
            let st = i;
            while i < cs.len() && (cs[i].is_alphanumeric() || cs[i] == '_') {
                i += 1;
            }
            out.push(Tok::Name(cs[st..i].iter().collect()));
        } else if "+-*/^(),%".contains(c) {
            out.push(Tok::Op(c));
            i += 1;
        } else {
            return Err(format!("unexpected \u{201C}{c}\u{201D}"));
        }
    }
    Ok(out)
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }
    fn eat(&mut self, op: char) -> bool {
        if self.peek() == Some(&Tok::Op(op)) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn expr(&mut self) -> Result<Expr, String> {
        let mut l = self.term()?;
        loop {
            if self.eat('+') {
                l = Expr::Bin('+', Box::new(l), Box::new(self.term()?));
            } else if self.eat('-') {
                l = Expr::Bin('-', Box::new(l), Box::new(self.term()?));
            } else {
                return Ok(l);
            }
        }
    }
    fn term(&mut self) -> Result<Expr, String> {
        let mut l = self.power()?;
        loop {
            if self.eat('*') {
                l = Expr::Bin('*', Box::new(l), Box::new(self.power()?));
            } else if self.eat('/') {
                l = Expr::Bin('/', Box::new(l), Box::new(self.power()?));
            } else {
                return Ok(l);
            }
        }
    }
    fn power(&mut self) -> Result<Expr, String> {
        let base = self.unary()?;
        if self.eat('^') {
            return Ok(Expr::Bin('^', Box::new(base), Box::new(self.power()?)));
        }
        Ok(base)
    }
    fn unary(&mut self) -> Result<Expr, String> {
        if self.eat('-') {
            return Ok(Expr::Neg(Box::new(self.unary()?)));
        }
        if self.eat('+') {
            return self.unary();
        }
        let mut e = self.atom()?;
        // 10% = 0.1
        while self.eat('%') {
            e = Expr::Bin('/', Box::new(e), Box::new(Expr::Num(100.0)));
        }
        Ok(e)
    }
    fn atom(&mut self) -> Result<Expr, String> {
        match self.peek().cloned() {
            Some(Tok::Num(n)) => {
                self.pos += 1;
                Ok(Expr::Num(n))
            }
            Some(Tok::Name(n)) => {
                self.pos += 1;
                if self.eat('(') {
                    let f = n.to_uppercase();
                    if !FUNCS.contains(&f.as_str()) {
                        return Err(format!("unknown function {n}"));
                    }
                    let mut args = Vec::new();
                    if !self.eat(')') {
                        loop {
                            args.push(self.expr()?);
                            if self.eat(')') {
                                break;
                            }
                            if !self.eat(',') {
                                return Err(format!("expected , or ) in {n}(\u{2026})"));
                            }
                        }
                    }
                    Ok(Expr::Call(f, args))
                } else {
                    Ok(Expr::Var(n))
                }
            }
            Some(Tok::Op('(')) => {
                self.pos += 1;
                let e = self.expr()?;
                if !self.eat(')') {
                    return Err("missing )".into());
                }
                Ok(e)
            }
            Some(Tok::Op(c)) => Err(format!("unexpected \u{201C}{c}\u{201D}")),
            None => Err("the formula ends too early".into()),
        }
    }
}

pub fn parse(s: &str) -> Result<Expr, String> {
    let toks = lex(s)?;
    if toks.is_empty() {
        return Err("empty formula".into());
    }
    let mut p = Parser { toks, pos: 0 };
    let e = p.expr()?;
    if p.pos < p.toks.len() {
        return Err("unexpected text after the formula".into());
    }
    Ok(e)
}

/// Every name the formula uses, in order of first use.
pub fn vars(e: &Expr) -> Vec<String> {
    fn walk(e: &Expr, out: &mut Vec<String>) {
        match e {
            Expr::Num(_) => {}
            Expr::Var(v) => {
                if !out.contains(v) {
                    out.push(v.clone());
                }
            }
            Expr::Neg(a) => walk(a, out),
            Expr::Bin(_, a, b) => {
                walk(a, out);
                walk(b, out);
            }
            Expr::Call(_, args) => args.iter().for_each(|a| walk(a, out)),
        }
    }
    let mut v = Vec::new();
    walk(e, &mut v);
    v
}

fn round_to(x: f64, d: f64, f: fn(f64) -> f64) -> f64 {
    let m = 10f64.powi(d as i32);
    f(x * m) / m
}

/// Evaluate with `get` supplying each name's value.
pub fn eval(e: &Expr, get: &dyn Fn(&str) -> Option<f64>) -> Result<f64, String> {
    Ok(match e {
        Expr::Num(n) => *n,
        Expr::Var(v) => get(v).ok_or_else(|| format!("no value for {v}"))?,
        Expr::Neg(a) => -eval(a, get)?,
        Expr::Bin(op, a, b) => {
            let (x, y) = (eval(a, get)?, eval(b, get)?);
            match op {
                '+' => x + y,
                '-' => x - y,
                '*' => x * y,
                '/' => {
                    if y == 0.0 {
                        return Err("division by zero".into());
                    }
                    x / y
                }
                _ => x.powf(y),
            }
        }
        Expr::Call(f, args) => {
            let v: Vec<f64> = args.iter().map(|a| eval(a, get)).collect::<Result<_, _>>()?;
            let arg = |i: usize| v.get(i).copied().ok_or_else(|| format!("{f} needs more arguments"));
            match f.as_str() {
                "MIN" => v.iter().copied().fold(f64::INFINITY, f64::min),
                "MAX" => v.iter().copied().fold(f64::NEG_INFINITY, f64::max),
                "ABS" => arg(0)?.abs(),
                "ROUND" => round_to(arg(0)?, v.get(1).copied().unwrap_or(0.0), f64::round),
                "ROUNDUP" => round_to(arg(0)?, v.get(1).copied().unwrap_or(0.0), |x| if x >= 0.0 { x.ceil() } else { x.floor() }),
                "ROUNDDOWN" => round_to(arg(0)?, v.get(1).copied().unwrap_or(0.0), f64::trunc),
                _ => return Err(format!("unknown function {f}")),
            }
        }
    })
}

/// The formula as an Excel formula (without `=`), names replaced by the
/// cell references `cell` gives.
pub fn to_excel(e: &Expr, cell: &dyn Fn(&str) -> Option<String>) -> Result<String, String> {
    Ok(match e {
        Expr::Num(n) => format!("{n}"),
        Expr::Var(v) => cell(v).ok_or_else(|| format!("no value for {v}"))?,
        Expr::Neg(a) => format!("-({})", to_excel(a, cell)?),
        Expr::Bin(op, a, b) => format!("({}{op}{})", to_excel(a, cell)?, to_excel(b, cell)?),
        Expr::Call(f, args) => {
            let mut parts: Vec<String> = args.iter().map(|a| to_excel(a, cell)).collect::<Result<_, _>>()?;
            if matches!(f.as_str(), "ROUND" | "ROUNDUP" | "ROUNDDOWN") && parts.len() == 1 {
                parts.push("0".into());
            }
            format!("{f}({})", parts.join(","))
        }
    })
}

/// "waste = 10, hours_per_sf = 0.02" -> named values.
pub fn parse_inputs(s: &str) -> Result<Vec<(String, f64)>, String> {
    let mut out = Vec::new();
    for part in s.split([',', ';', '\n']).map(str::trim).filter(|p| !p.is_empty()) {
        let (k, v) = part.split_once('=').ok_or_else(|| format!("\u{201C}{part}\u{201D} needs name = value"))?;
        let k = k.trim();
        if k.is_empty() || !k.chars().all(|c| c.is_alphanumeric() || c == '_') || k.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return Err(format!("\u{201C}{k}\u{201D} isn't a usable name (letters, digits, _)"));
        }
        let e = parse(v)?;
        let val = eval(&e, &|_| None).map_err(|_| format!("{k} must be a number"))?;
        out.push((k.to_string(), val));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_evaluates() {
        let get = |v: &str| match v {
            "SF" => Some(1000.0),
            "waste" => Some(10.0),
            "hours_per_sf" => Some(0.02),
            "crew" => Some(4.0),
            _ => None,
        };
        let e = parse("SF * (1 + waste/100)").unwrap();
        assert!((eval(&e, &get).unwrap() - 1100.0).abs() < 1e-9);
        let e = parse("ROUNDUP(SF * hours_per_sf / (crew * 8), 0)").unwrap();
        assert_eq!(eval(&e, &get).unwrap(), 1.0);
        assert_eq!(eval(&parse("2^3^2").unwrap(), &get).unwrap(), 512.0);
        assert_eq!(eval(&parse("-SF + 10%").unwrap(), &get).unwrap(), -999.9);
        assert_eq!(vars(&parse("SF * (1 + waste/100) + SF").unwrap()), vec!["SF".to_string(), "waste".to_string()]);
        assert!(parse("SF *").is_err());
        assert!(parse("FOO(1)").is_err());
        assert!(eval(&parse("missing * 2").unwrap(), &get).is_err());
    }

    #[test]
    fn excel_translation_and_inputs() {
        let e = parse("ROUND(SF * (1 + waste/100))").unwrap();
        let cell = |v: &str| match v {
            "SF" => Some("C5".to_string()),
            "waste" => Some("M5".to_string()),
            _ => None,
        };
        assert_eq!(to_excel(&e, &cell).unwrap(), "ROUND((C5*(1+(M5/100))),0)");
        assert_eq!(parse_inputs("waste = 10, hours_per_sf = 0.02").unwrap(), vec![("waste".into(), 10.0), ("hours_per_sf".into(), 0.02)]);
        assert!(parse_inputs("1x = 3").is_err());
        assert!(parse_inputs("waste").is_err());
    }
}
