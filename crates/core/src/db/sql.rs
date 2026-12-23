//! SQL text: quoting, parameters, and what a statement does.

use super::saved::Engine;
use super::types::TableRef;

pub(super) fn quote(engine: Engine, identifier: &str) -> String {
    match engine {
        Engine::Mysql => format!("`{}`", identifier.replace('`', "``")),
        Engine::Postgres | Engine::Sqlite => format!("\"{}\"", identifier.replace('"', "\"\"")),
    }
}

pub(super) fn qualified(engine: Engine, table: &TableRef) -> String {
    if table.schema.is_empty() {
        quote(engine, &table.name)
    } else {
        format!("{}.{}", quote(engine, &table.schema), quote(engine, &table.name))
    }
}

/// With its semicolon: on a line of its own when the last line may end in a comment.
pub(super) fn closed(sql: &str) -> String {
    let sql = sql.trim_end();
    let comment = sql.lines().last().is_some_and(|line| line.contains("--") || line.contains('#'));
    format!("{sql}{};", if comment { "\n" } else { "" })
}

/// The `n`th parameter (from 1); PostgreSQL casts it to `cast` (a column type).
pub(super) fn param(engine: Engine, n: usize, cast: Option<&str>) -> String {
    match (engine, cast) {
        (Engine::Postgres, Some(cast)) => format!("CAST(${n} AS {cast})"),
        (Engine::Postgres, None) => format!("${n}"),
        _ => "?".to_string(),
    }
}

/// What one statement of a batch does, for safe mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatementKind {
    Read,
    Write,
    /// Changes the schema; MariaDB commits the open transaction first.
    Ddl,
    Begin,
    /// COMMIT, ROLLBACK, END.
    Finish,
}

pub fn statement_kind(statement: &str) -> StatementKind {
    let words: Vec<String> = statement
        .split(|c: char| c.is_whitespace() || c == '(')
        .filter(|word| !word.is_empty())
        .take(2)
        .map(str::to_ascii_uppercase)
        .collect();
    let first = words.first().map(String::as_str).unwrap_or("");
    let second = words.get(1).map(String::as_str).unwrap_or("");
    let writes = || {
        let upper = statement.to_ascii_uppercase();
        ["INSERT ", "UPDATE ", "DELETE ", "MERGE "].iter().any(|word| upper.contains(word))
    };
    match first {
        // Unlike a plain EXPLAIN, this runs the statement.
        "EXPLAIN" if statement.to_ascii_uppercase().contains("ANALYZE") && writes() => StatementKind::Write,
        "SELECT" | "SHOW" | "DESCRIBE" | "DESC" | "EXPLAIN" | "VALUES" | "TABLE" | "PRAGMA" | "USE" | "SET" => StatementKind::Read,
        "WITH" if writes() => StatementKind::Write,
        "WITH" => StatementKind::Read,
        "BEGIN" if !second.is_empty() && !matches!(second, "TRANSACTION" | "WORK" | "DEFERRED" | "IMMEDIATE" | "EXCLUSIVE") => StatementKind::Write,
        "BEGIN" | "START" => StatementKind::Begin,
        "COMMIT" | "ROLLBACK" | "END" | "ABORT" if second != "TO" => StatementKind::Finish,
        "CREATE" | "ALTER" | "DROP" | "TRUNCATE" | "RENAME" | "GRANT" | "REVOKE" => StatementKind::Ddl,
        _ => StatementKind::Write,
    }
}
