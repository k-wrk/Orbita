//! Lint rules for the sharp edges an app trips on: each one is a call or a name that looks right,
//! runs, and does something else.
//!
//! `W005` `Model:delete(...)` that removes nothing · `W006` a template loop variable that hides a
//! global · `W007` a table key written twice · `W008` `form.submit()`, which skips the `submit`
//! event (use `requestSubmit()`) · `W009` `{{ }}` inside an `on...="..."` attribute, which puts page data into JavaScript.

use crate::fmt_lint::LintDiagnostic;
use std::collections::HashSet;

fn diag(file: &str, line: usize, code: &'static str, message: &str) -> LintDiagnostic {
    LintDiagnostic {
        file: file.to_string(),
        line,
        severity: "warning",
        code,
        message: message.to_string(),
    }
}

/// Names a template can see from the runtime; a loop variable with one of these names hides it.
const TEMPLATE_GLOBALS: [&str; 14] = [
    "t",
    "ctx",
    "asset",
    "flash",
    "csrf_token",
    "html",
    "json",
    "string",
    "table",
    "math",
    "os",
    "pairs",
    "ipairs",
    "require",
];

/// `Model:delete(id)` and `Model:delete()` with no `:where(...)`/`:exec()` after it.
pub fn lint_delete(file: &str, raw: &str) -> Vec<LintDiagnostic> {
    let lines: Vec<&str> = raw.lines().collect();
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let Some(at) = line.find(":delete(") else {
            continue;
        };
        let after = &line[at + ":delete(".len()..];
        let args_empty = after.trim_start().starts_with(')');
        if !args_empty {
            out.push(diag(
                file,
                i + 1,
                "W005",
                "`:delete(...)` takes no arguments and only builds a query: to remove one row use `destroy(id)`",
            ));
            continue;
        }
        let rest = after.trim_start()[1..].trim();
        let chained = rest.starts_with(':')
            || rest.starts_with('.')
            || (rest.is_empty()
                && lines[i + 1..]
                    .iter()
                    .map(|l| l.trim())
                    .find(|l| !l.is_empty())
                    .is_some_and(|l| l.starts_with(':') || l.starts_with('.')));
        let used = !rest.is_empty() && !chained; // e.g. `local q = Model:delete()`: kept for later
        if !chained && !used {
            out.push(diag(
                file,
                i + 1,
                "W005",
                "`:delete()` only builds a query: end it with `:where(...):exec()`, or use `destroy(id)` for one row",
            ));
        }
    }
    out
}

/// `@for (t of items)` where `t` is also a template global.
pub fn lint_loop_shadow(file: &str, raw: &str) -> Vec<LintDiagnostic> {
    let mut out = Vec::new();
    for (i, line) in raw.lines().enumerate() {
        let mut rest = line;
        while let Some(at) = rest.find("@for") {
            rest = &rest[at + 4..];
            let header = rest.trim_start().trim_start_matches('(').trim_start();
            let var: String = header
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            let tail = header[var.len()..].trim_start();
            if TEMPLATE_GLOBALS.contains(&var.as_str())
                && (tail.starts_with("in ") || tail.starts_with("of "))
            {
                out.push(diag(
                    file,
                    i + 1,
                    "W006",
                    &format!(
                        "the loop variable `{var}` hides the global `{var}` inside the loop: pick another name"
                    ),
                ));
            }
        }
    }
    out
}

/// `something.submit()` in a page script: it sends the form without the `submit` event.
pub fn lint_form_submit(file: &str, raw: &str) -> Vec<LintDiagnostic> {
    let mut out = Vec::new();
    for (i, line) in raw.lines().enumerate() {
        let mut from = 0;
        while let Some(p) = line[from..].find(".submit(") {
            let at = from + p;
            from = at + 8;
            let before = line[..at].chars().next_back();
            if before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == ')' || c == ']') {
                out.push(diag(
                    file,
                    i + 1,
                    "W008",
                    "`form.submit()` skips the `submit` event (and anything listening to it): use `form.requestSubmit()`",
                ));
                break;
            }
        }
    }
    out
}

/// `{{ expr }}` inside an `onclick="..."`-style attribute. The template escapes HTML, not JavaScript: a name such as
/// `O'Brien` is turned back into a quote by the browser before the script runs, so the text can break out of the string.
pub fn lint_event_handler_interpolation(file: &str, raw: &str) -> Vec<LintDiagnostic> {
    let mut out = Vec::new();
    for (i, line) in raw.lines().enumerate() {
        let bytes = line.as_bytes();
        let mut from = 0;
        while let Some(p) = line[from..].find(" on") {
            let start = from + p + 3;
            from = start;
            let mut j = start;
            while j < bytes.len() && bytes[j].is_ascii_lowercase() {
                j += 1;
            }
            if j == start || bytes.get(j) != Some(&b'=') {
                continue;
            }
            let Some(&q @ (b'"' | b'\'')) = bytes.get(j + 1) else {
                continue;
            };
            let value = &line[j + 2..];
            let end = value.find(q as char).unwrap_or(value.len());
            if value[..end].contains("{{") || value.contains("{{") && !value.contains(q as char) {
                out.push(diag(
                    file,
                    i + 1,
                    "W009",
                    "`{{ }}` inside an event attribute (`onclick`, `onsubmit`...) puts page data into JavaScript, and HTML escaping does not protect it: use a fixed text, or a `data-` attribute that the script reads",
                ));
                break;
            }
        }
    }
    out
}

