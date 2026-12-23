//! A whole database as an SQL file: tables, rows, and everything else the window lists. Read on a
//! connection of its own, in one snapshot, so it holds what is committed and nothing half done.

use super::ddl::{create_table, literal};
use super::design::TableDesign;
use super::export::Inserts;
use super::job::{Job, NewFile};
use super::objects::{pg_view_options, trigger_state, ObjectInfo, ObjectKind};
use super::saved::Engine;
use super::schema::{at, yes};
use super::session::{DbSession, DbSessions};
use super::sql::{closed, qualified, quote};
use super::types::*;
use crate::error::Result;
use serde::Serialize;
use std::path::Path;
use std::sync::atomic::Ordering;

#[derive(Debug, Clone, Default, Serialize)]
pub struct DumpDone {
    pub tables: u64,
    pub rows: u64,
    /// Kinds of things found that the file does not hold.
    pub skipped: Vec<String>,
}

/// Without `DEFINER=...`: the user who loads the file owns what it creates.
fn without_definer(sql: &str) -> String {
    let Some(start) = sql.find("DEFINER=`") else { return sql.to_string() };
    // Only before the name: a body may say the same.
    if sql[..start].contains(['(', '\'']) || !sql[..start].starts_with("CREATE") {
        return sql.to_string();
    }
    let bytes = sql.as_bytes();
    let mut i = start + "DEFINER=".len();
    for part in 0..2 {
        if part == 1 {
            if bytes.get(i) != Some(&b'@') {
                return sql.to_string();
            }
            i += 1;
        }
        i += 1;
        while i < bytes.len() {
            if bytes[i] == b'`' {
                if bytes.get(i + 1) != Some(&b'`') {
                    break;
                }
                i += 1;
            }
            i += 1;
        }
        i += 1;
    }
    format!("{}{}", &sql[..start], sql.get(i..).unwrap_or_default().trim_start())
}

/// Things ordered so that each comes after what it uses.
fn uses_last<T>(mut left: Vec<(String, Vec<String>, T)>) -> Vec<T> {
    let mut out = Vec::new();
    while !left.is_empty() {
        let free = left.iter().position(|(name, uses, _)| !left.iter().any(|(other, _, _)| other != name && uses.contains(other)));
        // A circle cannot be loaded in any order; keep the server's.
        out.push(left.remove(free.unwrap_or(0)).2);
    }
    out
}

const PG_OWN: &str = "n.nspname !~ '^pg_' AND n.nspname <> 'information_schema'";

fn pg_not_extension(catalog: &str, id: &str) -> String {
    format!("NOT EXISTS (SELECT 1 FROM pg_depend e WHERE e.classid = '{catalog}'::regclass AND e.objid = {id} AND e.deptype = 'e')")
}

struct Dump<'a> {
    file: NewFile,
    job: &'a Job,
    done: DumpDone,
    data: bool,
}

impl Dump<'_> {
    fn put(&mut self, sql: &str) -> Result<()> {
        self.file.write(&(closed(sql.trim_end().trim_end_matches(';')) + "\n"))
    }

    fn title(&mut self, text: &str) -> Result<()> {
        self.file.write(&format!("\n-- {}\n\n", text.replace(['\n', '\r'], " ")))
    }

    fn skip(&mut self, what: &str) {
        self.done.skipped.push(what.into());
    }
}

impl DbSession {
    async fn dump_rows(&mut self, dump: &mut Dump<'_>, target: &str, columns: &[String], only: bool) -> Result<()> {
        if !dump.data || columns.is_empty() {
            return Ok(());
        }
        let engine = self.engine();
        let mut inserts = Inserts::new(engine, target, columns);
        let names: Vec<String> = columns.iter().map(|column| quote(engine, column)).collect();
        let sql = format!("SELECT {} FROM {}{target}", names.join(", "), if only { "ONLY " } else { "" });
        let (file, job) = (&mut dump.file, dump.job);
        self.stream(&sql, job, |_, row| inserts.add(&row, file)).await?;
        inserts.flush(&mut dump.file)
    }

