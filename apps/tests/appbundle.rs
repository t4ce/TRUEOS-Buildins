//! Exercise production bundle fetch and pullbot with failed/missing members.
extern crate alloc;
extern crate self as trueos;

use std::{
    cell::RefCell,
    future::Future,
    task::{Context, Poll, Waker},
};
const CATALOG: &str = "https://trueos.eu/apps";

#[derive(Default)]
struct State {
    no_fs: bool,
    catalog: String,
    fail_fetch: Option<String>,
    fail_catalog: bool,
    fail_import: bool,
    fetched: Vec<String>,
    published: Vec<String>,
    imports: Vec<String>,
    hyperv_catalogs: Vec<Vec<String>>,
    launches: Vec<(String, String, vshell::LaunchDestination)>,
    errors: Vec<String>,
    logs: Vec<(u8, String)>,
}
thread_local! { static STATE: RefCell<State> = RefCell::new(State::default()); }
fn state<T>(f: impl FnOnce(&mut State) -> T) -> T {
    STATE.with(|s| f(&mut s.borrow_mut()))
}
fn reset(names: &[&str]) {
    state(|s| {
        *s = State {
            catalog: names
                .iter()
                .map(|name| format!("<li><a href=\"{name}.bp\">{name}.bp</a></li>"))
                .collect(),
            ..State::default()
        }
    });
}
fn run<F: Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    match future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("fixture unexpectedly parked"),
    }
}
fn error_output(error: &str) {
    state(|s| s.errors.push(error.into()));
}
pub mod logl {
    pub mod level {
        pub const IMPORTANT: u8 = 1;
        pub const INFO: u8 = 3;
    }
    pub fn log_record(level: u8, _: &str, message: core::fmt::Arguments<'_>) -> Result<(), i32> {
        super::state(|s| s.logs.push((level, message.to_string())));
        Ok(())
    }
}
pub mod time {
    pub struct Instant;
    impl Instant {
        pub fn now() -> Self {
            Self
        }
        pub fn elapsed(&self) -> core::time::Duration {
            core::time::Duration::ZERO
        }
    }
    pub async fn sleep(_: core::time::Duration) {}
}
pub mod content_identity {
    pub struct ContentTypeId;
    impl ContentTypeId {
        pub const TRUEOS_BLUEPRINT: Self = Self;
    }
}
pub mod async_fs {
    pub async fn list_mounts() -> Result<Vec<()>, i32> {
        Ok(super::state(|s| if s.no_fs { vec![] } else { vec![()] }))
    }
    pub async fn read_file(path: &[u8]) -> Result<Vec<u8>, i32> {
        assert_eq!(path, trueos_appbundle::VFILE);
        Ok(include_bytes!("../../../TRUEOS-Blueprints/appbundle.json").to_vec())
    }
    pub async fn create_dir_all(_: &[u8]) -> Result<(), i32> {
        Ok(())
    }
    pub async fn write_file_typed_checked(
        path: &[u8],
        _: &[u8],
        _: super::content_identity::ContentTypeId,
        _: bool,
        _: Option<[u8; 32]>,
    ) -> Result<(), i32> {
        super::state(|s| s.published.push(String::from_utf8(path.to_vec()).unwrap()));
        Ok(())
    }
    pub async fn write_file(path: &[u8], bytes: &[u8]) -> Result<(), i32> {
        if path == trueos_appbundle::RAM_INSTALL_VFILE {
            let downloads = trueos_appbundle::decode_ram_install(bytes).unwrap();
            return super::state(|s| {
                if s.fail_import { return Err(-2); }
                s.imports.push(downloads.into_iter().map(|(name, _)| name).collect::<Vec<_>>().join("\n"));
                Ok(())
            });
        }
        assert_eq!(path, b"vFile:appdb-install");
        super::state(|s| {
            if s.fail_import {
                return Err(-2);
            }
            s.imports.push(String::from_utf8(bytes.to_vec()).unwrap());
            Ok(())
        })
    }
}
pub mod vshell {
    #[derive(Debug, PartialEq, Eq)]
    pub enum LaunchDestination {
        Headless,
        NewShell3,
        CurrentShell,
    }
    pub fn launch_with_destination(
        path: &str,
        script: &str,
        destination: LaunchDestination,
    ) -> Result<(), i32> {
        super::state(|s| s.launches.push((path.into(), script.into(), destination)));
        Ok(())
    }
}
pub mod hyperv_mcp {
    pub fn publish_online_apps(payload: &[u8]) -> Result<u64, i32> {
        let text = core::str::from_utf8(payload).map_err(|_| -22)?;
        let apps: Vec<String> = text.lines().map(str::to_string).collect();
        let count = apps.len() as u64;
        super::state(|s| s.hyperv_catalogs.push(apps));
        Ok(count)
    }
}
mod fetch {
    pub const CATALOG_LIMIT: usize = 1024 * 1024;
    pub const ARCHIVE_LIMIT: usize = 128 * 1024 * 1024;
    pub async fn bytes(url: &str, _: usize) -> Result<Vec<u8>, String> {
        super::state(|s| {
            if url == super::CATALOG {
                if s.fail_catalog { return Err("Download DNS lookup failed (-111)".into()); }
                return Ok(s.catalog.as_bytes().to_vec());
            }
            let name = url.rsplit('/').next().unwrap().to_string();
            s.fetched.push(name.clone());
            if s.fail_fetch.as_deref() == Some(&name) {
                return Err("Download HTTP failed (-12)".into());
            }
            Ok(b"archive fixture".to_vec())
        })
    }
}
#[path = "../src/bundle.rs"]
mod bundle;
#[path = "../src/catalog.rs"]
mod catalog;
#[path = "../src/download.rs"]
mod download;
#[path = "../src/pullbot.rs"]
mod pullbot;
#[path = "../src/script.rs"]
mod script;

