use std::{future::Future, time::Duration};
use tokio::{task::JoinSet, time};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BootstrapError {
    TaskFailed(&'static str),
    TaskPanicked,
    TaskCancelled,
    ShutdownTimedOut,
}

impl BootstrapError {
    pub fn safe_code(self) -> &'static str {
        match self {
            Self::TaskFailed(code) => code,
            Self::TaskPanicked => "task_panicked",
            Self::TaskCancelled => "task_cancelled",
            Self::ShutdownTimedOut => "shutdown_timed_out",
        }
    }
}

// Compose gives the process 60s: 30s drain, 5s metrics, 10s resources,
// then a bounded runtime shutdown. Pool closure can wait for checked-out clients.
pub(crate) async fn close_resources(close: impl Future<Output = ()>) -> Result<(), &'static str> {
    time::timeout(Duration::from_secs(10), close)
        .await
        .map_err(|_| "resource_shutdown_timed_out")
}

pub struct TaskSupervisor {
    cancellation: CancellationToken,
    tasks: JoinSet<Result<(), BootstrapError>>,
    drain_timeout: Duration,
}

impl TaskSupervisor {
    pub fn new(drain_timeout: Duration) -> Self {
        Self {
            cancellation: CancellationToken::new(),
            tasks: JoinSet::new(),
            drain_timeout,
        }
    }

    pub fn cancellation_token(&self) -> CancellationToken {
        self.cancellation.clone()
    }

    pub fn spawn<F>(&mut self, task: F)
    where
        F: Future<Output = Result<(), BootstrapError>> + Send + 'static,
    {
        // The supervisor is driven by the service runtime. JoinSet requires
        // that context and lets shutdown observe failures and cancel siblings.
        self.tasks.spawn(task);
    }

    pub async fn shutdown(mut self) -> Result<(), BootstrapError> {
        self.cancellation.cancel();
        let drain = async {
            let mut first_error = None;
            while let Some(result) = self.tasks.join_next().await {
                let error = match result {
                    Ok(Ok(())) => None,
                    Ok(Err(error)) => Some(error),
                    Err(error) if error.is_panic() => Some(BootstrapError::TaskPanicked),
                    Err(_) => Some(BootstrapError::TaskCancelled),
                };
                if first_error.is_none() {
                    first_error = error;
                }
            }
            first_error.map_or(Ok(()), Err)
        };
        match time::timeout(self.drain_timeout, drain).await {
            Ok(result) => result,
            Err(_) => {
                self.tasks.abort_all();
                // Do not wait indefinitely for a task that stopped yielding.
                Err(BootstrapError::ShutdownTimedOut)
            }
        }
    }

    /// Long-running workers must not silently disappear while the process stays alive.
    pub async fn wait_for_exit(&mut self) -> Result<(), BootstrapError> {
        match self.tasks.join_next().await {
            Some(Ok(Err(error))) => Err(error),
            Some(Err(error)) if error.is_panic() => Err(BootstrapError::TaskPanicked),
            Some(Err(_)) => Err(BootstrapError::TaskCancelled),
            Some(Ok(Ok(()))) => Err(BootstrapError::TaskFailed("task_exited")),
            None => Err(BootstrapError::TaskFailed("task_missing")),
        }
    }
}

impl Drop for TaskSupervisor {
    fn drop(&mut self) {
        self.cancellation.cancel();
        // JoinSet aborts remaining tasks when it is dropped.
    }
}

pub async fn wait_for_shutdown_signal() -> Result<(), BootstrapError> {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .map_err(|_| BootstrapError::TaskFailed("signal_setup_failed"))?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result.map_err(|_| BootstrapError::TaskFailed("signal_wait_failed")),
            _ = terminate.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c()
            .await
            .map_err(|_| BootstrapError::TaskFailed("signal_wait_failed"))
    }
}