/// A key written twice in one Lua table constructor: the later one silently wins.
pub fn lint_duplicate_keys(file: &str, raw: &str) -> Vec<LintDiagnostic> {
    let c: Vec<char> = raw.chars().collect();
    let mut out = Vec::new();
    let mut stack: Vec<HashSet<String>> = Vec::new();
    let mut line = 1usize;
    let mut i = 0;
    let mut expect_key = false;
    while i < c.len() {
        let ch = c[i];
        match ch {
            '\n' => {
                line += 1;
                i += 1;
            }
            '-' if c.get(i + 1) == Some(&'-') => {
                // comment: `--[[ ... ]]` or to the end of the line
                if c[i + 2..].starts_with(&['[', '[']) {
                    let mut j = i + 4;
                    while j + 1 < c.len() && !(c[j] == ']' && c[j + 1] == ']') {
                        if c[j] == '\n' {
                            line += 1;
                        }
                        j += 1;
                    }
                    i = j + 2;
                } else {
                    while i < c.len() && c[i] != '\n' {
                        i += 1;
                    }
                }
            }
            '"' | '\'' => {
                let q = ch;
                i += 1;
                while i < c.len() && c[i] != q && c[i] != '\n' {
                    if c[i] == '\\' {
                        i += 1;
                    }
                    i += 1;
                }
                i += 1;
                expect_key = false;
            }
            '{' => {
                stack.push(HashSet::new());
                expect_key = true;
                i += 1;
            }
            '}' => {
                stack.pop();
                expect_key = false;
                i += 1;
            }
            ',' | ';' => {
                expect_key = !stack.is_empty();
                i += 1;
            }
            c0 if c0.is_whitespace() => i += 1,
            c0 if expect_key && (c0.is_alphabetic() || c0 == '_') => {
                let start = i;
                while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') {
                    i += 1;
                }
                let name: String = c[start..i].iter().collect();
                let mut j = i;
                while j < c.len() && (c[j] == ' ' || c[j] == '\t') {
                    j += 1;
                }
                if c.get(j) == Some(&'=') && c.get(j + 1) != Some(&'=') {
                    if let Some(set) = stack.last_mut()
                        && !set.insert(name.clone())
                    {
                        out.push(diag(
                            file,
                            line,
                            "W007",
                            &format!("the key `{name}` is written twice in this table: the later one wins and the first is lost"),
                        ));
                    }
                    i = j + 1;
                }
                expect_key = false;
            }
            _ => {
                expect_key = false;
                i += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(d: Vec<LintDiagnostic>) -> Vec<&'static str> {
        d.iter().map(|d| d.code).collect()
    }

    #[test]
    fn delete_that_removes_nothing_is_flagged_and_a_real_delete_is_not() {
        assert_eq!(
            codes(lint_delete("a.tyl", "Posts:delete(post.id)")),
            ["W005"]
        );
        assert_eq!(codes(lint_delete("a.tyl", "Posts:delete()")), ["W005"]);
        assert!(lint_delete("a.tyl", "Posts:delete():where(\"id\", 1):exec()").is_empty());
        assert!(
            lint_delete(
                "a.tyl",
                "Posts:delete()\n    :where(\"id\", 1)\n    :exec()"
            )
            .is_empty()
        );
        assert!(lint_delete("a.tyl", "Posts:destroy(post.id)").is_empty());
    }

    #[test]
    fn a_loop_variable_named_like_a_global_is_flagged() {
        assert_eq!(
            codes(lint_loop_shadow("a.html", "@for (t of tasks) {")),
            ["W006"]
        );
        assert_eq!(
            codes(lint_loop_shadow("a.html", "<li>@for (ctx in rows) {")),
            ["W006"]
        );
        assert!(lint_loop_shadow("a.html", "@for (task of tasks) {").is_empty());
        assert!(lint_loop_shadow("a.html", "{{ t('title') }}").is_empty());
    }

    #[test]
    fn data_inside_an_event_attribute_is_flagged_and_a_fixed_one_is_not() {
        let bad = "<form onsubmit=\"return confirm('Remove {{ name }}?')\">";
        assert_eq!(
            codes(lint_event_handler_interpolation("a.html", bad)),
            vec!["W009"]
        );
        let fine = "<form onsubmit=\"return confirm('Sure?')\" data-name=\"{{ name }}\">";
        assert!(lint_event_handler_interpolation("a.html", fine).is_empty());
        assert!(lint_event_handler_interpolation("a.html", "<p>one {{ x }}</p>").is_empty());
    }

    #[test]
    fn form_submit_is_flagged_and_request_submit_is_not() {
        assert_eq!(
            codes(lint_form_submit("a.html", "<script>form.submit()</script>")),
            ["W008"]
        );
        assert_eq!(
            codes(lint_form_submit("a.html", "document.forms[0].submit();")),
            ["W008"]
        );
        assert!(lint_form_submit("a.html", "form.requestSubmit();").is_empty());
        assert!(lint_form_submit("a.html", "function submit() {}").is_empty());
    }

    #[test]
    fn a_duplicate_table_key_is_flagged_but_the_same_name_in_another_table_is_not() {
        let dup = "local m = {\n  title = \"a\",\n  body = \"b\",\n  title = \"c\",\n}";
        let d = lint_duplicate_keys("a.tyl", dup);
        assert_eq!(codes(d), ["W007"]);
        let ok = "local m = { title = 1, nested = { title = 2 }, other = { title = 3 } }\nlocal x = a == b\n-- title = 1, title = 2\nlocal s = \"{ a = 1, a = 2 }\"";
        assert!(
            lint_duplicate_keys("a.tyl", ok).is_empty(),
            "{:?}",
            lint_duplicate_keys("a.tyl", ok)
        );
        let d = lint_duplicate_keys("a.tyl", "return { en = { hello = \"x\", hello = \"y\" } }");
        assert_eq!(d.len(), 1);
    }
}
