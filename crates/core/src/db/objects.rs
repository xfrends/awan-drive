//! What a database holds beside tables: views, functions, procedures, triggers, events and
//! sequences. They are edited as SQL: `object_source` gives a statement that can be changed and
//! run again, and `save_plan` works out how it replaces the old one.

use super::saved::Engine;
use super::schema::{at, yes, PlanMode, SchemaPlan, Settings};
use super::session::DbSession;
use super::split::split_statements;
use super::sql::{closed, qualified, quote};
use super::sqlite_sql::{tokens, unquote, Kind};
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

/// `CREATE OR REPLACE x` as `CREATE x`.
fn plain_create(sql: &str) -> String {
    let words = tokens(sql);
    let is = |index: usize, word: &str| words.get(index).is_some_and(|token| token.kind == Kind::Word && sql[token.start..token.end].eq_ignore_ascii_case(word));
    match words.get(3) {
        Some(rest) if is(0, "CREATE") && is(1, "OR") && is(2, "REPLACE") => format!("CREATE {}", &sql[rest.start..]),
        _ => sql.to_string(),
    }
}

/// The name that follows `word` in a definition, part by part (schema first).
fn name_after(engine: Engine, sql: &str, word: &str) -> Option<Vec<String>> {
    let all = tokens(sql);
    let is = |index: usize, word: &str| all.get(index).is_some_and(|token| token.kind == Kind::Word && sql[token.start..token.end].eq_ignore_ascii_case(word));
    let mut i = (0..all.len()).find(|i| all[*i].depth == 0 && is(*i, word))? + 1;
    if is(i, "IF") && is(i + 1, "NOT") && is(i + 2, "EXISTS") {
        i += 3;
    }
    let mut parts = Vec::new();
    loop {
        let token = all.get(i)?;
        let text = &sql[token.start..token.end];
        parts.push(match token.kind {
            Kind::Word if engine == Engine::Postgres => text.to_lowercase(),
            Kind::Word => text.to_string(),
            Kind::Quoted => unquote(text),
            _ => return None,
        });
        if all.get(i + 1).is_none_or(|token| token.kind != Kind::Mark('.')) {
            return Some(parts);
        }
        i += 2;
    }
}

fn makes_view(sql: &str) -> bool {
    let words = tokens(sql);
    let mut words = words.iter().filter(|token| token.kind == Kind::Word).map(|token| sql[token.start..token.end].to_ascii_uppercase());
    words.find(|word| ["VIEW", "FUNCTION", "PROCEDURE", "TRIGGER", "EVENT"].contains(&word.as_str())).is_some_and(|word| word == "VIEW")
}

/// SQL for the options of a PostgreSQL view (`security_invoker` and the like) as ` WITH (...)`.
pub(super) fn pg_view_options(class: &str) -> String {
    format!(
        "(SELECT ' WITH (' || string_agg(quote_ident(split_part(o, '=', 1)) || '=' || quote_literal(substr(o, strpos(o, '=') + 1)), ', ') || ')' \
          FROM unnest({class}.reloptions) o)::text"
    )
}

