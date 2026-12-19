use super::*;
use crate::config::AppConfig;
use crate::runtime::db::{DbDialect, ModelColumn, create_table_sql};

/// One `name:type[:required][:unique]` field of `ob g model`; `ob g resource` also takes
/// `ref=<table>`, `in=a,b,c` and `default=<value>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldSpec {
    pub name: String,
    pub kind: FieldKind,
    pub required: bool,
    pub unique: bool,
    /// `ref=projects`: the column references `projects(id)`.
    pub references: Option<String>,
    /// `on_delete=cascade` (or `set_null`, `restrict`): what deleting the referenced row does to this one.
    pub on_delete: Option<String>,
    /// `in=todo,doing,done`: the only values the field accepts.
    pub one_of: Vec<String>,
    pub default: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    Text,
    Integer,
    Real,
    Boolean,
    Datetime,
    Blob,
}

impl FieldKind {
    fn parse(raw: &str) -> Option<Self> {
        Some(match raw.to_ascii_lowercase().as_str() {
            "string" | "text" => Self::Text,
            "integer" | "int" => Self::Integer,
            "real" | "float" | "decimal" | "number" => Self::Real,
            "boolean" | "bool" => Self::Boolean,
            "datetime" | "timestamp" | "date" => Self::Datetime,
            "blob" | "binary" => Self::Blob,
            _ => return None,
        })
    }

    fn constructor(self) -> &'static str {
        match self {
            Self::Text => "db.text()",
            Self::Integer => "db.integer()",
            Self::Real => "db.real()",
            Self::Boolean => "db.boolean()",
            Self::Datetime => "db.datetime()",
            Self::Blob => "db.blob()",
        }
    }

    fn sql_type(self) -> &'static str {
        match self {
            Self::Text | Self::Datetime => "TEXT",
            Self::Integer | Self::Boolean => "INTEGER",
            Self::Real => "REAL",
            Self::Blob => "BLOB",
        }
    }

    /// A Lua literal used by the generated test, and whether the test can compare it after a
    /// round trip (booleans, dates and blobs come back in storage form).
    fn sample(self) -> (&'static str, bool) {
        match self {
            Self::Text => ("\"sample\"", true),
            Self::Integer => ("1", true),
            Self::Real => ("1.5", true),
            Self::Boolean => ("true", false),
            Self::Datetime => ("\"2026-01-01 00:00:00\"", false),
            Self::Blob => ("\"bytes\"", false),
        }
    }
}

const RESERVED_FIELDS: &[&str] = &["id", "created_at"];

/// Parses `title:string`, `email:string:unique:required`, `age:integer`, ...
pub fn parse_field(raw: &str) -> Result<FieldSpec> {
    let mut parts = raw.split(':');
    let name = parts.next().unwrap_or_default().trim();
    let valid = !name.is_empty()
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if !valid {
        bail!("invalid field name '{name}': use lowercase letters, digits and '_' (e.g. due_date)");
    }
    if RESERVED_FIELDS.contains(&name) {
        bail!("field '{name}' is added automatically; remove it from the list");
    }
    let kind_raw = parts.next().ok_or_else(|| {
        anyhow::anyhow!("field '{name}' needs a type, e.g. {name}:string (string, integer, real, boolean, datetime, blob)")
    })?;
    let kind = FieldKind::parse(kind_raw).ok_or_else(|| {
        anyhow::anyhow!("unknown type '{kind_raw}' for field '{name}' (string, integer, real, boolean, datetime, blob)")
    })?;
    let (mut required, mut unique) = (false, false);
    let (mut references, mut one_of, mut default) = (None, Vec::new(), None);
    let mut on_delete = None;
    for modifier in parts {
        let lower = modifier.to_ascii_lowercase();
        if let Some((key, value)) = modifier.split_once('=') {
            let value = value.trim();
            if value.is_empty() {
                bail!("modifier '{key}=' on field '{name}' needs a value");
            }
            match key.to_ascii_lowercase().as_str() {
                "ref" | "references" => references = Some(value.to_string()),
                "on_delete" => on_delete = Some(value.to_ascii_lowercase()),
                "in" => one_of = value.split(',').map(|v| v.trim().to_string()).collect(),
                "default" => default = Some(value.to_string()),
                other => bail!(
                    "unknown modifier '{other}=' on field '{name}' (required, unique, ref=<table>, on_delete=cascade, in=a,b,c, default=<value>)"
                ),
            }
            continue;
        }
        match lower.as_str() {
            "required" | "not_null" => required = true,
            "unique" => unique = true,
            other => bail!(
                "unknown modifier '{other}' on field '{name}' (required, unique, ref=<table>, on_delete=cascade, in=a,b,c, default=<value>)"
            ),
        }
    }
    Ok(FieldSpec {
        name: name.to_string(),
        kind,
        required,
        unique,
        references,
        on_delete,
        one_of,
        default,
    })
}

