//! Databases and tables as things to create, change and drop: loading a table's design, turning
//! a requested change into a plan the window shows, and running that plan.
//!
//! How a plan runs depends on what the server can undo. PostgreSQL and SQLite roll DDL back, so
//! there it joins safe mode's transaction. MariaDB commits at every DDL statement, PostgreSQL
//! refuses CREATE/DROP DATABASE inside a transaction, and rebuilding an SQLite table needs
//! foreign keys off, which only works outside one: those run at once, and only when no change
//! is waiting for a commit.

use super::ddl::*;
use super::design::*;
use super::objects::*;
use super::saved::Engine;
use super::session::{read, DbSession, DbSessions};
use super::sql::{closed, qualified, quote};
use super::sqlite_sql::{parse_create_table, without_comments};
use super::types::*;
use super::users::*;
use crate::error::{AppError, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// A change to databases, schemas or tables, as the window asks for it.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SchemaChange {
    CreateDatabase {
        name: String,
        #[serde(default)]
        charset: String,
        #[serde(default)]
        collation: String,
        #[serde(default)]
        owner: String,
        #[serde(default)]
        encoding: String,
    },
    /// Empty values stay as they are.
    AlterDatabase {
        name: String,
        #[serde(default)]
        new_name: String,
        #[serde(default)]
        charset: String,
        #[serde(default)]
        collation: String,
        #[serde(default)]
        owner: String,
    },
    DropDatabase { name: String },
    CreateSchema { name: String },
    RenameSchema { name: String, new_name: String },
    DropSchema { name: String, cascade: bool },
    CreateTable { design: TableDesign },
    AlterTable { table: TableRef, design: TableDesign },
    RenameTable { table: TableRef, new_name: String },
    CopyTable { table: TableRef, new_name: String, with_rows: bool },
    EmptyTables { tables: Vec<TableRef> },
    DropTables { tables: Vec<TableInfo> },
    /// Run an edited definition; `object` is what it replaces.
    SaveObject {
        #[serde(default)]
        object: Option<ObjectInfo>,
        sql: String,
    },
    RenameObject { object: ObjectInfo, new_name: String },
    DropObjects { objects: Vec<ObjectInfo> },
    RefreshView { object: ObjectInfo },
    CreateUser {
        user: UserRef,
        /// Whether one is set; the password itself comes when the plan runs.
        password: bool,
        #[serde(default)]
        flags: UserFlags,
    },
    AlterUser {
        user: UserRef,
        password: bool,
        #[serde(default)]
        flags: Option<UserFlags>,
    },
    DropUser { user: UserRef },
    Grant { user: UserRef, scope: GrantScope, privileges: Vec<String>, grantable: bool },
    Revoke { user: UserRef, scope: GrantScope, privileges: Vec<String>, grantable: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlanMode {
    /// Joins safe mode's transaction; a rollback undoes it.
    Transaction,
    /// Each statement is saved as it runs.
    Immediate,
    /// SQLite: one transaction of its own with foreign keys off, saved at the end.
    Rebuild,
}

/// The statements a change needs. The window shows them and sends the plan back to run it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaPlan {
    pub statements: Vec<String>,
    pub mode: PlanMode,
    /// PostgreSQL: a database this session must not be connected to while the plan runs.
    #[serde(default)]
    pub leave: Option<String>,
    /// The database to be in afterwards when the session had to leave.
    #[serde(default)]
    pub enter: Option<String>,
    /// MySQL: the old definition, run when the statement after its drop fails.
    #[serde(default)]
    pub restore: Option<String>,
    /// MariaDB and MySQL: what the session is set to while the statements run.
    #[serde(default)]
    pub settings: Option<Settings>,
}

/// A routine, trigger or event keeps the settings it was made under.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub sql_mode: String,
    #[serde(default)]
    pub time_zone: Option<String>,
}

impl SchemaPlan {
    pub(super) fn new(statements: Vec<String>, mode: PlanMode) -> Self {
        Self { statements, mode, leave: None, enter: None, restore: None, settings: None }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaDone {
    pub tx: TxState,
    /// The database in use now.
    pub current: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Charset {
    pub name: String,
    pub collations: Vec<String>,
}

/// What a new or existing database can be set to.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseOptions {
    pub charsets: Vec<Charset>,
    pub owners: Vec<String>,
    /// Of the database asked about.
    pub charset: String,
    pub collation: String,
    pub owner: String,
}

/// Create an empty SQLite database file. An existing file is left alone.
pub fn create_sqlite_file(path: &Path) -> Result<()> {
    if !path.is_absolute() {
        return Err(AppError::invalid("the database file must be an absolute path"));
    }
    match fs::OpenOptions::new().write(true).create_new(true).open(path) {
        // SQLite takes an empty file as an empty database.
        Ok(_) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Err(AppError::new("file_exists", path.display().to_string())),
        Err(err) => Err(AppError::io("creating the database file", err)),
    }
}

type Rows = Vec<Vec<Option<String>>>;

pub(super) fn at(row: &[Option<String>], index: usize) -> String {
    row.get(index).cloned().flatten().unwrap_or_default()
}

pub(super) fn yes(row: &[Option<String>], index: usize) -> bool {
    matches!(at(row, index).as_str(), "YES" | "true" | "t" | "1")
}

/// A list of names the server sent as a JSON array.
fn names(row: &[Option<String>], index: usize) -> Vec<String> {
    serde_json::from_str::<Vec<Option<String>>>(&at(row, index)).unwrap_or_default().into_iter().flatten().collect()
}

/// A charset, collation or encoding name: these stand unquoted in SQL.
fn plain_word(word: &str) -> Result<&str> {
    if word.is_empty() || !word.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')) {
        return Err(AppError::invalid(format!("not a valid name: {word}")));
    }
    Ok(word)
}

impl DbSession {
    // ---------- Reading ----------

