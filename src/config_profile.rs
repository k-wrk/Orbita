//! Which environment and config file `ob run` is using, for its first line.

use crate::config::{AppConfig, profile_candidates, resolve_config_root};
use std::path::Path;

/// The environment in force and the `config.<profile>.toml` that supplies it, if any.
pub fn active_profile(dir: &Path) -> (String, Option<String>) {
    let (root, env) = (resolve_config_root(dir), AppConfig::load(dir).app.env);
    let file = (profile_candidates(&env).into_iter())
        .map(|c| format!("config.{c}.toml"))
        .find(|f| root.join(f).is_file());
    (env, file)
}
