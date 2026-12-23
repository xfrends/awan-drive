//! The SQL that creates and changes tables, from designs. Nothing here talks to a server: every
//! function turns designs into statements, which the window shows before they run.

use super::design::*;
use super::saved::Engine;
use super::split::split_statements;
use super::sql::{qualified, quote};
use super::types::TableRef;
use crate::error::{AppError, Result};

/// A string literal.
pub(super) fn literal(engine: Engine, text: &str) -> String {
    let text = text.replace('\'', "''");
    match engine {
        Engine::Mysql => format!("'{}'", text.replace('\\', "\\\\")),
        _ => format!("'{text}'"),
    }
}

fn unsupported(what: impl Into<String>) -> AppError {
    AppError::new("db_design_unsupported", what)
}

/// A name for a database, schema or table.
pub(super) fn check_name(name: &str) -> Result<()> {
    if name.trim().is_empty() || name.chars().count() > 128 || name.chars().any(char::is_control) {
        return Err(AppError::invalid("the name is not valid"));
    }
    Ok(())
}

/// One type or expression: parentheses and quotes closed, no comment, no second statement.
fn check_fragment(engine: Engine, text: &str, what: &str) -> Result<()> {
    let bad = || AppError::invalid(format!("{what} is not valid: {text}"));
    let (mut depth, mut quote) = (0i32, None);
    let mut previous = ' ';
    for c in text.chars() {
        match quote {
            Some(open) => {
                if c == open {
                    quote = None;
                }
            }
            None => match c {
                '\'' | '"' | '`' => quote = Some(c),
                '(' => depth += 1,
                ')' => depth -= 1,
                ';' => return Err(bad()),
                '-' if previous == '-' => return Err(bad()),
                '*' if previous == '/' => return Err(bad()),
                _ => {}
            },
        }
        if depth < 0 {
            return Err(bad());
        }
        previous = c;
    }
    if depth != 0 || quote.is_some() || split_statements(engine, text).len() != 1 {
        return Err(bad());
    }
    Ok(())
}

const ACTIONS: [&str; 5] = ["NO ACTION", "RESTRICT", "CASCADE", "SET NULL", "SET DEFAULT"];

/// The design with names trimmed and what follows from other choices filled in, or why it cannot
/// be built.
pub(super) fn checked(engine: Engine, design: &TableDesign) -> Result<TableDesign> {
    let mut design = design.clone();
    check_name(&design.name)?;
    if design.columns.is_empty() {
        return Err(AppError::invalid("the table needs at least one column"));
    }
    let mut names: Vec<String> = Vec::new();
    for column in &mut design.columns {
        check_name(&column.name)?;
        if names.iter().any(|name| name.eq_ignore_ascii_case(&column.name)) {
            return Err(AppError::invalid(format!("two columns are named {}", column.name)));
        }
        names.push(column.name.clone());
        column.data_type = column.data_type.trim().to_string();
        // SQLite columns may have no type.
        if !(column.data_type.is_empty() && engine == Engine::Sqlite) {
            check_fragment(engine, &column.data_type, "the type")?;
        }
        column.default = column.default.take().map(|text| text.trim().to_string()).filter(|text| !text.is_empty());
        if let Some(default) = &column.default {
            check_fragment(engine, default, "the default")?;
        }
        if engine != Engine::Sqlite && design.primary_key.contains(&column.name) {
            column.nullable = false;
        }
        if engine == Engine::Postgres && column.auto_increment {
            column.nullable = false;
        }
    }
    let known = |columns: &[String], what: &str| -> Result<()> {
        if columns.is_empty() {
            return Err(AppError::invalid(format!("{what} needs at least one column")));
        }
        match columns.iter().find(|column| !names.contains(column)) {
            Some(column) => Err(AppError::invalid(format!("{what} uses a column that is not there: {column}"))),
            None => Ok(()),
        }
    };
    if !design.primary_key.is_empty() {
        known(&design.primary_key, "the primary key")?;
    }
    for index in design.indexes.iter().filter(|index| !index.custom) {
        known(&index.columns, "an index")?;
        if !index.constraint {
            check_name(&index.name)?;
        }
    }
    for key in &design.foreign_keys {
        known(&key.columns, "a foreign key")?;
        check_name(&key.ref_table)?;
        if !key.ref_columns.is_empty() && key.ref_columns.len() != key.columns.len() {
            return Err(AppError::invalid("a foreign key needs as many columns on both sides"));
        }
        if engine != Engine::Sqlite && key.ref_columns.is_empty() {
            return Err(AppError::invalid("a foreign key needs the columns it refers to"));
        }
        if ![&key.on_delete, &key.on_update].iter().all(|action| ACTIONS.contains(&action.as_str())) {
            return Err(AppError::invalid("a foreign key action is not valid"));
        }
    }
    for check in &mut design.checks {
        check.expression = check.expression.trim().to_string();
        check_fragment(engine, &check.expression, "the check")?;
    }
    if engine == Engine::Sqlite {
        if let Some(column) = design.columns.iter().find(|column| column.auto_increment) {
            if design.primary_key != [column.name.clone()] || !column.data_type.eq_ignore_ascii_case("INTEGER") {
                return Err(AppError::invalid("AUTOINCREMENT needs an INTEGER column that is the whole primary key"));
            }
        }
    }
    Ok(design)
}

