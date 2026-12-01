use criterion::{Criterion, black_box, criterion_group, criterion_main};
use mlua::Lua;
use rusqlite::Connection;

fn bench_luau_jit_loop(c: &mut Criterion) {
    let lua = Lua::new();
    let func: mlua::Function = lua
        .load(
            r#"
            return function(n)
                local out, idx = {}, 0
                for i = 1, n do
                    idx += 1
                    out[idx] = "item-" .. tostring(i)
                end
                return table.concat(out, ",")
            end
            "#,
        )
        .eval()
        .unwrap();

    c.bench_function("luau_jit_ssr_50_items", |b| {
        b.iter(|| {
            let res: String = func.call(black_box(50)).unwrap();
            black_box(res);
        })
    });
}

fn bench_sqlite_prepare_cached(c: &mut Criterion) {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT, tag TEXT);
         INSERT INTO items (name, tag) VALUES ('Orbita', 'rust'), ('Luau', 'lua');",
    )
    .unwrap();

    c.bench_function("sqlite_prepare_cached_select", |b| {
        b.iter(|| {
            let mut stmt = conn
                .prepare_cached("SELECT id, name FROM items WHERE tag = ?1")
                .unwrap();
            let count = stmt
                .query_map(["rust"], |r| r.get::<_, i64>(0))
                .unwrap()
                .count();
            black_box(count);
        })
    });
}

fn bench_direct_lua_json_encode(c: &mut Criterion) {
    let lua = Lua::new();
    let val: mlua::Value = lua
        .load(
            r#"
            return {
                ok = true,
                stack = "orbita",
                items = {
                    { id = 1, title = "Fast", views = 100 },
                    { id = 2, title = "Secure", views = 250 },
                }
            }
            "#,
        )
        .eval()
        .unwrap();

    c.bench_function("direct_mlua_serde_json_encode", |b| {
        b.iter(|| {
            let s = serde_json::to_string(black_box(&val)).unwrap();
            black_box(s);
        })
    });
}

criterion_group!(
    benches,
    bench_luau_jit_loop,
    bench_sqlite_prepare_cached,
    bench_direct_lua_json_encode
);
criterion_main!(benches);