    async fn dump_mysql(&mut self, dump: &mut Dump<'_>, database: &str) -> Result<()> {
        dump.put("SET NAMES utf8mb4")?;
        dump.put("SET TIME_ZONE = '+00:00'")?;
        dump.put("SET FOREIGN_KEY_CHECKS = 0")?;
        dump.put("SET UNIQUE_CHECKS = 0")?;
        dump.put("SET SQL_MODE = 'NO_AUTO_VALUE_ON_ZERO'")?;
        let sql = "SELECT table_name, table_type FROM information_schema.tables WHERE table_schema = ? ORDER BY table_name";
        let all = self.text(sql, &[database]).await?;
        if all.iter().any(|row| at(row, 1) == "SEQUENCE") {
            dump.skip("sequences");
        }
        for row in all.iter().filter(|row| matches!(at(row, 1).as_str(), "BASE TABLE" | "SYSTEM VERSIONED")) {
            let name = at(row, 0);
            let target = quote(Engine::Mysql, &name);
            dump.title(&name)?;
            let source = self.show(&format!("SHOW CREATE TABLE {target}")).await?;
            dump.put(&source.first().map(|row| at(row, 1)).unwrap_or_default())?;
            let design = self.design(&TableRef { schema: database.into(), name }).await?;
            let columns: Vec<String> = design.columns.into_iter().filter(|column| !column.generated).map(|column| column.name).collect();
            self.dump_rows(dump, &target, &columns, false).await?;
            dump.done.tables += 1;
        }
        let mut views = Vec::new();
        for row in all.iter().filter(|row| at(row, 1) == "VIEW") {
            let object = ObjectInfo { kind: ObjectKind::View, schema: database.into(), name: at(row, 0), detail: String::new() };
            let source = self.object_source(&object).await?;
            let uses = all.iter().map(|row| at(row, 0)).filter(|other| source.contains(&quote(Engine::Mysql, other))).collect();
            views.push((object.name, uses, source));
        }
        let views = uses_last(views);
        // Views may call functions; functions run nothing until they are called.
        let objects = self.objects(database).await?;
        let (routines, rest): (Vec<_>, Vec<_>) = objects.into_iter().partition(|object| matches!(object.kind, ObjectKind::Function | ObjectKind::Procedure));
        self.dump_bodies(dump, &routines).await?;
        if !views.is_empty() {
            dump.title("Views")?;
        }
        for source in views {
            dump.put(&without_definer(&source))?;
        }
        self.dump_bodies(dump, &rest).await?;
        dump.file.write("\n")?;
        dump.put("SET FOREIGN_KEY_CHECKS = 1")?;
        dump.put("SET UNIQUE_CHECKS = 1")
    }

    async fn dump_bodies(&mut self, dump: &mut Dump<'_>, objects: &[ObjectInfo]) -> Result<()> {
        if objects.is_empty() {
            return Ok(());
        }
        // Each runs under the mode it was made in.
        let sql = "SELECT 'r', routine_name, sql_mode, NULL FROM information_schema.routines WHERE routine_schema = ? \
                   UNION ALL SELECT 't', trigger_name, sql_mode, NULL FROM information_schema.triggers WHERE trigger_schema = ? \
                   UNION ALL SELECT 'e', event_name, sql_mode, time_zone FROM information_schema.events WHERE event_schema = ?";
        let schema = objects[0].schema.clone();
        let modes = self.text(sql, &[&schema, &schema, &schema]).await?;
        dump.file.write("\nDELIMITER ;;\n")?;
        for object in objects {
            let kind = match object.kind {
                ObjectKind::Trigger => "t",
                ObjectKind::Event => "e",
                _ => "r",
            };
            if let Some(mode) = modes.iter().find(|row| at(row, 0) == kind && at(row, 1) == object.name) {
                dump.file.write(&format!("SET SQL_MODE = {};;\n", literal(Engine::Mysql, &at(mode, 2))))?;
                // Its times are written, and meant, in the zone it was made in.
                if let Some(zone) = &mode[3] {
                    dump.file.write(&format!("SET TIME_ZONE = {};;\n", literal(Engine::Mysql, zone)))?;
                }
            }
            let source = self.object_source(object).await?;
            dump.file.write(&format!("{};\n", closed(&without_definer(source.trim_end_matches(';')))))?;
        }
        dump.file.write("DELIMITER ;\n")?;
        dump.put("SET TIME_ZONE = '+00:00'")?;
        dump.put("SET SQL_MODE = 'NO_AUTO_VALUE_ON_ZERO'")
    }

