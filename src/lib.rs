#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::unreachable,
        clippy::todo,
        clippy::unimplemented,
        clippy::indexing_slicing,
        clippy::arithmetic_side_effects,
        clippy::string_slice,
        clippy::panic_in_result_fn,
        clippy::unwrap_in_result,
        clippy::integer_division,
        clippy::panicking_unwrap,
        clippy::fallible_impl_from,
        clippy::exit,
        clippy::print_stdout,
        clippy::print_stderr
    )
)]

pub mod administration;
pub mod advertising;
pub mod app;
pub mod billing;
#[cfg(feature = "webauthn-probe")]
pub mod casework;
pub mod catalog;
pub mod config;
pub mod contract;
pub mod discovery;
pub mod http;
pub mod identity;
pub mod infra;
pub mod localization;
pub mod matches;
pub mod media;
pub mod moderation;
pub mod notifications;
pub mod operations;
pub mod outbox;
pub mod privacy;
pub mod profiles;
pub mod reports;
pub mod shared;
