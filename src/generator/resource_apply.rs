//! `ob resource diff` and `ob resource apply`: compare `resources/<name>.toml` with the copy taken
//! the last time it was applied (`resources/.applied/<name>.toml`), write the generated files and, for
//! a SQL resource, the migration that brings the table in line.

use super::resource::*;
use super::resource_render::*;
use super::*;
use crate::config::AppConfig;
use crate::runtime::db::{CollectedColumn, DbDialect, ModelColumn, create_table_sql};

/// What applying one resource would do.
#[derive(Debug, Default)]
pub struct Plan {
    pub name: String,
    pub is_new: bool,
    /// What changed in the resource file, one line each.
    pub changes: Vec<String>,
    pub up: Vec<String>,
    pub down: Vec<String>,
    /// Things the generator cannot do safely and leaves to a hand-written migration.
    pub notes: Vec<String>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        !self.is_new && self.changes.is_empty()
    }
}

/// The name part of the migration an apply writes: `create_posts` or `alter_posts`.
pub fn migration_label(r: &Resource, plan: &Plan) -> String {
    if plan.is_new {
        format!("create_{}", r.table_name())
    } else {
        format!("alter_{}", r.table_name())
    }
}

/// What `apply` wrote.
#[derive(Debug, Default)]
pub struct Applied {
    pub plan: Plan,
    pub written: Vec<PathBuf>,
    pub kept: Vec<PathBuf>,
    pub migration: Option<PathBuf>,
}

fn snapshot_path(project: &Path, snake: &str) -> PathBuf {
    resources_dir(project)
        .join(".applied")
        .join(format!("{snake}.toml"))
}

fn app_dir(project: &Path, snake: &str) -> PathBuf {
    project.join("src/apps").join(snake)
}

fn sql_type(k: Kind) -> &'static str {
    match k {
        Kind::String | Kind::Datetime => "TEXT",
        Kind::Integer | Kind::Boolean => "INTEGER",
        Kind::Real => "REAL",
    }
}

fn default_sql(f: &Field) -> Option<String> {
    f.default.as_ref().map(|d| match d {
        toml::Value::String(s) => format!("'{}'", s.replace('\'', "''")),
        toml::Value::Boolean(b) => if *b { "1" } else { "0" }.to_string(),
        other => other.to_string(),
    })
}

fn column(f: &Field) -> ModelColumn {
    ModelColumn {
        name: f.name.clone(),
        sql_type: sql_type(f.kind),
        primary_key: false,
        auto_increment: false,
        not_null: f.required,
        unique: f.unique,
        default_sql: default_sql(f),
        references: f.references.clone().map(|t| (t, "id".to_string())),
        on_delete: f
            .on_delete
            .as_deref()
            .and_then(|a| crate::runtime::db::on_delete_sql(a).ok())
            .map(String::from),
    }
}

/// An index for a column the app filters by (a foreign key, the scope).
fn index_up(table: &str, col: &str) -> String {
    format!("CREATE INDEX IF NOT EXISTS idx_{table}_{col} ON {table}({col});")
}

/// The columns that get an index: every `references` and the scope.
fn indexed(r: &Resource) -> Vec<&str> {
    let mut cols: Vec<&str> = r
        .fields
        .iter()
        .filter(|f| f.references.is_some())
        .map(|f| f.name.as_str())
        .collect();
    if let Some(s) = r.scope.as_deref()
        && !cols.contains(&s)
    {
        cols.push(s);
    }
    cols
}

fn updated_at_column() -> ModelColumn {
    ModelColumn {
        name: "updated_at".into(),
        sql_type: "TEXT",
        primary_key: false,
        auto_increment: false,
        not_null: false,
        unique: false,
        default_sql: None,
        references: None,
        on_delete: None,
    }
}

fn table_columns(r: &Resource) -> Vec<ModelColumn> {
    let mut cols = vec![ModelColumn {
        name: "id".into(),
        sql_type: "INTEGER",
        primary_key: true,
        auto_increment: true,
        not_null: false,
        unique: false,
        default_sql: None,
        references: None,
        on_delete: None,
    }];
    cols.extend(r.fields.iter().map(column));
    cols.push(ModelColumn {
        name: "created_at".into(),
        sql_type: "TEXT",
        primary_key: false,
        auto_increment: false,
        not_null: false,
        unique: false,
        default_sql: Some("(datetime('now'))".into()),
        references: None,
        on_delete: None,
    });
    if r.timestamps {
        cols.push(updated_at_column());
    }
    cols
}

