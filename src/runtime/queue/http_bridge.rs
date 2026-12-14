//! Calls an async client from the synchronous driver methods.
//!
//! A driver method may be called from inside the Tokio runtime that runs the worker, where
//! blocking on another future would panic. The call therefore runs on a short-lived thread that
//! blocks on a runtime owned by the driver, which also keeps the client's connections alive.

use std::future::Future;

pub struct Bridge {
    rt: Option<tokio::runtime::Runtime>,
}

impl Drop for Bridge {
    /// A runtime may not be dropped from async code; shutting it down in the background may.
    fn drop(&mut self) {
        if let Some(rt) = self.rt.take() {
            rt.shutdown_background();
        }
    }
}

impl Bridge {
    pub fn new() -> std::io::Result<Self> {
        Ok(Self {
            rt: Some(
                tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(1)
                    .enable_all()
                    .build()?,
            ),
        })
    }

    fn rt(&self) -> &tokio::runtime::Runtime {
        self.rt
            .as_ref()
            .expect("the bridge runtime is alive until it is dropped")
    }

    /// The runtime, for building clients that spawn their own tasks on it.
    #[cfg(feature = "sqs")]
    pub fn handle(&self) -> tokio::runtime::Handle {
        self.rt().handle().clone()
    }

    pub fn call<T: Send>(&self, fut: impl Future<Output = T> + Send) -> T {
        std::thread::scope(|s| {
            s.spawn(|| self.rt().block_on(fut))
                .join()
                .expect("the queue bridge thread panicked")
        })
    }
}
