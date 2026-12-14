//! Reads the one binary out of a release archive: `.tar.gz` (Linux, macOS) or `.zip` (Windows).
//!
//! The zip reader is small on purpose: it finds the entry through the central directory and
//! handles the stored and deflate methods, which is what the release workflow produces. It is not
//! a general zip implementation.

use std::io::Read;

use anyhow::{Context, Result, bail};
use flate2::read::{DeflateDecoder, GzDecoder};

/// Largest binary accepted from an archive.
const MAX_BINARY: u64 = 512 * 1024 * 1024;

pub fn extract_tar_gz(bytes: &[u8], name: &str) -> Result<Vec<u8>> {
    let mut archive = tar::Archive::new(GzDecoder::new(bytes));
    for entry in archive
        .entries()
        .context("the archive is not a valid .tar.gz")?
    {
        let entry = entry?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry.path()?.into_owned();
        if path.file_name().is_some_and(|n| n == name) {
            let mut out = Vec::new();
            entry.take(MAX_BINARY + 1).read_to_end(&mut out)?;
            if out.len() as u64 > MAX_BINARY {
                bail!("'{name}' in the archive is larger than {MAX_BINARY} bytes");
            }
            return Ok(out);
        }
    }
    bail!("the archive has no '{name}'")
}

fn u16_at(b: &[u8], i: usize) -> Result<usize> {
    let s = b.get(i..i + 2).context("the zip file is truncated")?;
    Ok(u16::from_le_bytes([s[0], s[1]]) as usize)
}

fn u32_at(b: &[u8], i: usize) -> Result<usize> {
    let s = b.get(i..i + 4).context("the zip file is truncated")?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as usize)
}