fn list(engine: Engine, columns: &[String]) -> String {
    columns.iter().map(|column| quote(engine, column)).collect::<Vec<_>>().join(", ")
}

/// Whether a default can stand without parentheses (MySQL and SQLite want them around anything
/// computed).
fn plain_default(text: &str) -> bool {
    let upper = text.to_ascii_uppercase();
    let quoted = |text: &str| text.len() > 1 && text.starts_with('\'') && text.ends_with('\'') && !text[1..text.len() - 1].replace("''", "").contains('\'');
    text.parse::<f64>().is_ok()
        || matches!(upper.as_str(), "NULL" | "TRUE" | "FALSE" | "CURRENT_DATE" | "CURRENT_TIME" | "CURRENT_TIMESTAMP" | "NOW()")
        || (upper.starts_with("CURRENT_TIMESTAMP(") && upper.ends_with(')') && !upper[18..upper.len() - 1].contains(['(', ')']))
        || quoted(text)
        || (matches!(upper.chars().next(), Some('X' | 'B')) && quoted(&text[1..]))
}

/// Whether one pair of parentheses holds all of it: `(a + b)`, not `(a) + (b)`.
fn wrapped(text: &str) -> bool {
    let (mut depth, mut quote) = (0, None);
    for (i, c) in text.char_indices() {
        match (quote, c) {
            (Some(open), _) if c == open => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"' | '`') => quote = Some(c),
            (None, '(') => depth += 1,
            (None, ')') => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return i > 0 && i + 1 == text.len();
        }
    }
    false
}

fn default_sql(engine: Engine, text: &str) -> String {
    if engine == Engine::Postgres || wrapped(text) || plain_default(text) {
        text.to_string()
    } else {
        format!("({text})")
    }
}

/// `name type ...` as in CREATE TABLE and ADD COLUMN.
fn column_sql(engine: Engine, column: &ColumnDesign, primary_key: &[String]) -> String {
    let mut sql = format!("{} {}", quote(engine, &column.name), column.data_type).trim_end().to_string();
    if let Some(collation) = &column.collation {
        // A collation outlives a change of type only between text types.
        let kind = column.data_type.to_ascii_lowercase();
        if engine != Engine::Mysql || ["char", "text", "enum", "set"].iter().any(|word| kind.contains(word)) {
            sql += &format!(" COLLATE {collation}");
        }
    }
    if column.generated {
        sql += &format!(" GENERATED ALWAYS AS ({}) STORED", column.default.as_deref().unwrap_or_default());
    }
    if !column.nullable {
        sql += " NOT NULL";
    } else if engine == Engine::Mysql {
        sql += " NULL";
    }
    if engine == Engine::Mysql && column.invisible {
        sql += " INVISIBLE";
    }
    if let Some(default) = column.default.as_ref().filter(|_| !column.generated) {
        sql += &format!(" DEFAULT {}", default_sql(engine, default));
    }
    match engine {
        Engine::Mysql => {
            if let Some(on_update) = &column.on_update {
                sql += &format!(" ON UPDATE {on_update}");
            }
            if column.auto_increment {
                sql += " AUTO_INCREMENT";
            }
            if !column.comment.is_empty() {
                sql += &format!(" COMMENT {}", literal(engine, &column.comment));
            }
            if let Some(check) = &column.check {
                sql += &format!(" CHECK ({check})");
            }
        }
        Engine::Postgres if column.auto_increment => sql += " GENERATED BY DEFAULT AS IDENTITY",
        Engine::Sqlite if column.auto_increment && primary_key.len() == 1 => sql += " PRIMARY KEY AUTOINCREMENT",
        _ => {}
    }
    sql
}

fn constraint_name(engine: Engine, name: &str) -> String {
    if name.is_empty() { String::new() } else { format!("CONSTRAINT {} ", quote(engine, name)) }
}

fn foreign_key_sql(engine: Engine, key: &ForeignKeyDesign) -> String {
    let target = TableRef { schema: if engine == Engine::Sqlite { String::new() } else { key.ref_schema.clone() }, name: key.ref_table.clone() };
    let mut sql = format!(
        "{}FOREIGN KEY ({}) REFERENCES {}",
        constraint_name(engine, &key.name),
        list(engine, &key.columns),
        qualified(engine, &target)
    );
    if !key.ref_columns.is_empty() {
        sql += &format!(" ({})", list(engine, &key.ref_columns));
    }
    if key.on_delete != "NO ACTION" {
        sql += &format!(" ON DELETE {}", key.on_delete);
    }
    if key.on_update != "NO ACTION" {
        sql += &format!(" ON UPDATE {}", key.on_update);
    }
    sql
}

