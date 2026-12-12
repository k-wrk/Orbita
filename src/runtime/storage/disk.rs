use super::*;

#[derive(Clone, Debug)]
pub(super) enum DiskConfig {
    Local {
        root: PathBuf,
    },
    S3 {
        bucket: String,
        region: String,
        endpoint: Option<String>,
        access_key: String,
        secret_key: String,
        force_path_style: bool,
    },
    Memory,
}

#[derive(Clone, Debug)]
pub(super) struct MemoryObject {
    pub(super) bytes: Vec<u8>,
    pub(super) _content_type: String,
}

pub(super) static FAKE_STORAGE: OnceLock<
    Mutex<Option<HashMap<String, HashMap<String, MemoryObject>>>>,
> = OnceLock::new();

pub(super) fn fake_storage_store()
-> &'static Mutex<Option<HashMap<String, HashMap<String, MemoryObject>>>> {
    FAKE_STORAGE.get_or_init(|| Mutex::new(None))
}

pub(super) struct StorageDisk {
    pub(super) name: String,
    pub(super) config: DiskConfig,
    pub(super) ctx: RuntimeContext,
    pub(super) http: reqwest::Client,
}

impl UserData for StorageDisk {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        // disk:put(key, content, opts?) -> true
        methods.add_async_method(
            "put",
            |_, this, (key, content, opts): (String, mlua::String, Option<Table>)| async move {
                let bytes = content.as_bytes().to_vec();
                let content_type = opts
                    .as_ref()
                    .and_then(|o| o.get::<String>("content_type").ok())
                    .unwrap_or_else(|| "application/octet-stream".into());

                // Fake mode override
                if let Ok(mut guard) = fake_storage_store().lock()
                    && let Some(disks) = guard.as_mut()
                {
                    disks.entry(this.name.clone()).or_default().insert(
                        key,
                        MemoryObject {
                            bytes,
                            _content_type: content_type,
                        },
                    );
                    return Ok(true);
                }

                match &this.config {
                    DiskConfig::Memory => {
                        let mut guard = fake_storage_store().lock().unwrap();
                        let disks = guard.get_or_insert_with(HashMap::new);
                        disks.entry(this.name.clone()).or_default().insert(
                            key,
                            MemoryObject {
                                bytes,
                                _content_type: content_type,
                            },
                        );
                        Ok(true)
                    }
                    DiskConfig::Local { root } => {
                        let target = safe_join(root, &key).map_err(mlua::Error::RuntimeError)?;
                        this.ctx
                            .permissions
                            .check_write(&target)
                            .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                        if let Some(parent) = target.parent() {
                            let _ = tokio::fs::create_dir_all(parent).await;
                        }
                        tokio::fs::write(&target, &bytes).await.map_err(|e| {
                            mlua::Error::RuntimeError(format!("storage.put('{key}'): {e}"))
                        })?;
                        Ok(true)
                    }
                    DiskConfig::S3 {
                        bucket,
                        region,
                        endpoint,
                        access_key,
                        secret_key,
                        force_path_style,
                    } => {
                        let (host, uri, url) = s3_host_and_url(
                            bucket,
                            region,
                            endpoint.as_deref(),
                            *force_path_style,
                            &key,
                        )?;
                        this.ctx
                            .permissions
                            .check_net(&host)
                            .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                        let hdrs = s3_signed_headers(
                            "PUT", &host, &uri, region, access_key, secret_key, &bytes,
                        );
                        let mut req = this
                            .http
                            .put(&url)
                            .header("Content-Type", content_type)
                            .body(bytes);
                        for (k, v) in hdrs {
                            req = req.header(k, v);
                        }
                        let resp = req.send().await.map_err(|e| {
                            mlua::Error::RuntimeError(format!("storage s3 put: {e}"))
                        })?;
                        if !resp.status().is_success() {
                            let status = resp.status();
                            let body = resp.text().await.unwrap_or_default();
                            return Err(mlua::Error::RuntimeError(format!(
                                "storage s3 put failed ({status}): {body}"
                            )));
                        }
                        Ok(true)
                    }
                }
            },
        );