#[test]
fn catalog_failure_reports_the_fetch_error_without_fetching_or_launching_apps() {
    reset(&["paper"]);
    state(|s| s.fail_catalog = true);
    let reason = run(pullbot::drain(b"pull paper\npull codex\n"));
    let message = reason.strip_prefix("apps:info:").expect("completion notice");
    assert_eq!(message, "Could not fetch app catalog (https://trueos.eu/apps). Download DNS lookup failed (-111)");
    state(|s| {
        assert_eq!(s.errors, [message]);
        assert!(s.logs.iter().all(|(level,_)| *level != logl::level::INFO));
        assert!(s.fetched.is_empty() && s.published.is_empty() && s.imports.is_empty() && s.launches.is_empty());
    });
}

#[test]
fn successful_pull_does_not_issue_a_catalog_failure_notice() {
    reset(&["paper"]);
    assert_eq!(run(pullbot::drain(b"pull paper\n")),"apps pullbot drained");
    state(|s| {
        assert_eq!(s.launches.len(),1);
        assert!(s.logs.iter().all(|(level,_)| *level != logl::level::INFO));
    });
}

#[test]
fn refresh_publishes_the_complete_catalog_without_downloading_or_launching() {
    reset(&["paper", "codex", "sqlite"]);
    assert_eq!(run(pullbot::drain(b"refresh\n")), "apps pullbot drained");
    state(|s| {
        assert_eq!(
            s.hyperv_catalogs,
            [vec![
                String::from("paper.bp"),
                String::from("codex.bp"),
                String::from("sqlite.bp"),
            ]]
        );
        assert!(s.fetched.is_empty() && s.published.is_empty() && s.imports.is_empty());
        assert!(s.launches.is_empty());
    });
}

#[test]
fn missing_sqlite_fails_before_downloading_or_launching_codex() {
    reset(&["codex"]);
    run(pullbot::drain(b"pull codex\n"));
    state(|s| {
        assert_eq!(
            s.errors,
            ["codex: required sqlite.bp unavailable in app catalog"]
        );
        assert!(s.fetched.is_empty() && s.imports.is_empty() && s.launches.is_empty());
    });
}

#[test]
fn codex_pull_succeeds_without_lily_or_xerj() {
    for no_fs in [false, true] {
        reset(&["codex", "sqlite", "ptts", "callex"]);
        state(|s| s.no_fs = no_fs);
        run(pullbot::drain(b"pull codex\n"));
        state(|s| {
            assert!(s.errors.is_empty(), "{:?}", s.errors);
            assert_eq!(s.fetched, ["sqlite.bp", "ptts.bp", "callex.bp", "codex.bp"]);
            assert_eq!(s.imports, [if no_fs {
                "sqlite.bp\nptts.bp\ncallex.bp\ncodex.bp"
            } else {
                "common/dl/apps/sqlite.bp\ncommon/dl/apps/ptts.bp\ncommon/dl/apps/callex.bp\ncommon/dl/apps/codex.bp"
            }]);
            assert_eq!(s.launches, [(if no_fs { "codex.bp" } else {
                "common/dl/apps/codex.bp"
            }.into(), String::new(), vshell::LaunchDestination::CurrentShell)]);
        });
    }
}

#[test]
fn xerj_service_still_requires_its_engine_before_downloading_or_launching() {
    reset(&["xerj-service"]);
    run(pullbot::drain(b"pull xerj-service\n"));
    state(|s| {
        assert_eq!(
            s.errors,
            ["xerj-service: required xerj.bp unavailable in app catalog"]
        );
        assert!(s.fetched.is_empty() && s.imports.is_empty() && s.launches.is_empty());
    });
}