fn check_sql(engine: Engine, check: &CheckDesign) -> String {
    format!("{}CHECK ({})", constraint_name(engine, &check.name), check.expression)
}

fn create_index(engine: Engine, table: &TableRef, index: &IndexDesign) -> String {
    if index.custom {
        return index.definition.clone();
    }
    let unique = if index.unique { "UNIQUE " } else { "" };
    // SQLite puts the schema on the index, the others on the table.
    let (name, on) = match engine {
        Engine::Sqlite => (qualified(engine, &TableRef { schema: table.schema.clone(), name: index.name.clone() }), quote(engine, &table.name)),
        _ => (quote(engine, &index.name), qualified(engine, table)),
    };
    format!("CREATE {unique}INDEX {name} ON {on} ({})", list(engine, &index.columns))
}

fn comment_sql(engine: Engine, text: &str) -> String {
    if text.is_empty() { "NULL".into() } else { literal(engine, text) }
}

fn table_ref(design: &TableDesign) -> TableRef {
    TableRef { schema: design.schema.clone(), name: design.name.clone() }
}

/// `CREATE TABLE` under another name, without the indexes that are statements of their own.
fn create_body(engine: Engine, design: &TableDesign, table: &TableRef) -> String {
    let mut lines: Vec<String> = design.columns.iter().map(|column| column_sql(engine, column, &design.primary_key)).collect();
    let inline_key = engine == Engine::Sqlite && design.columns.iter().any(|column| column.auto_increment);
    if !design.primary_key.is_empty() && !inline_key {
        lines.push(format!("PRIMARY KEY ({})", list(engine, &design.primary_key)));
    }
    for index in &design.indexes {
        match engine {
            Engine::Mysql if !index.custom => {
                let kind = if index.unique { "UNIQUE INDEX" } else { "INDEX" };
                lines.push(format!("{kind} {} ({})", quote(engine, &index.name), list(engine, &index.columns)));
            }
            Engine::Sqlite if index.constraint => lines.push(format!("UNIQUE ({})", list(engine, &index.columns))),
            Engine::Postgres if index.constraint && !index.custom => {
                lines.push(format!("{}UNIQUE ({})", constraint_name(engine, &index.name), list(engine, &index.columns)));
            }
            _ => {}
        }
    }
    lines.extend(design.foreign_keys.iter().map(|key| foreign_key_sql(engine, key)));
    lines.extend(design.checks.iter().map(|check| check_sql(engine, check)));
    let mut sql = format!("CREATE TABLE {} (\n  {}\n)", qualified(engine, table), lines.join(",\n  "));
    if engine == Engine::Mysql && !design.comment.is_empty() {
        sql += &format!(" COMMENT = {}", literal(engine, &design.comment));
    }
    if engine == Engine::Sqlite && !design.options.is_empty() {
        sql += &format!(" {}", design.options);
    }
    sql
}

pub(super) fn create_table(engine: Engine, design: &TableDesign) -> Vec<String> {
    let table = table_ref(design);
    let mut statements = vec![create_body(engine, design, &table)];
    if engine != Engine::Mysql {
        statements.extend(design.indexes.iter().filter(|index| !index.constraint).map(|index| create_index(engine, &table, index)));
    }
    if engine == Engine::Postgres {
        if !design.comment.is_empty() {
            statements.push(format!("COMMENT ON TABLE {} IS {}", qualified(engine, &table), literal(engine, &design.comment)));
        }
        for column in design.columns.iter().filter(|column| !column.comment.is_empty()) {
            statements.push(column_comment(&table, column));
        }
    }
    statements
}

fn column_comment(table: &TableRef, column: &ColumnDesign) -> String {
    let pg = Engine::Postgres;
    format!("COMMENT ON COLUMN {}.{} IS {}", qualified(pg, table), quote(pg, &column.name), comment_sql(pg, &column.comment))
}

/// PostgreSQL: let an identity column continue after the values already in the table.
pub(super) fn continue_identity(table: &TableRef, column: &str) -> String {
    let pg = Engine::Postgres;
    let (target, name) = (qualified(pg, table), quote(pg, column));
    format!(
        "SELECT setval(pg_get_serial_sequence({}, {}), COALESCE(MAX({name}), 1), MAX({name}) IS NOT NULL) FROM {target}",
        literal(pg, &target),
        literal(pg, column)
    )
}

// ---------- Changing a table ----------