    pub(super) async fn is_mariadb(&mut self) -> Result<bool> {
        Ok(self.server_version().await?.to_ascii_lowercase().contains("mariadb"))
    }

    async fn schemas(&mut self) -> Result<Vec<String>> {
        if self.engine() != Engine::Postgres {
            return Ok(Vec::new());
        }
        let sql = "SELECT nspname::text FROM pg_namespace WHERE nspname !~ '^pg_' AND nspname <> 'information_schema' \
                   ORDER BY nspname <> 'public', 1";
        Ok(self.text(sql, &[]).await?.iter().map(|row| at(row, 0)).collect())
    }

    async fn database_options(&mut self, name: Option<&str>) -> Result<DatabaseOptions> {
        let mut options = DatabaseOptions::default();
        match self.engine() {
            Engine::Mysql => {
                // Newer MariaDB lists some collations under a short name shared by charsets.
                let full = "SELECT character_set_name, full_collation_name FROM information_schema.collation_character_set_applicability ORDER BY 1, 2";
                let short = "SELECT character_set_name, collation_name FROM information_schema.collation_character_set_applicability ORDER BY 1, 2";
                let rows = match self.text(full, &[]).await {
                    Ok(rows) => rows,
                    Err(_) => self.text(short, &[]).await?,
                };
                let mut sets: BTreeMap<String, Vec<String>> = BTreeMap::new();
                for row in &rows {
                    sets.entry(at(row, 0)).or_default().push(at(row, 1));
                }
                options.charsets = sets.into_iter().map(|(name, collations)| Charset { name, collations }).collect();
                if let Some(name) = name {
                    let sql = "SELECT default_character_set_name, default_collation_name FROM information_schema.schemata WHERE schema_name = ?";
                    if let Some(row) = self.text(sql, &[name]).await?.first() {
                        (options.charset, options.collation) = (at(row, 0), at(row, 1));
                    }
                }
            }
            Engine::Postgres => {
                let roles = self.text("SELECT rolname::text FROM pg_roles WHERE rolname !~ '^pg_' ORDER BY 1", &[]).await?;
                options.owners = roles.iter().map(|row| at(row, 0)).collect();
                if let Some(name) = name {
                    let sql = "SELECT pg_get_userbyid(datdba)::text, pg_encoding_to_char(encoding)::text FROM pg_database WHERE datname = $1";
                    if let Some(row) = self.text(sql, &[name]).await?.first() {
                        (options.owner, options.charset) = (at(row, 0), at(row, 1));
                    }
                }
            }
            Engine::Sqlite => {}
        }
        Ok(options)
    }

    /// A table as the designer edits it.
    pub(super) async fn design(&mut self, table: &TableRef) -> Result<TableDesign> {
        let design = match self.engine() {
            Engine::Mysql => self.mysql_design(table).await?,
            Engine::Postgres => self.postgres_design(table).await?,
            Engine::Sqlite => self.sqlite_design(table).await?.0,
        };
        if design.columns.is_empty() {
            return Err(AppError::new("db_table_missing", format!("{}.{}", table.schema, table.name)));
        }
        Ok(design)
    }

    async fn mysql_design(&mut self, table: &TableRef) -> Result<TableDesign> {
        let mariadb = self.is_mariadb().await?;
        let binds = [table.schema.as_str(), table.name.as_str()];
        let mut design = TableDesign { schema: table.schema.clone(), name: table.name.clone(), ..Default::default() };
        let sql = "SELECT table_comment FROM information_schema.tables WHERE table_schema = ? AND table_name = ?";
        design.comment = self.text(sql, &binds).await?.first().map(|row| at(row, 0)).unwrap_or_default();

        let sql = "SELECT column_name, column_type, is_nullable, column_default, extra, column_comment, collation_name \
                   FROM information_schema.columns WHERE table_schema = ? AND table_name = ? ORDER BY ordinal_position";
        for row in self.text(sql, &binds).await? {
            let (name, data_type, extra) = (at(&row, 0), at(&row, 1), at(&row, 4));
            let upper = extra.to_ascii_uppercase();
            design.columns.push(ColumnDesign {
                original: Some(name.clone()),
                name,
                nullable: yes(&row, 2),
                default: mysql_default(row[3].clone(), mariadb, &data_type, &upper),
                data_type,
                auto_increment: upper.contains("AUTO_INCREMENT"),
                comment: at(&row, 5),
                generated: ["VIRTUAL", "STORED", "PERSISTENT"].iter().any(|word| upper.contains(word)),
                collation: row[6].clone(),
                on_update: upper.find("ON UPDATE ").map(|start| extra[start + 10..].split(',').next().unwrap_or_default().trim().to_string()),
                check: None,
                invisible: upper.contains("INVISIBLE"),
            });
        }

        let sql = "SELECT index_name, CAST(non_unique AS CHAR), column_name, CAST(sub_part AS CHAR), index_type, collation \
                   FROM information_schema.statistics WHERE table_schema = ? AND table_name = ? ORDER BY index_name, seq_in_index";
        for row in self.text(sql, &binds).await? {
            let (name, column, kind) = (at(&row, 0), at(&row, 2), at(&row, 4));
            if name == "PRIMARY" {
                design.primary_key.push(column);
                continue;
            }
            if design.indexes.last().is_none_or(|index| index.name != name) {
                let unique = at(&row, 1) == "0";
                design.indexes.push(IndexDesign { original: Some(name.clone()), name, unique, ..Default::default() });
            }
            let index = design.indexes.last_mut().expect("just added");
            index.custom |= row[2].is_none() || row[3].is_some() || kind != "BTREE" || at(&row, 5) == "D";
            let length = row[3].as_ref().map(|length| format!("({length})")).unwrap_or_default();
            let part = if row[2].is_none() { "…".to_string() } else { format!("{column}{length}") };
            index.definition = match index.definition.strip_suffix(')') {
                Some(start) => format!("{start}, {part})"),
                None => format!("{kind} ({part})"),
            };
            index.columns.push(column);
        }

        let sql = "SELECT k.constraint_name, k.column_name, k.referenced_table_schema, k.referenced_table_name, \
                          k.referenced_column_name, r.delete_rule, r.update_rule \
                   FROM information_schema.key_column_usage k JOIN information_schema.referential_constraints r \
                   ON r.constraint_schema = k.constraint_schema AND r.constraint_name = k.constraint_name AND r.table_name = k.table_name \
                   WHERE k.table_schema = ? AND k.table_name = ? AND k.referenced_table_name IS NOT NULL \
                   ORDER BY k.constraint_name, k.ordinal_position";
        for row in self.text(sql, &binds).await? {
            let name = at(&row, 0);
            if design.foreign_keys.last().is_none_or(|key| key.name != name) {
                design.foreign_keys.push(ForeignKeyDesign {
                    original: Some(name.clone()),
                    name,
                    ref_schema: at(&row, 2),
                    ref_table: at(&row, 3),
                    on_delete: at(&row, 5),
                    on_update: at(&row, 6),
                    ..Default::default()
                });
            }
            let key = design.foreign_keys.last_mut().expect("just added");
            key.columns.push(at(&row, 1));
            key.ref_columns.push(at(&row, 4));
        }

        for (name, expression, column_level) in self.mysql_checks(&binds, mariadb).await? {
            // MariaDB keeps a column's own check (as its JSON type has) with the column.
            match design.columns.iter_mut().find(|column| column_level && column.name == name) {
                Some(column) => column.check = Some(expression),
                None => design.checks.push(CheckDesign { original: Some(name.clone()), name, expression }),
            }
        }
        Ok(design)
    }

