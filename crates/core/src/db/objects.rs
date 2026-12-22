//! What a database holds beside tables: views, functions, procedures, triggers, events and
//! sequences. They are edited as SQL: `object_source` gives a statement that can be changed and
//! run again, and `save_plan` works out how it replaces the old one.

use super::saved::Engine;
use super::schema::{at, yes, PlanMode, SchemaPlan};
use super::session::DbSession;
use super::sql::{qualified, quote};
use super::types::TableRef;
use crate::error::{AppError, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ObjectKind {
    View,
    /// PostgreSQL.
    MaterializedView,
    Function,
    Procedure,
    Trigger,
    /// MariaDB and MySQL.
    Event,
    /// PostgreSQL.
    Sequence,
}

impl ObjectKind {
    fn sql(self) -> &'static str {
        match self {
            ObjectKind::View => "VIEW",
            ObjectKind::MaterializedView => "MATERIALIZED VIEW",
            ObjectKind::Function => "FUNCTION",
            ObjectKind::Procedure => "PROCEDURE",
            ObjectKind::Trigger => "TRIGGER",
            ObjectKind::Event => "EVENT",
            ObjectKind::Sequence => "SEQUENCE",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObjectInfo {
    pub kind: ObjectKind,
    pub schema: String,
    pub name: String,
    /// Functions and procedures: the parameters. Triggers: the table.
    #[serde(default)]
    pub detail: String,
}

impl ObjectInfo {
    fn table(&self) -> TableRef {
        TableRef { schema: self.schema.clone(), name: self.name.clone() }
    }
}

/// `CREATE ...` as typed, without the closing semicolon.
fn statement(sql: &str) -> &str {
    sql.trim_start().trim_end_matches(|c: char| c == ';' || c.is_whitespace())
}

fn starts_with_word(sql: &str, word: &str) -> bool {
    sql.get(..word.len()).is_some_and(|start| start.eq_ignore_ascii_case(word)) && sql[word.len()..].starts_with(char::is_whitespace)
}

/// `CREATE x` as `CREATE OR REPLACE x`.
fn or_replace(sql: &str) -> String {
    if !starts_with_word(sql, "CREATE") {
        return sql.to_string();
    }
    let rest = sql[6..].trim_start();
    if starts_with_word(rest, "OR") { sql.to_string() } else { format!("CREATE OR REPLACE {rest}") }
}

impl DbSession {
    /// How SQL names an object to drop, alter or call it.
    fn object_target(&self, object: &ObjectInfo) -> String {
        let engine = self.engine();
        match (engine, object.kind) {
            (Engine::Postgres, ObjectKind::Function | ObjectKind::Procedure) => format!("{}({})", qualified(engine, &object.table()), object.detail),
            (Engine::Postgres, ObjectKind::Trigger) => {
                let table = TableRef { schema: object.schema.clone(), name: object.detail.clone() };
                format!("{} ON {}", quote(engine, &object.name), qualified(engine, &table))
            }
            _ => qualified(engine, &object.table()),
        }
    }

    pub(super) async fn objects(&mut self, database: &str) -> Result<Vec<ObjectInfo>> {
        let mut out = Vec::new();
        let mut add = |kind: Option<ObjectKind>, rows: Vec<Vec<Option<String>>>| {
            for row in rows {
                let kind = kind.unwrap_or_else(|| match at(&row, 3).as_str() {
                    "PROCEDURE" | "p" => ObjectKind::Procedure,
                    _ => ObjectKind::Function,
                });
                out.push(ObjectInfo { kind, schema: at(&row, 0), name: at(&row, 1), detail: at(&row, 2) });
            }
        };
        match self.engine() {
            Engine::Mysql => {
                let sql = "SELECT r.routine_schema, r.routine_name, \
                                  (SELECT GROUP_CONCAT(CONCAT_WS(' ', IF(r.routine_type = 'PROCEDURE', p.parameter_mode, NULL), p.parameter_name, p.dtd_identifier) \
                                          ORDER BY p.ordinal_position SEPARATOR ', ') \
                                   FROM information_schema.parameters p WHERE p.specific_schema = r.routine_schema \
                                   AND p.specific_name = r.specific_name AND p.routine_type = r.routine_type AND p.ordinal_position > 0), r.routine_type \
                           FROM information_schema.routines r WHERE r.routine_schema = ? AND r.routine_type IN ('FUNCTION', 'PROCEDURE') ORDER BY 2";
                add(None, self.text(sql, &[database]).await?);
                let sql = "SELECT trigger_schema, trigger_name, event_object_table FROM information_schema.triggers WHERE trigger_schema = ? ORDER BY 2";
                add(Some(ObjectKind::Trigger), self.text(sql, &[database]).await?);
                let sql = "SELECT event_schema, event_name, '' FROM information_schema.events WHERE event_schema = ? ORDER BY 2";
                add(Some(ObjectKind::Event), self.text(sql, &[database]).await?);
            }
            Engine::Postgres => {
                let own = "n.nspname !~ '^pg_' AND n.nspname <> 'information_schema'";
                // What an extension brought is the extension's.
                let ours = |catalog: &str| format!("NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.classid = '{catalog}'::regclass AND d.objid = x.oid AND d.deptype IN ('e', 'i'))");
                let order = "ORDER BY n.nspname <> 'public', 1, 2";
                let sql = format!(
                    "SELECT n.nspname::text, x.proname::text, pg_get_function_identity_arguments(x.oid)::text, x.prokind::text \
                     FROM pg_proc x JOIN pg_namespace n ON n.oid = x.pronamespace WHERE {own} AND x.prokind IN ('f', 'p', 'w') AND {} {order}",
                    ours("pg_proc")
                );
                add(None, self.text(&sql, &[]).await?);
                for (kind, relkind) in [(ObjectKind::MaterializedView, "m"), (ObjectKind::Sequence, "S")] {
                    let sql = format!(
                        "SELECT n.nspname::text, x.relname::text, '' FROM pg_class x JOIN pg_namespace n ON n.oid = x.relnamespace \
                         WHERE {own} AND x.relkind = '{relkind}' AND {} {order}",
                        ours("pg_class")
                    );
                    add(Some(kind), self.text(&sql, &[]).await?);
                }
                let sql = format!(
                    "SELECT n.nspname::text, t.tgname::text, x.relname::text FROM pg_trigger t JOIN pg_class x ON x.oid = t.tgrelid \
                     JOIN pg_namespace n ON n.oid = x.relnamespace WHERE {own} AND NOT t.tgisinternal {order}"
                );
                add(Some(ObjectKind::Trigger), self.text(&sql, &[]).await?);
            }
            Engine::Sqlite => {
                let sql = format!("SELECT ?1, name, tbl_name FROM {}.sqlite_master WHERE type = 'trigger' ORDER BY name", quote(Engine::Sqlite, database));
                add(Some(ObjectKind::Trigger), self.text(&sql, &[database]).await?);
            }
        }
        Ok(out)
    }

    /// The SQL that defines an object, ready to be edited and saved.
    pub(super) async fn object_source(&mut self, object: &ObjectInfo) -> Result<String> {
        let engine = self.engine();
        let missing = || AppError::new("db_object_missing", format!("{}.{}", object.schema, object.name));
        let binds = [object.schema.as_str(), object.name.as_str()];
        let regclass = "(quote_ident($1) || '.' || quote_ident($2))::regclass";
        let first = |rows: Vec<Vec<Option<String>>>, column: usize| rows.into_iter().next().and_then(|row| row.into_iter().nth(column).flatten());
        let sql = match (engine, object.kind) {
            (Engine::Mysql, ObjectKind::MaterializedView | ObjectKind::Sequence) | (Engine::Postgres, ObjectKind::Event) => None,
            (Engine::Mysql, kind) => {
                // Where the statement stands depends on what is shown.
                let column = match kind {
                    ObjectKind::View => 1,
                    ObjectKind::Event => 3,
                    _ => 2,
                };
                let rows = self.show(&format!("SHOW CREATE {} {}", kind.sql(), self.object_target(object))).await?;
                if rows.first().is_some_and(|row| row.get(column).is_some_and(Option::is_none)) {
                    return Err(AppError::new("db_source_denied", object.name.clone()));
                }
                first(rows, column)
            }
            (Engine::Postgres, ObjectKind::View | ObjectKind::MaterializedView) => {
                let body = first(self.text(&format!("SELECT pg_get_viewdef({regclass}, true)::text"), &binds).await?, 0);
                body.map(|body| format!("CREATE {} {} AS\n{}", object.kind.sql(), self.object_target(object), statement(&body)))
            }
            (Engine::Postgres, ObjectKind::Function | ObjectKind::Procedure) => {
                let sql = "SELECT pg_get_functiondef(p.oid)::text FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
                           WHERE n.nspname = $1 AND p.proname = $2 AND pg_get_function_identity_arguments(p.oid) = $3";
                first(self.text(sql, &[binds[0], binds[1], &object.detail]).await?, 0)
            }
            (Engine::Postgres, ObjectKind::Trigger) => {
                let sql = "SELECT pg_get_triggerdef(t.oid, true)::text FROM pg_trigger t WHERE t.tgname = $2 AND NOT t.tgisinternal \
                           AND t.tgrelid = (quote_ident($1) || '.' || quote_ident($3))::regclass";
                first(self.text(sql, &[binds[0], binds[1], &object.detail]).await?, 0)
            }
            (Engine::Postgres, ObjectKind::Sequence) => {
                let sql = "SELECT format('AS %s%s  INCREMENT BY %s%s  MINVALUE %s%s  MAXVALUE %s%s  START WITH %s%s  CACHE %s%s  %s', \
                                  data_type, E'\\n', increment_by, E'\\n', min_value, E'\\n', max_value, E'\\n', start_value, E'\\n', cache_size, E'\\n', \
                                  CASE WHEN cycle THEN 'CYCLE' ELSE 'NO CYCLE' END) \
                           FROM pg_sequences WHERE schemaname = $1 AND sequencename = $2";
                first(self.text(sql, &binds).await?, 0).map(|body| format!("ALTER SEQUENCE {}\n  {body}", self.object_target(object)))
            }
            (Engine::Sqlite, kind) => {
                let sql = format!("SELECT sql FROM {}.sqlite_master WHERE type = ?1 AND name = ?2", quote(engine, &object.schema));
                first(self.text(&sql, &[&kind.sql().to_lowercase(), &object.name]).await?, 0)
            }
        };
        sql.map(|sql| format!("{};", statement(&sql))).ok_or_else(missing)
    }

    pub(super) fn drop_object(&self, object: &ObjectInfo) -> String {
        format!("DROP {} {}", object.kind.sql(), self.object_target(object))
    }

    /// Run an edited definition in place of the old one (`None` for a new object).
    pub(super) async fn save_plan(&mut self, object: Option<&ObjectInfo>, sql: &str) -> Result<SchemaPlan> {
        let engine = self.engine();
        let sql = statement(sql);
        if !starts_with_word(sql, "CREATE") && !starts_with_word(sql, "ALTER") {
            return Err(AppError::invalid("the definition must start with CREATE"));
        }
        let mode = if engine == Engine::Mysql { PlanMode::Immediate } else { PlanMode::Transaction };
        let mut plan = SchemaPlan::new(vec![sql.to_string()], mode);
        let Some(object) = object.filter(|_| starts_with_word(sql, "CREATE")) else { return Ok(plan) };
        let in_place = match engine {
            Engine::Mysql => object.kind == ObjectKind::View || self.is_mariadb().await?,
            Engine::Postgres => matches!(object.kind, ObjectKind::View | ObjectKind::Function | ObjectKind::Procedure),
            Engine::Sqlite => false,
        };
        if in_place {
            plan.statements = vec![or_replace(sql)];
            return Ok(plan);
        }
        plan.statements.insert(0, self.drop_object(object));
        if engine == Engine::Mysql {
            // MySQL has saved the drop by the time the new definition fails: put the old one back.
            plan.restore = Some(statement(&self.object_source(object).await?).to_string());
        }
        if object.kind == ObjectKind::MaterializedView {
            // Its indexes go with it.
            let sql = "SELECT indexdef::text FROM pg_indexes WHERE schemaname = $1 AND tablename = $2 ORDER BY indexname";
            plan.statements.extend(self.text(sql, &[&object.schema, &object.name]).await?.iter().map(|row| at(row, 0)));
        }
        Ok(plan)
    }

    pub(super) fn rename_object(&self, object: &ObjectInfo, new_name: &str) -> Result<String> {
        let engine = self.engine();
        let renamed = qualified(engine, &TableRef { schema: object.schema.clone(), name: new_name.into() });
        Ok(match (engine, object.kind) {
            (Engine::Mysql, ObjectKind::View) => format!("RENAME TABLE {} TO {renamed}", self.object_target(object)),
            (Engine::Mysql, ObjectKind::Event) => format!("ALTER EVENT {} RENAME TO {renamed}", self.object_target(object)),
            (Engine::Postgres, kind) => format!("ALTER {} {} RENAME TO {}", kind.sql(), self.object_target(object), quote(engine, new_name)),
            _ => return Err(AppError::new("db_not_supported", "change the name in its SQL instead")),
        })
    }

    /// Whether a relation listed among views is really a materialized one.
    pub(super) async fn is_materialized(&mut self, table: &TableRef) -> Result<bool> {
        if self.engine() != Engine::Postgres {
            return Ok(false);
        }
        let sql = "SELECT (relkind = 'm')::text FROM pg_class WHERE oid = (quote_ident($1) || '.' || quote_ident($2))::regclass";
        Ok(self.text(sql, &[&table.schema, &table.name]).await?.first().is_some_and(|row| yes(row, 0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_becomes_or_replace_once() {
        assert_eq!(or_replace("create  DEFINER=`a`@`%` FUNCTION f()"), "CREATE OR REPLACE DEFINER=`a`@`%` FUNCTION f()");
        assert_eq!(or_replace("CREATE or replace VIEW v AS SELECT 1"), "CREATE or replace VIEW v AS SELECT 1");
        assert_eq!(or_replace("CREATE\nORDERLY"), "CREATE OR REPLACE ORDERLY");
        assert_eq!(statement(" CREATE VIEW v AS SELECT 1 ;\n; "), "CREATE VIEW v AS SELECT 1");
    }
}