/// `BlogPost` / `blog_post` / `blog-post` -> (`BlogPost`, `blog_post`).
pub(super) fn model_names(raw: &str) -> Result<(String, String)> {
    let trimmed = raw.trim();
    let valid = !trimmed.is_empty()
        && trimmed
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
        && trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if !valid {
        bail!("invalid model name '{raw}': start with a letter, then letters, digits, '_' or '-'");
    }
    let mut snake = String::new();
    let mut pascal = String::new();
    let mut upper_next = true;
    let mut prev_lower = false;
    for c in trimmed.chars() {
        if c == '_' || c == '-' {
            upper_next = true;
            prev_lower = false;
            if !snake.ends_with('_') {
                snake.push('_');
            }
            continue;
        }
        if c.is_ascii_uppercase() && prev_lower && !snake.ends_with('_') {
            snake.push('_');
        }
        snake.push(c.to_ascii_lowercase());
        pascal.push(if upper_next {
            c.to_ascii_uppercase()
        } else {
            c
        });
        upper_next = false;
        prev_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
    }
    Ok((pascal, snake))
}

/// Naive English plural, enough for table names (`post` -> `posts`, `category` -> `categories`).
pub fn pluralize(snake: &str) -> String {
    let consonant_y = snake.ends_with('y')
        && snake.len() > 1
        && !matches!(
            snake.as_bytes()[snake.len() - 2],
            b'a' | b'e' | b'i' | b'o' | b'u'
        );
    if consonant_y {
        format!("{}ies", &snake[..snake.len() - 1])
    } else if snake.ends_with('s')
        || snake.ends_with('x')
        || snake.ends_with('z')
        || snake.ends_with("ch")
        || snake.ends_with("sh")
    {
        format!("{snake}es")
    } else {
        format!("{snake}s")
    }
}

fn model_columns(fields: &[FieldSpec]) -> Vec<ModelColumn> {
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
    for f in fields {
        cols.push(ModelColumn {
            name: f.name.clone(),
            sql_type: f.kind.sql_type(),
            primary_key: false,
            auto_increment: false,
            not_null: f.required,
            unique: f.unique,
            default_sql: None,
            references: None,
            on_delete: None,
        });
    }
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
    cols
}

fn render_model(class: &str, table: &str, fields: &[FieldSpec]) -> String {
    let mut cols = String::from("    id = db.integer():primary_key():auto_increment(),\n");
    for f in fields {
        let mut line = format!("    {} = {}", f.name, f.kind.constructor());
        if f.required {
            line.push_str(":not_null()");
        }
        if f.unique {
            line.push_str(":unique()");
        }
        cols.push_str(&line);
        cols.push_str(",\n");
    }
    cols.push_str("    created_at = db.datetime():default_now(),\n");
    format!(
        "local db = require(\"ob:db\")\nlocal conn = db.default()\n\nlocal {class} = conn:table(\"{table}\", {{\n{cols}}})\n\nconn:create_tables({class})\n\nreturn {class}\n"
    )
}

fn render_test(class: &str, snake: &str, fields: &[FieldSpec]) -> String {
    let attrs: Vec<String> = fields
        .iter()
        .map(|f| format!("{} = {}", f.name, f.kind.sample().0))
        .collect();
    let create_args = if attrs.is_empty() {
        "{}".to_string()
    } else {
        format!("{{ {} }}", attrs.join(", "))
    };
    let checks: String = fields
        .iter()
        .filter(|f| f.kind.sample().1)
        .map(|f| {
            format!(
                "        expect(found.{}).to_be({})\n",
                f.name,
                f.kind.sample().0
            )
        })
        .collect();
    format!(
        "local {class} = require(\"@src/models/{snake}\")\n\ndescribe(\"{class}\", function()\n    test(\"creates, finds and destroys a record\", function()\n        local record = {class}:create({create_args})\n        expect(record.id).to_be_truthy()\n\n        local found = {class}:find(record.id)\n        expect(found.id).to_be(record.id)\n{checks}\n        {class}:destroy(record.id)\n        expect({class}:find(record.id)).to_be(nil)\n    end)\nend)\n"
    )
}

