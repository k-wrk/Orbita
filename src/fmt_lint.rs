use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use mlua::Lua;

use crate::runtime::prepare_source;

const LUA_EXTS: &[&str] = &["lua", "tyl", "luax", "tylx"];

fn collect_targets(paths: &[PathBuf], include_html: bool) -> Result<Vec<PathBuf>> {
    let roots: Vec<PathBuf> = if paths.is_empty() {
        vec![PathBuf::from(".")]
    } else {
        paths.to_vec()
    };

    let mut out = Vec::new();
    for root in roots {
        collect_recursive(&root, include_html, &mut out)?;
    }
    out.sort();
    out.dedup();
    Ok(out)
}

fn collect_recursive(path: &Path, include_html: bool, out: &mut Vec<PathBuf>) -> Result<()> {
    if path.is_file() {
        if is_supported_file(path, include_html) {
            out.push(path.to_path_buf());
        }
        return Ok(());
    }
    if !path.is_dir() {
        return Ok(());
    }
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    if matches!(
        name,
        ".git" | "target" | "node_modules" | ".ob" | ".cache" | "dist" | "site"
    ) {
        return Ok(());
    }
    for entry in std::fs::read_dir(path)
        .with_context(|| format!("failed to read directory '{}'", path.display()))?
    {
        let entry = entry?;
        collect_recursive(&entry.path(), include_html, out)?;
    }
    Ok(())
}

fn is_supported_file(path: &Path, include_html: bool) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    LUA_EXTS.contains(&ext) || (include_html && ext == "html")
}

/// One structural token on a line: something that opens or closes an indentation level.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tok {
    /// `function`, `then`, `do`, `repeat`, `(`, `{`
    Open,
    /// `end`, `until`, `)`, `}`
    Close,
    /// `else`: closes the current block and opens the next one.
    Else,
    /// `elseif`: closes the current block (its `then` opens the next).
    ElseIf,
}

