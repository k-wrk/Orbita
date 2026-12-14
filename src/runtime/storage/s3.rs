use super::*;

pub(crate) fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    hex::encode(h.finalize())
}

pub(crate) fn utc_amz_timestamps() -> (String, String) {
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

pub(super) fn s3_host_and_url(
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
        let ep_lower = ep_trim.to_ascii_lowercase();
        if ep_lower.starts_with("http://") {
            return Err(mlua::Error::RuntimeError(format!(
                "ob:storage: a custom S3 endpoint must use https:// (got '{ep_trim}')"
            )));
        }
        let scheme = "https";
        let host_only = if ep_lower.starts_with("https://") {
            &ep_trim[8..]
        } else {
            ep_trim
        };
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
pub(super) fn sanitize_s3_key(key: &str) -> LuaResult<String> {
    let clean = key.trim_start_matches('/');
    if clean.split('/').any(|segment| segment == "..") {
        return Err(mlua::Error::RuntimeError(
            "ob:storage: invalid path traversal in the object key".into(),
        ));
    }
    Ok(clean.to_string())
}

pub(super) fn sigv4_signing_key(secret: &str, date_stamp: &str, region: &str) -> Vec<u8> {
    let k_date = hmac_sha256(format!("AWS4{secret}").as_bytes(), date_stamp.as_bytes());
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, b"s3");
    hmac_sha256(&k_service, b"aws4_request")
}

pub(super) fn s3_signed_headers(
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

pub(super) fn url_encode_component(s: &str) -> String {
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