fn describe(f: &Field) -> String {
    let mut s = f.kind.name().to_string();
    for (on, w) in [(f.required, "required"), (f.unique, "unique")] {
        if on {
            s.push_str(", ");
            s.push_str(w);
        }
    }
    if let Some(t) = &f.references {
        s.push_str(&format!(", references {t}"));
    }
    s
}

fn validation_of(f: &Field) -> (Option<u32>, Option<u32>, &[String], Option<Format>) {
    (f.min_length, f.max_length, &f.one_of, f.format)
}

fn dialect_of(project: &Path) -> DbDialect {
    DbDialect::from_target(&AppConfig::load(project).database.path)
}

fn read_snapshot(project: &Path, snake: &str) -> Result<Option<Resource>> {
    let path = snapshot_path(project, snake);
    if !path.is_file() {
        return Ok(None);
    }
    let text = fs::read_to_string(&path)?;
    Ok(Some(Resource::parse(snake, &text).with_context(|| {
        format!("'{}' is damaged; delete it to start over", path.display())
    })?))
}

/// Compares the resource file with what was applied last.
pub fn plan(project: &Path, name: &str) -> Result<(Resource, Plan)> {
    let cur = load_resource(project, name)?;
    let mut plan = Plan {
        name: cur.name.clone(),
        ..Plan::default()
    };
    let dialect = dialect_of(project);
    let table = cur.table_name();
    let Some(prev) = read_snapshot(project, &cur.name)? else {
        plan.is_new = true;
        plan.changes.push(format!(
            "new resource ({}, {} field(s), {})",
            if cur.store == Store::Mongo {
                "mongo"
            } else {
                "sql"
            },
            cur.fields.len(),
            cur.actions
                .iter()
                .map(|a| a.name())
                .collect::<Vec<_>>()
                .join(", ")
        ));
        if cur.store == Store::Sql {
            plan.up
                .push(create_table_sql(&table, &table_columns(&cur), dialect) + ";");
            for col in indexed(&cur) {
                plan.up.push(index_up(&table, col));
            }
            plan.down.push(format!("DROP TABLE IF EXISTS {table};"));
        }
        return Ok((cur, plan));
    };

    if prev.store != cur.store {
        bail!(
            "resources/{}.toml: the store cannot change from '{}' to '{}' once applied; make a new resource and move the data by hand",
            cur.name,
            if prev.store == Store::Sql {
                "sql"
            } else {
                "mongo"
            },
            if cur.store == Store::Sql {
                "sql"
            } else {
                "mongo"
            }
        );
    }
    if prev.table_name() != table {
        bail!(
            "resources/{}.toml: the table cannot change from '{}' to '{table}' once applied; rename it with a hand-written migration, then delete resources/.applied/{}.toml",
            cur.name,
            prev.table_name(),
            cur.name
        );
    }

    let sql = cur.store == Store::Sql;
    for f in &cur.fields {
        match prev.field(&f.name) {
            None => {
                plan.changes
                    .push(format!("+ field {} ({})", f.name, describe(f)));
                if sql {
                    let col = CollectedColumn::from_model_column(&column(f));
                    if let Some(why) = col.add_column_blocker(dialect) {
                        plan.notes.push(format!(
                            "column {table}.{} was not added: {why}. Write a migration by hand.",
                            f.name
                        ));
                    } else {
                        plan.up.push(format!(
                            "ALTER TABLE {table} ADD COLUMN {};",
                            col.ddl(dialect)
                        ));
                        plan.down
                            .push(format!("ALTER TABLE {table} DROP COLUMN {};", f.name));
                        if f.references.is_some() {
                            plan.up.push(index_up(&table, &f.name));
                        }
                    }
                }
            }
            Some(p) if p == f => {}
            Some(p) => {
                let mut what = Vec::new();
                if p.kind != f.kind {
                    what.push(format!("type {} -> {}", p.kind.name(), f.kind.name()));
                    plan.notes.push(format!(
                        "field {}: the type changed; existing data is not converted. Write a migration by hand.",
                        f.name
                    ));
                }
                if p.required != f.required {
                    what.push(
                        if f.required {
                            "now required"
                        } else {
                            "no longer required"
                        }
                        .into(),
                    );
                    if sql && f.required {
                        plan.notes.push(format!(
                            "field {}: it is required now, but existing rows may be empty in {table}. Fill them in and alter the column by hand.",
                            f.name
                        ));
                    }
                }
                if p.unique != f.unique {
                    what.push(
                        if f.unique {
                            "now unique"
                        } else {
                            "no longer unique"
                        }
                        .into(),
                    );
                    if sql {
                        plan.notes.push(format!(
                            "field {}: the UNIQUE constraint of {table} is not changed here. Write a migration by hand.",
                            f.name
                        ));
                    }
                }
                if p.default != f.default {
                    what.push("default changed".into());
                    if sql {
                        plan.notes.push(format!(
                            "field {}: the default of the existing column in {table} is not changed here.",
                            f.name
                        ));
                    }
                }
                if p.references != f.references {
                    what.push("references changed".into());
                    if sql {
                        plan.notes.push(format!(
                            "field {}: the foreign key of the existing column in {table} is not changed here. Write a migration by hand.",
                            f.name
                        ));
                    }
                }
                if validation_of(p) != validation_of(f) {
                    what.push("validation changed".into());
                }
                if (&p.label, p.hidden, p.readonly) != (&f.label, f.hidden, f.readonly) {
                    what.push("label/hidden/readonly changed".into());
                }
                plan.changes
                    .push(format!("~ field {}: {}", f.name, what.join(", ")));
            }
        }
    }
    for p in &prev.fields {
        if cur.field(&p.name).is_none() {
            plan.changes.push(format!("- field {}", p.name));
            plan.notes.push(format!(
                "field {} was removed: the code stops using it, but the data stays in {table}. Drop it with a hand-written migration if you want it gone.",
                p.name
            ));
        }
    }
    if prev.timestamps != cur.timestamps {
        if cur.timestamps {
            plan.changes.push("+ timestamps (updated_at)".into());
            if sql {
                plan.up
                    .push(format!("ALTER TABLE {table} ADD COLUMN updated_at TEXT;"));
                plan.down
                    .push(format!("ALTER TABLE {table} DROP COLUMN updated_at;"));
            }
        } else {
            plan.changes.push("- timestamps".into());
            plan.notes.push(format!(
                "timestamps was turned off: the code stops writing updated_at, the column stays in {table}."
            ));
        }
    }
    if prev.scope != cur.scope {
        plan.changes.push(match &cur.scope {
            Some(s) => format!("scope -> {s}"),
            None => "scope removed".into(),
        });
        if sql && let Some(s) = cur.scope.as_deref() {
            plan.up.push(index_up(&table, s));
        }
    }
    if prev.membership != cur.membership {
        plan.changes.push("membership changed".into());
    }
    if prev.actions != cur.actions {
        plan.changes.push("actions changed".into());
    }
    if prev.url_path() != cur.url_path() {
        plan.changes
            .push(format!("path {} -> {}", prev.url_path(), cur.url_path()));
    }
    if prev.page_size() != cur.page_size() {
        plan.changes.push("per_page changed".into());
    }
    if prev.admin != cur.admin {
        plan.changes.push("admin section changed".into());
    }
    Ok((cur, plan))
}

