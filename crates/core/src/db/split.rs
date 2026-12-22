//! Splitting SQL into statements the way each server reads it: quotes, comments, PostgreSQL's
//! `$tag$` strings, MariaDB's `/*! ... */` and `DELIMITER`, and the bodies of routines and
//! triggers. Text goes in line by line, so a file of any size can be read.

use super::saved::Engine;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Statement {
    /// As written, to run it.
    pub text: String,
    /// Without comments, to see what it does.
    pub bare: String,
    /// The line it starts on, from 1.
    pub line: u64,
}

#[derive(Debug, Clone, PartialEq)]
enum State {
    Normal,
    Quote { end: u8, escapes: bool },
    Comment(u32),
    Dollar(String),
}

/// What the words so far say about `;` inside the statement.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Body {
    Unknown,
    /// It ends at the next `;`.
    Plain,
    /// A routine or trigger: `;` between BEGIN and END belong to it.
    Routine,
}

pub(super) struct Splitter {
    engine: Engine,
    delimiter: String,
    state: State,
    text: String,
    bare: String,
    line: u64,
    start: u64,
    /// Inside MariaDB's `/*! ... */`, whose content runs.
    conditional: bool,
    body: Body,
    words: u32,
    previous: String,
    depth: i32,
    parens: i32,
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

impl Splitter {
    pub fn new(engine: Engine) -> Self {
        Self {
            engine,
            delimiter: ";".into(),
            state: State::Normal,
            text: String::new(),
            bare: String::new(),
            line: 0,
            start: 1,
            conditional: false,
            body: Body::Unknown,
            words: 0,
            previous: String::new(),
            depth: 0,
            parens: 0,
        }
    }

    /// Between statements.
    pub fn idle(&self) -> bool {
        self.state == State::Normal && self.bare.trim().is_empty()
    }

    fn push(&mut self, part: &str) {
        if self.bare.trim().is_empty() {
            self.start = self.line;
        }
        self.text.push_str(part);
        self.bare.push_str(part);
    }

    fn end(&mut self, out: &mut Vec<Statement>) {
        let (text, bare) = (std::mem::take(&mut self.text), std::mem::take(&mut self.bare));
        if !bare.trim().is_empty() {
            out.push(Statement { text: text.trim().to_string(), bare: bare.trim().to_string(), line: self.start });
        }
        (self.body, self.words, self.depth, self.parens) = (Body::Unknown, 0, 0, 0);
        self.previous.clear();
    }

    fn word(&mut self, word: &str) {
        self.words += 1;
        if self.words == 1 && !word.eq_ignore_ascii_case("CREATE") {
            self.body = Body::Plain;
        }
        if self.body == Body::Plain {
            return;
        }
        let word = word.to_ascii_uppercase();
        if self.body == Body::Unknown {
            let mysql = self.engine == Engine::Mysql;
            match word.as_str() {
                "FUNCTION" | "PROCEDURE" => self.body = Body::Routine,
                "TRIGGER" => self.body = if self.engine == Engine::Postgres { Body::Plain } else { Body::Routine },
                "EVENT" if mysql => self.body = Body::Routine,
                "TABLE" | "VIEW" | "INDEX" | "DATABASE" | "SCHEMA" | "SEQUENCE" | "TYPE" | "USER" | "ROLE" | "RULE" | "DOMAIN" | "EXTENSION" => self.body = Body::Plain,
                _ => {}
            }
        } else {
            match word.as_str() {
                "CASE" if self.previous == "END" => {}
                "BEGIN" => self.depth += 1,
                "CASE" if self.depth > 0 => self.depth += 1,
                "END" => self.depth -= 1,
                // `END IF` closes something that was not counted.
                "IF" | "LOOP" | "WHILE" | "REPEAT" | "FOR" if self.previous == "END" => self.depth += 1,
                _ => {}
            }
        }
        self.previous = word;
    }

    fn splits_here(&self) -> bool {
        if self.conditional {
            return false;
        }
        // Somebody who set a delimiter took care of the bodies.
        self.delimiter != ";" || (self.depth <= 0 && (self.parens <= 0 || self.engine != Engine::Postgres))
    }

