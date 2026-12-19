//! Read-only view of the routing table, for `ob routes`.
//!
//! Every router registers itself here when it is created. In "dump mode" (set by `ob routes`)
//! `http.serve` returns immediately instead of binding a port, so the project entry point can run
//! to completion and the table can be printed.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, Weak};

use super::*;

static DUMP_MODE: AtomicBool = AtomicBool::new(false);
static REGISTRY: Mutex<Vec<Weak<RwLock<RouterState>>>> = Mutex::new(Vec::new());

/// One row of the routing table.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RouteInfo {
    /// `GET`, `POST`, ... or `ANY` when the route matches every method.
    pub method: String,
    pub path: String,
    /// `handler` (a Lua function), `file` (file-based route) or `static` (static directory).
    pub kind: &'static str,
    /// Source file or directory, when there is one.
    pub source: Option<String>,
}

/// Makes `http.serve` return immediately; used by `ob routes`.
pub fn set_dump_mode(on: bool) {
    DUMP_MODE.store(on, Ordering::SeqCst);
}

pub fn dump_mode() -> bool {
    DUMP_MODE.load(Ordering::SeqCst)
}

pub(super) fn register_router(state: &Arc<RwLock<RouterState>>) {
    if let Ok(mut reg) = REGISTRY.lock() {
        reg.retain(|w| w.strong_count() > 0);
        reg.push(Arc::downgrade(state));
    }
}

/// Collects the routes of every live router, in match order (most specific first).
pub fn collect_routes() -> Vec<RouteInfo> {
    let states: Vec<_> = REGISTRY
        .lock()
        .map(|reg| reg.iter().filter_map(Weak::upgrade).collect())
        .unwrap_or_default();
    let mut out = Vec::new();
    for state in states {
        let Ok(st) = state.read() else { continue };
        out.extend(st.routes.iter().map(route_info));
        for m in &st.statics {
            out.push(RouteInfo {
                method: "GET".into(),
                path: format!("{}/*", m.prefix.trim_end_matches('/')),
                kind: "static",
                source: Some(m.dir.clone()),
            });
        }
    }
    out
}

fn route_info(entry: &RouteEntry) -> RouteInfo {
    let (kind, source) = match &entry.handler {
        RouteHandler::Programmatic(_) => ("handler", None),
        RouteHandler::File { route, .. } => (
            "file",
            route
                .script_key
                .clone()
                .or_else(|| route.template_key.clone()),
        ),
    };
    RouteInfo {
        method: entry.method.clone().unwrap_or_else(|| "ANY".to_string()),
        path: if entry.pattern.raw.is_empty() {
            "/".to_string()
        } else {
            entry.pattern.raw.clone()
        },
        kind,
        source,
    }
}

/// Renders the table as aligned text.
pub fn format_table(routes: &[RouteInfo]) -> String {
    format_table_styled(routes, &crate::style::Style::plain())
}

/// The same table, painted: the method by what it does, the path in cyan, the rest dimmed.
pub fn format_table_styled(routes: &[RouteInfo], st: &crate::style::Style) -> String {
    if routes.is_empty() {
        return "No routes registered.\n".to_string();
    }
    let mw = routes
        .iter()
        .map(|r| r.method.len())
        .max()
        .unwrap_or(6)
        .max(6);
    let pw = routes
        .iter()
        .map(|r| r.path.len())
        .max()
        .unwrap_or(4)
        .max(4);
    let mut out = format!(
        "{}  {}  {}  {}\n",
        st.bold(format!("{:<mw$}", "METHOD")),
        st.bold(format!("{:<pw$}", "PATH")),
        st.bold(format!("{:<7}", "KIND")),
        st.bold("SOURCE")
    );
    for r in routes {
        out.push_str(&format!(
            "{}  {}  {}  {}\n",
            crate::style::method(st, &r.method, mw),
            st.cyan(format!("{:<pw$}", r.path)),
            st.dim(format!("{:<7}", r.kind)),
            st.dim(r.source.as_deref().unwrap_or("-"))
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_aligned_and_handles_empty() {
        assert_eq!(format_table(&[]), "No routes registered.\n");
        let rows = vec![
            RouteInfo {
                method: "GET".into(),
                path: "/".into(),
                kind: "handler",
                source: None,
            },
            RouteInfo {
                method: "POST".into(),
                path: "/items/:id".into(),
                kind: "file",
                source: Some("src/apps/items/routes/[id].tyl".into()),
            },
        ];
        let t = format_table(&rows);
        let lines: Vec<_> = t.lines().collect();
        assert!(lines[0].starts_with("METHOD"));
        assert!(lines[1].contains("GET") && lines[1].ends_with("-"));
        assert!(lines[2].contains("/items/:id") && lines[2].contains("[id].tyl"));
        // Columns line up: PATH starts at the same offset on every row.
        let col = lines[0].find("PATH").unwrap();
        assert_eq!(&lines[2][col..col + 10], "/items/:id");
    }
}
