//! Reading SQLite's own `CREATE TABLE` text, for what its pragmas do not report: CHECK
//! constraints, collations, AUTOINCREMENT and table options. Rebuilding a table writes a new
//! `CREATE TABLE`, so whatever cannot be written back is reported in `unsupported`.

use std::collections::HashMap;

#[derive(Debug, Default, PartialEq)]
pub(super) struct ParsedTable {
    /// Name (often none) and expression.
    pub checks: Vec<(Option<String>, String)>,
    /// By lowercase column name.
    pub collations: HashMap<String, String>,
    pub autoincrement: bool,
    pub options: String,
    /// Something a rebuild would lose.
    pub unsupported: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Word,
    Quoted,
    Text,
    Mark(char),
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Token {
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
    /// Open parentheses before this token (a parenthesis counts as outside its own group).
    pub depth: usize,
}

pub(super) fn tokens(sql: &str) -> Vec<Token> {
    let bytes = sql.as_bytes();
    let mut out = Vec::new();
    let (mut i, mut depth) = (0, 0usize);
    let word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$' || byte >= 0x80;
    while i < bytes.len() {
        let start = i;
        match bytes[i] {
            c if c.is_ascii_whitespace() => i += 1,
            b'-' if bytes.get(i + 1) == Some(&b'-') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => i = sql[i + 2..].find("*/").map_or(bytes.len(), |end| i + end + 4),
            quote @ (b'\'' | b'"' | b'`' | b'[') => {
                let close = if quote == b'[' { b']' } else { quote };
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == close {
                        if quote != b'[' && bytes.get(i + 1) == Some(&close) {
                            i += 2;
                            continue;
                        }
                        break;
                    }
                    i += 1;
                }
                i = (i + 1).min(bytes.len());
                out.push(Token { kind: if quote == b'\'' { Kind::Text } else { Kind::Quoted }, start, end: i, depth });
            }
            c if word(c) => {
                while i < bytes.len() && word(bytes[i]) {
                    i += 1;
                }
                out.push(Token { kind: Kind::Word, start, end: i, depth });
            }
            c => {
                i += 1;
                if c == b')' {
                    depth = depth.saturating_sub(1);
                }
                out.push(Token { kind: Kind::Mark(c as char), start, end: i, depth });
                if c == b'(' {
                    depth += 1;
                }
            }
        }
    }
    out
}

pub(super) fn unquote(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(quote @ ('"' | '`' | '\'')) => text[1..text.len() - 1].replace(&format!("{quote}{quote}"), &quote.to_string()),
        Some('[') => text[1..text.len() - 1].to_string(),
        _ => text.to_string(),
    }
}

/// An expression without the comments in it.
pub(super) fn without_comments(sql: &str) -> String {
    let mut out = String::new();
    let mut last = 0;
    let end = Token { kind: Kind::Text, start: sql.len(), end: sql.len(), depth: 0 };
    for token in tokens(sql).iter().chain([&end]) {
        let between = &sql[last..token.start];
        out += if between.trim().is_empty() { between } else { " " };
        out += &sql[token.start..token.end];
        last = token.end;
    }
    out.trim().to_string()
}

