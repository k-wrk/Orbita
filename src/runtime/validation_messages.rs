//! The text of `ctx:validate` errors.
//!
//! Lookup order for `validation.<rule>`:
//!
//! 1. the project's `locales/<locale>.toml` (or `.json`), where `<locale>` is `[app] locale`
//!    (`pt-BR` also tries `pt`);
//! 2. the English text built into the binary.
//!
//! Only English is built in. Other languages are published into the project with
//! `ob g locale <language>`, so a missing key or a missing file never produces a blank message.

use std::sync::{Arc, OnceLock};

use mlua::Lua;

use crate::runtime::i18n::load_locale_from_disk_or_embed;
use crate::runtime::stdlib::RuntimeContext;

const BUILTIN_EN: &str = include_str!("../../templates/locales/en.toml");

fn builtin() -> &'static serde_json::Value {
    static EN: OnceLock<serde_json::Value> = OnceLock::new();
    EN.get_or_init(|| {
        toml::from_str::<toml::Value>(BUILTIN_EN)
            .ok()
            .and_then(|v| serde_json::to_value(v).ok())
            .unwrap_or(serde_json::Value::Null)
    })
}

fn lookup<'a>(root: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    root.get("validation")?.get(key)?.as_str()
}

/// The catalogue the app provides for its configured locale, loaded once per runtime.
struct AppCatalog(Option<serde_json::Value>);

fn app_catalog(lua: &Lua) -> Arc<AppCatalog> {
    if let Some(found) = lua.app_data_ref::<Arc<AppCatalog>>() {
        return found.clone();
    }
    let loaded = lua
        .app_data_ref::<RuntimeContext>()
        .map(|ctx| load_for_config(&ctx))
        .unwrap_or(None);
    let catalog = Arc::new(AppCatalog(loaded));
    lua.set_app_data(catalog.clone());
    catalog
}

/// The catalogue of one language, for a request that asked for it; loaded once per language.
fn catalog_for_request(lua: &Lua, locale: &str) -> Arc<AppCatalog> {
    type Cache = std::sync::Mutex<std::collections::HashMap<String, Arc<AppCatalog>>>;
    if lua.app_data_ref::<Cache>().is_none() {
        lua.set_app_data::<Cache>(Default::default());
    }
    if let Some(found) = lua
        .app_data_ref::<Cache>()
        .and_then(|c| c.lock().unwrap().get(locale).cloned())
    {
        return found;
    }
    let loaded = lua
        .app_data_ref::<RuntimeContext>()
        .and_then(|ctx| load_for_locale(&ctx, locale));
    let catalog = Arc::new(AppCatalog(loaded));
    if let Some(c) = lua.app_data_ref::<Cache>() {
        c.lock()
            .unwrap()
            .insert(locale.to_string(), catalog.clone());
    }
    catalog
}

fn load_for_config(ctx: &RuntimeContext) -> Option<serde_json::Value> {
    let locale = crate::config::AppConfig::load(&ctx.project_dir).app.locale;
    load_for_locale(ctx, &locale)
}

fn load_for_locale(ctx: &RuntimeContext, locale: &str) -> Option<serde_json::Value> {
    let locale = locale.to_string();
    let mut candidates = vec![locale.clone()];
    if let Some((language, _)) = locale.split_once(['-', '_']) {
        candidates.push(language.to_string());
    }
    candidates
        .iter()
        .find_map(|l| load_locale_from_disk_or_embed(ctx, l))
}

/// Replaces `:name` placeholders in one pass, so a value that contains `:max` is left alone.
fn fill(template: &str, params: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    'scan: while let Some(at) = rest.find(':') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let mut best: Option<(&str, &str)> = None;
        for (name, value) in params {
            let boundary = after
                .strip_prefix(name)
                .is_some_and(|tail| !tail.starts_with(|c: char| c.is_alphanumeric() || c == '_'));
            if boundary && best.is_none_or(|(n, _)| name.len() > n.len()) {
                best = Some((name, value));
            }
        }
        if let Some((name, value)) = best {
            out.push_str(value);
            rest = &after[name.len()..];
            continue 'scan;
        }
        out.push(':');
        rest = after;
    }
    out.push_str(rest);
    out
}

/// The message for a failed rule of a field. The text comes from, in order: the `messages` table the
/// caller passed (`{ field = { rule = "text" } }`), the project's locale under
/// `validation.fields.<field>.<rule>`, the locale's `validation.<rule>`, and the built-in English.
pub(crate) fn message_for(
    lua: &Lua,
    field: &str,
    rule: &str,
    params: &[(&str, &str)],
    custom: Option<&mlua::Table>,
    locale: Option<&str>,
) -> String {
    let own = custom
        .and_then(|m| m.get::<mlua::Table>(field).ok())
        .and_then(|t| t.get::<String>(rule).ok());
    if let Some(text) = own {
        return fill(&text, params);
    }
    // A request in another language than `[app] locale` reads that language's catalogue.
    let app = match locale {
        Some(l) => catalog_for_request(lua, l),
        None => app_catalog(lua),
    };
    let per_field = app.0.as_ref().and_then(|c| {
        c.get("validation")?
            .get("fields")?
            .get(field)?
            .get(rule)?
            .as_str()
    });
    let template = per_field
        .or_else(|| app.0.as_ref().and_then(|c| lookup(c, rule)))
        .or_else(|| lookup(builtin(), rule))
        .unwrap_or(rule);
    fill(template, params)
}

/// Every rule code `ctx:validate` can report; each has an English and a pt-BR message.
pub(crate) const RULES: [&str; 20] = [
    "required",
    "min",
    "max",
    "in",
    "number",
    "integer",
    "email",
    "min_value",
    "max_value",
    "pattern",
    "same",
    "after",
    "required_if",
    "boolean",
    "url",
    "uuid",
    "date",
    "datetime",
    "slug",
    "phone",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_are_filled_in_one_pass() {
        let p = [("field", "name"), ("min", "3")];
        assert_eq!(
            fill("The :field field must be at least :min characters.", &p),
            "The name field must be at least 3 characters."
        );
        // A value that looks like a placeholder is not expanded again.
        let p = [("field", ":min"), ("min", "3")];
        assert_eq!(fill(":field / :min", &p), ":min / 3");
        // `:minimum` is not `:min`; a lone colon stays.
        assert_eq!(fill("a: :minimum :min", &[("min", "3")]), "a: :minimum 3");
    }

    #[test]
    fn the_builtin_catalogue_covers_every_rule() {
        for rule in RULES {
            assert!(lookup(builtin(), rule).is_some(), "missing {rule}");
        }
    }
}
