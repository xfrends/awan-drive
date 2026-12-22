use super::sql::{param, qualified, quote};
use super::*;
use crate::random_hex;
use crate::ssh::SshManager;
use serde_json::Value as Json;
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{ConnectOptions, Connection};
use std::fs;

#[test]
fn statements_are_split_and_classified() {
    let sql = "SELECT ';' AS a; -- note; here\nUPDATE t SET x = 'it''s;' WHERE id = 1;\n/* c; */ DELETE FROM t;\n\
               CREATE FUNCTION f() RETURNS int AS $body$ SELECT 1; $body$ LANGUAGE sql; COMMIT";
    let statements = split_statements(Engine::Postgres, sql);
    assert_eq!(statements.len(), 5, "{statements:?}");
    let kinds: Vec<_> = statements.iter().map(|s| statement_kind(s)).collect();
    assert_eq!(kinds, [StatementKind::Read, StatementKind::Write, StatementKind::Write, StatementKind::Ddl, StatementKind::Finish]);
    assert_eq!(statement_kind("with x as (select 1) select * from x"), StatementKind::Read);
    assert_eq!(statement_kind("WITH d AS (DELETE FROM t RETURNING *) SELECT 1"), StatementKind::Write);
    assert_eq!(statement_kind("EXPLAIN DELETE FROM t"), StatementKind::Read);
    assert_eq!(statement_kind("explain (analyze, buffers) delete from t"), StatementKind::Write);
    assert_eq!(statement_kind("begin"), StatementKind::Begin);
    assert_eq!(statement_kind("START TRANSACTION"), StatementKind::Begin);
    assert_eq!(statement_kind("rollback to savepoint a"), StatementKind::Write);
    assert_eq!(split_statements(Engine::Mysql, "  ;; "), Vec::<String>::new());
}

#[test]
fn identifiers_are_quoted() {
    assert_eq!(quote(Engine::Mysql, "we`ird"), "`we``ird`");
    assert_eq!(quote(Engine::Postgres, "we\"ird"), "\"we\"\"ird\"");
    let table = TableRef { schema: "public".into(), name: "orders".into() };
    assert_eq!(qualified(Engine::Postgres, &table), "\"public\".\"orders\"");
    assert_eq!(param(Engine::Postgres, 2, Some("integer")), "CAST($2 AS integer)");
    assert_eq!(param(Engine::Mysql, 2, Some("int")), "?");
}

fn cell(column: &str, value: Option<&str>) -> CellValue {
    CellValue { column: column.into(), value: value.map(str::to_string) }
}

