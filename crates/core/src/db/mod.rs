//! Database connections (MariaDB/MySQL, PostgreSQL, SQLite) and the sessions of database
//! windows: browsing databases and tables, a table's structure and rows, changing rows, and
//! running SQL.
//!
//! Connections live in `db_connections.json`; their passwords in the OS keyring under
//! `db-<id>`. A MariaDB or PostgreSQL connection may go through a saved SSH host: the app logs
//! in like a terminal (same server key checks) and forwards a loopback port to the database
//! through the SSH connection.
//!
//! Safe mode: every change runs inside a transaction the app opens with `BEGIN` and leaves open
//! until the user commits or rolls back. Each change runs inside a savepoint of its own, so a
//! failed change is undone alone and the transaction stays usable (PostgreSQL would otherwise
//! refuse everything until a rollback). Without safe mode, each change commits by itself.
//!
//! Values reach the window as text: reads run as plain SQL (text protocol on MySQL and
//! PostgreSQL), so any column type shows as the server spells it. Changes bind every value as a
//! parameter; PostgreSQL casts it to the column's type. Identifiers are always quoted.
//!
//! Modules: `saved` (the saved connections), `types` (what the window sees), `conn` (drivers and
//! the SSH tunnel), `sql` (SQL text), `session` (open windows: rows and queries), `design` (a
//! table as the designer edits it), `ddl` (the SQL that creates and changes databases and
//! tables), `sqlite_sql` (reading SQLite's own CREATE TABLE text), `schema` (loading designs,
//! planning changes and running them), `objects` (views, routines, triggers, events, sequences),
//! `users` (users and privileges), `rows` (many rows at once, and binary values), `split` (text into
//! statements), `job` (long work with files), `export`, `import` (CSV), `dump`, `run_file` (SQL files),
//! `inspect` (foreign keys, server processes).

mod conn;
mod ddl;
mod design;
mod dump;
mod export;
mod import;
mod inspect;
mod job;
mod objects;
mod queries;
mod rows;
mod run_file;
mod saved;
mod schema;
mod session;
mod split;
mod sql;
mod sqlite_sql;
mod stop;
mod types;
mod users;

#[cfg(test)]
mod tests;

pub use design::*;
pub use dump::DumpDone;
pub use export::{ExportFormat, ExportSource};
pub use import::{csv_preview, CsvImport, CsvPreview};
pub use inspect::{Process, Relation};
pub use job::JobProgress;
pub use objects::*;
pub use queries::*;
pub use saved::*;
pub use schema::*;
pub use session::{test_connection, DbSessions, Unfinished, QUERY_ROW_LIMIT};
pub use split::split_statements;
pub use sql::{statement_kind, StatementKind};
pub use types::*;
pub use users::*;