    async fn mysql_checks(&mut self, binds: &[&str], mariadb: bool) -> Result<Vec<(String, String, bool)>> {
        // Servers without this table (before MariaDB 10.2 / MySQL 8.0.16) have no checks.
        let known = "SELECT column_name FROM information_schema.columns WHERE table_schema = 'information_schema' AND table_name = 'CHECK_CONSTRAINTS'";
        let known: Vec<String> = self.text(known, &[]).await?.iter().map(|row| at(row, 0).to_ascii_uppercase()).collect();
        if known.is_empty() {
            return Ok(Vec::new());
        }
        let has_level = known.iter().any(|name| name == "LEVEL");
        let sql = match (mariadb, has_level) {
            (true, true) => "SELECT constraint_name, check_clause, level FROM information_schema.check_constraints WHERE constraint_schema = ? AND table_name = ?",
            (true, false) => "SELECT constraint_name, check_clause, 'Column' FROM information_schema.check_constraints WHERE constraint_schema = ? AND table_name = ?",
            _ => {
                "SELECT c.constraint_name, c.check_clause, 'Table' FROM information_schema.check_constraints c \
                 JOIN information_schema.table_constraints t ON t.constraint_schema = c.constraint_schema AND t.constraint_name = c.constraint_name \
                 WHERE t.table_schema = ? AND t.table_name = ? AND t.constraint_type = 'CHECK'"
            }
        };
        let rows = self.text(sql, binds).await?;
        let clause = |text: String| if mariadb { text } else { text.replace("\\'", "'") };
        Ok(rows.iter().map(|row| (at(row, 0), clause(at(row, 1)), at(row, 2) == "Column")).collect())
    }