/// The current design with the new column names, so that both sides can be compared; and the
/// renames themselves.
fn renamed(current: &TableDesign, want: &TableDesign) -> (TableDesign, Vec<(String, String)>) {
    let pairs: Vec<(String, String)> = want
        .columns
        .iter()
        .filter_map(|column| column.original.clone().filter(|original| *original != column.name).map(|original| (original, column.name.clone())))
        .collect();
    let mut out = current.clone();
    let rename = |name: &mut String| {
        if let Some((_, to)) = pairs.iter().find(|(from, _)| from == name) {
            *name = to.clone();
        }
    };
    out.columns.iter_mut().for_each(|column| rename(&mut column.name));
    out.primary_key.iter_mut().for_each(rename);
    out.indexes.iter_mut().for_each(|index| index.columns.iter_mut().for_each(rename));
    for key in &mut out.foreign_keys {
        key.columns.iter_mut().for_each(rename);
        if key.ref_table == current.name && (key.ref_schema.is_empty() || key.ref_schema == current.schema) {
            key.ref_columns.iter_mut().for_each(rename);
        }
    }
    (out, pairs)
}

/// Renames one at a time, in an order where no name is taken (a swap goes through a spare name).
fn rename_steps(existing: &[String], mut pairs: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut names = existing.to_vec();
    let mut steps = Vec::new();
    while !pairs.is_empty() {
        let free = pairs.iter().position(|(from, to)| !names.iter().any(|name| name != from && name.eq_ignore_ascii_case(to)));
        let step = match free {
            Some(i) => pairs.remove(i),
            None => {
                let from = pairs[0].0.clone();
                let mut spare = format!("{from}_awan");
                while names.contains(&spare) {
                    spare.push('_');
                }
                pairs[0].0 = spare.clone();
                (from, spare)
            }
        };
        names.iter_mut().filter(|name| **name == step.0).for_each(|name| *name = step.1.clone());
        steps.push(step);
    }
    steps
}

/// The parts of a definition that differ between two lists: dropped (or changed) ones of
/// `current`, and new (or changed) ones of `want`.
fn difference<'a, T, F: Fn(&T, &T) -> bool>(current: &'a [T], want: &'a [T], same: F) -> (Vec<&'a T>, Vec<&'a T>) {
    let dropped = current.iter().filter(|old| !want.iter().any(|new| same(old, new))).collect();
    let added = want.iter().filter(|new| !current.iter().any(|old| same(old, new))).collect();
    (dropped, added)
}

fn same_index(a: &IndexDesign, b: &IndexDesign) -> bool {
    a.original == b.original && a.name == b.name && (a.custom || (a.columns == b.columns && a.unique == b.unique))
}

fn same_column(a: &ColumnDesign, b: &ColumnDesign) -> bool {
    ColumnDesign { original: None, ..a.clone() } == ColumnDesign { original: None, ..b.clone() }
}

/// What the designer does not show comes from the server's side, and the parts it may not change
/// must not have changed.
fn keep_hidden(current: &TableDesign, want: &mut TableDesign) -> Result<()> {
    want.schema = current.schema.clone();
    want.options = current.options.clone();
    want.primary_key_name = current.primary_key_name.clone();
    for column in &mut want.columns {
        let Some(original) = column.original.clone() else {
            (column.generated, column.collation, column.on_update, column.check, column.invisible) = (false, None, None, None, false);
            continue;
        };
        let old = current
            .columns
            .iter()
            .find(|old| old.name == original)
            .ok_or_else(|| AppError::new("db_design_stale", format!("the column {original} is no longer there")))?;
        column.generated = old.generated;
        column.collation = old.collation.clone();
        column.on_update = old.on_update.clone();
        column.invisible = old.invisible;
        column.check = old.check.as_ref().map(|check| check.replace(&quote(Engine::Mysql, &original), &quote(Engine::Mysql, &column.name)));
        if old.generated && !same_column(&ColumnDesign { name: column.name.clone(), check: column.check.clone(), ..old.clone() }, column) {
            return Err(unsupported(format!("generated column {original}")));
        }
    }
    for index in want.indexes.iter_mut().filter(|index| index.original.is_some()) {
        let old = current
            .indexes
            .iter()
            .find(|old| old.original == index.original)
            .ok_or_else(|| AppError::new("db_design_stale", format!("the index {} is no longer there", index.name)))?;
        (index.custom, index.constraint) = (old.custom, old.constraint);
        if old.custom {
            *index = old.clone();
        }
    }
    for key in want.foreign_keys.iter_mut().filter(|key| key.original.is_some()) {
        if let Some(old) = current.foreign_keys.iter().find(|old| old.original == key.original) {
            key.custom = old.custom;
        }
    }
    Ok(())
}

fn refuse_custom_keys(added: &[&ForeignKeyDesign]) -> Result<()> {
    match added.iter().find(|key| key.custom) {
        Some(key) => Err(unsupported(format!("DEFERRABLE / MATCH FULL ({})", key.name))),
        None => Ok(()),
    }
}

