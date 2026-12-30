//! Fallible process entry points shared by all service and CLI binaries.
use std::{future::Future, io::Write as _, num::NonZeroUsize, process::ExitCode};
use tokio::runtime::{Builder, Runtime};

pub fn diagnostic(message: &str) {
    // Every caller is already exiting with failure. A closed stderr must not
    // cause a second failure or leak the original input to another sink.
    let _ = writeln!(std::io::stderr().lock(), "{message}");
}

// Bound allocations before Tokio allocates its worker tables. None of the
// deployed processes has a PID budget larger than 256 in Compose.
const MAX_WORKER_THREADS: usize = 256;

fn runtime() -> Result<Runtime, &'static str> {
    let mut builder = Builder::new_multi_thread();
    // Tokio otherwise parses this variable internally and panics on bad input.
    if let Some(raw) = std::env::var_os("TOKIO_WORKER_THREADS") {
        let threads = raw
            .to_str()
            .and_then(|s| s.parse::<NonZeroUsize>().ok())
            .filter(|n| n.get() <= MAX_WORKER_THREADS)
            .ok_or("invalid_tokio_worker_threads")?;
        builder.worker_threads(threads.get());
    }
    // Tokio returns driver initialization errors here. Its internal thread
    // pool may still panic if the OS cannot create a thread. No fallible
    // spawn API is exposed for those internal workers.
    builder
        .enable_all()
        .build()
        .map_err(|_| "runtime_initialization_failed")
}

/// Called once from a synchronous main, never from an asynchronous task.
/// This is the runtime boundary for all Tokio spawns, JoinSets and timers.
/// enable_all installs the IO and time drivers before polling any service.
/// Async entry points must stay inside this runtime until shutdown completes.
pub fn run_binary(future: impl Future<Output = ExitCode>) -> ExitCode {
    if tokio::runtime::Handle::try_current().is_ok() {
        diagnostic("nested_runtime");
        return ExitCode::FAILURE;
    }
    match runtime() {
        Ok(runtime) => {
            let code = runtime.block_on(future);
            runtime.shutdown_timeout(std::time::Duration::from_secs(5));
            code
        }
        Err(code) => {
            diagnostic(code);
            ExitCode::FAILURE
        }
    }
}