    async fn postgres_design(&mut self, table: &TableRef) -> Result<TableDesign> {
        const TABLE: &str = "(quote_ident($1) || '.' || quote_ident($2))::regclass";
        /// Names of the columns `numbers` lists, in order, as a JSON array.
        fn columns(relation: &str, numbers: &str) -> String {
            format!(
                "(SELECT json_agg(a.attname ORDER BY n.place) FROM unnest({numbers}) WITH ORDINALITY AS n(number, place) \
                 LEFT JOIN pg_attribute a ON a.attrelid = {relation} AND a.attnum = n.number AND n.number > 0)::text"
            )
        }
        let binds = [table.schema.as_str(), table.name.as_str()];
        let mut design = TableDesign { schema: table.schema.clone(), name: table.name.clone(), ..Default::default() };
        design.comment = self.text(&format!("SELECT obj_description({TABLE}, 'pg_class')::text"), &binds).await?.first().map(|row| at(row, 0)).unwrap_or_default();

        let sql = format!(
            "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod)::text, (NOT a.attnotnull)::text, \
                    pg_get_expr(d.adbin, d.adrelid)::text, (a.attidentity <> '')::text, (a.attgenerated <> '')::text, \
                    col_description(a.attrelid, a.attnum)::text, \
                    CASE WHEN a.attcollation <> t.typcollation THEN (SELECT CASE WHEN w.nspname = 'pg_catalog' THEN '' ELSE quote_ident(w.nspname) || '.' END || quote_ident(k.collname) \
                        FROM pg_collation k JOIN pg_namespace w ON w.oid = k.collnamespace WHERE k.oid = a.attcollation) END \
             FROM pg_attribute a JOIN pg_type t ON t.oid = a.atttypid \
             LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
             WHERE a.attrelid = {TABLE} AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum"
        );
        for row in self.text(&sql, &binds).await? {
            design.columns.push(ColumnDesign {
                original: row[0].clone(),
                name: at(&row, 0),
                data_type: at(&row, 1),
                nullable: yes(&row, 2),
                default: row[3].clone(),
                auto_increment: yes(&row, 4),
                generated: yes(&row, 5),
                comment: at(&row, 6),
                collation: row[7].clone(),
                ..Default::default()
            });
        }

        let sql = format!(
            "SELECT c.relname::text, i.indisunique::text, i.indisprimary::text, pg_get_indexdef(i.indexrelid)::text, \
                    (EXISTS (SELECT 1 FROM pg_constraint k WHERE k.conindid = i.indexrelid AND k.conrelid = i.indrelid AND k.contype IN ('u', 'x')))::text, \
                    (i.indexprs IS NOT NULL OR i.indpred IS NOT NULL OR m.amname <> 'btree' OR i.indnkeyatts <> i.indnatts \
                     OR EXISTS (SELECT 1 FROM unnest(i.indoption::int2[]) o WHERE o <> 0) \
                     OR EXISTS (SELECT 1 FROM unnest(i.indclass::oid[]) o JOIN pg_opclass p ON p.oid = o WHERE NOT p.opcdefault) \
                     OR EXISTS (SELECT 1 FROM pg_constraint k WHERE k.conindid = i.indexrelid AND (k.contype = 'x' OR k.condeferrable) AND k.conrelid = i.indrelid))::text, \
                    {} \
             FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid JOIN pg_am m ON m.oid = c.relam \
             WHERE i.indrelid = {TABLE} ORDER BY 1",
            columns("i.indrelid", "i.indkey::int2[]")
        );
        for row in self.text(&sql, &binds).await? {
            if yes(&row, 2) {
                design.primary_key = names(&row, 6);
                design.primary_key_name = row[0].clone();
                continue;
            }
            design.indexes.push(IndexDesign {
                original: row[0].clone(),
                name: at(&row, 0),
                columns: names(&row, 6),
                unique: yes(&row, 1),
                custom: yes(&row, 5),
                definition: at(&row, 3),
                constraint: yes(&row, 4),
            });
        }

        let sql = format!(
            "SELECT k.conname::text, k.contype::text, pg_get_expr(k.conbin, k.conrelid)::text, n.nspname::text, c.relname::text, \
                    k.confdeltype::text, k.confupdtype::text, (k.condeferrable OR k.confmatchtype = 'f')::text, {}, {} \
             FROM pg_constraint k LEFT JOIN pg_class c ON c.oid = k.confrelid LEFT JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE k.conrelid = {TABLE} AND k.contype IN ('c', 'f') ORDER BY 1",
            columns("k.conrelid", "k.conkey"),
            columns("k.confrelid", "k.confkey")
        );
        let action = |code: String| match code.as_str() {
            "r" => "RESTRICT",
            "c" => "CASCADE",
            "n" => "SET NULL",
            "d" => "SET DEFAULT",
            _ => "NO ACTION",
        };
        for row in self.text(&sql, &binds).await? {
            let name = at(&row, 0);
            if at(&row, 1) == "c" {
                design.checks.push(CheckDesign { original: Some(name.clone()), name, expression: at(&row, 2) });
                continue;
            }
            design.foreign_keys.push(ForeignKeyDesign {
                original: Some(name.clone()),
                name,
                columns: names(&row, 8),
                ref_schema: at(&row, 3),
                ref_table: at(&row, 4),
                ref_columns: names(&row, 9),
                on_delete: action(at(&row, 5)).into(),
                on_update: action(at(&row, 6)).into(),
                custom: yes(&row, 7),
            });
        }
        Ok(design)
    }

    async fn sqlite_master(&mut self, schema: &str, condition: &str, name: &str) -> Result<Rows> {
        let sql = format!("SELECT name, sql FROM {}.sqlite_master WHERE {condition} ORDER BY rowid", quote(Engine::Sqlite, schema));
        self.text(&sql, &[name]).await
    }

    async fn sqlite_design(&mut self, table: &TableRef) -> Result<(TableDesign, SqliteExtras)> {
        let (schema, name) = (table.schema.as_str(), table.name.as_str());
        let source = self.sqlite_master(schema, "type = 'table' AND name = ?1", name).await?;
        let parsed = parse_create_table(&source.first().map(|row| at(row, 1)).unwrap_or_default());
        let mut design = TableDesign { schema: schema.into(), name: name.into(), options: parsed.options.clone(), ..Default::default() };
        let mut key: Vec<(u32, String)> = Vec::new();
        let sql = "SELECT name, type, \"notnull\", dflt_value, pk, hidden FROM pragma_table_xinfo(?1, ?2) ORDER BY cid";
        for row in self.text(sql, &[name, schema]).await? {
            let column = at(&row, 0);
            if let Some(place) = at(&row, 4).parse().ok().filter(|place| *place > 0) {
                key.push((place, column.clone()));
            }
            design.columns.push(ColumnDesign {
                original: Some(column.clone()),
                data_type: at(&row, 1),
                nullable: !yes(&row, 2),
                default: row[3].as_deref().map(without_comments),
                auto_increment: parsed.autoincrement && !key.is_empty() && at(&row, 4) == "1",
                generated: at(&row, 5) != "0",
                collation: parsed.collations.get(&column.to_lowercase()).cloned(),
                name: column,
                ..Default::default()
            });
        }
        key.sort();
        design.primary_key = key.into_iter().map(|(_, column)| column).collect();

        let sources = self.sqlite_master(schema, "type = 'index' AND tbl_name = ?1", name).await?;
        let sql = "SELECT name, \"unique\", origin, partial FROM pragma_index_list(?1, ?2) ORDER BY seq DESC";
        for row in self.text(sql, &[name, schema]).await? {
            let (index, origin) = (at(&row, 0), at(&row, 2));
            if origin == "pk" {
                continue;
            }
            let sql = "SELECT name, \"desc\", coll FROM pragma_index_xinfo(?1, ?2) WHERE key = 1 ORDER BY seqno";
            let parts = self.text(sql, &[&index, schema]).await?;
            let odd = parts.iter().any(|part| {
                let collation = design.columns.iter().find(|column| Some(&column.name) == part[0].as_ref()).and_then(|column| column.collation.clone());
                part[0].is_none() || yes(part, 1) || !at(part, 2).eq_ignore_ascii_case(collation.as_deref().unwrap_or("BINARY"))
            });
            design.indexes.push(IndexDesign {
                original: Some(index.clone()),
                columns: parts.iter().map(|part| at(part, 0)).collect(),
                unique: yes(&row, 1),
                custom: origin == "c" && (odd || yes(&row, 3)),
                definition: sources.iter().find(|source| at(source, 0) == index).map(|source| at(source, 1)).unwrap_or_default(),
                constraint: origin == "u",
                name: index,
            });
        }

        let sql = "SELECT id, \"table\", \"from\", \"to\", on_delete, on_update FROM pragma_foreign_key_list(?1, ?2) ORDER BY id DESC, seq";
        for row in self.text(sql, &[name, schema]).await? {
            if design.foreign_keys.last().is_none_or(|key| key.original != row[0]) {
                design.foreign_keys.push(ForeignKeyDesign {
                    original: row[0].clone(),
                    ref_schema: schema.into(),
                    ref_table: at(&row, 1),
                    on_delete: at(&row, 4),
                    on_update: at(&row, 5),
                    ..Default::default()
                });
            }
            let key = design.foreign_keys.last_mut().expect("just added");
            key.columns.push(at(&row, 2));
            key.ref_columns.extend(row[3].clone());
        }
        for (i, (check, expression)) in parsed.checks.into_iter().enumerate() {
            design.checks.push(CheckDesign { original: Some(i.to_string()), name: check.unwrap_or_default(), expression });
        }
        let triggers = self.sqlite_master(schema, "type = 'trigger' AND tbl_name = ?1", name).await?;
        let extras = SqliteExtras { triggers: triggers.iter().map(|row| at(row, 1)).collect(), unsupported: parsed.unsupported };
        Ok((design, extras))
    }

