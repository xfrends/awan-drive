//! What a review of the database tools found: one test for each way data, or what an object does,
//! could change without being asked. Run like `tests/db_schema.rs`.

use awan_core::db::*;
use awan_core::error::AppError;
use awan_core::secrets::MemoryStore;
use awan_core::ssh::SshManager;
use std::path::PathBuf;

struct Window {
    sessions: DbSessions,
    id: String,
    engine: Engine,
    schema: String,
    dir: PathBuf,
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn connect(engine: Engine, user: &str, password: &str, host: &str, port: u16, database: &str) -> Window {
    let dir = std::env::temp_dir().join(format!("awan-review-{}", awan_core::random_hex(6)));
    std::fs::create_dir_all(&dir).unwrap();
    let ssh = SshManager::new(&dir, None, Box::new(MemoryStore::default()));
    let connections = DbConnections::new(&dir, Box::new(MemoryStore::default()));
    let file = dir.join("new.db");
    create_sqlite_file(&file).unwrap();
    let input = DbConnectionInput {
        id: None,
        name: "Test".into(),
        engine,
        host: host.into(),
        port,
        username: user.into(),
        database: database.into(),
        path: file.to_str().unwrap().into(),
        ssh_host_id: None,
        tls: Tls::Prefer,
        secret: Some(password.into()),
    };
    let saved = connections.save(input, &ssh).unwrap();
    let sessions = DbSessions::default();
    let id = sessions.open(&connections, &ssh, &saved.id, "w", false).await.unwrap().session_id;
    let schema = match engine {
        Engine::Mysql => database.to_string(),
        Engine::Postgres => "public".into(),
        Engine::Sqlite => "main".into(),
    };
    Window { sessions, id, engine, schema, dir }
}

/// user:password@host:port/database, as the environment gives it.
fn server(engine: Engine) -> Option<(String, String, String, u16, String)> {
    let variable = if engine == Engine::Mysql { "AWAN_TEST_MYSQL" } else { "AWAN_TEST_POSTGRES" };
    let Ok(text) = std::env::var(variable) else {
        eprintln!("{variable} is not set: skipped");
        return None;
    };
    let (login, place) = text.rsplit_once('@').unwrap();
    let ((user, password), (address, database)) = (login.split_once(':').unwrap(), place.split_once('/').unwrap());
    let (host, port) = address.rsplit_once(':').unwrap();
    Some((user.into(), password.into(), host.into(), port.parse().unwrap(), database.into()))
}

/// A window in an empty database of its own, with safe mode off.
async fn fresh(engine: Engine, name: &str) -> Option<Window> {
    let mut window = if engine == Engine::Sqlite {
        connect(engine, "x", "x", "localhost", 1, "").await
    } else {
        let (user, password, host, port, database) = server(engine)?;
        connect(engine, &user, &password, &host, port, &database).await
    };
    window.sessions.set_safe_mode(&window.id, false).await.unwrap();
    if engine != Engine::Sqlite {
        let name = format!("awan_r_{name}");
        window.sql(&format!("DROP DATABASE IF EXISTS {name}")).await;
        window.sql(&format!("CREATE DATABASE {name}")).await;
        window.sessions.use_database(&window.id, &name).await.unwrap();
        if engine == Engine::Mysql {
            window.schema = name;
        }
    }
    Some(window)
}

impl Window {
    fn table(&self, name: &str) -> TableRef {
        TableRef { schema: self.schema.clone(), name: name.into() }
    }

    fn object(&self, kind: ObjectKind, name: &str, detail: &str) -> ObjectInfo {
        ObjectInfo { kind, schema: self.schema.clone(), name: name.into(), detail: detail.into() }
    }

    async fn apply(&self, change: SchemaChange) -> Result<SchemaDone, AppError> {
        let plan = self.sessions.plan(&self.id, change).await?;
        self.sessions.run_plan(&self.id, &plan, None).await.map_err(|err| AppError::new(&err.code, format!("{} in {:#?}", err.detail, plan.statements)))
    }

    /// Open an object, replace `old` by `new` in its SQL, and save it.
    async fn edit(&self, object: &ObjectInfo, old: &str, new: &str) -> Result<SchemaDone, AppError> {
        let source = self.sessions.object_source(&self.id, object).await?;
        assert!(source.contains(old), "{old} is not in {source}");
        self.apply(SchemaChange::SaveObject { object: Some(object.clone()), sql: source.replace(old, new) }).await
    }

    async fn sql(&self, sql: &str) -> Vec<Vec<serde_json::Value>> {
        let ran = self.sessions.query(&self.id, sql).await.unwrap_or_else(|err| panic!("{sql}: {err:?}"));
        ran.results.into_iter().last().map(|result| result.rows).unwrap_or_default()
    }

