use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// A single parsed frame from a Lua/TypeLua stack traceback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackFrame {
    pub file: String,
    pub line: Option<usize>,
    pub func: String,
    pub is_app: bool,
}

/// Structured representation of a runtime, syntax, or framework error.
#[derive(Debug, Clone)]
pub struct ParsedError {
    pub kind: String,
    pub message: String,
    pub primary_file: Option<String>,
    pub primary_line: Option<usize>,
    pub frames: Vec<StackFrame>,
    pub raw: String,
}

/// Parses an mlua / anyhow error string into structured diagnostics + stack frames.
pub fn parse_error(raw: &str) -> ParsedError {
    let trimmed = raw.trim();
    let (head_part, trace_part) = match trimmed.split_once("stack traceback:") {
        Some((h, t)) => (h.trim(), Some(t)),
        None => (trimmed, None),
    };

    // Determine error kind and clean head message
    let (kind, mut message) = classify_head(head_part);

    // Check if head itself starts with `file:line: msg` or `[string "file"]:line: msg`
    let mut head_loc: Option<(String, usize)> = None;
    if let Some((file, line, rest)) = extract_inline_location(&message) {
        head_loc = Some((file, line));
        if !rest.is_empty() {
            message = rest;
        }
    }

    // Parse stack frames
    let mut frames = Vec::new();
    if let Some(trace) = trace_part {
        for raw_line in trace.lines() {
            let line = raw_line.trim().trim_start_matches('>').trim();
            if line.is_empty() || line == "..." {
                continue;
            }
            if let Some(frame) = parse_trace_line(line) {
                frames.push(frame);
            }
        }
    }

    // Pick primary location: prefer first app frame with a line number, else head_loc, else first frame
    let primary = frames
        .iter()
        .find(|f| f.is_app && f.line.is_some())
        .map(|f| (f.file.clone(), f.line))
        .or_else(|| head_loc.map(|(f, l)| (f, Some(l))))
        .or_else(|| frames.first().map(|f| (f.file.clone(), f.line)));

    let (primary_file, primary_line) = match primary {
        Some((f, l)) => (Some(f), l),
        None => (None, None),
    };

    ParsedError {
        kind,
        message,
        primary_file,
        primary_line,
        frames,
        raw: trimmed.to_string(),
    }
}

fn classify_head(head: &str) -> (String, String) {
    let mut msg = head.trim();
    let mut kind = "Error".to_string();

    // Unwrap nested anyhow / mlua prefixes iteratively
    loop {
        if let Some(rest) = msg.strip_prefix("runtime error:") {
            kind = "RuntimeError".to_string();
            msg = rest.trim();
            continue;
        }
        if let Some(rest) = msg.strip_prefix("syntax error:") {
            kind = "SyntaxError".to_string();
            msg = rest.trim();
            continue;
        }
        if let Some(rest) = msg.strip_prefix("callback error:") {
            kind = "RuntimeError".to_string();
            msg = rest.trim();
            continue;
        }
        if let Some(rest) = msg.strip_prefix("Internal Server Error:") {
            kind = "ServerError".to_string();
            msg = rest.trim();
            continue;
        }
        break;
    }

    if msg.starts_with("ob:db") {
        kind = "DatabaseError".to_string();
    } else if msg.starts_with("ob:auth") {
        kind = "AuthError".to_string();
    } else if msg.starts_with("ob:cli") {
        kind = "CliError".to_string();
    } else if msg.starts_with("ob:cache") {
        kind = "CacheError".to_string();
    } else if msg.starts_with("template") || msg.contains("template error") {
        kind = "TemplateError".to_string();
    } else if msg.starts_with("permission denied") {
        kind = "PermissionError".to_string();
    }

    (kind, msg.to_string())
}

