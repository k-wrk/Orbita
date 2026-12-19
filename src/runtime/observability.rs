use crate::style::Style;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use mlua::{Lua, Result as LuaResult, Table, Value};

// ============================================================================
// Structured JSON Logger (`ob:log`)
// ============================================================================

const LEVEL_DEBUG: u8 = 0;
const LEVEL_INFO: u8 = 1;
const LEVEL_WARN: u8 = 2;
const LEVEL_ERROR: u8 = 3;

static MIN_LOG_LEVEL: AtomicU8 = AtomicU8::new(LEVEL_INFO);

fn parse_level(s: &str) -> u8 {
    match s.to_ascii_lowercase().as_str() {
        "debug" => LEVEL_DEBUG,
        "info" => LEVEL_INFO,
        "warn" | "warning" => LEVEL_WARN,
        "error" => LEVEL_ERROR,
        _ => LEVEL_INFO,
    }
}

/// Whether logs should be emitted as JSON.
///
/// `LOG_FORMAT` wins; otherwise the decision follows the *resolved*
/// application environment, so `config.toml` and the environment cannot
/// disagree about whether the app is in production.
fn is_json_log_mode(project_dir: &std::path::Path) -> bool {
    if let Ok(fmt) = std::env::var("LOG_FORMAT") {
        return fmt.eq_ignore_ascii_case("json");
    }
    crate::config::AppConfig::load(project_dir).is_prod()
}

fn unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn emit_log(
    level_num: u8,
    level_name: &str,
    msg: &str,
    fields: Option<Value>,
    project_dir: &std::path::Path,
) -> LuaResult<()> {
    if level_num < MIN_LOG_LEVEL.load(Ordering::Relaxed) {
        return Ok(());
    }

    let ctx_fields = crate::runtime::context::current_context_snapshot();
    let ts = unix_ms();
    if is_json_log_mode(project_dir) {
        let mut obj = serde_json::Map::new();
        obj.insert("ts".into(), serde_json::Value::from(ts as u64));
        obj.insert("level".into(), serde_json::Value::String(level_name.into()));
        obj.insert("msg".into(), serde_json::Value::String(msg.into()));
        if !ctx_fields.is_empty() {
            let mut ctx_obj = serde_json::Map::new();
            for (k, v) in ctx_fields {
                ctx_obj.insert(k, v);
            }
            obj.insert("context".into(), serde_json::Value::Object(ctx_obj));
        }
        if let Some(f) = fields
            && !matches!(f, Value::Nil)
            && let Ok(v) = serde_json::to_value(&f)
        {
            obj.insert("fields".into(), v);
        }
        let line = serde_json::Value::Object(obj).to_string();
        if level_num >= LEVEL_ERROR {
            eprintln!("{line}");
        } else {
            println!("{line}");
        }
    } else {
        let ctx_str = if ctx_fields.is_empty() {
            String::new()
        } else {
            serde_json::to_string(&ctx_fields)
                .map(|s| format!(" ctx={s}"))
                .unwrap_or_default()
        };
        let extra = match fields {
            Some(f) if !matches!(f, Value::Nil) => serde_json::to_string(&f)
                .map(|s| format!(" {s}"))
                .unwrap_or_default(),
            _ => String::new(),
        };
        let line = format!("[{level_name}] {msg}{ctx_str}{extra}");
        if level_num >= LEVEL_ERROR {
            eprintln!("{line}");
        } else {
            println!("{line}");
        }
    }
    Ok(())
}

// ============================================================================
// Access log: one line per request
// ============================================================================

/// How the access log is written, decided once when the server starts.
struct AccessLog {
    enabled: bool,
    json: bool,
    /// Short request ids and colours: stdout is a terminal, or `ORBITA_LOG_SHORT_ID` is set. Asked once, not per request.
    short_id: bool,
}

static ACCESS_LOG: OnceLock<AccessLog> = OnceLock::new();

/// Where access lines go when stdout is not a terminal: a buffer a background thread empties every
/// 50 ms (and `flush_access_log` empties at shutdown), so a busy server does one write for many lines
/// instead of one per request. On a terminal the lines are written as they come.
static ACCESS_SINK: OnceLock<std::sync::Mutex<std::io::BufWriter<std::io::Stdout>>> =
    OnceLock::new();

