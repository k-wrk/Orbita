//! `resources/<name>.toml`: one file that describes a resource (its fields, validation, endpoints and
//! admin screen). `ob g resource` and `ob resource apply` turn it into a model, routes and a migration.

use serde::{Deserialize, Serialize};

use super::model::model_names;
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Store {
    #[default]
    Sql,
    Mongo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Index,
    Show,
    Create,
    Update,
    Delete,
}

impl Action {
    pub fn name(self) -> &'static str {
        match self {
            Self::Index => "index",
            Self::Show => "show",
            Self::Create => "create",
            Self::Update => "update",
            Self::Delete => "delete",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[serde(alias = "text")]
    String,
    #[serde(alias = "int")]
    Integer,
    #[serde(alias = "float", alias = "number")]
    Real,
    #[serde(alias = "bool")]
    Boolean,
    #[serde(alias = "date", alias = "timestamp")]
    Datetime,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Integer => "integer",
            Self::Real => "real",
            Self::Boolean => "boolean",
            Self::Datetime => "datetime",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Email,
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "is_false")]
    pub required: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub unique: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<toml::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_length: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_length: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub one_of: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<Format>,
    /// The name an admin screen shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Never returned by the API and never shown by the admin (a password hash, a token).
    #[serde(default, skip_serializing_if = "is_false")]
    pub hidden: bool,
    /// Shown, but not editable, in the admin.
    #[serde(default, skip_serializing_if = "is_false")]
    pub readonly: bool,
    /// The table this integer column points at (`REFERENCES <table>(id)`, with an index). SQL only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub references: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub list: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub search: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<String>,
    /// A field name, `-` in front for descending: `-created_at`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_page: Option<u32>,
}

