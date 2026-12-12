use std::io::{self, BufRead, BufReader, Write};

use anyhow::Result;
use serde_json::{Value, json};

use crate::fmt_lint::lint_source;

/// Minimal stdio JSON-RPC 2.0 Language Server (`ob lsp`) for VS Code / Zed / Neovim.
/// Provides real-time Luau/TypeLua/HTML diagnostics and `ob:*` stdlib completions.
pub fn run_lsp_stdio() -> Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = stdout.lock();

    while let Some(msg) = read_lsp_message(&mut reader)? {
        let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let id = msg.get("id").cloned();

        match method {
            "initialize" => {
                if let Some(req_id) = id {
                    let resp = json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "capabilities": {
                                "textDocumentSync": 1,
                                "completionProvider": {
                                    "triggerCharacters": [":", ".", "\"", "@"]
                                }
                            },
                            "serverInfo": {
                                "name": "orbita-lsp",
                                "version": env!("CARGO_PKG_VERSION")
                            }
                        }
                    });
                    write_lsp_message(&mut writer, &resp)?;
                }
            }
            "shutdown" => {
                if let Some(req_id) = id {
                    let resp = json!({ "jsonrpc": "2.0", "id": req_id, "result": null });
                    write_lsp_message(&mut writer, &resp)?;
                }
            }
            "exit" => break,
            "textDocument/didOpen" => {
                if let Some(td) = msg.pointer("/params/textDocument") {
                    let uri = td.get("uri").and_then(|v| v.as_str()).unwrap_or("");
                    let text = td.get("text").and_then(|v| v.as_str()).unwrap_or("");
                    publish_diagnostics(&mut writer, uri, text)?;
                }
            }
            "textDocument/didChange" => {
                let uri = msg
                    .pointer("/params/textDocument/uri")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if let Some(text) = msg
                    .pointer("/params/contentChanges/0/text")
                    .and_then(|v| v.as_str())
                {
                    publish_diagnostics(&mut writer, uri, text)?;
                }
            }
            "textDocument/completion" => {
                if let Some(req_id) = id {
                    let resp = json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": orbita_completion_items()
                    });
                    write_lsp_message(&mut writer, &resp)?;
                }
            }
            _ => {
                if let Some(req_id) = id {
                    let resp = json!({ "jsonrpc": "2.0", "id": req_id, "result": null });
                    write_lsp_message(&mut writer, &resp)?;
                }
            }
        }
    }

    Ok(())
}

fn publish_diagnostics(writer: &mut impl Write, uri: &str, text: &str) -> Result<()> {
    let fname = uri.strip_prefix("file://").unwrap_or(uri);
    let diags: Vec<Value> = lint_source(fname, text)
        .into_iter()
        .map(|d| {
            let line = d.line.saturating_sub(1);
            json!({
                "range": {
                    "start": { "line": line, "character": 0 },
                    "end": { "line": line, "character": 120 }
                },
                "severity": if d.severity == "error" { 1 } else { 2 },
                "code": d.code,
                "source": "orbita",
                "message": d.message
            })
        })
        .collect();

    let notif = json!({
        "jsonrpc": "2.0",
        "method": "textDocument/publishDiagnostics",
        "params": {
            "uri": uri,
            "diagnostics": diags
        }
    });
    write_lsp_message(writer, &notif)
}

fn orbita_completion_items() -> Vec<Value> {
    let stdlib = [
        (
            "ob:http",
            "HTTP/1.1 & HTTP/2 server, fetch client & WebSockets",
        ),
        (
            "ob:router",
            "Fullstack router, middlewares, validation, SSR & SSE",
        ),
        (
            "ob:db",
            "Declarative SQLite schema DSL, ORM shortcuts & transactions",
        ),
        (
            "ob:mongo",
            "MongoDB document store: BSON filters & ActiveRecord-style ORM",
        ),
        (
            "ob:sqlite",
            "Low-level bundled SQLite with WAL pool & prepared cache",
        ),
        (
            "ob:cache",
            "Thread-safe in-memory KV cache with TTL & LRU eviction",
        ),
        ("ob:json", "Zero-DOM serde_json encode/decode"),
        (
            "ob:crypto",
            "SHA-256, random_hex & Argon2id password hashing",
        ),
        (
            "ob:log",
            "Structured JSON logger & Prometheus /metrics exposition",
        ),
        ("ob:queue", "SQLite-backed persistent background job queue"),
        ("ob:cron", "Async interval scheduler & non-blocking sleep"),
        ("ob:fs", "Permission-gated filesystem API"),
        ("ob:env", "Permission-gated environment variables"),
        ("ob:path", "Cross-platform path utilities"),
        (
            "ob:embed",
            "Read embedded assets compiled into single-file binary",
        ),
        (
            "ob:html",
            "SSR HTML rendering, templates & asset() cache-busting",
        ),
        ("ob:config", "12-Factor config.toml + env loader"),
    ];

    stdlib
        .iter()
        .map(|(label, detail)| {
            json!({
                "label": label,
                "kind": 9, // Module
                "detail": detail
            })
        })
        .collect()
}

fn read_lsp_message(reader: &mut impl BufRead) -> Result<Option<Value>> {
    let mut content_length: usize = 0;
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some(rest) = trimmed.strip_prefix("Content-Length:") {
            content_length = rest.trim().parse().unwrap_or(0);
        }
    }
    if content_length == 0 {
        return Ok(None);
    }
    let mut buf = vec![0u8; content_length];
    reader.read_exact(&mut buf)?;
    let val: Value = serde_json::from_slice(&buf)?;
    Ok(Some(val))
}

fn write_lsp_message(writer: &mut impl Write, msg: &Value) -> Result<()> {
    let body = serde_json::to_string(msg)?;
    write!(writer, "Content-Length: {}\r\n\r\n{}", body.len(), body)?;
    writer.flush()?;
    Ok(())
}