fn access_sink() -> Option<&'static std::sync::Mutex<std::io::BufWriter<std::io::Stdout>>> {
    ACCESS_SINK.get()
}

/// Writes what the access log still holds. Called when the server stops.
pub fn flush_access_log() {
    if let Some(sink) = access_sink()
        && let Ok(mut w) = sink.lock()
    {
        let _ = std::io::Write::flush(&mut *w);
    }
}

/// For a panic hook: writes what the log holds, without waiting for a lock the panicking thread may
/// itself be holding (a panic while a line was being written).
pub fn flush_access_log_nowait() {
    if let Some(sink) = access_sink()
        && let Ok(mut w) = sink.try_lock()
    {
        let _ = std::io::Write::flush(&mut *w);
    }
}

fn start_access_sink() {
    if std::io::IsTerminal::is_terminal(&std::io::stdout())
        || std::env::var("ORBITA_ACCESS_LOG_BUFFER").is_ok_and(|v| {
            matches!(
                v.to_ascii_lowercase().as_str(),
                "off" | "0" | "false" | "no"
            )
        })
    {
        return;
    }
    if ACCESS_SINK
        .set(std::sync::Mutex::new(std::io::BufWriter::with_capacity(
            64 * 1024,
            std::io::stdout(),
        )))
        .is_ok()
    {
        let _ = std::thread::Builder::new()
            .name("access-log-flush".into())
            .spawn(|| {
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    flush_access_log();
                }
            });
    }
}

/// Called when the HTTP server starts. `ORBITA_ACCESS_LOG=off` (or `0`, `false`) turns the log off.
pub fn init_access_log(project_dir: &std::path::Path) {
    let enabled = !matches!(
        std::env::var("ORBITA_ACCESS_LOG")
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str(),
        "off" | "0" | "false" | "no"
    );
    if enabled {
        start_access_sink();
    }
    let _ = ACCESS_LOG.set(AccessLog {
        enabled,
        short_id: std::io::IsTerminal::is_terminal(&std::io::stdout())
            || std::env::var_os("ORBITA_LOG_SHORT_ID").is_some(),
        json: is_json_log_mode(project_dir),
    });
}

/// The color of a status code: 2xx green, 3xx cyan, 4xx yellow, 5xx red.
fn paint_status(st: &Style, status: u16) -> String {
    let text = status.to_string();
    match status {
        500.. => st.bold_red(text),
        400..=499 => st.bold_yellow(text),
        300..=399 => st.cyan(text),
        _ => st.green(text),
    }
}

/// Width of the path column. A longer path is cut with `…` on a terminal so the columns stay lined up;
/// in a pipe or a file it is kept whole.
const PATH_COLUMN: usize = 32;

/// The request id as shown: on a terminal an ellipsis and the last 8 characters (the first part of a
/// ULID is the time and barely changes between requests, so the tail is what tells them apart); in a
/// pipe, a file or CI the whole id, so a request can still be found by the id the client received.
fn shown_id(request_id: &str, terminal: bool) -> String {
    let chars: Vec<char> = request_id.chars().collect();
    if terminal {
        let tail: String = if chars.len() > 8 {
            chars[chars.len() - 8..].iter().collect()
        } else {
            request_id.to_string()
        };
        // Width 9: the ellipsis and 8 characters.
        let shown = if chars.len() > 8 {
            format!("…{tail}")
        } else {
            tail
        };
        format!("{shown:<9}")
    } else {
        request_id.to_string()
    }
}