    /// Take one line, with its line break; statements that end in it go to `out`.
    pub fn feed(&mut self, line: &str, out: &mut Vec<Statement>) {
        self.line += 1;
        if self.engine == Engine::Mysql && self.idle() && line.trim_start().get(..10).is_some_and(|word| word.eq_ignore_ascii_case("DELIMITER ")) {
            if let Some(delimiter) = line.split_whitespace().nth(1) {
                self.delimiter = delimiter.to_string();
                return;
            }
        }
        let bytes = line.as_bytes();
        let at = |i: usize| bytes.get(i).copied().unwrap_or(0);
        let mut i = 0;
        while i < bytes.len() {
            match self.state.clone() {
                State::Quote { end, escapes } => {
                    let mut j = i;
                    while j < bytes.len() {
                        if escapes && bytes[j] == b'\\' {
                            j += 2;
                            continue;
                        }
                        j += 1;
                        if bytes[j - 1] == end {
                            self.state = State::Normal;
                            break;
                        }
                    }
                    let j = j.min(bytes.len());
                    self.push(&line[i..j]);
                    i = j;
                }
                State::Dollar(tag) => {
                    let j = match line[i..].find(&tag) {
                        Some(found) => {
                            self.state = State::Normal;
                            i + found + tag.len()
                        }
                        None => bytes.len(),
                    };
                    self.push(&line[i..j]);
                    i = j;
                }
                State::Comment(depth) => {
                    let mut depth = depth;
                    let mut j = i;
                    while j < bytes.len() && depth > 0 {
                        if bytes[j] == b'*' && at(j + 1) == b'/' {
                            depth -= 1;
                            j += 2;
                        } else if self.engine == Engine::Postgres && bytes[j] == b'/' && at(j + 1) == b'*' {
                            depth += 1;
                            j += 2;
                        } else {
                            j += 1;
                        }
                    }
                    self.text.push_str(&line[i..j]);
                    if depth == 0 {
                        self.bare.push(' ');
                        self.state = State::Normal;
                    } else {
                        self.state = State::Comment(depth);
                    }
                    i = j;
                }
                State::Normal => i = self.normal(line, i, out),
            }
        }
    }

    fn normal(&mut self, line: &str, i: usize, out: &mut Vec<Statement>) -> usize {
        let bytes = line.as_bytes();
        let at = |i: usize| bytes.get(i).copied().unwrap_or(0);
        let mysql = self.engine == Engine::Mysql;
        if line[i..].starts_with(&self.delimiter) && self.splits_here() {
            self.end(out);
            return i + self.delimiter.len();
        }
        match bytes[i] {
            quote @ (b'\'' | b'"' | b'`') => {
                let escape_string = i > 0 && at(i - 1).eq_ignore_ascii_case(&b'e') && (i == 1 || !is_word(at(i - 2)));
                let escapes = (mysql && quote != b'`') || (self.engine == Engine::Postgres && quote == b'\'' && escape_string);
                self.push(&line[i..=i]);
                self.state = State::Quote { end: quote, escapes };
                i + 1
            }
            b'-' if at(i + 1) == b'-' && (!mysql || at(i + 2) <= b' ') => self.skip_line(line, i),
            b'#' if mysql => self.skip_line(line, i),
            b'/' if at(i + 1) == b'*' => {
                let runs = if at(i + 2) == b'!' { 3 } else if at(i + 2) == b'M' && at(i + 3) == b'!' { 4 } else { 0 };
                if mysql && runs > 0 {
                    let mut j = i + runs;
                    while at(j).is_ascii_digit() {
                        j += 1;
                    }
                    self.text.push_str(&line[i..j]);
                    self.bare.push(' ');
                    self.conditional = true;
                    return j;
                }
                self.text.push_str(&line[i..i + 2]);
                self.state = State::Comment(1);
                i + 2
            }
            b'*' if self.conditional && at(i + 1) == b'/' => {
                self.text.push_str("*/");
                self.bare.push(' ');
                self.conditional = false;
                i + 2
            }
            b'$' if self.engine == Engine::Postgres && !at(i + 1).is_ascii_digit() => {
                let mut j = i + 1;
                while is_word(at(j)) {
                    j += 1;
                }
                if at(j) != b'$' {
                    self.push(&line[i..=i]);
                    return i + 1;
                }
                self.push(&line[i..=j]);
                self.state = State::Dollar(line[i..=j].to_string());
                j + 1
            }
            first if is_word(first) => {
                let mut j = i;
                // `$` may be part of a name (but opens no string there).
                while is_word(at(j)) || (at(j) == b'$' && j > i) {
                    j += 1;
                }
                self.push(&line[i..j]);
                self.word(&line[i..j]);
                j
            }
            other => {
                match other {
                    b'(' => self.parens += 1,
                    b')' => self.parens -= 1,
                    _ => {}
                }
                self.push(&line[i..=i]);
                i + 1
            }
        }
    }

