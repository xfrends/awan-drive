//! Creating, changing and dropping databases and tables. SQLite runs always; MariaDB and
//! PostgreSQL need a server, given the same way as in `tests/db.rs`, whose user may also create
//! databases:
//!
//! ```text
//! AWAN_TEST_MYSQL=... AWAN_TEST_POSTGRES=... cargo test -p awan-core --test db_schema -- --include-ignored
//! ```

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

async fn window(engine: Engine, server: Option<&str>) -> Window {
    let dir = std::env::temp_dir().join(format!("awan-schema-{}", awan_core::random_hex(6)));
    std::fs::create_dir_all(&dir).unwrap();
    let ssh = SshManager::new(&dir, None, Box::new(MemoryStore::default()));
    let connections = DbConnections::new(&dir, Box::new(MemoryStore::default()));
    let file = dir.join("new.db");
    create_sqlite_file(&file).unwrap();
    assert_eq!(create_sqlite_file(&file).unwrap_err().code, "file_exists");
    // user:password@host:port/database
    let (login, place) = server.unwrap_or("x:x@localhost:1/").rsplit_once('@').unwrap();
    let ((user, password), (address, database)) = (login.split_once(':').unwrap(), place.split_once('/').unwrap());
    let (host, port) = address.rsplit_once(':').unwrap();
    let input = DbConnectionInput {
        id: None,
        name: "Test".into(),
        engine,
        host: host.into(),
        port: port.parse().unwrap(),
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

impl Window {
    fn table(&self, name: &str) -> TableRef {
        TableRef { schema: self.schema.clone(), name: name.into() }
    }

    async fn apply(&self, change: SchemaChange) -> Result<SchemaDone, AppError> {
        let plan = self.sessions.plan(&self.id, change).await?;
        self.sessions.run_plan(&self.id, &plan, None).await.map_err(|err| AppError::new(&err.code, format!("{} in {:#?}", err.detail, plan.statements)))
    }

    async fn sql(&self, sql: &str) -> Vec<Vec<serde_json::Value>> {
        let ran = self.sessions.query(&self.id, sql).await.unwrap_or_else(|err| panic!("{sql}: {err:?}"));
        ran.results.into_iter().last().map(|result| result.rows).unwrap_or_default()
    }

    async fn value(&self, sql: &str) -> String {
        self.sql(sql).await[0][0].as_str().unwrap_or("NULL").to_string()
    }

    async fn names(&self) -> Vec<String> {
        let tables = self.sessions.tables(&self.id, &self.schema).await.unwrap();
        tables.into_iter().map(|table| table.table.name).filter(|name| ["awan_parent", "awan_child", "awan_kid", "awan_copy", "awan_seen"].contains(&name.as_str())).collect()
    }

    async fn design(&self, name: &str) -> TableDesign {
        self.sessions.design(&self.id, &self.table(name)).await.unwrap()
    }

    /// Change a table and check that loading it again finds nothing left to change.
    async fn alter(&self, name: &str, change: impl FnOnce(&mut TableDesign)) -> Result<SchemaDone, AppError> {
        let mut design = self.design(name).await;
        change(&mut design);
        let now = design.name.clone();
        let done = self.apply(SchemaChange::AlterTable { table: self.table(name), design }).await?;
        let design = self.design(&now).await;
        let plan = self.sessions.plan(&self.id, SchemaChange::AlterTable { table: self.table(&now), design }).await?;
        assert_eq!(plan.statements, Vec::<String>::new());
        Ok(done)
    }
}

fn column(name: &str, data_type: &str) -> ColumnDesign {
    ColumnDesign { name: name.into(), data_type: data_type.into(), nullable: true, ..Default::default() }
}

fn index(name: &str, columns: &[&str], unique: bool) -> IndexDesign {
    IndexDesign { name: name.into(), columns: columns.iter().map(|c| c.to_string()).collect(), unique, ..Default::default() }
}

async fn tables_life(w: &Window) {
    let engine = w.engine;
    w.sessions.set_safe_mode(&w.id, false).await.unwrap();
    w.sql("DROP VIEW IF EXISTS awan_seen; DROP TABLE IF EXISTS awan_child; DROP TABLE IF EXISTS awan_kid; DROP TABLE IF EXISTS awan_copy; DROP TABLE IF EXISTS awan_parent").await;

    // Create: identity, defaults, comments, an index, then a child with a foreign key and a check.
    let id_type = if engine == Engine::Sqlite { "INTEGER" } else { "bigint" };
    let id_column = ColumnDesign { auto_increment: true, nullable: false, ..column("id", id_type) };
    let comment = if engine == Engine::Sqlite { "" } else { "it's a \\ name" };
    let parent = TableDesign {
        schema: w.schema.clone(),
        name: "awan_parent".into(),
        comment: comment.into(),
        columns: vec![
            id_column.clone(),
            ColumnDesign { nullable: false, default: Some("'it''s'".into()), comment: comment.into(), ..column("name", "varchar(40)") },
            ColumnDesign { default: Some("0".into()), ..column("price", "decimal(10,2)") },
            ColumnDesign { default: Some("CURRENT_TIMESTAMP".into()), ..column("made", "timestamp") },
        ],
        primary_key: vec!["id".into()],
        indexes: vec![index("awan_parent_name", &["name", "price"], false)],
        ..Default::default()
    };
    w.apply(SchemaChange::CreateTable { design: parent }).await.unwrap();
    let child = TableDesign {
        schema: w.schema.clone(),
        name: "awan_child".into(),
        columns: vec![id_column, column("parent_id", id_type), ColumnDesign { nullable: false, ..column("qty", "int") }],
        primary_key: vec!["id".into()],
        foreign_keys: vec![ForeignKeyDesign {
            name: if engine == Engine::Sqlite { "" } else { "awan_child_parent" }.into(),
            columns: vec!["parent_id".into()],
            ref_schema: w.schema.clone(),
            ref_table: "awan_parent".into(),
            ref_columns: vec!["id".into()],
            on_delete: "CASCADE".into(),
            on_update: "NO ACTION".into(),
            ..Default::default()
        }],
        checks: vec![CheckDesign { name: "awan_qty".into(), expression: "qty > 0".into(), ..Default::default() }],
        ..Default::default()
    };
    w.apply(SchemaChange::CreateTable { design: child }).await.unwrap();
    w.sql("INSERT INTO awan_parent (price) VALUES (2.5); INSERT INTO awan_parent (name, price) VALUES ('pear', 3)").await;
    w.sql("INSERT INTO awan_child (parent_id, qty) VALUES (1, 5), (2, 6)").await;
    assert_eq!(w.value("SELECT name FROM awan_parent WHERE id = 1").await, "it's");
    let loaded = w.design("awan_child").await;
    assert_eq!((loaded.foreign_keys.len(), loaded.checks.len()), (1, 1), "{loaded:#?}");
    assert_eq!(loaded.foreign_keys[0].on_delete, "CASCADE");
    let loaded = w.design("awan_parent").await;
    assert_eq!(loaded.comment, comment);
    assert_eq!(loaded.columns[1].comment, comment);
    assert!(loaded.columns[0].auto_increment && !loaded.columns[1].nullable);
    assert_eq!(loaded.indexes[0].columns, ["name", "price"]);
    w.sql("CREATE VIEW awan_seen AS SELECT id FROM awan_parent").await;

    // Rename a column (the index follows), then everything else at once.
    w.alter("awan_parent", |d| {
        d.columns[1].name = "title".into();
        d.indexes[0].columns[0] = "title".into();
    })
    .await
    .unwrap();
    w.alter("awan_parent", |d| {
        d.columns[1].data_type = if engine == Engine::Postgres { "character varying(80)" } else { "varchar(80)" }.into();
        d.columns[1].default = Some("'none'".into());
        d.columns[2].nullable = false;
        d.columns.remove(3);
        d.columns.push(ColumnDesign { nullable: false, default: Some("7".into()), ..column("stock", "int") });
        d.indexes = vec![index("awan_parent_title", &["title"], true)];
        d.checks.push(CheckDesign { name: "awan_price".into(), expression: "price >= 0".into(), ..Default::default() });
    })
    .await
    .unwrap();
    assert_eq!(w.value("SELECT stock FROM awan_parent WHERE title = 'pear'").await, "7");
    // Rebuilding the parent (SQLite) must not have cascaded to the children.
    assert_eq!(w.value("SELECT count(*) FROM awan_child").await, "2");
    assert!(w.sessions.query(&w.id, "INSERT INTO awan_parent (title, price) VALUES ('bad', -1)").await.is_err());
    assert!(w.sessions.query(&w.id, "INSERT INTO awan_parent (title, price) VALUES ('pear', 1)").await.is_err());
    assert_eq!(w.value("SELECT count(*) FROM awan_seen").await, "2");
    if engine == Engine::Mysql {
        w.alter("awan_parent", |d| d.columns.swap(1, 3)).await.unwrap();
        let order: Vec<String> = w.design("awan_parent").await.columns.into_iter().map(|c| c.name).collect();
        assert_eq!(order, ["id", "stock", "price", "title"]);
    }
    // The foreign key changes under the same name; the numbering goes on.
    w.alter("awan_child", |d| d.foreign_keys[0].on_delete = "SET NULL".into()).await.unwrap();
    w.sql("DELETE FROM awan_parent WHERE id = 2").await;
    assert_eq!(w.value("SELECT parent_id FROM awan_child WHERE qty = 6").await, "NULL");

    // What does not fit is refused by the server and changes nothing.
    let failed = w.alter("awan_child", |d| d.columns[1].nullable = false).await.unwrap_err();
    assert!(matches!(failed.code.as_str(), "db_error" | "db_partly_done"), "{failed:?}");
    assert_eq!(w.value("SELECT count(*) FROM awan_child").await, "2");

    // Copies.
    w.apply(SchemaChange::CopyTable { table: w.table("awan_child"), new_name: "awan_copy".into(), with_rows: true }).await.unwrap();
    assert_eq!(w.value("SELECT count(*) FROM awan_copy").await, "2");
    w.sql("INSERT INTO awan_copy (qty) VALUES (9)").await;
    assert_eq!(w.value("SELECT max(id) FROM awan_copy").await, "3");

    // The source names the table; a view has one too.
    let info = |name: &str, is_view| TableInfo { table: w.table(name), is_view };
    assert!(w.sessions.source(&w.id, &info("awan_child", false)).await.unwrap().contains("FOREIGN KEY"));
    assert!(w.sessions.source(&w.id, &info("awan_seen", true)).await.unwrap().contains("awan_parent"));

    // Rename, empty, drop (parent listed first: the order is worked out).
    w.apply(SchemaChange::RenameTable { table: w.table("awan_child"), new_name: "awan_kid".into() }).await.unwrap();
    w.apply(SchemaChange::EmptyTables { tables: vec![w.table("awan_copy")] }).await.unwrap();
    assert_eq!(w.value("SELECT count(*) FROM awan_copy").await, "0");

    // Safe mode: rolled back where the server can; refused with changes waiting where it cannot.
    w.sessions.set_safe_mode(&w.id, true).await.unwrap();
    let drop_copy = || SchemaChange::DropTables { tables: vec![info("awan_copy", false)] };
    if engine == Engine::Mysql {
        w.sql("INSERT INTO awan_kid (qty) VALUES (1)").await;
        assert_eq!(w.apply(drop_copy()).await.unwrap_err().code, "db_tx_open");
        w.sessions.rollback(&w.id).await.unwrap();
    } else {
        let done = w.apply(drop_copy()).await.unwrap();
        assert_eq!((done.tx.open, done.tx.pending), (true, 1));
        assert!(!w.names().await.contains(&"awan_copy".to_string()));
        w.sessions.rollback(&w.id).await.unwrap();
    }
    assert!(w.names().await.contains(&"awan_copy".to_string()));
    w.sessions.set_safe_mode(&w.id, false).await.unwrap();
    let all = vec![info("awan_parent", false), info("awan_kid", false), info("awan_copy", false), info("awan_seen", true)];
    w.apply(SchemaChange::DropTables { tables: all }).await.unwrap();
    assert_eq!(w.names().await, Vec::<String>::new());
}

fn cell(column: &str, value: &str) -> CellValue {
    CellValue { column: column.into(), value: Some(value.into()) }
}

/// Views, routines, triggers, events and sequences: made, listed, edited, broken, dropped.
async fn objects_life(w: &Window) {
    let engine = w.engine;
    w.sessions.set_safe_mode(&w.id, false).await.unwrap();
    w.sql("DROP VIEW IF EXISTS awan_ov; DROP VIEW IF EXISTS awan_ov2").await;
    w.sql("DROP TABLE IF EXISTS awan_o").await;
    w.sql("CREATE TABLE awan_o (id INT PRIMARY KEY, n INT)").await;
    w.sql("INSERT INTO awan_o VALUES (1, 10)").await;
    let database = if engine == Engine::Postgres { "postgres" } else { &w.schema };
    let find = |name: &'static str| async move { w.sessions.objects(&w.id, database).await.unwrap().into_iter().find(|o| o.name == name) };
    let view = |name: &str| ObjectInfo { kind: ObjectKind::View, schema: w.schema.clone(), name: name.into(), detail: String::new() };

    // (kind, name, first definition, what to replace in it, by what)
    let mut cases = vec![("awan_ov", "CREATE VIEW awan_ov AS SELECT id FROM awan_o WHERE n > 5;", "5", "7")];
    match engine {
        Engine::Mysql => cases.extend([
            ("awan_of", "CREATE FUNCTION awan_of(a INT) RETURNS INT DETERMINISTIC BEGIN DECLARE x INT; SET x = a + 1; RETURN x; END", "a + 1", "a + 2"),
            ("awan_op", "CREATE PROCEDURE awan_op(IN a INT, OUT b INT) BEGIN SET b = a; SET b = b + 1; END;", "b + 1", "b + 2"),
            ("awan_ot", "CREATE TRIGGER awan_ot BEFORE INSERT ON awan_o FOR EACH ROW BEGIN SET NEW.n = 1; SET NEW.n = NEW.n + 1; END", "NEW.n + 1", "NEW.n + 2"),
            ("awan_oe", "CREATE EVENT awan_oe ON SCHEDULE EVERY 1 DAY DISABLE DO DELETE FROM awan_o WHERE id = 0", "id = 0", "id = 99"),
        ]),
        Engine::Postgres => cases.extend([
            ("awan_of", "CREATE FUNCTION awan_of(a int, b text DEFAULT 'x,y') RETURNS int LANGUAGE plpgsql AS $$ BEGIN a := a + 1; RETURN a; END; $$", "a + 1", "a + 2"),
            ("awan_op", "CREATE PROCEDURE awan_op(a int) LANGUAGE sql AS $$ DELETE FROM awan_o WHERE id = a; $$", "id = a", "id = -a"),
            ("awan_om", "CREATE MATERIALIZED VIEW awan_om AS SELECT id FROM awan_o WHERE n > 5", "5", "7"),
            ("awan_os", "CREATE SEQUENCE awan_os", "INCREMENT BY 1", "INCREMENT BY 5"),
        ]),
        Engine::Sqlite => cases.push(("awan_ot", "CREATE TRIGGER awan_ot AFTER INSERT ON awan_o BEGIN UPDATE awan_o SET n = 1; SELECT 1; END;", "n = 1", "n = 2")),
    }
    if engine == Engine::Postgres {
        w.sql("DROP FUNCTION IF EXISTS awan_tf CASCADE; CREATE FUNCTION awan_tf() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END; $$").await;
        cases.push(("awan_ot", "CREATE TRIGGER awan_ot BEFORE INSERT ON awan_o FOR EACH ROW EXECUTE FUNCTION awan_tf()", "BEFORE", "AFTER"));
    }
    for (name, sql, old, new) in cases {
        if let Some(left) = find(name).await {
            w.apply(SchemaChange::DropObjects { objects: vec![left] }).await.unwrap();
        }
        w.apply(SchemaChange::SaveObject { object: None, sql: sql.into() }).await.unwrap();
        let object = if name == "awan_ov" { view(name) } else { find(name).await.unwrap_or_else(|| panic!("{name} is not listed")) };
        if name == "awan_om" {
            w.sql("CREATE UNIQUE INDEX awan_om_i ON awan_om (id)").await;
        }
        let source = w.sessions.object_source(&w.id, &object).await.unwrap();
        assert!(source.contains(old), "{source}");
        let save = |sql: String| SchemaChange::SaveObject { object: Some(object.clone()), sql };
        w.apply(save(source.replacen(old, new, 1))).await.unwrap_or_else(|err| panic!("{name}: {err:?}"));
        let edited = w.sessions.object_source(&w.id, &object).await.unwrap();
        assert!(edited.contains(new), "{edited}");
        // A broken edit leaves the object as it was.
        assert!(w.apply(save(edited.replacen(new, "((", 1))).await.is_err(), "{name}");
        assert_eq!(w.sessions.object_source(&w.id, &object).await.unwrap(), edited);
        if name == "awan_om" {
            assert_eq!(w.value("SELECT count(*) FROM pg_indexes WHERE indexname = 'awan_om_i'").await, "1");
            w.apply(SchemaChange::RefreshView { object: object.clone() }).await.unwrap();
            let info = TableInfo { table: w.table("awan_om"), is_view: true };
            assert!(w.sessions.source(&w.id, &info).await.unwrap().starts_with("CREATE MATERIALIZED VIEW"));
        }
        let renamable = engine == Engine::Postgres || (engine == Engine::Mysql && matches!(object.kind, ObjectKind::View | ObjectKind::Event));
        let renamed = ObjectInfo { name: format!("{name}2"), ..object.clone() };
        let rename = w.apply(SchemaChange::RenameObject { object: object.clone(), new_name: renamed.name.clone() }).await;
        assert_eq!(rename.is_ok(), renamable, "{name}: {rename:?}");
        let last = if renamable { renamed } else { object };
        w.apply(SchemaChange::DropObjects { objects: vec![last.clone()] }).await.unwrap();
        assert!(w.sessions.object_source(&w.id, &last).await.is_err());
    }
    w.sql("DROP TABLE awan_o").await;
}

/// Stopping a slow query keeps the session usable, and what safe mode was holding.
async fn stop_life(w: &Window) {
    let slow = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000000000) SELECT count(*) FROM n";
    let (slow, slow_write) = match w.engine {
        Engine::Mysql => ("SELECT count(*) FROM information_schema.columns a, information_schema.columns b, information_schema.columns c", "INSERT INTO awan_s SELECT 5 FROM information_schema.columns a, information_schema.columns b, information_schema.columns c".to_string()),
        Engine::Postgres => ("SELECT pg_sleep(60)", "INSERT INTO awan_s SELECT 5 FROM pg_sleep(60)".into()),
        Engine::Sqlite => (slow, format!("INSERT INTO awan_s {slow}")),
    };
    w.sessions.set_safe_mode(&w.id, false).await.unwrap();
    w.sql("DROP TABLE IF EXISTS awan_s").await;
    w.sql("CREATE TABLE awan_s (id INT)").await;
    w.sessions.set_safe_mode(&w.id, true).await.unwrap();
    assert!(!w.sessions.stop(&w.id).await.unwrap(), "nothing is running");
    w.sql("INSERT INTO awan_s VALUES (1)").await;
    for sql in [slow, &slow_write] {
        let started = std::time::Instant::now();
        let stop = async {
            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            w.sessions.stop(&w.id).await.unwrap()
        };
        let (ran, stopped) = tokio::join!(w.sessions.query(&w.id, sql), stop);
        assert!(stopped, "{sql}");
        assert_eq!(ran.unwrap_err().code, "db_stopped", "{sql}");
        assert!(started.elapsed().as_secs() < 10, "{sql}");
        let tx = w.sessions.tx(&w.id).await.unwrap();
        let left = w.value("SELECT count(*) FROM awan_s").await;
        // What the state says is what the server has.
        assert_eq!((tx.open, tx.pending.to_string()), (left == "1", left.clone()), "{sql}");
        if w.engine != Engine::Sqlite || sql == slow {
            assert_eq!(left, "1", "{sql}");
        }
    }
    w.sessions.rollback(&w.id).await.unwrap();
    w.sql("INSERT INTO awan_s VALUES (2)").await;
    w.sessions.commit(&w.id).await.unwrap();
    assert_eq!(w.value("SELECT count(*) FROM awan_s").await, "1");
    let database = if w.engine == Engine::Postgres { "postgres" } else { &w.schema };
    let columns = w.sessions.columns(&w.id, database).await.unwrap();
    assert_eq!(columns.iter().find(|each| each.table.name == "awan_s").unwrap().columns, ["id"]);
    w.sessions.set_safe_mode(&w.id, false).await.unwrap();
    w.sql("DROP TABLE awan_s").await;
}

async fn rows_life(w: &Window) {
    w.sessions.set_safe_mode(&w.id, false).await.unwrap();
    let blob = if w.engine == Engine::Postgres { "BYTEA" } else { "BLOB" };
    w.sql("DROP TABLE IF EXISTS awan_r").await;
    w.sql(&format!("CREATE TABLE awan_r (id INT PRIMARY KEY, name VARCHAR(20) NOT NULL, made DATE, photo {blob})")).await;
    let table = w.table("awan_r");
    let columns = ["id", "name", "made"].map(String::from);
    let row = |id: usize| vec![Some(id.to_string()), Some(format!("n'{id}")), id.is_multiple_of(2).then(|| "2026-01-02".to_string())];
    let rows: Vec<_> = (1..=1000).map(row).collect();
    w.sessions.insert_many(&w.id, &table, &columns, &rows).await.unwrap();
    assert_eq!(w.value("SELECT count(*) FROM awan_r WHERE made IS NULL").await, "500");
    // One bad row, and none are added.
    let bad = vec![row(1001), row(1)];
    assert!(w.sessions.insert_many(&w.id, &table, &columns, &bad).await.is_err());
    assert_eq!(w.value("SELECT count(*) FROM awan_r").await, "1000");
    let keys = vec![vec![cell("id", "1")], vec![cell("id", "2")]];
    w.sessions.update_many(&w.id, &table, &keys, &[cell("name", "same")]).await.unwrap();
    assert_eq!(w.value("SELECT count(*) FROM awan_r WHERE name = 'same'").await, "2");
    let gone = vec![vec![cell("id", "3")], vec![cell("id", "9999")]];
    assert_eq!(w.sessions.update_many(&w.id, &table, &gone, &[cell("name", "x")]).await.unwrap_err().code, "db_row_gone");
    assert_eq!(w.value("SELECT count(*) FROM awan_r WHERE name = 'x'").await, "0");

    let bytes: Vec<u8> = (0..70_000u32).map(|n| (n % 256) as u8).take(60_000).collect();
    let (from, to) = (w.dir.join("in.bin"), w.dir.join("out.bin"));
    std::fs::write(&from, &bytes).unwrap();
    w.sessions.load_cell(&w.id, &table, &[cell("id", "1")], "photo", &from).await.unwrap();
    assert_eq!(w.sessions.save_cell(&w.id, &table, &[cell("id", "1")], "photo", &to).await.unwrap(), 60_000);
    assert!(std::fs::read(&to).unwrap() == bytes);
    w.sessions.save_cell(&w.id, &table, &[cell("id", "1")], "name", &to).await.unwrap();
    assert_eq!(std::fs::read(&to).unwrap(), b"same");
    assert_eq!(w.sessions.save_cell(&w.id, &table, &[cell("id", "2")], "photo", &to).await.unwrap_err().code, "invalid_input");
    w.sql("DROP TABLE awan_r").await;
}

async fn users_life(w: &Window) {
    w.sessions.set_safe_mode(&w.id, false).await.unwrap();
    let mysql = w.engine == Engine::Mysql;
    let user = UserRef { name: "awan_o'user".into(), host: if mysql { "%".into() } else { String::new() } };
    let exists = || async { w.sessions.users(&w.id).await.unwrap().iter().any(|info| info.user == user) };
    if exists().await {
        w.apply(SchemaChange::DropUser { user: user.clone() }).await.unwrap();
    }
    let flags = UserFlags { login: true, create_db: true, ..Default::default() };
    let plan = w.sessions.plan(&w.id, SchemaChange::CreateUser { user: user.clone(), password: true, flags }).await.unwrap();
    assert!(plan.statements[0].contains(PASSWORD_MARK));
    w.sessions.run_plan(&w.id, &plan, Some("pa'ss\\1")).await.unwrap();
    assert!(exists().await);
    if !mysql {
        assert_eq!(w.sessions.users(&w.id).await.unwrap().iter().find(|info| info.user == user).unwrap().flags, flags);
        w.apply(SchemaChange::AlterUser { user: user.clone(), password: false, flags: Some(UserFlags { login: true, ..Default::default() }) }).await.unwrap();
    }
    let plan = w.sessions.plan(&w.id, SchemaChange::AlterUser { user: user.clone(), password: true, flags: None }).await.unwrap();
    w.sessions.run_plan(&w.id, &plan, Some("o'ther\\2")).await.unwrap();

    w.sql("DROP TABLE IF EXISTS awan_g").await;
    w.sql("CREATE TABLE awan_g (id INT PRIMARY KEY)").await;
    let words = |list: &[&str]| list.iter().map(|word| word.to_string()).collect::<Vec<_>>();
    let mut wanted = vec![(GrantScope::Table { schema: w.schema.clone(), name: "awan_g".into() }, words(&["INSERT", "SELECT"]), true)];
    if mysql {
        wanted.push((GrantScope::Server, words(&["PROCESS"]), false));
        wanted.push((GrantScope::Database { name: "awan_x".into(), pattern: false }, words(&["SELECT"]), false));
    } else {
        wanted.push((GrantScope::Database { name: "postgres".into(), pattern: false }, words(&["CREATE"]), false));
        wanted.push((GrantScope::Schema { name: "public".into() }, words(&["USAGE"]), false));
    }
    for (scope, privileges, grantable) in &wanted {
        w.apply(SchemaChange::Grant { user: user.clone(), scope: scope.clone(), privileges: privileges.clone(), grantable: *grantable }).await.unwrap();
    }
    let grants = w.sessions.grants(&w.id, &user).await.unwrap();
    assert_eq!(grants.len(), wanted.len(), "{grants:?}");
    if mysql {
        assert!(grants.iter().any(|grant| grant.scope == GrantScope::Database { name: "awan\\_x".into(), pattern: true }), "{grants:?}");
    }
    // Revoking what is listed leaves nothing.
    for grant in grants {
        w.apply(SchemaChange::Revoke { user: user.clone(), scope: grant.scope, privileges: grant.privileges, grantable: grant.grantable }).await.unwrap();
    }
    assert_eq!(w.sessions.grants(&w.id, &user).await.unwrap(), []);
    assert_eq!(w.sessions.plan(&w.id, SchemaChange::Grant { user: user.clone(), scope: wanted[0].0.clone(), privileges: words(&["ALL; DROP"]), grantable: false }).await.unwrap_err().code, "invalid_input");
    w.apply(SchemaChange::DropUser { user: user.clone() }).await.unwrap();
    assert!(!exists().await);
    w.sql("DROP TABLE awan_g").await;
}

async fn databases_life(w: &Window) {
    let (first, second) = ("awan_test_one", "awan_test_two");
    let has = |name: &'static str| async move { w.sessions.databases(&w.id).await.unwrap().iter().any(|n| n == name) };
    for name in [first, second] {
        if has(name).await {
            w.apply(SchemaChange::DropDatabase { name: name.into() }).await.unwrap();
        }
    }
    let options = w.sessions.database_options(&w.id, None).await.unwrap();
    let mysql = w.engine == Engine::Mysql;
    assert!(if mysql { options.charsets.iter().any(|c| c.name == "utf8mb4" && c.collations.len() > 5) } else { !options.owners.is_empty() });
    let word = |yes: bool, text: &str| if yes { text.to_string() } else { String::new() };
    w.sessions.set_safe_mode(&w.id, true).await.unwrap();
    w.apply(SchemaChange::CreateDatabase {
        name: first.into(),
        charset: word(mysql, "utf8mb4"),
        collation: word(mysql, "utf8mb4_unicode_ci"),
        owner: String::new(),
        encoding: word(!mysql, "UTF8"),
    })
    .await
    .unwrap();
    assert!(has(first).await);
    w.sessions.use_database(&w.id, first).await.unwrap();
    let change = |new_name: String, charset: String| SchemaChange::AlterDatabase { name: first.into(), new_name, charset, collation: String::new(), owner: String::new() };
    if mysql {
        let done = w.apply(change(String::new(), "latin1".into())).await.unwrap();
        assert_eq!(done.current.as_deref(), Some(first), "follows USE");
        assert_eq!(w.sessions.database_options(&w.id, Some(first)).await.unwrap().charset, "latin1");
        let done = w.apply(SchemaChange::DropDatabase { name: first.into() }).await.unwrap();
        assert_eq!(done.current, None);
    } else {
        // The session is in the database being renamed, then dropped: it steps out by itself.
        let done = w.apply(change(second.into(), String::new())).await.unwrap();
        assert_eq!(done.current.as_deref(), Some(second));
        w.apply(SchemaChange::CreateSchema { name: "awan_s".into() }).await.unwrap();
        w.apply(SchemaChange::RenameSchema { name: "awan_s".into(), new_name: "awan_t".into() }).await.unwrap();
        assert_eq!(w.sessions.schemas(&w.id).await.unwrap(), ["public", "awan_t"]);
        w.apply(SchemaChange::DropSchema { name: "awan_t".into(), cascade: true }).await.unwrap();
        w.sessions.commit(&w.id).await.unwrap();
        let done = w.apply(SchemaChange::DropDatabase { name: second.into() }).await.unwrap();
        assert_eq!(done.current.as_deref(), Some("postgres"));
    }
    assert!(!has(first).await && !has(second).await);
}

/// A database with a bit of everything, dumped and loaded into an empty one: its own dump must be
/// the same.
const MYSQL_FIXTURE: &str = "CREATE TABLE b_parent (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(40) NOT NULL DEFAULT 'it''s', UNIQUE (name)) COMMENT 'a \\\\ b';\n\
CREATE TABLE a_child (id BIGINT UNSIGNED PRIMARY KEY, parent_id INT, note TEXT, raw VARBINARY(20), flag BIT(3), price DECIMAL(30,10), at DATETIME(3), doc JSON, twice INT GENERATED ALWAYS AS (parent_id * 2) STORED, FOREIGN KEY (parent_id) REFERENCES b_parent (id));\n\
INSERT INTO b_parent VALUES (7, 'seven'), (9, 'semi; -- colon');\n\
INSERT INTO a_child (id, parent_id, note, raw, flag, price, at, doc) VALUES (18446744073709551615, 7, 'line\\nbreak \\\\ ''q'' \"d\" é 🙂', X'00ff27', b'101', 12345678901234567890.1234567890, '2024-02-29 23:59:59.123', '{\"a\": [1, null]}'), (2, NULL, '', NULL, NULL, NULL, NULL, NULL);\n\
CREATE VIEW a_view AS SELECT id FROM z_view; ";
const PG_FIXTURE: &str = "CREATE SCHEMA other;\n\
CREATE TYPE mood AS ENUM ('sad', 'it''s ok'); CREATE DOMAIN positive AS int CHECK (VALUE > 0); CREATE TYPE pair AS (a int, b text);\n\
CREATE FUNCTION plus(n int) RETURNS int LANGUAGE plpgsql IMMUTABLE AS $f$ BEGIN RETURN n + 1; END; $f$;\n\
CREATE TABLE parent (id int GENERATED ALWAYS AS IDENTITY PRIMARY KEY, name text NOT NULL DEFAULT 'it''s', m mood, UNIQUE (name)); COMMENT ON TABLE parent IS 'a \\ b';\n\
CREATE TABLE other.child (id serial PRIMARY KEY, parent_id int REFERENCES public.parent (id) ON DELETE CASCADE, raw bytea, price numeric(30,10), at timestamptz, doc jsonb, tags text[], p pair, n positive, ok bool, twice int GENERATED ALWAYS AS (parent_id * 2) STORED, x float8, CHECK (price > 0));\n\
CREATE INDEX child_part ON other.child (parent_id) WHERE parent_id > 1;\n\
INSERT INTO parent (name, m) VALUES ('semi; -- colon', 'sad'), (E'line\\nbreak \\\\ ''q'' é 🙂', 'it''s ok');\n\
INSERT INTO other.child (parent_id, raw, price, at, doc, tags, p, n, ok, x) VALUES (1, '\\x00ff27', 12345678901234567890.1234567890, '2024-02-29 23:59:59.123+07', '{\"a\": [1, null]}', ARRAY['a,b', NULL], (1, 'x'), 3, true, 'NaN'), (NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, 0.1);\n\
CREATE TABLE parts (id int, k int, PRIMARY KEY (id)) PARTITION BY RANGE (id); CREATE TABLE parts_low PARTITION OF parts FOR VALUES FROM (0) TO (10); CREATE INDEX parts_k ON parts (k); INSERT INTO parts VALUES (1, 2);\n\
CREATE SEQUENCE alone START 5 INCREMENT 3; SELECT nextval('alone');\n\
CREATE VIEW z_view AS SELECT id, name FROM parent; CREATE VIEW a_view AS SELECT id FROM z_view; CREATE MATERIALIZED VIEW mat AS SELECT id FROM a_view; CREATE UNIQUE INDEX mat_id ON mat (id);\n\
CREATE FUNCTION first_parent() RETURNS SETOF z_view LANGUAGE sql AS 'SELECT * FROM public.z_view';\n\
CREATE FUNCTION touched() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN NEW.name := NEW.name || ';'; RETURN NEW; END $$;\n\
CREATE TRIGGER touch BEFORE UPDATE ON parent FOR EACH ROW EXECUTE FUNCTION touched();";
const SQLITE_FIXTURE: &str = "CREATE TABLE parent (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL DEFAULT 'it''s'); CREATE TABLE child (parent_id INTEGER REFERENCES parent (id), any_value, twice INT GENERATED ALWAYS AS (parent_id * 2));\n\
INSERT INTO parent VALUES (7, 'semi; -- colon'), (9, 'line\nbreak \\ ''q'' é 🙂'); DELETE FROM parent WHERE id = 9;\n\
INSERT INTO child (parent_id, any_value) VALUES (7, 1.0), (7, 1), (7, '1'), (7, X'00ff'), (7, NULL), (7, 9e999), (7, 0.1), (NULL, CAST(X'ff' AS TEXT)), (7, '');\n\
CREATE INDEX child_value ON child (any_value) WHERE parent_id > 1; CREATE VIEW seen AS SELECT * FROM parent;\n\
CREATE TRIGGER touch AFTER UPDATE ON parent BEGIN INSERT INTO child (parent_id) VALUES (new.id); SELECT CASE WHEN 1 THEN 2 END; END;";

async fn dumps_life(w: &Window) {
    let engine = w.engine;
    w.sessions.set_safe_mode(&w.id, false).await.unwrap();
    let place = |name: &str| w.dir.join(name);
    let write = |name: &str, text: String| {
        std::fs::write(place(name), text).unwrap();
        place(name)
    };
    let mut second = None;
    if engine == Engine::Sqlite {
        second = Some(window(engine, None).await);
    } else {
        for name in ["awan_from", "awan_to"] {
            w.sql(&format!("DROP DATABASE IF EXISTS {name}")).await;
            w.sql(&format!("CREATE DATABASE {name}{}", if engine == Engine::Mysql { " CHARACTER SET utf8mb4" } else { "" })).await;
        }
        w.sessions.use_database(&w.id, "awan_from").await.unwrap();
    }
    let fixture = match engine {
        Engine::Mysql => {
            MYSQL_FIXTURE.replace("CREATE VIEW a_view", "CREATE VIEW z_view AS SELECT id, `half`(id) h FROM b_parent;\nCREATE VIEW a_view").replace(
                "CREATE VIEW z_view",
                "DELIMITER ;;\nCREATE FUNCTION `half`(n INT) RETURNS INT DETERMINISTIC BEGIN IF n > 1 THEN RETURN n / 2; END IF; RETURN 0; END;;\n\
                 CREATE TRIGGER touch BEFORE UPDATE ON b_parent FOR EACH ROW BEGIN SET NEW.name = CONCAT(NEW.name, ';'); SET @x = 1; END;;\nDELIMITER ;\nCREATE VIEW z_view",
            )
        }
        Engine::Postgres => PG_FIXTURE.into(),
        Engine::Sqlite => SQLITE_FIXTURE.into(),
    };
    w.sessions.run_file(&w.id, &write("fixture.sql", fixture), true).await.unwrap();
    let first = place("first.sql");
    let done = w.sessions.dump(&w.id, &first, true).await.unwrap();
    assert_eq!(done.skipped, Vec::<String>::new());
    assert_eq!((done.tables, done.rows), match engine {
        Engine::Mysql => (2, 4),
        Engine::Postgres => (4, 5),
        Engine::Sqlite => (2, 10),
    });
    let to = second.as_ref().unwrap_or(w);
    if second.is_none() {
        w.sessions.use_database(&w.id, "awan_to").await.unwrap();
    }
    to.sessions.run_file(&to.id, &first, true).await.unwrap_or_else(|err| panic!("{err:?}\n{}", std::fs::read_to_string(&first).unwrap()));
    let again = place("again.sql");
    to.sessions.dump(&to.id, &again, true).await.unwrap();
    let text = |path: &PathBuf| std::fs::read_to_string(path).unwrap().replace("awan_from", "awan_to");
    pretty(&text(&first), &text(&again));
    if engine == Engine::Postgres {
        assert_eq!(to.value("SELECT nextval('other.child_id_seq')::text || nextval('alone')::text || touched FROM (SELECT count(*)::text touched FROM parts_low) x").await, "381");
    }

    // The structure alone.
    let done = to.sessions.dump(&to.id, &again, false).await.unwrap();
    assert_eq!(done.rows, 0);
    assert!(!text(&again).contains("INSERT INTO parent") && !text(&again).contains("🙂"));

    // Our own tools and theirs: a second load of the file fails, and leaves nothing half done.
    let failed = to.sessions.run_file(&to.id, &first, true).await.unwrap_err();
    assert!(failed.code == "db_error" && failed.detail.starts_with("line "), "{failed:?}");
    if engine != Engine::Mysql {
        let bad = write("bad.sql", "CREATE TABLE half (a int);\nBEGIN;\nINSERT INTO half VALUES (1);\nCOMMIT;\nSELECT nothing_like_it;\n".into());
        let failed = to.sessions.run_file(&to.id, &bad, true).await.unwrap_err();
        assert!(failed.detail.starts_with("line 5:"), "{failed:?}");
        let tables = to.sessions.tables(&to.id, if engine == Engine::Sqlite { "main" } else { "public" }).await.unwrap();
        assert!(!tables.iter().any(|table| table.table.name == "half"));
    }
    if engine == Engine::Postgres {
        let copy = write("copy.sql", "\\restrict abc\nCREATE TABLE copied (a int, b text);\nCOPY public.copied (a, b) FROM stdin;\n1\tx;y\n2\t\\N\n\\.\n\nSELECT 1;\n\\unrestrict abc\nSELECT bad;\n".into());
        assert!(to.sessions.run_file(&to.id, &copy, false).await.unwrap_err().detail.starts_with("line 10:"));
        assert_eq!(to.value("SELECT string_agg(a || coalesce(b, '-'), ',' ORDER BY a) FROM copied").await, "1x;y,2-");
        let command = write("command.sql", "\\connect other\n".into());
        assert_eq!(to.sessions.run_file(&to.id, &command, true).await.unwrap_err().code, "db_psql_command");
    }

    // How tables refer to each other.
    let relations = to.sessions.relations(&to.id, if engine == Engine::Mysql { "awan_to" } else { "main" }).await.unwrap();
    assert_eq!(relations.len(), 1);
    assert_eq!((relations[0].columns.clone(), relations[0].ref_columns.clone()), (vec!["parent_id".to_string()], vec!["id".to_string()]));
    assert!(relations[0].table.name.ends_with("child") && relations[0].ref_table.name.ends_with("parent"));
    let columns = to.sessions.columns(&to.id, if engine == Engine::Mysql { "awan_to" } else { "main" }).await.unwrap();
    assert_eq!(columns.iter().find(|table| table.table.name.ends_with("parent")).unwrap().keys, ["id"]);

    if second.is_none() {
        w.sessions.use_database(&w.id, if engine == Engine::Mysql { &w.schema } else { "postgres" }).await.unwrap();
        for name in ["awan_from", "awan_to"] {
            w.sql(&format!("DROP DATABASE {name}")).await;
        }
    }
}

fn pretty(left: &str, right: &str) {
    for (a, b) in left.lines().zip(right.lines()) {
        assert_eq!(a, b, "\n{left}\n=========\n{right}");
    }
    assert_eq!(left.lines().count(), right.lines().count());
}

async fn files_life(w: &Window) {
    let engine = w.engine;
    let sessions = &w.sessions;
    sessions.set_safe_mode(&w.id, false).await.unwrap();
    w.sql("DROP TABLE IF EXISTS awan_file").await;
    w.sql("CREATE TABLE awan_file (id int PRIMARY KEY, name varchar(20), price decimal(8,2), at date)").await;
    let path = w.dir.join("rows.csv");
    let table = w.table("awan_file");
    let import = |columns: &[Option<&str>]| CsvImport {
        delimiter: ';',
        header: true,
        columns: columns.iter().map(|column| column.map(str::to_string)).collect(),
        empty_as_null: vec!["price".into(), "at".into()],
    };
    let all = [Some("id"), None, Some("name"), Some("price"), Some("at")];
    std::fs::write(&path, "\u{feff}id;skip;name;price;at\r\n1;x;\"a;\"\"b\";1.50;2024-01-31\r\n2;x;\"\";;\r\n").unwrap();
    let preview = csv_preview(&path, None).unwrap();
    assert_eq!((preview.delimiter, preview.rows.len(), preview.rows[0][0].as_str(), preview.rows[1][2].as_str()), (';', 3, "id", "a;\"b"));
    assert_eq!(csv_preview(&path, Some(',')).unwrap().rows[0].len(), 1);

    // In safe mode the rows wait, and an export of the window sees them.
    sessions.set_safe_mode(&w.id, true).await.unwrap();
    let (rows, tx) = sessions.import_csv(&w.id, &table, &import(&all), &path).await.unwrap();
    assert_eq!((rows, tx.pending), (2, 1));
    let source = ExportSource::Table { table: table.clone(), filter: None, order_by: Some("id".into()), descending: false };
    let out = w.dir.join("out");
    let export = |source: ExportSource, format: ExportFormat| {
        let out = out.clone();
        async move {
            let rows = sessions.export(&w.id, &source, &format, &out).await?;
            Ok::<_, AppError>((rows, std::fs::read_to_string(&out).unwrap()))
        }
    };
    let csv = export(source.clone(), ExportFormat::Csv { delimiter: ',', header: true }).await.unwrap();
    let price = if engine == Engine::Sqlite { "1.5" } else { "1.50" };
    assert_eq!(csv, (2, format!("id,name,price,at\r\n1,\"a;\"\"b\",{price},2024-01-31\r\n2,\"\",,\r\n")));
    let json = export(source.clone(), ExportFormat::Json).await.unwrap().1;
    let json: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(json[0]["name"], "a;\"b");
    assert_eq!((json[0]["id"].as_i64(), json[0]["price"].as_f64(), json[1]["at"].is_null()), (Some(1), Some(1.5), true));
    let (_, sql) = export(source.clone(), ExportFormat::Sql { table: "awan_file".into() }).await.unwrap();
    sessions.rollback(&w.id).await.unwrap();
    assert_eq!(w.value("SELECT count(*) FROM awan_file").await, "0");
    w.sql(&sql).await;
    assert_eq!(w.value("SELECT count(*) FROM awan_file WHERE price = 1.5 OR price IS NULL").await, "2");
    // Nothing found still gives a whole file; an error gives none, and spoils nothing.
    let none = ExportSource::Query { sql: "SELECT id, name AS id FROM awan_file WHERE id = 99 -- x".into() };
    assert_eq!(export(none.clone(), ExportFormat::Json).await.unwrap().1, "[]\n");
    assert_eq!(export(none, ExportFormat::Csv { delimiter: ';', header: true }).await.unwrap(), (0, "id;id\r\n".into()));
    let bad = ExportSource::Query { sql: "SELECT nothing FROM awan_file".into() };
    assert_eq!(export(bad, ExportFormat::Json).await.unwrap_err().code, "db_error");
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "id;id\r\n");
    assert!(!w.dir.join("out.part").exists());
    let writes = ExportSource::Query { sql: "DELETE FROM awan_file".into() };
    assert_eq!(export(writes, ExportFormat::Json).await.unwrap_err().code, "db_export_read");
    let filtered = ExportSource::Table { table: table.clone(), filter: Some("id > 1 -- x".into()), order_by: None, descending: false };
    assert_eq!(export(filtered, ExportFormat::Json).await.unwrap().0, 1);
    assert_eq!(sessions.tx(&w.id).await.unwrap().pending, 1);
    assert_eq!(sessions.run_file(&w.id, &path, true).await.unwrap_err().code, "db_tx_open");
    sessions.rollback(&w.id).await.unwrap();

    // All rows or none, and the message says where.
    let mut text = String::from("id;s;n;p;a\n");
    (0..3000).for_each(|i| text += &format!("{};x;n{i};{i}.25;2024-01-01\n", i % 2999));
    std::fs::write(&path, &text).unwrap();
    let failed = sessions.import_csv(&w.id, &table, &import(&all), &path).await.unwrap_err();
    assert!(failed.detail.starts_with("lines ") && failed.detail.contains("-3001:"), "{failed:?}");
    assert_eq!(w.value("SELECT count(*) FROM awan_file").await, "0");
    std::fs::write(&path, text.rsplit_once("0;x;").unwrap().0).unwrap();
    assert_eq!(sessions.import_csv(&w.id, &table, &import(&all), &path).await.unwrap().0, 2999);
    assert_eq!(export(source.clone(), ExportFormat::Csv { delimiter: '\t', header: false }).await.unwrap().1.lines().count(), 2999);
    std::fs::write(&path, b"id\n\xff\n").unwrap();
    assert_eq!(csv_preview(&path, None).unwrap_err().code, "db_not_utf8");

    // A long export can be watched and stopped; meanwhile no other starts.
    sessions.commit(&w.id).await.unwrap();
    let long = ExportSource::Query { sql: "SELECT a.id, b.name FROM awan_file a CROSS JOIN awan_file b".into() };
    let long = export(long, ExportFormat::Csv { delimiter: ',', header: true });
    let watch = async {
        while sessions.job_progress(&w.id).unwrap().is_none_or(|progress| progress.rows < 1000) {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let busy = w.dir.join("busy.sql");
        let dump = sessions.dump(&w.id, &busy, true);
        // SQLite and servers alike: the window's own session is taken by the export.
        assert!(tokio::time::timeout(std::time::Duration::from_millis(50), dump).await.is_err());
        assert!(sessions.stop_job(&w.id).await.unwrap());
    };
    let (long, ()) = tokio::join!(long, watch);
    assert_eq!(long.unwrap_err().code, "db_stopped");
    assert!(sessions.job_progress(&w.id).unwrap().is_none() && !sessions.stop_job(&w.id).await.unwrap());
    assert_eq!(w.value("SELECT count(*) FROM awan_file").await, "2999");
    sessions.set_safe_mode(&w.id, false).await.unwrap();
    w.sql("DROP TABLE awan_file").await;

    match engine {
        Engine::Sqlite => assert_eq!(sessions.processes(&w.id).await.unwrap_err().code, "db_not_supported"),
        _ => {
            let own = sessions.processes(&w.id).await.unwrap().into_iter().find(|process| process.own).unwrap();
            assert!(own.sql.contains("SELECT") && !own.user.is_empty());
            assert_eq!(sessions.end_process(&w.id, "1; DROP", false).await.unwrap_err().code, "invalid_input");
            assert!(sessions.end_process(&w.id, "999999999", true).await.is_err());
        }
    }
}

#[tokio::test]
async fn sqlite_tables() {
    let w = window(Engine::Sqlite, None).await;
    tables_life(&w).await;
    objects_life(&w).await;
    rows_life(&w).await;
    stop_life(&w).await;
    assert_eq!(w.sessions.users(&w.id).await.unwrap_err().code, "db_not_supported");
    assert_eq!(w.sessions.plan(&w.id, SchemaChange::DropDatabase { name: "main".into() }).await.unwrap_err().code, "db_not_supported");
}

#[tokio::test]
async fn sqlite_rebuild_keeps_everything_else() {
    let w = window(Engine::Sqlite, None).await;
    w.sessions.set_safe_mode(&w.id, false).await.unwrap();
    w.sql(
        "CREATE TABLE t (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT COLLATE NOCASE UNIQUE, made TEXT DEFAULT (datetime('now')), n INT CHECK (n <> 3)) STRICT",
    )
    .await;
    w.sql("CREATE INDEX t_part ON t (n) WHERE n > 1; CREATE TABLE log (x); CREATE TRIGGER t_add AFTER INSERT ON t BEGIN INSERT INTO log VALUES (new.id); END").await;
    w.sql("INSERT INTO t (name, n) VALUES ('a', 1), ('b', 2), ('c', 4); DELETE FROM t WHERE name = 'c'").await;
    w.alter("t", |d| d.columns[3].default = Some("9".into())).await.unwrap();
    let source = w.sessions.source(&w.id, &TableInfo { table: w.table("t"), is_view: false }).await.unwrap();
    for kept in ["COLLATE NOCASE", "UNIQUE (\"name\")", "(datetime('now'))", "n <> 3", "STRICT", "AUTOINCREMENT", "WHERE n > 1", "CREATE TRIGGER t_add"] {
        assert!(source.contains(kept), "{kept} is gone:\n{source}");
    }
    w.sql("INSERT INTO t (name) VALUES ('d')").await;
    assert_eq!(w.value("SELECT id FROM t WHERE name = 'D'").await, "4", "the number of the deleted row is not used again");
    assert_eq!(w.value("SELECT max(x) FROM log").await, "4");

    // A rename together with a rebuild could leave old names in the trigger: refused.
    let refused = w.alter("t", |d| (d.columns[3].name, d.columns[3].default) = ("m".into(), None)).await.unwrap_err();
    assert_eq!(refused.code, "db_design_rename_first");
    // A rebuild waits for no one's transaction.
    w.sessions.set_safe_mode(&w.id, true).await.unwrap();
    w.sql("DELETE FROM log").await;
    let refused = w.alter("t", |d| d.columns[3].default = None).await.unwrap_err();
    assert_eq!(refused.code, "db_tx_open");
    w.sessions.commit(&w.id).await.unwrap();
    assert_eq!(w.value("PRAGMA foreign_keys").await, "1");
}

#[tokio::test]
#[ignore = "needs a MariaDB/MySQL server: set AWAN_TEST_MYSQL"]
async fn mariadb() {
    let Ok(server) = std::env::var("AWAN_TEST_MYSQL") else { return eprintln!("AWAN_TEST_MYSQL is not set: skipped") };
    let w = window(Engine::Mysql, Some(&server)).await;
    tables_life(&w).await;
    objects_life(&w).await;
    rows_life(&w).await;
    stop_life(&w).await;
    users_life(&w).await;
    // Redefining a column keeps what the designer does not show.
    w.sql(
        "DROP TABLE IF EXISTS awan_odd; CREATE TABLE awan_odd (a JSON, b VARCHAR(9) CHARACTER SET latin1 COLLATE latin1_bin, \
         c TIMESTAMP NOT NULL DEFAULT current_timestamp() ON UPDATE current_timestamp(), d INT GENERATED ALWAYS AS (1 + 1) STORED, FULLTEXT (b))",
    )
    .await;
    w.alter("awan_odd", |d| d.columns.iter_mut().take(3).for_each(|c| c.comment = "x".into())).await.unwrap();
    let source = w.sessions.source(&w.id, &TableInfo { table: w.table("awan_odd"), is_view: false }).await.unwrap();
    for kept in ["latin1_bin", "ON UPDATE", "GENERATED ALWAYS", "FULLTEXT"] {
        assert!(source.contains(kept), "{kept} is gone:\n{source}");
    }
    assert!(source.contains("json_valid") || source.contains("`a` json"), "{source}");
    assert_eq!(w.alter("awan_odd", |d| d.columns[3].data_type = "bigint".into()).await.unwrap_err().code, "db_design_unsupported");
    w.sql("DROP TABLE awan_odd").await;
    databases_life(&w).await;
}

#[tokio::test]
#[ignore = "needs a PostgreSQL server: set AWAN_TEST_POSTGRES"]
async fn postgres() {
    let Ok(server) = std::env::var("AWAN_TEST_POSTGRES") else { return eprintln!("AWAN_TEST_POSTGRES is not set: skipped") };
    let w = window(Engine::Postgres, Some(&server)).await;
    tables_life(&w).await;
    objects_life(&w).await;
    rows_life(&w).await;
    stop_life(&w).await;
    users_life(&w).await;
    databases_life(&w).await;
}

#[tokio::test]
async fn sqlite_files() {
    let w = window(Engine::Sqlite, None).await;
    files_life(&w).await;
    dumps_life(&w).await;
}

#[tokio::test]
#[ignore = "needs a MariaDB/MySQL server: set AWAN_TEST_MYSQL"]
async fn mariadb_files() {
    let Ok(server) = std::env::var("AWAN_TEST_MYSQL") else { return eprintln!("AWAN_TEST_MYSQL is not set: skipped") };
    let w = window(Engine::Mysql, Some(&server)).await;
    files_life(&w).await;
    dumps_life(&w).await;
}

#[tokio::test]
#[ignore = "needs a PostgreSQL server: set AWAN_TEST_POSTGRES"]
async fn postgres_files() {
    let Ok(server) = std::env::var("AWAN_TEST_POSTGRES") else { return eprintln!("AWAN_TEST_POSTGRES is not set: skipped") };
    let w = window(Engine::Postgres, Some(&server)).await;
    files_life(&w).await;
    dumps_life(&w).await;
}