impl AdminSpec {
    fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

fn all_actions() -> Vec<Action> {
    vec![
        Action::Index,
        Action::Show,
        Action::Create,
        Action::Update,
        Action::Delete,
    ]
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resource {
    /// The file name without `.toml`.
    #[serde(skip)]
    pub name: String,
    #[serde(default)]
    pub store: Store,
    /// The SQL table or Mongo collection; the plural of the name by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<String>,
    /// The URL prefix of the endpoints; `/api/v1/<table>` by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default = "all_actions")]
    pub actions: Vec<Action>,
    /// Page size of `index` (20 by default, at most 200).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_page: Option<u32>,
    /// Adds an `updated_at` column that every update refreshes ("last modified").
    #[serde(default, skip_serializing_if = "is_false")]
    pub timestamps: bool,
    /// An integer field that holds the id of the signed-in user (`ctx.user.id`): the generated
    /// routes only show, change and delete the rows of that user, and set it when creating one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, rename = "fields")]
    pub fields: Vec<Field>,
    #[serde(default, skip_serializing_if = "AdminSpec::is_empty")]
    pub admin: AdminSpec,
}

/// Names a resource cannot use for a field: the generated model owns them.
const RESERVED: &[&str] = &["id", "_id", "created_at"];

/// What `ctx:validate` and the routes treat as a column of the table besides the declared fields.
pub const AUTO_COLUMNS: &[&str] = &["id", "_id", "created_at", "updated_at"];

impl Resource {
    pub fn class(&self) -> String {
        model_names(&self.name).map(|n| n.0).unwrap_or_default()
    }

    pub fn snake(&self) -> String {
        model_names(&self.name).map(|n| n.1).unwrap_or_default()
    }

    pub fn table_name(&self) -> String {
        self.table
            .clone()
            .unwrap_or_else(|| pluralize(&self.snake()))
    }

    pub fn url_path(&self) -> String {
        match &self.path {
            Some(p) => format!("/{}", p.trim_matches('/')),
            None => format!("/api/v1/{}", self.table_name()),
        }
    }

    pub fn page_size(&self) -> u32 {
        self.per_page.unwrap_or(20).clamp(1, 200)
    }

    pub fn has(&self, a: Action) -> bool {
        self.actions.contains(&a)
    }

    pub fn field(&self, name: &str) -> Option<&Field> {
        self.fields.iter().find(|f| f.name == name)
    }

    /// Parses and checks one resource file.
    pub fn parse(name: &str, text: &str) -> Result<Self> {
        let mut r: Resource = toml::from_str(text)
            .map_err(|e| anyhow::anyhow!("resources/{name}.toml: {}", e.message()))?;
        let (_, snake) = model_names(name)?;
        r.name = snake;
        r.check()?;
        Ok(r)
    }

    fn check(&self) -> Result<()> {
        let name = &self.name;
        let err = |m: String| anyhow::anyhow!("resources/{name}.toml: {m}");
        if self.fields.is_empty() {
            return Err(err("declare at least one [[fields]] entry".into()));
        }
        let mut seen = std::collections::HashSet::new();
        for a in &self.actions {
            if !seen.insert(a.name()) {
                return Err(err(format!("action '{}' is listed twice", a.name())));
            }
        }
        if let Some(t) = &self.table
            && !is_ident(t)
        {
            return Err(err(format!("table '{t}': use letters, digits and '_'")));
        }
        if let Some(p) = &self.path
            && (p.contains("..")
                || p.contains(' ')
                || p.contains('\n')
                || p.contains('\r')
                || p.trim_matches('/').is_empty())
        {
            return Err(err(format!("path '{p}' is not a valid URL path")));
        }
        const LUA_KEYWORDS: &[&str] = &[
            "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto",
            "if", "in", "local", "nil", "not", "or", "repeat", "return", "then", "true", "until",
            "while",
        ];
        let mut names = std::collections::HashSet::new();
        for f in &self.fields {
            if !is_ident(&f.name) || f.name.starts_with(|c: char| c.is_ascii_digit()) {
                return Err(err(format!(
                    "field '{}': start with a letter or '_', then letters, digits or '_'",
                    f.name
                )));
            }
            if LUA_KEYWORDS.contains(&f.name.as_str()) {
                return Err(err(format!(
                    "field '{}' is a Lua keyword and cannot be used as a field name",
                    f.name
                )));
            }
            if RESERVED.contains(&f.name.as_str()) || (self.timestamps && f.name == "updated_at") {
                return Err(err(format!(
                    "field '{}' is reserved: the generated model adds it",
                    f.name
                )));
            }
            if !names.insert(f.name.as_str()) {
                return Err(err(format!("field '{}' is listed twice", f.name)));
            }
            if let (Some(min), Some(max)) = (f.min_length, f.max_length)
                && min > max
            {
                return Err(err(format!(
                    "field '{}': min_length {min} is above max_length {max}",
                    f.name
                )));
            }
            let text_only = f.min_length.is_some()
                || f.max_length.is_some()
                || !f.one_of.is_empty()
                || f.format.is_some();
            if text_only && f.kind != Kind::String {
                return Err(err(format!(
                    "field '{}': min_length, max_length, one_of and format apply to string fields",
                    f.name
                )));
            }
            if f.one_of.iter().any(|v| v.contains(',') || v.contains('|')) {
                return Err(err(format!(
                    "field '{}': a one_of value cannot contain ',' or '|'",
                    f.name
                )));
            }
            if let Some(t) = &f.references {
                if self.store != Store::Sql {
                    return Err(err(format!(
                        "field '{}': references needs store = \"sql\"",
                        f.name
                    )));
                }
                if f.kind != Kind::Integer {
                    return Err(err(format!(
                        "field '{}': references applies to integer fields",
                        f.name
                    )));
                }
                if !is_ident(t) {
                    return Err(err(format!(
                        "field '{}': references '{t}': use letters, digits and '_'",
                        f.name
                    )));
                }
            }
            if let Some(d) = &f.default {
                let ok = match (f.kind, d) {
                    (Kind::String | Kind::Datetime, toml::Value::String(_)) => true,
                    (Kind::Integer, toml::Value::Integer(_)) => true,
                    (Kind::Real, toml::Value::Integer(_) | toml::Value::Float(_)) => true,
                    (Kind::Boolean, toml::Value::Boolean(_)) => true,
                    _ => false,
                };
                if !ok {
                    return Err(err(format!(
                        "field '{}': the default does not match the type {}",
                        f.name,
                        f.kind.name()
                    )));
                }
            }
        }
        if let Some(s) = &self.scope {
            match self.field(s) {
                Some(f) if f.kind == Kind::Integer => {}
                Some(_) => return Err(err(format!("scope '{s}' must be an integer field"))),
                None => return Err(err(format!("scope '{s}' is not a field"))),
            }
        }
        let known = |what: &str, list: &[String]| -> Result<()> {
            for n in list {
                let auto =
                    AUTO_COLUMNS.contains(&n.as_str()) && (n != "updated_at" || self.timestamps);
                if self.field(n).is_none() && !auto {
                    return Err(err(format!("admin.{what}: '{n}' is not a field")));
                }
            }
            Ok(())
        };
        known("list", &self.admin.list)?;
        known("search", &self.admin.search)?;
        for n in &self.admin.search {
            if self.field(n).is_some_and(|f| f.hidden) {
                return Err(err(format!(
                    "admin.search: '{n}' is hidden and cannot be searchable"
                )));
            }
        }
        known("filters", &self.admin.filters)?;
        if let Some(o) = &self.admin.order {
            known("order", &[o.trim_start_matches('-').to_string()])?;
        }
        if self.admin.per_page == Some(0) {
            return Err(err("admin.per_page must be at least 1".into()));
        }
        if self.per_page == Some(0) {
            return Err(err("per_page must be at least 1".into()));
        }
        Ok(())
    }

    /// A resource written by `ob g resource post title:string:required`.
    pub fn from_specs(name: &str, specs: &[FieldSpec], store: Store) -> Result<Self> {
        let (_, snake) = model_names(name)?;
        let fields = specs
            .iter()
            .map(|s| Field {
                name: s.name.clone(),
                kind: match s.kind {
                    FieldKind::Text | FieldKind::Blob => Kind::String,
                    FieldKind::Integer => Kind::Integer,
                    FieldKind::Real => Kind::Real,
                    FieldKind::Boolean => Kind::Boolean,
                    FieldKind::Datetime => Kind::Datetime,
                },
                required: s.required,
                unique: s.unique,
                default: s.default.as_deref().map(|d| default_value(s.kind, d)),
                min_length: None,
                max_length: None,
                one_of: s.one_of.clone(),
                format: None,
                label: None,
                hidden: false,
                readonly: false,
                references: s.references.clone(),
            })
            .collect();
        let r = Resource {
            name: snake,
            store,
            table: None,
            path: None,
            actions: all_actions(),
            per_page: None,
            // A new resource keeps a "last modified"; a file written by hand opts in.
            timestamps: true,
            scope: None,
            fields,
            admin: AdminSpec::default(),
        };
        r.check()?;
        Ok(r)
    }

    pub fn to_toml(&self) -> Result<String> {
        Ok(toml::to_string_pretty(self)?)
    }
}

/// The TOML value of `default=<text>` for a field of `kind`; text that does not parse as the type
/// stays a string, and `check` then refuses it with the usual message.
fn default_value(kind: FieldKind, raw: &str) -> toml::Value {
    let text = || toml::Value::String(raw.to_string());
    match kind {
        FieldKind::Integer => raw
            .parse()
            .map(toml::Value::Integer)
            .unwrap_or_else(|_| text()),
        FieldKind::Real => raw
            .parse()
            .map(toml::Value::Float)
            .unwrap_or_else(|_| text()),
        FieldKind::Boolean => raw
            .parse()
            .map(toml::Value::Boolean)
            .unwrap_or_else(|_| text()),
        _ => text(),
    }
}

fn is_ident(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

pub fn resources_dir(project_dir: &Path) -> PathBuf {
    project_dir.join("resources")
}

/// The names (file stems) of the resources the project declares, sorted.
pub fn resource_names(project_dir: &Path) -> Result<Vec<String>> {
    let dir = resources_dir(project_dir);
    let mut names = Vec::new();
    if let Ok(rd) = fs::read_dir(&dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "toml")
                && let Some(stem) = p.file_stem().and_then(|s| s.to_str())
            {
                names.push(stem.to_string());
            }
        }
    }
    names.sort();
    Ok(names)
}

pub fn load_resource(project_dir: &Path, name: &str) -> Result<Resource> {
    let (_, snake) = model_names(name)?;
    let path = resources_dir(project_dir).join(format!("{snake}.toml"));
    let text = fs::read_to_string(&path).with_context(|| {
        format!(
            "'{}' does not exist; create it with `ob g resource {snake} field:type ...`",
            path.display()
        )
    })?;
    Resource::parse(&snake, &text)
}
