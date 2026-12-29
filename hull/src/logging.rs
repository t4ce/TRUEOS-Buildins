//! Hull diagnostics use the structured kernel log facade, never guest stdout.
use alloc::string::ToString;

pub(super) fn log(level: u8, message: core::fmt::Arguments<'_>) {
    let message = message.to_string();
    let message = message.strip_prefix("hull: ").unwrap_or(&message);
    let _ = trueos::logl::log_record(level, "hull", message);
}
