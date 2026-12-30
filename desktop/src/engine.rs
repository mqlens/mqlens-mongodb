//! Running the engine's work beside the window.

use std::future::Future;
use std::sync::LazyLock;
use tokio::runtime::Runtime;
use tokio::task::JoinHandle;

/// The MongoDB driver needs tokio, and GPUI has an executor of its own.
static RUNTIME: LazyLock<Runtime> =
    LazyLock::new(|| Runtime::new().expect("tokio can start its threads"));

struct Running<T>(JoinHandle<T>);

impl<T> Drop for Running<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Runs `work` on tokio. Dropping what this returns stops the work.
pub fn run<T: Send + 'static>(
    work: impl Future<Output = Result<T, String>> + Send + 'static,
) -> impl Future<Output = Result<T, String>> {
    let mut running = Running(RUNTIME.spawn(work));
    async move {
        (&mut running.0)
            .await
            .unwrap_or_else(|error| Err(format!("MQLens stopped unexpectedly: {error}")))
    }
}
