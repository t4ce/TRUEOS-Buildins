#![cfg_attr(target_os = "trueos", no_std)]
#[cfg(target_os = "trueos")]
use num_traits::Float;

extern crate alloc;

use alloc::{string::{String, ToString}, vec::Vec, boxed::Box, borrow::ToOwned, format};
use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};
use alloc::collections::VecDeque;
use hashbrown::HashMap;
use trueos::ui4_scene::output_dimensions;
use trueos::ui4_winit::{Damage, Error, MenuEntry, SceneTarget};
use trueos::{logl, vshell};
use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ButtonSource, ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::platform::trueos::{ActiveEventLoopExtTrueOS, WindowExtTrueOS};
use winit::window::{Window, WindowAttributes, WindowId};

mod execution;
mod fetch;
mod browser_mcp;
mod chrome;
mod console;
mod css;
mod favicon;
mod images;
mod ide_preview;
mod video;
mod javascript;
mod javascript_dom;
mod javascript_input;
mod layout;
mod links;
mod logging;
mod render;
mod scripts;
mod resource_url;
mod selectors;
mod shellio;
mod snapshot;
mod viewport;

const CONTEXT_COPY: u8 = 1;
const CONTEXT_PASTE: u8 = 2;

fn context_copy(actions: &mut u8) {
    *actions |= CONTEXT_COPY;
}

fn context_paste(actions: &mut u8) {
    *actions |= CONTEXT_PASTE;
}

const HULL_CONTEXT_MENU: [MenuEntry<'static, u8>; 2] = [
    MenuEntry::new("Copy", context_copy),
    MenuEntry::new("Paste", context_paste),
];

#[derive(Default)]
struct Hull {
    window: Option<Box<dyn Window>>,
    target: Option<SceneTarget>,
    pending_publish: bool,
    frame_dirty: bool,
    redraw_reason: &'static str,
    frame_counter: shellio::FrameCounter,
    shingle: Option<render::ShinglePass>,
    static_scene: render::StaticScene,
    scene_dirty: bool,
    render_atlas: Option<render::RenderAtlas>,
    atlas_request: Option<render::AtlasRequest>,
    links: links::Links,
    pointer: Option<(f64, f64)>,
    tooltip: Option<links::HoverTooltip>,
    hovered_link: Option<rp5::NodeId>,
    select_menu: Option<SelectMenu>,
    layout_export: Option<layout::Export>,
    viewport: viewport::Viewport,
    shift_scroll: bool,
    download: Option<u32>,
    fetch: fetch::Client,
    ide_preview: Option<ide_preview::Watch>,
    html: Option<Vec<u8>>,
    document: Option<rp5::Document>,
    document_scroll: HashMap<rp5::NodeId, (f32, f32)>,
    /// Parsed HTML waiting for its blocking stylesheets before scripts begin.
    /// This mirrors the browser ordering that lets an early DOM measurement see
    /// the page's authored CSS rather than a zero-sized unstyled tree.
    initial_document: Option<rp5::Document>,
    css: css::Css,
    scripts: scripts::Scripts,
    javascript: Option<javascript::Runtime>,
    layout_attempted: bool,
    generation: u64,
    layout_generation: Option<u64>,
    published_generation: Option<u64>,
    images: images::Images,
    video:video::Playback,
    snapshot: snapshot::Snapshot,
    page_url: String,
    console: Option<console::Console>,
    queued_urls: VecDeque<QueuedNavigation>,
    pending_submissions: VecDeque<DownloadSubmission>,
    browser_mcp: Option<browser_mcp::Service>,
    pending_browser_actions: VecDeque<(
        String,
        trueos::tokio::sync::oneshot::Sender<Result<serde_json::Value, String>>,
        trueos::tokio::sync::oneshot::Receiver<Result<String, String>>,
    )>,
}

struct QueuedNavigation {
    url: String,
    new_shell: bool,
}

struct SelectMenu {
    select: layout::SelectBox,
    open: bool,
    opened_at: Option<crate::execution::Instant>,
    panel: Option<[f32; 4]>,
    row_height: f32,
    hovered: Option<usize>,
    open_below: bool,
}

impl SelectMenu {
    fn new(select: layout::SelectBox) -> Self {
        let row_height = (select.font_size * 1.6).max(30.0);
        Self {
            select,
            open: false,
            opened_at: None,
            panel: None,
            row_height,
            hovered: None,
            open_below: true,
        }
    }

    fn progress(&self) -> f32 {
        self.opened_at
            .map(|opened| (opened.elapsed().as_millis() as f32 / 160.0).clamp(0.0, 1.0))
            .unwrap_or(1.0)
    }
}

struct DownloadSubmission {
    url: String,
    filename_hint: Option<String>,
    future: Pin<Box<dyn Future<Output = Result<(), i32>>>>,
}

impl Hull {
    fn refresh_tooltip(&mut self) {
        let next = self
            .pointer
            .and_then(|(x, y)| self.links.tooltip_at(x, y, &self.viewport));
        if next == self.tooltip {
            return;
        }
        self.tooltip = next;
        if self.layout_export.is_some() {
            self.scene_dirty = true;
            self.frame_dirty = true;
            self.redraw_reason = "hover";
            if let Some(window) = &self.window {
                window.request_redraw();
            }
        }
    }

    fn refresh_hover(&mut self) {
        let next = self
            .pointer
            .and_then(|(x, y)| self.links.hovered_at(x, y, &self.viewport));
        if next == self.hovered_link {
            return;
        }
        self.hovered_link = next;
        if self.layout_export.is_some() {
            self.scene_dirty = true;
            self.frame_dirty = true;
            self.redraw_reason = "hover";
            if let Some(window) = &self.window {
                window.request_redraw();
            }
        }
    }

    fn mark_select_dirty(&mut self) {
        self.scene_dirty = true;
        self.frame_dirty = true;
        self.redraw_reason = "select";
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    fn select_panel_rect_for(
        &self,
        select: &layout::SelectBox,
        row_height: f32,
    ) -> Option<([f32; 4], bool)> {
        let [left, top, width, height] = self.viewport.clip_rect(select.rect)?;
        let [origin_x, origin_y, viewport_width, viewport_height] = self.viewport.content_rect();
        let (origin_x, origin_y) = (origin_x as f32, origin_y as f32);
        let max_text = select
            .labels
            .iter()
            .map(|label| layout::estimate_text_width(label, select.font_size))
            .fold(0.0_f32, f32::max);
        let panel_width = width.max(max_text + 12.0 + 18.0);
        let panel_height = select.labels.len() as f32 * row_height + 12.0;
        let x = left.clamp(
            origin_x + 4.0,
            (origin_x + viewport_width as f32 - panel_width - 4.0).max(origin_x + 4.0),
        );
        let below = top + height + 4.0;
        let max_y = origin_y + viewport_height as f32 - panel_height - 4.0;
        let (y, open_below) = if below <= max_y {
            (below, true)
        } else {
            ((top - panel_height - 4.0).max(origin_y + 4.0), false)
        };
        Some(([x, y, panel_width, panel_height], open_below))
    }

    fn open_select(&mut self, select: layout::SelectBox) -> bool {
        let mut menu = SelectMenu::new(select);
        let Some((panel, open_below)) =
            self.select_panel_rect_for(&menu.select, menu.row_height)
        else {
            return false;
        };
        menu.open = true;
        menu.opened_at = Some(crate::execution::Instant::now());
        menu.panel = Some(panel);
        menu.open_below = open_below;
        self.select_menu = Some(menu);
        self.mark_select_dirty();
        true
    }

    fn close_select(&mut self) {
        self.select_menu = None;
    }

    fn refresh_select_from_layout(&mut self, layout: &layout::Export) {
        let Some(menu) = self.select_menu.take() else {
            return;
        };
        let Some(select) = layout
            .select_boxes
            .iter()
            .find(|select| select.node == menu.select.node)
            .cloned()
        else {
            return;
        };
        let row_height = (select.font_size * 1.6).max(30.0);
        let Some((panel, open_below)) = self.select_panel_rect_for(&select, row_height) else {
            return;
        };
        let hovered = menu.hovered.filter(|&row| row < select.labels.len());
        self.select_menu = Some(SelectMenu {
            select,
            open: menu.open,
            opened_at: menu.opened_at,
            panel: Some(panel),
            row_height,
            open_below,
            hovered,
        });
    }

    fn select_animating(&self) -> bool {
        self.select_menu
            .as_ref()
            .is_some_and(|menu| menu.open && menu.progress() < 1.0)
    }

    fn dropdown_overlay(&self) -> Option<render::DropdownOverlay<'_>> {
        let menu = self.select_menu.as_ref()?;
        if !menu.open {
            return None;
        }
        let panel = menu.panel?;
        let travel = (1.0 - menu.progress()) * 10.0;
        let offset_y = if menu.open_below { -travel } else { travel };
        Some(render::DropdownOverlay {
            panel,
            labels: &menu.select.labels,
            selected: menu.select.selected,
            hovered: menu.hovered,
            font_size: menu.select.font_size,
            row_height: menu.row_height,
            offset: [0.0, offset_y],
        })
    }

