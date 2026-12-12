use super::*;

/// Generates a new modular app (Django style): `src/apps/<name>/`
pub fn generate_app(project_dir: &Path, raw_name: &str) -> Result<Vec<PathBuf>> {
    let name = sanitize_ident(raw_name)?;
    let app_dir = project_dir.join("src/apps").join(&name);
    let mut created = Vec::new();

    write_if_missing(
        &app_dir.join("model.tyl"),
        &format!(
            r#"-- Model do app `{name}`
local sqlite = require("ob:sqlite")

local M = {{}}

function M.items()
    return {{
        {{ id = 1, title = "Primeiro item de {name}" }},
    }}
end

return M
"#
        ),
        &mut created,
    )?;

    write_if_missing(
        &app_dir.join("routes/index.tyl"),
        &format!(
            r#"-- Rota principal do app `{name}`
local model = require("apps/{name}/model")

return {{
    load = function()
        return {{
            heading = "{name}",
            items = model.items(),
        }}
    end,
}}
"#
        ),
        &mut created,
    )?;

    write_if_missing(
        &app_dir.join("routes/index.html"),
        include_str!("../../templates/generate_app/routes/index.html"),
        &mut created,
    )?;

    write_if_missing(
        &app_dir.join(format!("{name}_test.tyl")),
        &format!(
            r#"local router = require("ob:router")

local app = router.new()
    :mount("/{name}", "src/apps/{name}/routes")

describe("App {name}", function()
    test("renderiza GET /{name}", function()
        local res = app:handle({{ method = "GET", path = "/{name}", query = {{}} }})
        expect(res.status).to_be(200)
        expect(string.find(res.body, "{name}") ~= nil).to_be(true)
    end)
end)
"#
        ),
        &mut created,
    )?;

    Ok(created)
}

/// Generates a paired route (`.tyl` + `.html`) in `src/apps/<app>/routes/<route_path>`
/// Format of `spec`: `<app>/<route_path>` (e.g. `tasks/archive` or `tasks/[id]`)
pub fn generate_route(project_dir: &Path, spec: &str) -> Result<Vec<PathBuf>> {
    let norm = spec.trim().trim_matches('/').replace('\\', "/");
    let Some((app_name, route_rel)) = norm.split_once('/') else {
        bail!(
            "invalid format '{spec}': use '<app>/<route>' (e.g. 'tasks/archive' or 'tasks/[id]')"
        );
    };
    let app = sanitize_ident(app_name)?;
    let route_clean = route_rel.trim_matches('/');
    if route_clean.is_empty() || route_clean.contains("..") {
        bail!("invalid route path: '{route_rel}'");
    }

    let base = project_dir
        .join("src/apps")
        .join(&app)
        .join("routes")
        .join(route_clean);
    let mut created = Vec::new();

    write_if_missing(
        &base.with_extension("tyl"),
        &format!(
            r#"-- Rota `{app}/{route_clean}`
return {{
    load = function(ctx)
        return {{
            title = "{route_clean}",
            params = ctx.params,
        }}
    end,

    action = function(ctx)
        return ctx:redirect(ctx.path, 303)
    end,
}}
"#
        ),
        &mut created,
    )?;

    write_if_missing(
        &base.with_extension("html"),
        r#"<header class="view-header">
  <h1 class="view-title">{{ title }}</h1>
</header>

<section class="panel">
  <p>Template gerado automaticamente pelo Orbita.</p>
</section>
"#,
        &mut created,
    )?;

    Ok(created)
}