#[test]
fn missing_ptts_fails_before_downloading_or_launching_codex() {
    reset(&["codex", "sqlite", "callex"]);
    run(pullbot::drain(b"pull codex\n"));
    state(|s| {
        assert_eq!(s.errors, ["codex: required ptts.bp unavailable in app catalog"]);
        assert!(s.fetched.is_empty() && s.imports.is_empty() && s.launches.is_empty());
    });
}

#[test]
fn missing_callex_fails_before_downloading_or_launching_codex() {
    reset(&["codex", "sqlite", "ptts"]);
    run(pullbot::drain(b"pull codex\n"));
    state(|s| {
        assert_eq!(s.errors, ["codex: required callex.bp unavailable in app catalog"]);
        assert!(s.fetched.is_empty() && s.imports.is_empty() && s.launches.is_empty());
    });
}

#[test]
fn callex_launches_headless_from_its_own_catalog_entry() {
    for no_fs in [false, true] {
        reset(&["callex"]);
        state(|s| s.no_fs = no_fs);
        run(pullbot::drain(b"launch --headless callex\n"));
        state(|s| {
            assert!(s.errors.is_empty(), "{:?}", s.errors);
            assert_eq!(s.fetched, ["callex.bp"]);
            let path = if no_fs {
                assert_eq!(s.imports, ["callex.bp"]);
                "callex.bp"
            } else {
                assert_eq!(s.published, ["common/dl/apps/callex.bp"]);
                "common/dl/apps/callex.bp"
            };
            assert_eq!(
                s.launches,
                [(path.into(), String::new(), vshell::LaunchDestination::Headless)]
            );
        });
    }
}

#[test]
fn callex_can_be_installed_on_its_own_without_starting_it() {
    for no_fs in [false, true] {
        reset(&["callex"]);
        state(|s| s.no_fs = no_fs);
        run(pullbot::drain(b"install callex\n"));
        state(|s| {
            assert!(s.errors.is_empty() && s.launches.is_empty());
            assert_eq!(s.fetched, ["callex.bp"]);
            assert_eq!(s.imports, [if no_fs {
                "callex.bp"
            } else {
                "common/dl/apps/callex.bp"
            }]);
        });
    }
}

#[test]
fn ptts_on_its_own_does_not_request_codex_or_xerj() {
    reset(&["ptts"]);
    run(pullbot::drain(b"install ptts\n"));
    state(|s| {
        assert_eq!(s.fetched, ["ptts.bp"]);
        assert_eq!(s.imports, ["common/dl/apps/ptts.bp"]);
        assert!(s.errors.is_empty() && s.launches.is_empty());
    });
}

#[test]
fn lily_on_its_own_does_not_request_codex() {
    reset(&["lily2vec"]);
    run(pullbot::drain(b"install lily2vec\n"));
    state(|s| {
        assert_eq!(s.fetched, ["lily2vec.bp"]);
        assert_eq!(s.imports, ["common/dl/apps/lily2vec.bp"]);
        assert!(s.errors.is_empty() && s.launches.is_empty());
    });
}

#[test]
fn any_unavailable_member_reports_the_member_and_prevents_install_and_launch() {
    for member in ["sqlite.bp", "ptts.bp", "callex.bp", "codex.bp"] {
        reset(&["codex", "sqlite", "ptts", "callex"]);
        state(|s| s.fail_fetch = Some(member.into()));
        run(pullbot::drain(b"pull codex\n"));
        state(|s| {
            assert_eq!(
                s.errors,
                [format!(
                    "codex: {member} unavailable: Download HTTP failed (-12)"
                )]
            );
            assert!(s.imports.is_empty() && s.launches.is_empty());
        });
    }
}

#[test]
fn bundle_installs_all_before_launching_only_codex_with_original_script() {
    reset(&["codex", "sqlite", "xerj", "xerj-service", "lily2vec", "ptts", "callex"]);
    run(pullbot::drain(b"launch --sh3 codex -- ide-endpoint 42\n"));
    state(|s| {
        assert!(s.errors.is_empty());
        assert_eq!(
            s.fetched,
            ["sqlite.bp", "ptts.bp", "callex.bp", "codex.bp"]
        );
        assert_eq!(
            s.imports,
            [
                "common/dl/apps/sqlite.bp\ncommon/dl/apps/ptts.bp\ncommon/dl/apps/callex.bp\ncommon/dl/apps/codex.bp"
            ]
        );
        assert_eq!(
            s.launches,
            [("common/dl/apps/codex.bp".into(), "ide-endpoint 42\n".into(), vshell::LaunchDestination::NewShell3)]
        );
    });
}

