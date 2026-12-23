//! Database users and their privileges (MariaDB, MySQL, PostgreSQL).
//!
//! A password never appears in a plan: its statements hold `PASSWORD_MARK`, and the window sends
//! the password beside the plan when it runs.

use super::ddl::{check_name, literal};
use super::saved::Engine;
use super::schema::{at, yes};
use super::session::DbSession;
use super::sql::{qualified, quote};
use super::types::TableRef;
use crate::error::{AppError, Result};
use serde::{Deserialize, Serialize};

/// Stands for the password in statements shown to the user.
pub const PASSWORD_MARK: &str = "'••••••••'";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserRef {
    pub name: String,
    /// MariaDB and MySQL: where the user may connect from (`%` is anywhere).
    #[serde(default)]
    pub host: String,
}

/// PostgreSQL's role attributes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UserFlags {
    pub login: bool,
    pub superuser: bool,
    pub create_db: bool,
    pub create_role: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserInfo {
    #[serde(flatten)]
    pub user: UserRef,
    pub flags: UserFlags,
}

/// What privileges are on. `schema` and `name` are filled as far as the kind needs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "on", rename_all = "camelCase")]
pub enum GrantScope {
    /// MariaDB and MySQL: everything on the server.
    Server,
    /// `pattern`: the name as MariaDB reports it, where `_` and `%` may stand for others.
    Database {
        name: String,
        #[serde(default)]
        pattern: bool,
    },
    /// PostgreSQL.
    Schema { name: String },
    Table { schema: String, name: String },
    /// PostgreSQL: every table a schema has now.
    AllTables { schema: String },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Grant {
    pub scope: GrantScope,
    pub privileges: Vec<String>,
    /// The user may pass them on.
    pub grantable: bool,
}

fn word(privilege: &str) -> Result<&str> {
    if privilege.is_empty() || !privilege.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_')) {
        return Err(AppError::invalid(format!("not a privilege: {privilege}")));
    }
    Ok(privilege)
}

impl DbSession {
    fn needs_users(&self) -> Result<()> {
        if self.engine() == Engine::Sqlite {
            return Err(AppError::new("db_not_supported", "SQLite has no users"));
        }
        Ok(())
    }

    fn user_sql(&self, user: &UserRef) -> String {
        match self.engine() {
            Engine::Mysql => format!("{}@{}", literal(Engine::Mysql, &user.name), literal(Engine::Mysql, &user.host)),
            engine => quote(engine, &user.name),
        }
    }

    pub(super) async fn users(&mut self) -> Result<Vec<UserInfo>> {
        self.needs_users()?;
        if self.engine() == Engine::Postgres {
            let sql = "SELECT rolname::text, rolcanlogin::text, rolsuper::text, rolcreatedb::text, rolcreaterole::text \
                       FROM pg_roles WHERE rolname !~ '^pg_' ORDER BY 1";
            let rows = self.text(sql, &[]).await?;
            return Ok(rows
                .iter()
                .map(|row| UserInfo {
                    user: UserRef { name: at(row, 0), host: String::new() },
                    flags: UserFlags { login: yes(row, 1), superuser: yes(row, 2), create_db: yes(row, 3), create_role: yes(row, 4) },
                })
                .collect());
        }
        // MariaDB lists its roles among the users, without a host.
        let rows = self.text("SELECT CAST(user AS CHAR), CAST(host AS CHAR) FROM mysql.user WHERE host <> '' ORDER BY 1, 2", &[]).await?;
        Ok(rows.iter().map(|row| UserInfo { user: UserRef { name: at(row, 0), host: at(row, 1) }, flags: UserFlags::default() }).collect())
    }