/// The line for one finished request. Health, readiness and metrics probes are left out: they run
/// every few seconds and would bury the real traffic. Fixed columns, for example
/// `` info  …AFTD9S4K  GET    /items                           200    3.4ms ``: level, id, method, path,
/// status (green 2xx, cyan 3xx, yellow 4xx, red 5xx) and duration (yellow above 500 ms). `st` is
/// `Style::plain()` for a pipe, a file or a test; `terminal` shortens the id and the path.
#[allow(clippy::too_many_arguments)]
fn access_line(
    json: bool,
    st: &Style,
    terminal: bool,
    ts_ms: u128,
    method: &str,
    path: &str,
    status: u16,
    duration_ms: f64,
    request_id: &str,
) -> String {
    if json {
        serde_json::json!({
            "ts": ts_ms as u64,
            "level": "info",
            "msg": "request",
            "fields": {
                "method": method,
                "path": path,
                "status": status,
                "duration_ms": (duration_ms * 100.0).round() / 100.0,
                "request_id": request_id,
            },
        })
        .to_string()
    } else {
        let id = shown_id(request_id, terminal);
        let shown_path = if terminal && path.chars().count() > PATH_COLUMN {
            let cut: String = path.chars().take(PATH_COLUMN - 1).collect();
            format!("{cut}…")
        } else {
            path.to_string()
        };
        let pad = " ".repeat(PATH_COLUMN.saturating_sub(shown_path.chars().count()));
        // A slow request stands out.
        let time = format!("{duration_ms:>8.1}ms");
        let time = if duration_ms >= 500.0 {
            st.yellow(time)
        } else {
            st.dim(time)
        };
        format!(
            "{}  {}  {} {shown_path}{pad} {}  {time}",
            st.bold_green(" info"),
            st.dim(id),
            st.bold_cyan(format!("{method:<6}")),
            paint_status(st, status),
        )
    }
}

/// Paths Orbita serves for itself: the health and readiness probes (`/_orbita/`) and the dev client,
/// whose live reload polls `/__orbita/live` every 400ms. None of them is traffic worth a log line.
fn is_internal_path(path: &str) -> bool {
    path.starts_with("/_orbita/") || path.starts_with("/__orbita/")
}

pub fn access_log(
    method: &str,
    path: &str,
    status: u16,
    duration: std::time::Duration,
    request_id: Option<&str>,
) {
    let Some(cfg) = ACCESS_LOG.get() else { return };
    if !cfg.enabled || is_internal_path(path) {
        return;
    }
    // A path comes from the client: keep control characters out of a line-oriented log.
    let path: String = path
        .chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect();
    let line = access_line(
        cfg.json,
        &Style::stdout(),
        cfg.short_id,
        unix_ms(),
        method,
        &path,
        status,
        duration.as_secs_f64() * 1000.0,
        request_id.unwrap_or("-"),
    );
    match access_sink() {
        Some(sink) => {
            if let Ok(mut w) = sink.lock() {
                let _ = std::io::Write::write_all(&mut *w, line.as_bytes());
                let _ = std::io::Write::write_all(&mut *w, b"\n");
            }
        }
        None => println!("{line}"),
    }
}

// ============================================================================
// Prometheus-compatible HTTP & Runtime Metrics
// ============================================================================

const BUCKET_BOUNDS_MS: [f64; 8] = [5.0, 10.0, 25.0, 50.0, 100.0, 250.0, 500.0, 1000.0];

pub struct HttpMetrics {
    pub requests_total: AtomicU64,
    pub requests_2xx: AtomicU64,
    pub requests_4xx: AtomicU64,
    pub requests_5xx: AtomicU64,
    pub in_flight: AtomicU64,
    pub duration_sum_us: AtomicU64,
    pub buckets: [AtomicU64; 9], // 8 finite + +Inf
}

impl HttpMetrics {
    fn new() -> Self {
        Self {
            requests_total: AtomicU64::new(0),
            requests_2xx: AtomicU64::new(0),
            requests_4xx: AtomicU64::new(0),
            requests_5xx: AtomicU64::new(0),
            in_flight: AtomicU64::new(0),
            duration_sum_us: AtomicU64::new(0),
            buckets: std::array::from_fn(|_| AtomicU64::new(0)),
        }
    }

    pub fn record(&self, status: u16, duration_us: u64) {
        self.requests_total.fetch_add(1, Ordering::Relaxed);
        match status {
            200..=399 => {
                self.requests_2xx.fetch_add(1, Ordering::Relaxed);
            }
            400..=499 => {
                self.requests_4xx.fetch_add(1, Ordering::Relaxed);
            }
            _ => {
                self.requests_5xx.fetch_add(1, Ordering::Relaxed);
            }
        }
        self.duration_sum_us
            .fetch_add(duration_us, Ordering::Relaxed);
        let ms = duration_us as f64 / 1000.0;
        for (i, bound) in BUCKET_BOUNDS_MS.iter().enumerate() {
            if ms <= *bound {
                self.buckets[i].fetch_add(1, Ordering::Relaxed);
            }
        }
        self.buckets[8].fetch_add(1, Ordering::Relaxed);
    }
}

static METRICS: OnceLock<HttpMetrics> = OnceLock::new();