#[tokio::test]
async fn sqlite_browsing_editing_and_safe_mode() {
    let dir = std::env::temp_dir().join(format!("awan-db-{}", random_hex(6)));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("shop.db");
    {
        let mut conn = SqliteConnectOptions::new().filename(&file).create_if_missing(true).connect().await.unwrap();
        sqlx::raw_sql(
            "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL, price REAL DEFAULT 0, photo BLOB);
             CREATE INDEX items_name ON items(name);
             CREATE TABLE log (line TEXT);
             CREATE VIEW cheap AS SELECT * FROM items WHERE price < 10;
             INSERT INTO items (name, price, photo) VALUES ('apple', 2.5, x'cafe'), ('pear', 12, NULL), ('fig', 7, NULL);",
        )
        .execute(&mut conn)
        .await
        .unwrap();
        conn.close().await.unwrap();
    }

    let ssh = SshManager::new(&dir, None, Box::new(crate::secrets::MemoryStore::default()));
    let connections = DbConnections::new(&dir, Box::new(crate::secrets::MemoryStore::default()));
    let input = |path: &str| DbConnectionInput {
        id: None,
        name: "Shop".into(),
        engine: Engine::Sqlite,
        host: "ignored".into(),
        port: 1,
        username: String::new(),
        database: String::new(),
        path: path.into(),
        ssh_host_id: None,
        tls: Tls::Off,
        secret: None,
    };
    assert!(connections.save(input("relative.db"), &ssh).is_err());
    let saved = connections.save(input(file.to_str().unwrap()), &ssh).unwrap();
    assert_eq!((saved.host.as_str(), saved.port), ("", 0));
    assert_eq!(connections.save(input(file.to_str().unwrap()), &ssh).unwrap_err().code, "db_name_taken");
    let version = test_connection(&ssh, &saved, None, false).await.unwrap();
    assert!(version.starts_with("SQLite "), "{version}");

    let sessions = DbSessions::default();
    let opened = sessions.open(&connections, &ssh, &saved.id, "win", false).await.unwrap();
    let id = opened.session_id.as_str();
    assert_eq!(opened.databases, ["main"]);
    assert!(opened.tx.safe_mode && !opened.tx.open);

    let tables = sessions.tables(id, "main").await.unwrap();
    let names: Vec<_> = tables.iter().map(|t| (t.table.name.as_str(), t.is_view)).collect();
    assert_eq!(names, [("cheap", true), ("items", false), ("log", false)]);
    let items = TableRef { schema: "main".into(), name: "items".into() };

    let structure = sessions.structure(id, &items).await.unwrap();
    let columns: Vec<_> = structure.columns.iter().map(|c| (c.name.as_str(), c.primary_key, c.nullable)).collect();
    assert_eq!(columns, [("id", true, true), ("name", false, false), ("price", false, true), ("photo", false, true)]);
    assert_eq!(structure.columns[2].default.as_deref(), Some("0"));
    assert_eq!(structure.indexes[0].name, "items_name");

    // Paging, order, filter, and how values come out.
    let page = sessions.rows(id, &items, 0, 2, Some(("price".into(), true)), None).await.unwrap();
    assert_eq!(page.columns, ["id", "name", "price", "photo"]);
    assert_eq!(page.rows.len(), 2);
    assert!(page.truncated);
    assert_eq!(page.rows[0][1], Json::String("pear".into()));
    let apple = sessions.rows(id, &items, 0, 50, None, Some("name = 'apple'".into())).await.unwrap();
    assert!(!apple.truncated);
    assert_eq!(apple.rows[0][2], Json::String("2.5".into()));
    assert_eq!(apple.rows[0][3], serde_json::json!({ "binary": 2, "hex": "cafe" }));
    assert_eq!(sessions.rows(id, &items, 0, 50, None, Some("1); DROP TABLE items; --".into())).await.unwrap_err().code, "invalid_input");

    // Safe mode: changes wait in a transaction until committed.
    let tx = sessions.insert(id, &items, &[cell("name", Some("kiwi")), cell("price", None)]).await.unwrap();
    assert_eq!((tx.open, tx.pending), (true, 1));
    let tx = sessions.update(id, &items, &[cell("id", Some("1"))], &[cell("price", Some("3"))]).await.unwrap();
    assert_eq!(tx.pending, 2);
    let gone = sessions.update(id, &items, &[cell("id", Some("99"))], &[cell("price", Some("3"))]).await.unwrap_err();
    assert_eq!(gone.code, "db_row_gone");
    let tx = sessions.delete(id, &items, &[vec![cell("id", Some("2"))], vec![cell("id", Some("3"))]]).await.unwrap();
    assert_eq!(tx.pending, 3);
    // A failing change is undone alone; the transaction goes on.
    let failed = sessions.insert(id, &items, &[cell("name", None)]).await.unwrap_err();
    assert_eq!(failed.code, "db_error");
    let count = |result: &QueryOutcome| result.results[0].rows[0][0].clone();
    let seen = sessions.query(id, "SELECT count(*) FROM items").await.unwrap();
    assert_eq!(count(&seen), Json::String("2".into()));
    assert_eq!(seen.tx.pending, 3);

    // Another connection does not see the pending changes.
    let other = || async {
        let mut conn = SqliteConnectOptions::new().filename(&file).read_only(true).connect().await.unwrap();
        let rows: Vec<(i64,)> = sqlx::query_as("SELECT count(*) FROM items").fetch_all(&mut conn).await.unwrap();
        rows[0].0
    };
    assert_eq!(other().await, 3);
    let tx = sessions.rollback(id).await.unwrap();
    assert_eq!((tx.open, tx.pending), (false, 0));
    assert_eq!(count(&sessions.query(id, "SELECT count(*) FROM items").await.unwrap()), Json::String("3".into()));

    // Written SQL in safe mode, then committed.
    let ran = sessions.query(id, "UPDATE items SET price = price + 1; INSERT INTO log VALUES ('x'); SELECT * FROM log").await.unwrap();
    assert_eq!(ran.results.len(), 3);
    assert_eq!(ran.results[0].rows_affected, Some(3));
    assert_eq!(ran.results[2].rows, [[Json::String("x".into())]]);
    assert_eq!((ran.tx.open, ran.tx.pending), (true, 2));
    let broken = sessions.query(id, "INSERT INTO log VALUES ('y'); SELECT nope FROM log").await.unwrap_err();
    assert_eq!(broken.code, "db_error");
    assert_eq!(sessions.set_safe_mode(id, false).await.unwrap_err().code, "db_tx_open");
    sessions.commit(id).await.unwrap();
    assert_eq!(other().await, 3);
    let logged = sessions.query(id, "SELECT count(*) FROM log").await.unwrap();
    assert_eq!(count(&logged), Json::String("1".into()), "the failed batch left nothing behind");

    // Without safe mode, each change commits at once.
    let tx = sessions.set_safe_mode(id, false).await.unwrap();
    assert!(!tx.safe_mode);
    let tx = sessions.delete(id, &items, &[vec![cell("id", Some("1"))]]).await.unwrap();
    assert_eq!((tx.open, tx.pending), (false, 0));
    assert_eq!(other().await, 2);
    let tx = sessions.query(id, "DELETE FROM log").await.unwrap().tx;
    assert!(!tx.open);

    // The user's own BEGIN/COMMIT is followed.
    let tx = sessions.query(id, "BEGIN; INSERT INTO log VALUES ('z')").await.unwrap().tx;
    assert_eq!((tx.open, tx.pending), (true, 1));
    let tx = sessions.query(id, "COMMIT").await.unwrap().tx;
    assert!(!tx.open);

    assert!(sessions.rows(id, &TableRef { schema: "main".into(), name: "nope".into() }, 0, 10, None, None).await.is_err());
    sessions.close_owned_by("win");
    assert_eq!(sessions.databases(id).await.unwrap_err().code, "db_closed");
    connections.delete(&saved.id).unwrap();
    assert!(connections.list().unwrap().is_empty());
    let _ = fs::remove_dir_all(&dir);
}