    /// The privileges given to a user directly; PostgreSQL reports those of the database in use.
    pub(super) async fn grants(&mut self, user: &UserRef) -> Result<Vec<Grant>> {
        self.needs_users()?;
        let mut out: Vec<Grant> = Vec::new();
        let mut add = |scope: GrantScope, privilege: String, grantable: bool| match out.iter_mut().find(|grant| grant.scope == scope && grant.grantable == grantable) {
            Some(grant) => grant.privileges.push(privilege),
            None => out.push(Grant { scope, privileges: vec![privilege], grantable }),
        };
        if self.engine() == Engine::Mysql {
            // `'name'@'host'`, exactly as information_schema writes it.
            let grantee = format!("'{}'@'{}'", user.name, user.host);
            let queries = [
                ("user_privileges", "'', ''"),
                ("schema_privileges", "table_schema, ''"),
                ("table_privileges", "table_schema, table_name"),
            ];
            for (table, place) in queries {
                let sql = format!("SELECT privilege_type, is_grantable, {place} FROM information_schema.{table} WHERE grantee = ? ORDER BY 3, 4, 1");
                for row in self.text(&sql, &[&grantee]).await? {
                    // USAGE is the server's word for "none".
                    if at(&row, 0) == "USAGE" {
                        continue;
                    }
                    let scope = match table {
                        "user_privileges" => GrantScope::Server,
                        "schema_privileges" => GrantScope::Database { name: at(&row, 2), pattern: true },
                        _ => GrantScope::Table { schema: at(&row, 2), name: at(&row, 3) },
                    };
                    add(scope, at(&row, 0), yes(&row, 1));
                }
            }
            return Ok(out);
        }
        let sql = "WITH who AS (SELECT oid FROM pg_roles WHERE rolname = $1) \
            SELECT 1::text, d.datname::text, ''::text, a.privilege_type::text, a.is_grantable::text \
              FROM pg_database d, aclexplode(d.datacl) a, who WHERE a.grantee = who.oid \
            UNION ALL SELECT 2::text, n.nspname::text, '', a.privilege_type::text, a.is_grantable::text \
              FROM pg_namespace n, aclexplode(n.nspacl) a, who WHERE a.grantee = who.oid AND n.nspname !~ '^pg_' AND n.nspname <> 'information_schema' \
            UNION ALL SELECT 3::text, n.nspname::text, c.relname::text, a.privilege_type::text, a.is_grantable::text \
              FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace, aclexplode(c.relacl) a, who \
              WHERE a.grantee = who.oid AND c.relkind IN ('r', 'v', 'm', 'p', 'f') AND n.nspname !~ '^pg_' AND n.nspname <> 'information_schema' \
            ORDER BY 1, 2, 3, 4";
        for row in self.text(sql, &[&user.name]).await? {
            let (first, second) = (at(&row, 1), at(&row, 2));
            let scope = match at(&row, 0).as_str() {
                "1" => GrantScope::Database { name: first, pattern: false },
                "2" => GrantScope::Schema { name: first },
                _ => GrantScope::Table { schema: first, name: second },
            };
            add(scope, at(&row, 3), yes(&row, 4));
        }
        Ok(out)
    }

    fn flags_sql(flags: UserFlags) -> String {
        let word = |on: bool, name: &str| if on { name.to_string() } else { format!("NO{name}") };
        [word(flags.login, "LOGIN"), word(flags.superuser, "SUPERUSER"), word(flags.create_db, "CREATEDB"), word(flags.create_role, "CREATEROLE")].join(" ")
    }

    pub(super) fn create_user(&self, user: &UserRef, password: bool, flags: UserFlags) -> Result<Vec<String>> {
        self.needs_users()?;
        check_name(&user.name)?;
        let who = self.user_sql(user);
        Ok(vec![match self.engine() {
            Engine::Mysql => {
                check_name(&user.host)?;
                format!("CREATE USER {who}{}", if password { format!(" IDENTIFIED BY {PASSWORD_MARK}") } else { String::new() })
            }
            _ => format!("CREATE ROLE {who} WITH {}{}", Self::flags_sql(flags), if password { format!(" PASSWORD {PASSWORD_MARK}") } else { String::new() }),
        }])
    }