pub(super) fn parse_create_table(sql: &str) -> ParsedTable {
    let mut parsed = ParsedTable::default();
    let all = tokens(sql);
    let text = |token: &Token| &sql[token.start..token.end];
    let is = |token: &Token, word: &str| token.kind == Kind::Word && text(token).eq_ignore_ascii_case(word);
    let open = all.iter().position(|token| token.kind == Kind::Mark('('));
    if all.get(1).is_some_and(|token| is(token, "VIRTUAL")) {
        parsed.unsupported = Some("VIRTUAL TABLE".into());
        return parsed;
    }
    let close = open.and_then(|open| all.iter().skip(open).position(|token| token.kind == Kind::Mark(')') && token.depth == 0).map(|n| n + open));
    let (Some(open), Some(close)) = (open, close) else {
        parsed.unsupported = Some("CREATE TABLE".into());
        return parsed;
    };
    parsed.options = all[close + 1..].iter().filter(|token| token.kind != Kind::Mark(';')).map(text).collect::<Vec<_>>().join(" ").replace(" ,", ",");

    for item in all[open + 1..close].split(|token| token.kind == Kind::Mark(',') && token.depth == 1) {
        let Some(first) = item.first() else { continue };
        let table_level = ["CONSTRAINT", "PRIMARY", "UNIQUE", "CHECK", "FOREIGN"].iter().any(|word| is(first, word));
        let column = (!table_level).then(|| unquote(text(first)).to_lowercase());
        let mut name: Option<String> = None;
        for (i, token) in item.iter().enumerate().skip(usize::from(!table_level)) {
            let next = item.get(i + 1);
            if token.depth > 1 {
                let key = table_level && !item.iter().any(|token| token.depth == 1 && (is(token, "CHECK") || is(token, "FOREIGN")));
                if key && (is(token, "COLLATE") || is(token, "DESC")) {
                    parsed.unsupported = Some(format!("{} in a key", text(token).to_uppercase()));
                }
                continue;
            }
            if is(token, "CONSTRAINT") {
                name = next.map(|token| unquote(text(token)));
            } else if is(token, "COLLATE") {
                if let (Some(column), Some(next)) = (&column, next) {
                    parsed.collations.insert(column.clone(), unquote(text(next)));
                }
            } else if is(token, "CHECK") {
                let end = item[i + 1..].iter().find(|token| token.kind == Kind::Mark(')') && token.depth == 1);
                if let (Some(next), Some(end)) = (next, end) {
                    parsed.checks.push((name.take(), without_comments(&sql[next.end..end.start])));
                }
            } else if is(token, "AUTOINCREMENT") {
                parsed.autoincrement = true;
            } else if is(token, "CONFLICT") {
                parsed.unsupported = Some("ON CONFLICT".into());
            } else if is(token, "DEFERRABLE") {
                parsed.unsupported = Some("DEFERRABLE".into());
            } else if ["PRIMARY", "UNIQUE", "REFERENCES", "NOT", "DEFAULT"].iter().any(|word| is(token, word)) {
                name = None;
            }
        }
    }
    parsed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_pragmas_leave_out() {
        let parsed = parse_create_table(
            "CREATE TABLE \"odd (name\" (id INTEGER PRIMARY KEY AUTOINCREMENT, -- a, comment\n \
             [the name] TEXT COLLATE NOCASE DEFAULT 'a, (b' CHECK (length(\"the name\") > 1), n DECIMAL(10, 2),\n \
             CONSTRAINT positive CHECK (n > 0 AND (n < 9)), UNIQUE (n)) STRICT, WITHOUT ROWID;",
        );
        assert!(parsed.autoincrement);
        assert_eq!(parsed.collations.get("the name").map(String::as_str), Some("NOCASE"));
        assert_eq!(parsed.checks, [(None, "length(\"the name\") > 1".into()), (Some("positive".into()), "n > 0 AND (n < 9)".into())]);
        assert_eq!(parsed.options, "STRICT, WITHOUT ROWID");
        assert_eq!(parsed.unsupported, None);
    }

    #[test]
    fn reports_what_a_rebuild_would_lose() {
        let lost = |sql: &str| parse_create_table(sql).unsupported;
        assert_eq!(lost("CREATE TABLE t (a INT UNIQUE ON CONFLICT IGNORE)").as_deref(), Some("ON CONFLICT"));
        assert_eq!(lost("CREATE TABLE t (a INT REFERENCES b(id) DEFERRABLE INITIALLY DEFERRED)").as_deref(), Some("DEFERRABLE"));
        assert_eq!(lost("CREATE TABLE t (a TEXT, PRIMARY KEY (a COLLATE NOCASE))").as_deref(), Some("COLLATE in a key"));
        assert_eq!(lost("CREATE VIRTUAL TABLE t USING fts5(a)").as_deref(), Some("VIRTUAL TABLE"));
        assert_eq!(lost("CREATE TABLE t (a TEXT, b TEXT, CHECK (a COLLATE NOCASE <> b))"), None);
    }
}
