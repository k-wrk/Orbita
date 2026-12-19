//! The text checks of `ob lint` that need no parsing: raw interpolation, a hand-written version, inline secrets.

use super::LintDiagnostic;

/// Flags raw interpolation (`{{{ … }}}`) in templates.
///
/// A raw interpolation emits the value **unescaped**, which is an XSS vector
/// inside `<script>` and breaks out of an HTML attribute. It is a legitimate
/// tool for trusted markup, so it is reported as a warning — and a file can opt
/// out with the `ob:trusted-html` marker at the top.
pub(super) fn lint_raw_interpolation(filename: &str, raw: &str) -> Vec<LintDiagnostic> {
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
pub(super) fn lint_hand_written_version(filename: &str, raw: &str) -> Vec<LintDiagnostic> {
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
pub(super) fn top_level_args(text: &str) -> Vec<String> {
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
pub(super) fn lint_inline_secret(filename: &str, raw: &str) -> Vec<LintDiagnostic> {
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