    fn refresh_select_hover(&mut self) {
        let next = self.select_menu.as_ref().and_then(|menu| {
            if !menu.open {
                return None;
            }
            let panel = menu.panel?;
            let (x, y) = self.pointer?;
            let (x, y) = (x as f32, y as f32);
            if x < panel[0] || x >= panel[0] + panel[2] || y < panel[1] + 6.0
                || y >= panel[1] + panel[3] - 6.0
            {
                return None;
            }
            let row = ((y - panel[1] - 6.0) / menu.row_height).floor() as usize;
            (row < menu.select.labels.len()).then_some(row)
        });
        if let Some(menu) = &mut self.select_menu
            && menu.hovered != next
        {
            menu.hovered = next;
            self.mark_select_dirty();
        }
    }

    fn apply_select_selection(&mut self, select: &layout::SelectBox, selected: usize) {
        if let Some(document) = &mut self.document {
            for (index, &node) in select.option_nodes.iter().enumerate() {
                if let rp5::NodeKind::Element { attrs, .. } = &mut document.nodes[node].kind {
                    if index == selected {
                        if !attrs.iter().any(|attr| attr.name == "selected") {
                            attrs.push(rp5::Attribute {
                                name: "selected".into(),
                                value: String::new(),
                                namespace: None,
                                prefix: None,
                            });
                        }
                    } else {
                        attrs.retain(|attr| attr.name != "selected");
                    }
                }
            }
        }
        if let Some(&option) = select.option_nodes.get(selected)
            && let Some(javascript) = &mut self.javascript
        {
            let window_id = self
                .window
                .as_ref()
                .map_or(0, |window| window.trueos_window_id());
            javascript_input::forward(
                javascript,
                self.generation,
                serde_json::json!({
                    "kind":"__hull_dom_select",
                    "window_id":window_id,
                    "select":select.node,
                    "option":option,
                }),
            );
        }
    }

    fn select_click(&mut self, x: f64, y: f64) -> bool {
        let (x, y) = (x as f32, y as f32);
        if let Some(menu) = self.select_menu.as_ref() {
            let inside_select = self
                .viewport
                .clip_rect(menu.select.rect)
                .is_some_and(|rect| {
                    x >= rect[0] && x < rect[0] + rect[2] && y >= rect[1] && y < rect[1] + rect[3]
                });
            let row = menu.panel.and_then(|panel| {
                if x < panel[0]
                    || x >= panel[0] + panel[2]
                    || y < panel[1]
                    || y >= panel[1] + panel[3]
                {
                    return None;
                }
                let row = ((y - panel[1] - 6.0) / menu.row_height).floor();
                (row >= 0.0 && (row as usize) < menu.select.labels.len())
                    .then_some(row as usize)
            });
            if let Some(row) = row {
                let select = menu.select.clone();
                let changed = row != select.selected;
                self.close_select();
                if changed {
                    self.apply_select_selection(&select, row);
                    self.layout_attempted = false;
                }
                self.mark_select_dirty();
                return true;
            }
            self.close_select();
            self.mark_select_dirty();
            if inside_select {
                return true;
            }
            return self
                .select_at(x, y)
                .is_some_and(|select| self.open_select(select));
        }
        self.select_at(x, y)
            .is_some_and(|select| self.open_select(select))
    }

    fn select_at(&self, x: f32, y: f32) -> Option<layout::SelectBox> {
        self.layout_export.as_ref().and_then(|layout| {
            layout.select_boxes.iter().rev().find_map(|select| {
                self.viewport.clip_rect(select.rect).and_then(|rect| {
                    (x >= rect[0]
                        && x < rect[0] + rect[2]
                        && y >= rect[1]
                        && y < rect[1] + rect[3])
                        .then(|| select.clone())
                })
            })
        })
    }

    fn note_scroll(&mut self, changed: bool) -> bool {
        if !changed {
            return false;
        }
        self.links.cancel();
        self.refresh_tooltip();
        self.refresh_hover();
        self.scene_dirty = true;
        self.frame_dirty = true;
        self.redraw_reason = "scroll";
        if let Some(window) = &self.window {
            window.request_redraw();
        }
        true
    }

    fn scroll_by(&mut self, dx: f64, dy: f64) -> bool {
        let changed = self.viewport.scroll_by(dx, dy);
        self.note_scroll(changed)
    }

    fn page(&mut self, direction: i32) -> bool {
        let changed = self.viewport.page(direction);
        self.note_scroll(changed)
    }

    fn poll_browser_mcp(&mut self) {
        let mut commands = Vec::new();
        if let Some(service) = self.browser_mcp.as_mut() {
            commands = service.poll();
        }
        for command in commands {
            self.handle_browser_command(command);
        }
    }

