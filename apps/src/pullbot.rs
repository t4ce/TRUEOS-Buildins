//! Execute an ordered one-shot install/launch batch through native services.
use super::script::{Request, requests};
use alloc::{format, string::String};

const DRAINED: &str = "apps pullbot drained";

pub fn report(message: &str) {
    let _ = trueos::logl::log_record(
        trueos::logl::level::IMPORTANT,
        "apps",
        format_args!("apps pullbot: {message}"),
    );
}

/// Mirror a successfully fetched catalogue into HyperVMCP. Publication is best-effort and never
/// changes download, verification or launch behavior.
pub fn publish_catalog(apps: &[super::catalog::OnlineApp]) {
    let payload = super::catalog::hyperv_catalog_payload(apps);
    match trueos::hyperv_mcp::publish_online_apps(payload.as_bytes()) {
        Ok(count) => report(&format!("catalog published to HyperVMCP apps={count}")),
        Err(code) => report(&format!("HyperVMCP catalog publication unavailable ({code})")),
    }
}

pub async fn drain(bytes: &[u8]) -> String {
    let script = match core::str::from_utf8(bytes) {
        Ok(script) => script,
        Err(_) => {
            report("startscript is not UTF-8");
            return DRAINED.into();
        }
    };
    let non_comment_lines: alloc::vec::Vec<&str> = script
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();
    let refresh_only = !non_comment_lines.is_empty()
        && non_comment_lines.iter().all(|line| *line == "refresh");
    let requests = requests(script);
    if requests.is_empty() {
        report("drained: 0 requests");
        return DRAINED.into();
    }
    let catalog = match super::fetch::bytes(super::CATALOG, super::fetch::CATALOG_LIMIT).await {
        Ok(bytes) => match core::str::from_utf8(&bytes) {
            Ok(html) => super::catalog::parse(html),
            Err(_) => {
                super::error_output("catalog is not UTF-8");
                report("catalog is not UTF-8");
                return DRAINED.into();
            }
        },
        Err(error) => {
            let message = format!("Could not fetch app catalog ({}). {error}", super::CATALOG);
            super::error_output(&message);
            return format!("apps:info:{message}");
        }
    };
    publish_catalog(&catalog);
    if refresh_only {
        report(&format!("refreshed catalog: apps={}", catalog.len()));
        return DRAINED.into();
    }
    let mut queued = 0;
    let mut failed = 0;
    for request in requests {
        let result = async {
            let Request {
                selector,
                install_only,
                start_script,
                new_shell3,
                headless,
            } = request?;
            let app = super::catalog::resolve(&catalog, &selector)
                .ok_or_else(|| format!("not in catalog: {selector}"))?;
            let path = super::bundle::download(&catalog, app, install_only).await?;
            if install_only {
                report(&format!("installed {}", app.archive_name));
                return Ok::<(), String>(());
            }
            // Backpressure preserves requests when the host launch worker pool is full.
            for _ in 0..1800 {
                let destination = if headless {
                    trueos::vshell::LaunchDestination::Headless
                } else if new_shell3 {
                    trueos::vshell::LaunchDestination::NewShell3
                } else {
                    trueos::vshell::LaunchDestination::CurrentShell
                };
                match trueos::vshell::launch_with_destination(&path, &start_script, destination) {
                    Ok(()) => {
                        report(&format!("queued {}", app.archive_name));
                        return Ok::<(), String>(());
                    }
                    Err(-16) => trueos::time::sleep(core::time::Duration::from_millis(25)).await,
                    Err(code) => {
                        return Err(format!("{}: launch enqueue failed ({code})", app.name));
                    }
                }
            }
            Err("launch queue remained busy for 45 seconds".into())
        }
        .await;
        match result {
            Ok(()) => queued += 1,
            Err(error) => {
                failed += 1;
                super::error_output(&error);
                report(&error);
            }
        }
    }
    report(&format!("drained: queued={queued} failed={failed}"));
    DRAINED.into()
}