/// Scans one line and returns its structural tokens, skipping string literals and comments.
/// The flag is true when a long string `[[ ... ` is opened and not closed on this line.
fn scan_line(line: &str) -> (Vec<Tok>, bool) {
    let b = line.as_bytes();
    let mut toks = Vec::new();
    let mut i = 0;
    // Inside a Luau if-expression (`local x = if a then b elseif c then d else e`): its
    // `then`/`elseif`/`else` are not blocks and have no `end`.
    let mut in_if_expr = false;
    while i < b.len() {
        let c = b[i];
        match c {
            b'-' if b.get(i + 1) == Some(&b'-') => {
                // `--[[ ... ` opens a long comment; anything else is a line comment.
                let rest = &line[i + 2..];
                return (toks, rest.starts_with("[[") && !rest.contains("]]"));
            }
            b'"' | b'\'' => {
                let q = c;
                i += 1;
                while i < b.len() && b[i] != q {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            b'[' if b.get(i + 1) == Some(&b'[') => {
                return match line[i + 2..].find("]]") {
                    Some(end) => {
                        let (rest, open) = scan_line(&line[i + 2 + end + 2..]);
                        toks.extend(rest);
                        (toks, open)
                    }
                    None => (toks, true),
                };
            }
            b'(' | b'{' => {
                toks.push(Tok::Open);
                i += 1;
            }
            b')' | b'}' => {
                toks.push(Tok::Close);
                i += 1;
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let st = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                // A word preceded by `.` or `:` is a field/method name, not a keyword.
                let after_dot = st > 0 && matches!(b[st - 1], b'.' | b':');
                if !after_dot {
                    match &line[st..i] {
                        // A statement `if` starts its line; anywhere else it is an expression.
                        "if" if st > 0 => in_if_expr = true,
                        "then" | "else" | "elseif" if in_if_expr => {}
                        "function" | "then" | "do" | "repeat" => toks.push(Tok::Open),
                        "end" | "until" => toks.push(Tok::Close),
                        "else" => toks.push(Tok::Else),
                        "elseif" => toks.push(Tok::ElseIf),
                        _ => {}
                    }
                }
            }
            _ => i += 1,
        }
    }
    (toks, false)
}

/// Indent of the next line: one level in from the line that opened the innermost open block.
/// Each stack entry is the indent of the line that opened it, so `foo(function()` (two openers
/// on one line) still indents the body by a single level and `end)` closes both together.
fn next_indent(stack: &[usize]) -> usize {
    stack.last().map_or(0, |top| top + 1)
}

/// Formats Lua / TypeLua / Luax source with consistent indentation (`indent_width` spaces),
/// trimmed trailing whitespace, LF line endings, and a single trailing newline.
pub fn format_lua_source(src: &str, indent_width: usize) -> String {
    let mut out = String::with_capacity(src.len() + 16);
    let mut stack: Vec<usize> = Vec::new();
    let mut in_multiline_str = false;
    // Method chains (`:use(...)` / `.field` on continuation lines) sit one level in from the
    // statement. Holds the indent used for chain lines while a chain is active.
    let mut chain_indent: Option<usize> = None;
    // Luax markup: `return (` followed by `<tag ...>` lines. The markup keeps its own relative
    // indentation (shifted by however far the enclosing line moved) up to the closing `)`.
    let mut last_open_paren: Option<(usize, usize)> = None; // (original indent, new indent)
    let mut markup_shift: Option<(usize, usize)> = None;

    for raw_line in src.replace("\r\n", "\n").lines() {
        let trimmed_end = raw_line.trim_end();
        let trimmed = trimmed_end.trim_start();

        if trimmed.is_empty() {
            out.push('\n');
            continue;
        }

        if in_multiline_str {
            out.push_str(trimmed_end);
            out.push('\n');
            if let Some(pos) = trimmed.find("]]") {
                // Whatever follows the closing `]]` on this line still counts structurally.
                let (tail_toks, open) = scan_line(&trimmed[pos + 2..]);
                in_multiline_str = open;
                let indent = next_indent(&stack);
                for t in tail_toks {
                    match t {
                        Tok::Open => stack.push(indent),
                        Tok::Close => {
                            stack.pop();
                        }
                        _ => {}
                    }
                }
            }
            continue;
        }

        if let Some((orig, new)) = markup_shift {
            if trimmed.starts_with(')') {
                markup_shift = None;
            } else {
                let lead = raw_line.len() - raw_line.trim_start().len();
                for _ in 0..(lead + new).saturating_sub(orig) {
                    out.push(' ');
                }
                out.push_str(trimmed);
                out.push('\n');
                continue;
            }
        } else if trimmed.starts_with('<')
            && let Some(shift) = last_open_paren.take()
        {
            markup_shift = Some(shift);
            let lead = raw_line.len() - raw_line.trim_start().len();
            for _ in 0..(lead + shift.1).saturating_sub(shift.0) {
                out.push(' ');
            }
            out.push_str(trimmed);
            out.push('\n');
            continue;
        }
        last_open_paren = None;

        let (toks, opens_long_string) = scan_line(trimmed);

        // Leading closers (`end`, `)`, `}`, `else`, ...) align with the line that opened them.
        let mut idx = 0;
        let mut aligned_with: Option<usize> = None;
        let mut reopen = false;
        while idx < toks.len() {
            match toks[idx] {
                Tok::Close | Tok::ElseIf => {
                    aligned_with = stack.pop().or(aligned_with);
                }
                Tok::Else => {
                    aligned_with = stack.pop().or(aligned_with);
                    reopen = true;
                }
                Tok::Open => break,
            }
            idx += 1;
        }

        let continues_chain =
            (trimmed.starts_with(':') || trimmed.starts_with('.')) && !trimmed.starts_with("..");
        // Operator continuation (`or x`, `and y`, `.. z`) hangs one level under its statement.
        let continues_expr =
            trimmed.starts_with("or ") || trimmed.starts_with("and ") || trimmed.starts_with(".. ");
        let level = if let Some(indent) = aligned_with {
            indent
        } else if continues_expr {
            next_indent(&stack) + 1
        } else if continues_chain {
            *chain_indent.get_or_insert(next_indent(&stack) + 1)
        } else {
            next_indent(&stack)
        };
        if !continues_chain && chain_indent.is_some_and(|c| level < c) {
            chain_indent = None;
        }

        for _ in 0..(level * indent_width) {
            out.push(' ');
        }
        out.push_str(trimmed);
        out.push('\n');
        if trimmed.ends_with('(') {
            last_open_paren = Some((
                raw_line.len() - raw_line.trim_start().len(),
                level * indent_width,
            ));
        }

        if reopen {
            stack.push(level);
        }
        for &t in &toks[idx..] {
            match t {
                Tok::Open => stack.push(level),
                Tok::Close | Tok::ElseIf => {
                    stack.pop();
                }
                Tok::Else => {
                    stack.pop();
                    stack.push(level);
                }
            }
        }
        if opens_long_string {
            in_multiline_str = true;
        }
    }

    // Ensure single trailing newline
    while out.ends_with("\n\n") {
        out.pop();
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

pub fn run_fmt(paths: &[PathBuf], check: bool) -> Result<()> {
    let files = collect_targets(paths, false)?;
    if files.is_empty() {
        println!("No .lua/.tyl/.luax files found to format.");
        return Ok(());
    }

    let mut unformatted = Vec::new();
    let mut formatted_count = 0usize;

    for file in &files {
        let original = std::fs::read_to_string(file)
            .with_context(|| format!("failed to read '{}'", file.display()))?;
        let formatted = format_lua_source(&original, 4);
        if formatted != original {
            if check {
                unformatted.push(file.display().to_string());
            } else {
                std::fs::write(file, formatted)
                    .with_context(|| format!("failed to write '{}'", file.display()))?;
                println!("  formatted {}", file.display());
                formatted_count += 1;
            }
        }
    }

    if check {
        if !unformatted.is_empty() {
            for f in &unformatted {
                eprintln!("  needs formatting: {f}");
            }
            bail!(
                "{} file(s) are not formatted (run `ob fmt`)",
                unformatted.len()
            );
        }
        println!("All {} file(s) are properly formatted.", files.len());
    } else {
        println!("Formatted {} of {} file(s).", formatted_count, files.len());
    }

    Ok(())
}

/// Flags raw interpolation (`{{{ … }}}`) in templates.
///
/// A raw interpolation emits the value **unescaped**, which is an XSS vector
/// inside `<script>` and breaks out of an HTML attribute. It is a legitimate
/// tool for trusted markup, so it is reported as a warning — and a file can opt
/// out with the `ob:trusted-html` marker at the top.
fn lint_raw_interpolation(filename: &str, raw: &str) -> Vec<LintDiagnostic> {
    if raw.contains("ob:trusted-html") {
        return Vec::new();
    }

    let mut diags = Vec::new();
    for (idx, line) in raw.lines().enumerate() {
        if !line.contains("{{{") {
            continue;
        }
        diags.push(LintDiagnostic {
            file: filename.to_string(),
            line: idx + 1,
            severity: "warning",
            code: "W001",
            message: "raw interpolation {{{ … }}} is not escaped: use {{ … }} for values, \
                      or add the 'ob:trusted-html' marker if the content is trusted"
                .to_string(),
        });
    }
    diags
}

/// Flags a local `href`/`src` with a hand-written `?v=`: the version is stale the day the file
/// changes. `{{ asset("file") }}` computes it from the content.
fn lint_hand_written_version(filename: &str, raw: &str) -> Vec<LintDiagnostic> {
    let mut diags = Vec::new();
    for (idx, line) in raw.lines().enumerate() {
        let hand_written = ["href=\"/", "src=\"/", "href='/", "src='/"]
            .iter()
            .filter_map(|a| line.find(a).map(|p| &line[p..]))
            .any(|rest| {
                let url_end = rest[6..].find(['"', '\'']).map_or(rest.len(), |e| e + 6);
                rest[..url_end].contains("?v=")
            });
        if hand_written {
            diags.push(LintDiagnostic {
                file: filename.to_string(),
                line: idx + 1,
                severity: "warning",
                code: "W004",
                message:
                    "hand-written ?v= goes stale when the file changes: use {{ asset('name') }}"
                        .to_string(),
            });
        }
    }
    diags
}

/// Splits the arguments of a call at top level (commas inside parentheses, braces or strings do not
/// count). `text` starts right after the opening parenthesis; the call ends at its closing one.
fn top_level_args(text: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if let Some(q) = quote {
            cur.push(c);
            if c == '\\' {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => {
                quote = Some(c);
                cur.push(c);
            }
            '(' | '{' | '[' => {
                depth += 1;
                cur.push(c);
            }
            ')' | '}' | ']' => {
                if depth == 0 {
                    args.push(cur.trim().to_string());
                    return args;
                }
                depth -= 1;
                cur.push(c);
            }
            ',' if depth == 0 => {
                args.push(cur.trim().to_string());
                cur = String::new();
            }
            _ => cur.push(c),
        }
    }
    args.push(cur.trim().to_string());
    args
}

/// Flags a signing secret written as a string literal in code (`auth.jwt_sign(p, "secret")`).
///
/// A literal secret is committed to version control, and it bypasses the production check that
/// `APP_SECRET` is set and long enough. Leave the argument out to use `APP_SECRET`.
fn lint_inline_secret(filename: &str, raw: &str) -> Vec<LintDiagnostic> {
    let mut diags = Vec::new();
    for (idx, line) in raw.lines().enumerate() {
        for call in ["jwt_sign(", "jwt_verify(", "sign_value(", "verify_value("] {
            let Some(at) = line.find(call) else { continue };
            let args = top_level_args(&line[at + call.len()..]);
            if let Some(secret) = args.get(1)
                && (secret.starts_with('"') || secret.starts_with('\''))
            {
                diags.push(LintDiagnostic {
                    file: filename.to_string(),
                    line: idx + 1,
                    severity: "warning",
                    code: "W003",
                    message: format!(
                        "{} is given a string literal as the signing secret: it ends up in version \
                         control and skips the production check. Omit it to use APP_SECRET",
                        call.trim_end_matches('(')
                    ),
                });
            }
        }
    }
    diags
}

#[derive(Debug)]
pub struct LintDiagnostic {
    pub file: String,
    pub line: usize,
    pub severity: &'static str,
    pub code: &'static str,
    pub message: String,
}

pub fn lint_source(filename: &str, raw: &str) -> Vec<LintDiagnostic> {
    let mut diags = Vec::new();

    if filename.ends_with(".html") {
        if let Err(e) = crate::template::compile_template(raw) {
            diags.push(LintDiagnostic {
                file: filename.to_string(),
                line: 1,
                severity: "error",
                code: "E001",
                message: format!("template syntax error: {e}"),
            });
        }
        diags.extend(lint_raw_interpolation(filename, raw));
        diags.extend(lint_hand_written_version(filename, raw));
        diags.extend(crate::lint_rules::lint_loop_shadow(filename, raw));
        diags.extend(crate::lint_rules::lint_form_submit(filename, raw));
        diags.extend(crate::lint_rules::lint_event_handler_interpolation(
            filename, raw,
        ));
        return diags;
    }

    diags.extend(lint_inline_secret(filename, raw));
    diags.extend(crate::lint_rules::lint_delete(filename, raw));
    diags.extend(crate::lint_rules::lint_duplicate_keys(filename, raw));
    diags.extend(crate::lint_rules::lint_form_submit(filename, raw));

    // 1b. Components that return markup as a string are escaped by the
    //     renderer, which is often a surprise. The warning points to
    //     `html.raw(...)` as the explicit way to emit markup.
    if filename.ends_with(".tyl") {
        for (idx, line) in raw.lines().enumerate() {
            let trimmed = line.trim();
            let looks_like_markup =
                trimmed.starts_with("return \"") && trimmed.contains('<') && trimmed.ends_with('"');
            if !looks_like_markup {
                continue;
            }
            diags.push(LintDiagnostic {
                file: filename.to_string(),
                line: idx + 1,
                severity: "warning",
                code: "W002",
                message: "this component returns a string, which is escaped when rendered — \
                          return html.raw(...) to emit markup, or return html.template(...)"
                    .to_string(),
            });
        }
    }

    // 1. Real Luau / LuaX syntax check
    match prepare_source(raw, filename) {
        Ok(prepared) => {
            let lua = Lua::new();
            if let Err(e) = lua.load(&prepared).set_name(filename).into_function() {
                diags.push(LintDiagnostic {
                    file: filename.to_string(),
                    line: 1,
                    severity: "error",
                    code: "E002",
                    message: format!("syntax error: {e}"),
                });
            }
        }
        Err(e) => {
            diags.push(LintDiagnostic {
                file: filename.to_string(),
                line: 1,
                severity: "error",
                code: "E002",
                message: format!("transpile error: {e}"),
            });
        }
    }

    // 2. Static style & safety checks
    for (idx, line) in raw.lines().enumerate() {
        let line_no = idx + 1;
        if line.ends_with(' ') || line.ends_with('\t') {
            diags.push(LintDiagnostic {
                file: filename.to_string(),
                line: line_no,
                severity: "warn",
                code: "W003",
                message: "trailing whitespace".to_string(),
            });
        }
        let trimmed = line.trim();
        if trimmed.contains("loadstring(") {
            diags.push(LintDiagnostic {
                file: filename.to_string(),
                line: line_no,
                severity: "warn",
                code: "W002",
                message: "avoid `loadstring()` in production code".to_string(),
            });
        }
    }

    diags
}

pub fn run_lint(paths: &[PathBuf], json: bool) -> Result<()> {
    let files = collect_targets(paths, true)?;
    if files.is_empty() {
        if json {
            println!(
                "{}",
                serde_json::json!({ "ok": true, "items": [], "files": 0 })
            );
        } else {
            println!("No files found to lint.");
        }
        return Ok(());
    }

    let mut errors = 0usize;
    let mut warnings = 0usize;
    let mut items = Vec::new();
    let (mut sources, mut templates) = (0usize, 0usize);

    for file in &files {
        let raw = std::fs::read_to_string(file)
            .with_context(|| format!("failed to read '{}'", file.display()))?;
        let fname = file.display().to_string();
        if fname.ends_with(".html") {
            templates += 1;
        } else {
            sources += 1;
        }
        for d in lint_source(&fname, &raw) {
            if d.severity == "error" {
                errors += 1;
            } else {
                warnings += 1;
            }
            if json {
                items.push(serde_json::json!({
                    "name": format!("{}:{} {}", d.file, d.line, d.code),
                    "status": if d.severity == "error" { "error" } else { "warning" },
                    "message": d.message,
                }));
            } else {
                eprintln!(
                    "{}:{}: [{}] {}: {}",
                    d.file, d.line, d.severity, d.code, d.message
                );
            }
        }
    }

    // What the run covered and what it cannot see, so a reader (or an agent) does not take a clean
    // lint for more than it is.
    let mut not_verified =
        vec!["types and runtime behaviour: lint reads the text only".to_string()];
    if templates == 0 {
        not_verified.push("no templates (.html) were linted".to_string());
    }
    if sources == 0 {
        not_verified.push("no source files (.tyl, .lua, .luax) were linted".to_string());
    }
    let verified = format!(
        "{} file(s): {sources} source, {templates} template",
        files.len()
    );

    if json {
        println!(
            "{}",
            serde_json::json!({
                "ok": errors == 0,
                "errors": errors,
                "warnings": warnings,
                "files": files.len(),
                "items": items,
                "summary": { "verified": [verified], "not_verified": not_verified },
            })
        );
        if errors > 0 {
            std::process::exit(1);
        }
        return Ok(());
    }
    if errors > 0 {
        bail!(
            "lint failed: {errors} error(s), {warnings} warning(s) across {} file(s)",
            files.len()
        );
    }
    println!(
        "Lint passed: 0 errors, {warnings} warning(s) across {} file(s).",
        files.len()
    );
    println!(
        "Checked: {verified}. Not checked: {}.",
        not_verified.join("; ")
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callbacks_inside_calls_get_one_indent_level() {
        let src = "describe(\"x\", function()\ntest(\"y\", function()\nlocal a = {1, 2}\nexpect(a).to_be(1)\nend)\nend)\n";
        let want = "describe(\"x\", function()\n    test(\"y\", function()\n        local a = {1, 2}\n        expect(a).to_be(1)\n    end)\nend)\n";
        assert_eq!(format_lua_source(src, 4), want);
    }

    #[test]
    fn luau_if_expressions_are_not_blocks() {
        let src = "local function f(a)\nlocal c = if a == 1 then \"x\" elseif a == 2 then \"y\" else \"z\"\nreturn c\nend\n";
        let want = "local function f(a)\n    local c = if a == 1 then \"x\" elseif a == 2 then \"y\" else \"z\"\n    return c\nend\n";
        assert_eq!(format_lua_source(src, 4), want);
    }

    #[test]
    fn luax_markup_keeps_its_relative_indentation() {
        let src = "local function C()\n    return (\n        <div>\n            <b>{x}</b>\n        </div>\n    )\nend\n";
        assert_eq!(format_lua_source(src, 4), src);
        // The enclosing code is re-indented and the markup follows it.
        let messy =
            "local function C()\nreturn (\n    <div>\n        <b>{x}</b>\n    </div>\n)\nend\n";
        assert_eq!(format_lua_source(messy, 4), src);
    }

    #[test]
    fn brackets_and_keywords_inside_strings_do_not_indent() {
        let src = "local a = \"(\"\nlocal b = 'end {'\nlocal c = 1 -- function(\nprint(a)\n";
        assert_eq!(format_lua_source(src, 4), src);
    }

    #[test]
    fn else_branches_and_method_names_are_positioned() {
        let src = "if a then\nx()\nelseif b then\ny()\nelse\nz()\nend\nt.end_ = 1\nt:do_it()\nlocal e = obj.end\n";
        let want = "if a then\n    x()\nelseif b then\n    y()\nelse\n    z()\nend\nt.end_ = 1\nt:do_it()\nlocal e = obj.end\n";
        assert_eq!(format_lua_source(src, 4), want);
    }

    #[test]
    fn formatting_is_idempotent_on_the_scaffolds() {
        for (_, src) in [
            (
                "",
                include_str!("../templates/init_api_project/src/app.tyl"),
            ),
            (
                "",
                include_str!("../templates/init_api_project/src/apps/items/routes.tyl"),
            ),
            (
                "",
                include_str!("../templates/init_api_project/src/apps/items/items_test.tyl"),
            ),
        ] {
            let once = format_lua_source(src, 4);
            assert_eq!(format_lua_source(&once, 4), once);
            assert_eq!(once, src, "scaffold is not `ob fmt` clean");
        }
    }

    #[test]
    fn a_hand_written_version_query_is_flagged_and_asset_is_not() {
        let codes = |src: &str| -> Vec<&'static str> {
            lint_source("a.html", src).iter().map(|d| d.code).collect()
        };
        assert!(codes(r#"<link href="/public/a.css?v=3">"#).contains(&"W004"));
        assert!(codes("<script src='/public/a.js?v=abc'></script>").contains(&"W004"));
        assert!(!codes(r#"<link href="{{ asset('a.css') }}">"#).contains(&"W004"));
    }

    #[test]
    fn formats_lua_blocks_cleanly() {
        let input = "local function add(a, b)\nreturn a + b\nend\n";
        let expected = "local function add(a, b)\n    return a + b\nend\n";
        assert_eq!(format_lua_source(input, 4), expected);
    }

    #[test]
    fn lints_valid_and_invalid_lua() {
        let ok = lint_source("test.tyl", "local x: number = 42\nreturn x\n");
        assert!(ok.is_empty());

        let bad = lint_source("bad.tyl", "local function broken(\n");
        assert!(bad.iter().any(|d| d.severity == "error"));
    }

    #[test]
    fn a_literal_signing_secret_is_a_warning() {
        let has_w003 = |src: &str| lint_source("a.tyl", src).iter().any(|d| d.code == "W003");
        assert!(has_w003(
            "local t = auth.jwt_sign({ sub = 1 }, \"hunter2\")\n"
        ));
        assert!(has_w003(
            "local t = auth.jwt_sign({ sub = {1, 2} }, 'x', { ttl = 60 })\n"
        ));
        // No explicit secret, or one that comes from a variable, is fine.
        assert!(!has_w003("local t = auth.jwt_sign({ sub = 1 })\n"));
        assert!(!has_w003(
            "local t = auth.jwt_sign({ sub = 1 }, env.get(\"K\"))\n"
        ));
        assert!(!has_w003(
            "local t = auth.jwt_sign({ sub = \"a,b\" }, secret)\n"
        ));
    }
}