pub fn metrics() -> &'static HttpMetrics {
    METRICS.get_or_init(HttpMetrics::new)
}

pub fn render_prometheus_metrics() -> String {
    let m = metrics();
    let total = m.requests_total.load(Ordering::Relaxed);
    let r2xx = m.requests_2xx.load(Ordering::Relaxed);
    let r4xx = m.requests_4xx.load(Ordering::Relaxed);
    let r5xx = m.requests_5xx.load(Ordering::Relaxed);
    let in_flight = m.in_flight.load(Ordering::Relaxed);
    let sum_secs = m.duration_sum_us.load(Ordering::Relaxed) as f64 / 1_000_000.0;
    let templates = crate::runtime::cache::template_cache_len();
    let assets = crate::runtime::cache::asset_cache_len();

    let mut out = String::with_capacity(1024);
    out.push_str("# HELP orbita_http_requests_total Total HTTP requests handled by Orbita\n");
    out.push_str("# TYPE orbita_http_requests_total counter\n");
    out.push_str(&format!(
        "orbita_http_requests_total{{class=\"2xx_3xx\"}} {r2xx}\n"
    ));
    out.push_str(&format!(
        "orbita_http_requests_total{{class=\"4xx\"}} {r4xx}\n"
    ));
    out.push_str(&format!(
        "orbita_http_requests_total{{class=\"5xx\"}} {r5xx}\n"
    ));

    out.push_str("# HELP orbita_http_requests_in_flight Currently active HTTP requests\n");
    out.push_str("# TYPE orbita_http_requests_in_flight gauge\n");
    out.push_str(&format!("orbita_http_requests_in_flight {in_flight}\n"));

    out.push_str("# HELP orbita_http_request_duration_seconds HTTP request latency histogram\n");
    out.push_str("# TYPE orbita_http_request_duration_seconds histogram\n");
    for (i, bound) in BUCKET_BOUNDS_MS.iter().enumerate() {
        let secs = bound / 1000.0;
        let count = m.buckets[i].load(Ordering::Relaxed);
        out.push_str(&format!(
            "orbita_http_request_duration_seconds_bucket{{le=\"{secs:.3}\"}} {count}\n"
        ));
    }
    let inf_count = m.buckets[8].load(Ordering::Relaxed);
    out.push_str(&format!(
        "orbita_http_request_duration_seconds_bucket{{le=\"+Inf\"}} {inf_count}\n"
    ));
    out.push_str(&format!(
        "orbita_http_request_duration_seconds_sum {sum_secs:.6}\n"
    ));
    out.push_str(&format!(
        "orbita_http_request_duration_seconds_count {total}\n"
    ));

    out.push_str("# HELP orbita_cache_templates_cached Compiled HTML templates in memory\n");
    out.push_str("# TYPE orbita_cache_templates_cached gauge\n");
    out.push_str(&format!("orbita_cache_templates_cached {templates}\n"));

    out.push_str("# HELP orbita_cache_assets_cached Cached static asset ETags in memory\n");
    out.push_str("# TYPE orbita_cache_assets_cached gauge\n");
    out.push_str(&format!("orbita_cache_assets_cached {assets}\n"));
    out.push_str(&crate::runtime::queue::render_metrics());
    out
}