    async fn dump_sqlite(&mut self, dump: &mut Dump<'_>, schema: &str) -> Result<()> {
        let engine = Engine::Sqlite;
        dump.put("PRAGMA foreign_keys = OFF")?;
        dump.put("BEGIN TRANSACTION")?;
        let odd = self.text("SELECT name FROM pragma_table_list WHERE schema = ?1 AND type IN ('virtual', 'shadow')", &[schema]).await?;
        let odd: Vec<String> = odd.iter().map(|row| at(row, 0)).collect();
        if !odd.is_empty() {
            dump.skip("virtualTables");
        }
        let sql = format!("SELECT type, name, sql, tbl_name FROM {}.sqlite_master WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY rowid", quote(engine, schema));
        let all: Vec<_> = self.text(&sql, &[]).await?.into_iter().filter(|row| !odd.contains(&at(row, 3))).collect();
        for row in all.iter().filter(|row| at(row, 0) == "table") {
            let name = at(row, 1);
            dump.title(&name)?;
            dump.put(&at(row, 2))?;
            let columns = self.text("SELECT name FROM pragma_table_xinfo(?1, ?2) WHERE hidden = 0 ORDER BY cid", &[&name, schema]).await?;
            let columns: Vec<String> = columns.iter().map(|row| at(row, 0)).collect();
            self.dump_rows(dump, &quote(engine, &name), &columns, false).await?;
            dump.done.tables += 1;
        }
        // Where AUTOINCREMENT goes on.
        let counted = format!("SELECT name, seq FROM {}.sqlite_sequence", quote(engine, schema));
        if dump.data {
            for row in self.text(&counted, &[]).await.unwrap_or_default() {
                let name = literal(engine, &at(&row, 0));
                dump.put(&format!("DELETE FROM sqlite_sequence WHERE name = {name}"))?;
                dump.put(&format!("INSERT INTO sqlite_sequence (name, seq) VALUES ({name}, {})", at(&row, 1).parse::<i64>().unwrap_or(0)))?;
            }
        }
        dump.title("Indexes, views and triggers")?;
        for kind in ["index", "view", "trigger"] {
            for row in all.iter().filter(|row| at(row, 0) == kind) {
                dump.put(&at(row, 2))?;
            }
        }
        dump.put("COMMIT")
    }