fn extract_inline_location(s: &str) -> Option<(String, usize, String)> {
    // Pattern 1: `[string "path/to/file.tyl"]:12: message`
    if let Some(rest) = s.strip_prefix("[string \"") {
        if let Some((file, after)) = rest.split_once("\"]:") {
            if let Some((line_str, msg)) = after.split_once(':') {
                if let Ok(line) = line_str.trim().parse::<usize>() {
                    return Some((normalize_file_name(file), line, msg.trim().to_string()));
                }
            }
        }
    }

    // Pattern 2: `path/to/file.tyl:12: message`
    let bytes = s.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b':' {
            let before = &s[..idx];
            // Skip Windows drive letter like `C:\`
            if before.len() == 1 {
                continue;
            }
            if before.ends_with(".tyl")
                || before.ends_with(".lua")
                || before.ends_with(".luax")
                || before.ends_with(".html")
            {
                let after = &s[idx + 1..];
                if let Some((line_str, msg)) = after.split_once(':') {
                    if let Ok(line) = line_str.trim().parse::<usize>() {
                        return Some((normalize_file_name(before), line, msg.trim().to_string()));
                    }
                }
            }
        }
    }
    None
}

fn parse_trace_line(line: &str) -> Option<StackFrame> {
    // `[C]: in ?` or `[C]: in function 'error'`
    if let Some(rest) = line.strip_prefix("[C]:") {
        return Some(StackFrame {
            file: "[C]".to_string(),
            line: None,
            func: rest.trim().to_string(),
            is_app: false,
        });
    }

    // `[string "name"]:line: in ...`
    if let Some(rest) = line.strip_prefix("[string \"") {
        if let Some((name, after)) = rest.split_once("\"]:") {
            let (line_num, func) = split_line_and_func(after);
            let is_internal = name.starts_with("__mlua") || name.starts_with("__orb");
            return Some(StackFrame {
                file: normalize_file_name(name),
                line: line_num,
                func,
                is_app: !is_internal,
            });
        }
    }

    // `path/to/file.tyl:12: in function 'load'`
    if let Some((file, after)) = split_file_prefix(line) {
        let (line_num, func) = split_line_and_func(after);
        let norm = normalize_file_name(file);
        let is_app = !norm.starts_with("[") && !norm.contains("__mlua");
        return Some(StackFrame {
            file: norm,
            line: line_num,
            func,
            is_app,
        });
    }

    None
}

fn split_file_prefix(line: &str) -> Option<(&str, &str)> {
    // Find `:digits:` separator
    let mut start = 0usize;
    while let Some(pos) = line[start..].find(':') {
        let abs = start + pos;
        let after = &line[abs + 1..];
        let digits_len = after.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digits_len > 0 && after.as_bytes().get(digits_len) == Some(&b':') {
            return Some((&line[..abs], after));
        }
        start = abs + 1;
    }
    None
}

fn split_line_and_func(after: &str) -> (Option<usize>, String) {
    if let Some((line_str, func)) = after.split_once(':') {
        let num = line_str.trim().parse::<usize>().ok();
        (num, func.trim().to_string())
    } else {
        (None, after.trim().to_string())
    }
}

fn normalize_file_name(raw: &str) -> String {
    raw.trim().trim_start_matches('@').to_string()
}

/// Reads a source file from disk or from an optional embedded bundle map.
fn read_source_lines(
    file: &str,
    project_dir: &Path,
    embedded: Option<&HashMap<String, Vec<u8>>>,
) -> Option<(String, Vec<String>)> {
    let clean = normalize_file_name(file);
    if clean.is_empty() || clean.starts_with('[') {
        return None;
    }

    // 1. Try embedded files
    if let Some(map) = embedded {
        if let Some(bytes) = map.get(&clean) {
            if let Ok(text) = std::str::from_utf8(bytes) {
                return Some((clean, text.lines().map(|l| l.to_string()).collect()));
            }
        }
    }

    // 2. Try disk path (relative to project_dir or absolute)
    let path = PathBuf::from(&clean);
    let candidate = if path.is_absolute() {
        path
    } else {
        project_dir.join(&path)
    };

    if let Ok(text) = std::fs::read_to_string(&candidate) {
        let display = candidate
            .strip_prefix(project_dir)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| clean);
        return Some((display, text.lines().map(|l| l.to_string()).collect()));
    }

    None
}

// ============================================================================
// Rust-style Terminal Error Formatter (rustc / miette inspired)
// ============================================================================

