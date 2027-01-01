//! Surf diagnostics use the structured kernel log facade, never guest stdout.
use alloc::string::ToString;

pub(super) const TRACE: u8 = trueos::logl::level::TRACE;

pub(super) fn log(level: u8, message: core::fmt::Arguments<'_>) {
    let message = message.to_string();
    let message = message.strip_prefix("surf: ").unwrap_or(&message);
    let _ = trueos::logl::log_record(level, "surf", message);
}