        // disk:get(key) -> string | nil
        methods.add_async_method("get", |lua, this, key: String| async move {
            if let Ok(guard) = fake_storage_store().lock()
                && let Some(disks) = guard.as_ref()
            {
                return match disks.get(&this.name).and_then(|d| d.get(&key)) {
                    Some(obj) => Ok(Value::String(lua.create_string(&obj.bytes)?)),
                    None => Ok(Value::Nil),
                };
            }

            match &this.config {
                DiskConfig::Memory => Ok(Value::Nil),
                DiskConfig::Local { root } => {
                    let target = safe_join(root, &key).map_err(mlua::Error::RuntimeError)?;
                    this.ctx
                        .permissions
                        .check_read(&target)
                        .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                    match tokio::fs::read(&target).await {
                        Ok(bytes) => Ok(Value::String(lua.create_string(&bytes)?)),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Value::Nil),
                        Err(e) => Err(mlua::Error::RuntimeError(format!(
                            "storage.get('{key}'): {e}"
                        ))),
                    }
                }
                DiskConfig::S3 {
                    bucket,
                    region,
                    endpoint,
                    access_key,
                    secret_key,
                    force_path_style,
                } => {
                    let (host, uri, url) = s3_host_and_url(
                        bucket,
                        region,
                        endpoint.as_deref(),
                        *force_path_style,
                        &key,
                    )?;
                    this.ctx
                        .permissions
                        .check_net(&host)
                        .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                    let hdrs =
                        s3_signed_headers("GET", &host, &uri, region, access_key, secret_key, b"");
                    let mut req = this.http.get(&url);
                    for (k, v) in hdrs {
                        req = req.header(k, v);
                    }
                    let resp = req
                        .send()
                        .await
                        .map_err(|e| mlua::Error::RuntimeError(format!("storage s3 get: {e}")))?;
                    if resp.status().as_u16() == 404 {
                        return Ok(Value::Nil);
                    }
                    if !resp.status().is_success() {
                        return Err(mlua::Error::RuntimeError(format!(
                            "storage s3 get failed ({})",
                            resp.status()
                        )));
                    }
                    let bytes = resp
                        .bytes()
                        .await
                        .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                    Ok(Value::String(lua.create_string(bytes.as_ref())?))
                }
            }
        });

        // disk:exists(key) -> bool
        methods.add_async_method("exists", |_, this, key: String| async move {
            if let Ok(guard) = fake_storage_store().lock()
                && let Some(disks) = guard.as_ref()
            {
                return Ok(disks.get(&this.name).is_some_and(|d| d.contains_key(&key)));
            }
            match &this.config {
                DiskConfig::Memory => Ok(false),
                DiskConfig::Local { root } => {
                    let target = safe_join(root, &key).map_err(mlua::Error::RuntimeError)?;
                    this.ctx
                        .permissions
                        .check_read(&target)
                        .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                    Ok(tokio::fs::try_exists(&target).await.unwrap_or(false))
                }
                DiskConfig::S3 {
                    bucket,
                    region,
                    endpoint,
                    access_key,
                    secret_key,
                    force_path_style,
                } => {
                    let (host, uri, url) = s3_host_and_url(
                        bucket,
                        region,
                        endpoint.as_deref(),
                        *force_path_style,
                        &key,
                    )?;
                    this.ctx
                        .permissions
                        .check_net(&host)
                        .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                    let hdrs =
                        s3_signed_headers("HEAD", &host, &uri, region, access_key, secret_key, b"");
                    let mut req = this.http.head(&url);
                    for (k, v) in hdrs {
                        req = req.header(k, v);
                    }
                    let resp = req
                        .send()
                        .await
                        .map_err(|e| mlua::Error::RuntimeError(format!("storage s3 head: {e}")))?;
                    Ok(resp.status().is_success())
                }
            }
        });

        // disk:delete(key) -> bool
        methods.add_async_method("delete", |_, this, key: String| async move {
            if let Ok(mut guard) = fake_storage_store().lock()
                && let Some(disks) = guard.as_mut()
            {
                let removed = disks
                    .get_mut(&this.name)
                    .and_then(|d| d.remove(&key))
                    .is_some();
                return Ok(removed);
            }
            match &this.config {
                DiskConfig::Memory => Ok(false),
                DiskConfig::Local { root } => {
                    let target = safe_join(root, &key).map_err(mlua::Error::RuntimeError)?;
                    this.ctx
                        .permissions
                        .check_write(&target)
                        .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                    match tokio::fs::remove_file(&target).await {
                        Ok(()) => Ok(true),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
                        Err(e) => Err(mlua::Error::RuntimeError(format!(
                            "storage.delete('{key}'): {e}"
                        ))),
                    }
                }
                DiskConfig::S3 {
                    bucket,
                    region,
                    endpoint,
                    access_key,
                    secret_key,
                    force_path_style,
                } => {
                    let (host, uri, url) = s3_host_and_url(
                        bucket,
                        region,
                        endpoint.as_deref(),
                        *force_path_style,
                        &key,
                    )?;
                    this.ctx
                        .permissions
                        .check_net(&host)
                        .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                    let hdrs = s3_signed_headers(
                        "DELETE", &host, &uri, region, access_key, secret_key, b"",
                    );
                    let mut req = this.http.delete(&url);
                    for (k, v) in hdrs {
                        req = req.header(k, v);
                    }
                    let resp = req.send().await.map_err(|e| {
                        mlua::Error::RuntimeError(format!("storage s3 delete: {e}"))
                    })?;
                    Ok(resp.status().is_success() || resp.status().as_u16() == 404)
                }
            }
        });

        // disk:list(prefix?) -> table of keys
        methods.add_async_method("list", |lua, this, prefix: Option<String>| async move {
            let pfx = prefix.unwrap_or_default();
            let out = lua.create_table()?;
            if let Ok(guard) = fake_storage_store().lock()
                && let Some(disks) = guard.as_ref()
            {
                if let Some(d) = disks.get(&this.name) {
                    let mut keys: Vec<&String> = d.keys().filter(|k| k.starts_with(&pfx)).collect();
                    keys.sort();
                    for (i, k) in keys.into_iter().enumerate() {
                        out.set(i + 1, k.as_str())?;
                    }
                }
                return Ok(out);
            }
            if let DiskConfig::Local { root } = &this.config {
                let target = if pfx.is_empty() {
                    root.clone()
                } else {
                    safe_join(root, &pfx).map_err(mlua::Error::RuntimeError)?
                };
                this.ctx
                    .permissions
                    .check_read(&target)
                    .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                let mut idx = 1usize;
                if let Ok(mut rd) = tokio::fs::read_dir(&target).await {
                    while let Ok(Some(entry)) = rd.next_entry().await {
                        let name = entry.file_name().to_string_lossy().to_string();
                        let full = if pfx.is_empty() {
                            name
                        } else {
                            format!("{}/{}", pfx.trim_end_matches('/'), name)
                        };
                        out.set(idx, full)?;
                        idx += 1;
                    }
                }
            }
            Ok(out)
        });

        // disk:signed_url(key, opts?) -> string (S3 presigned URL)
        methods.add_method(
            "signed_url",
            |_, this, (key, opts): (String, Option<Table>)| {
                let expires_secs = opts
                    .as_ref()
                    .and_then(|o| match o.get::<Value>("expires_in").ok()? {
                        Value::String(s) => {
                            s.to_str().ok().and_then(|x| parse_duration_secs(&x).ok())
                        }
                        Value::Integer(n) if n > 0 => Some(n as u64),
                        _ => None,
                    })
                    .unwrap_or(900)
                    .min(604_800); // L-10: AWS SigV4 allows at most 7 days
                let method = opts
                    .as_ref()
                    .and_then(|o| o.get::<String>("method").ok())
                    .unwrap_or_else(|| "GET".into());

                match &this.config {
                    DiskConfig::S3 {
                        bucket,
                        region,
                        endpoint,
                        access_key,
                        secret_key,
                        force_path_style,
                    } => Ok(s3_presigned_url(
                        &method,
                        bucket,
                        region,
                        endpoint.as_deref(),
                        *force_path_style,
                        access_key,
                        secret_key,
                        &key,
                        expires_secs,
                    )),
                    _ => Err(mlua::Error::RuntimeError(
                        "disk:signed_url is only supported on S3-compatible disks".into(),
                    )),
                }
            },
        );
    }
}