pub fn build_log_module(lua: &Lua, project_dir: std::path::PathBuf) -> LuaResult<Table> {
    let t = lua.create_table()?;

    for (name, lvl) in [
        ("debug", LEVEL_DEBUG),
        ("info", LEVEL_INFO),
        ("warn", LEVEL_WARN),
        ("error", LEVEL_ERROR),
    ] {
        let project_dir = project_dir.clone();
        t.set(
            name,
            lua.create_function(move |_, (msg, fields): (String, Option<Value>)| {
                emit_log(lvl, name, &msg, fields, &project_dir)
            })?,
        )?;
    }

    t.set(
        "set_level",
        lua.create_function(|_, lvl: String| {
            MIN_LOG_LEVEL.store(parse_level(&lvl), Ordering::Relaxed);
            Ok(())
        })?,
    )?;

    t.set(
        "metrics",
        lua.create_function(|_, ()| Ok(render_prometheus_metrics()))?,
    )?;

    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_live_reload_poll_and_the_probes_are_not_logged() {
        assert!(is_internal_path("/__orbita/live"));
        assert!(is_internal_path("/__orbita/client.js"));
        assert!(is_internal_path("/_orbita/health"));
        assert!(!is_internal_path("/api/v1/boards"));
        assert!(!is_internal_path("/orbita/live"));
    }

    #[test]
    fn the_terminal_line_is_colored_by_status_and_the_pipe_one_is_not() {
        let c = Style::colored();
        let line = |status| access_line(false, &c, true, 0, "GET", "/x", status, 1.0, "id");
        assert!(line(200).contains("\x1b[32m200\x1b[0m"), "2xx green");
        assert!(line(302).contains("\x1b[36m302\x1b[0m"), "3xx cyan");
        assert!(line(404).contains("\x1b[1;33m404\x1b[0m"), "4xx yellow");
        assert!(line(500).contains("\x1b[1;31m500\x1b[0m"), "5xx red");
        assert!(
            access_line(false, &c, true, 0, "GET", "/x", 200, 900.0, "id")
                .contains("\x1b[33m   900.0ms"),
            "slow is yellow"
        );
        assert!(
            !access_line(
                false,
                &Style::plain(),
                false,
                0,
                "GET",
                "/x",
                500,
                1.0,
                "id"
            )
            .contains('\x1b')
        );
    }

    #[test]
    fn a_terminal_shows_the_short_id_and_a_pipe_keeps_the_whole_one() {
        let plain = Style::plain();
        let id = "01J9Z3K8M2Q4R6T8V0W2X4Y6Z8";
        let tty = access_line(false, &plain, true, 0, "GET", "/items", 200, 3.456, id);
        assert!(tty.contains("…W2X4Y6Z8"), "the last 8 characters: {tty}");
        assert!(
            !tty.contains("01J9Z3K8"),
            "the time part is not shown: {tty}"
        );
        let pipe = access_line(false, &plain, false, 0, "GET", "/items", 200, 3.456, id);
        assert!(pipe.contains(id), "a pipe keeps the full id: {pipe}");
        assert!(pipe.starts_with(" info  "), "{pipe}");
        assert!(pipe.contains("GET    /items"), "{pipe}");
        assert!(pipe.trim_end().ends_with("3.5ms"), "{pipe}");
    }

    #[test]
    fn the_columns_line_up_for_a_200_a_404_a_500_and_a_long_path() {
        let plain = Style::plain();
        let id = "01J9Z3K8M2Q4R6T8V0W2X4Y6Z8";
        let long = format!("/{}", "a".repeat(80));
        let lines: Vec<String> = [
            ("GET", "/", 200u16, 13.6),
            ("POST", "/items/42", 404, 2.0),
            ("DELETE", "/x", 500, 1234.5),
            ("GET", long.as_str(), 200, 0.4),
        ]
        .iter()
        .map(|(m, p, st, d)| access_line(false, &plain, true, 0, m, p, *st, *d, id))
        .collect();
        // Fixed-width columns: every line is as wide as the others, so status and time line up.
        let widths: Vec<usize> = lines.iter().map(|l| l.chars().count()).collect();
        assert!(widths.windows(2).all(|w| w[0] == w[1]), "{lines:#?}");
        assert!(lines[3].contains('…'), "a long path is cut on a terminal");
        let pipe = access_line(false, &plain, false, 0, "GET", &long, 200, 0.4, id);
        assert!(pipe.contains(&long), "a pipe keeps the whole path");
    }

    #[test]
    fn the_json_access_line_is_unchanged_and_carries_the_request_id() {
        let plain = Style::plain();
        let json = access_line(true, &plain, true, 1_000, "POST", "/x", 422, 12.0, "r-1");
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["msg"], "request");
        assert_eq!(v["fields"]["status"], 422);
        assert_eq!(v["fields"]["request_id"], "r-1");
        assert_eq!(v["fields"]["method"], "POST");
    }

    #[test]
    fn records_and_renders_prometheus_metrics() {
        let m = metrics();
        let before = m.requests_total.load(Ordering::Relaxed);
        m.record(200, 3_500);
        m.record(500, 42_000);
        let after = m.requests_total.load(Ordering::Relaxed);
        assert_eq!(after, before + 2);

        let text = render_prometheus_metrics();
        assert!(text.contains("orbita_http_requests_total"));
        assert!(text.contains("orbita_http_request_duration_seconds_bucket"));
        assert!(text.contains("orbita_cache_templates_cached"));
    }
}
