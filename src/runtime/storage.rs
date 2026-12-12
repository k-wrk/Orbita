use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use mlua::{Lua, Result as LuaResult, Table, UserData, UserDataMethods, Value};
use sha2::{Digest, Sha256};

use crate::runtime::context::{hmac_sha256, parse_duration_secs};
use crate::runtime::stdlib::RuntimeContext;

#[derive(Clone, Debug)]
enum DiskConfig {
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
struct MemoryObject {
    bytes: Vec<u8>,
    _content_type: String,
}

static FAKE_STORAGE: OnceLock<Mutex<Option<HashMap<String, HashMap<String, MemoryObject>>>>> =
    OnceLock::new();

fn fake_storage_store() -> &'static Mutex<Option<HashMap<String, HashMap<String, MemoryObject>>>> {
    FAKE_STORAGE.get_or_init(|| Mutex::new(None))
}

fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    hex::encode(h.finalize())
}

fn safe_join(root: &Path, key: &str) -> Result<PathBuf, String> {
    let clean = key.trim_start_matches('/');
    let rel = Path::new(clean);
    let mut out = root.to_path_buf();
    for comp in rel.components() {
        match comp {
            Component::Normal(p) => out.push(p),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("ob:storage invalid path traversal in '{key}'"));
            }
        }
    }
    // L-09: a symlink planted inside the root must not lead outside it. Resolve the
    // deepest existing ancestor and require it to stay under the canonical root.
    if let Ok(canon_root) = root.canonicalize() {
        let mut probe = out.as_path();
        loop {
            if let Ok(real) = probe.canonicalize() {
                if !real.starts_with(&canon_root) {
                    return Err(format!("ob:storage path '{key}' escapes the storage root"));
                }
                break;
            }
            match probe.parent() {
                Some(p) => probe = p,
                None => break,
            }
        }
    }
    Ok(out)
}

fn utc_amz_timestamps() -> (String, String) {
    // Pure-Rust UTC date formatting (Howard Hinnant civil_from_days algorithm)
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86400) as i64;
    let rem = secs % 86400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;

    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };

    let date_stamp = format!("{year:04}{m:02}{d:02}");
    let amz_date = format!("{date_stamp}T{hour:02}{min:02}{sec:02}Z");
    (amz_date, date_stamp)
}

fn s3_host_and_url(
    bucket: &str,
    region: &str,
    endpoint: Option<&str>,
    force_path_style: bool,
    key: &str,
) -> LuaResult<(String, String, String)> {
    let clean_key = sanitize_s3_key(key)?;
    if let Some(ep) = endpoint {
        let ep_trim = ep.trim_end_matches('/');
        // A custom endpoint over plain HTTP would put the SigV4 signature —
        // derived from the secret key — on the wire in cleartext.
        if ep_trim.starts_with("http://") {
            return Err(mlua::Error::RuntimeError(format!(
                "ob:storage: a custom S3 endpoint must use https:// (got '{ep_trim}')"
            )));
        }
        let scheme = "https";
        let host_only = ep_trim
            .trim_start_matches("https://")
            .trim_start_matches("http://");
        if force_path_style {
            let uri = format!("/{bucket}/{clean_key}");
            let full = format!("{scheme}://{host_only}{uri}");
            Ok((host_only.to_string(), uri, full))
        } else {
            let host = format!("{bucket}.{host_only}");
            let uri = format!("/{clean_key}");
            let full = format!("{scheme}://{host}{uri}");
            Ok((host, uri, full))
        }
    } else {
        let host = format!("{bucket}.s3.{region}.amazonaws.com");
        let uri = format!("/{clean_key}");
        let full = format!("https://{host}{uri}");
        Ok((host, uri, full))
    }
}

/// Sanitises an S3 object key.
///
/// The local disk rejects `..` segments; the S3 driver must do the same, or
/// `disk:put("../../evil")` builds a URI that normalises to `/evil` and
/// escapes the bucket prefix on S3-compatible servers.
fn sanitize_s3_key(key: &str) -> LuaResult<String> {
    let clean = key.trim_start_matches('/');
    if clean.split('/').any(|segment| segment == "..") {
        return Err(mlua::Error::RuntimeError(
            "ob:storage: invalid path traversal in the object key".into(),
        ));
    }
    Ok(clean.to_string())
}

fn sigv4_signing_key(secret: &str, date_stamp: &str, region: &str) -> Vec<u8> {
    let k_date = hmac_sha256(format!("AWS4{secret}").as_bytes(), date_stamp.as_bytes());
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, b"s3");
    hmac_sha256(&k_service, b"aws4_request")
}