/// The statements that turn `current` (as loaded) into `want`, for MariaDB and PostgreSQL.
pub(super) fn alter_table(engine: Engine, current: &TableDesign, want: &TableDesign) -> Result<Vec<String>> {
    let mut want = checked(engine, want)?;
    keep_hidden(current, &mut want)?;
    let mut statements = match engine {
        Engine::Mysql => alter_mysql(current, &want)?,
        _ => alter_postgres(current, &want)?,
    };
    if want.name != current.name {
        statements.push(rename_table(engine, &table_ref(current), &want.name));
    }
    Ok(statements)
}

pub(super) fn rename_table(engine: Engine, table: &TableRef, name: &str) -> String {
    let to = match engine {
        Engine::Mysql => qualified(engine, &TableRef { schema: table.schema.clone(), name: name.into() }),
        _ => quote(engine, name),
    };
    format!("ALTER TABLE {} RENAME TO {to}", qualified(engine, table))
}

fn alter_mysql(current: &TableDesign, want: &TableDesign) -> Result<Vec<String>> {
    let my = Engine::Mysql;
    let target = qualified(my, &table_ref(current));
    let (old, _) = renamed(current, want);
    let (dropped_keys, added_keys) = difference(&old.foreign_keys, &want.foreign_keys, |a, b| a == b);
    let (dropped_indexes, added_indexes) = difference(&old.indexes, &want.indexes, same_index);
    let (dropped_checks, added_checks) = difference(&old.checks, &want.checks, |a, b| a == b);

    // Foreign keys go first and by themselves: one cannot be dropped and added again under the
    // same name in one statement.
    let first: Vec<String> = dropped_keys.iter().map(|key| format!("DROP FOREIGN KEY {}", quote(my, &key.name))).collect();
    let mut clauses: Vec<String> = Vec::new();
    clauses.extend(dropped_checks.iter().map(|check| format!("DROP CONSTRAINT {}", quote(my, &check.name))));
    clauses.extend(dropped_indexes.iter().map(|index| format!("DROP INDEX {}", quote(my, &index.name))));
    let new_key = old.primary_key != want.primary_key;
    if new_key && !old.primary_key.is_empty() {
        clauses.push("DROP PRIMARY KEY".into());
    }

    // Follow where each column stands, to say where one goes only when it moves.
    let kept = |column: &&ColumnDesign| want.columns.iter().any(|new| new.original == column.original);
    let mut order: Vec<String> = old.columns.iter().filter(kept).map(|column| column.name.clone()).collect();
    clauses.extend(old.columns.iter().filter(|column| !kept(column)).map(|column| format!("DROP COLUMN {}", quote(my, &column.name))));
    for (i, column) in want.columns.iter().enumerate() {
        let before = old.columns.iter().find(|old| column.original.is_some() && old.original == column.original);
        let stands = order.iter().position(|name| *name == column.name);
        let moves = stands != Some(i);
        if let Some(at) = stands {
            order.remove(at);
        }
        let last = i >= order.len();
        order.insert(i.min(order.len()), column.name.clone());
        let place = match i {
            _ if !moves || (last && before.is_none()) => String::new(),
            0 => " FIRST".to_string(),
            _ => format!(" AFTER {}", quote(my, &want.columns[i - 1].name)),
        };
        let definition = column_sql(my, column, &want.primary_key);
        match before {
            None => clauses.push(format!("ADD COLUMN {definition}{place}")),
            Some(before) => {
                let renames = column.original.as_deref() != Some(column.name.as_str());
                if !renames && !moves && same_column(&ColumnDesign { check: column.check.clone(), ..before.clone() }, column) {
                    continue;
                }
                if column.generated {
                    return Err(unsupported(format!("generated column {}", before.name)));
                }
                clauses.push(format!("CHANGE COLUMN {} {definition}{place}", quote(my, column.original.as_deref().unwrap_or_default())));
            }
        }
    }
    if new_key && !want.primary_key.is_empty() {
        clauses.push(format!("ADD PRIMARY KEY ({})", list(my, &want.primary_key)));
    }
    for index in added_indexes {
        let kind = if index.unique { "UNIQUE INDEX" } else { "INDEX" };
        clauses.push(format!("ADD {kind} {} ({})", quote(my, &index.name), list(my, &index.columns)));
    }
    clauses.extend(added_checks.iter().map(|check| format!("ADD {}", check_sql(my, check))));
    clauses.extend(added_keys.iter().map(|key| format!("ADD {}", foreign_key_sql(my, key))));
    if current.comment != want.comment {
        clauses.push(format!("COMMENT = {}", literal(my, &want.comment)));
    }
    Ok([first, clauses].iter().filter(|part| !part.is_empty()).map(|part| format!("ALTER TABLE {target}\n  {}", part.join(",\n  "))).collect())
}

