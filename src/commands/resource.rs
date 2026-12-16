use std::path::Path;

use anyhow::Result;

use crate::cli::ResourceCommand;
use crate::generator::{self, Applied, Plan};
use crate::style::Style;

fn rel<'a>(cwd: &Path, p: &'a Path) -> std::path::Display<'a> {
    p.strip_prefix(cwd).unwrap_or(p).display()
}

/// A change line starts with `+`, `-` or `~`: green, red, yellow.
fn paint_change(st: &Style, line: &str) -> String {
    match line.chars().next() {
        Some('+') => st.green(line),
        Some('-') => st.red(line),
        Some('~') => st.yellow(line),
        _ => line.to_string(),
    }
}

fn print_plan(plan: &Plan) {
    let st = Style::stdout();
    if plan.is_empty() {
        println!("{}: {}", st.bold(&plan.name), st.green("up to date"));
        return;
    }
    println!("{}:", st.bold(&plan.name));
    for c in &plan.changes {
        println!("  {}", paint_change(&st, c));
    }
    for s in &plan.up {
        println!("  {} {}", st.cyan("migration up:"), s.replace('\n', " "));
    }
    for n in &plan.notes {
        println!("  {} {n}", st.bold_yellow("note:"));
    }
}

pub fn print_applied(cwd: &Path, a: &Applied) {
    let st = Style::stdout();
    if a.written.is_empty() {
        println!("{}: {}", st.bold(&a.plan.name), st.green("up to date"));
        return;
    }
    print_plan(&a.plan);
    println!("\n{} ({} file(s)):", st.bold("Wrote"), a.written.len());
    for f in &a.written {
        println!("  {}", st.green(format!("+ {}", rel(cwd, f))));
    }
    for f in &a.kept {
        println!(
            "  {}",
            st.dim(format!("= {} (yours, left as it is)", rel(cwd, f)))
        );
    }
    if let Some(m) = &a.migration {
        println!("  {}", st.green(format!("+ {}", rel(cwd, m))));
        println!("\nApply the migration with `ob db migrate`; run the tests with `ob test`.");
    }
    if a.plan.is_new {
        match generator::register_routes(cwd, &a.plan.name) {
            Ok(Some(file)) => println!(
                "\n{}",
                st.green(format!(
                    "+ registered the routes in {file}: require(\"./apps/{}/routes\")(app)",
                    a.plan.name
                ))
            ),
            _ => println!(
                "\nRegister the routes in your app:\n  require(\"./apps/{}/routes\")(app)",
                a.plan.name
            ),
        }
    }
}

pub fn resource(cwd: &Path, command: ResourceCommand) -> Result<()> {
    match command {
        ResourceCommand::Diff { name } => {
            for n in generator::resource_targets(cwd, name.as_deref())? {
                let (_, plan) = generator::plan_resource(cwd, &n)?;
                print_plan(&plan);
            }
        }
        ResourceCommand::Apply { name, yes } => {
            for n in generator::resource_targets(cwd, name.as_deref())? {
                let (r, plan) = generator::plan_resource(cwd, &n)?;
                if !plan.is_empty() {
                    let mut lines =
                        vec![format!("{}: {} change(s)", plan.name, plan.changes.len())];
                    if !plan.up.is_empty() {
                        lines.push(format!(
                            "migration: migrations/{}",
                            crate::migrations::next_migration_name(
                                cwd,
                                &generator::migration_label(&r, &plan)
                            )
                        ));
                    }
                    super::db_guard::confirm_files("ob resource apply", &lines, yes)?;
                }
                let applied = generator::apply_resource(cwd, &n)?;
                print_applied(cwd, &applied);
            }
        }
    }
    Ok(())
}
