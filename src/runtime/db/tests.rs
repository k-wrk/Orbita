use std::path::PathBuf;

use crate::permissions::Permissions;
use crate::runtime::OrbRuntime;

#[test]
fn rewrites_pg_placeholders_and_generates_multi_dialect_ddl() {
    use super::{ColumnSpec, DbDialect, rewrite_pg_placeholders};
    assert_eq!(
        rewrite_pg_placeholders(
            "SELECT * FROM users WHERE email = ? AND bio != 'what?' AND id = ?"
        ),
        "SELECT * FROM users WHERE email = $1 AND bio != 'what?' AND id = $2"
    );

    // A `?` inside a comment is not a placeholder.
    assert_eq!(
        rewrite_pg_placeholders("SELECT * FROM t -- ? not a placeholder\n WHERE b = ?"),
        "SELECT * FROM t -- ? not a placeholder\n WHERE b = $1"
    );
    assert_eq!(
        rewrite_pg_placeholders("SELECT * FROM t /* ? neither is this */ WHERE b = ?"),
        "SELECT * FROM t /* ? neither is this */ WHERE b = $1"
    );

    // A `?` inside a dollar-quoted string is not a placeholder.
    assert_eq!(
        rewrite_pg_placeholders("SELECT $$a ?$$ FROM t WHERE b = ?"),
        "SELECT $$a ?$$ FROM t WHERE b = $1"
    );
    assert_eq!(
        rewrite_pg_placeholders("SELECT $tag$a ?$tag$ FROM t WHERE b = ?"),
        "SELECT $tag$a ?$tag$ FROM t WHERE b = $1"
    );

    // A doubled quote keeps the string open, so the `?` after it stays literal.
    assert_eq!(
        rewrite_pg_placeholders("SELECT 'it''s a ?' FROM t WHERE b = ?"),
        "SELECT 'it''s a ?' FROM t WHERE b = $1"
    );
    assert_eq!(
        DbDialect::from_target("postgres://u:p@localhost/app"),
        DbDialect::Postgres
    );
    assert_eq!(
        DbDialect::from_target("postgresql://localhost/app"),
        DbDialect::Postgres
    );
    assert_eq!(
        DbDialect::from_target("mysql://u:p@localhost/app"),
        DbDialect::Mysql
    );
    assert_eq!(DbDialect::from_target("storage/app.db"), DbDialect::Sqlite);

    let mut id_col = ColumnSpec::new("INTEGER");
    id_col.primary_key = true;
    id_col.auto_increment = true;
    assert_eq!(
        id_col.to_ddl_for("id", DbDialect::Sqlite),
        "id INTEGER PRIMARY KEY AUTOINCREMENT"
    );
    assert_eq!(
        id_col.to_ddl_for("id", DbDialect::Postgres),
        "id BIGSERIAL PRIMARY KEY"
    );
    assert_eq!(
        id_col.to_ddl_for("id", DbDialect::Mysql),
        "id BIGINT PRIMARY KEY AUTO_INCREMENT"
    );

    // MySQL DDL string defaults must escape backslashes (NO_BACKSLASH_ESCAPES=OFF).
    let mut txt_col = ColumnSpec::new("TEXT");
    txt_col.default_sql = Some("'a\\b'".to_string());
    assert!(
        txt_col
            .to_ddl_for("note", DbDialect::Mysql)
            .contains("DEFAULT 'a\\\\b'")
    );
    assert!(
        txt_col
            .to_ddl_for("note", DbDialect::Postgres)
            .contains("DEFAULT 'a\\b'")
    );
}

