//! Document link actions: navigation opens a fresh Surf; download links are submitted to Trauma.
#[cfg(target_os = "trueos")]
use num_traits::Float;
#[cfg(test)]
use alloc::vec;
use alloc::{borrow::ToOwned, string::String, vec::Vec, format};
use super::{layout::LinkBox, shellio, viewport::Viewport};
use rp5::Document;
use hashbrown::HashMap;
use url::Url;

#[derive(Default)]
pub(super) struct Links {
    boxes: Vec<LinkBox>,
    targets: HashMap<rp5::NodeId, LinkAction>,
    titles: HashMap<rp5::NodeId, String>,
    pressed: HashMap<Option<u64>, (LinkAction, f64, f64)>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct HoverTooltip {
    pub title: String,
    /// Visible anchor fragment in frame coordinates.
    pub anchor: [f32; 4],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum LinkAction {
    Navigate(String),
    Download {
        url: String,
        filename_hint: Option<String>,
    },
    /// A hash-addressed Blueprint published by the TrueOS app catalog. Surf
    /// hands this to Apps so it can re-run catalog verification and install the
    /// complete dependency bundle before opening a new shell.
    InstallApp {
        name: String,
    },
}

/// File links use the shared type catalogue locally; no network preflight.
pub(super) fn download_url(text: &str) -> bool {
    let Ok(url) = Url::parse(text) else {
        return false;
    };
    let name = url.path().rsplit('/').next().unwrap_or("");
    let Some((_, extension)) = name.rsplit_once('.') else {
        return false;
    };
    infer::content_type_from_extension(extension)
        .and_then(infer::content_type_info)
        .is_some_and(|kind| !matches!(kind.mime_type, "text/html" | "application/xhtml+xml"))
}

impl Links {
    pub fn new(document: &Document, boxes: Vec<LinkBox>, page_url: &str) -> Self {
        let mut links = Self {
            boxes,
            ..Default::default()
        };
        let Ok(mut base) = Url::parse(page_url) else {
            return links;
        };
        for id in 0..document.nodes.len() {
            if document.name(id) == "base" {
                if let Some(href) = href(document, id) {
                    if let Ok(url) = base.join(href) {
                        base = url;
                    }
                    break;
                }
            }
        }
        for hit in &links.boxes {
            if !links.titles.contains_key(&hit.node)
                && let Some(title) = document
                    .element(hit.node)
                    .and_then(|(_, _, attributes)| {
                        attributes.iter().find(|attribute| {
                            attribute.namespace.is_none() && attribute.name == "title"
                        })
                    })
                    .map(|attribute| attribute.value.trim())
                    .filter(|title| !title.is_empty())
            {
                links.titles.insert(hit.node, title.to_owned());
            }
            if links.targets.contains_key(&hit.node) {
                continue;
            }
            if let Some(url) = href(document, hit.node)
                .and_then(|href| base.join(href.trim()).ok())
                .and_then(|url| shellio::page_url(url.as_str()).ok())
            {
                let action = if let Some(name) = published_app_name(&url) {
                    LinkAction::InstallApp { name }
                } else if has_download_attribute(document, hit.node) || download_url(&url) {
                    LinkAction::Download {
                        url,
                        filename_hint: download_hint(document, hit.node),
                    }
                } else {
                    LinkAction::Navigate(url)
                };
                links.targets.entry(hit.node).or_insert(action);
            }
        }
        links
    }

    fn at(&self, x: f64, y: f64, viewport: &Viewport) -> Option<&LinkAction> {
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        self.boxes.iter().rev().find_map(|hit| {
            let [left, top, width, height] = viewport.clip_rect(hit.rect)?;
            (x >= f64::from(left)
                && x < f64::from(left + width)
                && y >= f64::from(top)
                && y < f64::from(top + height))
            .then(|| self.targets.get(&hit.node))
            .flatten()
        })
    }

    pub fn tooltip_at(&self, x: f64, y: f64, viewport: &Viewport) -> Option<HoverTooltip> {
        self.boxes.iter().rev().find_map(|hit| {
            let title = self.titles.get(&hit.node)?;
            let anchor = viewport.clip_rect(hit.rect)?;
            (x >= f64::from(anchor[0])
                && x < f64::from(anchor[0] + anchor[2])
                && y >= f64::from(anchor[1])
                && y < f64::from(anchor[1] + anchor[3]))
                .then(|| HoverTooltip {
                    title: title.clone(),
                    anchor,
                })
        })
    }

    /// The link under a frame-space pointer, including fragments whose action
    /// is not admitted, so CSS :hover styling stays a paint concern.
    pub fn hovered_at(&self, x: f64, y: f64, viewport: &Viewport) -> Option<rp5::NodeId> {
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        self.boxes.iter().rev().find_map(|hit| {
            let [left, top, width, height] = viewport.clip_rect(hit.rect)?;
            (x >= f64::from(left)
                && x < f64::from(left + width)
                && y >= f64::from(top)
                && y < f64::from(top + height))
                .then_some(hit.node)
        })
    }

    /// Activate only a press/release on the same link, with no drag. Native
    /// pointer endpoints have independent button state, including virtual mice.
    pub fn button(
        &mut self,
        pointer: Option<u64>,
        down: bool,
        x: f64,
        y: f64,
        viewport: &Viewport,
    ) -> Option<LinkAction> {
        if down {
            self.pressed.remove(&pointer);
            if let Some(action) = self.at(x, y, viewport).cloned() {
                self.pressed.insert(pointer, (action, x, y));
            }
            return None;
        }
        let (target, start_x, start_y) = self.pressed.remove(&pointer)?;
        if (x - start_x).hypot(y - start_y) <= 5.0 && self.at(x, y, viewport) == Some(&target) {
            Some(target)
        } else {
            None
        }
    }

    pub fn moved(&mut self, pointer: Option<u64>, x: f64, y: f64) {
        if self
            .pressed
            .get(&pointer)
            .is_some_and(|(_, start_x, start_y)| {
                !x.is_finite() || !y.is_finite() || (x - start_x).hypot(y - start_y) > 5.0
            })
        {
            self.pressed.remove(&pointer);
        }
    }

    pub fn cancel(&mut self) {
        self.pressed.clear();
    }
}

/// Accept only the hash-addressed app links emitted by the TrueOS catalog.
/// The returned name is the verified archive stem passed to Apps; Apps checks
/// the current catalog digest again before installing or launching anything.
pub(super) fn published_app_name(url: &str) -> Option<String> {
    let url = Url::parse(url).ok()?;
    if url.scheme() != "https"
        || url.host_str() != Some("trueos.eu")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let path = percent_decode(url.path())?;
    let published = path.strip_prefix("/apps/")?;
    if published.contains('/') || published.contains('\\') {
        return None;
    }
    let (archive, sha256) = published.rsplit_once("\u{00a7}\u{00a7}")?;
    let stem = archive
        .strip_suffix(".bp")
        .or_else(|| archive.strip_suffix(".BP"))?;
    if stem.is_empty()
        || stem.len() > 128
        || !stem
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        || sha256.len() != 64
        || !sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return None;
    }
    Some(stem.to_owned())
}

fn percent_decode(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = hex(bytes.get(index + 1).copied()?)?;
            let low = hex(bytes.get(index + 2).copied()?)?;
            output.push(high << 4 | low);
            index += 3;
        } else {
            output.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(output).ok()
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(super) fn href(document: &Document, id: rp5::NodeId) -> Option<&str> {
    let (_, _, attributes) = document.element(id)?;
    attributes
        .iter()
        .find(|attr| attr.namespace.is_none() && attr.name == "href")
        .map(|attr| attr.value.as_str())
}

fn has_download_attribute(document: &Document, id: rp5::NodeId) -> bool {
    document.element(id).is_some_and(|(_, _, attributes)| {
        attributes
            .iter()
            .any(|attr| attr.namespace.is_none() && attr.name == "download")
    })
}

fn download_hint(document: &Document, id: rp5::NodeId) -> Option<String> {
    document.element(id).and_then(|(_, _, attributes)| {
        attributes
            .iter()
            .find(|attr| attr.namespace.is_none() && attr.name == "download")
            .map(|attr| attr.value.clone())
            .filter(|value| !value.is_empty())
    })
}

/// Encode the endpoint request as URL bytes, a NUL separator, then an optional filename hint.
pub(super) fn download_request(action: &LinkAction) -> Result<Vec<u8>, &'static str> {
    let LinkAction::Download { url, filename_hint } = action else {
        return Err("link is not a download");
    };
    if url.len() > 4096 {
        return Err("download URL exceeds 4096 bytes");
    }
    if filename_hint.as_ref().is_some_and(|hint| hint.len() > 512) {
        return Err("download filename hint exceeds 512 bytes");
    }
    let mut bytes =
        Vec::with_capacity(url.len() + 1 + filename_hint.as_ref().map_or(0, String::len));
    bytes.extend_from_slice(url.as_bytes());
    bytes.push(0);
    if let Some(hint) = filename_hint {
        bytes.extend_from_slice(hint.as_bytes());
    }
    Ok(bytes)
}

pub(super) fn launch_script(target: &str) -> Result<String, &'static str> {
    Ok(format!("open {}\n", shellio::page_url(target)?))
}