    /// The SQL that creates a table or view.
    async fn source(&mut self, table: &TableInfo) -> Result<String> {
        let engine = self.engine();
        let target = qualified(engine, &table.table);
        let statements = match engine {
            Engine::Mysql => {
                let kind = if table.is_view { "VIEW" } else { "TABLE" };
                self.show(&format!("SHOW CREATE {kind} {target}")).await?.iter().map(|row| at(row, 1)).collect()
            }
            Engine::Postgres if table.is_view => {
                let kind = if self.is_materialized(&table.table).await? { ObjectKind::MaterializedView } else { ObjectKind::View };
                let TableRef { schema, name } = table.table.clone();
                return self.object_source(&ObjectInfo { kind, schema, name, detail: String::new() }).await;
            }
            Engine::Postgres => create_table(engine, &self.design(&table.table).await?),
            Engine::Sqlite => {
                let rows = self.sqlite_master(&table.table.schema, "tbl_name = ?1 AND sql IS NOT NULL", &table.table.name).await?;
                rows.iter().map(|row| at(row, 1)).collect()
            }
        };
        Ok(statements.iter().map(|sql: &String| closed(sql)).collect::<Vec<_>>().join("\n\n"))
    }

    // ---------- Planning ----------

    /// Tables ordered so that one referring to another comes before it.
    async fn referring_first(&mut self, tables: &[TableRef]) -> Result<Vec<TableRef>> {
        if tables.len() < 2 {
            return Ok(tables.to_vec());
        }
        let mut left = Vec::new();
        for table in tables {
            let keys = self.design(table).await?.foreign_keys;
            left.push((table.clone(), keys.into_iter().map(|key| key.ref_table.to_lowercase()).collect::<Vec<_>>()));
        }
        let mut out = Vec::new();
        while !left.is_empty() {
            let free = left.iter().position(|(table, _)| {
                !left.iter().any(|(other, refers)| other != table && refers.contains(&table.name.to_lowercase()))
            });
            out.push(left.remove(free.unwrap_or(0)).0);
        }
        Ok(out)
    }