    fn handle_browser_command(&mut self, command: browser_mcp::Command) {
        let browser_mcp::Command { name, arguments, reply } = command;
        let text = |key: &str| arguments.get(key).and_then(serde_json::Value::as_str).map(str::to_owned);
        match name.as_str() {
            "browser_state" => {
                let _ = reply.send(Ok(serde_json::json!({
                    "url":self.page_url,
                    "loading":self.page_pending(),
                    "render_generation":self.generation,
                    "document_ready":self.document.is_some(),
                })));
            }
            "browser_navigate" => {
                let Some(url) = text("url") else {
                    let _ = reply.send(Err("url is required".into()));
                    return;
                };
                match shellio::page_url(&url) {
                    Ok(url) => {
                        self.start_page(url.clone());
                        let _ = reply.send(Ok(serde_json::json!({"navigation":"started","url":url})));
                    }
                    Err(error) => { let _ = reply.send(Err(error.into())); }
                }
            }
            "browser_eval" => {
                let Some(expression) = text("expression") else {
                    let _ = reply.send(Err("expression is required".into()));
                    return;
                };
                let Some(javascript) = self.javascript.as_mut() else {
                    let _ = reply.send(Err("page JavaScript is unavailable".into()));
                    return;
                };
                let (inner_tx, inner_rx) = trueos::tokio::sync::oneshot::channel();
                if let Err(error) = javascript.evaluate_for_mcp(expression, inner_tx) {
                    crate::logging::log(logl::level::WARN, format_args!("hull: MCP eval: {error}"));
                    let _ = reply.send(Err("the active page realm is unavailable".into()));
                } else {
                    self.pending_browser_actions.push_back((String::from("browser_eval"), reply, inner_rx));
                }
            }
            "browser_snapshot" | "browser_text" | "browser_fill" | "browser_click" | "browser_submit" => {
                let expression = match name.as_str() {
                    "browser_snapshot" => {
                        let mut options = serde_json::Map::new();
                        if let Some(selector) = text("selector") { options.insert("selector".into(), selector.into()); }
                        if let Some(limit) = arguments.get("limit").and_then(serde_json::Value::as_u64) {
                            options.insert("limit".into(), limit.min(500).into());
                        }
                        format!("__hullPage.snapshot({})", serde_json::Value::Object(options))
                    }
                    "browser_text" => match text("selector") {
                        Some(selector) => format!("__hullPage.text({selector})"),
                        None => String::from("__hullPage.text()"),
                    },
                    "browser_fill" => match (text("selector"), text("value")) {
                        (Some(selector), Some(value)) => format!(
                            "__hullPage.fill({},{})",
                            serde_json::to_string(&selector).unwrap(),
                            serde_json::to_string(&value).unwrap()
                        ),
                        _ => { let _ = reply.send(Err("selector and value are required".into())); return; }
                    },
                    "browser_click" | "browser_submit" => {
                        let Some(selector) = text("selector") else {
                            let _ = reply.send(Err("selector is required".into()));
                            return;
                        };
                        format!("__hullPage.{}({})", if name == "browser_click" { "click" } else { "submit" }, serde_json::to_string(&selector).unwrap())
                    }
                    _ => unreachable!(),
                };
                let Some(javascript) = self.javascript.as_mut() else {
                    let _ = reply.send(Err("page JavaScript is unavailable".into()));
                    return;
                };
                // DOM actions need the same page-action postprocessing as eval.
                let (inner_tx, inner_rx) = trueos::tokio::sync::oneshot::channel();
                if javascript.evaluate_for_mcp(expression, inner_tx).is_err() {
                    let _ = reply.send(Err("the active page realm is unavailable".into()));
                    return;
                }
                self.pending_browser_actions.push_back((name, reply, inner_rx));
            }
            _ => { let _ = reply.send(Err("unknown Hull browser tool".into())); }
        }
    }

    fn finish_browser_actions(&mut self) {
        let mut ready = Vec::new();
        let mut pending = VecDeque::new();
        while let Some(mut action) = self.pending_browser_actions.pop_front() {
            match action.2.try_recv() {
                Ok(result) => ready.push((action.0, action.1, result)),
                Err(trueos::tokio::sync::oneshot::error::TryRecvError::Empty) => pending.push_back(action),
                Err(trueos::tokio::sync::oneshot::error::TryRecvError::Closed) => {
                    let _ = action.1.send(Err("page evaluation was lost".into()));
                }
            }
        }
        self.pending_browser_actions = pending;
        for (name, reply, response) in ready {
            let mut value = match response {
                Ok(json) => serde_json::from_str::<serde_json::Value>(&json).unwrap_or(serde_json::Value::Null),
                Err(error) => { let _ = reply.send(Err(error)); continue; }
            };
            if name == "browser_click" {
                if let Some(url) = value.get("navigate").and_then(serde_json::Value::as_str).map(str::to_owned) {
                    match shellio::page_url(&url) {
                        Ok(url) => {
                            if let Some(object) = value.as_object_mut() {
                                object.insert("navigation".into(), serde_json::Value::String(url.clone()));
                            }
                            self.start_page(url);
                        }
                        Err(error) => { let _ = reply.send(Err(error.into())); continue; }
                    }
                } else if let Some(form) = value.get("submit").cloned() {
                    match self.submit_basic_form(&form) {
                        Ok(url) => {
                            if let Some(object) = value.as_object_mut() {
                                object.insert("navigation".into(), serde_json::Value::String(url));
                            }
                        }
                        Err(error) => { if let Some(object) = value.as_object_mut() { object.insert("submit_error".into(), error.into()); } }
                    }
                }
            } else if name == "browser_submit" {
                match self.submit_basic_form(&value) {
                    Ok(url) => value = serde_json::json!({"submitted":true,"navigation":url,"form":value}),
                    Err(error) => { let _ = reply.send(Err(error)); continue; }
                }
            }
            let _ = reply.send(Ok(value));
        }
    }

    fn submit_basic_form(&mut self, form: &serde_json::Value) -> Result<String, String> {
        let method = form.get("method").and_then(serde_json::Value::as_str).unwrap_or("get");
        if !method.eq_ignore_ascii_case("get") {
            return Err(format!("form method {method} is not supported by Hull's basic form bridge; only GET is available"));
        }
        let action = form.get("action").and_then(serde_json::Value::as_str).ok_or("form action is missing")?;
        let mut url = shellio::page_url(action)?;
        let mut parsed = url::Url::parse(&url).map_err(|error| error.to_string())?;
        parsed.set_query(None);
        let fields = form.get("fields").and_then(serde_json::Value::as_object);
        if let Some(fields) = fields {
            let mut pairs = url::form_urlencoded::Serializer::new(String::new());
            for (key, value) in fields {
                pairs.append_pair(key, value.as_str().unwrap_or_default());
            }
            parsed.set_query(Some(&pairs.finish()));
        }
        url = parsed.to_string();
        self.start_page(url.clone());
        Ok(url)
    }

    fn home(&mut self) -> bool {
        let changed = self.viewport.home();
        self.note_scroll(changed)
    }

    fn end(&mut self) -> bool {
        let changed = self.viewport.end();
        self.note_scroll(changed)
    }

    fn open_link(&mut self, url: String, new_shell: bool) {
        if links::download_url(&url) {
            self.submit_download(url, None);
        } else if new_shell {
            self.launch_navigation(url);
        } else {
            self.start_page(url);
        }
    }

    fn launch_navigation(&mut self, url: String) {
        match links::launch_script(&url)
            .map_err(str::to_owned)
            .and_then(|script| {
                vshell::launch_with_destination(
                    "hull",
                    &script,
                    vshell::LaunchDestination::NewShell3,
                )
                .map_err(|code| format!("could not launch a new Hull: {code}"))
            }) {
            Ok(()) => shellio::linef(format_args!("hull: opening {url} in a new Hull")),
            Err(error) => shellio::linef(format_args!("hull: {error}")),
        }
    }

    fn launch_catalog_app(&mut self, name: String) {
        let script = format!("launch --sh3 {name}\n");
        match vshell::launch_with_destination(
            "apps",
            &script,
            vshell::LaunchDestination::Headless,
        ) {
            Ok(()) => shellio::linef(format_args!(
                "hull: AppDB will verify, download and launch {name}"
            )),
            Err(code) => shellio::linef(format_args!(
                "hull: could not start AppDB for {name} ({code})"
            )),
        }
    }

    fn submit_download(&mut self, url: String, filename_hint: Option<String>) {
        self.submit_received(url, filename_hint, None);
    }

    fn submit_received(
        &mut self,
        url: String,
        filename_hint: Option<String>,
        body: Option<Vec<u8>>,
    ) {
        if self.pending_submissions.len() >= 32 {
            shellio::line("hull: Trauma submission queue is full");
            return;
        }
        let action = links::LinkAction::Download { url, filename_hint };
        let mut request = match links::download_request(&action) {
            Ok(request) => request,
            Err(error) => {
                shellio::linef(format_args!("hull: {error}"));
                return;
            }
        };
        let links::LinkAction::Download { url, filename_hint } = action else {
            unreachable!();
        };
        let endpoint: &[u8] = if let Some(body) = body {
            request.push(0);
            request.extend_from_slice(&body);
            b"vFile:hulldownloads/received"
        } else {
            b"vFile:hulldownloads/submit"
        };
        let future =
            Box::pin(async move { trueos::async_fs::write_file(endpoint, &request).await });
        self.pending_submissions.push_back(DownloadSubmission {
            url,
            filename_hint,
            future,
        });
    }