    pub(super) async fn alter_user(&mut self, user: &UserRef, password: bool, flags: Option<UserFlags>) -> Result<Vec<String>> {
        self.needs_users()?;
        let who = self.user_sql(user);
        let mut out = Vec::new();
        if self.engine() == Engine::Mysql {
            if password {
                out.push(format!("ALTER USER {who} IDENTIFIED BY {PASSWORD_MARK}"));
            }
            return Ok(out);
        }
        if let Some(flags) = flags {
            // Only what changes: the server refuses the mere word SUPERUSER from anybody else.
            let known = self.users().await?.into_iter().find(|info| info.user.name == user.name);
            let wanted = Self::flags_sql(flags);
            let before = known.map(|info| Self::flags_sql(info.flags)).unwrap_or_default();
            let changed: Vec<&str> = wanted.split(' ').filter(|word| !before.split(' ').any(|old| old == *word)).collect();
            if !changed.is_empty() {
                out.push(format!("ALTER ROLE {who} WITH {}", changed.join(" ")));
            }
        }
        if password {
            out.push(format!("ALTER ROLE {who} WITH PASSWORD {PASSWORD_MARK}"));
        }
        Ok(out)
    }

    pub(super) fn drop_user(&self, user: &UserRef) -> Result<Vec<String>> {
        self.needs_users()?;
        let kind = if self.engine() == Engine::Mysql { "USER" } else { "ROLE" };
        Ok(vec![format!("DROP {kind} {}", self.user_sql(user))])
    }

    /// GRANT, or REVOKE when `give` is false.
    pub(super) fn privileges(&self, user: &UserRef, scope: &GrantScope, privileges: &[String], give: bool, grantable: bool) -> Result<Vec<String>> {
        self.needs_users()?;
        if privileges.is_empty() {
            return Err(AppError::invalid("choose at least one privilege"));
        }
        let engine = self.engine();
        let words = privileges.iter().map(|privilege| word(privilege)).collect::<Result<Vec<_>>>()?.join(", ");
        let on = match (engine, scope) {
            (Engine::Mysql, GrantScope::Server) => "*.*".to_string(),
            (Engine::Mysql, GrantScope::Database { name, pattern }) => {
                // Unescaped, `_` would also let the user into databases with a similar name.
                let name = if *pattern { name.clone() } else { name.replace('\\', "\\\\").replace('_', "\\_").replace('%', "\\%") };
                format!("{}.*", quote(engine, &name))
            }
            (Engine::Mysql, GrantScope::Table { schema, name }) => qualified(engine, &TableRef { schema: schema.clone(), name: name.clone() }),
            (Engine::Postgres, GrantScope::Database { name, .. }) => format!("DATABASE {}", quote(engine, name)),
            (Engine::Postgres, GrantScope::Schema { name }) => format!("SCHEMA {}", quote(engine, name)),
            (Engine::Postgres, GrantScope::Table { schema, name }) => {
                format!("TABLE {}", qualified(engine, &TableRef { schema: schema.clone(), name: name.clone() }))
            }
            (Engine::Postgres, GrantScope::AllTables { schema }) => format!("ALL TABLES IN SCHEMA {}", quote(engine, schema)),
            _ => return Err(AppError::new("db_not_supported", "this server has no such privileges")),
        };
        let who = self.user_sql(user);
        let mut out = Vec::new();
        if give {
            out.push(format!("GRANT {words} ON {on} TO {who}{}", if grantable { " WITH GRANT OPTION" } else { "" }));
        } else {
            if grantable && engine == Engine::Mysql {
                out.push(format!("REVOKE GRANT OPTION ON {on} FROM {who}"));
            }
            out.push(format!("REVOKE {words} ON {on} FROM {who}"));
        }
        Ok(out)
    }
}