    async fn dump_postgres(&mut self, dump: &mut Dump<'_>) -> Result<()> {
        // With nothing on the path, the server writes every name in full.
        self.exec("SET search_path = ''").await?;
        dump.put("SET client_encoding = 'UTF8'")?;
        dump.put("SET standard_conforming_strings = on")?;
        dump.put("SET check_function_bodies = false")?;
        dump.put("SELECT pg_catalog.set_config('search_path', '', false)")?;
        dump.file.write("\n")?;
        let engine = Engine::Postgres;
        let table_not_extension = pg_not_extension("pg_class", "c.oid");

        for row in self.text(&format!("SELECT n.nspname::text FROM pg_namespace n WHERE {PG_OWN} AND n.nspname <> 'public' AND {} ORDER BY 1", pg_not_extension("pg_namespace", "n.oid")), &[]).await? {
            dump.put(&format!("CREATE SCHEMA {}", quote(engine, &at(&row, 0))))?;
        }
        for row in self.text("SELECT x.extname::text, n.nspname::text FROM pg_extension x JOIN pg_namespace n ON n.oid = x.extnamespace WHERE x.extname <> 'plpgsql' ORDER BY x.oid", &[]).await? {
            dump.put(&format!("CREATE EXTENSION IF NOT EXISTS {} WITH SCHEMA {}", quote(engine, &at(&row, 0)), quote(engine, &at(&row, 1))))?;
        }

        // As JSON: what a collation holds differs between versions of the server.
        let sql = format!(
            "SELECT n.nspname::text, x.collname::text, x.collprovider::text, COALESCE(j ->> 'colllocale', j ->> 'colliculocale', x.collcollate)::text, x.collcollate::text, x.collctype::text, \
                    COALESCE(j ->> 'collisdeterministic', 'true')::text, (j ->> 'collicurules')::text \
             FROM pg_collation x JOIN pg_namespace n ON n.oid = x.collnamespace, to_jsonb(x) j WHERE {PG_OWN} AND {} ORDER BY x.oid",
            pg_not_extension("pg_collation", "x.oid")
        );
        for row in self.text(&sql, &[]).await? {
            let word = |index: usize| literal(engine, &at(&row, index));
            let mut parts = match at(&row, 2).as_str() {
                "i" => format!("provider = icu, locale = {}", word(3)),
                "b" => format!("provider = builtin, locale = {}", word(3)),
                _ => format!("provider = libc, lc_collate = {}, lc_ctype = {}", word(4), word(5)),
            };
            if at(&row, 6) == "false" {
                parts += ", deterministic = false";
            }
            if row[7].is_some() {
                parts += &format!(", rules = {}", word(7));
            }
            dump.put(&format!("CREATE COLLATION {} ({parts})", qualified(engine, &TableRef { schema: at(&row, 0), name: at(&row, 1) })))?;
        }

        // Types, in the order they were made: one may use another.
        let sql = format!(
            "SELECT n.nspname::text, t.typname::text, t.typtype::text, \
                    (SELECT string_agg(quote_literal(enumlabel), ', ' ORDER BY enumsortorder) FROM pg_enum WHERE enumtypid = t.oid), \
                    (SELECT string_agg(quote_ident(attname) || ' ' || format_type(atttypid, atttypmod), ', ' ORDER BY attnum) FROM pg_attribute \
                       WHERE attrelid = t.typrelid AND attnum > 0 AND NOT attisdropped), \
                    format_type(t.typbasetype, t.typtypmod)::text || COALESCE(' DEFAULT ' || t.typdefault, '') || CASE WHEN t.typnotnull THEN ' NOT NULL' ELSE '' END \
                      || COALESCE((SELECT string_agg(' CONSTRAINT ' || quote_ident(conname) || ' ' || pg_get_constraintdef(oid), '' ORDER BY oid) FROM pg_constraint WHERE contypid = t.oid AND contype = 'c'), '') \
             FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace LEFT JOIN pg_class c ON c.oid = t.typrelid \
             WHERE {PG_OWN} AND t.typtype IN ('e', 'd', 'r', 'c') AND (t.typtype <> 'c' OR c.relkind = 'c') AND {} ORDER BY t.oid",
            pg_not_extension("pg_type", "t.oid")
        );
        for row in self.text(&sql, &[]).await? {
            let name = qualified(engine, &TableRef { schema: at(&row, 0), name: at(&row, 1) });
            match at(&row, 2).as_str() {
                "e" => dump.put(&format!("CREATE TYPE {name} AS ENUM ({})", at(&row, 3)))?,
                "c" => dump.put(&format!("CREATE TYPE {name} AS ({})", at(&row, 4)))?,
                "d" => dump.put(&format!("CREATE DOMAIN {name} AS {}", at(&row, 5)))?,
                _ => dump.skip("rangeTypes"),
            }
        }

        // Sequences of their own; those of identity columns come with the column.
        let sql = format!(
            "SELECT n.nspname::text, c.relname::text, format('AS %s INCREMENT BY %s MINVALUE %s MAXVALUE %s START WITH %s CACHE %s%s', \
                      s.data_type, s.increment_by, s.min_value, s.max_value, s.start_value, s.cache_size, CASE WHEN s.cycle THEN ' CYCLE' ELSE '' END), \
                    s.last_value::text, \
                    (SELECT quote_ident(tn.nspname) || '.' || quote_ident(t.relname) || '.' || quote_ident(a.attname) FROM pg_depend d \
                       JOIN pg_class t ON t.oid = d.refobjid JOIN pg_namespace tn ON tn.oid = t.relnamespace JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = d.refobjsubid \
                       WHERE d.classid = 'pg_class'::regclass AND d.objid = c.oid AND d.deptype = 'a' LIMIT 1) \
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace JOIN pg_sequences s ON s.schemaname = n.nspname AND s.sequencename = c.relname \
             WHERE {PG_OWN} AND c.relkind = 'S' AND {table_not_extension} \
               AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.classid = 'pg_class'::regclass AND d.objid = c.oid AND d.deptype = 'i') ORDER BY c.oid"
        );
        let sequences = self.text(&sql, &[]).await?;
        for row in &sequences {
            dump.put(&format!("CREATE SEQUENCE {} {}", qualified(engine, &TableRef { schema: at(row, 0), name: at(row, 1) }), at(row, 2)))?;
        }

        // Functions whose parameters are rows of a table or view come after it.
        let sql = format!(
            "SELECT pg_get_functiondef(p.oid)::text, \
                    COALESCE((SELECT max(CASE WHEN c.relkind IN ('v', 'm') THEN 2 ELSE 1 END) FROM pg_depend d LEFT JOIN pg_type t ON d.refclassid = 'pg_type'::regclass AND t.oid = d.refobjid \
                       LEFT JOIN pg_type item ON item.oid = t.typelem \
                       JOIN pg_class c ON c.oid = CASE WHEN d.refclassid = 'pg_class'::regclass THEN d.refobjid ELSE COALESCE(NULLIF(t.typrelid, 0), item.typrelid) END \
                       WHERE d.classid = 'pg_proc'::regclass AND d.objid = p.oid AND c.relkind IN ('r', 'p', 'f', 'v', 'm')), 0)::text \
             FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace WHERE {PG_OWN} AND p.prokind IN ('f', 'p', 'w') AND {} ORDER BY p.oid",
            pg_not_extension("pg_proc", "p.oid")
        );
        let functions = self.text(&sql, &[]).await?;
        for row in functions.iter().filter(|row| at(row, 1) == "0") {
            dump.put(&at(row, 0))?;
        }

        let sql = format!(
            "SELECT n.nspname::text, c.relname::text, c.relkind::text, pg_get_partkeydef(c.oid)::text, pg_get_expr(c.relpartbound, c.oid)::text, \
                    (SELECT quote_ident(pn.nspname) || '.' || quote_ident(p.relname) FROM pg_inherits i JOIN pg_class p ON p.oid = i.inhparent \
                       JOIN pg_namespace pn ON pn.oid = p.relnamespace WHERE i.inhrelid = c.oid LIMIT 1), c.relispartition::text, c.oid::text, \
                    (SELECT i.inhparent::text FROM pg_inherits i WHERE i.inhrelid = c.oid LIMIT 1) \
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE {PG_OWN} AND c.relkind IN ('r', 'p', 'f') AND {table_not_extension} \
             ORDER BY c.relispartition, c.oid"
        );
        // A table made a part of another may be older than it.
        let tables = self.text(&sql, &[]).await?.into_iter().map(|row| (at(&row, 7), row[8].iter().cloned().collect(), row)).collect();
        let tables = uses_last(tables);
        let mut identities = Vec::new();
        let mut split_rows = Vec::new();
        for row in &tables {
            let table = TableRef { schema: at(row, 0), name: at(row, 1) };
            let target = qualified(engine, &table);
            if at(row, 2) == "f" {
                dump.skip("foreignTables");
                continue;
            }
            dump.title(&format!("{}.{}", table.schema, table.name))?;
            dump.done.tables += 1;
            let split = if at(row, 2) == "p" { format!(" PARTITION BY {}", at(row, 3)) } else { String::new() };
            if yes(row, 6) {
                // Its columns and rows come with the table it is a part of.
                dump.put(&format!("CREATE TABLE {target} PARTITION OF {} {}{split}", at(row, 5), at(row, 4)))?;
                continue;
            }
            if row[5].is_some() {
                dump.skip("inheritance");
            }
            let design = self.design(&table).await?;
            let columns: Vec<String> = design.columns.iter().filter(|column| !column.generated).map(|column| column.name.clone()).collect();
            identities.extend(design.columns.iter().filter(|column| column.auto_increment).map(|column| (table.clone(), column.name.clone())));
            // Constraints and indexes follow the rows, as the server words them.
            let bare = TableDesign { primary_key: vec![], indexes: vec![], foreign_keys: vec![], checks: vec![], ..design };
            let mut statements = create_table(engine, &bare).into_iter();
            dump.put(&format!("{}{split}", statements.next().unwrap_or_default()))?;
            for comment in statements {
                dump.put(&comment)?;
            }
            if at(row, 2) == "p" {
                split_rows.push((target, columns));
            } else {
                self.dump_rows(dump, &target, &columns, true).await?;
            }
        }
        // Once there are parts to put them in.
        for (target, columns) in split_rows {
            self.dump_rows(dump, &target, &columns, false).await?;
        }

        dump.title("Sequences, constraints and indexes")?;
        for row in &sequences {
            let target = qualified(engine, &TableRef { schema: at(row, 0), name: at(row, 1) });
            if let Some(owner) = &row[4] {
                dump.put(&format!("ALTER SEQUENCE {target} OWNED BY {owner}"))?;
            }
            if let Some(last) = row[3].as_ref().filter(|_| dump.data) {
                dump.put(&format!("SELECT pg_catalog.setval({}, {last}, true)", literal(engine, &target)))?;
            }
        }
        for (table, column) in &identities {
            let target = qualified(engine, table);
            // How it counts, unless in the usual way.
            let sql = "SELECT pg_sequence_last_value(s.seqrelid)::text, \
                              (SELECT attidentity::text FROM pg_attribute WHERE attrelid = $1::regclass AND attname = $2), \
                              CASE WHEN (s.seqstart, s.seqincrement, s.seqmin, s.seqcache, s.seqcycle) <> (1, 1, 1, 1, false) \
                                     OR s.seqmax <> CASE s.seqtypid WHEN 'smallint'::regtype THEN 32767 WHEN 'integer'::regtype THEN 2147483647 ELSE 9223372036854775807 END \
                                   THEN format('SET INCREMENT BY %s SET MINVALUE %s SET MAXVALUE %s SET START WITH %s SET CACHE %s SET %s RESTART', \
                                               s.seqincrement, s.seqmin, s.seqmax, s.seqstart, s.seqcache, CASE WHEN s.seqcycle THEN 'CYCLE' ELSE 'NO CYCLE' END) END \
                       FROM pg_sequence s WHERE s.seqrelid = pg_get_serial_sequence($1, $2)::regclass";
            let row = self.text(sql, &[&target, column]).await?.into_iter().next().unwrap_or_default();
            if let Some(counting) = row.get(2).cloned().flatten() {
                dump.put(&format!("ALTER TABLE {target} ALTER COLUMN {} {counting}", quote(engine, column)))?;
            }
            if let Some(last) = row.first().cloned().flatten().filter(|_| dump.data) {
                dump.put(&format!("SELECT pg_catalog.setval(pg_get_serial_sequence({}, {}), {last}, true)", literal(engine, &target), literal(engine, column)))?;
            }
            if at(&row, 1) == "a" {
                dump.put(&format!("ALTER TABLE {target} ALTER COLUMN {} SET GENERATED ALWAYS", quote(engine, column)))?;
            }
        }
        // Foreign keys last: they need the keys they refer to.
        for foreign in [false, true] {
            let sql = format!(
                "SELECT n.nspname::text, c.relname::text, k.conname::text, pg_get_constraintdef(k.oid)::text FROM pg_constraint k \
                 JOIN pg_class c ON c.oid = k.conrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE {PG_OWN} AND k.contype IN ({}) AND k.conparentid = 0 AND k.conislocal AND c.relkind IN ('r', 'p') AND {table_not_extension} \
                 ORDER BY c.oid, k.contype <> 'p', k.conname",
                if foreign { "'f'" } else { "'p', 'u', 'x', 'c'" }
            );
            for row in self.text(&sql, &[]).await? {
                let target = qualified(engine, &TableRef { schema: at(&row, 0), name: at(&row, 1) });
                dump.put(&format!("ALTER TABLE {target} ADD CONSTRAINT {} {}", quote(engine, &at(&row, 2)), at(&row, 3)))?;
            }
            if foreign {
                break;
            }
            let sql = format!(
                "SELECT pg_get_indexdef(i.indexrelid)::text FROM pg_index i JOIN pg_class c ON c.oid = i.indrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE {PG_OWN} AND c.relkind IN ('r', 'p') AND {table_not_extension} \
                   AND NOT EXISTS (SELECT 1 FROM pg_constraint k WHERE k.conindid = i.indexrelid AND k.contype IN ('p', 'u', 'x')) \
                   AND NOT EXISTS (SELECT 1 FROM pg_inherits p WHERE p.inhrelid = i.indexrelid) ORDER BY i.indexrelid"
            );
            for row in self.text(&sql, &[]).await? {
                // On a partitioned table ONLY would leave the parts without it.
                dump.put(&at(&row, 0).replacen(" ON ONLY ", " ON ", 1))?;
            }
        }

        for row in functions.iter().filter(|row| at(row, 1) == "1") {
            dump.put(&at(row, 0))?;
        }
        let sql = format!(
            "SELECT c.oid::text, n.nspname::text, c.relname::text, c.relkind::text, pg_get_viewdef(c.oid)::text, \
                    (SELECT json_agg(DISTINCT d.refobjid::text) FROM pg_rewrite r JOIN pg_depend d ON d.classid = 'pg_rewrite'::regclass AND d.objid = r.oid \
                       WHERE r.ev_class = c.oid AND d.refclassid = 'pg_class'::regclass)::text, \
                    (SELECT string_agg(pg_get_indexdef(indexrelid), E';\\n' ORDER BY indexrelid) FROM pg_index WHERE indrelid = c.oid)::text, {} \
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE {PG_OWN} AND c.relkind IN ('v', 'm') AND {table_not_extension} ORDER BY c.oid",
            pg_view_options("c")
        );
        let views = self.text(&sql, &[]).await?;
        let views = views.into_iter().map(|row| (at(&row, 0), serde_json::from_str(&at(&row, 5)).unwrap_or_default(), row)).collect();
        for row in uses_last(views) {
            let kind = if at(&row, 3) == "m" { "MATERIALIZED VIEW" } else { "VIEW" };
            dump.put(&format!("CREATE {kind} {}{} AS\n{}", qualified(engine, &TableRef { schema: at(&row, 1), name: at(&row, 2) }), at(&row, 7), at(&row, 4)))?;
            if row[6].is_some() {
                dump.put(&at(&row, 6))?;
            }
        }
        for row in functions.iter().filter(|row| at(row, 1) == "2") {
            dump.put(&at(row, 0))?;
        }
        let sql = format!(
            "SELECT pg_get_triggerdef(t.oid)::text, t.tgenabled::text, n.nspname::text, c.relname::text, t.tgname::text FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE {PG_OWN} AND NOT t.tgisinternal AND {table_not_extension} \
               AND NOT (c.relispartition AND EXISTS (SELECT 1 FROM pg_inherits i JOIN pg_trigger p ON p.tgrelid = i.inhparent WHERE i.inhrelid = c.oid AND p.tgname = t.tgname)) ORDER BY t.oid"
        );
        for row in self.text(&sql, &[]).await? {
            dump.put(&at(&row, 0))?;
            let target = qualified(engine, &TableRef { schema: at(&row, 2), name: at(&row, 3) });
            if let Some(state) = trigger_state(&at(&row, 1), &target, &quote(engine, &at(&row, 4))) {
                dump.put(&state)?;
            }
        }
        let checks = [
            ("policies", "SELECT 1::text FROM pg_policy LIMIT 1".to_string()),
            ("rules", "SELECT 1::text FROM pg_rules WHERE schemaname !~ '^pg_' AND schemaname <> 'information_schema' LIMIT 1".into()),
            ("aggregates", format!("SELECT 1::text FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace WHERE {PG_OWN} AND p.prokind = 'a' AND {} LIMIT 1", pg_not_extension("pg_proc", "p.oid"))),
        ];
        for (what, sql) in checks {
            if !self.text(&sql, &[]).await?.is_empty() {
                dump.skip(what);
            }
        }
        Ok(())
    }
}