fn generated_files(project: &Path, r: &Resource) -> Vec<(PathBuf, String)> {
    let dir = app_dir(project, &r.name);
    vec![
        (dir.join("model.generated.tyl"), render_model(r)),
        (dir.join("routes.generated.tyl"), render_routes(r)),
        (dir.join("resource.generated.tyl"), render_meta(r)),
    ]
}

/// Writes the generated files, the starter files the project then owns, the migration and the copy
/// that the next diff starts from.
pub fn apply(project: &Path, name: &str) -> Result<Applied> {
    let (r, plan) = plan(project, name)?;
    let mut out = Applied::default();
    let dir = app_dir(project, &r.name);
    let generated = generated_files(project, &r);
    // A generated file that is missing or differs (the file was edited, or `ob` generates it
    // differently now) is written again even when the resource itself did not change.
    let stale = generated
        .iter()
        .any(|(p, text)| fs::read_to_string(p).ok().as_deref() != Some(text.as_str()));
    // A starter file that is gone (deleted to get a fresh one) is written again too.
    let missing = ["model.tyl", "routes.tyl"]
        .into_iter()
        .chain(
            (!r.actions.is_empty())
                .then_some(format!("{}_test.tyl", r.name))
                .as_deref(),
        )
        .any(|f| !dir.join(f).exists());
    if plan.is_empty() && !stale && !missing {
        out.plan = plan;
        return Ok(out);
    }
    for (path, text) in &generated {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, text).with_context(|| format!("failed to write '{}'", path.display()))?;
        out.written.push(path.clone());
    }
    let mut created = Vec::new();
    write_if_missing(
        &dir.join("model.tyl"),
        "-- Yours: `ob resource apply` never overwrites this file. Add methods to the model here.\nreturn require(\"./model.generated\")\n",
        &mut created,
    )?;
    write_if_missing(
        &dir.join("routes.tyl"),
        &render_user_routes(&r),
        &mut created,
    )?;
    // No endpoints, no test: the routes of such a resource are the owner's to test.
    if !r.actions.is_empty() {
        write_if_missing(
            &dir.join(format!("{}_test.tyl", r.name)),
            &render_test(&r),
            &mut created,
        )?;
    }
    out.written.extend(created);
    for f in ["model.tyl", "routes.tyl"] {
        let p = dir.join(f);
        if !out.written.contains(&p) {
            out.kept.push(p);
        }
    }
    if !plan.up.is_empty() {
        let migration_name = migration_label(&r, &plan);
        out.migration = Some(crate::migrations::generate_migration_with_sql(
            project,
            &migration_name,
            &plan.up.join("\n"),
            &plan
                .down
                .iter()
                .rev()
                .cloned()
                .collect::<Vec<_>>()
                .join("\n"),
        )?);
    }
    let snap = snapshot_path(project, &r.name);
    if let Some(parent) = snap.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&snap, r.to_toml()?)?;
    out.plan = plan;
    Ok(out)
}

