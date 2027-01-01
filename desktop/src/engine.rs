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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Duration;

    #[gpui_kit::test]
    fn dropping_the_task_stops_the_work(cx: &mut gpui_kit::TestAppContext) {
        let count = Arc::new(AtomicU32::new(0));
        let counting = count.clone();
        let work = run(async move {
            loop {
                counting.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            #[allow(unreachable_code)]
            Ok(())
        });
        let task = cx.update(|cx| cx.spawn(async move |_| drop(work.await)));
        cx.run_until_parked();
        while count.load(Ordering::SeqCst) < 2 {
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(task);
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(50));
        let then = count.load(Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(count.load(Ordering::SeqCst), then);
    }
}