/// What brings a new PostgreSQL trigger to the state `tgenabled` tells; nothing for the usual one.
pub(super) fn trigger_state(enabled: &str, table: &str, trigger: &str) -> Option<String> {
    let verb = match enabled {
        "D" => "DISABLE",
        "R" => "ENABLE REPLICA",
        "A" => "ENABLE ALWAYS",
        _ => return None,
    };
    Some(format!("ALTER TABLE {table} {verb} TRIGGER {trigger}"))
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
                let sql = format!("SELECT pg_get_viewdef(c.oid, true)::text, {} FROM pg_class c WHERE c.oid = {regclass}", pg_view_options("c"));
                let rows = self.text(&sql, &binds).await?;
                rows.first().map(|row| format!("CREATE {} {}{} AS\n{}", object.kind.sql(), self.object_target(object), at(row, 1), statement(&at(row, 0))))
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
        sql.map(|sql| closed(statement(&sql))).ok_or_else(missing)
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
        if engine == Engine::Mysql && !makes_view(sql) {
            plan.settings = self.made_under(object).await?;
        }
        let Some(object) = object.filter(|_| starts_with_word(sql, "CREATE")) else { return Ok(plan) };
        if engine == Engine::Mysql {
            let named = name_after(engine, sql, object.kind.sql()).unwrap_or_default();
            let other = named.last().is_some_and(|name| *name != object.name) || (named.len() > 1 && named[0] != object.schema);
            if other {
                // The new one first: when its name is taken, the old one is still there.
                plan.statements = vec![plain_create(sql), self.drop_object(object)];
            } else if object.kind == ObjectKind::View || self.is_mariadb().await? {
                plan.statements = vec![or_replace(sql)];
            } else {
                plan.statements.insert(0, self.drop_object(object));
                // MySQL has saved the drop by the time the new definition fails: put the old one back.
                plan.restore = Some(statement(&self.object_source(object).await?).to_string());
            }
            return Ok(plan);
        }
        if engine == Engine::Postgres && matches!(object.kind, ObjectKind::View | ObjectKind::Function | ObjectKind::Procedure) {
            plan.statements = self.replace_plan(object, sql).await?;
            return Ok(plan);
        }
        plan.statements.insert(0, self.drop_object(object));
        if engine == Engine::Postgres && object.kind == ObjectKind::Trigger {
            let found = "SELECT t.tgenabled::text FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
                         WHERE n.nspname = $1 AND t.tgname = $2 AND c.relname = $3 AND NOT t.tgisinternal";
            let state = self.text(found, &[&object.schema, &object.name, &object.detail]).await?.first().map(|row| at(row, 0)).unwrap_or_default();
            // As the new definition names them.
            let full = |word: &str| name_after(engine, sql, word).unwrap_or_default().iter().map(|part| quote(engine, part)).collect::<Vec<_>>().join(".");
            plan.statements.extend(trigger_state(&state, &full("ON"), &full("TRIGGER")));
        }
        if object.kind == ObjectKind::MaterializedView {
            // Its indexes go with it.
            let sql = "SELECT indexdef::text FROM pg_indexes WHERE schemaname = $1 AND tablename = $2 ORDER BY indexname";
            plan.statements.extend(self.text(sql, &[&object.schema, &object.name]).await?.iter().map(|row| at(row, 0)));
            plan.statements.extend(self.belongings(object).await?);
        }
        Ok(plan)
    }

    /// MariaDB and MySQL: the settings an object was made under; for a new one, the server's own
    /// rather than those of this connection.
    async fn made_under(&mut self, object: Option<&ObjectInfo>) -> Result<Option<Settings>> {
        let (sql, binds) = match object {
            None => ("SELECT @@GLOBAL.sql_mode, @@GLOBAL.time_zone", vec![]),
            Some(object) => {
                let sql = match object.kind {
                    ObjectKind::Trigger => "SELECT sql_mode, NULL FROM information_schema.triggers WHERE trigger_schema = ? AND trigger_name = ?",
                    ObjectKind::Event => "SELECT sql_mode, time_zone FROM information_schema.events WHERE event_schema = ? AND event_name = ?",
                    ObjectKind::Procedure => "SELECT sql_mode, NULL FROM information_schema.routines WHERE routine_schema = ? AND routine_name = ? AND routine_type = 'PROCEDURE'",
                    _ => "SELECT sql_mode, NULL FROM information_schema.routines WHERE routine_schema = ? AND routine_name = ? AND routine_type = 'FUNCTION'",
                };
                (sql, vec![object.schema.as_str(), object.name.as_str()])
            }
        };
        Ok(self.text(sql, &binds).await?.first().map(|row| Settings { sql_mode: at(row, 0), time_zone: row[1].clone() }))
    }

    /// PostgreSQL replaces a view or function only as long as its columns, parameters and result
    /// stay, and under another name makes a second one. Which it is, the server knows best: try,
    /// and take it back.
    async fn replace_plan(&mut self, object: &ObjectInfo, sql: &str) -> Result<Vec<String>> {
        let replace = vec![or_replace(sql)];
        if split_statements(Engine::Postgres, sql).len() != 1 {
            return Ok(replace);
        }
        match self.rehearse(object, &replace).await? {
            Some(true) => Ok(replace),
            Some(false) => Ok(vec![plain_create(sql), self.drop_object(object)]),
            None => {
                let mut again = vec![self.drop_object(object), plain_create(sql)];
                again.extend(self.belongings(object).await?);
                // Refused either way: the first answer says more.
                Ok(if self.rehearse(object, &again).await?.is_some() { again } else { replace })
            }
        }
    }

    /// Run statements and undo them. None when they fail, else whether they changed the object.
    async fn rehearse(&mut self, object: &ObjectInfo, statements: &[String]) -> Result<Option<bool>> {
        let before = self.row_version(object).await?;
        let opened = !self.tx.open;
        self.exec(if opened { "BEGIN" } else { "SAVEPOINT awan_try" }).await?;
        let outcome = match self.run_each(statements).await {
            Ok(()) => self.row_version(object).await.map(|now| Some(now != before)),
            Err(_) => Ok(None),
        };
        if opened {
            self.exec("ROLLBACK").await?;
        } else {
            self.back_to("awan_try").await;
        }
        outcome
    }

    async fn row_version(&mut self, object: &ObjectInfo) -> Result<Option<String>> {
        let rows = if object.kind == ObjectKind::View {
            let sql = "SELECT concat(r.oid, '/', r.xmin, r.ctid)::text FROM pg_rewrite r JOIN pg_class c ON c.oid = r.ev_class JOIN pg_namespace n ON n.oid = c.relnamespace \
                       WHERE n.nspname = $1 AND c.relname = $2 AND r.rulename = '_RETURN'";
            self.text(sql, &[&object.schema, &object.name]).await?
        } else {
            let sql = "SELECT concat(p.oid, '/', p.xmin, p.ctid)::text FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
                       WHERE n.nspname = $1 AND p.proname = $2 AND pg_get_function_identity_arguments(p.oid) = $3";
            self.text(sql, &[&object.schema, &object.name, &object.detail]).await?
        };
        Ok(rows.first().map(|row| at(row, 0)))
    }

    /// PostgreSQL: what goes with an object when it is dropped, as statements that bring it back:
    /// who may use it, its comment, a view's triggers and rules, and its owner.
    async fn belongings(&mut self, object: &ObjectInfo) -> Result<Vec<String>> {
        let (kind, target) = (object.kind.sql(), self.object_target(object));
        let grants = "SELECT format('GRANT %s ON %s TO %s%s', a.privilege_type, $4::text, CASE WHEN a.grantee = 0 THEN 'PUBLIC' ELSE quote_ident(pg_get_userbyid(a.grantee)) END, \
                                    CASE WHEN a.is_grantable THEN ' WITH GRANT OPTION' ELSE '' END) FROM it, aclexplode(it.acl) a WHERE a.grantee <> it.owner";
        let comment = format!("SELECT 'COMMENT ON {kind} ' || $4 || ' IS ' || quote_literal(d.description) FROM it JOIN pg_description d ON d.objoid = it.oid AND d.classoid = it.class AND d.objsubid = 0");
        let owner = format!("SELECT 'ALTER {kind} ' || $4 || ' OWNER TO ' || quote_ident(pg_get_userbyid(it.owner)) FROM it WHERE pg_get_userbyid(it.owner) <> current_user");
        let routine = matches!(object.kind, ObjectKind::Function | ObjectKind::Procedure);
        let (it, on, own) = if routine {
            let public = "SELECT 'REVOKE ALL ON ' || $4 || ' FROM PUBLIC' FROM it WHERE it.acl IS NOT NULL";
            (
                "SELECT p.oid, 'pg_proc'::regclass::oid AS class, p.proowner AS owner, p.proacl AS acl FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
                 WHERE n.nspname = $1 AND p.proname = $2 AND pg_get_function_identity_arguments(p.oid) = $3",
                format!("{kind} {target}"),
                vec![public],
            )
        } else {
            let triggers = "SELECT pg_get_triggerdef(t.oid) FROM it JOIN pg_trigger t ON t.tgrelid = it.oid AND NOT t.tgisinternal WHERE $4 <> '' ORDER BY t.oid";
            let rules = "SELECT pg_get_ruledef(r.oid) FROM it JOIN pg_rewrite r ON r.ev_class = it.oid AND r.rulename <> '_RETURN' WHERE $4 <> '' ORDER BY r.oid";
            (
                "SELECT c.oid, 'pg_class'::regclass::oid AS class, c.relowner AS owner, c.relacl AS acl FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE n.nspname = $1 AND c.relname = $2 AND $3 = ''",
                target.clone(),
                vec![triggers, rules],
            )
        };
        let detail = if routine { object.detail.as_str() } else { "" };
        let mut out = Vec::new();
        // The owner last: afterwards the rest may not be ours to change.
        let queries = own.into_iter().chain([grants]).map(|sql| (sql, &on)).chain([(comment.as_str(), &target), (owner.as_str(), &target)]);
        for (sql, name) in queries {
            let rows = self.text(&format!("WITH it AS ({it}) {sql}"), &[&object.schema, &object.name, detail, name]).await?;
            out.extend(rows.iter().map(|row| statement(&at(row, 0)).to_string()));
        }
        if !routine {
            let states = "SELECT t.tgenabled::text, t.tgname::text FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
                          WHERE n.nspname = $1 AND c.relname = $2 AND NOT t.tgisinternal";
            let rows = self.text(states, &[&object.schema, &object.name]).await?;
            let states = rows.iter().filter_map(|row| trigger_state(&at(row, 0), &target, &quote(Engine::Postgres, &at(row, 1))));
            let place = out.iter().position(|sql| sql.contains(" OWNER TO ") && sql.starts_with("ALTER ")).unwrap_or(out.len());
            out.splice(place..place, states);
        }
        Ok(out)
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
        assert_eq!(plain_create("create or  replace VIEW v AS SELECT 1"), "CREATE VIEW v AS SELECT 1");
        assert_eq!(plain_create("CREATE VIEW v AS SELECT 1"), "CREATE VIEW v AS SELECT 1");
    }

    #[test]
    fn names_are_found_in_definitions() {
        let name = |engine, sql, word| name_after(engine, sql, word).unwrap_or_default().join("/");
        assert_eq!(name(Engine::Mysql, "CREATE DEFINER=`trigger`@`%` TRIGGER IF NOT EXISTS `a``b` BEFORE INSERT ON t", "TRIGGER"), "a`b");
        assert_eq!(name(Engine::Mysql, "CREATE /* FUNCTION x */ FUNCTION db.F() RETURNS INT", "FUNCTION"), "db/F");
        assert_eq!(name(Engine::Postgres, "CREATE TRIGGER \"A b\" BEFORE UPDATE OF n ON Public.\"T\" FOR EACH ROW", "ON"), "public/T");
        assert!(makes_view("CREATE ALGORITHM=UNDEFINED DEFINER=`a`@`%` SQL SECURITY DEFINER VIEW v AS SELECT 1"));
        assert!(!makes_view("CREATE PROCEDURE p() SELECT * FROM view"));
    }
}