/// The names to work on: the one given, or every resource of the project.
pub fn targets(project: &Path, name: Option<&str>) -> Result<Vec<String>> {
    match name {
        Some(n) => Ok(vec![n.to_string()]),
        None => {
            let all = resource_names(project)?;
            if all.is_empty() {
                bail!("no resources: create one with `ob g resource <name> field:type ...`");
            }
            Ok(all)
        }
    }
}

/// `ob g resource <name> [field:type ...]`: writes `resources/<name>.toml` when it does not exist,
/// then applies it.
pub fn generate_resource(
    project: &Path,
    raw_name: &str,
    raw_fields: &[String],
    store: Store,
) -> Result<Applied> {
    let (_, snake) = model_names(raw_name)?;
    let path = resources_dir(project).join(format!("{snake}.toml"));
    if path.exists() {
        if !raw_fields.is_empty() {
            bail!(
                "'{}' exists: edit it, then run `ob resource apply {snake}`",
                path.display()
            );
        }
    } else {
        if raw_fields.is_empty() {
            bail!("give the fields: `ob g resource {snake} title:string:required body:string`");
        }
        let mut specs = Vec::new();
        for raw in raw_fields {
            let f = parse_field(raw)?;
            if specs.iter().any(|x: &FieldSpec| x.name == f.name) {
                bail!("field '{}' is listed twice", f.name);
            }
            specs.push(f);
        }
        let r = Resource::from_specs(&snake, &specs, store)?;
        fs::create_dir_all(resources_dir(project))?;
        let text = format!(
            "# Resource `{snake}`: `ob resource diff` shows what a change would do, `ob resource apply` does it.\n{}",
            r.to_toml()?
        );
        fs::write(&path, text)?;
    }
    apply(project, &snake)
}
