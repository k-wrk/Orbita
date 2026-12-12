//! Documentation checks: links resolve, every page is in the menu, `llms.txt` points at real pages.
//!
//! These run on every `cargo test`, so a renamed heading or a moved page fails here instead of
//! shipping a dead link.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

const SITE: &str = "https://k-wrk.github.io/Orbita/";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn markdown_files() -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "md") {
                out.push(p);
            }
        }
    }
    let mut v = Vec::new();
    walk(&root().join("docs"), &mut v);
    v.sort();
    v
}

/// The text of a markdown file with fenced code blocks and inline code removed, so that examples
/// containing `](` or `#` are not mistaken for links or headings.
fn prose_lines(text: &str) -> Vec<String> {
    let mut fenced = false;
    let mut out = Vec::new();
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        let mut clean = String::new();
        let mut in_code = false;
        for c in line.chars() {
            if c == '`' {
                in_code = !in_code;
            } else if !in_code {
                clean.push(c);
            }
        }
        out.push(clean);
    }
    out
}

/// The anchor a heading gets (Python-Markdown `toc` rules).
fn slug(heading: &str) -> String {
    let mut text = String::new();
    let mut chars = heading.chars().peekable();
    while let Some(c) = chars.next() {
        // [label](url) keeps only the label
        if c == '[' {
            let mut label = String::new();
            for d in chars.by_ref() {
                if d == ']' {
                    break;
                }
                label.push(d);
            }
            if chars.peek() == Some(&'(') {
                for d in chars.by_ref() {
                    if d == ')' {
                        break;
                    }
                }
            }
            text.push_str(&label);
        } else {
            text.push(c);
        }
    }
    let mut out = String::new();
    let mut sep = false;
    for c in text.trim().chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            if sep && !out.is_empty() {
                out.push('-');
            }
            sep = false;
            out.push(c.to_ascii_lowercase());
        } else if c == '-' || c.is_whitespace() {
            sep = true;
        }
    }
    out
}

fn anchors_of(text: &str) -> BTreeSet<String> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut set = BTreeSet::new();
    for line in prose_lines_keep_code(text) {
        let t = line.trim_start();
        let hashes = t.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && t[hashes..].starts_with(' ') {
            let base = slug(t[hashes..].trim().trim_end_matches('#').trim());
            let n = seen.entry(base.clone()).or_insert(0);
            let id = if *n == 0 {
                base.clone()
            } else {
                format!("{base}_{n}")
            };
            *n += 1;
            set.insert(id);
        }
    }
    set
}

/// Headings are still headings when they contain inline code, so only fences are dropped here.
fn prose_lines_keep_code(text: &str) -> Vec<String> {
    let mut fenced = false;
    let mut out = Vec::new();
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if !fenced {
            out.push(line.replace('`', ""));
        }
    }
    out
}

fn links_of(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for line in prose_lines(text) {
        let mut rest = line.as_str();
        while let Some(i) = rest.find("](") {
            let after = &rest[i + 2..];
            if let Some(j) = after.find(')') {
                let target = after[..j].split_whitespace().next().unwrap_or("");
                if !target.is_empty() {
                    found.push(target.to_string());
                }
                rest = &after[j + 1..];
            } else {
                break;
            }
        }
    }
    found
}

/// Which file a site URL path (`guides/first-api/`) is served from.
fn page_for_site_path(path: &str) -> Option<PathBuf> {
    let trimmed = path.trim_matches('/');
    let docs = root().join("docs");
    if trimmed.is_empty() {
        return Some(docs.join("index.md"));
    }
    [
        docs.join(format!("{trimmed}.md")),
        docs.join(trimmed).join("index.md"),
    ]
    .into_iter()
    .find(|candidate| candidate.is_file())
}