impl DbSessions {
    /// Write the database a window is in to a file, with its rows when `data`.
    pub async fn dump(&self, session_id: &str, path: &Path, data: bool) -> Result<DumpDone> {
        let mut session = self.beside(session_id, false).await?;
        let guard = self.begin_job(session_id, &session.running)?;
        let job = &guard.job;
        let engine = session.engine();
        let database = session.database.clone().unwrap_or_default();
        let version = session.server_version().await?;
        let mut dump = Dump { file: NewFile::create(path)?, job, done: DumpDone::default(), data };
        dump.file.write(&format!("-- Awan Drive\n-- {}\n-- {}\n\n", database.replace(['\n', '\r'], " "), version.replace(['\n', '\r'], " ")))?;
        // One moment of the database, whatever others change meanwhile.
        let begin = match engine {
            Engine::Mysql => "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ; START TRANSACTION WITH CONSISTENT SNAPSHOT",
            Engine::Postgres => "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY",
            Engine::Sqlite => "BEGIN",
        };
        session.exec(begin).await?;
        session.begin_running().await?;
        let outcome = match engine {
            Engine::Mysql => session.dump_mysql(&mut dump, &database).await,
            Engine::Postgres => session.dump_postgres(&mut dump).await,
            Engine::Sqlite => session.dump_sqlite(&mut dump, "main").await,
        };
        session.end_running().await;
        session.close().await;
        job.outcome(outcome)?;
        let Dump { file, mut done, .. } = dump;
        file.finish()?;
        done.rows = job.rows.load(Ordering::Relaxed);
        done.skipped.sort();
        done.skipped.dedup();
        Ok(done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definers_are_left_out() {
        assert_eq!(without_definer("CREATE DEFINER=`a``b`@`%` PROCEDURE `p`() SELECT 1"), "CREATE PROCEDURE `p`() SELECT 1");
        assert_eq!(without_definer("CREATE ALGORITHM=UNDEFINED DEFINER=`a`@`%` SQL SECURITY DEFINER VIEW `v` AS select 1"), "CREATE ALGORITHM=UNDEFINED SQL SECURITY DEFINER VIEW `v` AS select 1");
        let inside = "CREATE PROCEDURE `p`() SELECT 'DEFINER=`a`@`b`'";
        assert_eq!(without_definer(inside), inside);
    }

    #[test]
    fn what_is_used_comes_first() {
        let item = |name: &str, uses: &[&str]| (name.to_string(), uses.iter().map(|each| each.to_string()).collect(), name.to_string());
        assert_eq!(uses_last(vec![item("a", &["b", "t"]), item("b", &["c"]), item("c", &["c"])]), ["c", "b", "a"]);
        assert_eq!(uses_last(vec![item("a", &["b"]), item("b", &["a"])]).len(), 2);
    }
}