    fn skip_line(&mut self, line: &str, from: usize) -> usize {
        self.text.push_str(&line[from..]);
        self.bare.push('\n');
        line.len()
    }

    /// Lines somebody else read (the rows after a COPY).
    pub fn skip_lines(&mut self, lines: u64) {
        self.line += lines;
    }

    /// What is left at the end of the text.
    pub fn finish(&mut self, out: &mut Vec<Statement>) {
        self.end(out);
    }
}

/// The statements of `sql`, without their comments.
pub fn split_statements(engine: Engine, sql: &str) -> Vec<String> {
    let mut splitter = Splitter::new(engine);
    let mut out = Vec::new();
    sql.split_inclusive('\n').for_each(|line| splitter.feed(line, &mut out));
    splitter.finish(&mut out);
    out.into_iter().map(|statement| statement.bare).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count(engine: Engine, sql: &str) -> usize {
        split_statements(engine, sql).len()
    }

    #[test]
    fn each_engine_reads_its_own_way() {
        use Engine::*;
        // `#` is an operator in PostgreSQL and a comment in MariaDB.
        assert_eq!(count(Postgres, "SELECT a #> '{x}'; DELETE FROM t"), 2);
        assert_eq!(count(Mysql, "SELECT 1 # x; DELETE FROM t"), 1);
        // A backslash escapes in MariaDB, and in PostgreSQL only in E''.
        assert_eq!(count(Mysql, r"SELECT 'a\'; b'; SELECT 2"), 2);
        assert_eq!(count(Postgres, r"SELECT 'C:\'; SELECT 2"), 2);
        assert_eq!(count(Postgres, r"SELECT E'a\'; b'; SELECT 2"), 2);
        assert_eq!(count(Sqlite, r"SELECT 'C:\'; SELECT 2"), 2);
        assert_eq!(count(Mysql, "SELECT 5--3; SELECT 2"), 2);
        assert_eq!(count(Postgres, "/* a /* b; */ c; */ SELECT 1; SELECT 'é;';"), 2);
        assert_eq!(split_statements(Mysql, "/*!40101 DELETE FROM t */;"), ["DELETE FROM t"]);
        assert_eq!(count(Postgres, "CREATE RULE r AS ON INSERT TO t DO (DELETE FROM a; DELETE FROM b); SELECT 1"), 2);
        assert_eq!(count(Postgres, "SELECT $1; SELECT $a$ ; $b$ ; $a$; SELECT a$b$c"), 3);
    }

    #[test]
    fn bodies_stay_whole() {
        use Engine::*;
        let body = "CREATE PROCEDURE p()\nBEGIN\n IF a THEN SET x = 1; END IF;\n CASE WHEN a THEN SET x = 2; END CASE;\n SET x = CASE a WHEN 1 THEN 2 END;\nEND; SELECT 1;";
        assert_eq!(count(Mysql, body), 2);
        assert_eq!(count(Sqlite, "CREATE TEMP TRIGGER t AFTER INSERT ON a BEGIN UPDATE a SET b = CASE WHEN 1 THEN 2 END; SELECT 1; END; SELECT 1"), 2);
        assert_eq!(count(Postgres, "CREATE OR REPLACE FUNCTION f() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT 1; SELECT 2; END; SELECT 1"), 2);
        assert_eq!(count(Postgres, "CREATE TRIGGER t BEFORE INSERT ON a FOR EACH ROW EXECUTE FUNCTION f(); SELECT 1"), 2);
        assert_eq!(count(Mysql, "CREATE TABLE t (begin int); SELECT 1"), 2);
        let delimited = "DELIMITER ;;\nCREATE TRIGGER t BEFORE INSERT ON a FOR EACH ROW SET x = 1; SET y = 2;;\nDELIMITER ;\nSELECT 1;";
        assert_eq!(count(Mysql, delimited), 2);
        let mut splitter = Splitter::new(Mysql);
        let mut out = Vec::new();
        "-- note\n\nSELECT 1;\nSELECT\n2;".split_inclusive('\n').for_each(|line| splitter.feed(line, &mut out));
        splitter.finish(&mut out);
        assert_eq!(out.iter().map(|statement| statement.line).collect::<Vec<_>>(), [3, 4]);
    }
}
