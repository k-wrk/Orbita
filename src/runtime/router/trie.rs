use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Segment {
    Static(String),
    Param(String),
    CatchAll(String),
}

#[derive(Debug, Clone)]
pub(super) struct RoutePattern {
    pub(super) raw: String,
    pub(super) segments: Vec<Segment>,
}

impl RoutePattern {
    pub(super) fn parse(pattern: &str) -> Self {
        let trimmed = pattern.trim().trim_matches('/');
        if trimmed.is_empty() {
            return Self {
                raw: "/".to_string(),
                segments: Vec::new(),
            };
        }
        let mut segments = Vec::new();
        for part in trimmed.split('/') {
            if part.is_empty() {
                continue;
            }
            if let Some(rest) = part.strip_prefix("[...").and_then(|s| s.strip_suffix(']')) {
                segments.push(Segment::CatchAll(rest.to_string()));
            } else if let Some(rest) = part.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                segments.push(Segment::Param(rest.to_string()));
            } else if let Some(rest) = part.strip_prefix('*') {
                segments.push(Segment::CatchAll(rest.to_string()));
            } else if let Some(rest) = part.strip_prefix(':') {
                segments.push(Segment::Param(rest.to_string()));
            } else {
                segments.push(Segment::Static(part.to_string()));
            }
        }
        Self {
            raw: format!("/{trimmed}"),
            segments,
        }
    }

    /// Priority score: higher is more specific (static > param > catchall).
    pub(super) fn specificity(&self) -> (u8, usize, usize) {
        let has_catchall = self
            .segments
            .iter()
            .any(|s| matches!(s, Segment::CatchAll(_)));
        let static_count = self
            .segments
            .iter()
            .filter(|s| matches!(s, Segment::Static(_)))
            .count();
        let total_len = self.segments.len();
        (if has_catchall { 0 } else { 1 }, static_count, total_len)
    }

    #[allow(dead_code)]
    pub(super) fn matches(&self, path: &str) -> Option<HashMap<String, String>> {
        let path_trimmed = path.trim_matches('/');
        let path_parts: Vec<&str> = if path_trimmed.is_empty() {
            Vec::new()
        } else {
            path_trimmed.split('/').collect()
        };

        let mut params = HashMap::new();
        let mut pi = 0usize;

        for (si, seg) in self.segments.iter().enumerate() {
            match seg {
                Segment::Static(expected) => {
                    if pi >= path_parts.len() || path_parts[pi] != expected {
                        return None;
                    }
                    pi += 1;
                }
                Segment::Param(name) => {
                    if pi >= path_parts.len() {
                        return None;
                    }
                    params.insert(name.clone(), path_parts[pi].to_string());
                    pi += 1;
                }
                Segment::CatchAll(name) => {
                    let rest = if pi < path_parts.len() {
                        path_parts[pi..].join("/")
                    } else {
                        String::new()
                    };
                    params.insert(name.clone(), rest);
                    return if si == self.segments.len() - 1 {
                        Some(params)
                    } else {
                        None
                    };
                }
            }
        }

        if pi == path_parts.len() {
            Some(params)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct PairedRoute {
    pub(super) script_key: Option<String>,
    pub(super) template_key: Option<String>,
    pub(super) style_key: Option<String>,
}

pub(super) enum RouteHandler {
    Programmatic(RegistryKey),
    File {
        route: PairedRoute,
        layouts: Vec<PairedRoute>,
        error_page: Option<PairedRoute>,
    },
}

pub(super) struct RouteEntry {
    pub(super) method: Option<String>,
    pub(super) pattern: RoutePattern,
    pub(super) handler: RouteHandler,
}

pub(super) struct StaticMount {
    pub(super) prefix: String,
    pub(super) dir: String,
}

/// Radix/segment prefix tree for O(segments) dynamic route lookup (`:param`, `*catchall`).
#[derive(Default)]
pub(super) struct RouteTrie {
    pub(super) static_children: HashMap<String, RouteTrie>,
    pub(super) param_child: Option<(String, Box<RouteTrie>)>,
    pub(super) catch_all: Option<(String, Vec<(Option<String>, usize)>)>,
    pub(super) handlers: Vec<(Option<String>, usize)>,
}

impl RouteTrie {
    pub(super) fn insert(
        &mut self,
        segments: &[Segment],
        method: Option<String>,
        route_idx: usize,
    ) {
        if segments.is_empty() {
            self.handlers.push((method, route_idx));
            return;
        }
        match &segments[0] {
            Segment::Static(s) => {
                self.static_children.entry(s.clone()).or_default().insert(
                    &segments[1..],
                    method,
                    route_idx,
                );
            }
            Segment::Param(name) => {
                let child = self
                    .param_child
                    .get_or_insert_with(|| (name.clone(), Box::new(RouteTrie::default())));
                child.1.insert(&segments[1..], method, route_idx);
            }
            Segment::CatchAll(name) => {
                let entry = self
                    .catch_all
                    .get_or_insert_with(|| (name.clone(), Vec::new()));
                entry.1.push((method, route_idx));
            }
        }
    }

    pub(super) fn find_handler(
        handlers: &[(Option<String>, usize)],
        method: &str,
    ) -> Option<usize> {
        handlers
            .iter()
            .find(|(m, _)| m.as_deref().map(|x| x == method).unwrap_or(true))
            .map(|(_, idx)| *idx)
    }

    pub(super) fn lookup(
        &self,
        parts: &[&str],
        method: &str,
        params: &mut HashMap<String, String>,
    ) -> Option<usize> {
        if parts.is_empty() {
            if let Some(idx) = Self::find_handler(&self.handlers, method) {
                return Some(idx);
            }
            if let Some((ref name, ref handlers)) = self.catch_all
                && let Some(idx) = Self::find_handler(handlers, method)
            {
                params.insert(name.clone(), String::new());
                return Some(idx);
            }
            return None;
        }

        // 1. Static segment match (highest priority)
        if let Some(child) = self.static_children.get(parts[0])
            && let Some(idx) = child.lookup(&parts[1..], method, params)
        {
            return Some(idx);
        }

        // 2. Dynamic :param segment match
        if let Some((ref param_name, ref child)) = self.param_child {
            let prev = params.insert(param_name.clone(), parts[0].to_string());
            if let Some(idx) = child.lookup(&parts[1..], method, params) {
                return Some(idx);
            }
            match prev {
                Some(old) => {
                    params.insert(param_name.clone(), old);
                }
                None => {
                    params.remove(param_name);
                }
            }
        }

        // 3. Catch-all segment match (lowest priority)
        if let Some((ref name, ref handlers)) = self.catch_all
            && let Some(idx) = Self::find_handler(handlers, method)
        {
            params.insert(name.clone(), parts.join("/"));
            return Some(idx);
        }

        None
    }
}