    fn poll_download_submission(&mut self) {
        let Some(submission) = self.pending_submissions.front_mut() else {
            return;
        };
        let mut context = Context::from_waker(Waker::noop());
        let result = match submission.future.as_mut().poll(&mut context) {
            Poll::Pending => return,
            Poll::Ready(result) => result,
        };
        let submission = self.pending_submissions.pop_front().unwrap();
        match result {
            Ok(()) => shellio::linef(format_args!(
                "hull: download accepted by Trauma: {}{}",
                submission.url,
                submission
                    .filename_hint
                    .as_deref()
                    .map(|hint| format!(" as {hint}"))
                    .unwrap_or_default()
            )),
            Err(code) => shellio::linef(format_args!(
                "hull: download submission failed ({code}): {}",
                submission.url
            )),
        }
    }

    fn create_window(
        &mut self,
        event_loop: &dyn ActiveEventLoop,
    ) -> Result<(), Box<dyn core::error::Error>> {
        let (width, height) = output_dimensions().map_err(|error| format!("{error:?}"))?;
        let (frame_width, frame_height) = chrome::INITIAL_FRAME;
        let attributes = WindowAttributes::default()
            .with_surface_size(PhysicalSize::new(frame_width, frame_height))
            .with_position(PhysicalPosition::new(
                ((i64::from(width) - i64::from(frame_width)) / 2) as i32,
                ((i64::from(height) - i64::from(frame_height)) / 2) as i32,
            ));
        let window = event_loop.create_streaming_window(attributes)?;
        javascript_input::enable(window.as_ref());
        let size = window.surface_size();
        let mut target =
            SceneTarget::for_window(window.trueos_window_id(), size.width, size.height)
                .map_err(|error| format!("{error:?}"))?;
        let render_target = target.render_target();
        target
            .register_context_menu(&HULL_CONTEXT_MENU)
            .map_err(|error| format!("{error:?}"))?;
        self.target = Some(target);
        self.images.reset(render_target, self.generation);
        self.images.start_favicon(&self.page_url);
        self.viewport.resize(size.width, size.height);
        if let Some(javascript) = &mut self.javascript {
            let (width, height) = self.viewport.extent();
            javascript.update_viewport(width, height);
        }
        self.window = Some(window);
        shellio::line("hull: enter an HTTPS URL to download, parse and display it");
        shellio::line(
            "hull: scroll with wheel, arrows or Page Up/Down; Home/End; Shift+wheel pans sideways",
        );
        Ok(())
    }

    fn start_page(&mut self, url: String) {
        self.ide_preview = None;
        if let Some(operation) = self.download.take() { let _ = self.fetch.discard(operation); }
        let download = self.fetch.get_document(&url);
        match download {
            Ok(operation) => {
                if let Some(window) = &self.window {
                    javascript_input::discard(window.as_ref());
                }
                self.links = links::Links::default();
                self.tooltip = None;
                self.hovered_link = None;
                self.select_menu = None;
                self.html = None;
                self.document = None;
                self.document_scroll.clear();
                self.initial_document = None;
                self.css = css::Css::default();
                self.scripts = scripts::Scripts::default();
                self.layout_attempted = false;
                self.generation = self.generation.wrapping_add(1).max(1);
                self.layout_generation = None;
                self.published_generation = None;
                self.snapshot = snapshot::Snapshot::default();
                if let Some(target) = &self.target {
                    self.images.reset(target.render_target(), self.generation);
                    self.images.start_favicon(&url);
                }
                // A pending old frame must not publish after its assets retire.
                self.pending_publish = false;
                self.page_url = url;
                if let Some(javascript) = &mut self.javascript {
                    javascript.replace_page(self.generation, self.page_url.clone(), Vec::new());
                }
                self.download = Some(operation);
                shellio::linef(format_args!("hull: downloading {}", self.page_url));
            }
            Err(code) => {
                shellio::linef(format_args!("hull: download start failed: {code}"));
            }
        }
    }

    fn poll_javascript_input(&mut self) {
        let Some(window) = &self.window else {
            return;
        };
        // Drain remaining copies: raw routed records are authoritative. Standard
        // keyboard/pointer callbacks continue to drive Hull's existing UI only.
        let events = javascript_input::drain(window.as_ref());
        if let Some(javascript) = &mut self.javascript {
            for event in events {
                javascript_input::forward(javascript, self.generation, event);
            }
        }
    }

    fn poll_console(&mut self, event_loop: &dyn ActiveEventLoop) {
        let Some(console) = &mut self.console else {
            return;
        };
        console.set_page_url(&self.page_url);
        let sync_key = (
            self.generation,
            self.scripts.sources.len(),
            self.document.is_some(),
        );
        if console.scripts_sync_key() != sync_key {
            let summaries = self
                .scripts
                .sources
                .iter()
                .map(|source| console::ScriptSummary {
                    origin: source.origin.clone(),
                    kind: source.kind.clone(),
                    inline_bytes: source.bytes.as_ref().map(Vec::len),
                    node_count: source.nodes.len(),
                })
                .collect();
            console.set_scripts(sync_key, &self.page_url, summaries);
        }
        let commands = match console.poll() {
            Ok(commands) => commands,
            Err(error) => {
                crate::logging::log(logl::level::ERROR, format_args!("hull: console: {error}"));
                event_loop.exit();
                return;
            }
        };
        for command in commands {
            match command {
                console::Command::Url(url) if self.queued_urls.len() < 16 => {
                    self.queued_urls.push_back(QueuedNavigation {
                        url,
                        new_shell: false,
                    })
                }
                console::Command::Url(_) => shellio::line("hull: URL queue is full"),
                console::Command::Scripts => self.list_scripts(),
                console::Command::Run | console::Command::Script(_)
                    if self.document.is_none()
                        || self.download.is_some()
                        || !self.queued_urls.is_empty() =>
                {
                    shellio::line(
                        "hull: wait for the page to finish loading before running scripts",
                    );
                }
                console::Command::Run => {
                    let result = self
                        .javascript
                        .as_mut()
                        .ok_or("JavaScript is unavailable")
                        .and_then(|js| js.run());
                    match result {
                        Ok(()) => shellio::line("hull: page scripts requested"),
                        Err(error) => shellio::linef(format_args!("hull: {error}")),
                    }
                }
                console::Command::Script(source) => {
                    let result = self
                        .javascript
                        .as_mut()
                        .ok_or("JavaScript is unavailable")
                        .and_then(|js| js.execute_pasted(source));
                    if let Err(error) = result {
                        shellio::linef(format_args!("hull: {error}"));
                    }
                }
                console::Command::Exit => {
                    event_loop.exit();
                    break;
                }
            }
        }
    }

    fn list_scripts(&self) {
        if self.document.is_none() {
            shellio::line("hull: no page is loaded");
            return;
        }
        shellio::linef(format_args!(
            "hull: {} collected script sources — {}",
            self.scripts.sources.len(),
            self.page_url
        ));
        for (index, source) in self.scripts.sources.iter().enumerate() {
            let kind = &source.kind;
            if let Some(bytes) = &source.bytes {
                shellio::linef(format_args!(
                    "  {}: inline nodes={:?} type={} bytes={} {}",
                    index + 1,
                    source.nodes,
                    kind,
                    bytes.len(),
                    source.origin
                ));
            } else {
                shellio::linef(format_args!(
                    "  {}: external nodes={:?} type={} loader-owned {}",
                    index + 1,
                    source.nodes,
                    kind,
                    source.origin
                ));
            }
        }
        shellio::line(
            "hull: page scripts use bounded source loading before layout; :paste runs your own source with :end",
        );
    }

