//! What the window sees: tables, structures, results and the transaction state.

use super::saved::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

/// A table or view.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableRef {
    /// MariaDB: the database; PostgreSQL: the schema; SQLite: the attached database (`main`).
    pub schema: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableInfo {
    #[serde(flatten)]
    pub table: TableRef,
    pub is_view: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnInfo {
    pub name: String,
    /// The type as the server spells it (`varchar(64)`, `integer`, ...).
    pub data_type: String,
    pub nullable: bool,
    pub default: Option<String>,
    pub primary_key: bool,
    /// Anything else worth knowing (`auto_increment`, ...).
    pub extra: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexInfo {
    pub name: String,
    pub definition: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Structure {
    pub columns: Vec<ColumnInfo>,
    pub indexes: Vec<IndexInfo>,
}

/// Rows of a result. Each value is `null`, a string, or `{"binary": <bytes>, "hex": <start>}`.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResultSet {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Json>>,
    /// More rows exist than were kept.
    pub truncated: bool,
    /// For a statement that changes rows: how many.
    pub rows_affected: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TableColumns {
    #[serde(flatten)]
    pub table: TableRef,
    pub columns: Vec<String>,
    /// Those of the primary key.
    pub keys: Vec<String>,
}

/// The transaction state of a session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TxState {
    pub safe_mode: bool,
    /// A transaction is open (in safe mode, opened by the app).
    pub open: bool,
    /// Changes made in it, not yet committed.
    pub pending: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryOutcome {
    pub results: Vec<ResultSet>,
    pub elapsed_ms: u64,
    /// MariaDB committed the open transaction by itself (DDL statements do).
    pub implicit_commit: bool,
    pub tx: TxState,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DbOpened {
    pub session_id: String,
    pub engine: Engine,
    pub server_version: String,
    pub databases: Vec<String>,
    /// The database in use, when there is one.
    pub current: Option<String>,
    pub tx: TxState,
}

/// One cell of a row change: the column, and its value (`None` is NULL).
#[derive(Debug, Clone, Deserialize)]
pub struct CellValue {
    pub column: String,
    pub value: Option<String>,
}
