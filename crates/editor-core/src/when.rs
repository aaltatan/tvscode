//! `when` clauses: VS Code's boolean expressions over context keys.
//!
//! Precedence from loosest: `||`, `&&`, `!`. Comparisons: `==`, `!=`, `=~ /regex/flags`,
//! `<`, `<=`, `>`, `>=`, `in`, `not in`. Values are bare words or 'quoted strings'.

use regex::Regex;
use serde_json::Value;

use crate::context::ContextKeys;

#[derive(Clone, Debug)]
pub enum When {
    Const(bool),
    Has(String),
    Not(Box<When>),
    And(Vec<When>),
    Or(Vec<When>),
    Equals(String, String),
    NotEquals(String, String),
    Matches(String, Regex),
    Compare(String, Cmp, f64),
    In(String, String),
    NotIn(String, String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmp {
    Less,
    LessEq,
    Greater,
    GreaterEq,
}

impl When {
    pub fn parse(src: &str) -> Result<Self, String> {
        let tokens = tokenize(src)?;

        let mut parser = Parser { tokens, pos: 0 };

        let expr = parser.or()?;

        match parser.tokens.get(parser.pos) {
            None => Ok(expr),
            Some(t) => Err(format!("unexpected {t:?} in \"{src}\"")),
        }
    }

    pub fn eval(&self, ctx: &ContextKeys) -> bool {
        match self {
            When::Const(b) => *b,
            When::Has(key) => ctx.get(key).is_some_and(truthy),
            When::Not(e) => !e.eval(ctx),
            When::And(es) => es.iter().all(|e| e.eval(ctx)),
            When::Or(es) => es.iter().any(|e| e.eval(ctx)),
            When::Equals(key, v) => ctx.get(key).is_some_and(|x| loose_eq(x, v)),
            When::NotEquals(key, v) => !ctx.get(key).is_some_and(|x| loose_eq(x, v)),
            When::Matches(key, re) => ctx.get(key).is_some_and(|x| re.is_match(&as_text(x))),
            When::Compare(key, cmp, n) => {
                let Some(x) = ctx.get(key).and_then(as_number) else {
                    return false;
                };

                match cmp {
                    Cmp::Less => x < *n,
                    Cmp::LessEq => x <= *n,
                    Cmp::Greater => x > *n,
                    Cmp::GreaterEq => x >= *n,
                }
            }
            When::In(key, list) => contains(ctx, key, list),
            When::NotIn(key, list) => !contains(ctx, key, list),
        }
    }
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

fn as_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn as_number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// Like JavaScript's `==` between a context value and the literal text of the clause.
fn loose_eq(v: &Value, literal: &str) -> bool {
    match v {
        Value::Number(_) => as_number(v) == literal.parse().ok(),
        Value::Null | Value::Array(_) | Value::Object(_) => false,
        _ => as_text(v) == literal,
    }
}

/// `key in list`: the value of `key` is an element of the array (or a key of the object) in `list`.
fn contains(ctx: &ContextKeys, key: &str, list: &str) -> bool {
    let Some(item) = ctx.get(key).map(as_text) else {
        return false;
    };

    match ctx.get(list) {
        Some(Value::Array(items)) => items.iter().any(|x| as_text(x) == item),
        Some(Value::Object(map)) => map.contains_key(&item),
        _ => false,
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Word(String),
    Str(String),
    Regex(String, String),
    Op(&'static str),
}

const OPERATORS: [&str; 12] = [
    "&&", "||", "==", "!=", "=~", "<=", ">=", "!", "<", ">", "(", ")",
];

fn tokenize(src: &str) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();

    let mut rest = src.trim_start();

    while !rest.is_empty() {
        if let Some(op) = OPERATORS.iter().find(|op| rest.starts_with(**op)) {
            rest = &rest[op.len()..];

            tokens.push(Token::Op(op));

            if *op == "=~" {
                let (regex, after) = read_regex(rest.trim_start(), src)?;

                tokens.push(regex);

                rest = after;
            }
        } else if let Some(quoted) = rest.strip_prefix('\'') {
            let end = quoted
                .find('\'')
                .ok_or_else(|| format!("unterminated string in \"{src}\""))?;

            tokens.push(Token::Str(quoted[..end].to_string()));

            rest = &quoted[end + 1..];
        } else {
            let end = rest
                .find(|c: char| c.is_whitespace() || "()!=<>&|~'".contains(c))
                .unwrap_or(rest.len());

            if end == 0 {
                return Err(format!("unexpected \"{}\" in \"{src}\"", &rest[..1]));
            }

            tokens.push(Token::Word(rest[..end].to_string()));

            rest = &rest[end..];
        }

        rest = rest.trim_start();
    }

    Ok(tokens)
}

/// Reads `/pattern/flags`. A backslash escapes the next character, including `/`.
fn read_regex<'a>(rest: &'a str, src: &str) -> Result<(Token, &'a str), String> {
    let body = rest
        .strip_prefix('/')
        .ok_or_else(|| format!("expected /regex/ after =~ in \"{src}\""))?;

    let mut escaped = false;

    let end = body
        .char_indices()
        .find(|&(_, c)| {
            let closes = c == '/' && !escaped;

            escaped = c == '\\' && !escaped;

            closes
        })
        .map(|(i, _)| i)
        .ok_or_else(|| format!("unterminated regex in \"{src}\""))?;

    let after = &body[end + 1..];

    let flags_end = after
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(after.len());

    Ok((
        Token::Regex(body[..end].to_string(), after[..flags_end].to_string()),
        &after[flags_end..],
    ))
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.pos).cloned();

        self.pos += 1;

        token
    }

    fn eat(&mut self, op: &'static str) -> bool {
        let found = self.peek() == Some(&Token::Op(op));

        if found {
            self.pos += 1;
        }

        found
    }

    fn or(&mut self) -> Result<When, String> {
        let mut terms = vec![self.and()?];

        while self.eat("||") {
            terms.push(self.and()?);
        }

        Ok(if terms.len() == 1 {
            terms.remove(0)
        } else {
            When::Or(terms)
        })
    }

    fn and(&mut self) -> Result<When, String> {
        let mut terms = vec![self.unary()?];

        while self.eat("&&") {
            terms.push(self.unary()?);
        }

        Ok(if terms.len() == 1 {
            terms.remove(0)
        } else {
            When::And(terms)
        })
    }

    fn unary(&mut self) -> Result<When, String> {
        match self.next() {
            Some(Token::Op("!")) => Ok(When::Not(Box::new(self.unary()?))),
            Some(Token::Op("(")) => {
                let inner = self.or()?;

                if !self.eat(")") {
                    return Err("missing )".into());
                }

                Ok(inner)
            }
            Some(Token::Word(word)) => self.comparison(word),
            other => Err(format!("expected a context key, found {other:?}")),
        }
    }

    fn comparison(&mut self, key: String) -> Result<When, String> {
        let op = match self.peek() {
            Some(Token::Op(op @ ("==" | "!=" | "=~" | "<" | "<=" | ">" | ">="))) => *op,
            Some(Token::Word(w)) if w == "in" || w == "not" => {
                let negated = w == "not";

                self.pos += 1;

                if negated && self.next() != Some(Token::Word("in".into())) {
                    return Err("expected `in` after `not`".into());
                }

                let Some(Token::Word(list)) = self.next() else {
                    return Err("expected a context key after `in`".into());
                };

                return Ok(if negated {
                    When::NotIn(key, list)
                } else {
                    When::In(key, list)
                });
            }
            _ => {
                return Ok(match key.as_str() {
                    "true" => When::Const(true),
                    "false" => When::Const(false),
                    _ => When::Has(key),
                });
            }
        };

        self.pos += 1;

        let value = match self.next() {
            Some(Token::Word(v) | Token::Str(v)) => v,
            Some(Token::Regex(pattern, flags)) if op == "=~" => {
                return Ok(When::Matches(key, js_regex(&pattern, &flags)?));
            }
            other => return Err(format!("expected a value after {op}, found {other:?}")),
        };

        let number = || {
            value
                .parse::<f64>()
                .map_err(|_| format!("expected a number after {op}, found {value}"))
        };

        Ok(match op {
            "==" => When::Equals(key, value),
            "!=" => When::NotEquals(key, value),
            "<" => When::Compare(key, Cmp::Less, number()?),
            "<=" => When::Compare(key, Cmp::LessEq, number()?),
            ">" => When::Compare(key, Cmp::Greater, number()?),
            ">=" => When::Compare(key, Cmp::GreaterEq, number()?),
            _ => return Err(format!("=~ needs a /regex/, found {value}")),
        })
    }
}

/// JavaScript flags `i`, `m`, `s` map to inline flags; `g`, `u`, `y` do not change a match test.
fn js_regex(pattern: &str, flags: &str) -> Result<Regex, String> {
    let inline: String = flags.chars().filter(|c| "ims".contains(*c)).collect();

    let pattern = if inline.is_empty() {
        pattern.to_string()
    } else {
        format!("(?{inline}){pattern}")
    };

    Regex::new(&pattern).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn ctx() -> ContextKeys {
        let mut ctx = ContextKeys::default();

        ctx.set("editorTextFocus", true);

        ctx.set("editorReadonly", false);

        ctx.set("editorLangId", "typescript");

        ctx.set("count", 3);

        ctx.set("view", "workbench.explorer.fileView");

        ctx.set("supportedCodeAction", "source.fixAll quickfix");

        ctx.set("lang", "rust");

        ctx.set("langs", json!(["rust", "go"]));

        ctx
    }

    #[test]
    fn eval_table() {
        let cases = [
            ("editorTextFocus", true),
            ("!editorTextFocus", false),
            ("missingKey", false),
            ("!missingKey", true),
            ("editorReadonly", false),
            ("true", true),
            ("editorTextFocus && !editorReadonly", true),
            ("missingKey || editorTextFocus", true),
            ("missingKey || editorTextFocus && editorReadonly", false),
            ("(missingKey || editorTextFocus) && !editorReadonly", true),
            ("editorLangId == typescript", true),
            ("editorLangId == 'typescript'", true),
            ("editorLangId != 'markdown'", true),
            ("missingKey != 'x'", true),
            ("editorReadonly == false", true),
            ("count == 3", true),
            ("count > 2", true),
            ("count >= 4", false),
            ("count < 3.5", true),
            ("view == workbench.explorer.fileView", true),
            ("supportedCodeAction =~ /(\\s|^)quickfix\\b/", true),
            ("editorLangId =~ /TYPE/i", true),
            ("editorLangId =~ /a\\/b/", false),
            ("lang in langs", true),
            ("editorLangId not in langs", true),
            ("!(editorTextFocus)", false),
        ];

        for (src, expected) in cases {
            let when = When::parse(src).unwrap_or_else(|e| panic!("{src}: {e}"));

            assert_eq!(when.eval(&ctx()), expected, "{src}");
        }
    }

    #[test]
    fn parse_errors() {
        for src in [
            "a &&", "(a", "a == ", "a =~ x", "a > b", "'x", "a b", "&& a",
        ] {
            assert!(When::parse(src).is_err(), "{src}");
        }
    }
}