fn s3_signed_headers(
    method: &str,
    host: &str,
    canonical_uri: &str,
    region: &str,
    access_key: &str,
    secret_key: &str,
    payload: &[u8],
) -> Vec<(String, String)> {
    let (amz_date, date_stamp) = utc_amz_timestamps();
    let payload_hash = sha256_hex(payload);
    let canonical_headers =
        format!("host:{host}\nx-amz-content-sha256:{payload_hash}\nx-amz-date:{amz_date}\n");
    let signed_headers = "host;x-amz-content-sha256;x-amz-date";
    let canonical_request = format!(
        "{method}\n{canonical_uri}\n\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
    );
    let scope = format!("{date_stamp}/{region}/s3/aws4_request");
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
        sha256_hex(canonical_request.as_bytes())
    );
    let signing_key = sigv4_signing_key(secret_key, &date_stamp, region);
    let signature = hex::encode(hmac_sha256(&signing_key, string_to_sign.as_bytes()));
    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential={access_key}/{scope}, SignedHeaders={signed_headers}, Signature={signature}"
    );

    vec![
        ("x-amz-date".into(), amz_date),
        ("x-amz-content-sha256".into(), payload_hash),
        ("Authorization".into(), authorization),
    ]
}

fn url_encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn s3_presigned_url(
    method: &str,
    bucket: &str,
    region: &str,
    endpoint: Option<&str>,
    force_path_style: bool,
    access_key: &str,
    secret_key: &str,
    key: &str,
    expires_secs: u64,
) -> LuaResult<String> {
    let (host, canonical_uri, base_url) =
        s3_host_and_url(bucket, region, endpoint, force_path_style, key)?;
    let (amz_date, date_stamp) = utc_amz_timestamps();
    let scope = format!("{date_stamp}/{region}/s3/aws4_request");
    let credential = url_encode_component(&format!("{access_key}/{scope}"));

    let canonical_qs = format!(
        "X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential={credential}&X-Amz-Date={amz_date}&X-Amz-Expires={expires_secs}&X-Amz-SignedHeaders=host"
    );
    let canonical_request =
        format!("{method}\n{canonical_uri}\n{canonical_qs}\nhost:{host}\n\nhost\nUNSIGNED-PAYLOAD");
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
        sha256_hex(canonical_request.as_bytes())
    );
    let signing_key = sigv4_signing_key(secret_key, &date_stamp, region);
    let signature = hex::encode(hmac_sha256(&signing_key, string_to_sign.as_bytes()));
    Ok(format!(
        "{base_url}?{canonical_qs}&X-Amz-Signature={signature}"
    ))
}