fn alter_postgres(current: &TableDesign, want: &TableDesign) -> Result<Vec<String>> {
    let pg = Engine::Postgres;
    let table = table_ref(current);
    let target = qualified(pg, &table);
    let alter = |action: String| format!("ALTER TABLE {target} {action}");
    let (old, pairs) = renamed(current, want);
    let (dropped_keys, added_keys) = difference(&old.foreign_keys, &want.foreign_keys, |a, b| a == b);
    refuse_custom_keys(&added_keys)?;
    let (dropped_indexes, added_indexes) = difference(&old.indexes, &want.indexes, same_index);
    let (dropped_checks, added_checks) = difference(&old.checks, &want.checks, |a, b| a == b);
    let mut out: Vec<String> = Vec::new();
    let drop_constraint = |name: &str| alter(format!("DROP CONSTRAINT {}", quote(pg, name)));
    out.extend(dropped_keys.iter().map(|key| drop_constraint(&key.name)));
    out.extend(dropped_checks.iter().map(|check| drop_constraint(&check.name)));
    for index in dropped_indexes {
        out.push(match index.constraint {
            true => drop_constraint(&index.name),
            false => format!("DROP INDEX {}", qualified(pg, &TableRef { schema: table.schema.clone(), name: index.name.clone() })),
        });
    }
    let new_key = old.primary_key != want.primary_key;
    if let Some(name) = current.primary_key_name.as_ref().filter(|_| new_key && !old.primary_key.is_empty()) {
        out.push(drop_constraint(name));
    }
    let mut names = Vec::new();
    for column in &current.columns {
        if want.columns.iter().any(|new| new.original.as_deref() == Some(column.name.as_str())) {
            names.push(column.name.clone());
        } else {
            out.push(alter(format!("DROP COLUMN {}", quote(pg, &column.name))));
        }
    }
    for (from, to) in rename_steps(&names, pairs) {
        out.push(alter(format!("RENAME COLUMN {} TO {}", quote(pg, &from), quote(pg, &to))));
    }
    for column in &want.columns {
        let Some(before) = old.columns.iter().find(|old| column.original.is_some() && old.original == column.original) else {
            out.push(alter(format!("ADD COLUMN {}", column_sql(pg, column, &want.primary_key))));
            if !column.comment.is_empty() {
                out.push(column_comment(&table, column));
            }
            continue;
        };
        let change = |action: String| alter(format!("ALTER COLUMN {} {action}", quote(pg, &column.name)));
        let retyped = before.data_type != column.data_type;
        if before.auto_increment && !column.auto_increment {
            out.push(change("DROP IDENTITY".into()));
        }
        // A default is of the old type: put it aside while the type changes.
        let redefault = !column.generated && (before.default != column.default || (retyped && before.default.is_some()));
        if redefault && before.default.is_some() {
            out.push(change("DROP DEFAULT".into()));
        }
        if retyped {
            let collate = column.collation.as_ref().map(|name| format!(" COLLATE {name}")).unwrap_or_default();
            out.push(change(format!("TYPE {0}{collate} USING {1}::{0}", column.data_type, quote(pg, &column.name))));
        }
        if let Some(default) = column.default.as_ref().filter(|_| redefault) {
            out.push(change(format!("SET DEFAULT {default}")));
        }
        if before.nullable != column.nullable {
            out.push(change(if column.nullable { "DROP NOT NULL" } else { "SET NOT NULL" }.into()));
        }
        if column.auto_increment && !before.auto_increment {
            out.push(change("ADD GENERATED BY DEFAULT AS IDENTITY".into()));
            out.push(continue_identity(&table, &column.name));
        }
        if before.comment != column.comment {
            out.push(column_comment(&table, column));
        }
    }
    if new_key && !want.primary_key.is_empty() {
        out.push(alter(format!("ADD PRIMARY KEY ({})", list(pg, &want.primary_key))));
    }
    for index in added_indexes {
        out.push(match index.constraint {
            true => alter(format!("ADD {}UNIQUE ({})", constraint_name(pg, &index.name), list(pg, &index.columns))),
            false => create_index(pg, &table, index),
        });
    }
    out.extend(added_checks.iter().map(|check| alter(format!("ADD {}", check_sql(pg, check)))));
    out.extend(added_keys.iter().map(|key| alter(format!("ADD {}", foreign_key_sql(pg, key)))));
    if current.comment != want.comment {
        out.push(format!("COMMENT ON TABLE {target} IS {}", comment_sql(pg, &want.comment)));
    }
    Ok(out)
}

/// What rebuilding an SQLite table needs beside its design.
#[derive(Debug, Default)]
pub(super) struct SqliteExtras {
    /// The `CREATE TRIGGER` of each trigger on the table.
    pub triggers: Vec<String>,
    /// Something a rebuild would lose.
    pub unsupported: Option<String>,
}

