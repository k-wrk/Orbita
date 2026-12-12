use super::*;

pub(super) fn load_default_disks(ctx: &RuntimeContext) -> (String, HashMap<String, DiskConfig>) {
    let mut disks = HashMap::new();
    let mut default_disk = std::env::var("FILESYSTEM_DISK").unwrap_or_else(|_| "local".into());

    // 1. Ler config.toml se existir
    let cfg_path = ctx.project_dir.join("config.toml");
    if let Ok(raw) = std::fs::read_to_string(&cfg_path)
        && let Ok(val) = toml::from_str::<toml::Value>(&raw)
        && let Some(st) = val.get("storage").and_then(|v| v.as_table())
    {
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
        .unwrap_or_else(|_| ctx.project_dir.join("storage/uploads"));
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
