mod runtime;
pub use runtime::{diagnostic, run_binary};
pub mod lifecycle;
pub use lifecycle::{BootstrapError, TaskSupervisor, wait_for_shutdown_signal};

#[cfg(feature = "webauthn-probe")]
pub mod api;
pub mod maintenance;
pub mod outbox;
pub mod phone_blocklist;

use std::process::ExitCode;

use crate::config::{
    AppConfig, ConfigError, Environment, MaintenanceConfig, MaintenanceMode, OutboxConfig,
};
use crate::operations::logging;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Component {
    Api,
    Outbox,
    Maintenance,
}

impl Component {
    fn failure_event(self) -> &'static str {
        match self {
            Self::Api => "api_bootstrap_failed",
            Self::Outbox => "outbox_worker_failed",
            Self::Maintenance => "maintenance_failed",
        }
    }

    fn operation(self) -> &'static str {
        match self {
            Self::Api => "api",
            Self::Outbox => "outbox",
            Self::Maintenance => "maintenance",
        }
    }
}

enum ComponentConfig {
    Api(Box<AppConfig>),
    Outbox(Box<OutboxConfig>),
    Maintenance(Box<MaintenanceConfig>),
}

impl ComponentConfig {
    fn load(component: Component) -> Result<Self, ConfigError> {
        Ok(match component {
            Component::Api => Self::Api(Box::new(AppConfig::from_api_env()?)),
            Component::Outbox => Self::Outbox(Box::new(OutboxConfig::from_env()?)),
            Component::Maintenance => Self::Maintenance(Box::new(MaintenanceConfig::from_env()?)),
        })
    }

    fn runtime(&self) -> (Environment, MaintenanceMode) {
        match self {
            Self::Api(config) => (config.environment, config.maintenance_mode),
            Self::Outbox(config) => (config.environment, config.maintenance_mode),
            Self::Maintenance(config) => (config.environment, config.maintenance_mode),
        }
    }

    async fn run(self) -> Result<(), &'static str> {
        match self {
            Self::Outbox(config) => outbox::run(*config).await,
            Self::Maintenance(config) => maintenance::run(*config).await,
            Self::Api(_config) => {
                #[cfg(feature = "webauthn-probe")]
                {
                    api::run(*_config).await
                }
                #[cfg(not(feature = "webauthn-probe"))]
                {
                    Err("webauthn_feature_required")
                }
            }
        }
    }
}

pub async fn binary_main(component: Component) -> ExitCode {
    if logging::init().is_err() {
        return ExitCode::FAILURE;
    }
    let config = match ComponentConfig::load(component) {
        Ok(config) => config,
        Err(error) => {
            let _ = logging::error_with_fields(
                component.failure_event(),
                &[
                    (
                        "error_code",
                        logging::SafeLogValue::String(error.safe_code()),
                    ),
                    (
                        "config_variable",
                        logging::SafeLogValue::String(error.variable),
                    ),
                ],
            );
            return ExitCode::FAILURE;
        }
    };
    let (environment, maintenance_mode) = config.runtime();
    if requires_worker_mode(component) && maintenance_mode != MaintenanceMode::Worker {
        let _ = logging::error(component.failure_event(), Some("invalid_maintenance_mode"));
        return ExitCode::FAILURE;
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--check-config"))
        && std::env::args_os().nth(2).is_none()
    {
        let _ = logging::info(
            "configuration_validated",
            &[
                (
                    "operation",
                    logging::SafeLogValue::String(component.operation()),
                ),
                (
                    "environment",
                    logging::SafeLogValue::String(environment.as_str()),
                ),
            ],
        );
        return ExitCode::SUCCESS;
    }
    match config.run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(code) => {
            let _ = logging::error(component.failure_event(), Some(code));
            ExitCode::FAILURE
        }
    }
}

fn requires_worker_mode(component: Component) -> bool {
    matches!(component, Component::Outbox | Component::Maintenance)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn task_failure_does_not_interrupt_other_tasks_cleanup() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        let mut supervisor = TaskSupervisor::new(Duration::from_secs(1));
        let cancellation = supervisor.cancellation_token();
        let completed = Arc::new(AtomicBool::new(false));
        let cleanup = completed.clone();
        supervisor.spawn(async { Err(BootstrapError::TaskFailed("dependency_unavailable")) });
        supervisor.spawn(async move {
            cancellation.cancelled().await;
            tokio::time::sleep(Duration::from_millis(10)).await;
            cleanup.store(true, Ordering::SeqCst);
            Ok(())
        });
        assert_eq!(
            supervisor.shutdown().await,
            Err(BootstrapError::TaskFailed("dependency_unavailable"))
        );
        assert!(completed.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn unexpected_worker_exit_is_observable() {
        let mut supervisor = TaskSupervisor::new(Duration::from_secs(1));
        supervisor.spawn(async { Ok(()) });
        assert_eq!(
            supervisor.wait_for_exit().await,
            Err(BootstrapError::TaskFailed("task_exited"))
        );
        assert_eq!(supervisor.shutdown().await, Ok(()));
    }

    #[tokio::test]
    async fn dropping_the_supervisor_signals_cancellation() {
        let supervisor = TaskSupervisor::new(Duration::from_secs(1));
        let cancellation = supervisor.cancellation_token();
        drop(supervisor);
        assert!(cancellation.is_cancelled());
    }

    #[test]
    fn preserves_the_existing_failure_event_names() {
        assert_eq!(Component::Api.failure_event(), "api_bootstrap_failed");
        assert_eq!(Component::Outbox.failure_event(), "outbox_worker_failed");
        assert_eq!(Component::Maintenance.failure_event(), "maintenance_failed");
    }

    #[tokio::test]
    async fn drains_cooperative_tasks() {
        let mut supervisor = TaskSupervisor::new(Duration::from_millis(100));
        let cancellation = supervisor.cancellation_token();
        supervisor.spawn(async move {
            cancellation.cancelled().await;
            Ok(())
        });
        assert_eq!(supervisor.shutdown().await, Ok(()));
    }

    #[tokio::test]
    async fn bounds_resource_shutdown_even_if_a_connection_is_never_returned() {
        assert_eq!(
            lifecycle::close_resources(std::future::pending()).await,
            Err("resource_shutdown_timed_out")
        );
    }

    #[tokio::test]
    async fn aborts_tasks_after_the_bounded_drain() {
        let mut supervisor = TaskSupervisor::new(Duration::from_millis(10));
        supervisor.spawn(async {
            std::future::pending::<()>().await;
            Ok(())
        });
        assert_eq!(
            supervisor.shutdown().await,
            Err(BootstrapError::ShutdownTimedOut)
        );
    }

    #[tokio::test]
    async fn surfaces_task_failures_as_codes_only() {
        let mut supervisor = TaskSupervisor::new(Duration::from_millis(100));
        supervisor.spawn(async { Err(BootstrapError::TaskFailed("dependency_unavailable")) });
        assert_eq!(
            supervisor.shutdown().await,
            Err(BootstrapError::TaskFailed("dependency_unavailable"))
        );
    }
}
