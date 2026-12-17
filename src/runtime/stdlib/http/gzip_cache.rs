//! Gzip of a response body, remembered by what the body contains.
//!
//! A static file, a cached page or an unchanging JSON answer is compressed on every request that asks for
//! gzip, on the thread that is serving other requests. The same bytes always compress to the same output, so
//! the output is kept: the second request pays a hash of the body, not a compression. The cache holds at
//! most `MAX_ENTRIES` bodies and `MAX_BYTES` of output, and starts again from empty when it is full.
use flate2::{Compression, write::GzEncoder};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::sync::{Arc, Mutex, OnceLock};

const MAX_ENTRIES: usize = 512;
const MAX_BYTES: usize = 32 * 1024 * 1024;
/// A body this large is compressed every time rather than kept: it would use the cache up on its own.
const MAX_BODY: usize = 2 * 1024 * 1024;

#[derive(Default)]
struct Cache {
    entries: HashMap<(u64, usize), Arc<Vec<u8>>>,
    bytes: usize,
}

fn cache() -> &'static Mutex<Cache> {
    static C: OnceLock<Mutex<Cache>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(Cache::default()))
}

fn compress(body: &[u8]) -> Option<Vec<u8>> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(body).ok()?;
    encoder.finish().ok()
}

/// The gzip of `body`, or `None` when compressing does not make it smaller.
pub(super) fn gzip(body: &[u8]) -> Option<Arc<Vec<u8>>> {
    if body.len() > MAX_BODY {
        return compress(body)
            .filter(|c| c.len() < body.len())
            .map(Arc::new);
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    body.hash(&mut h);
    let key = (h.finish(), body.len());
    if let Ok(c) = cache().lock()
        && let Some(hit) = c.entries.get(&key)
    {
        return Some(hit.clone());
    }
    let out = Arc::new(compress(body).filter(|c| c.len() < body.len())?);
    if let Ok(mut c) = cache().lock() {
        if c.entries.len() >= MAX_ENTRIES || c.bytes + out.len() > MAX_BYTES {
            c.entries.clear();
            c.bytes = 0;
        }
        c.bytes += out.len();
        c.entries.insert(key, out.clone());
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_body_gives_the_same_shared_output() {
        let body = "hello hello hello ".repeat(200).into_bytes();
        let a = gzip(&body).unwrap();
        let b = gzip(&body).unwrap();
        assert!(
            Arc::ptr_eq(&a, &b),
            "the second call reuses the first output"
        );
        assert!(a.len() < body.len());
    }

    #[test]
    fn a_body_that_does_not_shrink_is_not_compressed() {
        let tiny = b"x";
        assert!(gzip(tiny).is_none());
    }

    #[test]
    fn what_comes_out_is_a_valid_gzip_of_the_body() {
        use std::io::Read;
        let body = "abc".repeat(500).into_bytes();
        let out = gzip(&body).unwrap();
        let mut back = Vec::new();
        flate2::read::GzDecoder::new(&out[..])
            .read_to_end(&mut back)
            .unwrap();
        assert_eq!(back, body);
    }
}