pub fn extract_zip(bytes: &[u8], name: &str) -> Result<Vec<u8>> {
    // End of central directory record: the last 22 bytes, plus an optional comment.
    let eocd = (0..bytes.len().saturating_sub(21))
        .rev()
        .take(65_557)
        .find(|&i| bytes[i..i + 4] == [0x50, 0x4b, 0x05, 0x06])
        .context("the archive is not a valid .zip")?;
    let entries = u16_at(bytes, eocd + 10)?;
    let mut at = u32_at(bytes, eocd + 16)?;
    for _ in 0..entries {
        if bytes.get(at..at + 4) != Some(&[0x50, 0x4b, 0x01, 0x02]) {
            bail!("the zip central directory is corrupt");
        }
        let method = u16_at(bytes, at + 10)?;
        let compressed = u32_at(bytes, at + 20)?;
        let size = u32_at(bytes, at + 24)?;
        let name_len = u16_at(bytes, at + 28)?;
        let extra_len = u16_at(bytes, at + 30)?;
        let comment_len = u16_at(bytes, at + 32)?;
        let local = u32_at(bytes, at + 42)?;
        let name_start = at.checked_add(46).context("the zip file is truncated")?;
        let name_end = name_start
            .checked_add(name_len)
            .context("the zip file is truncated")?;
        let entry_name = bytes
            .get(name_start..name_end)
            .context("the zip file is truncated")?;
        let entry_name = String::from_utf8_lossy(entry_name).replace('\\', "/");
        if entry_name.rsplit('/').next() == Some(name) {
            if bytes.get(local..local.saturating_add(4)) != Some(&[0x50, 0x4b, 0x03, 0x04]) {
                bail!("the zip local header is corrupt");
            }
            let local_name_len = u16_at(bytes, local.checked_add(26).context("truncated")?)?;
            let local_extra_len = u16_at(bytes, local.checked_add(28).context("truncated")?)?;
            let start = local
                .checked_add(30)
                .and_then(|v| v.checked_add(local_name_len))
                .and_then(|v| v.checked_add(local_extra_len))
                .context("the zip file is truncated")?;
            let end = start
                .checked_add(compressed)
                .context("the zip file is truncated")?;
            let data = bytes.get(start..end).context("the zip file is truncated")?;
            if size as u64 > MAX_BINARY || data.len() as u64 > MAX_BINARY {
                bail!("'{name}' in the archive is larger than {MAX_BINARY} bytes");
            }
            return match method {
                0 => Ok(data.to_vec()),
                8 => {
                    // Cap pre-allocation and bound actual decompressed bytes to
                    // defeat zip bombs with forged header sizes.
                    let mut out = Vec::with_capacity(size.min(64 * 1024 * 1024));
                    DeflateDecoder::new(data)
                        .take(MAX_BINARY + 1)
                        .read_to_end(&mut out)?;
                    if out.len() as u64 > MAX_BINARY {
                        bail!("'{name}' in the archive is larger than {MAX_BINARY} bytes");
                    }
                    Ok(out)
                }
                m => bail!("unsupported zip compression method {m}"),
            };
        }
        at = name_end
            .checked_add(extra_len)
            .and_then(|v| v.checked_add(comment_len))
            .context("the zip file is truncated")?;
    }
    bail!("the archive has no '{name}'")
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::{DeflateEncoder, GzEncoder};
    use std::io::Write;

    fn tar_gz(name: &str, data: &[u8]) -> Vec<u8> {
        let mut tar_bytes = Vec::new();
        {
            let mut b = tar::Builder::new(&mut tar_bytes);
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o755);
            h.set_cksum();
            b.append_data(&mut h, name, data).unwrap();
            b.finish().unwrap();
        }
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(&tar_bytes).unwrap();
        gz.finish().unwrap()
    }

    /// A one-entry zip with a central directory, the shape `Compress-Archive` writes.
    fn zip(name: &str, data: &[u8], deflate: bool) -> Vec<u8> {
        let body = if deflate {
            let mut e = DeflateEncoder::new(Vec::new(), Compression::default());
            e.write_all(data).unwrap();
            e.finish().unwrap()
        } else {
            data.to_vec()
        };
        let method: u16 = if deflate { 8 } else { 0 };
        let mut out = Vec::new();
        out.extend([0x50, 0x4b, 0x03, 0x04, 20, 0, 0, 0]);
        out.extend(method.to_le_bytes());
        out.extend([0u8; 8]); // time, date, crc (unused here)
        out.extend((body.len() as u32).to_le_bytes());
        out.extend((data.len() as u32).to_le_bytes());
        out.extend((name.len() as u16).to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out.extend(name.as_bytes());
        out.extend(&body);
        let cd = out.len();
        out.extend([0x50, 0x4b, 0x01, 0x02, 20, 0, 20, 0, 0, 0]);
        out.extend(method.to_le_bytes());
        out.extend([0u8; 8]);
        out.extend((body.len() as u32).to_le_bytes());
        out.extend((data.len() as u32).to_le_bytes());
        out.extend((name.len() as u16).to_le_bytes());
        out.extend([0u8; 12]); // extra, comment, disk, internal and external attributes
        out.extend(0u32.to_le_bytes()); // local header offset
        out.extend(name.as_bytes());
        let cd_len = out.len() - cd;
        out.extend([0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0, 1, 0, 1, 0]);
        out.extend((cd_len as u32).to_le_bytes());
        out.extend((cd as u32).to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out
    }

    #[test]
    fn reads_the_binary_from_a_tar_gz() {
        let a = tar_gz("ob", b"binary bytes");
        assert_eq!(extract_tar_gz(&a, "ob").unwrap(), b"binary bytes");
        assert!(extract_tar_gz(&a, "other").is_err());
        assert!(extract_tar_gz(b"not an archive", "ob").is_err());
    }

    #[test]
    fn reads_the_binary_from_a_zip_stored_or_deflated() {
        for deflate in [false, true] {
            let z = zip("ob.exe", b"windows binary", deflate);
            assert_eq!(
                extract_zip(&z, "ob.exe").unwrap(),
                b"windows binary",
                "{deflate}"
            );
            assert!(extract_zip(&z, "ob").is_err());
        }
        assert!(extract_zip(b"short", "ob.exe").is_err());
    }
}