#[test]
fn install_only_imports_the_complete_bundle_without_launching() {
    reset(&["codex", "sqlite", "ptts", "callex"]);
    run(pullbot::drain(b"install codex\n"));
    state(|s| {
        assert_eq!(s.fetched, ["sqlite.bp", "ptts.bp", "callex.bp", "codex.bp"]);
        assert_eq!(s.imports, ["common/dl/apps/sqlite.bp\ncommon/dl/apps/ptts.bp\ncommon/dl/apps/callex.bp\ncommon/dl/apps/codex.bp"]);
        assert!(s.errors.is_empty() && s.launches.is_empty());
    });
}

#[test]
fn sqlite_on_its_own_does_not_request_codex() {
    reset(&["sqlite"]);
    run(pullbot::drain(b"install sqlite\n"));
    state(|s| {
        assert_eq!(s.fetched, ["sqlite.bp"]);
        assert_eq!(s.imports, ["common/dl/apps/sqlite.bp"]);
        assert!(s.errors.is_empty() && s.launches.is_empty());
    });
}

#[test]
fn xerj_on_its_own_does_not_request_codex_or_sqlite() {
    reset(&["xerj"]);
    run(pullbot::drain(b"install xerj\n"));
    state(|s| {
        assert_eq!(s.fetched, ["xerj.bp"]);
        assert_eq!(s.imports, ["common/dl/apps/xerj.bp"]);
        assert!(s.errors.is_empty() && s.launches.is_empty());
    });
}

#[test]
fn xerj_service_installs_its_engine_without_starting_either() {
    reset(&["xerj", "xerj-service"]);
    run(pullbot::drain(b"install xerj-service\n"));
    state(|s| {
        assert_eq!(s.fetched, ["xerj.bp", "xerj-service.bp"]);
        assert_eq!(
            s.imports,
            ["common/dl/apps/xerj.bp\ncommon/dl/apps/xerj-service.bp"]
        );
        assert!(s.errors.is_empty() && s.launches.is_empty());
    });
}

#[test]
fn interactive_fetch_returns_the_same_missing_member_status() {
    reset(&["codex"]);
    let apps = state(|s| catalog::parse(&s.catalog));
    assert_eq!(
        run(bundle::download(&apps, &apps[0], false)).unwrap_err(),
        "codex: required sqlite.bp unavailable in app catalog"
    );
}

#[test]
fn failed_verification_and_failed_import_do_not_launch() {
    reset(&["codex", "sqlite", "xerj", "xerj-service", "lily2vec", "ptts", "callex"]);
    let hash = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    state(|s| {
        s.catalog = s
            .catalog
            .replace("href=\"codex.bp\"", &format!("href=\"codex.bp§§{hash}\""))
    });
    run(pullbot::drain(b"pull codex\n"));
    state(|s| {
        assert!(s.errors[0].contains("codex.bp unavailable: Blueprint SHA-256 mismatch"));
        assert!(s.imports.is_empty() && s.launches.is_empty());
    });
    reset(&["codex", "sqlite", "xerj", "xerj-service", "lily2vec", "ptts", "callex"]);
    state(|s| s.fail_import = true);
    run(pullbot::drain(b"pull codex\n"));
    state(|s| {
        assert!(s.errors[0].contains("AppDB bundle import failed"));
        assert!(s.imports.is_empty() && s.launches.is_empty());
    });
}

#[test]
fn no_filesystem_installs_bundle_in_ram_and_launches_by_archive() {
    reset(&["xerj", "xerj-service"]);
    state(|s| s.no_fs = true);
    run(pullbot::drain(b"pull xerj-service -- hello\n"));
    state(|s| {
        assert!(s.errors.is_empty(), "{:?}", s.errors);
        assert!(s.published.is_empty());
        assert_eq!(s.imports, ["xerj.bp\nxerj-service.bp"]);
        assert_eq!(s.launches, [("xerj-service.bp".into(), "hello\n".into(), vshell::LaunchDestination::CurrentShell)]);
    });
}

#[test]
fn no_filesystem_install_only_and_failure_never_launch() {
    reset(&["xerj"]);
    state(|s| s.no_fs = true);
    run(pullbot::drain(b"install xerj\n"));
    state(|s| { assert_eq!(s.imports, ["xerj.bp"]); assert!(s.published.is_empty() && s.launches.is_empty()); });
    for fail_fetch in [false, true] {
        reset(&["xerj", "xerj-service"]);
        state(|s| { s.no_fs = true; s.fail_import = !fail_fetch;
            if fail_fetch { s.fail_fetch = Some("xerj-service.bp".into()); }
        });
        run(pullbot::drain(b"pull xerj-service\n"));
        state(|s| { assert!(!s.errors.is_empty()); assert!(s.imports.is_empty() && s.launches.is_empty() && s.published.is_empty()); });
    }
}
