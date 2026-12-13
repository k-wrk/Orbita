use super::*;

#[test]
fn parses_mlua_runtime_error_with_stack_frames() {
    let raw = "runtime error: ob:db invalid SQL identifier 'issues.id'\nstack traceback:\n\t[C]: in ?\n\tsrc/apps/issues/routes/issues/[id].tyl:12: in ?\n\t>[C]: in ?\n\tsrc/apps/issues/routes/issues/[id].tyl:8: in function 'load'\n\t[string \"__mlua_async_poll\"]:4: in ?";
    let parsed = parse_error(raw);
    assert_eq!(parsed.kind, "DatabaseError");
    assert_eq!(parsed.message, "ob:db invalid SQL identifier 'issues.id'");
    assert_eq!(
        parsed.primary_file.as_deref(),
        Some("src/apps/issues/routes/issues/[id].tyl")
    );
    assert_eq!(parsed.primary_line, Some(12));
    assert!(parsed.frames.iter().filter(|f| f.is_app).count() == 2);
}

#[test]
fn formats_rust_style_terminal_error_with_source_snippet() {
    let dir = std::env::temp_dir().join("orbita_err_fmt_test");
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join("demo.tyl");
    std::fs::write(&file, "local a = 1\nlocal b = a.foo.bar\nprint(b)\n").unwrap();

    let raw = format!(
        "runtime error: attempt to index nil\nstack traceback:\n\t{}:2: in main chunk",
        file.display()
    );
    let formatted = format_error_with(&raw, &dir, None, &Style::plain());
    assert!(
        !formatted.contains('\x1b'),
        "plain output has no escape codes"
    );
    let colored = format_error_with(&raw, &dir, None, &Style::colored());
    assert!(
        colored.contains("\x1b[1;31merror[RuntimeError]\x1b[0m"),
        "{colored}"
    );
    assert_eq!(
        strip_ansi(&colored),
        formatted,
        "colors add nothing but escape codes"
    );
    assert!(formatted.contains("error[RuntimeError]"));
    assert!(formatted.contains("demo.tyl:2"));
    assert!(formatted.contains("-->"));
    assert!(formatted.contains("local b = a.foo.bar"));
    assert!(formatted.contains("^^^"));

    let _ = std::fs::remove_dir_all(&dir);
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            for n in chars.by_ref() {
                if n == 'm' {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[test]
fn the_unnamed_frame_of_a_file_is_the_main_chunk() {
    let raw = "runtime error: /p/a.tyl:3: boom\nstack traceback:\n\t/p/a.tyl:3: in function 'load'\n\t/p/a.tyl:5:function ' in '";
    let p = parse_error(raw);
    assert_eq!(
        p.frames.last().map(|f| f.func.as_str()),
        Some("in main chunk")
    );
}

#[test]
fn renders_laravel_style_dev_error_html() {
    let dir = std::env::temp_dir().join("orbita_err_html_test");
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join("route.tyl");
    std::fs::write(
        &file,
        "return {\n  load = function(ctx)\n    error('boom')\n  end\n}\n",
    )
    .unwrap();

    let raw = format!(
        "runtime error: boom\nstack traceback:\n\t{}:3: in function 'load'",
        file.display()
    );
    let req = RequestDebugInfo {
        method: "GET".to_string(),
        path: "/issues/1".to_string(),
        query: "tab=comments".to_string(),
        params: vec![("id".to_string(), "1".to_string())],
    };
    let html = render_dev_error_html(&raw, &req, &dir, None);
    assert!(html.contains("Orbita Error Debugger"));
    assert!(html.contains("RuntimeError"));
    assert!(html.contains("boom"));
    assert!(html.contains("error(&#39;boom&#39;)"));
    assert!(html.contains("/issues/1"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_syntax_error_names_its_own_file_not_the_one_that_required_it() {
    let dir = std::env::temp_dir().join("orbita_err_syntax_test");
    let _ = std::fs::create_dir_all(&dir);
    std::fs::write(
        dir.join("bad.tyl"),
        "local t = {\n  a = 1,\n  b = ,\n}\nreturn t\n",
    )
    .unwrap();
    std::fs::write(dir.join("main.tyl"), "local m = require(\"./bad\")\n").unwrap();
    let raw = format!(
        "syntax error: {bad}:3: Expected identifier when parsing expression, got ','\nstack traceback:\n\t[C]: in function 'require'\n\t{main}:1: in ?",
        bad = dir.join("bad.tyl").display(),
        main = dir.join("main.tyl").display()
    );
    let out = format_error_with(&raw, &dir, None, &Style::plain());
    assert!(out.contains("--> bad.tyl:3"), "{out}");
    assert!(out.contains("b = ,"), "the broken line is shown: {out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_syntax_error_at_the_end_of_the_file_still_shows_the_last_line() {
    let dir = std::env::temp_dir().join("orbita_err_eof_test");
    let _ = std::fs::create_dir_all(&dir);
    std::fs::write(dir.join("a.tyl"), "local x = 1\nprint(x\n").unwrap();
    let raw = format!(
        "syntax error: {}:3: Expected ')' (to close '(' at line 2), got <eof>",
        dir.join("a.tyl").display()
    );
    let out = format_error_with(&raw, &dir, None, &Style::plain());
    assert!(out.contains("a.tyl:3") && out.contains("print(x"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}
