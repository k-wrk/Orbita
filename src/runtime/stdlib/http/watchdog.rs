//! A time limit for request handlers that never give the VM back.
//!
//! `HANDLER_TIMEOUT` is a `tokio::time::timeout`: it only fires when the handler awaits something. A Lua
//! handler stuck in a loop with no await holds the worker's VM, so no timer runs and no other request is
//! served. With `ORBITA_HANDLER_TIME_LIMIT=<seconds>` the VM's interrupt looks at how long the running
//! Lua code has gone without handing the VM back to the server (a handler awaiting, or finishing, ends
//! a slice) and, past the limit, ends the handler with an error the server answers as 504. The slice is
//! the unit, not the request, so the check does not depend on which coroutine runs the loop.
//! It is off by default: the check runs inside the interpreter, at every function call and loop turn.
use super::*;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::AtomicU64;
use std::task::{Context, Poll};
use std::time::Instant;

/// What the interrupt raises; the server turns it into a 504.
pub(super) const EXPIRED: &str = "handler exceeded its time limit";

/// The limit, if one is set.
pub(super) fn limit() -> Option<Duration> {
    static LIMIT: OnceLock<Option<Duration>> = OnceLock::new();
    *LIMIT.get_or_init(|| {
        std::env::var("ORBITA_HANDLER_TIME_LIMIT")
            .ok()
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|s| *s > 0.0)
            .map(Duration::from_secs_f64)
    })
}

fn epoch() -> Instant {
    static E: OnceLock<Instant> = OnceLock::new();
    *E.get_or_init(Instant::now)
}

/// Counts the times a handler gave the VM back.
static HANDED_BACK: AtomicU64 = AtomicU64::new(0);
/// The count the running slice started at, and when (milliseconds after `epoch`).
static SLICE_COUNT: AtomicU64 = AtomicU64::new(u64::MAX);
static SLICE_START_MS: AtomicU64 = AtomicU64::new(0);

/// Installs the interrupt on the VM. Call once, before the first request.
pub(super) fn install(lua: &Lua, limit: Duration) {
    let _ = epoch();
    let limit_ms = limit.as_millis() as u64;
    lua.set_interrupt(move |_| {
        let now = epoch().elapsed().as_millis() as u64;
        let handed = HANDED_BACK.load(Ordering::Relaxed);
        if SLICE_COUNT.swap(handed, Ordering::Relaxed) != handed {
            // The first look since the VM last changed hands: a new slice starts here.
            SLICE_START_MS.store(now, Ordering::Relaxed);
        } else if now.saturating_sub(SLICE_START_MS.load(Ordering::Relaxed)) > limit_ms {
            return Err(mlua::Error::RuntimeError(EXPIRED.to_string()));
        }
        Ok(mlua::VmState::Continue)
    });
}

/// A handler's future, which tells the interrupt each time it hands the VM back.
pub(super) struct Sliced<F>(pub(super) F);

impl<F: Future + Unpin> Future for Sliced<F> {
    type Output = F::Output;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let r = Pin::new(&mut self.0).poll(cx);
        HANDED_BACK.fetch_add(1, Ordering::Relaxed);
        r
    }
}