    fn page_pending(&self) -> bool {
        self.download.is_some()
            || self
                .javascript
                .as_ref()
                .is_some_and(|js| js.is_initializing(self.generation))
            || (self.html.is_some() && self.document.is_none())
            || self.css.is_pending()
            || (self.document.is_some()
                && (!self.layout_attempted
                    || self
                        .layout_generation
                        .is_some_and(|generation| self.published_generation != Some(generation))))
    }

    fn poll_download(&mut self) {
        let Some(operation) = self.download else {
            return;
        };
        match self.fetch.result_len(operation) {
            Err(-8) => return, // Kernel operation is still pending.
            Err(code) => crate::logging::log(
                logl::level::ERROR,
                format_args!("hull: download failed: {code}"),
            ),
            Ok(len) if len > 4 * 1024 * 1024 => crate::logging::log(
                logl::level::ERROR,
                format_args!("hull: HTML exceeds 4 MiB page budget"),
            ),
            Ok(_) => {
                match self.fetch.status(operation) {
                    Ok(status) if (200..300).contains(&status) => {}
                    Ok(status) => {
                        crate::logging::log(
                            logl::level::ERROR,
                            format_args!("hull: download failed: HTTP status {status}"),
                        );
                        let _ = self.fetch.discard(operation);
                        self.download = None;
                        return;
                    }
                    Err(code) => {
                        crate::logging::log(
                            logl::level::ERROR,
                            format_args!("hull: download status failed: {code}"),
                        );
                        let _ = self.fetch.discard(operation);
                        self.download = None;
                        return;
                    }
                }
                // Metadata must precede the final body read, which consumes
                // the operation. All document resources inherit this base.
                let response_url = self.fetch.final_url(operation)
                    .and_then(|url| resource_url::document_response_url(&url));
                let response_url = match response_url {
                    Ok(url) => url,
                    Err(code) => {
                        crate::logging::log(logl::level::ERROR, format_args!("hull: response URL unavailable: {code}"));
                        let _ = self.fetch.discard(operation);
                        self.download = None;
                        return;
                    }
                };
                if self.page_url != response_url {
                    self.page_url = response_url;
                    self.images.start_favicon(&self.page_url);
                }
                match self.fetch.read(operation) {
                Ok(bytes) => {
                    crate::logging::log(
                        logl::level::INFO,
                        format_args!("hull: downloaded {} bytes={}", self.page_url, bytes.len()),
                    );
                    if links::binary_download(&bytes) {
                        // Undeclared binary responses are handed off with their received bytes.
                        // Never feed executable/archive payloads to the HTML parser.
                        let _ = self.fetch.discard(operation);
                        self.download = None;
                        self.submit_received(self.page_url.clone(), None, Some(bytes));
                        return;
                    }
                    self.ide_preview = ide_preview::Watch::from_page(&self.page_url, &bytes);
                    let document = rp5::parse(&String::from_utf8_lossy(&bytes));
                    crate::logging::log(
                        logl::level::INFO,
                        format_args!(
                            "hull: rp5 parsed nodes={} errors={}",
                            document.nodes.len(),
                            document.errors.len(),
                        ),
                    );
                    self.scripts.extract(&document, &self.page_url);
                    if self.javascript.is_some() {
                        // Stylesheets block document scripts. Collect them first
                        // so geometry queries made during initialization see the
                        // page styles that positioned the element being measured.
                        self.css.parse_document(&document, &self.page_url);
                        self.initial_document = Some(document);
                    } else {
                        self.css.parse_document(&document, &self.page_url);
                        self.images.collect_favicon(&document, &self.page_url);
                        self.document = Some(document);
                    }
                    self.html = Some(bytes);
                }
                Err(code) => crate::logging::log(
                    logl::level::ERROR,
                    format_args!("hull: download read failed: {code}"),
                ),
                }
            }
        }
        let _ = self.fetch.discard(operation);
        self.download = None;
    }
}

impl Drop for Hull {
    fn drop(&mut self) {
        if let Some(operation) = self.download.take() {
            let _ = self.fetch.discard(operation);
        }
    }
}

