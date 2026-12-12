use std::path::Path;

use anyhow::Result;

use crate::cli::ResourceCommand;
use crate::generator::{self, Applied, Plan};

fn rel<'a>(cwd: &Path, p: &'a Path) -> std::path::Display<'a> {
    p.strip_prefix(cwd).unwrap_or(p).display()
}

fn print_plan(plan: &Plan) {
    if plan.is_empty() {
        println!("{}: up to date", plan.name);
        return;
    }
    println!("{}:", plan.name);
    for c in &plan.changes {
        println!("  {c}");
    }
    for s in &plan.up {
        println!("  migration up: {}", s.replace('\n', " "));
    }
    for n in &plan.notes {
        println!("  note: {n}");
    }
}

pub fn print_applied(cwd: &Path, a: &Applied) {
    if a.written.is_empty() {
        println!("{}: up to date", a.plan.name);
        return;
    }
    print_plan(&a.plan);
    println!("\nWrote ({} file(s)):", a.written.len());
    for f in &a.written {
        println!("  + {}", rel(cwd, f));
    }
    for f in &a.kept {
        println!("  = {} (yours, left as it is)", rel(cwd, f));
    }
    if let Some(m) = &a.migration {
        println!("  + {}", rel(cwd, m));
        println!("\nApply the migration with `ob db migrate`; run the tests with `ob test`.");
    }
    if a.plan.is_new {
        println!(
            "\nRegister the routes in your app:\n  require(\"./apps/{}/routes\")(app)",
            a.plan.name
        );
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
        ResourceCommand::Apply { name } => {
            for n in generator::resource_targets(cwd, name.as_deref())? {
                let applied = generator::apply_resource(cwd, &n)?;
                print_applied(cwd, &applied);
            }
        }
    }
    Ok(())
}
