#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Int(u64),
    Float(f64),
    Char(char),
    Str(String),
    Ident(String),
    Sym(&'static str),
    Eof,
}

// Longer symbols come first so they win.
// Longer symbols come first so they win.
const SYMBOLS: &[&str] = &[
    "<<=", ">>=", "->", "=>", "::", "==", "!=", "<=", ">=", "&&", "||", "+=", "-=", "*=",
    "/=", "%=", "..", "&=", "|=", "^=", "<<", ">>", "{", "}", "(", ")", "[", "]", ",", ":",
    ";", ".", "=", "<", ">", "+", "-", "*", "/", "%", "!", "&", "|", "^",
];

fn digits(s: &str) -> usize {
    s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len())
}

/// Read one possibly escaped character. Returns it and its length in bytes.
fn character(s: &str) -> Option<(char, usize)> {
    let mut chars = s.chars();
    match chars.next()? {
        '\n' => None,
        '\\' => {
            let c = match chars.next()? {
                'n' => '\n',
                't' => '\t',
                c @ ('"' | '\'' | '\\') => c,
                _ => return None,
            };
            Some((c, 2))
        }
        c => Some((c, c.len_utf8())),
    }
}

pub fn lex(src: &str) -> Result<Vec<(Tok, usize)>, String> {
    let mut out = Vec::new();
    let mut line = 1;
    let mut rest = src;

    while let Some(c) = rest.chars().next() {
        let bad = |what: &str| format!("line {line}: {what}");
        let (tok, used) = if c.is_whitespace() {
            if c == '\n' {
                line += 1;
            }
            rest = &rest[c.len_utf8()..];
            continue;
        } else if rest.starts_with("//") {
            rest = &rest[rest.find('\n').unwrap_or(rest.len())..];
            continue;
        } else if c.is_ascii_digit() {
            let mut end = digits(rest);
            let after = &rest[end..];
           // let float = after.starts_with('.') && after[1..].starts_with(|c: char| c.is_ascii_digit());
           
                       let after_dot = matches!(out.last(), Some((Tok::Sym("."), _)));
            let float = !after_dot
                && after.starts_with('.')
                && after[1..].starts_with(|c: char| c.is_ascii_digit());
           
            if float {
                end += 1 + digits(&after[1..]);
            }
            if rest[end..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
                return Err(bad("bad number"));
            }
            let text = &rest[..end];
            let tok = if float {
                Tok::Float(text.parse().map_err(|_| bad("bad number"))?)
            } else {
                Tok::Int(text.parse().map_err(|_| bad("number is too large"))?)
            };
            (tok, end)
        } else if c.is_ascii_alphabetic() || c == '_' {
            let end = rest
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .unwrap_or(rest.len());
            (Tok::Ident(rest[..end].to_string()), end)
        } else if c == '"' {
            let mut text = String::new();
            let mut at = 1;
            while !rest[at..].starts_with('"') {
                let (c, n) = character(&rest[at..]).ok_or_else(|| bad("bad string"))?;
                text.push(c);
                at += n;
            }
            (Tok::Str(text), at + 1)
        } else if c == '\'' {
            let (value, n) = character(&rest[1..]).ok_or_else(|| bad("bad character"))?;
            if !rest[1 + n..].starts_with('\'') {
                return Err(bad("bad character"));
            }
            (Tok::Char(value), n + 2)
        } else if let Some(s) = SYMBOLS.iter().find(|s| rest.starts_with(**s)) {
            (Tok::Sym(s), s.len())
        } else {
            return Err(bad(&format!("unexpected character `{c}`")));
        };
        out.push((tok, line));
        rest = &rest[used..];
    }
    out.push((Tok::Eof, line));
    Ok(out)
}