/// `ob g model Post title:string age:integer`: the model, its migration and a test.
pub fn generate_model(
    project_dir: &Path,
    raw_name: &str,
    raw_fields: &[String],
) -> Result<Vec<PathBuf>> {
    let (class, snake) = model_names(raw_name)?;
    let table = pluralize(&snake);
    let mut fields = Vec::new();
    for raw in raw_fields {
        let f = parse_field(raw)?;
        if f.references.is_some() || !f.one_of.is_empty() || f.default.is_some() {
            bail!(
                "field '{}': ref=, in= and default= belong to resources; use `ob g resource`",
                f.name
            );
        }
        if fields.iter().any(|x: &FieldSpec| x.name == f.name) {
            bail!("field '{}' is listed twice", f.name);
        }
        fields.push(f);
    }

    let model_path = project_dir.join(format!("src/models/{snake}.tyl"));
    let test_path = project_dir.join(format!("src/models/{snake}_test.tyl"));
    for p in [&model_path, &test_path] {
        if p.exists() {
            bail!("'{}' already exists; refusing to overwrite it", p.display());
        }
    }

    let dialect = DbDialect::from_target(&AppConfig::load(project_dir).database.path);
    let up = create_table_sql(&table, &model_columns(&fields), dialect) + ";";
    let down = format!("DROP TABLE IF EXISTS {table};");

    let mut created = Vec::new();
    write_if_missing(
        &model_path,
        &render_model(&class, &table, &fields),
        &mut created,
    )?;
    write_if_missing(
        &test_path,
        &render_test(&class, &snake, &fields),
        &mut created,
    )?;
    let migration = crate::migrations::generate_migration_with_sql(
        project_dir,
        &format!("create_{table}"),
        &up,
        &down,
    )?;
    created.push(migration);
    Ok(created)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_parse_with_types_and_modifiers() {
        let f = parse_field("email:string:unique:required").unwrap();
        assert_eq!(
            (f.name.as_str(), f.kind, f.required, f.unique),
            ("email", FieldKind::Text, true, true)
        );
        assert_eq!(parse_field("age:int").unwrap().kind, FieldKind::Integer);
        assert_eq!(parse_field("price:decimal").unwrap().kind, FieldKind::Real);
        for bad in [
            "",
            "Title:string",
            "title",
            "title:nope",
            "title:string:wat",
            "id:integer",
            "created_at:datetime",
            "a-b:string",
            "1a:string",
        ] {
            assert!(parse_field(bad).is_err(), "'{bad}' should be rejected");
        }
    }

    #[test]
    fn names_are_cased_and_pluralised() {
        assert_eq!(model_names("Post").unwrap(), ("Post".into(), "post".into()));
        assert_eq!(
            model_names("blog_post").unwrap(),
            ("BlogPost".into(), "blog_post".into())
        );
        assert_eq!(
            model_names("BlogPost").unwrap(),
            ("BlogPost".into(), "blog_post".into())
        );
        assert!(
            model_names("1x").is_err() && model_names("a b").is_err() && model_names("").is_err()
        );
        for (s, p) in [
            ("post", "posts"),
            ("category", "categories"),
            ("day", "days"),
            ("box", "boxes"),
            ("address", "addresses"),
            ("branch", "branches"),
        ] {
            assert_eq!(pluralize(s), p);
        }
    }

    #[test]
    fn ddl_follows_the_configured_dialect() {
        let fields = vec![
            parse_field("title:string:required").unwrap(),
            parse_field("price:real").unwrap(),
        ];
        let cols = model_columns(&fields);
        let sqlite = create_table_sql("posts", &cols, DbDialect::Sqlite);
        assert!(
            sqlite.contains("id INTEGER PRIMARY KEY AUTOINCREMENT"),
            "{sqlite}"
        );
        assert!(
            sqlite.contains("title TEXT NOT NULL")
                && sqlite.contains("created_at TEXT DEFAULT (datetime('now'))")
        );
        let pg = create_table_sql("posts", &cols, DbDialect::Postgres);
        assert!(
            pg.contains("id BIGSERIAL PRIMARY KEY")
                && pg.contains("price DOUBLE PRECISION")
                && pg.contains("DEFAULT CURRENT_TIMESTAMP"),
            "{pg}"
        );
        let my = create_table_sql("posts", &cols, DbDialect::Mysql);
        assert!(
            my.contains("id BIGINT PRIMARY KEY AUTO_INCREMENT")
                && my.contains("price DOUBLE")
                && my.contains("created_at TEXT DEFAULT (UTC_TIMESTAMP())"),
            "{my}"
        );
    }

    #[test]
    fn model_and_test_text_match_the_dsl() {
        let fields = vec![
            parse_field("title:string:required").unwrap(),
            parse_field("done:boolean").unwrap(),
        ];
        let m = render_model("Post", "posts", &fields);
        assert!(
            m.contains("conn:table(\"posts\", {")
                && m.contains("title = db.text():not_null(),")
                && m.contains("done = db.boolean(),")
        );
        let t = render_test("Post", "post", &fields);
        assert!(t.contains("expect(found.title).to_be(\"sample\")"));
        assert!(
            !t.contains("found.done"),
            "booleans are not compared after the round trip"
        );
    }
}