/// The statements for an SQLite table, and whether they rebuild it (which must run outside the
/// window's transaction, with foreign keys off).
pub(super) fn alter_sqlite(current: &TableDesign, want: &TableDesign, extras: &SqliteExtras) -> Result<(Vec<String>, bool)> {
    let lite = Engine::Sqlite;
    let mut want = checked(lite, want)?;
    keep_hidden(current, &mut want)?;
    let table = table_ref(current);
    let target = qualified(lite, &table);
    let (old, pairs) = renamed(current, &want);
    let mut out: Vec<String> = Vec::new();

    let kept = old.columns.len();
    let same_start = want.columns.len() >= kept && old.columns.iter().zip(&want.columns).all(|(old, new)| old.original == new.original && same_column(old, new));
    let addable = |column: &ColumnDesign| {
        let constant = column.default.as_deref().is_none_or(|text| plain_default(text) && !text.to_ascii_uppercase().starts_with("CURRENT_"));
        let filled = column.default.as_deref().is_some_and(|text| !text.eq_ignore_ascii_case("NULL"));
        constant && (column.nullable || filled) && !column.auto_increment
    };
    let constraints = |design: &TableDesign| design.indexes.iter().filter(|index| index.constraint).map(|index| index.columns.clone()).collect::<Vec<_>>();
    let rebuild = !same_start
        || !want.columns[kept..].iter().all(addable)
        || old.primary_key != want.primary_key
        || old.foreign_keys != want.foreign_keys
        || old.checks != want.checks
        || constraints(&old) != constraints(&want);

    if rebuild {
        if let Some(what) = &extras.unsupported {
            return Err(unsupported(what.clone()));
        }
        if let Some(column) = current.columns.iter().find(|column| column.generated) {
            return Err(unsupported(format!("generated column {}", column.name)));
        }
        // Their text names columns, and would be written back with the old names.
        let named = !current.checks.is_empty() || !extras.triggers.is_empty() || current.indexes.iter().any(|index| index.custom);
        if !pairs.is_empty() && named {
            return Err(AppError::new("db_design_rename_first", "rename the columns first, then make the other changes"));
        }
    }
    let names: Vec<String> = current.columns.iter().map(|column| column.name.clone()).collect();
    for (from, to) in rename_steps(&names, pairs) {
        out.push(format!("ALTER TABLE {target} RENAME COLUMN {} TO {}", quote(lite, &from), quote(lite, &to)));
    }

    if rebuild {
        let spare = TableRef { schema: table.schema.clone(), name: format!("awan_new_{}", table.name) };
        out.push(create_body(lite, &want, &spare));
        let copied: Vec<String> = want.columns.iter().filter(|column| column.original.is_some()).map(|column| column.name.clone()).collect();
        if !copied.is_empty() {
            let columns = list(lite, &copied);
            out.push(format!("INSERT INTO {} ({columns}) SELECT {columns} FROM {target}", qualified(lite, &spare)));
        }
        let counts = |design: &TableDesign| design.columns.iter().any(|column| column.auto_increment);
        if counts(&old) && counts(&want) {
            // Numbers of deleted rows stay used.
            let sequence = qualified(lite, &TableRef { schema: table.schema.clone(), name: "sqlite_sequence".into() });
            let (new, name) = (literal(lite, &spare.name), literal(lite, &table.name));
            out.push(format!("DELETE FROM {sequence} WHERE name = {new}"));
            out.push(format!("INSERT INTO {sequence} (name, seq) SELECT {new}, seq FROM {sequence} WHERE name = {name}"));
        }
        out.push(format!("DROP TABLE {target}"));
        // So that views and other tables' foreign keys keep naming this table.
        out.push("PRAGMA legacy_alter_table = ON".into());
        out.push(rename_table(lite, &spare, &table.name));
        out.push("PRAGMA legacy_alter_table = OFF".into());
        out.extend(want.indexes.iter().filter(|index| !index.constraint).map(|index| create_index(lite, &table, index)));
        out.extend(extras.triggers.iter().cloned());
    } else {
        let (dropped, added) = difference(&old.indexes, &want.indexes, same_index);
        for index in dropped {
            out.push(format!("DROP INDEX {}", qualified(lite, &TableRef { schema: table.schema.clone(), name: index.name.clone() })));
        }
        for column in &want.columns[kept..] {
            out.push(format!("ALTER TABLE {target} ADD COLUMN {}", column_sql(lite, column, &want.primary_key)));
        }
        out.extend(added.iter().map(|index| create_index(lite, &table, index)));
    }
    if want.name != current.name {
        out.push(rename_table(lite, &table, &want.name));
    }
    Ok((out, rebuild))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str, data_type: &str) -> ColumnDesign {
        ColumnDesign { original: Some(name.into()), name: name.into(), data_type: data_type.into(), nullable: true, ..Default::default() }
    }

    fn design() -> TableDesign {
        TableDesign {
            schema: "shop".into(),
            name: "items".into(),
            columns: vec![ColumnDesign { nullable: false, ..column("id", "int") }, column("name", "varchar(40)"), column("price", "int")],
            primary_key: vec!["id".into()],
            primary_key_name: Some("items_pkey".into()),
            ..Default::default()
        }
    }

    #[test]
    fn nothing_changed_makes_no_sql() {
        for engine in [Engine::Mysql, Engine::Postgres] {
            assert_eq!(alter_table(engine, &design(), &design()).unwrap(), Vec::<String>::new());
        }
        assert_eq!(alter_sqlite(&design(), &design(), &SqliteExtras::default()).unwrap(), (vec![], false));
    }

    #[test]
    fn mysql_moves_and_changes_columns_in_one_statement() {
        let mut want = design();
        want.columns.swap(1, 2);
        want.columns[2].name = "cost".into();
        want.columns[2].default = Some("uuid()".into());
        want.columns.push(ColumnDesign { name: "note".into(), data_type: "text".into(), nullable: true, comment: "it's \\ odd".into(), ..Default::default() });
        let sql = alter_table(Engine::Mysql, &design(), &want).unwrap();
        let clauses = [
            "ALTER TABLE `shop`.`items`",
            "CHANGE COLUMN `price` `price` int NULL AFTER `id`,",
            "CHANGE COLUMN `name` `cost` varchar(40) NULL DEFAULT (uuid()),",
            "ADD COLUMN `note` text NULL COMMENT 'it''s \\\\ odd'",
        ];
        assert_eq!(sql, [clauses.join("\n  ")]);
    }

    #[test]
    fn postgres_swaps_names_and_retypes() {
        let mut want = design();
        want.columns[1].name = "price".into();
        want.columns[2].name = "name".into();
        want.columns[2].data_type = "bigint".into();
        let sql = alter_table(Engine::Postgres, &design(), &want).unwrap();
        assert_eq!(
            sql,
            [
                "ALTER TABLE \"shop\".\"items\" RENAME COLUMN \"name\" TO \"name_awan\"",
                "ALTER TABLE \"shop\".\"items\" RENAME COLUMN \"price\" TO \"name\"",
                "ALTER TABLE \"shop\".\"items\" RENAME COLUMN \"name_awan\" TO \"price\"",
                "ALTER TABLE \"shop\".\"items\" ALTER COLUMN \"name\" TYPE bigint USING \"name\"::bigint",
            ]
        );
    }

    #[test]
    fn sqlite_rebuilds_only_when_it_must() {
        let mut want = design();
        want.columns.push(ColumnDesign { name: "note".into(), data_type: "TEXT".into(), nullable: true, ..Default::default() });
        let (sql, rebuild) = alter_sqlite(&design(), &want, &SqliteExtras::default()).unwrap();
        assert!(!rebuild);
        assert_eq!(sql, ["ALTER TABLE \"shop\".\"items\" ADD COLUMN \"note\" TEXT"]);
        want.columns[3].nullable = false;
        assert!(alter_sqlite(&design(), &want, &SqliteExtras::default()).unwrap().1);
        let lossy = SqliteExtras { unsupported: Some("ON CONFLICT".into()), ..Default::default() };
        assert_eq!(alter_sqlite(&design(), &want, &lossy).unwrap_err().code, "db_design_unsupported");
    }

    #[test]
    fn odd_input_is_refused() {
        let refuse = |change: fn(&mut TableDesign)| {
            let mut want = design();
            change(&mut want);
            alter_table(Engine::Mysql, &design(), &want).unwrap_err().code
        };
        assert_eq!(refuse(|d| d.columns[1].data_type = "int); DROP TABLE x; --".into()), "invalid_input");
        assert_eq!(refuse(|d| d.columns[1].default = Some("'open".into())), "invalid_input");
        assert_eq!(refuse(|d| d.columns[1].name = "ID".into()), "invalid_input");
        assert_eq!(refuse(|d| d.columns.clear()), "invalid_input");
        assert_eq!(refuse(|d| d.primary_key = vec!["gone".into()]), "invalid_input");
    }

    #[test]
    fn defaults_get_parentheses_only_when_computed() {
        for plain in ["0", "-1.5", "'it''s'", "NULL", "current_timestamp()", "CURRENT_TIMESTAMP(3)", "b'0'"] {
            assert_eq!(default_sql(Engine::Mysql, plain), plain);
        }
        assert_eq!(default_sql(Engine::Sqlite, "datetime('now')"), "(datetime('now'))");
        assert_eq!(default_sql(Engine::Sqlite, "'a' || 'b'"), "('a' || 'b')");
    }
}