struct StorageDisk {
    name: String,
    config: DiskConfig,
    ctx: RuntimeContext,
    http: reqwest::Client,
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
                if let Ok(mut guard) = fake_storage_store().lock() {
                    if let Some(disks) = guard.as_mut() {
                        disks.entry(this.name.clone()).or_default().insert(
                            key,
                            MemoryObject {
                                bytes,
                                _content_type: content_type,
                            },
                        );
                        return Ok(true);
                    }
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
            if let Ok(guard) = fake_storage_store().lock() {
                if let Some(disks) = guard.as_ref() {
                    return match disks.get(&this.name).and_then(|d| d.get(&key)) {
                        Some(obj) => Ok(Value::String(lua.create_string(&obj.bytes)?)),
                        None => Ok(Value::Nil),
                    };
                }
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
            if let Ok(guard) = fake_storage_store().lock() {
                if let Some(disks) = guard.as_ref() {
                    return Ok(disks.get(&this.name).is_some_and(|d| d.contains_key(&key)));
                }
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
            if let Ok(mut guard) = fake_storage_store().lock() {
                if let Some(disks) = guard.as_mut() {
                    let removed = disks
                        .get_mut(&this.name)
                        .and_then(|d| d.remove(&key))
                        .is_some();
                    return Ok(removed);
                }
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
            if let Ok(guard) = fake_storage_store().lock() {
                if let Some(disks) = guard.as_ref() {
                    if let Some(d) = disks.get(&this.name) {
                        let mut keys: Vec<&String> =
                            d.keys().filter(|k| k.starts_with(&pfx)).collect();
                        keys.sort();
                        for (i, k) in keys.into_iter().enumerate() {
                            out.set(i + 1, k.as_str())?;
                        }
                    }
                    return Ok(out);
                }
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

fn load_default_disks(ctx: &RuntimeContext) -> (String, HashMap<String, DiskConfig>) {
    let mut disks = HashMap::new();
    let mut default_disk = std::env::var("FILESYSTEM_DISK").unwrap_or_else(|_| "local".into());

    // 1. Ler config.toml se existir
    let cfg_path = ctx.project_dir.join("config.toml");
    if let Ok(raw) = std::fs::read_to_string(&cfg_path) {
        if let Ok(val) = toml::from_str::<toml::Value>(&raw) {
            if let Some(st) = val.get("storage").and_then(|v| v.as_table()) {
                if let Some(d) = st.get("default").and_then(|v| v.as_str()) {
                    if std::env::var("FILESYSTEM_DISK").is_err() {
                        default_disk = d.to_string();
                    }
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
        }
    }

    // 2. Defaults & env overrides
    let local_root = std::env::var("STORAGE_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| ctx.project_dir.join("storage/uploads"));
    disks
        .entry("local".into())
        .or_insert(DiskConfig::Local { root: local_root });

    if let Ok(bucket) = std::env::var("S3_BUCKET") {
        if !bucket.is_empty() {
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
    }

    (default_disk, disks)
}

pub fn build_storage_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let (def_name, initial_disks) = load_default_disks(&ctx);
    let default_disk = Arc::new(RwLock::new(def_name));
    let disks = Arc::new(RwLock::new(initial_disks));
    let http = reqwest::Client::new();

    let t = lua.create_table()?;

    // storage.configure(tbl)
    {
        let default_disk = default_disk.clone();
        let disks = disks.clone();
        let project_dir = ctx.project_dir.clone();
        t.set(
            "configure",
            lua.create_function(move |_, cfg: Table| {
                if let Ok(def) = cfg.get::<String>("default") {
                    *default_disk.write().unwrap() = def;
                }
                if let Ok(dmap) = cfg.get::<Table>("disks") {
                    let mut guard = disks.write().unwrap();
                    for pair in dmap.pairs::<String, Table>() {
                        let (name, dt) = pair?;
                        let driver = dt
                            .get::<String>("driver")
                            .unwrap_or_else(|_| "local".into());
                        let conf = match driver.as_str() {
                            "s3" => DiskConfig::S3 {
                                bucket: dt.get::<String>("bucket").unwrap_or_default(),
                                region: dt
                                    .get::<String>("region")
                                    .unwrap_or_else(|_| "us-east-1".into()),
                                endpoint: dt.get::<String>("endpoint").ok(),
                                access_key: dt.get::<String>("access_key").unwrap_or_default(),
                                secret_key: dt.get::<String>("secret_key").unwrap_or_default(),
                                force_path_style: dt
                                    .get::<bool>("force_path_style")
                                    .unwrap_or(false),
                            },
                            "memory" => DiskConfig::Memory,
                            _ => {
                                let root = dt
                                    .get::<String>("root")
                                    .map(|r| {
                                        let p = PathBuf::from(&r);
                                        if p.is_absolute() {
                                            p
                                        } else {
                                            project_dir.join(p)
                                        }
                                    })
                                    .unwrap_or_else(|_| project_dir.join("storage/uploads"));
                                DiskConfig::Local { root }
                            }
                        };
                        guard.insert(name, conf);
                    }
                }
                Ok(true)
            })?,
        )?;
    }

    // storage.disk(name?) -> StorageDisk
    {
        let default_disk = default_disk.clone();
        let disks = disks.clone();
        let ctx_c = ctx.clone();
        let http_c = http.clone();
        t.set(
            "disk",
            lua.create_function(move |lua, name: Option<String>| {
                let target = name.unwrap_or_else(|| default_disk.read().unwrap().clone());
                let conf = disks.read().unwrap().get(&target).cloned().ok_or_else(|| {
                    mlua::Error::RuntimeError(format!("ob:storage unknown disk '{target}'"))
                })?;
                lua.create_userdata(StorageDisk {
                    name: target,
                    config: conf,
                    ctx: ctx_c.clone(),
                    http: http_c.clone(),
                })
            })?,
        )?;
    }

    // storage.fake() / storage.restore()
    t.set(
        "fake",
        lua.create_function(|_, ()| {
            let mut g = fake_storage_store().lock().unwrap();
            *g = Some(HashMap::new());
            Ok(true)
        })?,
    )?;

    t.set(
        "restore",
        lua.create_function(|_, ()| {
            let mut g = fake_storage_store().lock().unwrap();
            *g = None;
            Ok(true)
        })?,
    )?;

    Ok(t)
}

#[cfg(test)]
mod safe_join_tests {
    use super::safe_join;

    #[test]
    fn rejects_parent_dir_and_symlink_escape() {
        let base = std::env::temp_dir().join(format!("ob-sj-{}", std::process::id()));
        let root = base.join("root");
        let outside = base.join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        assert!(safe_join(&root, "../x").is_err());
        assert!(safe_join(&root, "a/b.txt").is_ok());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
            assert!(safe_join(&root, "link/secret.txt").is_err());
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}