#[test]
fn every_relative_link_and_anchor_resolves() {
    let mut anchors: HashMap<PathBuf, BTreeSet<String>> = HashMap::new();
    let mut errors = Vec::new();
    for file in markdown_files() {
        let text = fs::read_to_string(&file).unwrap();
        for link in links_of(&text) {
            if link.starts_with("http://")
                || link.starts_with("https://")
                || link.starts_with("mailto:")
            {
                continue;
            }
            let (path_part, frag) = match link.split_once('#') {
                Some((p, f)) => (p, Some(f)),
                None => (link.as_str(), None),
            };
            let target = if path_part.is_empty() {
                file.clone()
            } else {
                file.parent().unwrap().join(path_part)
            };
            let target = match target.canonicalize() {
                Ok(t) => t,
                Err(_) => {
                    errors.push(format!(
                        "{}: broken link ({link})",
                        file.strip_prefix(root()).unwrap().display()
                    ));
                    continue;
                }
            };
            if let Some(f) = frag.filter(|f| !f.is_empty()) {
                if target.extension().is_none_or(|x| x != "md") {
                    continue;
                }
                let set = anchors
                    .entry(target.clone())
                    .or_insert_with(|| anchors_of(&fs::read_to_string(&target).unwrap()));
                if !set.contains(f) {
                    errors.push(format!(
                        "{}: no heading for anchor ({link})",
                        file.strip_prefix(root()).unwrap().display()
                    ));
                }
            }
        }
    }
    assert!(errors.is_empty(), "\n{}", errors.join("\n"));
}

#[test]
fn every_page_is_in_the_menu_and_every_menu_entry_exists() {
    let toml = fs::read_to_string(root().join("zensical.toml")).unwrap();
    let mut in_nav = BTreeSet::new();
    for line in toml.lines() {
        if let Some((_, rhs)) = line.split_once("\" = \"")
            && let Some(path) = rhs
                .strip_suffix("\" },")
                .or_else(|| rhs.strip_suffix("\" }"))
            && path.ends_with(".md")
        {
            in_nav.insert(path.to_string());
        }
    }
    let docs = root().join("docs");
    let mut errors = Vec::new();
    for entry in &in_nav {
        if !docs.join(entry).is_file() {
            errors.push(format!("menu entry without a page: {entry}"));
        }
    }
    for file in markdown_files() {
        let rel = file
            .strip_prefix(&docs)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/")
            .to_string();
        if !in_nav.contains(&rel) {
            errors.push(format!("page not in the zensical.toml menu: {rel}"));
        }
    }
    assert!(errors.is_empty(), "\n{}", errors.join("\n"));
}

#[test]
fn llms_txt_points_at_real_pages_and_lists_every_guide() {
    let llms = fs::read_to_string(root().join("docs/llms.txt")).unwrap();
    let mut errors = Vec::new();
    let mut listed = BTreeSet::new();
    for line in llms.lines() {
        let Some(i) = line.find("](") else { continue };
        let url = line[i + 2..].split(')').next().unwrap_or("");
        if let Some(path) = url.strip_prefix(SITE) {
            let path = path.split('#').next().unwrap_or("");
            match page_for_site_path(path) {
                Some(p) => {
                    listed.insert(p);
                }
                None => errors.push(format!(
                    "llms.txt links to a page that does not exist: {url}"
                )),
            }
        }
    }
    for file in markdown_files() {
        let rel = file.strip_prefix(root().join("docs")).unwrap();
        let s = rel.to_string_lossy().replace('\\', "/");
        if (s.starts_with("guides/") || s.starts_with("tooling/") || s.starts_with("stdlib/"))
            && !listed.contains(&file)
        {
            errors.push(format!("llms.txt does not list {s}"));
        }
    }
    assert!(errors.is_empty(), "\n{}", errors.join("\n"));
}

fn help_commands(args: &[&str]) -> BTreeSet<String> {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_ob"))
        .args(args)
        .arg("--help")
        .output()
        .expect("run ob --help");
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let mut set = BTreeSet::new();
    let mut in_commands = false;
    for line in text.lines() {
        if line.starts_with("Commands:") {
            in_commands = true;
            continue;
        }
        if in_commands {
            if line.trim().is_empty() {
                break;
            }
            if let Some(name) = line.split_whitespace().next() {
                set.insert(name.to_string());
            }
        }
    }
    set
}