impl ApplicationHandler for Hull {
    fn about_to_wait(&mut self, event_loop: &dyn ActiveEventLoop) {
        if let Some(result) = self.atlas_request.as_mut().and_then(render::AtlasRequest::poll) {
            self.atlas_request = None;
            match result {
                Ok(atlas) => {
                    self.render_atlas = Some(atlas);
                    self.layout_attempted = false;
                }
                Err(error) => crate::logging::log(
                    logl::level::WARN,
                    format_args!("hull: render atlas: {error}"),
                ),
            }
        }
        let mut context_actions = 0u8;
        if let Some(target) = &mut self.target {
            if let Err(error) = target.pump_context_menu(&HULL_CONTEXT_MENU, &mut context_actions) {
                crate::logging::log(
                    logl::level::ERROR,
                    format_args!("hull: context menu: {error:?}"),
                );
            }
        }
        if context_actions & CONTEXT_COPY != 0
            && let Some(javascript) = &self.javascript
        {
            javascript.context_copy();
        }
        if context_actions & CONTEXT_PASTE != 0
            && let Some(javascript) = &self.javascript
        {
            javascript.context_paste();
        }
        self.poll_javascript_input();
        self.poll_browser_mcp();
        self.finish_browser_actions();
        if let Some(javascript) = &mut self.javascript {
            let reports=javascript.poll();
            for message in self.video.poll(javascript) {
                shellio::line(&message);
            }
            for report in reports {
                match report {
                    javascript::Report::Resource {
                        generation,
                        url,
                        status,
                        detail,
                    } => {
                        if generation == self.generation {
                            shellio::linef(format_args!("hull: resource {status} {url} {detail}"));
                        }
                    }
                    javascript::Report::Online => crate::logging::log(
                        logl::level::INFO,
                        format_args!("hull: QuickJS task online; initial page budget=250ms"),
                    ),
                    javascript::Report::Page {
                        generation,
                        sources,
                    } => crate::logging::log(
                        logl::level::INFO,
                        format_args!("hull: QuickJS page={generation} stored={sources}"),
                    ),
                    javascript::Report::Evaluated {
                        generation,
                        origin,
                        node,
                        result,
                    } => match result {
                        Ok(()) => crate::logging::log(
                            logl::level::INFO,
                            format_args!(
                                "hull: QuickJS page={generation} node={node} evaluated={origin}"
                            ),
                        ),
                        Err(error) => {
                            shellio::linef(format_args!("[error] node={node} {origin}: {error}"));
                            crate::logging::log(
                                logl::level::ERROR,
                                format_args!(
                                    "hull: QuickJS page={generation} node={node} {origin}: {error}"
                                ),
                            );
                        }
                    },
                    javascript::Report::Skipped {
                        generation,
                        origin,
                        reason,
                    } => {
                        shellio::linef(format_args!("hull: skipped {origin}: {reason}"));
                        crate::logging::log(
                            logl::level::INFO,
                            format_args!("hull: QuickJS page={generation} {origin}: {reason}"),
                        );
                    }
                    javascript::Report::JobError { generation, error } => {
                        shellio::linef(format_args!("[error] JavaScript job: {error}"));
                        crate::logging::log(
                            logl::level::ERROR,
                            format_args!("hull: QuickJS page={generation} job: {error}"),
                        );
                    }
                    javascript::Report::Input {
                        generation,
                        kind,
                        result,
                    } => {
                        if let Err(error) = result {
                            shellio::linef(format_args!("[error] input={kind}: {error}"));
                            crate::logging::log(
                                logl::level::ERROR,
                                format_args!(
                                    "hull: QuickJS page={generation} input={kind}: {error}"
                                ),
                            );
                        }
                    }
                    javascript::Report::Console { generation, batch } => {
                        if generation == self.generation {
                            for message in batch.messages {
                                shellio::linef(format_args!(
                                    "[{}] {}",
                                    message.level.as_str(),
                                    message.text
                                ));
                            }
                            if batch.dropped != 0 {
                                shellio::linef(format_args!(
                                    "[warn] console dropped {} messages",
                                    batch.dropped
                                ));
                            }
                        }
                    }
                    javascript::Report::Pasted { generation, result } => {
                        if generation == self.generation {
                            match result {
                                Ok(()) => shellio::line("hull: pasted script completed"),
                                Err(error) => {
                                    shellio::linef(format_args!("[error] pasted script: {error}"))
                                }
                            }
                        }
                    }
                    javascript::Report::Initialized {
                        generation,
                        capped,
                        remaining_sources,
                    } => {
                        if generation == self.generation {
                            shellio::linef(format_args!(
                                "hull: initial JavaScript {} ({} sources left); render snapshot captured",
                                if capped { "capped" } else { "finished" },
                                remaining_sources
                            ));
                        }
                    }
                    javascript::Report::BudgetExhausted { generation } => {
                        if generation == self.generation {
                            shellio::line(
                                "hull: page JavaScript execution budget exhausted (250ms total)",
                            );
                        }
                    }
                }
            }
            if let Some(document) = javascript.take_initial_document(self.generation) {
                // The live page can add stylesheet links while it initializes.
                // Re-collect from the frozen DOM so those sheets participate in
                // the rendered frame and in later geometry queries.
                self.css = css::Css::default();
                self.css.parse_document(&document, &self.page_url);
                self.images.collect_favicon(&document, &self.page_url);
                self.document = Some(document);
            }
            if let Some(live) = javascript.take_live_document(self.generation) {
                self.document = Some(live.document);
                self.document_scroll = live.scroll;
                self.css.refresh_inline(self.document.as_ref().unwrap());
                self.images.collect_favicon(
                    self.document.as_ref().unwrap(),
                    &self.page_url,
                );
                self.layout_attempted = false;
            }
        }
        self.poll_console(event_loop);
        self.poll_download_submission();
        self.poll_download();
        if !self.page_pending() && self.ide_preview.as_mut().is_some_and(|watch| watch.poll()) {
            self.start_page(self.page_url.clone());
        }
        self.css.poll_downloads();
        if self.initial_document.is_some() && !self.css.is_pending() {
            self.css.freeze();
            if let Some(javascript) = &mut self.javascript {
                // The final stylesheet view below is a distinct revision even
                // though it belongs to the same navigation.
                let revision = self.generation.saturating_mul(2).max(1);
                javascript.set_css_snapshot(self.css.snapshot(revision));
                let (width, height) = self.viewport.extent();
                javascript.update_viewport(width, height);
            }
            if let Some(document) = self.initial_document.take() {
                if let Some(javascript) = &mut self.javascript {
                    javascript.begin_page(
                        self.generation,
                        self.page_url.clone(),
                        self.scripts.sources.clone(),
                        document,
                    );
                } else {
                    self.document = Some(document);
                }
            }
        }
        if self.layout_attempted
            && self.layout_export.as_ref().is_some_and(|layout| {
                layout
                    .animation_end_ms
                    .is_some_and(|end| self.css.animation_time_ms() < end)
            })
        {
            // Paint-only CSS keyframes share the retained DOM. The next pass
            // changes only the animated shingles' color and clipping, just
            // like the viewport pass used by scrolling.
            self.layout_attempted = false;
        }
        // Images and persistence can only begin after this navigation's initial
        // layout and text have successfully published. Neither gates navigation.
        if self.images.poll() {
            self.layout_attempted = false;
        }
        if self.published_generation == Some(self.generation) {
            self.snapshot.poll();
        }
        if !self.layout_attempted && self.document.is_some() && !self.css.is_pending() {
            self.layout_attempted = true;
            self.css.freeze();
            if let Some(javascript) = &self.javascript {
                let revision = self.generation.saturating_mul(2).saturating_add(1);
                javascript.set_css_snapshot(self.css.snapshot(revision));
            }
            if let Some(javascript) = &mut self.javascript {
                let (width, height) = self.viewport.extent();
                javascript.update_viewport(width, height);
            }
            let started = crate::execution::Instant::now();
            let result = layout::compute_for_render_with_scroll(
                self.document.as_ref().unwrap(),
                &self.css,
                self.viewport.extent(),
                &self.document_scroll,
            )
            .map_err(|error| error.to_string())
            .and_then(|mut layout| {
                crate::logging::log(
                    logl::level::INFO,
                    format_args!(
                        "hull: layout complete boxes={} images={} elapsed_ms={}",
                        layout.line_rects.len(),
                        layout.image_boxes.len(),
                        started.elapsed().as_millis()
                    ),
                );
                let prior = (self.layout_generation == Some(self.generation))
                    .then(|| self.viewport.offset())
                    .unwrap_or((0.0, 0.0));
                self.viewport
                    .set_document(layout.line_extent.0, layout.line_extent.1);
                if prior != (0.0, 0.0) {
                    self.viewport.scroll_by(prior.0 as f64, prior.1 as f64);
                }
                self.images.collect(
                    self.document.as_ref().unwrap(),
                    &self.page_url,
                    layout.image_boxes.clone(),
                );
                let scene_images = self.images.scene_images();
                let image_sources: Vec<_> = scene_images
                    .iter()
                    .map(|image| render::ImageSource {
                        window: image.window,
                        ticket: image.ticket,
                        width: image.size.0,
                        height: image.size.1,
                    })
                    .collect();
                let atlas_runs: Vec<_> = layout
                    .text_runs
                    .iter()
                    .chain(&layout.tooltip_runs)
                    .cloned()
                    .collect();
                let needs_atlas = self.render_atlas.as_ref()
                    .is_none_or(|atlas| {
                        !atlas.covers_runs(&atlas_runs)
                            || !atlas.covers_images(&image_sources)
                    });
                if needs_atlas && self.atlas_request.is_none() {
                    match render::RenderAtlas::request(&atlas_runs, &image_sources) {
                        Ok(request) => self.atlas_request = Some(request),
                        Err(error) => crate::logging::log(
                            logl::level::WARN,
                            format_args!("hull: render atlas request: {error}"),
                        ),
                    }
                }
                self.refresh_select_from_layout(&layout);
                self.static_scene = {
                    let dropdown = self.dropdown_overlay();
                    render::static_scene(
                        &layout,
                        &self.viewport,
                        self.render_atlas.as_ref(),
                        &scene_images,
                        self.tooltip.as_ref(),
                        self.hovered_link,
                        dropdown.as_ref(),
                    )
                };
                if self.static_scene.dropped != 0 {
                    crate::logging::log(
                        logl::level::WARN,
                        format_args!(
                            "hull: O1UI5 seed truncated shingles={} dropped={}",
                            self.static_scene.shingles.len(),
                            self.static_scene.dropped,
                        ),
                    );
                }
                if self.layout_generation != Some(self.generation) {
                    self.snapshot.prepare(
                        &self.page_url,
                        core::mem::take(&mut layout.svg),
                        self.javascript
                            .as_ref()
                            .map_or_else(|| "[]".into(), |js| js.storage_snapshot()),
                    );
                } else {
                    layout.svg.clear();
                }
                self.layout_generation = Some(self.generation);
                self.links = links::Links::new(
                    self.document.as_ref().unwrap(),
                    core::mem::take(&mut layout.link_boxes),
                    &self.page_url,
                );
                layout.json = String::new();
                self.layout_export = Some(layout);
                self.scene_dirty = false;
                self.tooltip = None;
                self.refresh_tooltip();
                self.refresh_hover();
                self.frame_dirty = true;
                self.redraw_reason = "layout";
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
                Ok(())
            });
            if let Err(error) = result {
                crate::logging::log(
                    logl::level::ERROR,
                    format_args!("hull: layout display failed: {error}"),
                );
            }
        }
        if self.window.is_some() && !self.page_pending() {
            if let Some(navigation) = self.queued_urls.pop_front() {
                self.open_link(navigation.url, navigation.new_shell);
            }
        }
        if self.select_animating() {
            self.scene_dirty = true;
            self.frame_dirty = true;
            if let Some(window) = &self.window {
                window.request_redraw();
            }
        }
        // ShellIO input does not wake Winit's window-event wait. Keep polling
        // cooperatively even after the current page has finished.
        trueos::vsys::sleep_ms(20);
        event_loop.set_control_flow(ControlFlow::Poll);
    }

