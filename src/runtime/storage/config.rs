use super::*;

pub(super) fn load_default_disks(ctx: &RuntimeContext) -> (String, HashMap<String, DiskConfig>) {
    let mut disks = HashMap::new();
    let mut default_disk = std::env::var("FILESYSTEM_DISK").unwrap_or_else(|_| "local".into());

    // 1. The merged configuration (config.toml, the active profile and config.local.toml), so that a
    // `[storage]` section in `config.test.toml` reaches the disks as well.
    let val = crate::config::AppConfig::load_merged_toml(&ctx.project_dir);
    let top_root = val
        .get("storage")
        .and_then(|s| s.get("root"))
        .and_then(|r| r.as_str())
        .map(|r| ctx.project_dir.join(r));
    if let Some(st) = val.get("storage").and_then(|v| v.as_table()) {
        if let Some(d) = st.get("default").and_then(|v| v.as_str())
            && std::env::var("FILESYSTEM_DISK").is_err()
        {
            default_disk = d.to_string();
        }
        if let Some(dmap) = st.get("disks").and_then(|v| v.as_table()) {
            for (name, cfg) in dmap {
                let Some(tbl) = cfg.as_table() else { continue };
                let driver = tbl
                    .get("driver")
                    .and_then(|v| v.as_str())
                    .unwrap_or("local");
                match driver {
                    "s3" => {
                        disks.insert(
                            name.clone(),
                            DiskConfig::S3 {
                                bucket: tbl
                                    .get("bucket")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .into(),
                                region: tbl
                                    .get("region")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("us-east-1")
                                    .into(),
                                endpoint: tbl
                                    .get("endpoint")
                                    .and_then(|v| v.as_str())
                                    .map(|s| s.to_string()),
                                access_key: tbl
                                    .get("access_key")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .into(),
                                secret_key: tbl
                                    .get("secret_key")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .into(),
                                force_path_style: tbl
                                    .get("force_path_style")
                                    .and_then(|v| v.as_bool())
                                    .unwrap_or(false),
                            },
                        );
                    }
                    _ => {
                        let root = tbl
                            .get("root")
                            .and_then(|v| v.as_str())
                            .map(|r| ctx.project_dir.join(r))
                            .unwrap_or_else(|| ctx.project_dir.join("storage/uploads"));
                        disks.insert(name.clone(), DiskConfig::Local { root });
                    }
                }
            }
        }
    }

    // 2. Defaults & env overrides
    let local_root = std::env::var("STORAGE_ROOT")
        .map(PathBuf::from)
        .ok()
        .or(top_root)
        .unwrap_or_else(|| ctx.project_dir.join("storage/uploads"));
    disks
        .entry("local".into())
        .or_insert(DiskConfig::Local { root: local_root });

    if let Ok(bucket) = std::env::var("S3_BUCKET")
        && !bucket.is_empty()
    {
        disks.insert(
            "s3".into(),
            DiskConfig::S3 {
                bucket,
                region: std::env::var("S3_REGION").unwrap_or_else(|_| "us-east-1".into()),
                endpoint: std::env::var("S3_ENDPOINT").ok().filter(|s| !s.is_empty()),
                access_key: std::env::var("S3_ACCESS_KEY_ID").unwrap_or_default(),
                secret_key: std::env::var("S3_SECRET_ACCESS_KEY").unwrap_or_default(),
                force_path_style: std::env::var("S3_FORCE_PATH_STYLE")
                    .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                    .unwrap_or(false),
            },
        );
    }

    (default_disk, disks)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `[storage] root` of the active configuration is where the default disk writes, so a test profile can keep
    /// uploads out of the development folder.
    #[test]
    fn the_storage_root_of_the_configuration_is_the_default_disk() {
        let dir = std::env::temp_dir().join(format!("ob-storage-root-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("config.toml"),
            "[storage]\nroot = \"storage/elsewhere\"\n",
        )
        .unwrap();
        let ctx = RuntimeContext {
            project_dir: dir.clone(),
            permissions: std::sync::Arc::new(crate::runtime::Permissions::allow_all()),
            embedded_files: None,
            script_args: std::sync::Arc::new(Vec::new()),
        };
        let (_, disks) = load_default_disks(&ctx);
        std::fs::remove_dir_all(&dir).ok();
        match disks.get("local") {
            Some(DiskConfig::Local { root }) => {
                assert!(root.ends_with("storage/elsewhere"), "{root:?}")
            }
            _ => panic!("no local disk"),
        }
    }
}