/// Every `ob <command>` shown in a code block must be a command that exists, so a guide cannot
/// teach something `ob --help` does not know. Aliases (`tinker`) are accepted.
#[test]
fn commands_in_code_blocks_exist() {
    let mut top = help_commands(&[]);
    top.insert("tinker".into());
    let db = help_commands(&["db"]);
    let config = help_commands(&["config"]);
    let generate = help_commands(&["generate"]);
    assert!(top.contains("doctor") && db.contains("migrate") && config.contains("show"));
    assert!(generate.contains("model"));

    let mut errors = Vec::new();
    for file in markdown_files() {
        let rel = file
            .strip_prefix(root())
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/")
            .to_string();
        if rel.starts_with("docs/blog/") {
            continue; // release notes describe the commands of their own version
        }
        let text = fs::read_to_string(&file).unwrap();
        let mut fenced = false;
        for line in text.lines() {
            let t = line.trim_start();
            if t.starts_with("```") {
                fenced = !fenced;
                continue;
            }
            if !fenced {
                continue;
            }
            let t = t.strip_prefix("$ ").unwrap_or(t);
            let words: Vec<&str> = t.split_whitespace().collect();
            if words.first() != Some(&"ob") || words.len() < 2 {
                continue;
            }
            let cmd = if words[1] == "g" {
                "generate"
            } else {
                words[1]
            };
            if cmd.starts_with('-') || cmd.starts_with('<') || cmd.starts_with('.') {
                continue;
            }
            if !top.contains(cmd) {
                errors.push(format!("{rel}: `ob {cmd}` is not a command ({t})"));
                continue;
            }
            let sub = match words.get(2) {
                Some(s) if !s.starts_with('-') && !s.starts_with('<') => *s,
                _ => continue,
            };
            let known = match cmd {
                "db" => Some(&db),
                "config" => Some(&config),
                "generate" => Some(&generate),
                _ => None,
            };
            if let Some(known) = known
                && !known.contains(sub)
            {
                errors.push(format!("{rel}: `ob {cmd} {sub}` is not a command ({t})"));
            }
        }
    }
    assert!(errors.is_empty(), "\n{}", errors.join("\n"));
}

/// The documentation always describes the current version. Release history belongs to the blog,
/// `CHANGELOG.md` and `UPGRADE.md`; the deprecation table is the one place that names versions.
#[test]
fn the_pages_describe_the_current_version_only() {
    let mut problems = Vec::new();
    for file in markdown_files() {
        let rel = file
            .strip_prefix(root().join("docs"))
            .unwrap()
            .to_path_buf();
        let rel = rel.to_string_lossy().replace('\\', "/").to_string();
        if rel.starts_with("blog/") || rel == "guides/deprecations.md" || rel == "index.md" {
            continue;
        }
        let text = fs::read_to_string(&file).unwrap();
        for (n, line) in prose_lines(&text).iter().enumerate() {
            let lower = line.to_lowercase();
            for marker in [
                "since ",
                "new in ",
                "introduced in ",
                "starting in ",
                "upgrading from ",
                "experimental in ",
                "the ",
                "orbita v",
                " in v",
                " in 0.",
                "of 0.",
            ] {
                let mut rest = lower.as_str();
                while let Some(i) = rest.find(marker) {
                    let after = &rest[i + marker.len()..];
                    let after = after.strip_prefix('v').unwrap_or(after);
                    let bytes = after.as_bytes();
                    if bytes.len() > 3
                        && bytes[0] == b'0'
                        && bytes[1] == b'.'
                        && bytes[2].is_ascii_digit()
                    {
                        problems.push(format!("docs/{rel}:{}: {}", n + 1, line.trim()));
                        break;
                    }
                    rest = after;
                }
            }
        }
    }
    problems.dedup();
    assert!(
        problems.is_empty(),
        "documentation pages must not single out a version (the blog, CHANGELOG and UPGRADE do):\n{}",
        problems.join("\n")
    );
}
