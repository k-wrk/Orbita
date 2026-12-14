//! Entry points for `cargo fuzz` (see `fuzz/`). Each one asserts an invariant and must never
//! panic on any input. Not part of the public API.

#![doc(hidden)]

pub fn template(data: &[u8]) {
    if let Ok(src) = std::str::from_utf8(data) {
        let _ = crate::template::compile_template(src);
    }
}

pub fn multipart(data: &[u8]) {
    // The first line is the Content-Type, the rest is the body.
    let split = data.iter().position(|b| *b == b'\n').unwrap_or(data.len());
    let ct = String::from_utf8_lossy(&data[..split]).into_owned();
    let body = data.get(split + 1..).unwrap_or(&[]);
    crate::runtime::router::fuzz_multipart(&ct, body);
}

#[cfg_attr(not(feature = "mongo"), allow(unused_variables))]
pub fn mongo_filter(data: &[u8]) {
    #[cfg(feature = "mongo")]
    crate::runtime::mongo::fuzz_filter(data);
}

pub fn sql_ident(data: &[u8]) {
    if let Ok(s) = std::str::from_utf8(data) {
        crate::runtime::db::fuzz_ident(s);
    }
}

pub fn url_decode(data: &[u8]) {
    let s = String::from_utf8_lossy(data);
    let _ = crate::runtime::router::url_decode(&s);
}

pub fn pg_placeholders(data: &[u8]) {
    if let Ok(s) = std::str::from_utf8(data) {
        let out = crate::runtime::db::rewrite_pg_placeholders(s);
        // `?` placeholders are only ever replaced by `$n`, so the output never shrinks below
        // the input minus the replaced characters.
        assert!(out.len() + s.matches('?').count() >= s.len());
    }
}

pub fn luax(data: &[u8]) {
    if let Ok(s) = std::str::from_utf8(data) {
        let _ = crate::luax::transpile_luax(s);
        let _ = crate::js_compiler::compile_to_js(s, "fuzz.tyl");
    }
}

pub fn format_lua(data: &[u8]) {
    if let Ok(s) = std::str::from_utf8(data) {
        // Formatting twice must give the same result as formatting once.
        let once = crate::fmt_lint::format_lua_source(s, 4);
        let twice = crate::fmt_lint::format_lua_source(&once, 4);
        assert_eq!(once, twice, "formatter is not idempotent");
    }
}