    async fn plan(&mut self, change: SchemaChange) -> Result<SchemaPlan> {
        if let SchemaChange::SaveObject { object, sql } = &change {
            return self.save_plan(object.as_ref(), sql).await;
        }
        let engine = self.engine();
        let q = |name: &str| quote(engine, name);
        let mut mode = if engine == Engine::Mysql { PlanMode::Immediate } else { PlanMode::Transaction };
        let (mut leave, mut enter, mut settings) = (None, None, None);
        let not_here = || AppError::new("db_not_supported", "this kind of database cannot do that");
        let statements = match change {
            SchemaChange::CreateDatabase { name, charset, collation, owner, encoding } => {
                check_name(&name)?;
                mode = PlanMode::Immediate;
                let mut sql = format!("CREATE DATABASE {}", q(&name));
                match engine {
                    Engine::Mysql => {
                        if !charset.is_empty() {
                            sql += &format!(" CHARACTER SET {}", plain_word(&charset)?);
                        }
                        if !collation.is_empty() {
                            sql += &format!(" COLLATE {}", plain_word(&collation)?);
                        }
                    }
                    Engine::Postgres => {
                        if !owner.is_empty() {
                            sql += &format!(" OWNER {}", q(&owner));
                        }
                        if !encoding.is_empty() {
                            // template0 is the one template that takes another encoding.
                            sql += &format!(" ENCODING '{}' TEMPLATE template0", plain_word(&encoding)?);
                        }
                    }
                    Engine::Sqlite => return Err(not_here()),
                }
                vec![sql]
            }
            SchemaChange::AlterDatabase { name, new_name, charset, collation, owner } => {
                mode = PlanMode::Immediate;
                match engine {
                    Engine::Mysql => {
                        let mut parts = String::new();
                        if !charset.is_empty() {
                            parts += &format!(" CHARACTER SET {}", plain_word(&charset)?);
                        }
                        if !collation.is_empty() {
                            parts += &format!(" COLLATE {}", plain_word(&collation)?);
                        }
                        if parts.is_empty() { vec![] } else { vec![format!("ALTER DATABASE {}{parts}", q(&name))] }
                    }
                    Engine::Postgres => {
                        let mut out = Vec::new();
                        if !owner.is_empty() {
                            out.push(format!("ALTER DATABASE {} OWNER TO {}", q(&name), q(&owner)));
                        }
                        if !new_name.is_empty() && new_name != name {
                            check_name(&new_name)?;
                            out.push(format!("ALTER DATABASE {} RENAME TO {}", q(&name), q(&new_name)));
                            leave = Some(name);
                            enter = Some(new_name);
                        }
                        out
                    }
                    Engine::Sqlite => return Err(not_here()),
                }
            }
            SchemaChange::DropDatabase { name } => {
                if engine == Engine::Sqlite {
                    return Err(not_here());
                }
                mode = PlanMode::Immediate;
                let sql = format!("DROP DATABASE {}", q(&name));
                leave = (engine == Engine::Postgres).then_some(name);
                vec![sql]
            }
            SchemaChange::CreateSchema { .. } | SchemaChange::RenameSchema { .. } | SchemaChange::DropSchema { .. } if engine != Engine::Postgres => {
                return Err(not_here());
            }
            SchemaChange::CreateSchema { name } => {
                check_name(&name)?;
                vec![format!("CREATE SCHEMA {}", q(&name))]
            }
            SchemaChange::RenameSchema { name, new_name } => {
                check_name(&new_name)?;
                vec![format!("ALTER SCHEMA {} RENAME TO {}", q(&name), q(&new_name))]
            }
            SchemaChange::DropSchema { name, cascade } => vec![format!("DROP SCHEMA {}{}", q(&name), if cascade { " CASCADE" } else { "" })],
            SchemaChange::CreateTable { design } => create_table(engine, &checked(engine, &design)?),
            SchemaChange::AlterTable { table, design } => {
                if engine == Engine::Sqlite {
                    let (current, extras) = self.sqlite_design(&table).await?;
                    if current.columns.is_empty() {
                        return Err(AppError::new("db_table_missing", table.name));
                    }
                    let (statements, rebuild) = alter_sqlite(&current, &design, &extras)?;
                    if rebuild {
                        mode = PlanMode::Rebuild;
                    }
                    statements
                } else {
                    alter_table(engine, &self.design(&table).await?, &design)?
                }
            }
            SchemaChange::RenameTable { table, new_name } => {
                check_name(&new_name)?;
                vec![rename_table(engine, &table, &new_name)]
            }
            SchemaChange::CopyTable { table, new_name, with_rows } => {
                if engine == Engine::Mysql && with_rows {
                    // A row may be numbered 0, which the server would give a new number.
                    let mode = self.show("SELECT @@SESSION.sql_mode").await?.first().map(|row| at(row, 0)).unwrap_or_default();
                    settings = Some(Settings { sql_mode: format!("{mode},NO_AUTO_VALUE_ON_ZERO").trim_start_matches(',').into(), time_zone: None });
                }
                self.copy_plan(&table, &new_name, with_rows).await?
            }
            SchemaChange::EmptyTables { tables } => match engine {
                Engine::Postgres => vec![format!("TRUNCATE TABLE {}", tables.iter().map(|table| qualified(engine, table)).collect::<Vec<_>>().join(", "))],
                _ => {
                    let verb = if engine == Engine::Mysql { "TRUNCATE TABLE" } else { "DELETE FROM" };
                    self.referring_first(&tables).await?.iter().map(|table| format!("{verb} {}", qualified(engine, table))).collect()
                }
            },
            SchemaChange::DropTables { tables } => {
                let of = |views: bool| tables.iter().filter(|table| table.is_view == views).map(|table| table.table.clone()).collect::<Vec<_>>();
                let mut out: Vec<String> = of(true).iter().map(|view| format!("DROP VIEW {}", qualified(engine, view))).collect();
                let real = of(false);
                if engine == Engine::Postgres && !real.is_empty() {
                    // Together, so that foreign keys between them do not matter.
                    out.push(format!("DROP TABLE {}", real.iter().map(|table| qualified(engine, table)).collect::<Vec<_>>().join(", ")));
                } else {
                    out.extend(self.referring_first(&real).await?.iter().map(|table| format!("DROP TABLE {}", qualified(engine, table))));
                }
                out
            }
            SchemaChange::SaveObject { .. } => unreachable!("planned above"),
            SchemaChange::RenameObject { object, new_name } => {
                check_name(&new_name)?;
                vec![self.rename_object(&object, &new_name)?]
            }
            SchemaChange::DropObjects { objects } => objects.iter().map(|object| self.drop_object(object)).collect(),
            SchemaChange::RefreshView { object } => {
                if engine != Engine::Postgres {
                    return Err(not_here());
                }
                let target = TableRef { schema: object.schema, name: object.name };
                vec![format!("REFRESH MATERIALIZED VIEW {}", qualified(engine, &target))]
            }
            SchemaChange::CreateUser { user, password, flags } => self.create_user(&user, password, flags)?,
            SchemaChange::AlterUser { user, password, flags } => self.alter_user(&user, password, flags).await?,
            SchemaChange::DropUser { user } => self.drop_user(&user)?,
            SchemaChange::Grant { user, scope, privileges, grantable } => self.privileges(&user, &scope, &privileges, true, grantable)?,
            SchemaChange::Revoke { user, scope, privileges, grantable } => self.privileges(&user, &scope, &privileges, false, grantable)?,
        };
        Ok(SchemaPlan { leave, enter, settings, ..SchemaPlan::new(statements, mode) })
    }

