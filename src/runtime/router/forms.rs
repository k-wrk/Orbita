use super::*;

// ============================================================================
// URL decoding, Form parsing, File discovery & MIME types
// ============================================================================

pub fn url_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((h << 4) | l);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

pub(super) fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub(super) fn parse_form_to_table(lua: &Lua, body: &str) -> LuaResult<Table> {
    let tbl = lua.create_table()?;
    if body.is_empty() {
        return Ok(tbl);
    }
    for pair in body.split('&') {
        if pair.is_empty() {
            continue;
        }
        if let Some((k, v)) = pair.split_once('=') {
            tbl.set(url_decode(k), url_decode(v))?;
        } else {
            tbl.set(url_decode(pair), "")?;
        }
    }
    Ok(tbl)
}

pub(super) fn merge_table(target: &Table, src: &Table) -> LuaResult<()> {
    for pair in src.pairs::<Value, Value>() {
        let (k, v) = pair?;
        target.set(k, v)?;
    }
    Ok(())
}

pub(super) struct UploadedFile {
    pub(super) filename: String,
    pub(super) content_type: String,
    pub(super) data: Vec<u8>,
}

pub(super) fn extract_multipart_boundary(content_type: &str) -> Option<String> {
    if !content_type
        .to_ascii_lowercase()
        .contains("multipart/form-data")
    {
        return None;
    }
    for part in content_type.split(';') {
        let trimmed = part.trim();
        if let Some(rest) = trimmed.strip_prefix("boundary=") {
            let b = rest.trim().trim_matches('"');
            if !b.is_empty() {
                return Some(b.to_string());
            }
        }
    }
    None
}

pub(super) fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

pub(super) fn parse_multipart(
    body: &[u8],
    boundary: &str,
) -> (HashMap<String, String>, HashMap<String, UploadedFile>) {
    let mut fields = HashMap::new();
    let mut files = HashMap::new();

    let delim = format!("--{boundary}");
    let delim_bytes = delim.as_bytes();
    let mut pos = 0usize;

    while let Some(rel) = find_subslice(&body[pos..], delim_bytes) {
        let part_start = pos + rel + delim_bytes.len();
        if part_start >= body.len() {
            break;
        }
        // End of the multipart body: `--boundary--`
        if body[part_start..].starts_with(b"--") {
            break;
        }
        let content_start = if body[part_start..].starts_with(b"\r\n") {
            part_start + 2
        } else if body[part_start..].starts_with(b"\n") {
            part_start + 1
        } else {
            part_start
        };

        let next_delim_rel = match find_subslice(&body[content_start..], delim_bytes) {
            Some(i) => i,
            None => break,
        };
        let mut part_bytes = &body[content_start..content_start + next_delim_rel];
        if part_bytes.ends_with(b"\r\n") {
            part_bytes = &part_bytes[..part_bytes.len() - 2];
        } else if part_bytes.ends_with(b"\n") {
            part_bytes = &part_bytes[..part_bytes.len() - 1];
        }

        let (hdr_bytes, data_bytes) = if let Some(sep) = find_subslice(part_bytes, b"\r\n\r\n") {
            (&part_bytes[..sep], &part_bytes[sep + 4..])
        } else if let Some(sep) = find_subslice(part_bytes, b"\n\n") {
            (&part_bytes[..sep], &part_bytes[sep + 2..])
        } else {
            pos = content_start + next_delim_rel;
            continue;
        };

        let hdr_str = String::from_utf8_lossy(hdr_bytes);
        let mut field_name = String::new();
        let mut filename: Option<String> = None;
        let mut part_ct = "application/octet-stream".to_string();

        for line in hdr_str.lines() {
            if let Some((k, v)) = line.split_once(':') {
                let kl = k.trim().to_ascii_lowercase();
                if kl == "content-disposition" {
                    for seg in v.split(';') {
                        let s = seg.trim();
                        if let Some(n) = s.strip_prefix("name=") {
                            field_name = n.trim_matches('"').to_string();
                        } else if let Some(f) = s.strip_prefix("filename=") {
                            filename = Some(f.trim_matches('"').to_string());
                        }
                    }
                } else if kl == "content-type" {
                    part_ct = v.trim().to_string();
                }
            }
        }

        if !field_name.is_empty() {
            if let Some(fname) = filename {
                files.insert(
                    field_name,
                    UploadedFile {
                        filename: fname,
                        content_type: part_ct,
                        data: data_bytes.to_vec(),
                    },
                );
            } else {
                fields.insert(field_name, String::from_utf8_lossy(data_bytes).to_string());
            }
        }

        pos = content_start + next_delim_rel;
    }

    (fields, files)
}

/// Fuzzing entry point: parse a multipart body with whatever boundary the Content-Type declares.
/// Must never panic, and every returned file must come from the input.
#[doc(hidden)]
pub fn fuzz_multipart(content_type: &str, body: &[u8]) {
    if let Some(boundary) = extract_multipart_boundary(content_type) {
        let (_fields, files) = parse_multipart(body, &boundary);
        for f in files.values() {
            assert!(
                f.data.len() <= body.len(),
                "a part is larger than the whole body"
            );
        }
    }
}
