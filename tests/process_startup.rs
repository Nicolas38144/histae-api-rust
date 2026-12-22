use std::process::Command;

#[test]
fn invalid_worker_configuration_exits_without_panicking() {
    for threads in ["0", "invalid", "257", "18446744073709551615"] {
        let output = Command::new(env!("CARGO_BIN_EXE_contract-compare"))
            .env("TOKIO_WORKER_THREADS", threads)
            .output()
            .expect("run CLI");
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(output.stderr, b"invalid_tokio_worker_threads\n");
    }
}

#[cfg(unix)]
#[test]
fn non_utf8_arguments_are_rejected_without_echoing_them() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let output = Command::new(env!("CARGO_BIN_EXE_contract-compare"))
        .env("TOKIO_WORKER_THREADS", "1")
        .arg(OsStr::from_bytes(b"private-\xff"))
        .output()
        .expect("run CLI");
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        output.stderr,
        b"contract_compare_failed code=invalid_argument\n"
    );
}
