//! DEDUP (Agent U merge): the work-dir `HtmlAnimError` enum (7 MCP
//! kinds, with its `Display`/`Error` impls) and its `Result` alias are
//! dropped — errors are the crate's single
//! `driver_common::DriverError` (7 MCP kinds). `HtmlAnimError` is
//! kept as an alias so existing call sites keep working
//! (`HtmlAnimError::Input(...)`, `matches!(err,
//! HtmlAnimError::NotMeasured(_))`), and the `unsupported` /
//! `not_measured` helpers are kept with the same signatures.
pub use crate::driver_common::DriverError as HtmlAnimError;
pub type Result<T> = super::super::Result<T>;

pub fn unsupported(msg: &str) -> HtmlAnimError {
    HtmlAnimError::Unsupported(msg.to_string())
}

pub fn not_measured(msg: &str) -> HtmlAnimError {
    HtmlAnimError::NotMeasured(msg.to_string())
}