    async fn copy_plan(&mut self, table: &TableRef, new_name: &str, with_rows: bool) -> Result<Vec<String>> {
        check_name(new_name)?;
        let engine = self.engine();
        let copy = TableRef { schema: table.schema.clone(), name: new_name.to_string() };
        let (from, to) = (qualified(engine, table), qualified(engine, &copy));
        let mut design = self.design(table).await?;
        let mut out = match engine {
            Engine::Mysql => vec![format!("CREATE TABLE {to} LIKE {from}")],
            Engine::Postgres => vec![format!("CREATE TABLE {to} (LIKE {from} INCLUDING ALL)")],
            Engine::Sqlite => {
                let (_, extras) = self.sqlite_design(table).await?;
                if let Some(what) = extras.unsupported.or_else(|| design.columns.iter().find(|column| column.generated).map(|column| column.name.clone())) {
                    return Err(AppError::new("db_design_unsupported", what));
                }
                // Index names are shared by the whole file; the ones only known as text stay behind.
                design.indexes.retain(|index| !index.custom);
                design.indexes.iter_mut().filter(|index| !index.constraint).for_each(|index| index.name = format!("{new_name}_{}", index.name));
                design.name = new_name.to_string();
                create_table(engine, &design)
            }
        };
        let mut counters: Vec<String> = design.columns.iter().filter(|column| column.auto_increment).map(|column| column.name.clone()).collect();
        if engine == Engine::Postgres {
            // LIKE takes over the default as it is: the copy would draw its numbers from the
            // original's sequence. It gets one of its own.
            let sql = "SELECT a.attname::text, format('AS %s INCREMENT BY %s MINVALUE %s MAXVALUE %s START WITH %s CACHE %s%s', \
                              s.data_type, s.increment_by, s.min_value, s.max_value, s.start_value, s.cache_size, CASE WHEN s.cycle THEN ' CYCLE' ELSE '' END) \
                       FROM pg_attribute a JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
                       JOIN pg_depend o ON o.classid = 'pg_class'::regclass AND o.refclassid = 'pg_class'::regclass AND o.refobjid = a.attrelid AND o.refobjsubid = a.attnum AND o.deptype = 'a' \
                       JOIN pg_class c ON c.oid = o.objid AND c.relkind = 'S' JOIN pg_namespace n ON n.oid = c.relnamespace \
                       JOIN pg_sequences s ON s.schemaname = n.nspname AND s.sequencename = c.relname \
                       WHERE a.attrelid = (quote_ident($1) || '.' || quote_ident($2))::regclass AND pg_get_expr(d.adbin, d.adrelid) ~ '^nextval\\(''[^,]*''::regclass\\)$' \
                         AND EXISTS (SELECT 1 FROM pg_depend u WHERE u.classid = 'pg_attrdef'::regclass AND u.objid = d.oid AND u.refobjid = c.oid) ORDER BY a.attnum";
            for row in self.text(sql, &[&table.schema, &table.name]).await? {
                let column = at(&row, 0);
                let sequence = qualified(engine, &TableRef { schema: table.schema.clone(), name: format!("{new_name}_{column}_seq") });
                out.push(format!("CREATE SEQUENCE {sequence} {}", at(&row, 1)));
                out.push(format!("ALTER TABLE {to} ALTER COLUMN {} SET DEFAULT nextval({}::regclass)", quote(engine, &column), literal(engine, &sequence)));
                out.push(format!("ALTER SEQUENCE {sequence} OWNED BY {to}.{}", quote(engine, &column)));
                counters.push(column);
            }
        }
        if with_rows {
            let columns: Vec<String> = design.columns.iter().filter(|column| !column.generated).map(|column| quote(engine, &column.name)).collect();
            let columns = columns.join(", ");
            let overriding = if engine == Engine::Postgres { " OVERRIDING SYSTEM VALUE" } else { "" };
            out.push(format!("INSERT INTO {to} ({columns}){overriding} SELECT {columns} FROM {from}"));
            if engine == Engine::Postgres {
                out.extend(counters.iter().map(|column| continue_identity(&copy, column)));
            }
        }
        Ok(out)
    }

    // ---------- Running ----------

    async fn run_plan(&mut self, plan: &SchemaPlan, password: Option<&str>) -> Result<SchemaDone> {
        let mut plan = plan.clone();
        if let Some(password) = password {
            let secret = literal(self.engine(), password);
            plan.statements.iter_mut().for_each(|sql| *sql = sql.replace(PASSWORD_MARK, &secret));
        }
        let plan = &plan;
        if plan.statements.is_empty() {
            return Err(AppError::invalid("there is nothing to run"));
        }
        // MariaDB cannot do it any other way, whatever the plan says.
        let mode = if self.engine() == Engine::Mysql { PlanMode::Immediate } else { plan.mode };
        if mode != PlanMode::Transaction && self.tx.open {
            return Err(Self::tx_open_error());
        }
        match mode {
            PlanMode::Transaction => self.run_in_transaction(&plan.statements).await?,
            PlanMode::Immediate => self.run_at_once(plan).await?,
            PlanMode::Rebuild => self.run_rebuild(&plan.statements).await?,
        }
        Ok(SchemaDone { tx: self.tx, current: self.current_database().await? })
    }

    pub(super) async fn run_each(&mut self, statements: &[String]) -> Result<()> {
        for sql in statements {
            self.exec(sql).await?;
        }
        Ok(())
    }

    async fn run_in_transaction(&mut self, statements: &[String]) -> Result<()> {
        let opened_here = !self.tx.open;
        self.exec(if opened_here { "BEGIN" } else { "SAVEPOINT awan_schema" }).await?;
        self.tx.open = true;
        let ran = self.run_each(statements).await;
        match (&ran, opened_here) {
            (Ok(()), true) if !self.tx.safe_mode => {
                let committed = self.exec("COMMIT").await;
                if committed.is_err() {
                    let _ = self.exec("ROLLBACK").await;
                }
                self.tx.open = false;
                return committed;
            }
            (Ok(()), true) => {}
            (Ok(()), false) => self.exec("RELEASE SAVEPOINT awan_schema").await?,
            (Err(_), true) => {
                let _ = self.exec("ROLLBACK").await;
                self.tx.open = false;
            }
            (Err(_), false) => {
                self.back_to("awan_schema").await;
            }
        }
        if ran.is_ok() {
            self.tx.pending += 1;
        }
        ran
    }