/// Formats an error with Rust-style ANSI colors, source snippet, caret underline,
/// and concise stack trace, with leading and trailing blank lines for breathing room.
pub fn format_terminal_error(
    raw: &str,
    project_dir: &Path,
    embedded: Option<&HashMap<String, Vec<u8>>>,
) -> String {
    let parsed = parse_error(raw);
    let mut out = String::new();

    // Leading blank line for visual breathing room
    out.push('\n');

    // Header: `error[Kind]: message`
    out.push_str(&format!(
        "\x1b[1;31merror[{}]\x1b[0m\x1b[1m: {}\x1b[0m\n",
        parsed.kind, parsed.message
    ));

    // Source snippet block (if we have a file + line)
    if let (Some(file), Some(line_no)) = (&parsed.primary_file, parsed.primary_line) {
        let source = read_source_lines(file, project_dir, embedded);
        let display_file = source.as_ref().map(|(d, _)| d.as_str()).unwrap_or_else(|| {
            Path::new(file)
                .strip_prefix(project_dir)
                .ok()
                .and_then(|p| p.to_str())
                .unwrap_or(file.as_str())
        });

        let gutter_w = (line_no + 3).to_string().len().max(2);
        let pad = " ".repeat(gutter_w);

        out.push_str(&format!(
            "{pad}\x1b[1;34m-->\x1b[0m {display_file}:{line_no}\n"
        ));

        if let Some((_, ref lines)) = source {
            if line_no >= 1 && line_no <= lines.len() {
                let start = line_no.saturating_sub(3).max(1);
                let end = (line_no + 2).min(lines.len());

                out.push_str(&format!("{pad} \x1b[1;34m|\x1b[0m\n"));
                for n in start..=end {
                    let src_line = &lines[n - 1];
                    if n == line_no {
                        out.push_str(&format!(
                            "\x1b[1;31m{:>width$}\x1b[0m \x1b[1;34m|\x1b[0m {src_line}\n",
                            n,
                            width = gutter_w
                        ));
                        // Caret underline pointing at the non-whitespace span of the failing line
                        let leading_ws = src_line.chars().take_while(|c| c.is_whitespace()).count();
                        let trimmed_len = src_line.trim().chars().count().max(1);
                        let ws_pad = " ".repeat(leading_ws);
                        let carets = "^".repeat(trimmed_len);
                        out.push_str(&format!(
                            "{pad} \x1b[1;34m|\x1b[0m {ws_pad}\x1b[1;31m{carets}\x1b[0m \x1b[31m{}\x1b[0m\n",
                            parsed.message
                        ));
                    } else {
                        out.push_str(&format!(
                            "\x1b[34m{:>width$}\x1b[0m \x1b[1;34m|\x1b[0m \x1b[2m{src_line}\x1b[0m\n",
                            n,
                            width = gutter_w
                        ));
                    }
                }
                out.push_str(&format!("{pad} \x1b[1;34m|\x1b[0m\n"));
            }
        }
    }

    // Concise stack trace (app frames first, dim internal frames)
    let app_frames: Vec<&StackFrame> = parsed.frames.iter().filter(|f| f.is_app).collect();
    if !app_frames.is_empty() {
        out.push_str(&format!("  \x1b[1;33mstack trace:\x1b[0m\n"));
        for (i, frame) in app_frames.iter().take(8).enumerate() {
            let display_file = Path::new(&frame.file)
                .strip_prefix(project_dir)
                .ok()
                .and_then(|p| p.to_str())
                .unwrap_or(&frame.file);
            let loc = match frame.line {
                Some(l) => format!("{display_file}:{l}"),
                None => display_file.to_string(),
            };
            out.push_str(&format!(
                "    \x1b[2m{:>2}.\x1b[0m \x1b[36m{loc}\x1b[0m \x1b[2m{}\x1b[0m\n",
                i + 1,
                frame.func
            ));
        }
    }

    // Trailing blank line for visual breathing room
    out.push('\n');
    out
}

// ============================================================================
// Laravel Ignition-style Browser 500 Dev Error Page
// ============================================================================

pub struct RequestDebugInfo {
    pub method: String,
    pub path: String,
    pub query: String,
    pub params: Vec<(String, String)>,
}

