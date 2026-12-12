/// Server-side JS operators must be rejected at any nesting depth.
#[test]
fn filter_rejects_server_side_js_at_any_depth() {
    for op in ["$where", "$function", "$accumulator", "$eval"] {
        let mut d = mongodb::bson::doc! { op: "this.a == 1" };
        for depth in 0..8 {
            assert!(
                validate_filter(&d, false).is_err(),
                "{op} accepted at depth {depth}"
            );
            d = mongodb::bson::doc! { "$and": [ d ] };
        }
        let nested = mongodb::bson::doc! { "a": { "b": [ { op: 1 } ] } };
        assert!(
            validate_filter(&nested, false).is_err(),
            "{op} nested in a field"
        );
    }
    assert!(validate_filter(&mongodb::bson::doc! { "age": { "$gt": 3 } }, false).is_ok());
}

use super::*;
use mlua::Lua;

fn lua() -> Lua {
    Lua::new()
}

#[test]
fn parses_the_database_name_out_of_a_uri() {
    assert_eq!(
        database_name_from_uri("mongodb://127.0.0.1:27017/orbita"),
        "orbita"
    );
    assert_eq!(
        database_name_from_uri("mongodb://user:pass@host:27017/prod"),
        "prod"
    );
    assert_eq!(
        database_name_from_uri("mongodb+srv://user:pass@cluster.mongodb.net/srvdb"),
        "srvdb"
    );
    assert_eq!(
        database_name_from_uri("mongodb://127.0.0.1:27017"),
        "orbita"
    );
    assert_eq!(
        database_name_from_uri("mongodb://127.0.0.1:27017/db?retryWrites=true"),
        "db"
    );
}

#[test]
fn translates_like_patterns_into_regular_expressions() {
    assert_eq!(like_to_regex("%orb%"), "^.*orb.*$");
    assert_eq!(like_to_regex("a_c"), "^a.c$");
    assert_eq!(like_to_regex("100%"), "^100.*$");
    // Regex metacharacters in the literal part must be escaped.
    assert_eq!(like_to_regex("a.b"), "^a\\.b$");
}

#[test]
fn maps_sql_operators_to_bson_operators() {
    assert_eq!(sql_operator_to_bson("="), Some("$eq"));
    assert_eq!(sql_operator_to_bson("!="), Some("$ne"));
    assert_eq!(sql_operator_to_bson("<>"), Some("$ne"));
    assert_eq!(sql_operator_to_bson("<"), Some("$lt"));
    assert_eq!(sql_operator_to_bson("<="), Some("$lte"));
    assert_eq!(sql_operator_to_bson(">"), Some("$gt"));
    assert_eq!(sql_operator_to_bson(">="), Some("$gte"));
    assert_eq!(sql_operator_to_bson("LIKE"), None);
    assert_eq!(sql_operator_to_bson("DROP TABLE"), None);
}

#[test]
fn converts_lua_filters_into_bson_filters() {
    let lua = lua();

    let t: Table = lua
        .load(r#"return { name = "Ada", age = 36, active = true }"#)
        .eval()
        .unwrap();
    let d = lua_filter_to_bson(&lua, &t).unwrap();
    assert_eq!(d.get_str("name"), Ok("Ada"));
    assert_eq!(d.get_i64("age"), Ok(36));
    assert_eq!(d.get_bool("active"), Ok(true));

    // Operator table using the SQL spelling.
    let t: Table = lua
        .load(r#"return { age = { [">"] = 30 } }"#)
        .eval()
        .unwrap();
    let d = lua_filter_to_bson(&lua, &t).unwrap();
    let ops = d.get_document("age").unwrap();
    assert_eq!(ops.get_i64("$gt"), Ok(30));

    // Operator table using the native BSON spelling.
    let t: Table = lua
        .load(r#"return { age = { ["$gte"] = 30 } }"#)
        .eval()
        .unwrap();
    let d = lua_filter_to_bson(&lua, &t).unwrap();
    assert_eq!(d.get_document("age").unwrap().get_i64("$gte"), Ok(30));

    // Logical operator.
    let t: Table = lua
        .load(r#"return { ["$or"] = { { a = 1 }, { b = 2 } } }"#)
        .eval()
        .unwrap();
    let d = lua_filter_to_bson(&lua, &t).unwrap();
    let arr = d.get_array("$or").unwrap();
    assert_eq!(arr.len(), 2);

    // A nested document that is not an operator table stays a document.
    let t: Table = lua
        .load(r#"return { address = { city = "SP" } }"#)
        .eval()
        .unwrap();
    let d = lua_filter_to_bson(&lua, &t).unwrap();
    assert_eq!(d.get_document("address").unwrap().get_str("city"), Ok("SP"));
}

#[test]
fn coerces_hex_ids_into_object_ids() {
    let lua = lua();
    let t: Table = lua
        .load(r#"return { _id = "6b1c5e3aec49422f84dc9c4f" }"#)
        .eval()
        .unwrap();
    let d = lua_filter_to_bson(&lua, &t).unwrap();
    assert!(matches!(d.get("_id"), Some(Bson::ObjectId(_))));

    // A non-hex value is left untouched.
    let t: Table = lua.load(r#"return { _id = "not-an-id" }"#).eval().unwrap();
    let d = lua_filter_to_bson(&lua, &t).unwrap();
    assert_eq!(d.get_str("_id"), Ok("not-an-id"));
}

#[test]
fn converts_bson_documents_into_lua_tables() {
    let lua = lua();
    let mut doc = Document::new();
    doc.insert("name", "Ada");
    doc.insert("age", 36i32);
    doc.insert("score", 1.5);
    doc.insert("active", true);
    let arr = vec![Bson::String("x".into()), Bson::String("y".into())];
    doc.insert("tags", Bson::Array(arr));

    let t = bson_to_lua(&lua, &doc).unwrap();
    assert_eq!(t.get::<String>("name").unwrap(), "Ada");
    assert_eq!(t.get::<i64>("age").unwrap(), 36);
    assert_eq!(t.get::<f64>("score").unwrap(), 1.5);
    assert!(t.get::<bool>("active").unwrap());
    assert_eq!(t.get::<Table>("tags").unwrap().raw_len(), 2);
}

#[test]
fn combines_multiple_filters_with_and() {
    let mut a = Document::new();
    a.insert("x", 1i32);
    let mut b = Document::new();
    b.insert("y", 2i32);

    assert_eq!(combine_filters(&[]).len(), 0);
    assert_eq!(combine_filters(&[a.clone()]).len(), 1);

    let combined = combine_filters(&[a, b]);
    assert_eq!(combined.get_array("$and").unwrap().len(), 2);
}