/// Generates a separate component, Angular style (`.tyl` + `.html` + `.css`)
/// Format of `spec`: `<app>/<component_name>` (e.g. `tasks/badge`)
pub fn generate_component(project_dir: &Path, spec: &str) -> Result<Vec<PathBuf>> {
    let norm = spec.trim().trim_matches('/').replace('\\', "/");
    let Some((app_name, comp_raw)) = norm.split_once('/') else {
        bail!("invalid format '{spec}': use '<app>/<component>' (e.g. 'tasks/badge')");
    };
    let app = sanitize_ident(app_name)?;
    let comp = sanitize_ident(comp_raw)?;

    let comp_dir = project_dir
        .join("src/apps")
        .join(&app)
        .join("components")
        .join(&comp);
    let mut created = Vec::new();

    write_if_missing(
        &comp_dir.join(format!("{comp}.tyl")),
        &format!(
            r#"-- Componente `{comp}` (pareado com {comp}.html)
local html = require("ob:html")

return function(props: {{ label: string? }})
    return html.template("apps/{app}/components/{comp}/{comp}.html", {{
        label = props.label or "{comp}",
    }})
end
"#
        ),
        &mut created,
    )?;

    write_if_missing(
        &comp_dir.join(format!("{comp}.html")),
        &format!(
            r#"<div class="ob-{comp}">
  <span>{{{{ label }}}}</span>
</div>
"#
        ),
        &mut created,
    )?;

    write_if_missing(
        &comp_dir.join(format!("{comp}.css")),
        &format!(
            r#".ob-{comp} {{
  display: inline-flex;
  align-items: center;
}}
"#
        ),
        &mut created,
    )?;

    Ok(created)
}

/// Generates a complete authentication module (`ob g auth`, Rails 8 / Laravel Breeze style):
/// `src/apps/auth/{model.tyl, middleware.tyl, routes/login.tyl+.html, routes/register.tyl+.html, routes/logout.tyl}`
/// using Argon2id (`ob:crypto`), signed cookies (`ob:auth`) and `ob:cache`.
pub fn generate_auth(project_dir: &Path) -> Result<Vec<PathBuf>> {
    let mut created = Vec::new();
    let auth_dir = project_dir.join("src/apps/auth");
    let routes_dir = auth_dir.join("routes");

    write_if_missing(
        &auth_dir.join("model.tyl"),
        include_str!("../../templates/generate_auth/model.tyl"),
        &mut created,
    )?;

    write_if_missing(
        &auth_dir.join("middleware.tyl"),
        include_str!("../../templates/generate_auth/middleware.tyl"),
        &mut created,
    )?;

    write_if_missing(
        &routes_dir.join("login.tyl"),
        include_str!("../../templates/generate_auth/login.tyl"),
        &mut created,
    )?;

    write_if_missing(
        &routes_dir.join("login.html"),
        include_str!("../../templates/generate_auth/login.html"),
        &mut created,
    )?;

    write_if_missing(
        &routes_dir.join("register.tyl"),
        include_str!("../../templates/generate_auth/register.tyl"),
        &mut created,
    )?;

    write_if_missing(
        &routes_dir.join("register.html"),
        include_str!("../../templates/generate_auth/register.html"),
        &mut created,
    )?;

    write_if_missing(
        &routes_dir.join("logout.tyl"),
        include_str!("../../templates/generate_auth/logout.tyl"),
        &mut created,
    )?;

    Ok(created)
}

/// Generates a custom command, Laravel Artisan style, in `src/commands/<name>.tyl`.
pub fn generate_command(project_dir: &Path, raw_name: &str) -> Result<PathBuf> {
    let clean = raw_name
        .trim()
        .to_ascii_lowercase()
        .replace([':', '-', ' '], "_");
    let ident = sanitize_ident(&clean)?;
    let cmd_dir = project_dir.join("src/commands");
    fs::create_dir_all(&cmd_dir)?;
    let path = cmd_dir.join(format!("{ident}.tyl"));
    let mut created = Vec::new();
    write_if_missing(
        &path,
        &format!(
            r#"-- Custom Orbita Command: {raw_name}
-- Run with: ob cmd {ident} [--dry-run]
local cli = require("ob:cli")

local app = cli.new("{ident}", "1.0.0", "Custom project command '{raw_name}'")

app:command("run", "Execute {raw_name}", {{
    {{ name = "dry_run", flag = "--dry-run", type = "boolean", default = false, description = "Preview without applying changes" }},
}}, function(args, io)
    io.title("Command: {raw_name}")
    if args.dry_run then
        io.warn("Dry-run mode enabled.")
    else
        io.success("Command '{raw_name}' executed successfully!")
    end
end)

-- Forward ob.args directly into the 'run' handler
local forwarded = {{ "run" }}
for _, a in ipairs(ob.args or {{}}) do
    table.insert(forwarded, a)
end
app:run(forwarded)
"#
        ),
        &mut created,
    )?;
    Ok(path)
}