#[tokio::test]
async fn exposed_style_schema_dsl_dao_and_transaction() {
    let rt = OrbRuntime::new(PathBuf::from("."), Permissions::default(), None, Vec::new()).unwrap();

    let script = r#"
        local db_mod = require("ob:db")
        local db = db_mod.connect(":memory:")

        local Tasks = db:table("tasks", {
            id = db_mod.integer():primary_key():auto_increment(),
            title = db_mod.text():not_null(),
            priority = db_mod.text():default("medium"),
            done = db_mod.boolean():default(false),
            created_at = db_mod.datetime():default_now(),
        })

        db:create_tables(Tasks)

        -- DAO create + find
        local t1 = Tasks:create({ title = "Exposed DSL", priority = "high" })
        assert(t1.id == 1)
        assert(t1.title == "Exposed DSL")
        assert(t1.done == 0)

        -- Transaction commit
        db:transaction(function()
            Tasks:insert({ title = "Segunda tarefa", priority = "low" })
            Tasks:insert({ title = "Terceira tarefa", priority = "high" })
        end)
        assert(Tasks:count() == 3)
        assert(Tasks:count({ priority = "high" }) == 2)

        -- Transaction rollback on error
        local ok = pcall(function()
            db:transaction(function()
                Tasks:insert({ title = "Vai dar rollback" })
                error("boom")
            end)
        end)
        assert(not ok)
        assert(Tasks:count() == 3)

        -- Fluent DSL select
        local found = Tasks:select()
            :where({ priority = "high" })
            :where_like("title", "%Exposed%")
            :order_by("id", "desc")
            :all()
        assert(#found == 1)
        assert(found[1].id == t1.id)

        -- Update & Delete DSL + ActiveRecord shortcuts
        local updated = Tasks:update({ done = 1 }):where({ id = t1.id }):exec()
        assert(updated == 1)
        assert(Tasks:find(t1.id).done == 1)

        assert(Tasks:toggle(t1.id, "done") == true)
        assert(Tasks:find(t1.id).done == 0)

        assert(Tasks:update(t1.id, { title = "Updated direct" }) == true)
        assert(Tasks:find(t1.id).title == "Updated direct")
        assert(Tasks:exists({ title = "Updated direct" }) == true)
        assert(#Tasks:where({ priority = "high" }):all() == 2)

        assert(Tasks:destroy(t1.id) == true)
        assert(Tasks:find(t1.id) == nil)

        -- Fluent JOIN test
        local Users = db:table("users", {
            id = db_mod.integer():primary_key():auto_increment(),
            name = db_mod.text():not_null(),
        })
        local Notes = db:table("notes", {
            id = db_mod.integer():primary_key():auto_increment(),
            user_id = db_mod.integer():not_null():references("users", "id"),
            body = db_mod.text():not_null(),
        })
        db:create_tables(Users, Notes)
        local u = Users:create({ name = "Ada" })
        Notes:create({ user_id = u.id, body = "Hello JOIN" })

        local joined = Notes:select({ "notes.id", "notes.body", "users.name as author" })
            :join("users", "notes.user_id", "users.id")
            :where("notes.id", "=", 1)
            :where_like("users.name", "Ad%")
            :order_by("notes.id", "desc")
            :all()
        assert(#joined == 1)
        assert(joined[1].body == "Hello JOIN")
        assert(joined[1].author == "Ada")
    "#;

    rt.eval_source(script, "@ob_db_test").await.unwrap();
}

/// `references` with `on_delete`: the database itself removes (or clears) the rows that point at a deleted row,
/// so no table is forgotten in a hand-written cleanup.
#[test]
fn on_delete_cascade_removes_the_children_in_the_database() {
    use super::{DbDialect, ModelColumn, create_table_sql};
    let col =
        |name: &str, references: Option<(String, String)>, on_delete: Option<&str>| ModelColumn {
            name: name.into(),
            sql_type: "INTEGER",
            primary_key: name == "id",
            auto_increment: name == "id",
            not_null: false,
            unique: false,
            default_sql: None,
            references,
            on_delete: on_delete.map(String::from),
        };
    let parent = create_table_sql("projects", &[col("id", None, None)], DbDialect::Sqlite);
    let child = create_table_sql(
        "tasks",
        &[
            col("id", None, None),
            col(
                "project_id",
                Some(("projects".into(), "id".into())),
                Some("CASCADE"),
            ),
        ],
        DbDialect::Sqlite,
    );
    assert!(
        child.contains("REFERENCES projects(id) ON DELETE CASCADE"),
        "{child}"
    );
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    conn.execute_batch(&format!("{parent}; {child};")).unwrap();
    conn.execute_batch("INSERT INTO projects (id) VALUES (1); INSERT INTO tasks (id, project_id) VALUES (1, 1), (2, 1);")
        .unwrap();
    conn.execute_batch("DELETE FROM projects WHERE id = 1;")
        .unwrap();
    let left: i64 = conn
        .query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 0);
}
