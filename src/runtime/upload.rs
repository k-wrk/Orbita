//! Upload checks that look at the bytes, not at what the client says.
//!
//! A browser sends a file name and a content type; both are the client's claim. [`sniff`] reads the
//! first bytes and names the type from the content, so a script renamed `photo.png` is refused.

/// The type a file's own bytes show. Text that is valid UTF-8 is `text/plain`; anything unknown is
/// `application/octet-stream`.
pub fn sniff(b: &[u8]) -> &'static str {
    let starts = |m: &[u8]| b.starts_with(m);
    if starts(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if starts(b"\xff\xd8\xff") {
        "image/jpeg"
    } else if starts(b"GIF87a") || starts(b"GIF89a") {
        "image/gif"
    } else if b.len() >= 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        "image/webp"
    } else if starts(b"%PDF-") {
        "application/pdf"
    } else if starts(b"PK\x03\x04") {
        "application/zip"
    } else if starts(b"\x7fELF")
        || starts(b"MZ")
        || starts(b"\xcf\xfa\xed\xfe")
        || starts(b"\xce\xfa\xed\xfe")
        || starts(b"\xfe\xed\xfa\xce")
        || starts(b"\xfe\xed\xfa\xcf")
        || starts(b"\xca\xfe\xba\xbe")
        || starts(b"#!")
    {
        "application/x-executable"
    } else if looks_like_text(b) {
        let head = String::from_utf8_lossy(&b[..b.len().min(512)]);
        let t = head
            .trim_start_matches('\u{feff}')
            .trim_start()
            .to_ascii_lowercase();
        if t.starts_with("<svg") || (t.starts_with("<?xml") && t.contains("<svg")) {
            "image/svg+xml"
        } else if t.starts_with("<!doctype html") || t.starts_with("<html") {
            "text/html"
        } else {
            "text/plain"
        }
    } else {
        "application/octet-stream"
    }
}

fn looks_like_text(b: &[u8]) -> bool {
    let head = &b[..b.len().min(8192)];
    !head.contains(&0)
        && match std::str::from_utf8(head) {
            Ok(_) => true,
            // A multi-byte character cut by the 8 KiB window is still text.
            Err(e) => e.error_len().is_none() && e.valid_up_to() + 3 >= head.len(),
        }
}

/// Raster image types a browser can show with no script in them. SVG is not one of them.
pub fn is_raster(mime: &str) -> bool {
    matches!(
        mime,
        "image/png" | "image/jpeg" | "image/gif" | "image/webp"
    )
}

/// A size such as `2mb`, `500kb`, `1gb` or a plain number of bytes.
pub fn parse_size(text: &str) -> Option<u64> {
    let t = text.trim().to_ascii_lowercase();
    let split = t
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(t.len());
    let (num, unit) = t.split_at(split);
    let n: f64 = num.parse().ok()?;
    let mult = match unit.trim() {
        "" | "b" => 1.0,
        "kb" | "k" => 1024.0,
        "mb" | "m" => 1024.0 * 1024.0,
        "gb" | "g" => 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((n * mult) as u64)
}

/// Why an upload was refused: the HTTP status, a stable code and a sentence.
pub struct Refusal {
    pub status: u16,
    pub code: &'static str,
    pub detail: String,
}

/// Checks an upload against `max_size` (bytes) and `types`. A type is exact (`image/png`) or a
/// family (`image/*`, which means the raster types only, never SVG). A type of `text/csv` or
/// `application/json` is met by text content.
pub fn check(
    data: &[u8],
    max_size: Option<u64>,
    types: &[String],
) -> Result<&'static str, Refusal> {
    if let Some(max) = max_size
        && data.len() as u64 > max
    {
        return Err(Refusal {
            status: 413,
            code: "upload_too_large",
            detail: format!("The file is larger than {} bytes.", max),
        });
    }
    let seen = sniff(data);
    if types.is_empty() {
        return Ok(seen);
    }
    let allowed = types.iter().any(|t| {
        let t = t.trim().to_ascii_lowercase();
        if t == seen {
            return true;
        }
        if t == "image/*" {
            return is_raster(seen);
        }
        if let Some(family) = t.strip_suffix("/*") {
            return seen.starts_with(&format!("{family}/")) && seen != "image/svg+xml";
        }
        seen == "text/plain"
            && matches!(
                t.as_str(),
                "text/csv" | "application/json" | "text/markdown"
            )
    });
    if allowed {
        Ok(seen)
    } else {
        Err(Refusal {
            status: 415,
            code: "upload_type_not_allowed",
            detail: format!("The file content is {seen}, which is not accepted here."),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    #[test]
    fn the_type_comes_from_the_content() {
        assert_eq!(sniff(PNG), "image/png");
        assert_eq!(sniff(b"\xff\xd8\xff\xe0abc"), "image/jpeg");
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), "image/webp");
        assert_eq!(sniff(b"%PDF-1.7"), "application/pdf");
        assert_eq!(sniff(b"a,b\n1,2\n"), "text/plain");
        assert_eq!(
            sniff(b"<?xml version=\"1.0\"?><svg xmlns=\"x\"/>"),
            "image/svg+xml"
        );
        assert_eq!(sniff(b"\x7fELF\x02\x01"), "application/x-executable");
        assert_eq!(sniff(b"#!/bin/sh\nrm -rf /"), "application/x-executable");
        assert_eq!(sniff(b"\x00\x01\x02\x03"), "application/octet-stream");
    }

    #[test]
    fn sizes_parse() {
        assert_eq!(parse_size("2mb"), Some(2 * 1024 * 1024));
        assert_eq!(parse_size("500KB"), Some(500 * 1024));
        assert_eq!(parse_size("1024"), Some(1024));
        assert_eq!(parse_size("1.5kb"), Some(1536));
        assert_eq!(parse_size("lots"), None);
    }

    #[test]
    fn too_large_wrong_type_svg_and_renamed_executable_are_refused() {
        let img = vec!["image/*".to_string()];
        assert!(check(PNG, Some(1024), &img).is_ok());
        assert_eq!(check(PNG, Some(4), &img).err().unwrap().status, 413);
        assert_eq!(check(b"%PDF-1.7", None, &img).err().unwrap().status, 415);
        let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>1</script></svg>";
        assert_eq!(
            check(svg, None, &img).err().unwrap().code,
            "upload_type_not_allowed"
        );
        assert!(check(svg, None, &["image/svg+xml".to_string()]).is_ok());
        // A script named photo.png is still a script: only the bytes count.
        assert_eq!(check(b"#!/bin/sh\n", None, &img).err().unwrap().status, 415);
        assert_eq!(check(b"MZ\x90\0", None, &img).err().unwrap().status, 415);
    }

    #[test]
    fn csv_is_text() {
        assert!(check(b"a,b\n1,2", None, &["text/csv".to_string()]).is_ok());
        assert!(check(PNG, None, &["text/csv".to_string()]).is_err());
    }
}