/// Renders a rich, interactive Laravel Ignition-inspired HTML 500 error page
/// for development (`APP_ENV != "production"`).
pub fn render_dev_error_html(
    raw: &str,
    req: &RequestDebugInfo,
    project_dir: &Path,
    embedded: Option<&HashMap<String, Vec<u8>>>,
) -> String {
    let parsed = parse_error(raw);

    // Build pre-rendered snippet panes for each app frame (plus primary location fallback)
    let mut frames_to_show: Vec<(String, Option<usize>, String, bool)> = parsed
        .frames
        .iter()
        .map(|f| {
            let display_file = Path::new(&f.file)
                .strip_prefix(project_dir)
                .ok()
                .and_then(|p| p.to_str())
                .unwrap_or(&f.file)
                .to_string();
            (display_file, f.line, f.func.clone(), f.is_app)
        })
        .collect();

    if frames_to_show.is_empty() {
        if let Some(ref f) = parsed.primary_file {
            let display_file = Path::new(f)
                .strip_prefix(project_dir)
                .ok()
                .and_then(|p| p.to_str())
                .unwrap_or(f)
                .to_string();
            frames_to_show.push((
                display_file,
                parsed.primary_line,
                "in chunk".to_string(),
                true,
            ));
        }
    }

    let first_active_idx = frames_to_show
        .iter()
        .position(|(_, l, _, is_app)| *is_app && l.is_some())
        .unwrap_or(0);

    // Build sidebar frame list HTML + right-pane snippet HTML blocks
    let mut frames_html = String::new();
    let mut snippets_html = String::new();

    for (idx, (display_file, line_opt, func, is_app)) in frames_to_show.iter().enumerate() {
        let active_cls = if idx == first_active_idx {
            " active"
        } else {
            ""
        };
        let kind_cls = if *is_app { "app-frame" } else { "vendor-frame" };
        let line_badge = line_opt.map(|l| format!(":{l}")).unwrap_or_default();
        let tag_label = if *is_app { "APP" } else { "RUNTIME" };

        frames_html.push_str(&format!(
            r#"<button type="button" class="frame-item {kind_cls}{active_cls}" data-frame="{idx}" onclick="selectFrame({idx})">
  <div class="frame-top">
    <span class="frame-tag">{tag_label}</span>
    <span class="frame-func">{func_esc}</span>
  </div>
  <div class="frame-file">{file_esc}<span class="frame-line">{line_badge}</span></div>
</button>"#,
            func_esc = escape_html(func),
            file_esc = escape_html(display_file),
        ));

        let display_style = if idx == first_active_idx {
            "display:block"
        } else {
            "display:none"
        };

        let snippet_body = if let Some(line_no) = line_opt {
            if let Some((_, lines)) = read_source_lines(display_file, project_dir, embedded) {
                render_code_snippet_html(&lines, *line_no, &parsed.message, idx == first_active_idx)
            } else {
                format!(
                    r#"<div class="no-source">Source file not available on disk: <code>{}</code></div>"#,
                    escape_html(display_file)
                )
            }
        } else {
            r#"<div class="no-source">Native / internal runtime frame (no TypeLua source line).</div>"#
                .to_string()
        };

        snippets_html.push_str(&format!(
            r#"<div class="snippet-panel" id="snippet-{idx}" style="{display_style}">
  <div class="snippet-header">
    <div class="snippet-path">
      <span class="dot red"></span><span class="dot yellow"></span><span class="dot green"></span>
      <span class="path-text">{file_esc}</span>{line_pill}
    </div>
    <span class="snippet-func">{func_esc}</span>
  </div>
  {snippet_body}
</div>"#,
            file_esc = escape_html(display_file),
            line_pill = line_opt
                .map(|l| format!(r#"<span class="line-pill">line {l}</span>"#))
                .unwrap_or_default(),
            func_esc = escape_html(func),
        ));
    }

    if snippets_html.is_empty() {
        snippets_html.push_str(
            r#"<div class="snippet-panel"><div class="no-source">No source frame captured for this error.</div></div>"#,
        );
    }

    // Request params rows
    let mut params_rows = String::new();
    if req.params.is_empty() {
        params_rows
            .push_str(r#"<tr><td class="k">Route Params</td><td class="v muted">(none)</td></tr>"#);
    } else {
        let joined: Vec<String> = req
            .params
            .iter()
            .map(|(k, v)| {
                format!(
                    "<code>{}</code> = <code>{}</code>",
                    escape_html(k),
                    escape_html(v)
                )
            })
            .collect();
        params_rows.push_str(&format!(
            r#"<tr><td class="k">Route Params</td><td class="v">{}</td></tr>"#,
            joined.join(", ")
        ));
    }

    let query_display = if req.query.is_empty() {
        r#"<span class="muted">(none)</span>"#.to_string()
    } else {
        format!("<code>?{}</code>", escape_html(&req.query))
    };

    let primary_loc = match (&parsed.primary_file, parsed.primary_line) {
        (Some(f), Some(l)) => {
            let rel = Path::new(f)
                .strip_prefix(project_dir)
                .ok()
                .and_then(|p| p.to_str())
                .unwrap_or(f);
            format!("{rel}:{l}")
        }
        (Some(f), None) => f.clone(),
        _ => "runtime".to_string(),
    };

    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>{kind_esc} — {msg_short} | Orbita</title>
<style>
  :root {{
    --bg: #f8fafc;
    --surface: #ffffff;
    --surface-2: #f1f5f9;
    --border: #e2e8f0;
    --text: #0f172a;
    --muted: #64748b;
    --blue: #2563eb;
    --blue-dark: #1e3a8a;
    --gold: #f59e0b;
    --red: #dc2626;
    --red-soft: rgba(220, 38, 38, 0.12);
    --code-bg: #0f172a;
    --code-text: #e2e8f0;
    --code-muted: #64748b;
    --code-highlight: rgba(239, 68, 68, 0.22);
  }}
  * {{ box-sizing: border-box; }}
  body {{
    margin: 0;
    font-family: -apple-system, BlinkMacSystemFont, "Inter", "Segoe UI", Roboto, sans-serif;
    background: var(--bg);
    color: var(--text);
    line-height: 1.5;
  }}
  .topbar {{
    background: var(--surface);
    border-bottom: 1px solid var(--border);
    padding: 12px 24px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    position: sticky;
    top: 0;
    z-index: 10;
  }}
  .brand {{
    display: flex;
    align-items: center;
    gap: 10px;
    font-weight: 700;
    font-size: 15px;
    color: var(--blue-dark);
  }}
  .brand-dot {{
    width: 10px;
    height: 10px;
    border-radius: 50%;
    background: linear-gradient(135deg, var(--blue), var(--gold));
  }}
  .badges {{
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }}
  .pill {{
    font-size: 12px;
    font-weight: 600;
    padding: 3px 10px;
    border-radius: 999px;
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
  }}
  .pill-status {{ background: #fee2e2; color: #b91c1c; }}
  .pill-env {{ background: #fef3c7; color: #92400e; }}
  .pill-req {{ background: #dbeafe; color: #1d4ed8; }}
  .container {{
    max-width: 1260px;
    margin: 24px auto;
    padding: 0 24px 48px;
    display: flex;
    flex-direction: column;
    gap: 20px;
  }}
  .hero {{
    background: var(--surface);
    border: 1px solid var(--border);
    border-left: 5px solid var(--red);
    border-radius: 10px;
    padding: 22px 26px;
    box-shadow: 0 1px 3px rgba(15, 23, 42, 0.05);
  }}
  .hero-kind {{
    display: inline-block;
    font-size: 12px;
    font-weight: 700;
    letter-spacing: 0.04em;
    text-transform: uppercase;
    color: var(--red);
    background: var(--red-soft);
    padding: 2px 8px;
    border-radius: 5px;
    margin-bottom: 10px;
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
  }}
  .hero-msg {{
    margin: 0 0 10px;
    font-size: 22px;
    font-weight: 700;
    color: var(--text);
    word-break: break-word;
  }}
  .hero-loc {{
    font-size: 13px;
    color: var(--muted);
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
  }}
  .grid {{
    display: grid;
    grid-template-columns: 340px 1fr;
    gap: 20px;
    align-items: start;
  }}
  @media (max-width: 920px) {{
    .grid {{ grid-template-columns: 1fr; }}
  }}
  .card {{
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 10px;
    overflow: hidden;
    box-shadow: 0 1px 3px rgba(15, 23, 42, 0.05);
  }}
  .card-title {{
    padding: 12px 16px;
    font-size: 12px;
    font-weight: 700;
    text-transform: uppercase;
    letter-spacing: 0.05em;
    color: var(--muted);
    background: var(--surface-2);
    border-bottom: 1px solid var(--border);
  }}
  .frame-list {{
    display: flex;
    flex-direction: column;
    max-height: 480px;
    overflow-y: auto;
  }}
  .frame-item {{
    width: 100%;
    text-align: left;
    background: transparent;
    border: none;
    border-bottom: 1px solid var(--border);
    padding: 11px 14px;
    cursor: pointer;
    transition: background 0.12s;
    color: var(--text);
  }}
  .frame-item:last-child {{ border-bottom: none; }}
  .frame-item:hover {{ background: #f8fafc; }}
  .frame-item.active {{
    background: #eff6ff;
    border-left: 3px solid var(--blue);
    padding-left: 11px;
  }}
  .frame-item.vendor-frame {{ opacity: 0.6; }}
  .frame-top {{
    display: flex;
    align-items: center;
    gap: 8px;
    margin-bottom: 4px;
  }}
  .frame-tag {{
    font-size: 10px;
    font-weight: 700;
    padding: 1px 5px;
    border-radius: 4px;
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
  }}
  .app-frame .frame-tag {{ background: #dbeafe; color: #1d4ed8; }}
  .vendor-frame .frame-tag {{ background: #e2e8f0; color: #475569; }}
  .frame-func {{
    font-size: 12px;
    color: var(--muted);
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }}
  .frame-file {{
    font-size: 12.5px;
    font-weight: 600;
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    word-break: break-all;
  }}
  .frame-line {{ color: var(--blue); }}
  .snippet-panel {{
    background: var(--code-bg);
    color: var(--code-text);
    border-radius: 10px;
    overflow: hidden;
    box-shadow: 0 4px 12px rgba(15, 23, 42, 0.12);
  }}
  .snippet-header {{
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 12px 16px;
    background: #1e293b;
    border-bottom: 1px solid #334155;
    gap: 12px;
    flex-wrap: wrap;
  }}
  .snippet-path {{
    display: flex;
    align-items: center;
    gap: 8px;
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    font-size: 13px;
    color: #f8fafc;
  }}
  .dot {{ width: 10px; height: 10px; border-radius: 50%; display: inline-block; }}
  .dot.red {{ background: #ef4444; }}
  .dot.yellow {{ background: #f59e0b; }}
  .dot.green {{ background: #22c55e; }}
  .path-text {{ margin-left: 6px; }}
  .line-pill {{
    background: rgba(239, 68, 68, 0.2);
    color: #fca5a5;
    padding: 2px 7px;
    border-radius: 5px;
    font-size: 11.5px;
    font-weight: 600;
  }}
  .snippet-func {{
    font-size: 12px;
    color: #94a3b8;
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
  }}
  .code-table {{
    width: 100%;
    border-collapse: collapse;
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    font-size: 13px;
    line-height: 1.65;
  }}
  .code-table td {{ padding: 1px 14px; vertical-align: top; }}
  .code-table td.ln {{
    width: 56px;
    text-align: right;
    color: var(--code-muted);
    user-select: none;
    border-right: 1px solid #1e293b;
  }}
  .code-table td.src {{ white-space: pre; overflow-x: auto; }}
  .code-table tr.err-row {{ background: var(--code-highlight); }}
  .code-table tr.err-row td.ln {{
    color: #fca5a5;
    font-weight: 700;
    border-right-color: #ef4444;
  }}
  .code-table tr.err-callout td {{
    background: rgba(220, 38, 38, 0.14);
    color: #fecaca;
    padding: 6px 14px;
    font-size: 12.5px;
    border-top: 1px solid rgba(239, 68, 68, 0.3);
    border-bottom: 1px solid rgba(239, 68, 68, 0.3);
  }}
  .no-source {{
    padding: 28px 20px;
    color: #94a3b8;
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    font-size: 13px;
  }}
  .meta-table {{
    width: 100%;
    border-collapse: collapse;
    font-size: 13.5px;
  }}
  .meta-table td {{
    padding: 10px 16px;
    border-bottom: 1px solid var(--border);
  }}
  .meta-table tr:last-child td {{ border-bottom: none; }}
  .meta-table td.k {{
    width: 180px;
    font-weight: 600;
    color: var(--muted);
  }}
  .meta-table td.v code {{
    background: var(--surface-2);
    padding: 2px 6px;
    border-radius: 4px;
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    font-size: 12.5px;
  }}
  .muted {{ color: var(--muted); }}
  details summary {{
    cursor: pointer;
    padding: 12px 16px;
    font-size: 12px;
    font-weight: 700;
    text-transform: uppercase;
    letter-spacing: 0.05em;
    color: var(--muted);
    background: var(--surface-2);
  }}
  .raw-trace {{
    margin: 0;
    padding: 16px;
    background: #0f172a;
    color: #cbd5e1;
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    font-size: 12px;
    overflow-x: auto;
  }}
</style>
</head>
<body>
  <header class="topbar">
    <div class="brand">
      <span class="brand-dot"></span>
      <span>Orbita Error Debugger</span>
    </div>
    <div class="badges">
      <span class="pill pill-req">{method_esc} {path_esc}</span>
      <span class="pill pill-status">500 Internal Server Error</span>
      <span class="pill pill-env">DEV MODE</span>
    </div>
  </header>

  <main class="container">
    <section class="hero">
      <div class="hero-kind">{kind_esc}</div>
      <h1 class="hero-msg">{msg_esc}</h1>
      <div class="hero-loc">in <strong>{loc_esc}</strong></div>
    </section>

    <section class="grid">
      <div class="card">
        <div class="card-title">Stack Frames ({frame_count})</div>
        <div class="frame-list">
          {frames_html}
        </div>
      </div>

      <div>
        {snippets_html}
      </div>
    </section>

    <section class="card">
      <div class="card-title">Request Context</div>
      <table class="meta-table">
        <tr><td class="k">Method</td><td class="v"><code>{method_esc}</code></td></tr>
        <tr><td class="k">Path</td><td class="v"><code>{path_esc}</code></td></tr>
        <tr><td class="k">Query String</td><td class="v">{query_display}</td></tr>
        {params_rows}
        <tr><td class="k">Tip</td><td class="v muted">Set <code>APP_ENV=production</code> to hide stack traces and source snippets in production.</td></tr>
      </table>
    </section>

    <section class="card">
      <details>
        <summary>Raw Traceback</summary>
        <pre class="raw-trace">{raw_esc}</pre>
      </details>
    </section>
  </main>

  <script>
    function selectFrame(idx) {{
      document.querySelectorAll('.frame-item').forEach(function(el) {{
        el.classList.toggle('active', el.getAttribute('data-frame') === String(idx));
      }});
      document.querySelectorAll('.snippet-panel').forEach(function(el) {{
        el.style.display = (el.id === 'snippet-' + idx) ? 'block' : 'none';
      }});
    }}
  </script>
</body>
</html>"#,
        kind_esc = escape_html(&parsed.kind),
        msg_short = escape_html(&parsed.message.chars().take(60).collect::<String>()),
        msg_esc = escape_html(&parsed.message),
        loc_esc = escape_html(&primary_loc),
        method_esc = escape_html(&req.method),
        path_esc = escape_html(&req.path),
        frame_count = frames_to_show.len(),
        raw_esc = escape_html(&parsed.raw),
    )
}

fn render_code_snippet_html(
    lines: &[String],
    err_line: usize,
    err_msg: &str,
    show_callout: bool,
) -> String {
    if lines.is_empty() || err_line == 0 || err_line > lines.len() {
        return r#"<div class="no-source">Line out of range in source file.</div>"#.to_string();
    }
    let start = err_line.saturating_sub(6).max(1);
    let end = (err_line + 6).min(lines.len());

    let mut rows = String::new();
    for n in start..=end {
        let is_err = n == err_line;
        let cls = if is_err { r#" class="err-row""# } else { "" };
        rows.push_str(&format!(
            r#"<tr{cls}><td class="ln">{n}</td><td class="src">{src}</td></tr>"#,
            src = escape_html(&lines[n - 1]),
        ));
        if is_err && show_callout {
            rows.push_str(&format!(
                r#"<tr class="err-callout"><td class="ln">!</td><td>▲ {msg}</td></tr>"#,
                msg = escape_html(err_msg),
            ));
        }
    }

    format!(r#"<table class="code-table">{rows}</table>"#)
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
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
        let formatted = format_terminal_error(&raw, &dir, None);
        assert!(formatted.contains("error[RuntimeError]"));
        assert!(formatted.contains("demo.tyl:2"));
        assert!(formatted.contains("-->"));
        assert!(formatted.contains("local b = a.foo.bar"));
        assert!(formatted.contains("^^^"));

        let _ = std::fs::remove_dir_all(&dir);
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
}
