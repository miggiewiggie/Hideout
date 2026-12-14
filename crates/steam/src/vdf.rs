//! Minimal reader for Valve's text format. Input is untrusted.

use std::iter::Peekable;
use std::str::Chars;

const MAX_BYTES: usize = 1024 * 1024;
const MAX_DEPTH: usize = 16;

#[derive(Debug)]
pub enum Value {
    Text(String),
    Block(Block),
}

#[derive(Debug, Default)]
pub struct Block(Vec<(String, Value)>);

impl Block {
    /// Steam is inconsistent about key casing, so ignore it.
    fn get(&self, key: &str) -> Option<&Value> {
        let found = self.0.iter().find(|(k, _)| k.eq_ignore_ascii_case(key));
        found.map(|(_, v)| v)
    }

    pub fn text(&self, key: &str) -> Option<&str> {
        match self.get(key) {
            Some(Value::Text(t)) => Some(t),
            _ => None,
        }
    }

    pub fn block(&self, key: &str) -> Option<&Block> {
        match self.get(key) {
            Some(Value::Block(b)) => Some(b),
            _ => None,
        }
    }

    pub fn blocks(&self) -> impl Iterator<Item = (&str, &Block)> {
        self.0.iter().filter_map(|(k, v)| match v {
            Value::Block(b) => Some((k.as_str(), b)),
            Value::Text(_) => None,
        })
    }
}

enum Token {
    Text(String),
    Open,
    Close,
}

/// Returns `None` for anything malformed, too big or too deep.
pub fn parse(input: &str) -> Option<Block> {
    if input.len() > MAX_BYTES {
        return None;
    }
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    block(&mut input.chars().peekable(), 0)
}

fn block(chars: &mut Peekable<Chars>, depth: usize) -> Option<Block> {
    let mut out = Block::default();
    loop {
        let key = match token(chars)? {
            Some(Token::Text(key)) => key,
            Some(Token::Close) if depth > 0 => return Some(out),
            None if depth == 0 => return Some(out),
            _ => return None,
        };
        let value = match token(chars)? {
            Some(Token::Text(text)) => Value::Text(text),
            Some(Token::Open) if depth < MAX_DEPTH => Value::Block(block(chars, depth + 1)?),
            _ => return None,
        };
        out.0.push((key, value));
    }
}

/// Outer `None` is an error. Inner `None` is end of input.
fn token(chars: &mut Peekable<Chars>) -> Option<Option<Token>> {
    loop {
        match chars.next() {
            None => return Some(None),
            Some(c) if c.is_whitespace() => {}
            Some('/') if chars.peek() == Some(&'/') => {
                chars.find(|&c| c == '\n');
            }
            Some('{') => return Some(Some(Token::Open)),
            Some('}') => return Some(Some(Token::Close)),
            Some('"') => return quoted(chars).map(|t| Some(Token::Text(t))),
            Some(_) => return None,
        }
    }
}

fn quoted(chars: &mut Peekable<Chars>) -> Option<String> {
    let mut text = String::new();
    loop {
        match chars.next()? {
            '"' => return Some(text),
            '\\' => text.push(match chars.next()? {
                'n' => '\n',
                't' => '\t',
                other => other,
            }),
            c => text.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_input() {
        assert!(parse("\"a\" {").is_none());
        assert!(parse("\"a\" \"unfinished").is_none());
        assert!(parse("}").is_none());
        assert!(parse(&"\"a\" {".repeat(1000)).is_none());
        assert!(parse(&" ".repeat(MAX_BYTES + 1)).is_none());
    }
}