    async fn use_settings(&mut self, settings: &Settings) -> Result<()> {
        let word = |text: &str| literal(Engine::Mysql, text);
        let zone = settings.time_zone.as_ref().map(|zone| format!(", time_zone = {}", word(zone))).unwrap_or_default();
        self.exec(&format!("SET SESSION sql_mode = {}{zone}", word(&settings.sql_mode))).await
    }

    async fn run_at_once(&mut self, plan: &SchemaPlan) -> Result<()> {
        let Some(settings) = plan.settings.as_ref().filter(|_| self.engine() == Engine::Mysql) else {
            return self.run_statements(plan).await;
        };
        let own = self.show("SELECT @@SESSION.sql_mode, @@SESSION.time_zone").await?.into_iter().next().unwrap_or_default();
        let own = Settings { sql_mode: at(&own, 0), time_zone: Some(at(&own, 1)) };
        self.use_settings(settings).await?;
        let ran = self.run_statements(plan).await;
        self.use_settings(&own).await?;
        ran
    }

    async fn run_statements(&mut self, plan: &SchemaPlan) -> Result<()> {
        let from = self.database.clone();
        let leaving = self.engine() == Engine::Postgres && plan.leave.is_some() && plan.leave == from;
        if leaving {
            // Any other database will do; these two exist nearly everywhere.
            let other = if from.as_deref() == Some("postgres") { "template1" } else { "postgres" };
            self.use_database(other).await?;
        }
        for (i, sql) in plan.statements.iter().enumerate() {
            if let Err(err) = self.exec(sql).await {
                if let Some(from) = from.as_ref().filter(|_| leaving) {
                    let _ = self.use_database(from).await;
                }
                if let Some(old) = plan.restore.as_ref().filter(|_| i > 0) {
                    if self.exec(old).await.is_ok() {
                        return Err(err);
                    }
                }
                // What ran before stays: say so rather than let it look undone.
                return Err(if i == 0 { err } else { AppError::new("db_partly_done", format!("{i}/{}: {}", plan.statements.len(), err.detail)) });
            }
        }
        if let Some(enter) = plan.enter.as_ref().filter(|_| leaving) {
            self.use_database(enter).await?;
        }
        Ok(())
    }

    async fn broken_references(&mut self) -> Result<usize> {
        Ok(self.text("SELECT \"table\" FROM pragma_foreign_key_check", &[]).await?.len())
    }

    async fn run_rebuild(&mut self, statements: &[String]) -> Result<()> {
        if self.engine() != Engine::Sqlite {
            return Err(AppError::invalid("only SQLite tables are rebuilt"));
        }
        // With foreign keys on, dropping the old table would delete rows that refer to it.
        self.exec("PRAGMA foreign_keys = OFF").await?;
        let ran = async {
            self.exec("BEGIN IMMEDIATE").await?;
            let before = self.broken_references().await.unwrap_or(0);
            self.run_each(statements).await?;
            if self.broken_references().await? > before {
                return Err(AppError::new("db_foreign_keys", "rows would refer to rows that are not there"));
            }
            self.exec("COMMIT").await
        }
        .await;
        if ran.is_err() {
            let _ = self.exec("ROLLBACK").await;
        }
        let _ = self.exec("PRAGMA legacy_alter_table = OFF").await;
        self.exec("PRAGMA foreign_keys = ON").await?;
        ran
    }
}

/// The default as an SQL expression. MariaDB reports it so; MySQL reports the bare value.
fn mysql_default(value: Option<String>, mariadb: bool, data_type: &str, extra: &str) -> Option<String> {
    let value = value?;
    if mariadb {
        return Some(value).filter(|value| value != "NULL");
    }
    let upper = value.to_ascii_uppercase();
    if upper.starts_with("CURRENT_TIMESTAMP") || upper.starts_with("B'") {
        return Some(value);
    }
    if extra.contains("DEFAULT_GENERATED") {
        return Some(format!("({})", value.replace("\\'", "'")));
    }
    let kind = data_type.to_ascii_lowercase();
    let number = ["int", "decimal", "float", "double", "year"].iter().any(|word| kind.contains(word)) && value.parse::<f64>().is_ok();
    Some(if number { value } else { literal(Engine::Mysql, &value) })
}

impl DbSessions {
    pub async fn schemas(&self, session_id: &str) -> Result<Vec<String>> {
        read!(self, session_id, session => session.schemas())
    }

    pub async fn database_options(&self, session_id: &str, name: Option<&str>) -> Result<DatabaseOptions> {
        read!(self, session_id, session => session.database_options(name))
    }

    pub async fn design(&self, session_id: &str, table: &TableRef) -> Result<TableDesign> {
        read!(self, session_id, session => session.design(table))
    }

    pub async fn source(&self, session_id: &str, table: &TableInfo) -> Result<String> {
        read!(self, session_id, session => session.source(table))
    }

    /// The statements a change needs. Nothing runs.
    pub async fn plan(&self, session_id: &str, change: SchemaChange) -> Result<SchemaPlan> {
        read!(self, session_id, session => session.plan(change))
    }

    /// `password` takes the place of `PASSWORD_MARK` in the statements.
    pub async fn run_plan(&self, session_id: &str, plan: &SchemaPlan, password: Option<&str>) -> Result<SchemaDone> {
        self.session(session_id)?.lock().await.run_plan(plan, password).await
    }

    pub async fn objects(&self, session_id: &str, database: &str) -> Result<Vec<ObjectInfo>> {
        read!(self, session_id, session => session.objects(database))
    }

    pub async fn object_source(&self, session_id: &str, object: &ObjectInfo) -> Result<String> {
        read!(self, session_id, session => session.object_source(object))
    }

    pub async fn users(&self, session_id: &str) -> Result<Vec<UserInfo>> {
        read!(self, session_id, session => session.users())
    }

    pub async fn grants(&self, session_id: &str, user: &UserRef) -> Result<Vec<Grant>> {
        read!(self, session_id, session => session.grants(user))
    }
}
