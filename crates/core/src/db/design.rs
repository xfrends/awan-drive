//! A table as the designer edits it. Loaded from the server with `original` set to each item's
//! current name; the edited design comes back whole and is compared with a freshly loaded one.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ColumnDesign {
    /// The column's name on the server; `None` for a new column.
    pub original: Option<String>,
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    /// An SQL expression (`'new'`, `0`, `now()`); for a generated column, what computes it.
    pub default: Option<String>,
    pub auto_increment: bool,
    pub comment: String,
    /// Computed by the server. It can be renamed or dropped here, not redefined.
    pub generated: bool,
    /// Kept so that redefining a column does not lose them. The collation is as SQL writes it.
    pub collation: Option<String>,
    pub on_update: Option<String>,
    pub check: Option<String>,
    pub invisible: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct IndexDesign {
    pub original: Option<String>,
    pub name: String,
    pub columns: Vec<String>,
    pub unique: bool,
    /// Holds more than columns (an expression, a condition, a prefix, FULLTEXT, ...): it can be
    /// kept or dropped here, not changed. `definition` describes it.
    pub custom: bool,
    pub definition: String,
    /// Belongs to a UNIQUE constraint of the table.
    pub constraint: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ForeignKeyDesign {
    pub original: Option<String>,
    /// Empty lets the server choose (always empty for SQLite, which does not report names).
    pub name: String,
    pub columns: Vec<String>,
    pub ref_schema: String,
    pub ref_table: String,
    /// Empty means the other table's primary key.
    pub ref_columns: Vec<String>,
    /// `NO ACTION`, `RESTRICT`, `CASCADE`, `SET NULL` or `SET DEFAULT`.
    pub on_delete: String,
    pub on_update: String,
    /// Deferrable or MATCH FULL: kept or dropped here, not changed.
    pub custom: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CheckDesign {
    pub original: Option<String>,
    pub name: String,
    pub expression: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TableDesign {
    pub schema: String,
    pub name: String,
    pub comment: String,
    pub columns: Vec<ColumnDesign>,
    pub primary_key: Vec<String>,
    /// PostgreSQL: the primary key constraint's name, needed to drop it.
    pub primary_key_name: Option<String>,
    pub indexes: Vec<IndexDesign>,
    pub foreign_keys: Vec<ForeignKeyDesign>,
    pub checks: Vec<CheckDesign>,
    /// SQLite: `WITHOUT ROWID`, `STRICT`.
    pub options: String,
}
