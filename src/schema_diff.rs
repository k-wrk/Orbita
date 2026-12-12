//! Diff between the tables the models declare and the live database (`ob db migrate --generate`).
//!
//! Only changes that are safe for existing data become SQL: new tables and new columns. Anything
//! else (a column that cannot be added in place, a column or table that exists only in the
//! database) is reported as a note and left for a hand-written migration.

use std::collections::BTreeMap;

use crate::runtime::db::{CollectedTable, DbDialect};

/// Tables the project never declares and the diff must ignore.
fn is_internal(table: &str) -> bool {
    // `_orbita_*`: the migration ledger and the queue's tables (`_orbita_queue_jobs`, ...).
    table.starts_with("_orbita_") || table.starts_with("sqlite_")
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct SchemaPlan {
    pub up: Vec<String>,
    pub down: Vec<String>,
    /// Things the user must look at: skipped changes and database objects no model declares.
    pub notes: Vec<String>,
}

impl SchemaPlan {
    pub fn is_empty(&self) -> bool {
        self.up.is_empty()
    }
}

/// `live` maps each table in the database to its column names, in order.
pub fn diff(
    models: &[CollectedTable],
    live: &BTreeMap<String, Vec<String>>,
    dialect: DbDialect,
) -> SchemaPlan {
    let mut plan = SchemaPlan::default();
    let live_lower: BTreeMap<String, &Vec<String>> = live
        .iter()
        .map(|(k, v)| (k.to_ascii_lowercase(), v))
        .collect();

    for table in models {
        let Some(live_cols) = live_lower.get(&table.name.to_ascii_lowercase()) else {
            plan.up.push(format!("{};", table.create_sql(dialect)));
            plan.down
                .push(format!("DROP TABLE IF EXISTS {};", table.name));
            continue;
        };
        let have: Vec<String> = live_cols.iter().map(|c| c.to_ascii_lowercase()).collect();

        for col in &table.columns {
            if have.contains(&col.name.to_ascii_lowercase()) {
                continue;
            }
            if let Some(why) = col.add_column_blocker(dialect) {
                plan.notes.push(format!(
                    "column {}.{} is missing in the database but was not added: {why}. Write a migration by hand.",
                    table.name, col.name
                ));
                continue;
            }
            plan.up.push(format!(
                "ALTER TABLE {} ADD COLUMN {};",
                table.name,
                col.ddl(dialect)
            ));
            plan.down.push(format!(
                "ALTER TABLE {} DROP COLUMN {};",
                table.name, col.name
            ));
        }

        let declared: Vec<String> = table
            .columns
            .iter()
            .map(|c| c.name.to_ascii_lowercase())
            .collect();
        for existing in live_cols.iter() {
            if !declared.contains(&existing.to_ascii_lowercase()) {
                plan.notes.push(format!(
                    "column {}.{existing} exists in the database but not in the model (left alone)",
                    table.name
                ));
            }
        }
    }

    for name in live.keys() {
        if is_internal(name) {
            continue;
        }
        if !models.iter().any(|t| t.name.eq_ignore_ascii_case(name)) {
            plan.notes.push(format!(
                "table {name} exists in the database but no model declares it (left alone)"
            ));
        }
    }

    // Undo in reverse order so a column goes before its table.
    plan.down.reverse();
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::db::CollectedColumn as Col;

    fn items() -> CollectedTable {
        CollectedTable {
            name: "items".into(),
            columns: vec![
                Col::for_test("id", "INTEGER", true, false, false, None),
                Col::for_test("name", "TEXT", false, true, false, None),
            ],
        }
    }

    fn live(tables: &[(&str, &[&str])]) -> BTreeMap<String, Vec<String>> {
        tables
            .iter()
            .map(|(t, cols)| (t.to_string(), cols.iter().map(|c| c.to_string()).collect()))
            .collect()
    }

    #[test]
    fn a_missing_table_is_created_and_dropped_on_rollback() {
        let plan = diff(&[items()], &live(&[]), DbDialect::Sqlite);
        assert_eq!(plan.up.len(), 1);
        assert!(plan.up[0].starts_with("CREATE TABLE IF NOT EXISTS items ("));
        assert!(plan.up[0].contains("name TEXT NOT NULL"));
        assert_eq!(plan.down, vec!["DROP TABLE IF EXISTS items;"]);
        assert!(plan.notes.is_empty());
    }

    #[test]
    fn a_matching_schema_produces_nothing_and_ignores_internal_tables() {
        let l = live(&[
            ("items", &["id", "name"]),
            ("_orbita_migrations", &["name"]),
            ("sqlite_sequence", &["name", "seq"]),
        ]);
        let plan = diff(&[items()], &l, DbDialect::Sqlite);
        assert_eq!(plan, SchemaPlan::default());
    }

    #[test]
    fn names_compare_case_insensitively() {
        let plan = diff(
            &[items()],
            &live(&[("ITEMS", &["ID", "Name"])]),
            DbDialect::Postgres,
        );
        assert!(plan.is_empty() && plan.notes.is_empty(), "{plan:?}");
    }

    #[test]
    fn a_new_safe_column_is_added_and_dropped_on_rollback() {
        let mut t = items();
        t.columns.push(Col::for_test(
            "stock",
            "INTEGER",
            false,
            false,
            false,
            Some("0"),
        ));
        let plan = diff(
            &[t],
            &live(&[("items", &["id", "name"])]),
            DbDialect::Postgres,
        );
        assert_eq!(
            plan.up,
            vec!["ALTER TABLE items ADD COLUMN stock INTEGER DEFAULT 0;"]
        );
        assert_eq!(plan.down, vec!["ALTER TABLE items DROP COLUMN stock;"]);
    }

    #[test]
    fn unsafe_columns_become_notes_not_sql() {
        let mut t = items();
        t.columns.extend([
            Col::for_test("sku", "TEXT", false, true, false, None),
            Col::for_test("slug", "TEXT", false, false, true, None),
            Col::for_test(
                "seen_at",
                "TEXT",
                false,
                false,
                false,
                Some("(datetime('now'))"),
            ),
        ]);
        let plan = diff(
            &[t.clone()],
            &live(&[("items", &["id", "name"])]),
            DbDialect::Sqlite,
        );
        assert!(plan.up.is_empty(), "{:?}", plan.up);
        assert_eq!(plan.notes.len(), 3, "{:?}", plan.notes);
        assert!(plan.notes[0].contains("items.sku") && plan.notes[0].contains("NOT NULL"));
        assert!(plan.notes[1].contains("items.slug") && plan.notes[1].contains("UNIQUE"));
        assert!(plan.notes[2].contains("items.seen_at") && plan.notes[2].contains("constant"));

        // PostgreSQL accepts a function default in ADD COLUMN.
        let pg = diff(
            &[t],
            &live(&[("items", &["id", "name"])]),
            DbDialect::Postgres,
        );
        assert!(pg.up.iter().any(|s| s.contains("seen_at")), "{:?}", pg.up);
    }

    #[test]
    fn database_only_objects_are_reported_and_left_alone() {
        let l = live(&[
            ("items", &["id", "name", "legacy"]),
            ("old_things", &["id"]),
        ]);
        let plan = diff(&[items()], &l, DbDialect::Sqlite);
        assert!(plan.up.is_empty() && plan.down.is_empty());
        assert!(plan.notes.iter().any(|n| n.contains("items.legacy")));
        assert!(plan.notes.iter().any(|n| n.contains("table old_things")));
    }

    #[test]
    fn rollback_undoes_in_reverse_order() {
        let other = CollectedTable {
            name: "tags".into(),
            columns: vec![Col::for_test("id", "INTEGER", true, false, false, None)],
        };
        let plan = diff(&[items(), other], &live(&[]), DbDialect::Sqlite);
        assert_eq!(
            plan.down,
            vec!["DROP TABLE IF EXISTS tags;", "DROP TABLE IF EXISTS items;"]
        );
    }
}