/// The launch file is a one-shot control stream, separate from terminal input.
/// An empty launch is deliberately idle; no example document is fetched.
pub(super) fn startup_url(script: &str) -> Result<Option<String>, &'static str> {
    let mut target = None;
    for line in script
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let url = line
            .strip_prefix("open ")
            .ok_or("startup script expects: open <HTTPS URL>")?;
        if target.is_some() {
            return Err("startup script accepts one page URL");
        }
        target = Some(shellio::page_url(url)?);
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(href: &str) -> (Links, Viewport) {
        let document = rp5::parse(&format!(
            "<base href='https://assets.test/docs/'><a href='{href}'>link</a>"
        ));
        let node = (0..document.nodes.len())
            .find(|&id| document.name(id) == "a")
            .unwrap();
        let links = Links::new(
            &document,
            vec![LinkBox {
                node,
                rect: [20.0, 100.0, 80.0, 22.0],
                hover_color: None,
            }],
            "https://example.test/index",
        );
        let mut viewport = Viewport::default();
        viewport.resize_with_origin(200, 100, 0, 20);
        viewport.set_document(200, 400);
        viewport.scroll_by(0.0, 80.0);
        (links, viewport)
    }

    #[test]
    fn github_installer_click_goes_directly_to_trauma() {
        for url in [
            "https://github.com/ip7z/7zip/releases/download/26.05/7z2605.exe",
            "https://github.com/ip7z/7zip/releases/download/26.05/7z2605-x64.exe",
            "https://example.test/archive.zip?token=123",
            "https://example.test/image.PNG",
        ] {
            let (mut links, viewport) = fixture(url);
            links.button(Some(1), true, 30.0, 45.0, &viewport);
            assert!(
                matches!(
                    links.button(Some(1), false, 30.0, 45.0, &viewport),
                    Some(LinkAction::Download { .. })
                ),
                "{url}"
            );
        }
        for url in [
            "https://www.7-zip.org/",
            "https://example.test/index.html",
            "https://example.test/a.zip/page",
            "https://example.test/page?file=installer.exe",
        ] {
            assert!(!download_url(url), "{url}");
        }
    }

    #[test]
    fn hash_addressed_trueos_apps_route_to_verified_appdb_launch() {
        let hash = "8bdd67a147661ea32bf6cc91b4680e63a7d1efef43ae6019980ee1c69590ffe5";
        let document = rp5::parse(&format!(
            "<a href='https://trueos.eu/apps/calculator.bp%C2%A7%C2%A7{hash}' title='SHA-256 {hash}'>calculator</a>"
        ));
        let node = (0..document.nodes.len())
            .find(|&id| document.name(id) == "a")
            .unwrap();
        let mut links = Links::new(
            &document,
            vec![LinkBox {
                node,
                rect: [20.0, 100.0, 80.0, 22.0],
                hover_color: None,
            }],
            "https://trueos.eu/apps",
        );
        let mut viewport = Viewport::default();
        viewport.resize(200, 100);
        viewport.set_document(200, 400);
        viewport.scroll_by(0.0, 80.0);
        links.button(Some(1), true, 30.0, 30.0, &viewport);
        assert_eq!(
            links.button(Some(1), false, 30.0, 30.0, &viewport),
            Some(LinkAction::InstallApp {
                name: "calculator".into()
            })
        );
        for rejected in [
            format!("http://trueos.eu/apps/calculator.bp§§{hash}"),
            format!("https://cdn.trueos.eu/apps/calculator.bp§§{hash}"),
            format!("https://trueos.eu/apps/nested/calculator.bp§§{hash}"),
            format!("https://trueos.eu/apps/calculator.exe§§{hash}"),
            format!("https://trueos.eu/apps/calculator.bp§§{}x", &hash[..63]),
            format!("https://trueos.eu/apps/../calculator.bp§§{hash}"),
            format!("https://trueos.eu/apps/calculator.bp§§{hash}?download=1"),
        ] {
            assert!(published_app_name(&rejected).is_none(), "{rejected}");
        }
    }

    #[test]
    fn click_resolves_base_relative_url_and_releases_only_once() {
        let (mut links, viewport) = fixture("../page?q=1&amp;x=2#part");
        assert!(links.button(Some(1), true, 30.0, 45.0, &viewport).is_none());
        let target = links.button(Some(1), false, 30.0, 45.0, &viewport).unwrap();
        assert_eq!(
            target,
            LinkAction::Navigate("https://assets.test/page?q=1&x=2".into())
        );
        let LinkAction::Navigate(url) = target else {
            panic!("ordinary links should navigate");
        };
        assert_eq!(
            startup_url(&launch_script(&url).unwrap()).unwrap(),
            Some(url)
        );
        assert!(
            links
                .button(Some(1), false, 30.0, 45.0, &viewport)
                .is_none()
        );
    }

    #[test]
    fn titled_link_exposes_its_visible_tooltip_anchor() {
        let document = rp5::parse(
            "<a href='/app.bp' title='SHA-256 abc123'>app.bp</a>",
        );
        let node = (0..document.nodes.len())
            .find(|&id| document.name(id) == "a")
            .unwrap();
        let links = Links::new(
            &document,
            vec![LinkBox {
                node,
                rect: [20.0, 100.0, 80.0, 22.0],
                hover_color: None,
            }],
            "https://example.test/apps",
        );
        let mut viewport = Viewport::default();
        viewport.resize_with_origin(200, 100, 0, 20);
        viewport.set_document(200, 400);
        viewport.scroll_by(0.0, 80.0);
        let tooltip = links.tooltip_at(30.0, 45.0, &viewport).unwrap();
        assert_eq!(tooltip.title, "SHA-256 abc123");
        assert_eq!(tooltip.anchor, [20.0, 40.0, 80.0, 22.0]);
        assert!(links.tooltip_at(150.0, 45.0, &viewport).is_none());
    }

    #[test]
    fn chrome_drag_focus_loss_and_other_pointers_do_not_activate() {
        let (mut links, viewport) = fixture("page");
        assert!(links.at(30.0, 10.0, &viewport).is_none());
        assert!(links.at(f64::NAN, 45.0, &viewport).is_none());
        links.button(Some(1), true, 30.0, 45.0, &viewport);
        assert!(
            links
                .button(Some(2), false, 30.0, 45.0, &viewport)
                .is_none()
        );
        links.moved(Some(1), 150.0, 45.0);
        assert!(
            links
                .button(Some(1), false, 30.0, 45.0, &viewport)
                .is_none()
        );
        links.button(Some(1), true, 30.0, 45.0, &viewport);
        links.cancel();
        assert!(
            links
                .button(Some(1), false, 30.0, 45.0, &viewport)
                .is_none()
        );
    }

    #[test]
    fn unsupported_link_schemes_never_activate() {
        for href in [
            "javascript:alert(1)",
            "mailto:person@example.test",
            "http://example.test/",
            "data:text/html,hi",
        ] {
            let (mut links, viewport) = fixture(href);
            links.button(None, true, 30.0, 45.0, &viewport);
            assert!(links.button(None, false, 30.0, 45.0, &viewport).is_none());
        }
    }

    #[test]
    fn explicit_download_links_submit_url_and_optional_filename_hint() {
        let document = rp5::parse(
            "<base href='https://assets.test/files/'><a href='report.csv' download='monthly.csv'>download</a>",
        );
        let node = (0..document.nodes.len())
            .find(|&id| document.name(id) == "a")
            .unwrap();
        let mut links = Links::new(
            &document,
            vec![LinkBox {
                node,
                rect: [20.0, 100.0, 80.0, 22.0],
                hover_color: None,
            }],
            "https://example.test/index",
        );
        let mut viewport = Viewport::default();
        viewport.resize_with_origin(200, 100, 0, 20);
        viewport.set_document(200, 400);
        viewport.scroll_by(0.0, 80.0);

        links.button(None, true, 30.0, 45.0, &viewport);
        let action = links.button(None, false, 30.0, 45.0, &viewport).unwrap();
        assert_eq!(
            action,
            LinkAction::Download {
                url: "https://assets.test/files/report.csv".into(),
                filename_hint: Some("monthly.csv".into()),
            }
        );
        assert_eq!(
            download_request(&action).unwrap(),
            b"https://assets.test/files/report.csv\0monthly.csv"
        );
    }

    #[test]
    fn empty_download_attribute_has_no_hint_and_request_limits_are_reported() {
        let document = rp5::parse("<a href='https://example.test/file' download>file</a>");
        let node = (0..document.nodes.len())
            .find(|&id| document.name(id) == "a")
            .unwrap();
        assert!(has_download_attribute(&document, node));
        assert_eq!(download_hint(&document, node), None);

        let action = LinkAction::Download {
            url: "https://example.test/file".into(),
            filename_hint: None,
        };
        assert_eq!(
            download_request(&action).unwrap(),
            b"https://example.test/file\0"
        );
        assert!(
            download_request(&LinkAction::Download {
                url: "x".repeat(4097),
                filename_hint: None,
            })
            .is_err()
        );
        assert!(
            download_request(&LinkAction::Download {
                url: "https://example.test/".into(),
                filename_hint: Some("x".repeat(513)),
            })
            .is_err()
        );
    }

    #[test]
    fn no_startup_url_is_idle_and_scripts_accept_exactly_one_navigation() {
        assert_eq!(startup_url(" \n").unwrap(), None);
        assert_eq!(
            startup_url("open https://example.test/page\n").unwrap(),
            Some("https://example.test/page".into())
        );
        for script in [
            "open https://a.test/\nopen https://b.test/",
            "run something",
            "open javascript:alert(1)",
        ] {
            assert!(startup_url(script).is_err());
        }
        assert!(launch_script("https://a.test/\nopen https://b.test/").is_err());
        assert!(launch_script(&format!("https://a.test/{}", "x".repeat(4096))).is_err());
    }
}

/// Last-line protection when GET disagrees with the navigation header probe.
pub(super) fn binary_download(bytes: &[u8]) -> bool {
    bytes.starts_with(b"MZ")
        || bytes.starts_with(b"\x7fELF")
        || bytes.starts_with(b"PK\x03\x04")
        || bytes.starts_with(b"PK\x05\x06")
        || bytes.starts_with(b"7z\xbc\xaf\x27\x1c")
        || bytes.starts_with(b"\x1f\x8b")
}

#[cfg(test)]
mod binary_tests {
    use super::binary_download;
    #[test]
    fn executables_and_archives_never_enter_the_html_parser() {
        for bytes in [
            &b"MZ\x90\0installer"[..],
            b"\x7fELFbinary",
            b"PK\x03\x04archive",
            b"7z\xbc\xaf\x27\x1carchive",
            b"\x1f\x8bcompressed",
        ] {
            assert!(binary_download(bytes));
        }
        assert!(!binary_download(
            b"<!doctype html><a href='installer.exe'>Download</a>"
        ));
        assert!(!binary_download(b""));
    }
}