    async fn value(&self, sql: &str) -> String {
        self.sql(sql).await[0][0].as_str().unwrap_or("NULL").to_string()
    }

    async fn dump_text(&self) -> (PathBuf, String) {
        let path = self.dir.join("dump.sql");
        let done = self.sessions.dump(&self.id, &path, true).await.unwrap();
        assert_eq!(done.skipped, Vec::<String>::new());
        let text = std::fs::read_to_string(&path).unwrap();
        (path, text)
    }

    /// This database, dumped and loaded into a new one.
    async fn restored(&self, name: &str) -> Window {
        let (path, text) = self.dump_text().await;
        let to = fresh(self.engine, name).await.unwrap();
        to.sessions.run_file(&to.id, &path, true).await.unwrap_or_else(|err| panic!("{err:?}\n{text}"));
        to
    }

    /// Drop the database again.
    async fn gone(self) {
        if self.engine == Engine::Sqlite {
            return;
        }
        let sql = if self.engine == Engine::Mysql { "SELECT DATABASE()" } else { "SELECT current_database()" };
        let name = self.value(sql).await;
        self.sessions.set_safe_mode(&self.id, false).await.unwrap();
        self.sessions.use_database(&self.id, if self.engine == Engine::Mysql { "mysql" } else { "postgres" }).await.unwrap();
        self.sql(&format!("DROP DATABASE {name}")).await;
    }
}

fn cell(column: &str, value: &str) -> CellValue {
    CellValue { column: column.into(), value: Some(value.into()) }
}

macro_rules! window {
    ($engine:ident, $name:expr) => {
        match fresh(Engine::$engine, $name).await {
            Some(window) => window,
            None => return,
        }
    };
}

// ---------- Safe mode ----------

#[tokio::test]
#[ignore = "needs a server"]
async fn mariadb_ended_transaction_is_noticed() {
    let w = window!(Mysql, "ended");
    w.sql("CREATE TABLE t (id INT PRIMARY KEY, n INT) ENGINE=InnoDB").await;
    w.sql("INSERT INTO t VALUES (1, 0), (2, 0)").await;
    let t = w.table("t");
    let set = |id: &'static str, n: &'static str| (vec![cell("id", id)], vec![cell("n", n)]);

    // CREATE commits what waits; the statement after it fails.
    w.sessions.set_safe_mode(&w.id, true).await.unwrap();
    let (key, values) = set("1", "1");
    w.sessions.update(&w.id, &t, &key, &values).await.unwrap();
    w.sessions.query(&w.id, "CREATE TABLE x (a INT); SELECT bad").await.unwrap_err();
    let tx = w.sessions.tx(&w.id).await.unwrap();
    assert_eq!((tx.open, tx.pending), (false, 0));
    let (key, values) = set("1", "5");
    assert!(w.sessions.update(&w.id, &t, &key, &values).await.unwrap().open);
    w.sessions.rollback(&w.id).await.unwrap();
    assert_eq!(w.value("SELECT n FROM t WHERE id = 1").await, "1", "the rollback did nothing");

    // So does a procedure that commits.
    w.sql("CREATE PROCEDURE p() BEGIN UPDATE t SET n = 7 WHERE id = 1; COMMIT; END").await;
    w.sessions.update(&w.id, &t, &key, &values).await.unwrap();
    let _ = w.sessions.query(&w.id, "CALL p()").await;
    assert!(!w.sessions.tx(&w.id).await.unwrap().open);
    w.sessions.query(&w.id, "CALL p()").await.unwrap();
    assert!(!w.sessions.tx(&w.id).await.unwrap().open);

    // A deadlock undoes the whole transaction of one side.
    let (user, password, host, port, _) = server(Engine::Mysql).unwrap();
    let other = connect(Engine::Mysql, &user, &password, &host, port, &w.schema).await;
    let ((one, first), (two, second)) = (set("1", "8"), set("2", "9"));
    w.sessions.update(&w.id, &t, &one, &first).await.unwrap();
    other.sessions.update(&other.id, &t, &two, &second).await.unwrap();
    let (mine, theirs) = tokio::join!(w.sessions.update(&w.id, &t, &two, &first), other.sessions.update(&other.id, &t, &one, &second));
    let (lost, error) = if let Err(error) = mine { (&w, error) } else { (&other, theirs.unwrap_err()) };
    assert_eq!(error.code, "db_tx_ended", "{error:?}");
    assert!(!lost.sessions.tx(&lost.id).await.unwrap().open);
    for side in [&w, &other] {
        side.sessions.rollback(&side.id).await.unwrap();
    }
    w.gone().await;
}

#[tokio::test]
#[ignore = "needs a server"]
async fn postgres_failed_reads_keep_the_changes() {
    let w = window!(Postgres, "reads");
    w.sql("CREATE TABLE a (id int PRIMARY KEY, n int)").await;
    let old = w.table("a");
    let design = w.sessions.design(&w.id, &old).await.unwrap();
    w.sessions.set_safe_mode(&w.id, true).await.unwrap();
    w.sessions.insert(&w.id, &old, &[cell("id", "1")]).await.unwrap();
    w.sql("ALTER TABLE a RENAME TO b").await;
    let (s, id) = (&w.sessions, w.id.as_str());
    let key = [cell("id", "1")];
    let file = w.dir.join("cell");
    s.plan(id, SchemaChange::AlterTable { table: old.clone(), design }).await.unwrap_err();
    s.plan(id, SchemaChange::DropTables { tables: vec![TableInfo { table: old.clone(), is_view: false }, TableInfo { table: w.table("b"), is_view: false }] }).await.ok();
    s.design(id, &old).await.unwrap_err();
    s.structure(id, &old).await.unwrap_err();
    s.source(id, &TableInfo { table: old.clone(), is_view: true }).await.unwrap_err();
    s.object_source(id, &w.object(ObjectKind::View, "gone", "")).await.unwrap_err();
    s.save_cell(id, &old, &key, "n", &file).await.unwrap_err();
    s.update(id, &old, &key, &[cell("n", "2")]).await.unwrap_err();
    s.insert_many(id, &old, &["id".into()], &[vec![Some("3".into())]]).await.unwrap_err();
    s.commit(id).await.unwrap();
    assert_eq!(w.value("SELECT count(*) FROM b").await, "1", "the change is gone");

    // The user's own transaction, broken by the user: Commit must not claim it worked.
    s.query(id, "BEGIN; INSERT INTO b VALUES (2, 2); SELECT bad").await.unwrap_err();
    s.commit(id).await.unwrap_err();
    s.rollback(id).await.unwrap();
    w.gone().await;
}

#[tokio::test]
#[ignore = "needs a server"]
async fn postgres_processes_are_read_again() {
    let w = window!(Postgres, "processes");
    w.sql("CREATE TABLE t (a int)").await;
    w.sessions.set_safe_mode(&w.id, true).await.unwrap();
    w.sql("INSERT INTO t VALUES (1)").await;
    w.sessions.processes(&w.id).await.unwrap();
    let (user, password, host, port, _) = server(Engine::Postgres).unwrap();
    let other = connect(Engine::Postgres, &user, &password, &host, port, "awan_r_processes").await;
    let pid = other.value("SELECT pg_backend_pid()").await;
    let now = w.sessions.processes(&w.id).await.unwrap();
    assert!(now.iter().any(|process| process.id == pid), "the list is an old one");
    assert!(now.iter().all(|process| !process.seconds.starts_with('-')), "{now:?}");
    other.sessions.close(&other.id);
    w.sessions.rollback(&w.id).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    w.gone().await;
}

#[tokio::test]
async fn sqlite_running_work_holds_back_quitting() {
    let w = window!(Sqlite, "busy");
    assert_eq!(w.sessions.unfinished(), Unfinished::default());
    let long = w.sessions.query(&w.id, "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT max(i) FROM n");
    let look = async {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let seen = w.sessions.unfinished();
        w.sessions.stop(&w.id).await.unwrap();
        seen
    };
    let (stopped, seen) = tokio::join!(long, look);
    assert_eq!((stopped.unwrap_err().code.as_str(), seen), ("db_stopped", Unfinished { changes: 0, busy: 1 }));
    w.sessions.set_safe_mode(&w.id, true).await.unwrap();
    w.sql("CREATE TABLE t (a)").await;
    assert_eq!(w.sessions.unfinished(), Unfinished { changes: 1, busy: 0 });
}

// ---------- Values ----------

#[tokio::test]
#[ignore = "needs a server"]
async fn postgres_long_text_is_refused() {
    let w = window!(Postgres, "long");
    w.sql("CREATE DOMAIN code AS varchar(5); CREATE DOMAIN inner_code AS code; CREATE TYPE mood AS ENUM ('ok'); CREATE DOMAIN moody AS mood").await;
    w.sql("CREATE TABLE t (id int PRIMARY KEY, v varchar(5), c char(3), b bit(3), d inner_code, m moody, l varchar(5)[], n numeric(6,2), w timestamp(0))").await;
    let t = w.table("t");
    let many = |column: &'static str, value: &'static str| {
        let t = t.clone();
        let w = &w;
        async move { w.sessions.insert_many(&w.id, &t, &["id".into(), column.into()], &[vec![Some("1".into()), Some(value.into())]]).await }
    };
    for (column, long) in [("v", "ABCDEFGH"), ("c", "ABCD"), ("b", "10101"), ("d", "ABCDEFGH"), ("l", "{ABCDEFGH}")] {
        assert!(many(column, long).await.is_err(), "{column} was cut: {:?}", w.sql("SELECT * FROM t").await);
        assert!(w.sessions.insert(&w.id, &t, &[cell("id", "1"), cell(column, long)]).await.is_err(), "{column}");
    }
    let csv = w.dir.join("t.csv");
    std::fs::write(&csv, "id,v\n1,ABCDEFGH\n").unwrap();
    let import = serde_json::json!({ "delimiter": ",", "header": true, "columns": ["id", "v"], "emptyAsNull": [] });
    let import: CsvImport = serde_json::from_value(import).unwrap();
    assert!(w.sessions.import_csv(&w.id, &t, &import, &csv).await.is_err());
    // What fits still goes in, and is found again by its key.
    let fits = [("id", "1"), ("v", "ABCDE"), ("c", "AB"), ("b", "101"), ("d", "x"), ("m", "ok"), ("l", "{a,b}"), ("n", "1.005"), ("w", "2026-01-01 10:00:00")];
    w.sessions.insert(&w.id, &t, &fits.map(|(column, value)| cell(column, value))).await.unwrap();
    // PostgreSQL itself cannot compare a domain over an enum, so `m` is no key.
    for (column, value) in fits[..6].iter().filter(|(column, _)| *column != "m") {
        let changed = w.sessions.update(&w.id, &t, &[cell(column, value)], &[cell("n", "2")]).await;
        assert!(changed.is_ok(), "{column}: {changed:?}");
    }
    w.gone().await;
}

// ---------- Objects ----------

#[tokio::test]
#[ignore = "needs a server"]
async fn postgres_view_options_stay() {
    let w = window!(Postgres, "options");
    w.sql("CREATE TABLE o (id int, n int)").await;
    w.sql("CREATE VIEW v WITH (security_invoker = true, check_option = local) AS SELECT id FROM o WHERE n > 1").await;
    let options = "SELECT array_to_string(reloptions, ' ') FROM pg_class WHERE relname = 'v'";
    let before = w.value(options).await;
    w.edit(&w.object(ObjectKind::View, "v", ""), "n > 1", "n > 2").await.unwrap();
    assert_eq!(w.value(options).await, before);
    let shown = w.sessions.source(&w.id, &TableInfo { table: w.table("v"), is_view: true }).await.unwrap();
    assert!(shown.contains("security_invoker"), "{shown}");
    let to = w.restored("options2").await;
    assert_eq!(to.value(options).await, before);
    to.gone().await;
    w.gone().await;
}

#[tokio::test]
#[ignore = "needs a server"]
async fn postgres_view_loses_a_column() {
    let w = window!(Postgres, "columns");
    w.sql("DROP ROLE IF EXISTS awan_r_reader; CREATE ROLE awan_r_reader").await;
    w.sql("CREATE TABLE c (id int, name text, phone text)").await;
    w.sql("CREATE VIEW v AS SELECT id, name, phone FROM c; GRANT SELECT ON v TO awan_r_reader; COMMENT ON VIEW v IS 'it''s'").await;
    w.sql("CREATE FUNCTION keep() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END; $$").await;
    w.sql("CREATE TRIGGER into_v INSTEAD OF INSERT ON v FOR EACH ROW EXECUTE FUNCTION keep()").await;
    w.edit(&w.object(ObjectKind::View, "v", ""), ",\n    phone", "").await.unwrap();
    assert_eq!(w.value("SELECT count(*) FROM information_schema.columns WHERE table_name = 'v'").await, "2");
    assert_eq!(w.value("SELECT has_table_privilege('awan_r_reader', 'v', 'SELECT')::text || obj_description('v'::regclass)").await, "trueit's");
    assert_eq!(w.value("SELECT count(*) FROM pg_trigger WHERE tgname = 'into_v'").await, "1");

    // A function that returns something else.
    w.sql("CREATE FUNCTION f(a int) RETURNS int LANGUAGE sql AS 'SELECT 1'; REVOKE ALL ON FUNCTION f FROM PUBLIC").await;
    w.edit(&w.object(ObjectKind::Function, "f", "a integer"), "RETURNS integer", "RETURNS bigint").await.unwrap();
    assert_eq!(w.value("SELECT pg_typeof(f(1))::text || has_function_privilege('awan_r_reader', 'f(int)', 'EXECUTE')").await, "bigintfalse");
    // Something depends on it: refused, and nothing is lost.
    w.sql("CREATE VIEW above AS SELECT name FROM v").await;
    w.edit(&w.object(ObjectKind::View, "v", ""), ",\n    name", "").await.unwrap_err();
    assert_eq!(w.value("SELECT count(*) FROM above").await, "0");
    w.sql("DROP VIEW above; DROP VIEW v; DROP ROLE awan_r_reader").await;
    w.gone().await;
}

#[tokio::test]
#[ignore = "needs a server"]
async fn postgres_other_name_leaves_no_double() {
    let w = window!(Postgres, "names");
    w.sql("CREATE FUNCTION f(a int) RETURNS int LANGUAGE sql AS 'SELECT 1'; CREATE FUNCTION taken(a int) RETURNS int LANGUAGE sql AS 'SELECT 2'").await;
    let f = w.object(ObjectKind::Function, "f", "a integer");
    w.edit(&f, "public.f(", "public.taken(").await.unwrap_err();
    assert_eq!(w.value("SELECT f(1)::text || taken(1)::text").await, "12");
    w.edit(&f, "public.f(", "public.g(").await.unwrap();
    assert_eq!(w.value("SELECT string_agg(proname, ',' ORDER BY proname) FROM pg_proc WHERE pronamespace = 'public'::regnamespace").await, "g,taken");
    // Other parameters make another function too.
    w.edit(&w.object(ObjectKind::Function, "g", "a integer"), "a integer", "a integer, b integer").await.unwrap();
    assert_eq!(w.value("SELECT count(*) FROM pg_proc WHERE proname = 'g'").await, "1");
    w.sql("CREATE VIEW v AS SELECT 1 AS a").await;
    w.edit(&w.object(ObjectKind::View, "v", ""), "\"v\"", "\"w\"").await.unwrap();
    assert_eq!(w.value("SELECT string_agg(viewname, ',') FROM pg_views WHERE schemaname = 'public'").await, "w");
    w.gone().await;
}

#[tokio::test]
#[ignore = "needs a server"]
async fn postgres_disabled_trigger_stays_disabled() {
    let w = window!(Postgres, "disabled");
    w.sql("CREATE TABLE o (id int, n int)").await;
    w.sql("CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END; $$").await;
    for (name, state) in [("off", "DISABLE"), ("always", "ENABLE ALWAYS"), ("copy", "ENABLE REPLICA"), ("plain", "ENABLE")] {
        w.sql(&format!("CREATE TRIGGER \"t {name}\" BEFORE INSERT ON o FOR EACH ROW WHEN (new.n > 1) EXECUTE FUNCTION tf(); ALTER TABLE o {state} TRIGGER \"t {name}\"")).await;
    }
    let states = "SELECT string_agg(tgname || tgenabled::text, ',' ORDER BY tgname) FROM pg_trigger WHERE NOT tgisinternal";
    let before = w.value(states).await;
    for name in ["t off", "t always", "t copy", "t plain"] {
        w.edit(&w.object(ObjectKind::Trigger, name, "o"), "> 1", "> 2").await.unwrap();
    }
    assert_eq!(w.value(states).await, before);
    let to = w.restored("disabled2").await;
    assert_eq!(to.value(states).await, before);
    // Under another name it is still off.
    w.edit(&w.object(ObjectKind::Trigger, "t off", "o"), "\"t off\"", "\"t none\"").await.unwrap();
    assert_eq!(w.value("SELECT string_agg(tgname, ',') FROM pg_trigger WHERE tgenabled = 'D'").await, "t none");
    to.gone().await;
    w.gone().await;
}

#[tokio::test]
#[ignore = "needs a server"]
async fn mariadb_bodies_keep_their_settings() {
    let w = window!(Mysql, "settings");
    w.sql("CREATE TABLE o (id INT, n INT)").await;
    w.sql("SET @mode = @@sql_mode, @zone = @@time_zone; SET sql_mode = 'NO_ZERO_DATE', time_zone = '+07:00'").await;
    w.sql("CREATE PROCEDURE p(a INT, b INT) BEGIN IF a || b THEN SELECT 'yes'; ELSE SELECT 'no'; END IF; END").await;
    w.sql("CREATE TRIGGER tr BEFORE INSERT ON o FOR EACH ROW SET NEW.n = 0 || 1").await;
    w.sql("CREATE EVENT e ON SCHEDULE EVERY 1 DAY STARTS '2036-01-01 03:00:00' DISABLE DO DELETE FROM o WHERE id = 1").await;
    w.sql("SET sql_mode = @mode, time_zone = @zone").await;
    let session = "SELECT CONCAT(@@sql_mode, @@time_zone)";
    let before = w.value(session).await;
    let made = "SELECT CONCAT((SELECT sql_mode FROM information_schema.routines WHERE routine_schema = DATABASE()), ' ', \
                       (SELECT sql_mode FROM information_schema.triggers WHERE trigger_schema = DATABASE()), ' ', \
                       (SELECT CONCAT(sql_mode, ' ', time_zone, ' ', starts) FROM information_schema.events WHERE event_schema = DATABASE()))";
    let expected = "NO_ZERO_DATE NO_ZERO_DATE NO_ZERO_DATE +07:00 2036-01-01 03:00:00";
    assert_eq!(w.value(made).await, expected);
    w.edit(&w.object(ObjectKind::Procedure, "p", ""), "'yes'", "'yes!'").await.unwrap();
    w.edit(&w.object(ObjectKind::Trigger, "tr", "o"), "0 ||", "0  ||").await.unwrap();
    w.edit(&w.object(ObjectKind::Event, "e", ""), "id = 1", "id = 2").await.unwrap();
    assert_eq!(w.value(made).await, expected);
    // Also when the edit is refused.
    w.edit(&w.object(ObjectKind::Procedure, "p", ""), "'yes!'", "((").await.unwrap_err();
    assert_eq!(w.value(made).await, expected);
    assert_eq!(w.value(session).await, before, "the window's own settings changed");
    let to = w.restored("settings2").await;
    assert_eq!(to.value(made).await, expected);
    to.gone().await;
    // A new one is made the way the server is set.
    w.apply(SchemaChange::SaveObject { object: None, sql: "CREATE PROCEDURE q() SELECT 1".into() }).await.unwrap();
    assert_eq!(w.value("SELECT sql_mode = @@GLOBAL.sql_mode FROM information_schema.routines WHERE routine_schema = DATABASE() AND routine_name = 'q'").await, "1");
    w.gone().await;
}

#[tokio::test]
#[ignore = "needs a server"]
async fn mariadb_other_name_leaves_no_double() {
    let w = window!(Mysql, "names");
    w.sql("CREATE TABLE o (id INT, n INT); CREATE TABLE `log` (id INT)").await;
    w.sql("CREATE TRIGGER log_price AFTER UPDATE ON o FOR EACH ROW INSERT INTO `log` VALUES (1)").await;
    w.edit(&w.object(ObjectKind::Trigger, "log_price", "o"), "log_price", "log_price_change").await.unwrap();
    let triggers = "SELECT GROUP_CONCAT(trigger_name) FROM information_schema.triggers WHERE trigger_schema = DATABASE()";
    assert_eq!(w.value(triggers).await, "log_price_change");

    w.sql("CREATE FUNCTION f() RETURNS INT DETERMINISTIC RETURN 1").await;
    w.sql("CREATE FUNCTION taken() RETURNS INT DETERMINISTIC RETURN 2").await;
    let f = w.object(ObjectKind::Function, "f", "");
    w.edit(&f, "`f`", "`taken`").await.unwrap_err();
    assert_eq!(w.value("SELECT CONCAT(f(), taken())").await, "12");
    w.edit(&f, "`f`", "g").await.unwrap();
    let names = "SELECT GROUP_CONCAT(routine_name ORDER BY routine_name) FROM information_schema.routines WHERE routine_schema = DATABASE()";
    assert_eq!(w.value(names).await, "g,taken");
    w.gone().await;
}

// ---------- Dumps ----------

#[tokio::test]
#[ignore = "needs a server"]
async fn postgres_dump_keeps_numbering() {
    let w = window!(Postgres, "numbering");
    w.sql("CREATE TABLE a (id bigint GENERATED ALWAYS AS IDENTITY (START WITH 2 INCREMENT BY 2 MAXVALUE 100 CYCLE), n int)").await;
    w.sql("CREATE TABLE b (id int GENERATED BY DEFAULT AS IDENTITY (START WITH 7 MINVALUE 5), n int); CREATE TABLE c (id smallint GENERATED ALWAYS AS IDENTITY, n int)").await;
    w.sql("INSERT INTO a (n) VALUES (1), (2); INSERT INTO c (n) VALUES (1)").await;
    let to = w.restored("numbering2").await;
    let sequences = "SELECT string_agg(concat_ws(' ', sequencename, data_type, start_value, min_value, max_value, increment_by, cycle, last_value), ',' ORDER BY sequencename) FROM pg_sequences";
    assert_eq!(to.value(sequences).await, w.value(sequences).await);
    for (table, next) in [("a", "6"), ("b", "7"), ("c", "2")] {
        assert_eq!(to.value(&format!("INSERT INTO {table} (n) VALUES (3) RETURNING id::text")).await, next, "{table}");
    }
    to.gone().await;
    w.gone().await;
}

#[tokio::test]
#[ignore = "needs a server"]
async fn postgres_dump_keeps_collations() {
    let w = window!(Postgres, "collations");
    w.sql("CREATE SCHEMA other; CREATE COLLATION other.\"No Case\" (provider = icu, locale = 'und-u-ks-level2', deterministic = false)").await;
    w.sql("CREATE COLLATION plain (provider = libc, locale = 'C')").await;
    w.sql("CREATE TABLE t (email text COLLATE other.\"No Case\", b text COLLATE plain, c text COLLATE \"C\")").await;
    w.sql("INSERT INTO t VALUES ('A@b', 'x', 'y')").await;
    let to = w.restored("collations2").await;
    assert_eq!(to.value("SELECT count(*) FROM t WHERE email = 'a@B'").await, "1");
    let again = to.dump_text().await.1;
    assert_eq!(again.replace("collations2", "collations"), w.dump_text().await.1);
    // The designer writes the full name too.
    let mut design = w.sessions.design(&w.id, &w.table("t")).await.unwrap();
    design.columns[0].data_type = "character varying(50)".into();
    w.apply(SchemaChange::AlterTable { table: w.table("t"), design }).await.unwrap();
    assert_eq!(w.value("SELECT count(*) FROM t WHERE email = 'a@B'").await, "1");
    to.gone().await;
    w.gone().await;
}

#[tokio::test]
#[ignore = "needs a server"]
async fn postgres_dump_orders_parts_of_parts() {
    let w = window!(Postgres, "parts");
    w.sql("CREATE TABLE jan (d date NOT NULL, n int)").await;
    w.sql("CREATE TABLE sales (d date NOT NULL, n int) PARTITION BY RANGE (d)").await;
    w.sql("CREATE TABLE y25 PARTITION OF sales FOR VALUES FROM ('2025-01-01') TO ('2026-01-01') PARTITION BY RANGE (d)").await;
    w.sql("ALTER TABLE y25 ATTACH PARTITION jan FOR VALUES FROM ('2025-01-01') TO ('2025-02-01')").await;
    w.sql("INSERT INTO sales VALUES ('2025-01-05', 1)").await;
    let to = w.restored("parts2").await;
    assert_eq!(to.value("SELECT count(*) FROM jan").await, "1");
    to.gone().await;
    w.gone().await;
}

#[tokio::test]
async fn sqlite_dump_survives_comments_and_columns_named_end() {
    let w = window!(Sqlite, "comments");
    w.sql("CREATE TABLE slots (id INTEGER PRIMARY KEY, \"end\" INT); CREATE TABLE log (id INT, \"end\" INT); CREATE TABLE queue (a)").await;
    let file = w.dir.join("make.sql");
    let sql = "CREATE VIEW active AS SELECT * FROM slots WHERE id = 1 -- only current ones\n;\n\
               CREATE INDEX i ON slots (id) /* x */ -- y\n;\n\
               CREATE TRIGGER t AFTER UPDATE ON slots BEGIN UPDATE log SET end = new.end WHERE id = new.id; DELETE FROM queue; END;\n";
    std::fs::write(&file, sql).unwrap();
    w.sessions.run_file(&w.id, &file, true).await.unwrap();
    let to = w.restored("comments2").await;
    assert_eq!(to.value("SELECT count(*) FROM sqlite_master WHERE type IN ('view', 'index', 'trigger')").await, "3");
    to.sql("INSERT INTO slots VALUES (1, 1); INSERT INTO log VALUES (1, 1); INSERT INTO queue VALUES (1); UPDATE slots SET \"end\" = 9").await;
    assert_eq!(to.value("SELECT \"end\" || (SELECT count(*) FROM queue) FROM log").await, "90");
}

// ---------- Tables ----------

#[tokio::test]
#[ignore = "needs a server"]
async fn postgres_copy_counts_for_itself() {
    let w = window!(Postgres, "serial");
    w.sql("CREATE TABLE orders (id serial PRIMARY KEY, n int); INSERT INTO orders (n) VALUES (1), (2), (3)").await;
    for (copy, with_rows, next) in [("orders_copy", true, "4"), ("orders_bare", false, "1")] {
        w.apply(SchemaChange::CopyTable { table: w.table("orders"), new_name: copy.into(), with_rows }).await.unwrap();
        assert_eq!(w.value(&format!("INSERT INTO {copy} (n) VALUES (9) RETURNING id::text")).await, next);
    }
    assert_eq!(w.value("INSERT INTO orders (n) VALUES (9) RETURNING id::text").await, "4");
    w.apply(SchemaChange::DropTables { tables: vec![TableInfo { table: w.table("orders"), is_view: false }] }).await.unwrap();
    w.sql("INSERT INTO orders_copy (n) VALUES (1)").await;
    w.gone().await;
}

#[tokio::test]
#[ignore = "needs a server"]
async fn mariadb_copy_keeps_number_zero() {
    let w = window!(Mysql, "zero");
    w.sql("CREATE TABLE c (id INT AUTO_INCREMENT PRIMARY KEY, n VARCHAR(9)); INSERT INTO c VALUES (1, 'a'), (2, 'b'), (3, 'none'); UPDATE c SET id = 0 WHERE id = 3").await;
    let before = w.value("SELECT @@sql_mode").await;
    w.apply(SchemaChange::CopyTable { table: w.table("c"), new_name: "d".into(), with_rows: true }).await.unwrap();
    assert_eq!(w.value("SELECT GROUP_CONCAT(id, n ORDER BY id) FROM d").await, "0none,1a,2b");
    assert_eq!(w.value("SELECT @@sql_mode").await, before);
    w.gone().await;
}

#[tokio::test]
async fn sqlite_designer_takes_comments_and_computed_defaults() {
    let w = window!(Sqlite, "designer");
    for (name, column) in [("a", "status INT CHECK (status IN (1, 2) /* open, closed */ AND -- one\n status <> '--')"), ("b", "made INT DEFAULT ((strftime('%s','now')) * (1000))")] {
        w.sql(&format!("CREATE TABLE {name} (id INTEGER PRIMARY KEY, n INT, {column})")).await;
        let mut design = w.sessions.design(&w.id, &w.table(name)).await.unwrap();
        design.columns[1].data_type = "TEXT".into();
        w.apply(SchemaChange::AlterTable { table: w.table(name), design }).await.unwrap_or_else(|err| panic!("{name}: {err:?}"));
        w.sql(&format!("INSERT INTO {name} (n) VALUES ('x')")).await;
    }
    assert!(w.sessions.query(&w.id, "INSERT INTO a (status) VALUES (3)").await.is_err());
    assert_eq!(w.value("SELECT made > 1000000000000 FROM b").await, "1");
}

// ---------- Users ----------

#[tokio::test]
#[ignore = "needs a server"]
async fn postgres_flags_without_superuser() {
    let w = window!(Postgres, "flags");
    w.sql("DROP ROLE IF EXISTS awan_r_small; DROP ROLE IF EXISTS awan_r_admin").await;
    w.sql("CREATE ROLE awan_r_admin LOGIN CREATEROLE CREATEDB PASSWORD 'x'").await;
    let (_, _, host, port, _) = server(Engine::Postgres).unwrap();
    let admin = connect(Engine::Postgres, "awan_r_admin", "x", &host, port, "postgres").await;
    admin.sessions.set_safe_mode(&admin.id, false).await.unwrap();
    admin.sql("CREATE ROLE awan_r_small LOGIN").await;
    let user = UserRef { name: "awan_r_small".into(), host: String::new() };
    let flags = UserFlags { login: true, create_db: true, ..Default::default() };
    admin.apply(SchemaChange::AlterUser { user: user.clone(), password: false, flags: Some(flags) }).await.unwrap();
    assert_eq!(admin.sessions.users(&admin.id).await.unwrap().into_iter().find(|info| info.user == user).unwrap().flags, flags);
    admin.sessions.close(&admin.id);
    w.sql("DROP ROLE awan_r_small; DROP ROLE awan_r_admin").await;
    w.gone().await;
}

#[tokio::test]
#[ignore = "needs a server"]
async fn mariadb_every_listed_privilege_can_be_revoked() {
    let w = window!(Mysql, "revoke");
    let user = UserRef { name: "awan_r_all".into(), host: "%".into() };
    w.sql("DROP USER IF EXISTS awan_r_all").await;
    w.sql("CREATE USER awan_r_all; GRANT ALL PRIVILEGES ON *.* TO awan_r_all").await;
    for grant in w.sessions.grants(&w.id, &user).await.unwrap() {
        w.apply(SchemaChange::Revoke { user: user.clone(), scope: grant.scope, privileges: grant.privileges, grantable: grant.grantable }).await.unwrap();
    }
    assert_eq!(w.sessions.grants(&w.id, &user).await.unwrap(), []);
    w.sql("DROP USER awan_r_all").await;
    w.gone().await;
}
