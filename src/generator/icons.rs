use super::*;

const SET: &str = include_str!("../../templates/icons/heroicons.tsv");
const LICENSE: &str = include_str!("../../templates/icons/LICENSE-heroicons");

/// What `ob g icon` did, so the command can say it.
#[derive(Debug)]
pub struct IconResult {
    pub svg: PathBuf,
    pub css: PathBuf,
    pub class: String,
    pub svg_written: bool,
    pub css_added: bool,
}

fn find<'a>(style: &str, name: &str) -> Option<&'a str> {
    SET.lines().find_map(|l| {
        let mut p = l.splitn(3, '\t');
        (p.next()? == style && p.next()? == name)
            .then(|| p.next())
            .flatten()
    })
}

/// Names that look like `name`: one contains the other, or they share a start.
fn near_matches(style: &str, name: &str) -> Vec<String> {
    let stem = name.split('-').next().unwrap_or(name);
    let mut out: Vec<String> = SET
        .lines()
        .filter_map(|l| {
            let mut p = l.splitn(3, '\t');
            (p.next()? == style).then(|| p.next().map(str::to_string))?
        })
        .filter(|n| n.contains(name) || name.contains(n.as_str()) || n.starts_with(stem))
        .collect();
    out.truncate(8);
    out
}

/// Copies one Heroicons icon (MIT) into `public/icons/` and adds a mask-based CSS class to
/// `public/icons/icons.css`: `<span class="icon icon-bell"></span>`. Safe to run again: an icon
/// and a rule already there are left as they are.
pub fn generate_icon(project_dir: &Path, name: &str, solid: bool) -> Result<IconResult> {
    let name = name.trim().to_ascii_lowercase();
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        bail!(
            "'{name}' is not an icon name; use lower case letters, digits and hyphens, like `bell` or `arrow-up`"
        );
    }
    let style = if solid { "solid" } else { "outline" };
    let Some(svg) = find(style, &name) else {
        let near = near_matches(style, &name);
        if near.is_empty() {
            bail!("no {style} icon named '{name}' in the Heroicons set");
        }
        bail!(
            "no {style} icon named '{name}'. Did you mean: {}?",
            near.join(", ")
        );
    };
    let file = if solid {
        format!("{name}-solid")
    } else {
        name.clone()
    };
    let class = format!("icon-{file}");
    let dir = project_dir.join("public/icons");
    fs::create_dir_all(&dir)?;
    let svg_path = dir.join(format!("{file}.svg"));
    let svg_written = !svg_path.exists();
    if svg_written {
        fs::write(&svg_path, format!("{svg}\n"))?;
    }
    let mut created = Vec::new();
    write_if_missing(&dir.join("LICENSE-heroicons"), LICENSE, &mut created)?;

    let css_path = dir.join("icons.css");
    let mut css = fs::read_to_string(&css_path).unwrap_or_else(|_| {
        "/* Icons from `ob g icon` (Heroicons, MIT). Use: <span class=\"icon icon-bell\"></span>.\n   The colour is the text colour; the size is the font size. */\n.icon {\n  display: inline-block;\n  width: 1.25em;\n  height: 1.25em;\n  vertical-align: -0.2em;\n  background-color: currentColor;\n  -webkit-mask: var(--icon) no-repeat center / contain;\n  mask: var(--icon) no-repeat center / contain;\n}\n".to_string()
    });
    let css_added = !css.contains(&format!(".{class} "));
    if css_added {
        css.push_str(&format!(
            ".{class} {{ --icon: url(/public/icons/{file}.svg); }}\n"
        ));
        fs::write(&css_path, css)?;
    }
    Ok(IconResult {
        svg: svg_path,
        css: css_path,
        class,
        svg_written,
        css_added,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ob-icon-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn an_icon_is_copied_with_its_class_and_the_licence_and_a_second_run_changes_nothing() {
        let d = dir("a");
        let first = generate_icon(&d, "bell", false).unwrap();
        assert!(first.svg_written && first.css_added);
        assert!(fs::read_to_string(&first.svg).unwrap().starts_with("<svg"));
        assert!(d.join("public/icons/LICENSE-heroicons").exists());
        let css = fs::read_to_string(&first.css).unwrap();
        assert!(css.contains(".icon-bell { --icon: url(/public/icons/bell.svg); }"));

        let again = generate_icon(&d, "bell", false).unwrap();
        assert!(!again.svg_written && !again.css_added);
        assert_eq!(fs::read_to_string(&again.css).unwrap(), css);

        let solid = generate_icon(&d, "bell", true).unwrap();
        assert_eq!(solid.class, "icon-bell-solid");
        assert!(d.join("public/icons/bell-solid.svg").exists());
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn a_missing_name_lists_near_matches_and_bad_names_are_refused() {
        let d = dir("b");
        let err = generate_icon(&d, "arrow-upp", false)
            .unwrap_err()
            .to_string();
        assert!(err.contains("arrow-up"), "{err}");
        let err = generate_icon(&d, "zzzz", false).unwrap_err().to_string();
        assert!(err.contains("no outline icon named 'zzzz'"), "{err}");
        assert!(generate_icon(&d, "../x", false).is_err());
        assert!(
            !d.join("public/icons").exists()
                || fs::read_dir(d.join("public/icons")).unwrap().count() == 0
        );
        let _ = fs::remove_dir_all(d);
    }
}
