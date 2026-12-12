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

/// Formats Lua / TypeLua / Luax source with consistent 4-space indentation,
/// trimmed trailing whitespace, LF line endings, and a single trailing newline.
pub fn format_lua_source(src: &str, indent_width: usize) -> String {
    let mut out = String::with_capacity(src.len() + 16);
    let mut indent: usize = 0;
    let mut in_multiline_str = false;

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
            if trimmed.contains("]]") {
                in_multiline_str = false;
            }
            continue;
        }

        // Dedent BEFORE emitting line if line begins with a closing keyword/delimiter
        let starts_closing = trimmed.starts_with("end") && boundary_after(trimmed, 3)
            || trimmed.starts_with("else") && boundary_after(trimmed, 4)
            || trimmed.starts_with("elseif") && boundary_after(trimmed, 6)
            || trimmed.starts_with("until") && boundary_after(trimmed, 5)
            || trimmed.starts_with('}')
            || trimmed.starts_with(')');

        if starts_closing && indent > 0 {
            indent -= 1;
        }

        for _ in 0..(indent * indent_width) {
            out.push(' ');
        }
        out.push_str(trimmed);
        out.push('\n');

        // Track multi-line strings `[[ ... ]]`
        let code_part = strip_line_comment(trimmed);
        if code_part.contains("[[") && !code_part.contains("]]") {
            in_multiline_str = true;
            continue;
        }

        // Compute net indentation change for the next line
        let opens = count_openers(code_part);
        let closes = count_closers(code_part);
        let adjusted_closes = if starts_closing && closes > 0 {
            closes - 1
        } else {
            closes
        };

        if opens > adjusted_closes {
            indent += opens - adjusted_closes;
        } else if adjusted_closes > opens {
            indent = indent.saturating_sub(adjusted_closes - opens);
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

fn boundary_after(s: &str, idx: usize) -> bool {
    match s.as_bytes().get(idx) {
        None => true,
        Some(b) => !(b.is_ascii_alphanumeric() || *b == b'_'),
    }
}

fn strip_line_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut in_s = false;
    let mut in_d = false;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && (in_s || in_d) {
            i += 2;
            continue;
        }
        if b == b'\'' && !in_d {
            in_s = !in_s;
        } else if b == b'"' && !in_s {
            in_d = !in_d;
        } else if !in_s && !in_d && b == b'-' && bytes.get(i + 1) == Some(&b'-') {
            return &line[..i];
        }
        i += 1;
    }
    line
}

fn count_openers(code: &str) -> usize {
    let mut count = 0usize;
    for tok in code.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
        if matches!(tok, "function" | "then" | "do" | "repeat" | "else") {
            count += 1;
        }
    }
    count += code.chars().filter(|&c| c == '{' || c == '(').count();
    count
}

fn count_closers(code: &str) -> usize {
    let mut count = 0usize;
    for tok in code.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
        if matches!(tok, "end" | "until" | "else" | "elseif") {
            count += 1;
        }
    }
    count += code.chars().filter(|&c| c == '}' || c == ')').count();
    count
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
        return diags;
    }

    // 1b. Componentes que devolvem markup como string sao escapados pelo
    //     renderizador — o que costuma ser uma surpresa. O aviso aponta o
    //     `html.raw(...)` como a forma explicita de emitir markup.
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

pub fn run_lint(paths: &[PathBuf]) -> Result<()> {
    let files = collect_targets(paths, true)?;
    if files.is_empty() {
        println!("No files found to lint.");
        return Ok(());
    }

    let mut errors = 0usize;
    let mut warnings = 0usize;

    for file in &files {
        let raw = std::fs::read_to_string(file)
            .with_context(|| format!("failed to read '{}'", file.display()))?;
        let fname = file.display().to_string();
        for d in lint_source(&fname, &raw) {
            if d.severity == "error" {
                errors += 1;
            } else {
                warnings += 1;
            }
            eprintln!(
                "{}:{}: [{}] {}: {}",
                d.file, d.line, d.severity, d.code, d.message
            );
        }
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
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
