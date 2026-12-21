//! Application services: the business logic of the application, one module
//! per domain.
//!
//! Services own the rules and workflows of their domain and orchestrate the
//! repositories (SQLite) and the external API clients to fulfill one use case
//! per public function. They MUST NOT contain SQL text, HTTP details, RSX, or
//! Dioxus signal code.
pub mod addresses;
pub mod catalogs;
pub mod cost_basis;
#[cfg(not(target_arch = "wasm32"))]
pub mod data;
#[cfg(not(target_arch = "wasm32"))]
pub mod encryption;
pub mod exchange_fiat;
pub mod exchanges;
pub mod flow;
pub mod prices;
pub mod settings;
pub mod transactions;

use crate::domain::ProgressUpdate;

#[cfg(not(target_arch = "wasm32"))]
type ProgressSink = std::sync::Arc<dyn Fn(ProgressUpdate) + Send + Sync>;
#[cfg(target_arch = "wasm32")]
type ProgressSink = std::rc::Rc<dyn Fn(ProgressUpdate)>;

/// Cloneable progress-reporting port injected into services and implemented by
/// transport adapters. `none()` is a no-op for tests and callers that do not
/// observe progress.
#[allow(dead_code)] // Consumed by the linked workflow and transport slices.
#[derive(Clone, Default)]
pub(crate) struct ProgressReporter {
    sink: Option<ProgressSink>,
}

#[allow(dead_code)] // Consumed by the linked workflow and transport slices.
impl ProgressReporter {
    pub(crate) fn none() -> Self {
        Self { sink: None }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn new(callback: impl Fn(ProgressUpdate) + Send + Sync + 'static) -> Self {
        Self {
            sink: Some(std::sync::Arc::new(callback)),
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn new(callback: impl Fn(ProgressUpdate) + 'static) -> Self {
        Self {
            sink: Some(std::rc::Rc::new(callback)),
        }
    }

    pub(crate) fn report(&self, update: ProgressUpdate) {
        if let Some(sink) = &self.sink {
            sink(update);
        }
    }

    pub(crate) fn indeterminate(&self) {
        self.report(ProgressUpdate::indeterminate());
    }

    pub(crate) fn determinate(&self, completed: u64, total: u64) {
        self.report(ProgressUpdate::determinate(completed, total));
    }
}

#[cfg(test)]
mod progress_tests {
    use super::*;

    #[test]
    fn updates_and_reporter_are_forwarded() {
        assert_eq!(
            ProgressUpdate::determinate(4, 0),
            ProgressUpdate::indeterminate()
        );
        #[cfg(not(target_arch = "wasm32"))]
        {
            let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let sink = std::sync::Arc::clone(&seen);
            let reporter = ProgressReporter::new(move |update| {
                sink.lock()
                    .expect("seen lock") // allow-unwrap: test setup.
                    .push(update);
            });
            reporter.determinate(3, 4);
            reporter.indeterminate();
            ProgressReporter::none().determinate(1, 2);
            assert_eq!(
                *seen.lock().expect("seen lock"), // allow-unwrap: test setup.
                vec![
                    ProgressUpdate::determinate(3, 4),
                    ProgressUpdate::indeterminate()
                ]
            );
        }
    }
}