    fn can_create_surfaces(&mut self, event_loop: &dyn ActiveEventLoop) {
        if self.window.is_none() {
            if let Err(error) = self.create_window(event_loop) {
                crate::logging::log(logl::level::ERROR, format_args!("hull: {error}"));
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &dyn ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if !self.window.as_ref().is_some_and(|window| window.id() == id) {
            return;
        }
        // A supplemental state callback must not overtake the raw input that
        // Winit already captured before issuing this callback.
        let inputs =
            javascript_input::before_supplemental(self.window.as_ref().unwrap().as_ref(), &event);
        if let Some(javascript) = &mut self.javascript {
            for input in inputs {
                javascript_input::forward(javascript, self.generation, input);
            }
        }
        let window_id = self.window.as_ref().unwrap().trueos_window_id();
        let dom_inputs = javascript_input::dom_events(window_id, &event);
        if let Some(javascript) = &mut self.javascript {
            for input in dom_inputs {
                javascript_input::forward(javascript, self.generation, input);
            }
        }
        if self.target.is_none() {
            return;
        }
        let result = match event {
            WindowEvent::CloseRequested | WindowEvent::Destroyed => {
                event_loop.exit();
                Ok(())
            }
            WindowEvent::SurfaceResized(size) => (|| {
                if size.width == 0 || size.height == 0 {
                    return Ok(());
                }
                self.pending_publish = false;
                self.links.cancel();
                self.tooltip = None;
                self.hovered_link = None;
                self.select_menu = None;
                self.frame_dirty = true;
                self.redraw_reason = "resize";
                self.viewport.resize(size.width, size.height);
                self.layout_attempted = false;
                if let Some(javascript) = &mut self.javascript {
                    let (width, height) = self.viewport.extent();
                    javascript.update_viewport(width, height);
                }
                self.frame_counter.resizing();
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
                self.target
                    .as_mut()
                    .unwrap()
                    .set_extent(size.width, size.height)
            })(),
            WindowEvent::PointerMoved {
                device_id,
                position,
                ..
            } => {
                self.links.moved(
                    device_id.map(|device| device.into_raw() as u64),
                    position.x,
                    position.y,
                );
                self.pointer = (position.x.is_finite() && position.y.is_finite())
                    .then_some((position.x, position.y));
                self.refresh_tooltip();
                self.refresh_hover();
                self.refresh_select_hover();
                Ok(())
            }
            WindowEvent::PointerButton {
                device_id,
                state,
                position,
                button: ButtonSource::Mouse(MouseButton::Left),
                ..
            } => {
                if !(state == ElementState::Pressed
                    && self.select_click(position.x, position.y))
                    && self.published_generation == Some(self.generation)
                {
                    if let Some(action) = self.links.button(
                        device_id.map(|device| device.into_raw() as u64),
                        state == ElementState::Pressed,
                        position.x,
                        position.y,
                        &self.viewport,
                    ) {
                        match action {
                            links::LinkAction::Navigate(url) => self.launch_navigation(url),
                            links::LinkAction::Download { url, filename_hint } => {
                                self.submit_download(url, filename_hint);
                            }
                            links::LinkAction::InstallApp { name } => {
                                self.launch_catalog_app(name);
                            }
                        }
                    }
                }
                Ok(())
            }
            WindowEvent::Focused(false) | WindowEvent::PointerLeft { .. } => {
                self.links.cancel();
                self.pointer = None;
                self.refresh_tooltip();
                self.refresh_hover();
                let was_open = self.select_menu.is_some();
                self.close_select();
                if was_open {
                    self.mark_select_dirty();
                }
                Ok(())
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.shift_scroll = modifiers.state().shift_key();
                Ok(())
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (mut dx, mut dy) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => {
                        (-f64::from(x) * 48.0, -f64::from(y) * 48.0)
                    }
                    MouseScrollDelta::PixelDelta(position) => (-position.x, -position.y),
                    _ => (0.0, 0.0),
                };
                if self.shift_scroll && dx == 0.0 {
                    dx = dy;
                    dy = 0.0;
                }
                self.scroll_by(dx, dy);
                Ok(())
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                match &event.logical_key {
                    Key::Named(NamedKey::Escape) => {
                        // Winit delivers Escape to the app instead of applying
                        // UI4's default close. Exit through normal Drop cleanup.
                        event_loop.exit();
                        return;
                    }
                    Key::Named(NamedKey::F5) => {
                        if !self.page_url.is_empty() { self.start_page(self.page_url.clone()); }
                    }
                    Key::Named(NamedKey::ArrowUp) => { self.scroll_by(0.0, -48.0); }
                    Key::Named(NamedKey::ArrowDown) => { self.scroll_by(0.0, 48.0); }
                    Key::Named(NamedKey::ArrowLeft) => { self.scroll_by(-48.0, 0.0); }
                    Key::Named(NamedKey::ArrowRight) => { self.scroll_by(48.0, 0.0); }
                    Key::Named(NamedKey::PageUp) => { self.page(-1); }
                    Key::Named(NamedKey::PageDown) => { self.page(1); }
                    Key::Named(NamedKey::Home) => { self.home(); }
                    Key::Named(NamedKey::End) => { self.end(); }
                    _ => {}
                }
                Ok(())
            }
            WindowEvent::RedrawRequested => (|| {
                // Moving the retained UI4 frame is compositor work. A generic
                // redraw notification does not invalidate our content.
                if !self.frame_dirty && !self.pending_publish {
                    return Ok(());
                }
                if !self.pending_publish && self.frame_dirty && self.scene_dirty {
                    let scene = self.layout_export.as_ref().map(|layout| {
                        let images = self.images.scene_images();
                        let dropdown = self.dropdown_overlay();
                        render::static_scene(
                            layout,
                            &self.viewport,
                            self.render_atlas.as_ref(),
                            &images,
                            self.tooltip.as_ref(),
                            self.hovered_link,
                            dropdown.as_ref(),
                        )
                    });
                    if let Some(scene) = scene {
                        self.static_scene = scene;
                    }
                    self.scene_dirty = false;
                }
                let window = self.window.as_ref().unwrap();
                let target = self.target.as_mut().unwrap();
                if !self.pending_publish && self.frame_dirty {
                    self.frame_counter.attempt();
                    let size = window.surface_size();
                    // The retained V2 scene draws solid paint and size-specific
                    // MicroFont coverage from Hull's O1UI5 page atlas.
                    if self.shingle.is_none() {
                        self.shingle = Some(render::ShinglePass::new().map_err(|code| {
                            if code == trueos::vgpu::ERR_BUSY {
                                Error::Busy
                            } else {
                                Error::Unknown(code)
                            }
                        })?);
                    }
                    self.shingle
                        .as_mut()
                        .unwrap()
                        .draw_scene(
                            target,
                            size.width,
                            size.height,
                            &self.static_scene.shingles,
                            self.render_atlas.as_ref(),
                        )?;
                    self.frame_counter
                        .produced(self.redraw_reason, size.width, size.height, true);
                    self.frame_dirty = false;
                    self.pending_publish = true;
                }
                window.pre_present_notify();
                let size = window.surface_size();
                self.frame_counter.publishing();
                target.publish(Damage::full(size.width, size.height))?;
                self.frame_counter.published();
                self.pending_publish = false;
                if self.layout_generation == Some(self.generation) {
                    self.published_generation = Some(self.generation);
                    self.images.published();
                }
                if self.frame_dirty {
                    window.request_redraw();
                }
                Ok(())
            })(),
            _ => Ok(()),
        };
        match result {
            Ok(()) => {}
            Err(Error::Busy) => {
                self.frame_counter.busy();
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            Err(error) => {
                crate::logging::log(logl::level::ERROR, format_args!("hull: {error:?}"));
                event_loop.exit();
            }
        }
    }
}

fn main() {
    let mut javascript = match javascript::Runtime::start() {
        Ok(runtime) => runtime,
        Err(error) => {
            crate::logging::log(
                logl::level::ERROR,
                format_args!("hull: QuickJS task initialization: {error}"),
            );
            return;
        }
    };
    javascript.enable_resource_loading();
    let mut app = Hull::default();
    app.javascript = Some(javascript);
    if let Ok(bytes) = trueos::async_fs::block_on(trueos::async_fs::read_file(b"vFile:launch")) {
        let startup = core::str::from_utf8(&bytes)
            .map_err(|_| "startup script must be UTF-8")
            .and_then(links::startup_url);
        match startup {
            Ok(Some(url)) => app.queued_urls.push_back(QueuedNavigation {
                url,
                new_shell: false,
            }),
            Ok(None) => {}
            Err(error) => {
                shellio::linef(format_args!("hull: {error}"));
            }
        }
    }
const START_PAGE_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>TRUEOS Hull</title>
<style>
  html { height: 100%; }
  body { background: #d7d7da; color: #281a31; font-family: sans-serif; margin: 0; padding: 24px; box-sizing: border-box; height: 100vh; min-height: 100vh; display: flex; flex-direction: column; align-items: center; justify-content: center; text-align: center; overflow: hidden; }
  .backdrop { position: fixed; top: 0; left: 0; width: 100vw; height: 100vh; }
  .brand-row { width: 100%; display: flex; align-items: center; justify-content: center; gap: 24px; margin-bottom: 18px; }
  .brand-row img { margin: 0; }
  .logo { width: 100%; font-size: 32px; font-weight: bold; letter-spacing: 2px; margin-bottom: 8px; }
  .os-fade { animation: os-color-fade 3s ease-in-out infinite; }
  @keyframes os-color-fade {
    0%, 100% { color: #281a31; }
    50% { color: rgb(255, 55, 255); }
  }
  .sub { width: 100%; color: #5d5266; font-size: 14px; margin-bottom: 28px; }
  form { display: flex; align-items: center; justify-content: center; }
  input[type="text"] { width: 320px; padding: 10px 14px; font-size: 15px; border: 1px solid #91869a; border-radius: 6px; background: #f3f1f5; color: #281a31; }
  select { box-sizing: border-box; width: 150px; padding: 10px 14px; font-size: 15px; margin-left: 8px; border: 1px solid #91869a; border-radius: 6px; background: #f3f1f5; color: #281a31; }
  button { padding: 10px 18px; font-size: 15px; margin-left: 8px; border: 0; border-radius: 6px; background: #6d3e85; color: #fff; cursor: pointer; }
  .links { width: 100%; display: flex; justify-content: center; gap: 20px; margin-top: 24px; font-size: 13px; color: #5d5266; }
  .links a { color: #4e2b7d; margin: 0; text-decoration: none; }
</style>
</head>
<body>
  <img class="backdrop" src="kernel:logo" width="100%" height="100%" alt="">
  <div class="brand-row">
    <img src="kernel:bgrt" width="540" height="180" alt="Firmware BGRT logo">
    <img src="kernel:intel-graphics" width="180" height="180" alt="Intel Graphics">
  </div>
  <div class="logo">True<span class="os-fade">OS</span> · HULL</div>
  <form action="https://html.duckduckgo.com/html/" method="get">
    <input type="text" name="q" placeholder="Search the web (DuckDuckGo HTML)..." autofocus>
    <select aria-label="Search provider">
      <option>Google</option>
      <option>DuckDuckGo</option>
      <option>OpenAI</option>
    </select>
    <button type="submit">Search</button>
  </form>
  <div class="links">
    <a href="https://html.duckduckgo.com/html/">DuckDuckGo HTML</a>
    <a href="https://trueos.eu/">trueos.eu</a>
  </div>
</body>
</html>
"#;

    if app.queued_urls.is_empty() {
        app.page_url = String::from("about:blank");
        let document = rp5::parse(START_PAGE_HTML);
        app.css.parse_document(&document, &app.page_url);
        app.document = Some(document);
    }
    app.console = match console::Console::start() {
        Ok(Some(console)) => Some(console),
        Ok(None) => {
            // Unattended/Text launches have no terminal lease. Use the same
            // terminal-capable destination as native hyperlink navigation;
            // the replacement instance owns both console and browser window.
            let script = app
                .queued_urls
                .front()
                .map(|navigation| format!("open {}\n", navigation.url))
                .unwrap_or_default();
            if let Err(code) = vshell::launch_with_destination(
                "hull",
                &script,
                vshell::LaunchDestination::NewShell3,
            ) {
                crate::logging::log(
                    logl::level::ERROR,
                    format_args!("hull: terminal launch failed: {code}"),
                );
            }
            return;
        }
        Err(error) => {
            crate::logging::log(
                logl::level::ERROR,
                format_args!("hull: console initialization: {error}"),
            );
            return;
        }
    };
    #[cfg(target_os = "trueos")]
    {
        let port = trueos::env::var("TRUEOS_HULL_MCP_PORT").ok().and_then(|value| value.parse::<u16>().ok());
        let slot = trueos::env::var("TRUEOS_HULL_MCP_SLOT").ok();
        let vm = trueos::env::var("TRUEOS_HULL_MCP_VM").ok().and_then(|value| value.parse::<u8>().ok());
        if let (Some(port), Some(slot), Some(vm)) = (port, slot, vm) {
            match browser_mcp::Service::start(port, slot, vm) {
                Ok(service) => {
                    crate::logging::log(
                        logl::level::INFO,
                        format_args!("hull: instance MCP enabled url=http://127.0.0.1:{port}/mcp"),
                    );
                    app.browser_mcp = Some(service);
                }
                Err(error) => crate::logging::log(
                    logl::level::ERROR,
                    format_args!("hull: instance MCP initialization failed: {error}"),
                ),
            }
        }
    }
    let result = EventLoop::new().and_then(|event_loop| event_loop.run_app(app));
    if let Err(error) = result {
        crate::logging::log(logl::level::ERROR, format_args!("hull: {error}"));
    }
}
