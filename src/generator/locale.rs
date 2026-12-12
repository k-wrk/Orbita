use super::*;

const EN: &str = include_str!("../../templates/locales/en.toml");
const PT_BR: &str = include_str!("../../templates/locales/pt-BR.toml");

/// Is `s` shaped like a language tag (`en`, `pt-BR`, `zh-Hant`)? It becomes a file name, so
/// nothing else is accepted.
fn is_language_tag(s: &str) -> bool {
    let mut parts = s.split('-');
    let first_ok = parts
        .next()
        .is_some_and(|p| (2..=3).contains(&p.len()) && p.chars().all(|c| c.is_ascii_alphabetic()));
    first_ok
        && parts.all(|p| (2..=8).contains(&p.len()) && p.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// Publishes a message catalogue into `locales/<language>.toml`, Laravel's `lang:publish`.
///
/// `en` and `pt-BR` ship translated. Any other language starts from the English text, with a
/// header saying so, ready to translate. An existing file is never overwritten.
pub fn generate_locale(project_dir: &Path, language: &str) -> Result<(PathBuf, bool)> {
    let language = language.trim();
    if !is_language_tag(language) {
        bail!("'{language}' is not a language tag; use something like `en`, `pt-BR` or `es`");
    }
    let path = project_dir.join("locales").join(format!("{language}.toml"));
    if path.exists() {
        bail!(
            "{} already exists; edit it, or remove it first to publish a fresh copy",
            path.strip_prefix(project_dir).unwrap_or(&path).display()
        );
    }
    let (content, translated) = match language {
        "en" => (EN.to_string(), true),
        "pt-BR" => (PT_BR.to_string(), true),
        other => (
            format!(
                "# TODO: translate the texts below into `{other}`. They are the English defaults.\n\
                 # Keys you delete fall back to English. Set `locale = \"{other}\"` under [app] in config.toml.\n\n{}",
                EN.lines()
                    .skip_while(|l| l.starts_with('#') || l.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n")
            ),
            false,
        ),
    };
    let mut created = Vec::new();
    write_if_missing(&path, &content, &mut created)?;
    Ok((path, translated))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_language_tags_become_file_names() {
        for ok in ["en", "pt-BR", "es", "zh-Hant", "fil"] {
            assert!(is_language_tag(ok), "{ok}");
        }
        for bad in [
            "", "e", "../x", "pt_BR", "pt-", "pt/BR", "en.toml", "toolong",
        ] {
            assert!(!is_language_tag(bad), "{bad}");
        }
    }
}
