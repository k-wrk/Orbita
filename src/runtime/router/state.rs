use super::*;

pub(super) struct RouterState {
    pub(super) ctx: RuntimeContext,
    /// Whether the application runs in production mode.
    ///
    /// Resolved once, from the *resolved* configuration (OS env -> .env ->
    /// config.toml), so the router, `ob:auth` and the log formatter can never
    /// disagree about whether stack traces and the dev profiler may be exposed.
    pub(super) is_prod: bool,
    pub(super) routes: Vec<RouteEntry>,
    /// O(1) fast-path index for static routes: (Option<METHOD>, normalized_path) -> index in `routes`
    pub(super) static_index: HashMap<(Option<String>, String), usize>,
    /// O(segments) radix trie for dynamic routes (`:param` / `*catchall`)
    pub(super) dynamic_trie: RouteTrie,
    pub(super) middlewares: Vec<RegistryKey>,
    pub(super) statics: Vec<StaticMount>,
    pub(super) not_found_file: Option<PairedRoute>,
    pub(super) error_file: Option<PairedRoute>,
    pub(super) not_found_fn: Option<RegistryKey>,
    pub(super) module_cache: HashMap<String, RegistryKey>,
}

#[derive(Clone)]
pub(super) struct OrbRouter {
    pub(super) state: Arc<RwLock<RouterState>>,
}

impl OrbRouter {
    pub(super) fn new(ctx: RuntimeContext) -> Self {
        let is_prod = crate::config::AppConfig::load(&ctx.project_dir).is_prod();
        Self {
            state: Arc::new(RwLock::new(RouterState {
                ctx,
                is_prod,
                routes: Vec::new(),
                static_index: HashMap::new(),
                dynamic_trie: RouteTrie::default(),
                middlewares: Vec::new(),
                statics: Vec::new(),
                not_found_file: None,
                error_file: None,
                not_found_fn: None,
                module_cache: HashMap::new(),
            })),
        }
    }

    /// Whether the app is in production mode (see `RouterState::is_prod`).
    pub(super) fn is_prod(&self) -> bool {
        self.state.read().map(|st| st.is_prod).unwrap_or(false)
    }

    pub(super) fn sort_routes(st: &mut RouterState) {
        st.routes.sort_by(|a, b| {
            b.pattern
                .specificity()
                .cmp(&a.pattern.specificity())
                .then_with(|| a.pattern.raw.cmp(&b.pattern.raw))
        });
        st.static_index.clear();
        st.dynamic_trie = RouteTrie::default();
        for (idx, entry) in st.routes.iter().enumerate() {
            let is_static = entry
                .pattern
                .segments
                .iter()
                .all(|s| matches!(s, Segment::Static(_)));
            if is_static {
                let norm = if entry.pattern.segments.is_empty() {
                    "/".to_string()
                } else {
                    let mut p = String::new();
                    for seg in &entry.pattern.segments {
                        if let Segment::Static(s) = seg {
                            p.push('/');
                            p.push_str(s);
                        }
                    }
                    p
                };
                st.static_index
                    .entry((entry.method.clone(), norm))
                    .or_insert(idx);
            } else {
                st.dynamic_trie
                    .insert(&entry.pattern.segments, entry.method.clone(), idx);
            }
        }
    }
}
