//! Schema collection for `ob db migrate --generate`.
//!
//! In collect mode every `conn:table(name, cols)` is recorded (the last definition of a name
//! wins) and `create_tables` / `create_table` do nothing, so loading the models never touches the
//! database. The recorded tables are then diffed against the live schema.

use super::*;

static COLLECT: AtomicBool = AtomicBool::new(false);
static TABLES: Mutex<Vec<CollectedTable>> = Mutex::new(Vec::new());

/// A column as declared by a model.
#[derive(Debug, Clone)]
pub struct CollectedColumn {
    pub name: String,
    spec: ColumnSpec,
}

impl CollectedColumn {
    /// Builds a column without a Lua runtime, for the unit tests of the schema diff.
    #[cfg(test)]
    pub fn for_test(
        name: &str,
        sql_type: &str,
        primary_key: bool,
        not_null: bool,
        unique: bool,
        default: Option<&str>,
    ) -> Self {
        let mut spec = ColumnSpec::new(sql_type);
        spec.primary_key = primary_key;
        spec.auto_increment = primary_key;
        spec.not_null = not_null;
        spec.unique = unique;
        spec.default_sql = default.map(str::to_string);
        Self {
            name: name.to_string(),
            spec,
        }
    }

    /// A column of a generated resource, so `ob resource apply` can ask the same questions
    /// (`ddl`, `add_column_blocker`) as the schema diff does.
    pub fn from_model_column(c: &super::ModelColumn) -> Self {
        let mut spec = ColumnSpec::new(c.sql_type);
        spec.primary_key = c.primary_key;
        spec.auto_increment = c.auto_increment;
        spec.not_null = c.not_null;
        spec.unique = c.unique;
        spec.default_sql = c.default_sql.clone();
        spec.references = c.references.clone();
        spec.on_delete = c.on_delete.clone();
        Self {
            name: c.name.clone(),
            spec,
        }
    }

    /// The column definition as `CREATE TABLE` / `ADD COLUMN` write it for `dialect`.
    pub fn ddl(&self, dialect: DbDialect) -> String {
        self.spec.to_ddl_for(&self.name, dialect)
    }

    /// Why this column cannot be added to a table that already has rows, if it cannot.
    pub fn add_column_blocker(&self, dialect: DbDialect) -> Option<&'static str> {
        let s = &self.spec;
        if s.primary_key {
            return Some("it is a primary key");
        }
        if s.unique {
            return Some("it is UNIQUE");
        }
        if s.not_null && s.default_sql.is_none() {
            return Some("it is NOT NULL without a default, so existing rows would have no value");
        }
        if dialect == DbDialect::Sqlite
            && let Some(def) = &s.default_sql
        {
            let d = def.to_ascii_lowercase();
            if d.starts_with('(') || d.contains("current_") {
                return Some("SQLite cannot add a column whose default is not a constant");
            }
        }
        None
    }
}

/// A table as declared by a model.
#[derive(Debug, Clone)]
pub struct CollectedTable {
    pub name: String,
    pub columns: Vec<CollectedColumn>,
}

impl CollectedTable {
    /// `CREATE TABLE IF NOT EXISTS`, identical to what `conn:create_tables()` emits.
    pub fn create_sql(&self, dialect: DbDialect) -> String {
        let defs: Vec<String> = self.columns.iter().map(|c| c.ddl(dialect)).collect();
        format!(
            "CREATE TABLE IF NOT EXISTS {} (\n  {}\n)",
            self.name,
            defs.join(",\n  ")
        )
    }
}

/// Turns collect mode on or off. Turning it on clears what was collected before.
pub fn set_collect_mode(on: bool) {
    if on && let Ok(mut t) = TABLES.lock() {
        t.clear();
    }
    COLLECT.store(on, Ordering::SeqCst);
}

pub(super) fn collecting() -> bool {
    COLLECT.load(Ordering::SeqCst)
}

pub(super) fn record(name: &str, columns: &[(String, ColumnSpec)]) {
    let table = CollectedTable {
        name: name.to_string(),
        columns: columns
            .iter()
            .map(|(n, s)| CollectedColumn {
                name: n.clone(),
                spec: s.clone(),
            })
            .collect(),
    };
    if let Ok(mut t) = TABLES.lock() {
        t.retain(|x| x.name != table.name);
        t.push(table);
    }
}

/// The tables recorded while collect mode was on, sorted by name.
pub fn collected_tables() -> Vec<CollectedTable> {
    let mut v = TABLES.lock().map(|t| t.clone()).unwrap_or_default();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}
