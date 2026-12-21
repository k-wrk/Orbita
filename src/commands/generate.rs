use std::path::Path;

use anyhow::Result;

use crate::cli::*;
use crate::{generator, migrations};

pub fn generate(cwd: &Path, kind: GenerateKind) -> Result<()> {
    match kind {
        GenerateKind::App { name } => {
            let files = generator::generate_app(cwd, &name)?;
            println!(
                "{}",
                crate::style::heading(format!("Generated app '{name}' ({} file(s)):", files.len()))
            );
            for f in files {
                let rel = f.strip_prefix(cwd).unwrap_or(&f);
                crate::style::created(rel.display());
            }
            // The scaffolds use src/main.tyl; older projects may have src/server.tyl.
            let entry = ["src/main.tyl", "src/main.lua", "src/server.tyl"]
                .into_iter()
                .find(|f| cwd.join(f).is_file())
                .unwrap_or("src/main.tyl");
            println!("\nMount it in {entry}:\n  :mount(\"/{name}\", \"src/apps/{name}/routes\")");
        }
        GenerateKind::Route { spec } => {
            let files = generator::generate_route(cwd, &spec)?;
            println!(
                "{}",
                crate::style::heading(format!(
                    "Generated route '{spec}' ({} file(s)):",
                    files.len()
                ))
            );
            for f in files {
                let rel = f.strip_prefix(cwd).unwrap_or(&f);
                crate::style::created(rel.display());
            }
        }
        GenerateKind::Component { spec } => {
            let files = generator::generate_component(cwd, &spec)?;
            println!(
                "{}",
                crate::style::heading(format!(
                    "Generated component '{spec}' ({} file(s)):",
                    files.len()
                ))
            );
            for f in files {
                let rel = f.strip_prefix(cwd).unwrap_or(&f);
                crate::style::created(rel.display());
            }
        }
        GenerateKind::Model { name, fields } => {
            let files = generator::generate_model(cwd, &name, &fields)?;
            println!(
                "{}",
                crate::style::heading(format!(
                    "Generated model '{name}' ({} file(s)):",
                    files.len()
                ))
            );
            for f in files {
                let rel = f.strip_prefix(cwd).unwrap_or(&f);
                crate::style::created(rel.display());
            }
            println!(
                "\n{}",
                crate::style::hint(
                    "Apply the migration with `ob db migrate`; run the test with `ob test`."
                )
            );
        }
        GenerateKind::Resource {
            name,
            fields,
            store,
        } => {
            let store = match store.as_str() {
                "sql" => generator::Store::Sql,
                "mongo" => generator::Store::Mongo,
                other => anyhow::bail!("unknown store '{other}': use sql or mongo"),
            };
            let applied = generator::generate_resource(cwd, &name, &fields, store)?;
            super::resource::print_applied(cwd, &applied);
        }
        GenerateKind::Migration { name } => {
            let path = migrations::generate_migration(cwd, &name)?;
            let rel = path.strip_prefix(cwd).unwrap_or(&path);
            println!(
                "{}",
                crate::style::heading(format!("Generated migration:\n  + {}", rel.display()))
            );
        }
        GenerateKind::Auth => {
            let files = generator::generate_auth(cwd)?;
            println!(
                "{}",
                crate::style::heading(format!("Generated Auth module ({} file(s)):", files.len()))
            );
            for f in files {
                let rel = f.strip_prefix(cwd).unwrap_or(&f);
                crate::style::created(rel.display());
            }
        }
        GenerateKind::Locale { language } => {
            let (path, translated) = generator::generate_locale(cwd, &language)?;
            let rel = path.strip_prefix(cwd).unwrap_or(&path);
            println!(
                "{}",
                crate::style::heading(format!("Published messages:\n  + {}", rel.display()))
            );
            if !translated {
                println!(
                    "\nNo translation ships for '{language}': the file holds the English defaults to translate."
                );
            }
            println!("\nTurn it on in config.toml:\n  [app]\n  locale = \"{language}\"");
        }
        GenerateKind::Icon { name, solid } => {
            let r = generator::generate_icon(cwd, &name, solid)?;
            let rel = |p: &Path| p.strip_prefix(cwd).unwrap_or(p).display().to_string();
            if !r.svg_written && !r.css_added {
                println!("{} is already in the project; nothing changed.", r.class);
            } else {
                println!("Icon:");
                if r.svg_written {
                    crate::style::created(rel(&r.svg));
                }
                if r.css_added {
                    println!("  ~ {}", rel(&r.css));
                }
            }
            println!(
                "\nLink the stylesheet once, then use the class:\n  <link rel=\"stylesheet\" href=\"{{{{ asset('icons/icons.css') }}}}\" />\n  <span class=\"icon {}\"></span>",
                r.class
            );
        }
        GenerateKind::Command { name } => {
            let path = generator::generate_command(cwd, &name)?;
            let rel = path.strip_prefix(cwd).unwrap_or(&path);
            println!(
                "{}",
                crate::style::heading(format!("Generated custom command:\n  + {}", rel.display()))
            );
            println!("  Run with: ob run {name}");
        }
    }
    Ok(())
}
