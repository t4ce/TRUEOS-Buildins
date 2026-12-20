//! All fetch entry points use the bundle definitions embedded in AppDB.
use super::catalog::{self, OnlineApp};
use alloc::{format, string::String, vec::Vec};

/// Resolve the entire request before downloading, then publish it atomically
/// into the in-RAM AppDB ReDB image via `vFile:appdb-install-ram`.
/// Returns the AppDB archive name for the requested app.
pub async fn download(
    catalog: &[OnlineApp],
    app: &OnlineApp,
    _install_only: bool,
) -> Result<String, String> {
    let json = trueos::async_fs::read_file(trueos_appbundle::VFILE)
        .await
        .map_err(|error| format!("{}: cannot read AppDB app bundles ({error})", app.name))?;
    let bundles = trueos_appbundle::AppBundles::parse(&json)?;
    let names = bundles.members(&app.archive_name)?;
    let members = names
        .iter()
        .map(|name| {
            catalog::resolve(catalog, name)
                .ok_or_else(|| format!("{}: required {name} unavailable in app catalog", app.name))
        })
        .collect::<Result<Vec<_>, _>>()?;

    let mut payload = Vec::new();
    for member in &members {
        let bytes = super::download::verified_bytes(member).await.map_err(|error| {
            format!("{}: {} unavailable: {error}", app.name, member.archive_name)
        })?;
        trueos_appbundle::append_ram_install(&mut payload, &member.archive_name, &bytes)?;
    }
    trueos::async_fs::write_file(trueos_appbundle::RAM_INSTALL_VFILE, &payload)
        .await
        .map_err(|error| {
            format!(
                "{}: AppDB bundle import failed ({error}); not started",
                app.name
            )
        })?;
    Ok(app.archive_name.clone())
}
