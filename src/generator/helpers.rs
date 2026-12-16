use super::*;

pub(super) fn sanitize_ident(raw: &str) -> Result<String> {
    let s = raw.trim().to_ascii_lowercase().replace('-', "_");
    if s.is_empty() || !s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        bail!("invalid name '{raw}': use only letters, digits, '_' or '-'");
    }
    Ok(s)
}

pub(super) fn write_if_missing(
    path: &Path,
    content: &str,
    created: &mut Vec<PathBuf>,
) -> Result<()> {
    if path.exists() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create directory '{}'", parent.display()))?;
    }
    fs::write(path, content).with_context(|| format!("failed to write '{}'", path.display()))?;
    created.push(path.to_path_buf());
    Ok(())
}

/// Production checklist emitted by every scaffold (`ob init`).
pub(super) const DEPLOY_CHECKLIST: &str = "# Production checklist

Before you deploy, confirm each item:

- [ ] `APP_ENV=production` is set (otherwise stack traces and `/__orbita/debug` stay on).
- [ ] `APP_SECRET` is a strong random value (`openssl rand -hex 32`), set through the
      environment, never committed. Rotating it invalidates sessions and signed URLs.
- [ ] TLS terminates in front of the app (reverse proxy or platform). Cookies are `Secure`.
- [ ] `router.security_headers()` is registered (web scaffold: already on).
- [ ] `router.csrf()` is on for browser apps; only `Authorization: Bearer` APIs are exempt.
- [ ] `router.cors({ origins = { ... } })` lists exact origins, not `*`, when credentials are used.
- [ ] `router.rate_limit(...)` is on; set `trust_proxy = true` ONLY behind a proxy you control.
- [ ] Database URLs use `sslmode=verify-full` (PostgreSQL) or `tls=true` (MongoDB).
- [ ] The `[permissions]` allowlist in `ob.toml` is as narrow as possible (no blanket `--allow-net`).
- [ ] `.env`, `config.local.toml` and `storage/.app_secret` are not in version control.
- [ ] Dependencies are up to date (`cargo audit` on the runtime you deploy).
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_app_route_and_component() {
        let tmp = std::env::temp_dir().join(format!("orbita_gen_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let app_files = generate_app(&tmp, "billing").unwrap();
        assert_eq!(app_files.len(), 4);
        assert!(tmp.join("src/apps/billing/routes/index.tyl").is_file());
        assert!(tmp.join("src/apps/billing/routes/index.html").is_file());

        let route_files = generate_route(&tmp, "billing/invoices/[id]").unwrap();
        assert_eq!(route_files.len(), 2);
        assert!(
            tmp.join("src/apps/billing/routes/invoices/[id].tyl")
                .is_file()
        );
        assert!(
            tmp.join("src/apps/billing/routes/invoices/[id].html")
                .is_file()
        );

        let comp_files = generate_component(&tmp, "billing/status_badge").unwrap();
        assert_eq!(comp_files.len(), 3);
        assert!(
            tmp.join("src/apps/billing/components/status_badge/status_badge.tyl")
                .is_file()
        );
        assert!(
            tmp.join("src/apps/billing/components/status_badge/status_badge.html")
                .is_file()
        );
        assert!(
            tmp.join("src/apps/billing/components/status_badge/status_badge.css")
                .is_file()
        );

        let auth_files = generate_auth(&tmp).unwrap();
        assert_eq!(auth_files.len(), 7);
        assert!(tmp.join("src/apps/auth/middleware.tyl").is_file());

        let api_dir = tmp.join("my_api");
        let api_files = init_api_project(&api_dir, Some("my-api".into())).unwrap();
        assert_eq!(api_files.len(), 24);
        assert!(api_dir.join("config.local.example.toml").is_file());
        assert!(api_dir.join("config.test.toml").is_file());
        for kit_file in [
            "src/jobs.tyl",
            "src/worker.tyl",
            "README.md",
            "justfile",
            "infra/dev.sh",
            "config.dev.toml",
            "docs/decisions.md",
        ] {
            assert!(api_dir.join(kit_file).is_file(), "{kit_file}");
        }
        // The container and database names are derived from the package name.
        let dev_sh = std::fs::read_to_string(api_dir.join("infra/dev.sh")).unwrap();
        assert!(dev_sh.contains("DB=\"my_api\""));
        let compose = std::fs::read_to_string(api_dir.join("docker-compose.yml")).unwrap();
        assert!(compose.contains("POSTGRES_DB: my_api") && compose.contains("127.0.0.1:5433:5432"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(api_dir.join("infra/dev.sh"))
                .unwrap()
                .permissions()
                .mode();
            assert!(mode & 0o111 != 0, "infra/dev.sh must be executable");
        }
        assert!(api_dir.join("src/app.tyl").is_file());
        assert!(api_dir.join("src/apps/items/routes.tyl").is_file());
        assert!(!api_dir.join("public").exists());

        let _ = fs::remove_dir_all(&tmp);
    }

    /// Every scaffold template must be valid TypeLua/Lua (and TOML/HTML must parse).
    #[test]
    fn every_scaffold_template_is_valid() {
        fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else {
                    out.push(p);
                }
            }
        }
        let mut files = Vec::new();
        walk(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("templates"),
            &mut files,
        );
        assert!(!files.is_empty());
        let lua = mlua::Lua::new();
        for f in files {
            let src = std::fs::read_to_string(&f).unwrap();
            let name = f.to_string_lossy().to_string();
            match f.extension().and_then(|e| e.to_str()) {
                Some("tyl") => {
                    let code = crate::runtime::prepare_source(&src, &name)
                        .unwrap_or_else(|e| panic!("{name}: {e:#}"));
                    lua.load(&code)
                        .into_function()
                        .unwrap_or_else(|e| panic!("{name}: {e}"));
                }
                Some("toml") => {
                    // `${VAR}` placeholders are valid inside TOML strings.
                    src.parse::<toml::Table>()
                        .unwrap_or_else(|e| panic!("{name}: {e}"));
                }
                Some("html") => {
                    crate::template::compile_template(&src)
                        .unwrap_or_else(|e| panic!("{name}: {e:#}"));
                }
                _ => {}
            }
        }
    }
}
