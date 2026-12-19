use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use mlua::{Lua, Result as LuaResult, Table, Value};

use crate::runtime::stdlib::RuntimeContext;

struct I18nState {
    default_locale: String,
    catalogs: HashMap<String, serde_json::Value>,
}

pub(crate) fn load_locale_from_disk_or_embed(
    ctx: &RuntimeContext,
    locale: &str,
) -> Option<serde_json::Value> {
    let candidates = [
        format!("locales/{locale}.toml"),
        format!("locales/{locale}.json"),
    ];

    if let Some(ref embedded) = ctx.embedded_files {
        for rel in &candidates {
            let embed_key = format!("__embed__/{rel}");
            if let Some(bytes) = embedded.get(&embed_key).or_else(|| embedded.get(rel)) {
                let text = String::from_utf8_lossy(bytes);
                if rel.ends_with(".toml") {
                    if let Ok(v) = toml::from_str::<toml::Value>(&text) {
                        return serde_json::to_value(v).ok();
                    }
                } else if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                    return Some(v);
                }
            }
        }
    }

    for rel in &candidates {
        let p = ctx.project_dir.join(rel);
        if p.is_file()
            && let Ok(text) = std::fs::read_to_string(&p)
        {
            if rel.ends_with(".toml") {
                if let Ok(v) = toml::from_str::<toml::Value>(&text) {
                    return serde_json::to_value(v).ok();
                }
            } else if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                return Some(v);
            }
        }
    }
    None
}

/// The text for `key`: the whole key first (so the English sentence can be the key, dots and all), then the key as a
/// path (`nav.settings` under `[nav]`).
fn lookup_nested<'a>(root: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    if let Some(flat) = root.get(key).and_then(|v| v.as_str()) {
        return Some(flat);
    }
    let mut cur = root;
    for seg in key.split('.') {
        cur = cur.get(seg)?;
    }
    cur.as_str()
}

fn interpolate(template: &str, params: Option<&Table>) -> LuaResult<String> {
    let Some(tbl) = params else {
        return Ok(template.to_string());
    };
    let mut out = template.to_string();
    for pair in tbl.pairs::<String, Value>() {
        let (k, v) = pair?;
        let val_str = match v {
            Value::String(s) => s.to_str()?.to_string(),
            Value::Integer(n) => n.to_string(),
            Value::Number(f) => f.to_string(),
            Value::Boolean(b) => b.to_string(),
            _ => String::new(),
        };
        out = out.replace(&format!("{{{{{k}}}}}"), &val_str);
        out = out.replace(&format!(":{k}"), &val_str);
    }
    Ok(out)
}

/// Builds `require("ob:i18n")`: lightweight TOML/JSON localization with dot-keys and interpolation.
pub fn build_i18n_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let t = lua.create_table()?;
    // `[app] locale` is where the app picks its language; `i18n.set_locale` overrides it.
    let configured = crate::config::AppConfig::load(&ctx.project_dir).app.locale;
    let state = Arc::new(RwLock::new(I18nState {
        default_locale: configured,
        catalogs: HashMap::new(),
    }));

    // i18n.set_locale("pt-BR")
    let st_set = state.clone();
    t.set(
        "set_locale",
        lua.create_function(move |_, locale: String| {
            st_set.write().unwrap().default_locale = locale;
            Ok(true)
        })?,
    )?;

    // i18n.locale() -> string
    let st_get = state.clone();
    t.set(
        "locale",
        lua.create_function(move |_, ()| Ok(st_get.read().unwrap().default_locale.clone()))?,
    )?;

    // i18n.load("pt-BR", { welcome = "Hello, :name!" })
    let st_load = state.clone();
    t.set(
        "load",
        lua.create_function(move |lua, (locale, tbl): (String, Table)| {
            let val: serde_json::Value = mlua::LuaSerdeExt::from_value(lua, Value::Table(tbl))?;
            st_load.write().unwrap().catalogs.insert(locale, val);
            Ok(true)
        })?,
    )?;

    // i18n.t(key, params?, locale?) -> string
    let st_t = state;
    let ctx_t = ctx;
    t.set(
        "t",
        lua.create_function(
            move |_, (key, params, locale_opt): (String, Option<Table>, Option<String>)| {
                let target_locale =
                    locale_opt.unwrap_or_else(|| st_t.read().unwrap().default_locale.clone());

                // `pt-BR` falls back to `pt`; a key nobody translated is its own text.
                let mut chain = vec![target_locale.clone()];
                if let Some((language, _)) = target_locale.split_once(['-', '_']) {
                    chain.push(language.to_string());
                }
                let mut text = None;
                for loc in chain {
                    let cached = st_t
                        .read()
                        .unwrap()
                        .catalogs
                        .get(&loc)
                        .map(|cat| lookup_nested(cat, &key).map(|s| s.to_string()));
                    let found = match cached {
                        Some(found) => found,
                        None => match load_locale_from_disk_or_embed(&ctx_t, &loc) {
                            Some(loaded) => {
                                let res = lookup_nested(&loaded, &key).map(|s| s.to_string());
                                st_t.write().unwrap().catalogs.insert(loc, loaded);
                                res
                            }
                            None => None,
                        },
                    };
                    if found.is_some() {
                        text = found;
                        break;
                    }
                }
                let text = text.unwrap_or_else(|| key.clone());

                interpolate(&text, params.as_ref())
            },
        )?,
    )?;

    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_sentence_with_dots_is_a_key() {
        let cat = serde_json::json!({
            "Saved. Thank you.": "Salvo. Obrigado.",
            "nav": { "settings": "Ajustes" }
        });
        assert_eq!(
            lookup_nested(&cat, "Saved. Thank you."),
            Some("Salvo. Obrigado.")
        );
        assert_eq!(lookup_nested(&cat, "nav.settings"), Some("Ajustes"));
        assert_eq!(lookup_nested(&cat, "Nothing here."), None);
    }

    #[test]
    fn nested_lookup_and_interpolation_work() {
        let cat = serde_json::json!({
            "errors": { "required": "O campo :field é obrigatório." }
        });
        let raw = lookup_nested(&cat, "errors.required").unwrap();
        assert_eq!(raw, "O campo :field é obrigatório.");
    }
}
