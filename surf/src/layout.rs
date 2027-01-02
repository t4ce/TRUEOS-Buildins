//! Typed Lightning CSS -> Taffy bridge, with token substitution before property resolution.
#[cfg(target_os = "trueos")]
use num_traits::Float;
use alloc::{string::{String, ToString}, vec::Vec, borrow::ToOwned, format, vec};
use super::css::{ClipInset, ClipValue, Css, MotionLength};
use crate::selectors::{MatchDom, matches_components};
#[path = "custom_properties.rs"]
mod custom_properties;
use custom_properties::Variables;
use lightningcss::properties::{
    Property,
    display::{Display as CssDisplay, DisplayInside, DisplayKeyword},
    font::{
        AbsoluteFontSize, FontSize as CssFontSize, LineHeight as CssLineHeight, RelativeFontSize,
    },
    size::Size as CssSize,
};
use lightningcss::values::length::{
    LengthPercentage as CssLengthPercentage, LengthPercentageOrAuto, LengthValue,
};
use rp5::{Document, NodeId as HtmlId, NodeKind};
use hashbrown::HashMap;
use core::{fmt::Write, cell::RefCell};
use crate::execution::{Duration, Instant};
use taffy::prelude::*;
use taffy::{Overflow, Point};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum FloatSide {
    #[default]
    None,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ClearSide {
    #[default]
    None,
    Left,
    Right,
    Both,
}

#[derive(Debug)]
pub(super) enum LayoutError {
    Tree(taffy::TaffyError),
    Diagnostics(serde_json::Error),
}

impl core::fmt::Display for LayoutError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Tree(error) => core::fmt::Display::fmt(error, formatter),
            Self::Diagnostics(error) => core::fmt::Display::fmt(error, formatter),
        }
    }
}

impl From<taffy::TaffyError> for LayoutError {
    fn from(error: taffy::TaffyError) -> Self { Self::Tree(error) }
}

impl From<serde_json::Error> for LayoutError {
    fn from(error: serde_json::Error) -> Self { Self::Diagnostics(error) }
}

pub(super) struct Export {
    pub json: String,
    pub svg: String,
    pub line_rects: Vec<[f32; 4]>,
    pub background_quads: Vec<BackgroundQuad>,
    pub canvas_color: [u8; 4],
    pub border_quads: Vec<BorderQuad>,
    pub button_boxes: Vec<ButtonBox>,
    pub line_extent: (u32, u32),
    pub text_runs: Vec<TextRun>,
    /// All possible link-title glyphs, retained so hover needs no new atlas upload.
    pub tooltip_runs: Vec<TextRun>,
    /// Frozen content boxes. Image completion changes paint only.
    pub image_boxes: Vec<ImageBox>,
    pub link_boxes: Vec<LinkBox>,
    pub select_boxes: Vec<SelectBox>,
    /// Union of each node's laid-out fragments, in document coordinates.
    pub node_rects: Vec<Option<[f32; 4]>>,
    /// Latest finite animation completion on the retained document timeline.
    pub animation_end_ms: Option<f32>,
    computed_styles: Vec<ComputedStyle>,
    scroll_extents: Vec<[f32; 2]>,
}

#[derive(Clone, Default)]
pub(super) struct ComputedStyle {
    values: Vec<(String, String)>,
}

impl ComputedStyle {
    pub(super) fn get(&self, name: &str) -> Option<&str> {
        self.values
            .iter()
            .find(|(property, _)| property == name)
            .map(|(_, value)| value.as_str())
    }

    pub(super) fn names(&self) -> impl Iterator<Item = &str> {
        self.values.iter().map(|(name, _)| name.as_str())
    }
}

pub(super) struct Geometry {
    pub rects: Vec<Option<[f32; 4]>>,
    pub styles: Vec<ComputedStyle>,
    pub scroll_extents: Vec<[f32; 2]>,
}

/// One uniform native line loop per diagnostic element bounding box.
#[derive(Clone, Copy, Debug)]
pub(super) struct BorderQuad {
    pub rect: [f32; 4],
    pub color: [u8; 4],
    /// Top-left, top-right, bottom-right, bottom-left; x/y in pixels.
    pub radii: [[f32; 2]; 4],
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Radius {
    pixels: f32,
    fraction: f32,
}

/// Stable document-space button bounds for native cursor feedback.
#[derive(Clone, Copy, Debug)]
pub(super) struct ButtonBox {
    pub rect: [f32; 4],
    pub border_color: [u8; 4],
}

/// Solid CSS background, in document coordinates and DOM paint order.
#[derive(Clone, Copy, Debug)]
pub(super) struct BackgroundQuad {
    pub rect: [f32; 4],
    pub color: [u8; 4],
}

/// A clickable fragment, in the same document coordinates as its paint.
#[derive(Clone, Copy, Debug)]
pub(super) struct LinkBox {
    pub node: HtmlId,
    pub rect: [f32; 4],
    /// Only painted text fragments receive hover ink; broad click boxes do not.
    pub hover_color: Option<[u8; 4]>,
}

#[derive(Clone)]
pub(super) struct SelectBox {
    pub node: HtmlId,
    pub rect: [f32; 4],
    pub option_nodes: Vec<HtmlId>,
    pub labels: Vec<String>,
    pub selected: usize,
    pub font_size: f32,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct ImageBox {
    pub node: HtmlId,
    pub rect: [f32; 4],
}

pub(super) const MAX_IMAGE_EDGE: f32 = 1024.0;
pub(super) const MAX_LARGE_IMAGE_EDGE: f32 = 4096.0;
pub(super) const MAX_LARGE_IMAGES: usize = 3;
const MAX_LAYOUT_LENGTH: f32 = 32_768.0;
const MAX_DOCUMENT_EDGE: f32 = 1_000_000.0;
// Keep each pass's phase costs on one record. Fast successful render reports
// alternate at trace; slow and failed passes always bypass that sampling.
const SLOW_LAYOUT: Duration = Duration::from_millis(10);
const LAYOUT_PHASES: [&str; 6] = ["setup", "cascade", "tree", "taffy", "text-svg", "export"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LayoutLogLevel {
    Trace,
    Info,
}

fn layout_log_level(
    elapsed: Duration,
    complete: bool,
    mut skip_next_fast: Option<&mut bool>,
) -> Option<LayoutLogLevel> {
    let slow = elapsed > SLOW_LAYOUT;
    if !slow && complete && let Some(skip_next) = skip_next_fast.as_deref_mut() {
        if *skip_next {
            *skip_next = false;
            return None;
        }
        *skip_next = true;
    }
    Some(if slow { LayoutLogLevel::Info } else { LayoutLogLevel::Trace })
}

fn emit_layout_log(
    elapsed: Duration,
    phases: &[u128; 6],
    counts: Option<(usize, usize)>,
    failed_phase: &str,
    skip_next_fast: Option<&mut bool>,
) {
    let Some(level) = layout_log_level(elapsed, counts.is_some(), skip_next_fast) else {
        return;
    };
    let level = match level {
        LayoutLogLevel::Trace => crate::logging::TRACE,
        LayoutLogLevel::Info => trueos::logl::level::INFO,
    };
    let total_ms = elapsed.as_millis();
    if let Some((boxes, images)) = counts {
        crate::logging::log(
            level,
            format_args!(
                "surf: layout setup_ms={} cascade_ms={} tree_ms={} taffy_ms={} text_svg_ms={} export_ms={} total_ms={} boxes={} images={}",
                phases[0], phases[1], phases[2], phases[3], phases[4], phases[5],
                total_ms, boxes, images,
            ),
        );
    } else {
        crate::logging::log(
            level,
            format_args!(
                "surf: layout failed_phase={} setup_ms={} cascade_ms={} tree_ms={} taffy_ms={} text_svg_ms={} export_ms={} total_ms={}",
                failed_phase,
                phases[0], phases[1], phases[2], phases[3], phases[4], phases[5],
                total_ms,
            ),
        );
    }
}

struct LayoutLog<'a> {
    started: Instant,
    phase_started: Instant,
    phase_ms: [u128; 6],
    next_phase: usize,
    elapsed: Option<Duration>,
    counts: Option<(usize, usize)>,
    skip_next_fast: Option<&'a mut bool>,
}

impl<'a> LayoutLog<'a> {
    fn new(skip_next_fast: Option<&'a mut bool>) -> Self {
        let started = Instant::now();
        Self {
            started,
            phase_started: started,
            phase_ms: [0; 6],
            next_phase: 0,
            elapsed: None,
            counts: None,
            skip_next_fast,
        }
    }

    fn phase(&mut self) {
        let now = Instant::now();
        if let Some(slot) = self.phase_ms.get_mut(self.next_phase) {
            *slot = now.duration_since(self.phase_started).as_millis();
            self.phase_started = now;
            self.next_phase += 1;
        }
    }

    fn complete(&mut self, boxes: usize, images: usize) {
        self.elapsed = Some(Instant::now().duration_since(self.started));
        self.counts = Some((boxes, images));
    }
}

impl Drop for LayoutLog<'_> {
    fn drop(&mut self) {
        let elapsed = self
            .elapsed
            .unwrap_or_else(|| Instant::now().duration_since(self.started));
        let failed_phase = LAYOUT_PHASES[self.next_phase.min(LAYOUT_PHASES.len() - 1)];
        emit_layout_log(
            elapsed,
            &self.phase_ms,
            self.counts,
            failed_phase,
            self.skip_next_fast.as_deref_mut(),
        );
    }
}

#[cfg(test)]
mod layout_log_tests {
    use super::{LayoutLogLevel, layout_log_level};
    use crate::execution::Duration;

    #[test]
    fn layout_log_escalates_above_ten_ms() {
        let ten_ms = Duration::from_millis(10);
        assert_eq!(layout_log_level(ten_ms, true, None), Some(LayoutLogLevel::Trace));
        assert_eq!(
            layout_log_level(ten_ms + Duration::from_nanos(1), true, None),
            Some(LayoutLogLevel::Info),
        );
    }

    #[test]
    fn fast_layout_logs_alternate_without_skipping_slow_or_failed_passes() {
        let fast = Duration::from_millis(2);
        let slow = Duration::from_millis(11);
        let mut skip_next = false;
        assert_eq!(
            layout_log_level(fast, true, Some(&mut skip_next)),
            Some(LayoutLogLevel::Trace),
        );
        assert!(skip_next);
        assert_eq!(
            layout_log_level(slow, true, Some(&mut skip_next)),
            Some(LayoutLogLevel::Info),
        );
        assert!(skip_next);
        assert_eq!(
            layout_log_level(fast, false, Some(&mut skip_next)),
            Some(LayoutLogLevel::Trace),
        );
        assert!(skip_next);
        assert_eq!(layout_log_level(fast, true, Some(&mut skip_next)), None);
        assert!(!skip_next);
        assert_eq!(
            layout_log_level(fast, true, Some(&mut skip_next)),
            Some(LayoutLogLevel::Trace),
        );
    }
}

// Page text grows before measurement and wrapping, independently of viewport
// pixels, physical distance units, window chrome, and the terminal font.
const INITIAL_FONT_SIZE: f32 = 11.0;
const PAGE_TEXT_SCALE: f32 = 2.0;
const DEFAULT_FONT_SIZE: f32 = INITIAL_FONT_SIZE * PAGE_TEXT_SCALE;

/// The same baseline and textLength geometry written into the SVG snapshot.
#[derive(Clone)]
pub(super) struct TextRun {
    pub text: String,
    pub x: f32,
    pub baseline_y: f32,
    pub size_px: f32,
    pub advance_px: f32,
    pub color: [u8; 4],
    /// Link owner for scene-time CSS :hover recoloring, with its computed color.
    pub link: Option<HtmlId>,
    pub hover_color: Option<[u8; 4]>,
    pub clip: Option<[f32; 4]>,
}

impl TextRun {
    /// Select the static or hover paint without changing layout or glyph coverage.
    pub(super) fn paint_color(&self, hovered_link: Option<HtmlId>) -> [u8; 4] {
        if self.link.is_some() && self.link == hovered_link {
            self.hover_color.unwrap_or(self.color)
        } else {
            self.color
        }
    }
}

// Host sandbox and layout tests read the diagnostic JSON; the device build renders with compute_for_render.
#[allow(dead_code)]
pub(super) fn compute(
    document: &Document,
    css: &Css,
    viewport: (u32, u32),
) -> Result<Export, LayoutError> {
    export(
        document,
        css,
        viewport,
        true,
        true,
        false,
        f32::INFINITY,
        &HashMap::new(),
        None,
    )
}

/// Render path: skips the diagnostic JSON, which only the host sandbox reads.
pub(super) fn compute_for_render(
    document: &Document,
    css: &Css,
    viewport: (u32, u32),
) -> Result<Export, LayoutError> {
    let mut skip_next_fast = false;
    export(
        document,
        css,
        viewport,
        false,
        true,
        false,
        css.animation_time_ms(),
        &HashMap::new(),
        Some(&mut skip_next_fast),
    )
}

pub(super) fn compute_for_render_with_scroll(
    document: &Document,
    css: &Css,
    viewport: (u32, u32),
    scroll: &HashMap<HtmlId, (f32, f32)>,
    include_svg: bool,
    skip_next_fast: &mut bool,
) -> Result<Export, LayoutError> {
    export(
        document,
        css,
        viewport,
        false,
        include_svg,
        false,
        css.animation_time_ms(),
        scroll,
        Some(skip_next_fast),
    )
}

/// Geometry bridge: lay out the live page tree without producing artifacts.
pub(super) fn compute_geometry(
    document: &Document,
    css: &Css,
    viewport: (u32, u32),
    scroll: &HashMap<HtmlId, (f32, f32)>,
) -> Result<Geometry, LayoutError> {
    export(document, css, viewport, false, false, true, css.animation_time_ms(), scroll, None)
        .map(|export| Geometry {
            rects: export.node_rects,
            styles: export.computed_styles,
            scroll_extents: export.scroll_extents,
        })
}

#[cfg(test)]
pub(super) fn compute_at(
    document: &Document,
    css: &Css,
    viewport: (u32, u32),
    animation_time_ms: f32,
) -> Result<Export, LayoutError> {
    export(
        document,
        css,
        viewport,
        false,
        true,
        false,
        animation_time_ms,
        &HashMap::new(),
        None,
    )
}

fn export(
    document: &Document,
    css: &Css,
    viewport: (u32, u32),
    diagnostics: bool,
    include_svg: bool,
    include_computed: bool,
    animation_time_ms: f32,
    scroll: &HashMap<HtmlId, (f32, f32)>,
    skip_next_fast: Option<&mut bool>,
) -> Result<Export, LayoutError> {
    let mut layout_log = LayoutLog::new(skip_next_fast);
    let calculations = RefCell::new(Vec::new());
    let match_dom = MatchDom::new(document);
    let cascade = CascadeIndex::new(
        css,
        ResolveContext {
            viewport,
            calculations: Some(&calculations),
            font_size: INITIAL_FONT_SIZE,
            root_font_size: INITIAL_FONT_SIZE,
        },
    );
    let mut cascade_scratch = CascadeScratch::default();
    let mut tree: TaffyTree<TextMeasureContext<'_>> = TaffyTree::new();
    let mut ids: Vec<Vec<NodeId>> = vec![vec![]; document.nodes.len()];
    let mut owners = HashMap::new();
    let mut inline = vec![false; document.nodes.len()];
    let mut contents = vec![false; document.nodes.len()];
    let mut floats = vec![FloatSide::None; document.nodes.len()];
    let mut clears = vec![ClearSide::None; document.nodes.len()];
    let mut hidden = vec![false; document.nodes.len()];
    let mut link_owners = vec![None; document.nodes.len()];
    let mut styles = vec![Style::default(); document.nodes.len()];
    let mut text_metrics = vec![TextMetrics::default(); document.nodes.len()];
    let mut hover_colors: Vec<Option<[u8; 4]>> = vec![None; document.nodes.len()];
    let mut atomic_select = vec![false; document.nodes.len()];
    let mut variables = vec![Variables::default(); document.nodes.len()];
    let mut root_font_size = DEFAULT_FONT_SIZE;
    let mut animation_end_ms = None;
    layout_log.phase();
    let mut pending = vec![document.root];
    while let Some(id) = pending.pop() {
        let node = &document.nodes[id];
        link_owners[id] = if document.name(id) == "a" && super::links::href(document, id).is_some()
        {
            Some(id)
        } else {
            node.parent.and_then(|parent| link_owners[parent])
        };
        let inherited = node
            .parent
            .map(|parent| text_metrics[parent])
            .unwrap_or_default();
        let mut inherited_variables = node
            .parent
            .map(|parent| variables[parent].clone())
            .unwrap_or_default();
        let mut metrics = inherited;
        // Background colors belong to the element; they are never inherited.
        metrics.background = [0; 4];
        metrics.background_specified = false;
        metrics.border_color = [0, 0, 0, 255];
        metrics.border_radii = [[Radius::default(); 2]; 4];
        inline[id] = matches!(&node.kind, NodeKind::Text(_))
            || document
                .element(id)
                .is_some_and(|(name, _, _)| default_inline(name));
        if document.name(id) == "pre" {
            metrics.whitespace = WhiteSpaceMetric::Pre;
        }
        let mut style = Style {
            display: Display::Block,
            box_sizing: BoxSizing::ContentBox,
            ..Style::default()
        };
        match &node.kind {
            NodeKind::Element { name, namespace, attrs, .. } => {
                let single_select = *namespace == rp5::Namespace::Html
                    && single_line_select(document, id, attrs);
                // Native button baseline; authored CSS below still wins.
                if name == "button"
                    || (name == "input"
                        && attrs.iter().any(|a| {
                            a.name == "type"
                                && ["button", "submit", "reset"]
                                    .iter()
                                    .any(|kind| a.value.eq_ignore_ascii_case(kind))
                        }))
                {
                    let width = LengthPercentage::from_length(3.0);
                    style.border = Rect {
                        top: width,
                        right: width,
                        bottom: width,
                        left: width,
                    };
                    metrics.background = [255; 4];
                }
                // Minimal link default; authored CSS still wins below.
                if name == "a" && attrs.iter().any(|attr| attr.name == "href") {
                    metrics.color = [0, 0, 255, 255];
                }
                if name == "video" {
                    metrics.background = [144, 238, 144, 255]; // lightgreen
                }
                let context = ResolveContext {
                    viewport,
                    calculations: Some(&calculations),
                    font_size: inherited.font_size,
                    root_font_size,
                };
                let hover_base = (link_owners[id] == Some(id)).then(|| {
                    (style.clone(), metrics, inherited_variables.clone(), inline[id], contents[id])
                });
                apply_css(
                    document,
                    id,
                    css,
                    &cascade,
                    &match_dom,
                    &mut cascade_scratch,
                    &mut style,
                    &mut metrics,
                    &mut inherited_variables,
                    context,
                    &mut inline[id],
                    &mut contents[id],
                    &mut floats[id],
                    &mut clears[id],
                    animation_time_ms,
                    &mut animation_end_ms,
                );
                if let Some((
                    mut hover_style,
                    mut hover_metrics,
                    mut hover_variables,
                    mut hover_inline,
                    mut hover_contents,
                )) = hover_base
                {
                    let mut hover_animation_end = None;
                    let mut hover_float = FloatSide::None;
                    let mut hover_clear = ClearSide::None;
                    match_dom.set_hover(Some(id));
                    apply_css(
                        document,
                        id,
                        css,
                        &cascade,
                        &match_dom,
                        &mut cascade_scratch,
                        &mut hover_style,
                        &mut hover_metrics,
                        &mut hover_variables,
                        context,
                        &mut hover_inline,
                        &mut hover_contents,
                        &mut hover_float,
                        &mut hover_clear,
                        animation_time_ms,
                        &mut hover_animation_end,
                    );
                    match_dom.set_hover(None);
                    hover_colors[id] = Some(hover_metrics.paint_color(hover_metrics.color));
                }
                if single_select {
                    atomic_select[id] = true;
                    metrics.whitespace = WhiteSpaceMetric::NoWrap;
                    contents[id] = false;
                }
                if name == "img" || name == "canvas" {
                    image_style(&mut style, attrs, viewport);
                    // A replaced element always owns its content box.
                    contents[id] = false;
                }
                if name == "html" {
                    root_font_size = metrics.font_size;
                }
                if matches!(
                    name.as_str(),
                    "head" | "script" | "style" | "meta" | "link" | "title" | "base" | "template"
                ) || attrs.iter().any(|attr| attr.name == "hidden")
                {
                    style.display = Display::None;
                }
                if hidden_by_closed_details(document, id) {
                    style.display = Display::None;
                }
                // Surf has no MathML layout engine. Avoid turning every MathML
                // token into a block; pages such as Wikipedia provide a
                // pre-rendered fallback image alongside the MathML subtree.
                if *namespace == rp5::Namespace::MathMl
                    && matches!(name.as_str(), "math" | "annotation" | "annotation-xml")
                {
                    style.display = Display::None;
                }
                if name == "img"
                    && (has_class(attrs, "mwe-math-fallback-image-inline")
                        || has_class(attrs, "mwe-math-fallback-image-display"))
                {
                    style.display = Display::Block;
                    inline[id] = true;
                    contents[id] = false;
                }
                if name == "div"
                    && *namespace == rp5::Namespace::Html
                    && !contents[id]
                    && !inline[id]
                    && !atomic_select[id]
                    && floats[id] == FloatSide::None
                    && clears[id] == ClearSide::None
                    && link_owners[id] != Some(id)
                    && !attrs.iter().any(|attr| attr.name == "id")
                    && node.parent.is_some_and(|parent| {
                        styles[parent].display == Display::Block && !inline[parent]
                    })
                    && style.display == Display::Block
                    && style.position == Position::Relative
                    && style.inset == Rect::auto()
                    && style.size == Size::auto()
                    && style.min_size == Size::auto()
                    && style.max_size == Size::auto()
                    && style.margin == Rect::zero()
                    && style.padding == Rect::zero()
                    && style.border == Rect::zero()
                    && style.overflow == (Point { x: Overflow::Visible, y: Overflow::Visible })
                    && style.aspect_ratio.is_none()
                    && !metrics.background_specified
                    && metrics.opacity >= 1.0
                    && metrics.clip.is_none()
                    && metrics.translate.is_none()
                    && metrics.border_radii == [[Radius::default(); 2]; 4]
                {
                    contents[id] = true;
                }
            }
            NodeKind::Document | NodeKind::Fragment => {
                style.size.width = Dimension::from_length(viewport.0 as f32);
            }
            _ => {}
        }
        hidden[id] =
            style.display == Display::None || node.parent.is_some_and(|parent| hidden[parent]);
        styles[id] = style;
        text_metrics[id] = metrics;
        variables[id] = inherited_variables;
        if hidden[id] {
            let mut skip = Vec::new();
            skip.extend(node.children.iter().copied());
            while let Some(desc) = skip.pop() {
                hidden[desc] = true;
                skip.extend(document.nodes[desc].children.iter().copied());
            }
        } else {
            pending.extend(node.children.iter().rev().copied());
        }
    }
    layout_log.phase();

    let mut select_infos: Vec<Option<SelectInfo>> = vec![None; document.nodes.len()];
    let mut select_descendants = vec![false; document.nodes.len()];
    for id in 0..document.nodes.len() {
        if !atomic_select[id] {
            continue;
        }
        let options = select_options(document, id);
        let labels: Vec<String> = options
            .iter()
            .map(|&option| option_label(document, option))
            .collect();
        let selected = select_selected_index(document, &options);
        let label = labels.get(selected).cloned().unwrap_or_default();
        let width_hint = select_width_hint(&labels, text_metrics[id].font_size);
        select_infos[id] = Some(SelectInfo {
            label,
            labels,
            selected,
            option_nodes: options,
            width_hint,
        });
        let mut pending: Vec<_> = document.nodes[id].children.clone();
        while let Some(child) = pending.pop() {
            select_descendants[child] = true;
            pending.extend(document.nodes[child].children.iter().copied());
        }
    }

    // Anonymous flex line boxes provide a first inline-flow implementation.
    // Word fragments retain their HTML owner while anonymous boxes stay out of the DOM.
    let mut pending = vec![(document.root, false)];
    while let Some((id, visited)) = pending.pop() {
        if !visited {
            pending.push((id, true));
            pending.extend(
                document.nodes[id]
                    .children
                    .iter()
                    .rev()
                    .map(|&child| (child, false)),
            );
            continue;
        }
        let node = &document.nodes[id];
        if select_descendants[id] {
            continue;
        }
        if atomic_select[id] {
            let info = select_infos[id].as_ref().expect("atomic select has display info");
            let tid = tree.new_leaf_with_context(
                styles[id].clone(),
                TextMeasureContext {
                    text: alloc::borrow::Cow::Borrowed(info.label.as_str()),
                    trailing_space: false,
                    metrics: text_metrics[id],
                    width_hint: info.width_hint,
                },
            )?;
            owners.insert(tid, id);
            ids[id].push(tid);
            continue;
        }
        match &node.kind {
            NodeKind::Text(text) if !hidden[id] => {
                for (text, trailing_space) in text_chunks(text, text_metrics[id].whitespace) {
                    let pre_wrap = matches!(text_metrics[id].whitespace, WhiteSpaceMetric::PreWrap);
                    let style = Style {
                        display: Display::Block,
                        flex_shrink: if pre_wrap { 1.0 } else { 0.0 },
                        // Preserved text is one leaf, unlike normal word
                        // fragments. Permit it to shrink to the line width so
                        // its measurement and output can actually wrap.
                        min_size: Size {
                            width: if pre_wrap {
                                LengthPercentageAuto::from_length(0.0)
                            } else {
                                LengthPercentageAuto::AUTO
                            },
                            height: LengthPercentageAuto::AUTO,
                        },
                        ..Style::default()
                    };
                    let tid = tree.new_leaf_with_context(
                        style,
                        TextMeasureContext {
                            text,
                            trailing_space,
                            metrics: text_metrics[id],
                            width_hint: 0.0,
                        },
                    )?;
                    owners.insert(tid, id);
                    ids[id].push(tid);
                }
            }
            NodeKind::Element { .. } | NodeKind::Document | NodeKind::Fragment => {
                let mut style = styles[id].clone();
                let mut children = Vec::new();
                let mut run = Vec::new();
                let is_line_container =
                    inline[id] && style.display == Display::Block && document.name(id) != "img";
                if is_line_container {
                    style.display = Display::Flex;
                    style.flex_wrap = FlexWrap::Wrap;
                    style.flex_shrink = 0.0;
                    style.align_items = AlignItems::START;
                    style.justify_content = text_metrics[id].align.justify();
                }
                let has_float_children = !contents[id]
                    && !is_line_container
                    && style.display == Display::Block
                    && node
                        .children
                        .iter()
                        .any(|&child| !hidden[child] && floats[child] != FloatSide::None);
                if has_float_children {
                    let mut left_floats = Vec::new();
                    let mut right_floats = Vec::new();
                    let mut flow_items = Vec::new();
                    let flush_group = |tree: &mut TaffyTree<TextMeasureContext<'_>>,
                                       children: &mut Vec<NodeId>,
                                       left_floats: &mut Vec<NodeId>,
                                       right_floats: &mut Vec<NodeId>,
                                       flow_items: &mut Vec<NodeId>,
                                       run: &mut Vec<NodeId>,
                                       metrics: TextMetrics|
                     -> Result<(), LayoutError> {
                        flush_inline_run(tree, flow_items, run, metrics, true)?;
                        if left_floats.is_empty() && right_floats.is_empty() {
                            children.extend(flow_items.drain(..));
                            return Ok(());
                        }
                        let had_flow = !flow_items.is_empty();
                        let right_only = !had_flow && left_floats.is_empty() && !right_floats.is_empty();
                        let mut row_children = Vec::new();
                        let rail_max_width = if had_flow {
                            LengthPercentageAuto::percent(0.45)
                        } else {
                            LengthPercentageAuto::AUTO
                        };
                        if !left_floats.is_empty() {
                            let rail = tree.new_with_children(
                                Style {
                                    display: Display::Flex,
                                    flex_direction: FlexDirection::Column,
                                    flex_shrink: 0.0,
                                    max_size: Size {
                                        width: rail_max_width,
                                        height: LengthPercentageAuto::AUTO,
                                    },
                                    align_items: AlignItems::START,
                                    ..Style::default()
                                },
                                left_floats,
                            )?;
                            left_floats.clear();
                            row_children.push(rail);
                        }
                        if had_flow {
                            let main_col = tree.new_with_children(
                                Style {
                                    display: Display::Block,
                                    flex_grow: 1.0,
                                    flex_shrink: 1.0,
                                    min_size: Size {
                                        width: LengthPercentageAuto::length(0.0),
                                        height: LengthPercentageAuto::AUTO,
                                    },
                                    ..Style::default()
                                },
                                flow_items,
                            )?;
                            flow_items.clear();
                            row_children.push(main_col);
                        }
                        if !right_floats.is_empty() {
                            let rail = tree.new_with_children(
                                Style {
                                    display: Display::Flex,
                                    flex_direction: FlexDirection::Column,
                                    flex_shrink: 0.0,
                                    max_size: Size {
                                        width: rail_max_width,
                                        height: LengthPercentageAuto::AUTO,
                                    },
                                    align_items: AlignItems::END,
                                    ..Style::default()
                                },
                                right_floats,
                            )?;
                            right_floats.clear();
                            row_children.push(rail);
                        }
                        let justify = if right_only {
                            JustifyContent::FLEX_END
                        } else {
                            JustifyContent::FLEX_START
                        };
                        let row = tree.new_with_children(
                            Style {
                                display: Display::Flex,
                                flex_direction: FlexDirection::Row,
                                align_items: AlignItems::START,
                                justify_content: justify,
                                ..Style::default()
                            },
                            &row_children,
                        )?;
                        children.push(row);
                        Ok(())
                    };
                    for &child in &node.children {
                        if hidden[child] {
                            continue;
                        }
                        match floats[child] {
                            FloatSide::Left => {
                                if !flow_items.is_empty() || !run.is_empty() {
                                    flush_group(
                                        &mut tree,
                                        &mut children,
                                        &mut left_floats,
                                        &mut right_floats,
                                        &mut flow_items,
                                        &mut run,
                                        text_metrics[id],
                                    )?;
                                }
                                left_floats.extend(ids[child].iter().copied());
                            }
                            FloatSide::Right => {
                                if !flow_items.is_empty() || !run.is_empty() {
                                    flush_group(
                                        &mut tree,
                                        &mut children,
                                        &mut left_floats,
                                        &mut right_floats,
                                        &mut flow_items,
                                        &mut run,
                                        text_metrics[id],
                                    )?;
                                }
                                right_floats.extend(ids[child].iter().copied());
                            }
                            FloatSide::None => {
                                let should_clear = match clears[child] {
                                    ClearSide::Both => {
                                        !left_floats.is_empty() || !right_floats.is_empty()
                                    }
                                    ClearSide::Left => !left_floats.is_empty(),
                                    ClearSide::Right => !right_floats.is_empty(),
                                    ClearSide::None => false,
                                };
                                if should_clear {
                                    flush_group(
                                        &mut tree,
                                        &mut children,
                                        &mut left_floats,
                                        &mut right_floats,
                                        &mut flow_items,
                                        &mut run,
                                        text_metrics[id],
                                    )?;
                                }
                                if inline[child] {
                                    run.extend(ids[child].iter().copied());
                                } else {
                                    flush_inline_run(
                                        &mut tree,
                                        &mut flow_items,
                                        &mut run,
                                        text_metrics[id],
                                        true,
                                    )?;
                                    flow_items.extend(ids[child].iter().copied());
                                }
                            }
                        }
                    }
                    flush_group(
                        &mut tree,
                        &mut children,
                        &mut left_floats,
                        &mut right_floats,
                        &mut flow_items,
                        &mut run,
                        text_metrics[id],
                    )?;
                } else {
                    for &child in &node.children {
                        // Flex/Grid do not create anonymous items for collapsible
                        // whitespace between elements (e.g. pretty-printed HTML).
                        if matches!(style.display, Display::Flex | Display::Grid)
                            && !is_line_container
                            && matches!(text_metrics[id].whitespace, WhiteSpaceMetric::Normal | WhiteSpaceMetric::NoWrap)
                            && matches!(&document.nodes[child].kind, NodeKind::Text(text) if text.chars().all(|c| matches!(c, ' ' | '\n' | '\r' | '\t' | '\u{000c}')))
                        {
                            continue;
                        }
                        if contents[id] || is_line_container {
                            children.extend(ids[child].iter().copied());
                        } else if style.display != Display::Block {
                            if matches!(document.nodes[child].kind, NodeKind::Text(_)) {
                                run.extend(ids[child].iter().copied());
                            } else {
                                flush_inline_run(
                                    &mut tree,
                                    &mut children,
                                    &mut run,
                                    text_metrics[id],
                                    false,
                                )?;
                                children.extend(ids[child].iter().copied());
                            }
                        } else if inline[child] {
                            run.extend(ids[child].iter().copied());
                        } else {
                            flush_inline_run(
                                &mut tree,
                                &mut children,
                                &mut run,
                                text_metrics[id],
                                style.display == Display::Block,
                            )?;
                            children.extend(ids[child].iter().copied());
                        }
                    }
                    flush_inline_run(
                        &mut tree,
                        &mut children,
                        &mut run,
                        text_metrics[id],
                        style.display == Display::Block,
                    )?;
                }
                if contents[id] {
                    ids[id] = children;
                } else {
                    let tid = tree.new_with_children(style, &children)?;
                    owners.insert(tid, id);
                    ids[id].push(tid);
                }
            }
            _ => {}
        }
    }
    layout_log.phase();
    let root = ids[document.root][0];
    let resolve_calc = |handle: *const (), basis: f32| {
        let values = calculations.borrow();
        let Some((value, viewport, font_size, root_font_size)) = (handle as usize / 8).checked_sub(1).and_then(|index| values.get(index)) else { return 0.0; };
        math_length(value, ResolveContext { viewport: *viewport, font_size: *font_size, root_font_size: *root_font_size, calculations: None }, basis).unwrap_or(0.0)
    };
    tree.compute_layout_with_measure_and_calc(
        root,
        Size {
            width: AvailableSpace::Definite(viewport.0 as f32),
            height: AvailableSpace::Definite(viewport.1 as f32),
        },
        |inputs, _, context, style| {
            taffy::compute_leaf_layout(
                inputs,
                style,
                &resolve_calc,
                |known_dimensions, available_space| {
                    let fallback = TextMetrics::default();
                    let (text, trailing_space, metrics) = context
                        .as_deref()
                        .map(|context| (context.text.as_ref(), context.trailing_space, context.metrics))
                        .unwrap_or(("", false, fallback));
                    let natural = if matches!(
                        metrics.whitespace,
                        WhiteSpaceMetric::Pre | WhiteSpaceMetric::PreWrap
                    ) {
                        text.split('\n')
                            .map(|line| estimate_text_width(line, metrics.font_size))
                            .fold(0.0, f32::max)
                    } else {
                        estimate_text_width(text, metrics.font_size)
                            + if trailing_space {
                                text_advance(metrics.font_size) as f32
                            } else {
                                0.0
                            }
                    };
                    let natural = context
                        .as_deref()
                        .map_or(natural, |context| natural.max(context.width_hint));
                    let limit =
                        known_dimensions
                            .width
                            .unwrap_or_else(|| match available_space.width {
                                AvailableSpace::Definite(width) => width,
                                AvailableSpace::MinContent => text
                                    .split_whitespace()
                                    .map(|word| estimate_text_width(word, metrics.font_size))
                                    .fold(0.0f32, f32::max),
                                AvailableSpace::MaxContent => natural,
                            });
                    let width = known_dimensions
                        .width
                        .unwrap_or(natural.min(limit.max(1.0)));
                    let height = known_dimensions.height.unwrap_or_else(|| {
                        visual_line_count(text, metrics.whitespace, width, metrics.font_size) as f32
                            * metrics.line_height.used(metrics.font_size)
                    });
                    Size { width, height }
                },
            )
        },
        &resolve_calc,
    )?;
    layout_log.phase();
    let scroll_extents = if include_computed {
        (0..document.nodes.len())
            .map(|id| {
                let clipped = styles[id].overflow.x != Overflow::Visible
                    || styles[id].overflow.y != Overflow::Visible;
                if !clipped {
                    return [0.0, 0.0];
                }
                let Some(&tid) = ids[id].first() else {
                    return [0.0, 0.0];
                };
                taffy_subtree_bounds(&tree, tid, &owners, &styles)
                    .map(|[_, _, width, height]| [
                        project_extent(width),
                        project_extent(height),
                    ])
                    .unwrap_or([0.0, 0.0])
            })
            .collect()
    } else {
        Vec::new()
    };
    let mut fragments: Vec<Vec<BoxRect>> = vec![vec![]; document.nodes.len()];
    let mut text_svg = String::new();
    let mut text_runs = Vec::new();
    let mut tooltip_runs = Vec::new();
    for (id, info) in select_infos.iter().enumerate() {
        let Some(info) = info else {
            continue;
        };
        for label in &info.labels {
            tooltip_runs.push(TextRun {
                text: label.clone(),
                x: 0.0,
                baseline_y: 0.0,
                size_px: text_metrics[id].font_size,
                advance_px: estimate_text_width(label, text_metrics[id].font_size),
                color: [220, 220, 224, 255],
                link: None,
                hover_color: None,
                clip: None,
            });
        }
    }
    let mut image_boxes = Vec::new();
    let mut link_boxes = Vec::new();
    let mut select_boxes = Vec::new();
    // A box's own background, border and text are clipped by ancestor scroll
    // containers. Its children are additionally clipped by its own overflow.
    let mut paint_clips: Vec<Option<[f32; 4]>> = vec![None; document.nodes.len()];
    let mut pending = vec![(root, 0.0f32, 0.0f32, None)];
    while let Some((tid, parent_x, parent_y, inherited_clip)) = pending.pop() {
        let box_layout = tree.layout(tid)?;
        let left = project_position(parent_x + box_layout.location.x);
        let top = project_position(parent_y + box_layout.location.y);
        let mut child_clip = inherited_clip;
        if let Some(&id) = owners.get(&tid) {
            if !hidden[id] && !contents[id] {
                fragments[id].push(BoxRect {
                    left,
                    top,
                    width: project_extent(box_layout.size.width),
                    height: project_extent(box_layout.size.height),
                });
                let clip_path = text_metrics[id].clip.map(|clip| {
                    clip_rect(clip, &fragments).unwrap_or([0.0, 0.0, 0.0, 0.0])
                });
                let paint_clip = intersect_clips(inherited_clip, clip_path);
                paint_clips[id] = paint_clip;
                if atomic_select[id] && !hidden[id]
                    && let Some(info) = &select_infos[id]
                {
                    if let Some(rect) = clip_to_rect(
                        [
                            left,
                            top,
                            project_extent(box_layout.size.width),
                            project_extent(box_layout.size.height),
                        ],
                        paint_clip,
                    ) {
                        select_boxes.push(SelectBox {
                            node: id,
                            rect,
                            option_nodes: info.option_nodes.clone(),
                            labels: info.labels.clone(),
                            selected: info.selected,
                            font_size: text_metrics[id].font_size,
                        });
                    }
                }
                if text_metrics[id].paints()
                    && (link_owners[id] == Some(id) || document.name(id) == "img")
                {
                    if let Some(node) = link_owners[id] {
                        if let Some(rect) = clip_to_rect(
                            [left, top, box_layout.size.width, box_layout.size.height],
                            paint_clip,
                        ) {
                            link_boxes.push(LinkBox {
                                node,
                                rect,
                                hover_color: None,
                            });
                        }
                        if node == id
                            && let Some(title) = document
                                .element(id)
                                .and_then(|(_, _, attrs)| {
                                    attrs.iter().find(|attr| {
                                        attr.namespace.is_none() && attr.name == "title"
                                    })
                                })
                                .map(|attr| attr.value.as_str())
                        {
                            for line in tooltip_lines(title) {
                                tooltip_runs.push(TextRun {
                                    advance_px: estimate_text_width(&line, 14.0),
                                    text: line,
                                    x: 0.0,
                                    baseline_y: 0.0,
                                    size_px: 14.0,
                                    color: [220, 220, 224, 255],
                                    link: None,
                                    hover_color: None,
                                    clip: None,
                                });
                            }
                        }
                    }
                }
                if document.name(id) == "img" && text_metrics[id].paints() {
                    let horizontal = box_layout.border.left + box_layout.padding.left;
                    let vertical = box_layout.border.top + box_layout.padding.top;
                    let raw_w = box_layout.size.width
                        - horizontal
                        - box_layout.border.right
                        - box_layout.padding.right;
                    let raw_h = box_layout.size.height
                        - vertical
                        - box_layout.border.bottom
                        - box_layout.padding.bottom;
                    let edge_cap = if (raw_w > MAX_IMAGE_EDGE || raw_h > MAX_IMAGE_EDGE)
                        && image_boxes
                            .iter()
                            .filter(|img: &&ImageBox| img.rect[2] > MAX_IMAGE_EDGE || img.rect[3] > MAX_IMAGE_EDGE)
                            .count()
                            < MAX_LARGE_IMAGES
                    {
                        MAX_LARGE_IMAGE_EDGE
                    } else {
                        MAX_IMAGE_EDGE
                    };
                    if let Some(rect) = clip_to_rect(
                        [
                            project_position(left + horizontal),
                            project_position(top + vertical),
                            raw_w.clamp(0.0, edge_cap),
                            raw_h.clamp(0.0, edge_cap),
                        ],
                        paint_clip,
                    ) {
                        image_boxes.push(ImageBox { node: id, rect });
                    }
                }
                if document.name(id) == "canvas"
                    && text_metrics[id].paints()
                    && box_layout.size.width >= 40.0
                    && box_layout.size.height >= 18.0
                {
                    let label = "Canvas Placeholder";
                    let font_size = text_metrics[id]
                        .font_size
                        .min(box_layout.size.height * 0.5)
                        .max(12.0);
                    let length = estimate_text_width(label, font_size);
                    let translate_x = translation_x(text_metrics[id].translate, &fragments);
                    let translate_y = translation_y(text_metrics[id].translate, &fragments);
                    let x = left
                        + translate_x
                        + ((box_layout.size.width - length) * 0.5).max(0.0);
                    let y = top
                        + translate_y
                        + (box_layout.size.height - font_size) * 0.5
                        + font_size * 0.8;
                    let color = text_metrics[id].paint_color([107, 122, 140, 255]);
                    if include_svg {
                        let [r, g, b, a] = color;
                        let _ = write!(
                            text_svg,
                            "<text x=\"{x}\" y=\"{y}\" font-size=\"{font_size}\" font-family=\"monospace\" fill=\"#{r:02x}{g:02x}{b:02x}\" fill-opacity=\"{}\" xml:space=\"preserve\" textLength=\"{length}\" lengthAdjust=\"spacingAndGlyphs\">{}</text>",
                            f32::from(a) / 255.0,
                            xml_escape(label)
                        );
                    }
                    text_runs.push(TextRun {
                        text: label.to_owned(),
                        x,
                        baseline_y: y,
                        size_px: font_size,
                        advance_px: length,
                        color,
                        link: None,
                        hover_color: None,
                        clip: paint_clip,
                    });
                }
                if let Some(context) = tree.get_node_context(tid) {
                    if !context.metrics.paints()
                        || !context.metrics.font_size.is_finite()
                        || context.metrics.font_size <= 0.0
                    {
                        continue;
                    }
                    let clip = paint_clip;
                    let translate_x = translation_x(context.metrics.translate, &fragments);
                    let translate_y = translation_y(context.metrics.translate, &fragments);
                    let line_height = context.metrics.line_height.used(context.metrics.font_size);
                    let (text_left, text_top) = if atomic_select[id] {
                        (
                            left + box_layout.border.left + box_layout.padding.left,
                            top + box_layout.border.top + box_layout.padding.top,
                        )
                    } else {
                        (left, top)
                    };
                    // Pixel snapping must not change the line breaks chosen
                    // during measurement (e.g. 75.6px becoming a 75px box).
                    let text_width = tree.unrounded_layout(tid).size.width;
                    for (line_index, line) in visual_lines(context, text_width).iter().enumerate() {
                        // Whitespace retains its measured advance and line
                        // boxes, but has no ink to export or submit to UI4.
                        if line.chars().all(is_css_space) {
                            continue;
                        }
                        let y = text_top
                            + translate_y
                            + line_index as f32 * line_height
                            + (line_height - context.metrics.font_size) / 2.0
                            + context.metrics.font_size * 0.8;
                        let x = text_left + translate_x;
                        let length = estimate_text_width(line, context.metrics.font_size);
                        let link = link_owners[id];
                        if let Some(node) = link_owners[id] {
                            if let Some(rect) = clip_to_rect(
                                [
                                    x,
                                    text_top + translate_y + line_index as f32 * line_height,
                                    length,
                                    line_height,
                                ],
                                paint_clip,
                            ) {
                                link_boxes.push(LinkBox {
                                    node,
                                    rect,
                                    hover_color: Some(
                                        hover_colors[node].unwrap_or_else(|| {
                                            context.metrics.paint_color(context.metrics.color)
                                        }),
                                    ),
                                });
                            }
                        }
                        let color = context.metrics.paint_color(context.metrics.color);
                        if include_svg {
                            let [r, g, b, a] = color;
                            let _ = write!(
                                text_svg,
                                "<text x=\"{x}\" y=\"{y}\" font-size=\"{}\" font-family=\"monospace\" fill=\"#{r:02x}{g:02x}{b:02x}\" fill-opacity=\"{}\" xml:space=\"preserve\" textLength=\"{length}\" lengthAdjust=\"spacingAndGlyphs\">{}</text>",
                                context.metrics.font_size,
                                f32::from(a) / 255.0,
                                xml_escape(line)
                            );
                        }
                        text_runs.push(TextRun {
                            text: line.clone(),
                            x,
                            baseline_y: y,
                            size_px: context.metrics.font_size,
                            advance_px: length,
                            color,
                            link,
                            hover_color: link.and_then(|node| hover_colors[node]),
                            clip,
                        });
                    }
                    if atomic_select[id] {
                        let chevron = "v";
                        let length = estimate_text_width(chevron, context.metrics.font_size);
                        let x = (left + box_layout.size.width - box_layout.border.right
                            - box_layout.padding.right - length + translate_x)
                            .max(text_left + translate_x);
                        let y = text_top
                            + translate_y
                            + (line_height - context.metrics.font_size) / 2.0
                            + context.metrics.font_size * 0.8;
                        let color = context.metrics.paint_color(context.metrics.color);
                        if include_svg {
                            let [r, g, b, a] = color;
                            let _ = write!(
                                text_svg,
                                "<text x=\"{x}\" y=\"{y}\" font-size=\"{}\" font-family=\"monospace\" fill=\"#{r:02x}{g:02x}{b:02x}\" fill-opacity=\"{}\" xml:space=\"preserve\" textLength=\"{length}\" lengthAdjust=\"spacingAndGlyphs\">{}</text>",
                                context.metrics.font_size,
                                f32::from(a) / 255.0,
                                xml_escape(chevron)
                            );
                        }
                        text_runs.push(TextRun {
                            text: chevron.to_owned(),
                            x,
                            baseline_y: y,
                            size_px: context.metrics.font_size,
                            advance_px: length,
                            color,
                            link: None,
                            hover_color: None,
                            clip,
                        });
                    }
                }
                child_clip = intersect_clips(
                    paint_clip,
                    overflow_clip(
                        styles[id].overflow,
                        document.name(id) == "html" || document.name(id) == "body",
                        left,
                        top,
                        project_extent(box_layout.size.width),
                        project_extent(box_layout.size.height),
                        [
                            box_layout.border.top,
                            box_layout.border.right,
                            box_layout.border.bottom,
                            box_layout.border.left,
                        ],
                    ),
                );
                let (scroll_x, scroll_y) = if styles[id].overflow.x != Overflow::Visible
                    || styles[id].overflow.y != Overflow::Visible
                {
                    scroll.get(&id).copied().unwrap_or((0.0, 0.0))
                } else {
                    (0.0, 0.0)
                };
                pending.extend(
                    tree.children(tid)?
                        .into_iter()
                        .rev()
                        .map(|child| (child, left - scroll_x, top - scroll_y, child_clip)),
                );
            }
        }
        if !owners.contains_key(&tid) {
            pending.extend(
                tree.children(tid)?
                    .into_iter()
                    .rev()
                    .map(|child| (child, left, top, child_clip)),
            );
        }
    }
    let node_rects = fragments
        .iter()
        .map(|fragments| {
            BoxRect::bounds(fragments)
                .map(|rect| [rect.left, rect.top, rect.width, rect.height])
        })
        .collect();
    let computed_styles = if include_computed {
        (0..document.nodes.len())
            .map(|id| {
                let mut style = ComputedStyle::default();
                if document.element(id).is_some() {
                    let resolved = &styles[id];
                    let metrics = text_metrics[id];
                    style.values.push((
                        "display".into(),
                        if inline[id] && resolved.display == Display::Block {
                            "inline".into()
                        } else {
                            css_display(resolved.display).into()
                        },
                    ));
                    style.values.push((
                        "position".into(),
                        css_position(resolved.position).into(),
                    ));
                    style.values.push((
                        "box-sizing".into(),
                        match resolved.box_sizing {
                            BoxSizing::BorderBox => "border-box",
                            BoxSizing::ContentBox => "content-box",
                        }
                        .into(),
                    ));
                    let overflow_x = css_overflow_value(resolved.overflow.x);
                    let overflow_y = css_overflow_value(resolved.overflow.y);
                    style
                        .values
                        .push(("overflow-x".into(), overflow_x.into()));
                    style
                        .values
                        .push(("overflow-y".into(), overflow_y.into()));
                    style.values.push((
                        "overflow".into(),
                        if overflow_x == overflow_y {
                            overflow_x.into()
                        } else {
                            format!("{overflow_x} {overflow_y}")
                        },
                    ));
                    style
                        .values
                        .push(("color".into(), css_color(metrics.paint_color(metrics.color))));
                    style.values.push((
                        "background-color".into(),
                        css_color(metrics.paint_color(metrics.background)),
                    ));
                    style.values.push((
                        "visibility".into(),
                        if metrics.visibility_hidden {
                            "hidden".into()
                        } else {
                            "visible".into()
                        },
                    ));
                    style
                        .values
                        .push(("opacity".into(), css_number(metrics.opacity)));
                    style
                        .values
                        .push(("font-size".into(), css_px(metrics.font_size)));
                    style.values.push((
                        "line-height".into(),
                        css_px(metrics.line_height.used(metrics.font_size)),
                    ));
                    style
                        .values
                        .push(("font-family".into(), "monospace".into()));
                    style
                        .values
                        .push(("font-style".into(), "normal".into()));
                    style
                        .values
                        .push(("font-variant".into(), "normal".into()));
                    style
                        .values
                        .push(("font-weight".into(), "normal".into()));
                    style
                        .values
                        .push(("direction".into(), "ltr".into()));
                    style.values.push((
                        "text-align".into(),
                        match metrics.align {
                            TextAlignMetric::Start => "start",
                            TextAlignMetric::Center => "center",
                            TextAlignMetric::End => "end",
                        }
                        .into(),
                    ));
                    if let Some(rect) = BoxRect::bounds(&fragments[id]) {
                        style
                            .values
                            .push(("width".into(), css_px(rect.width)));
                        style
                            .values
                            .push(("height".into(), css_px(rect.height)));
                    }
                    if let Some(&tid) = ids[id].first()
                        && let Ok(layout) = tree.layout(tid)
                    {
                        for (name, value) in [
                            ("padding-top", layout.padding.top),
                            ("padding-right", layout.padding.right),
                            ("padding-bottom", layout.padding.bottom),
                            ("padding-left", layout.padding.left),
                            ("border-top-width", layout.border.top),
                            ("border-right-width", layout.border.right),
                            ("border-bottom-width", layout.border.bottom),
                            ("border-left-width", layout.border.left),
                        ] {
                            style.values.push((name.into(), css_px(value)));
                        }
                    }
                    style.values.extend(variables[id].entries());
                }
                style
            })
            .collect()
    } else {
        Vec::new()
    };
    layout_log.phase();
    let mut rows = Vec::new();
    let mut rectangles = Vec::new();
    // HTML's root background paints the canvas. With a transparent root,
    // propagate the body's background instead, without painting it twice.
    let canvas_candidate = |name: &str, allow_transparent: bool| {
        (0..document.nodes.len()).find(|&id| {
            document.name(id) == name
                && !hidden[id]
                && !contents[id]
                && text_metrics[id].paints()
                && (text_metrics[id].background[3] != 0
                    || (allow_transparent && text_metrics[id].background_specified))
        })
    };
    let canvas_node = ["html", "body"].into_iter()
        .find_map(|name| canvas_candidate(name, false))
        .or_else(|| ["html", "body"].into_iter()
            .find_map(|name| canvas_candidate(name, true)));
    // Keep unstyled pages white, but preserve authored straight-alpha colors.
    // UI4 clears the leased frame to transparent and composites the canvas;
    // flattening onto white here would permanently discard desktop transparency.
    let canvas_color = canvas_node
        .map(|id| text_metrics[id].paint_color(text_metrics[id].background))
        .unwrap_or([255; 4]);
    let [r, g, b, a] = canvas_color;
    let mut background_quads = Vec::new();
    let mut border_quads = Vec::new();
    let mut button_boxes = Vec::new();
    let mut pending = vec![document.root];
    while let Some(id) = pending.pop() {
        if matches!(
            document.nodes[id].kind,
            NodeKind::Element { .. } | NodeKind::Text(_)
        ) {
            let tag = if matches!(document.nodes[id].kind, NodeKind::Text(_)) {
                "#text"
            } else {
                document.name(id)
            };
            let rect = BoxRect::bounds(&fragments[id]);
            if diagnostics {
                rows.push(serde_json::json!({"node":id,"tag":tag,"rect":rect.as_ref().map(BoxRect::json),"hidden":hidden[id],"paint_visible":!hidden[id] && text_metrics[id].paints(),"display_contents":contents[id],"text_metrics":{"font_size":text_metrics[id].font_size,"advance":text_metrics[id].font_size*6.0/11.0,"line_height":text_metrics[id].line_height.used(text_metrics[id].font_size)},"fragments":fragments[id].iter().map(BoxRect::json).collect::<Vec<_>>() }));
            }
            if text_metrics[id].paints()
                && matches!(document.nodes[id].kind, NodeKind::Element { .. })
            {
                let clip = paint_clips[id];
                let paint_color = |color| text_metrics[id].paint_color(color);
                let translate_x = translation_x(text_metrics[id].translate, &fragments);
                let translate_y = translation_y(text_metrics[id].translate, &fragments);
                if let Some(rect) = rect {
                    let Some(painted_rect) = clip_to_rect([
                        rect.left + translate_x,
                        rect.top + translate_y,
                        rect.width,
                        rect.height,
                    ], clip) else {
                        continue;
                    };
                    rectangles.push((id, painted_rect[0], painted_rect[1], painted_rect[2], painted_rect[3]));
                    if !hidden[id]
                        && !contents[id]
                        && document.element(id).is_some_and(|(tag, _, attrs)| {
                            !attrs.iter().any(|a| a.name == "disabled")
                                && (tag == "button"
                                    || (tag == "input"
                                        && attrs.iter().any(|a| {
                                            a.name == "type"
                                                && ["button", "submit", "reset"]
                                                    .iter()
                                                    .any(|kind| a.value.eq_ignore_ascii_case(kind))
                                        })))
                        })
                    {
                        button_boxes.push(ButtonBox {
                            rect: painted_rect,
                            border_color: paint_color(text_metrics[id].border_color),
                        });
                    }
                    let border = styles[id].border;
                    if [border.top, border.right, border.bottom, border.left]
                        .iter()
                        .any(|width| *width != taffy::style::LengthPercentage::from_length(0.0))
                    {
                        border_quads.push(BorderQuad {
                            rect: painted_rect,
                            color: paint_color(text_metrics[id].border_color),
                            radii: text_metrics[id].border_radii.map(|[x, y]| {
                                [
                                    x.pixels + x.fraction * rect.width,
                                    y.pixels + y.fraction * rect.height,
                                ]
                            }),
                        });
                    }
                }
                if Some(id) != canvas_node && !contents[id] && text_metrics[id].background[3] != 0 {
                    for rect in &fragments[id] {
                        let rect = [
                            rect.left + translate_x,
                            rect.top + translate_y,
                            rect.width,
                            rect.height,
                        ];
                        let rect = clip_to_rect(rect, clip);
                        let Some(rect) = rect else {
                            continue;
                        };
                        background_quads.push(BackgroundQuad {
                            rect,
                            color: paint_color(text_metrics[id].background),
                        });
                    }
                }
            }
        }
        pending.extend(document.nodes[id].children.iter().rev().copied());
    }
    let unsupported_rules = css
        .sheets
        .iter()
        .flat_map(|sheet| &sheet.rules.0)
        .filter(|rule| {
            !matches!(
                rule,
                lightningcss::rules::CssRule::Style(_)
                    | lightningcss::rules::CssRule::Import(_)
                    | lightningcss::rules::CssRule::Media(_)
                    | lightningcss::rules::CssRule::Keyframes(_)
            )
        })
        .count();
    let mut unused = alloc::collections::BTreeSet::new();
    let json = if diagnostics {
        for sheet in &css.sheets {
            unused_properties(&sheet.rules.0, &mut unused);
        }
        for (_, attribute) in &css.attributes {
            for property in attribute
                .declarations
                .declarations
                .iter()
                .chain(&attribute.declarations.important_declarations)
            {
                let name = property.property_id().name().to_owned();
                if !used_for_layout(&name) {
                    unused.insert(name);
                }
            }
        }
        serde_json::to_string_pretty(
        &serde_json::json!({"engine":"taffy","engine_version":"0.15.0","viewport":{"width":viewport.0,"height":viewport.1},"units":"layout units; non-text CSS lengths map 1:1 for compatibility; SVG uses the same numeric coordinates","page_text_scale":PAGE_TEXT_SCALE,"canvas_color":canvas_color,"default_font_size":DEFAULT_FONT_SIZE,"coordinates":"absolute layout units; right/bottom are rectangle edges, not CSS insets","text_metrics":"synthetic monospace cell metrics: advance is font-size * 6/11; normal line height equals font size; default font size is 22 layout units after page text scaling; no font shaping","limitations":["CSS animations support opacity, translateX/translateY and inset clip-path for text and solid paint; scale, other properties and transitions are not implemented","partial opacity is flattened into child paint; isolated group compositing is not implemented","text widths and wrapping use synthetic monospace metrics; no font shaping","dynamic pseudo-classes other than link :hover text color, pseudo-elements, :has and namespace selectors are not implemented","media conditions cover viewport sizes and orientation; device preference queries, named grid lines, automatic grid repetition, cascade layers and supports conditions are not implemented","inline flow uses approximate flex line boxes; nested inline boxes may wrap as a single item; no complete browser default stylesheet"],"unsupported_rule_count":unsupported_rules,"properties_not_used_for_layout":unused,"nodes":rows}),
    )?
    } else {
        String::new()
    };
    let mut document_width = viewport.0 as f32;
    let mut document_height = viewport.1 as f32;
    let mut include = |rect: [f32; 4]| {
        if rect.iter().all(|value| value.is_finite()) {
            document_width = document_width.max(rect[0] + rect[2]);
            document_height = document_height.max(rect[1] + rect[3]);
        }
    };
    for &(_, x, y, width, height) in &rectangles {
        include([x, y, width, height]);
    }
    for run in &text_runs {
        if let Some(rect) = clip_to_rect(
            [
                run.x,
                run.baseline_y - run.size_px * 0.9,
                run.advance_px,
                run.size_px * 1.15 + 1.0,
            ],
            run.clip,
        ) {
            include(rect);
        }
    }
    let line_rects: Vec<[f32; 4]> = rectangles
        .iter()
        .map(|&(_, x, y, w, h)| [x, y, w, h])
        .collect();
    let svg = if include_svg {
        let extent = project_extent(document_height);
        let mut svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" viewBox=\"0 0 {} {}\"><rect width=\"100%\" height=\"100%\" fill=\"#{r:02x}{g:02x}{b:02x}\" fill-opacity=\"{}\"/>",
            viewport.0, extent, viewport.0, extent, f32::from(a) / 255.0
        );
        for (id, left, top, width, height) in rectangles {
            let _ = write!(
                svg,
                "<rect x=\"{left}\" y=\"{top}\" width=\"{width}\" height=\"{height}\" fill=\"none\" stroke=\"magenta\" stroke-width=\"1\"><title>node {id}</title></rect>"
            );
        }
        svg.push_str(&text_svg);
        svg.push_str("</svg>\n");
        svg
    } else {
        String::new()
    };
    layout_log.phase();
    layout_log.complete(line_rects.len(), image_boxes.len());
    Ok(Export {
        json,
        svg,
        line_rects,
        background_quads,
        canvas_color,
        border_quads,
        button_boxes,
        line_extent: (
            project_extent(document_width).ceil() as u32,
            project_extent(document_height).ceil() as u32,
        ),
        text_runs,
        tooltip_runs,
        image_boxes,
        link_boxes,
        select_boxes,
        node_rects,
        animation_end_ms,
        computed_styles,
        scroll_extents,
    })
}

fn project_position(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(-MAX_DOCUMENT_EDGE, MAX_DOCUMENT_EDGE)
    } else {
        0.0
    }
}

fn project_extent(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, MAX_DOCUMENT_EDGE)
    } else {
        0.0
    }
}

/// Use CSS sizes first, HTML dimensions next, then the 300x150 replaced-element
/// fallback. These sizes never depend on downloaded pixels. Percentages remain
/// relative to the containing block. Percentage min/max constraints are projected
/// against the viewport for this bounded static image policy.
fn image_style(style: &mut Style, attrs: &[rp5::Attribute], viewport: (u32, u32)) {
    style.item_is_replaced = true;
    let attribute = |name: &str| {
        attrs
            .iter()
            .find(|attr| attr.namespace.is_none() && attr.name == name)
            .and_then(|attr| attr.value.trim().parse::<f32>().ok())
            .filter(|value| value.is_finite() && *value >= 0.0)
    };
    let width = attribute("width");
    let height = attribute("height");
    if style.aspect_ratio.is_none() {
        style.aspect_ratio =
            width
                .zip(height)
                .filter(|&(w, h)| w > 0.0 && h > 0.0)
                .map(|(w, h)| {
                    (f64::from(w) / f64::from(h))
                        .clamp(1.0 / f64::from(MAX_IMAGE_EDGE), f64::from(MAX_IMAGE_EDGE))
                        as f32
                });
    }
    if style.size.width.is_auto() {
        if let Some(width) = width {
            style.size.width = Dimension::from_length(width);
        }
    }
    if style.size.height.is_auto() {
        if let Some(height) = height {
            style.size.height = Dimension::from_length(height);
        }
    }
    style.aspect_ratio = style
        .aspect_ratio
        .filter(|ratio| ratio.is_finite() && *ratio > 0.0);
    let ratio = style
        .aspect_ratio
        .unwrap_or(2.0)
        .clamp(1.0 / MAX_IMAGE_EDGE, MAX_IMAGE_EDGE);
    if style.size.width.is_auto() && style.size.height.is_auto() {
        style.size.width = Dimension::from_length(300.0);
        style.size.height = Dimension::from_length((300.0 / ratio).min(MAX_IMAGE_EDGE));
    } else if style.size.width.is_auto() {
        if let Some(height) = style.size.height.into_option() {
            style.size.width = Dimension::from_length(
                (f64::from(height) * f64::from(ratio)).min(f64::from(f32::MAX)) as f32,
            );
        } else {
            style.aspect_ratio = Some(ratio);
        }
    } else if style.size.height.is_auto() {
        if let Some(width) = style.size.width.into_option() {
            style.size.height = Dimension::from_length(
                (f64::from(width) / f64::from(ratio)).min(f64::from(f32::MAX)) as f32,
            );
        } else {
            style.aspect_ratio = Some(ratio);
        }
    }
    // When both axes are known, fit the pair together to retain its ratio.
    if let Some((width, height)) = style
        .size
        .width
        .into_option()
        .zip(style.size.height.into_option())
    {
        let scale = (MAX_LARGE_IMAGE_EDGE / width.max(height)).min(1.0);
        style.size.width = Dimension::from_length(width * scale);
        style.size.height = Dimension::from_length(height * scale);
    }
    for dimension in [&mut style.size.width, &mut style.size.height] {
        if let Some(value) = dimension.into_option() {
            *dimension = Dimension::from_length(value.clamp(0.0, MAX_LARGE_IMAGE_EDGE));
        }
    }
    for (minimum, maximum, context) in [
        (
            &mut style.min_size.width,
            &mut style.max_size.width,
            viewport.0 as f32,
        ),
        (
            &mut style.min_size.height,
            &mut style.max_size.height,
            viewport.1 as f32,
        ),
    ] {
        *minimum = LengthPercentageAuto::from_length(
            minimum
                .resolve_to_option(context, |_, _| 0.0)
                .unwrap_or(0.0)
                .clamp(0.0, MAX_LARGE_IMAGE_EDGE),
        );
        *maximum = LengthPercentageAuto::from_length(
            maximum
                .resolve_to_option(context, |_, _| 0.0)
                .unwrap_or(MAX_LARGE_IMAGE_EDGE)
                .clamp(0.0, MAX_LARGE_IMAGE_EDGE),
        );
    }
}

#[derive(Clone, Copy)]
struct TextMetrics {
    font_size: f32,
    line_height: LineHeightMetric,
    align: TextAlignMetric,
    whitespace: WhiteSpaceMetric,
    color: [u8; 4],
    background: [u8; 4],
    background_specified: bool,
    border_color: [u8; 4],
    border_radii: [[Radius; 2]; 4],
    /// Effective opacity including the product of ancestor groups.
    opacity: f32,
    /// The nearest clip-path on this node or an ancestor.
    clip: Option<ClipRef>,
    /// A paint-only translation from this node or its nearest transformed ancestor.
    translate: Option<TranslateRef>,
    // Visibility is inherited, but a child may explicitly become visible.
    visibility_hidden: bool,
}

#[derive(Clone, Copy)]
struct ClipRef {
    owner: HtmlId,
    inset: ClipInset,
}

#[derive(Clone, Copy)]
struct TranslateRef {
    owner: HtmlId,
    x: MotionLength,
    y: MotionLength,
}

struct TextMeasureContext<'a> {
    text: alloc::borrow::Cow<'a, str>,
    trailing_space: bool,
    metrics: TextMetrics,
    width_hint: f32,
}

#[derive(Clone)]
struct SelectInfo {
    label: String,
    labels: Vec<String>,
    selected: usize,
    option_nodes: Vec<HtmlId>,
    width_hint: f32,
}

#[derive(Clone, Copy)]
enum LineHeightMetric {
    Normal,
    Number(f32),
    Absolute(f32),
}

impl LineHeightMetric {
    fn used(self, font_size: f32) -> f32 {
        match self {
            Self::Normal => font_size,
            Self::Number(value) => font_size * value,
            Self::Absolute(value) => value,
        }
    }
}

impl Default for TextMetrics {
    fn default() -> Self {
        Self {
            font_size: DEFAULT_FONT_SIZE,
            line_height: LineHeightMetric::Normal,
            align: TextAlignMetric::Start,
            whitespace: WhiteSpaceMetric::Normal,
            color: [0, 0, 0, 255],
            background: [0; 4],
            background_specified: false,
            border_color: [0, 0, 0, 255],
            border_radii: [[Radius::default(); 2]; 4],
            opacity: 1.0,
            clip: None,
            translate: None,
            visibility_hidden: false,
        }
    }
}

impl TextMetrics {
    fn paints(self) -> bool {
        self.opacity > 0.0 && !self.visibility_hidden
    }

    fn paint_color(self, color: [u8; 4]) -> [u8; 4] {
        let alpha = (f32::from(color[3]) * self.opacity.clamp(0.0, 1.0) + 0.5) as u8;
        [color[0], color[1], color[2], alpha]
    }
}

pub(super) fn tooltip_lines(title: &str) -> Vec<String> {
    let title = title.trim();
    if title.is_empty() {
        return Vec::new();
    }
    if let Some(hash) = title.strip_prefix("SHA-256 ") {
        return vec!["SHA-256".to_owned(), hash.to_owned()];
    }

    let mut lines = Vec::new();
    let mut line = String::new();
    for word in title.split_whitespace() {
        if !line.is_empty() && line.len() + 1 + word.len() > 56 {
            lines.push(core::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
        while line.len() > 64 {
            let split = line
                .char_indices()
                .take_while(|(index, _)| *index <= 64)
                .map(|(index, _)| index)
                .last()
                .unwrap_or(0)
                .max(1);
            let rest = line.split_off(split);
            lines.push(line);
            line = rest;
        }
        if lines.len() >= 4 {
            break;
        }
    }
    if !line.is_empty() && lines.len() < 5 {
        lines.push(line);
    }
    lines
}

pub(super) fn estimate_text_width(text: &str, font_size: f32) -> f32 {
    (text.chars().count() as f64 * text_advance(font_size)) as f32
}

fn text_advance(font_size: f32) -> f64 {
    f64::from(font_size) * 6.0 / 11.0
}

fn apply_css<'a>(
    document: &Document,
    id: HtmlId,
    css: &'a Css,
    cascade: &CascadeIndex<'a>,
    dom: &MatchDom<'_>,
    scratch: &mut CascadeScratch<'a>,
    style: &mut Style,
    text_metrics: &mut TextMetrics,
    variables: &mut Variables,
    context: ResolveContext,
    inline: &mut bool,
    contents: &mut bool,
    float_side: &mut FloatSide,
    clear_side: &mut ClearSide,
    animation_time_ms: f32,
    animation_end_ms: &mut Option<f32>,
) {
    cascade.candidates(document, id, &mut scratch.candidates);
    let declarations = &mut scratch.declarations;
    declarations.clear();
    let mut order = 0;
    scratch.matched_rules.clear();
    for &candidate in &scratch.candidates {
        let entry = &cascade.selectors[candidate];
        if matches_components(
            document,
            dom,
            id,
            &entry.selector.components,
            &mut scratch.matching,
        ) {
            match scratch.matched_rules.last_mut() {
                Some((style, specificity)) if *style == entry.style => {
                    *specificity = (*specificity).max(entry.selector.specificity)
                }
                _ => scratch
                    .matched_rules
                    .push((entry.style, entry.selector.specificity)),
            }
        }
    }
    for &(style, specificity) in &scratch.matched_rules {
        let entry = &cascade.styles[style];
        for (important, properties) in [
            (false, &entry.rule.declarations.declarations),
            (true, &entry.rule.declarations.important_declarations),
        ] {
            for property in properties {
                declarations.push((important, false, specificity, order, property));
                order += 1;
            }
        }
    }
    if let Some(&attribute) = css.inline_by_node.get(&id) {
        let attribute = &css.attributes[attribute].1;
        for (important, properties) in [
            (false, &attribute.declarations.declarations),
            (true, &attribute.declarations.important_declarations),
        ] {
            for property in properties {
                declarations.push((important, true, 0, order, property));
                order += 1;
            }
        }
    }
    declarations.sort_by_key(|&(important, inline, specificity, order, _)| {
        (important, inline, specificity, order)
    });
    variables.cascade(declarations.iter().map(|declaration| declaration.4));
    for declaration in declarations.iter() {
        if let Property::Custom(custom) = declaration.4
            && let lightningcss::properties::custom::CustomPropertyName::Unknown(name) =
                &custom.name
            && let [lightningcss::properties::custom::TokenOrValue::Token(
                lightningcss::properties::custom::Token::Ident(word),
            )] = custom.value.0.as_slice()
        {
            if name.as_ref().eq_ignore_ascii_case("float") {
                *float_side = if word.as_ref().eq_ignore_ascii_case("left")
                    || word.as_ref().eq_ignore_ascii_case("inline-start")
                {
                    FloatSide::Left
                } else if word.as_ref().eq_ignore_ascii_case("right")
                    || word.as_ref().eq_ignore_ascii_case("inline-end")
                {
                    FloatSide::Right
                } else if word.as_ref().eq_ignore_ascii_case("none") {
                    FloatSide::None
                } else {
                    *float_side
                };
            } else if name.as_ref().eq_ignore_ascii_case("clear") {
                *clear_side = if word.as_ref().eq_ignore_ascii_case("left")
                    || word.as_ref().eq_ignore_ascii_case("inline-start")
                {
                    ClearSide::Left
                } else if word.as_ref().eq_ignore_ascii_case("right")
                    || word.as_ref().eq_ignore_ascii_case("inline-end")
                {
                    ClearSide::Right
                } else if word.as_ref().eq_ignore_ascii_case("both") {
                    ClearSide::Both
                } else if word.as_ref().eq_ignore_ascii_case("none") {
                    ClearSide::None
                } else {
                    *clear_side
                };
            }
        }
    }
    if *float_side != FloatSide::None {
        *inline = false;
    }
    let computed: Vec<alloc::borrow::Cow<'_, Property<'static>>> = declarations
        .iter()
        .filter_map(|declaration| match declaration.4 {
            Property::Custom(_) => None,
            Property::Unparsed(property) => {
                variables.property(property).map(alloc::borrow::Cow::Owned)
            }
            property => Some(alloc::borrow::Cow::Borrowed(property)),
        })
        .collect();
    let properties: Vec<_> = computed.iter().map(|property| property.as_ref()).collect();
    let mut positioned = false;
    let mut border_visible = [true; 4];
    let mut font_size_winner: Option<&CssFontSize> = None;
    let mut line_height_winner: Option<&CssLineHeight> = None;
    let mut color_winner = None;
    let mut background_winner = None;
    let mut border_color_winner = None;
    let mut opacity_winner = None;
    let mut clip_winner = None;
    let mut translate_winner = None;
    struct PendingAnimation<'a> {
        name: Option<&'a str>,
        duration_ms: f32,
        delay_ms: f32,
        timing: &'a lightningcss::values::easing::EasingFunction,
        iterations: Option<f32>,
        direction: &'a lightningcss::properties::animation::AnimationDirection,
        fills_backwards: bool,
        fills_forwards: bool,
        running: bool,
    }
    let mut pending_animations = Vec::<PendingAnimation<'_>>::new();
    for property in &properties {
        if let Property::Position(value) = property {
            positioned = !matches!(value, lightningcss::properties::position::Position::Static);
        }
        match property {
            Property::Overflow(value) => {
                style.overflow = Point {
                    x: css_overflow(value.x),
                    y: css_overflow(value.y),
                };
            }
            Property::OverflowX(value) => style.overflow.x = css_overflow(*value),
            Property::OverflowY(value) => style.overflow.y = css_overflow(*value),
            Property::Color(value) => color_winner = Some(value),
            // One closed loop uses one color: the cascaded top-border color.
            Property::Border(value) => border_color_winner = Some(&value.color),
            Property::BorderColor(value) => border_color_winner = Some(&value.top),
            Property::BorderTop(value) => border_color_winner = Some(&value.color),
            Property::BorderTopColor(value) => border_color_winner = Some(value),
            Property::BackgroundColor(value) => background_winner = Some(value),
            Property::Background(layers) => {
                background_winner = layers.last().map(|layer| &layer.color);
            }
            Property::FontSize(value) => font_size_winner = Some(value),
            Property::LineHeight(value) => line_height_winner = Some(value),
            Property::Opacity(value) => opacity_winner = Some(value.0),
            Property::ClipPath(value, _) => clip_winner = Some(super::css::clip_value(value)),
            Property::Transform(value, _) => {
                let motion = super::css::transform_motion(value);
                if motion.translate_x.is_some() || motion.translate_y.is_some() {
                    translate_winner = Some(motion);
                }
            }
            Property::Animation(animations, _) => {
                pending_animations.clear();
                for animation in animations {
                    use lightningcss::properties::animation::{
                        AnimationFillMode, AnimationIterationCount, AnimationName,
                        AnimationPlayState,
                    };
                    let name = match &animation.name {
                        AnimationName::Ident(name) => Some(name.0.as_ref()),
                        AnimationName::String(name) => Some(name.as_ref()),
                        AnimationName::None => None,
                    };
                    pending_animations.push(PendingAnimation {
                        name,
                        duration_ms: animation.duration.to_ms() as f32,
                        delay_ms: animation.delay.to_ms() as f32,
                        timing: &animation.timing_function,
                        iterations: match animation.iteration_count {
                            AnimationIterationCount::Number(value) => Some(value as f32),
                            AnimationIterationCount::Infinite => None,
                        },
                        direction: &animation.direction,
                        fills_backwards: matches!(
                            animation.fill_mode,
                            AnimationFillMode::Backwards | AnimationFillMode::Both
                        ),
                        fills_forwards: matches!(
                            animation.fill_mode,
                            AnimationFillMode::Forwards | AnimationFillMode::Both
                        ),
                        running: matches!(animation.play_state, AnimationPlayState::Running),
                    });
                }
            }
            Property::AnimationFillMode(fill_modes, _) => {
                use lightningcss::properties::animation::AnimationFillMode;
                for (index, fill_mode) in fill_modes.iter().enumerate() {
                    if let Some(animation) = pending_animations.get_mut(index) {
                        animation.fills_forwards = matches!(
                            fill_mode,
                            AnimationFillMode::Forwards | AnimationFillMode::Both
                        );
                        animation.fills_backwards = matches!(
                            fill_mode,
                            AnimationFillMode::Backwards | AnimationFillMode::Both
                        );
                    }
                }
            }
            Property::Visibility(value) => {
                text_metrics.visibility_hidden = !matches!(
                    value,
                    lightningcss::properties::display::Visibility::Visible
                );
            }
            Property::Display(CssDisplay::Pair(value)) => {
                *inline = matches!(
                    value.outside,
                    lightningcss::properties::display::DisplayOutside::Inline
                );
                *contents = false;
            }
            Property::Display(CssDisplay::Keyword(DisplayKeyword::Contents)) => {
                *contents = true;
            }
            Property::TextAlign(value) => {
                use lightningcss::properties::text::TextAlign;
                text_metrics.align = match value {
                    TextAlign::Center => TextAlignMetric::Center,
                    TextAlign::Right | TextAlign::End => TextAlignMetric::End,
                    TextAlign::MatchParent => text_metrics.align,
                    _ => TextAlignMetric::Start,
                };
            }
            Property::WhiteSpace(value) => {
                use lightningcss::properties::text::WhiteSpace;
                text_metrics.whitespace = match value {
                    WhiteSpace::Pre => WhiteSpaceMetric::Pre,
                    WhiteSpace::PreWrap | WhiteSpace::BreakSpaces => WhiteSpaceMetric::PreWrap,
                    WhiteSpace::NoWrap => WhiteSpaceMetric::NoWrap,
                    _ => WhiteSpaceMetric::Normal,
                };
            }
            Property::Font(value) => {
                font_size_winner = Some(&value.size);
                line_height_winner = Some(&value.line_height);
            }
            _ => {}
        }
    }
    let mut own_opacity = opacity_winner.unwrap_or(1.0).clamp(0.0, 1.0);
    let mut own_clip = clip_winner;
    let mut own_translate_x = translate_winner.and_then(|motion| motion.translate_x);
    let mut own_translate_y = translate_winner.and_then(|motion| motion.translate_y);
    let mut own_color = text_metrics.color;
    if let Some(value) = color_winner {
        if let Ok(lightningcss::values::color::CssColor::RGBA(value)) = value.to_rgb() {
            own_color = [value.red, value.green, value.blue, value.alpha];
        }
    }
    for animation in pending_animations {
        if !animation.running {
            continue;
        }
        let Some(name) = animation.name else {
            continue;
        };
        if !css.has_paint_animation(name) {
            continue;
        }
        let end = animation.delay_ms
            + animation.duration_ms * animation.iterations.unwrap_or(f32::INFINITY);
        *animation_end_ms = Some(animation_end_ms.unwrap_or(0.0).max(end));
        if let Some(sample) = css.sample_animation(
            name,
            animation_time_ms,
            animation.duration_ms,
            animation.delay_ms,
            animation.timing,
            animation.iterations,
            animation.direction,
            animation.fills_backwards,
            animation.fills_forwards,
            own_opacity,
            own_clip.unwrap_or(ClipValue::None),
            own_translate_x.unwrap_or(MotionLength::Px(0.0)),
            own_translate_y.unwrap_or(MotionLength::Px(0.0)),
            own_color,
        ) {
            if let Some(opacity) = sample.opacity {
                own_opacity = opacity;
            }
            if let Some(clip_path) = sample.clip_path {
                own_clip = Some(clip_path);
            }
            if let Some(translate_x) = sample.translate_x {
                own_translate_x = Some(translate_x);
            }
            if let Some(translate_y) = sample.translate_y {
                own_translate_y = Some(translate_y);
            }
            if let Some(color) = sample.color {
                own_color = color;
            }
        }
    }
    // Opacity multiplies through ancestor groups; a child cannot make an
    // ancestor's opaque result visible by specifying its own opacity again.
    text_metrics.opacity = (text_metrics.opacity * own_opacity).clamp(0.0, 1.0);
    if let Some(ClipValue::Inset(inset)) = own_clip {
        text_metrics.clip = Some(ClipRef { owner: id, inset });
    }
    if own_translate_x.is_some() || own_translate_y.is_some() {
        text_metrics.translate = Some(TranslateRef {
            owner: id,
            x: own_translate_x.unwrap_or(MotionLength::Px(0.0)),
            y: own_translate_y.unwrap_or(MotionLength::Px(0.0)),
        });
    }
    text_metrics.color = own_color;
    if let Some(value) = background_winner {
        use lightningcss::values::color::CssColor;
        if matches!(value, CssColor::CurrentColor) {
            text_metrics.background = text_metrics.color;
            text_metrics.background_specified = true;
        } else if let Ok(CssColor::RGBA(value)) = value.to_rgb() {
            text_metrics.background = [value.red, value.green, value.blue, value.alpha];
            text_metrics.background_specified = true;
        }
    }
    if let Some(value) = border_color_winner {
        use lightningcss::values::color::CssColor;
        if matches!(value, CssColor::CurrentColor) {
            text_metrics.border_color = text_metrics.color;
        } else if let Ok(CssColor::RGBA(value)) = value.to_rgb() {
            text_metrics.border_color = [value.red, value.green, value.blue, value.alpha];
        }
    }
    // Resolve every relative value against the inherited size, independent of
    // declaration iteration order. Font shorthand competes at its cascade position.
    if let Some(size) =
        font_size_winner.and_then(|value| font_size(value, text_metrics.font_size, context))
    {
        text_metrics.font_size = size;
    }
    if let Some(height) =
        line_height_winner.and_then(|value| line_height(value, text_metrics.font_size, context))
    {
        text_metrics.line_height = height;
    }
    let context = ResolveContext {
        font_size: text_metrics.font_size,
        ..context
    };
    for property in properties {
        use lightningcss::properties::border::LineStyle;
        let visible = |value: &LineStyle| !matches!(value, LineStyle::None | LineStyle::Hidden);
        match property {
            Property::BorderRadius(value, _) => {
                text_metrics.border_radii = [
                    &value.top_left,
                    &value.top_right,
                    &value.bottom_right,
                    &value.bottom_left,
                ]
                .map(|value| radius_pair(value, context));
            }
            Property::BorderTopLeftRadius(value, _) => {
                text_metrics.border_radii[0] = radius_pair(value, context)
            }
            Property::BorderTopRightRadius(value, _) => {
                text_metrics.border_radii[1] = radius_pair(value, context)
            }
            Property::BorderBottomRightRadius(value, _) => {
                text_metrics.border_radii[2] = radius_pair(value, context)
            }
            Property::BorderBottomLeftRadius(value, _) => {
                text_metrics.border_radii[3] = radius_pair(value, context)
            }
            Property::Border(value) => border_visible = [visible(&value.style); 4],
            Property::BorderTop(value) => border_visible[0] = visible(&value.style),
            Property::BorderRight(value) => border_visible[1] = visible(&value.style),
            Property::BorderBottom(value) => border_visible[2] = visible(&value.style),
            Property::BorderLeft(value) => border_visible[3] = visible(&value.style),
            Property::BorderStyle(value) => {
                border_visible = [
                    visible(&value.top),
                    visible(&value.right),
                    visible(&value.bottom),
                    visible(&value.left),
                ]
            }
            Property::BorderTopStyle(value) => border_visible[0] = visible(value),
            Property::BorderRightStyle(value) => border_visible[1] = visible(value),
            Property::BorderBottomStyle(value) => border_visible[2] = visible(value),
            Property::BorderLeftStyle(value) => border_visible[3] = visible(value),
            _ => {}
        }
        apply_property(style, property, context);
    }
    let zero = taffy::style::LengthPercentage::from_length(0.0);
    if !border_visible[0] {
        style.border.top = zero;
    }
    if !border_visible[1] {
        style.border.right = zero;
    }
    if !border_visible[2] {
        style.border.bottom = zero;
    }
    if !border_visible[3] {
        style.border.left = zero;
    }
    if !positioned {
        style.inset = Rect {
            top: LengthPercentageAuto::AUTO,
            left: LengthPercentageAuto::AUTO,
            bottom: LengthPercentageAuto::AUTO,
            right: LengthPercentageAuto::AUTO,
        };
    }
}

fn css_overflow(value: lightningcss::properties::overflow::OverflowKeyword) -> Overflow {
    use lightningcss::properties::overflow::OverflowKeyword;
    match value {
        OverflowKeyword::Visible => Overflow::Visible,
        OverflowKeyword::Hidden => Overflow::Hidden,
        OverflowKeyword::Clip => Overflow::Clip,
        OverflowKeyword::Scroll | OverflowKeyword::Auto => Overflow::Scroll,
    }
}

fn css_display(value: Display) -> &'static str {
    match value {
        Display::Block | Display::FlowRoot => "block",
        Display::Flex => "flex",
        Display::Grid => "grid",
        Display::None => "none",
    }
}

fn css_position(value: Position) -> &'static str {
    match value {
        Position::Static => "static",
        Position::Relative => "relative",
        Position::Absolute => "absolute",
        Position::Fixed => "fixed",
        Position::Sticky => "sticky",
    }
}

fn css_overflow_value(value: Overflow) -> &'static str {
    match value {
        Overflow::Visible => "visible",
        Overflow::Hidden => "hidden",
        Overflow::Clip => "clip",
        Overflow::Scroll => "auto",
    }
}

fn css_number(value: f32) -> String {
    if !value.is_finite() {
        return "0".into();
    }
    let mut value = format!("{value:.3}");
    while value.ends_with('0') {
        value.pop();
    }
    if value.ends_with('.') {
        value.pop();
    }
    value
}

fn css_px(value: f32) -> String {
    format!("{}px", css_number(value))
}

fn css_color([red, green, blue, alpha]: [u8; 4]) -> String {
    if alpha == 255 {
        format!("rgb({red}, {green}, {blue})")
    } else {
        format!("rgba({red}, {green}, {blue}, {})", css_number(f32::from(alpha) / 255.0))
    }
}

fn radius_pair(
    value: &lightningcss::values::size::Size2D<CssLengthPercentage>,
    context: ResolveContext,
) -> [Radius; 2] {
    [&value.0, &value.1].map(|value| match value {
        CssLengthPercentage::Dimension(value) => Radius {
            pixels: scalar(value, context).unwrap_or(0.0).max(0.0),
            fraction: 0.0,
        },
        CssLengthPercentage::Percentage(value) => Radius {
            pixels: 0.0,
            fraction: value.0.max(0.0),
        },
        _ => Radius::default(),
    })
}

/// Font-relative lengths already contain the page text scale through their
/// resolved em/rem. Scale independent lengths only at this text boundary;
/// ordinary CSS geometry continues to use `scalar` without magnification.
fn text_length(value: &LengthValue, context: ResolveContext) -> Option<f32> {
    let scale = if matches!(value, LengthValue::Em(_) | LengthValue::Rem(_)) {
        1.0
    } else {
        PAGE_TEXT_SCALE
    };
    scalar(value, context).map(|size| (size * scale).clamp(-MAX_LAYOUT_LENGTH, MAX_LAYOUT_LENGTH))
}

fn font_size(value: &CssFontSize, parent: f32, context: ResolveContext) -> Option<f32> {
    let size = match value {
        CssFontSize::Length(value) => match value {
            CssLengthPercentage::Dimension(value) => text_length(
                value,
                ResolveContext {
                    font_size: parent,
                    ..context
                },
            )?,
            CssLengthPercentage::Percentage(value) => parent * value.0,
            _ => return None,
        },
        CssFontSize::Absolute(value) => PAGE_TEXT_SCALE * match value {
            AbsoluteFontSize::XXSmall => 9.0,
            AbsoluteFontSize::XSmall => 10.0,
            AbsoluteFontSize::Small => 13.0,
            AbsoluteFontSize::Medium => 16.0,
            AbsoluteFontSize::Large => 18.0,
            AbsoluteFontSize::XLarge => 24.0,
            AbsoluteFontSize::XXLarge => 32.0,
            AbsoluteFontSize::XXXLarge => 48.0,
        },
        CssFontSize::Relative(value) => match value {
            RelativeFontSize::Larger => parent * 1.2,
            RelativeFontSize::Smaller => parent / 1.2,
        },
    };
    size.is_finite().then_some(size.clamp(0.0, 1_440.0))
}

fn line_height(
    value: &CssLineHeight,
    font_size: f32,
    context: ResolveContext,
) -> Option<LineHeightMetric> {
    let metric = match value {
        CssLineHeight::Normal => LineHeightMetric::Normal,
        CssLineHeight::Number(value) => LineHeightMetric::Number(value.clamp(0.0, 64.0)),
        CssLineHeight::Length(CssLengthPercentage::Dimension(value)) => {
            LineHeightMetric::Absolute(text_length(
                value,
                ResolveContext {
                    font_size,
                    ..context
                },
            )?)
        }
        CssLineHeight::Length(CssLengthPercentage::Percentage(value)) => {
            LineHeightMetric::Absolute((font_size * value.0).clamp(0.0, MAX_LAYOUT_LENGTH))
        }
        CssLineHeight::Length(_) => return None,
    };
    let valid = match metric {
        LineHeightMetric::Normal => true,
        LineHeightMetric::Number(value) | LineHeightMetric::Absolute(value) => value.is_finite(),
    };
    valid.then_some(metric)
}

#[derive(Clone, Copy)]
struct ResolveContext<'a> {
    calculations: Option<&'a RefCell<Vec<(CssLengthPercentage, (u32, u32), f32, f32)>>>,
    viewport: (u32, u32),
    font_size: f32,
    root_font_size: f32,
}

fn scalar(value: &LengthValue, context: ResolveContext) -> Option<f32> {
    use LengthValue::*;
    let (w, h) = (context.viewport.0 as f32, context.viewport.1 as f32);
    let result = match value {
        Px(v) => *v,
        Em(v) => *v * context.font_size,
        Rem(v) => *v * context.root_font_size,
        Vw(v) | Svw(v) | Lvw(v) | Dvw(v) => *v * w / 100.0,
        Vh(v) | Svh(v) | Lvh(v) | Dvh(v) => *v * h / 100.0,
        Vmin(v) | Svmin(v) | Lvmin(v) | Dvmin(v) => *v * w.min(h) / 100.0,
        Vmax(v) | Svmax(v) | Lvmax(v) | Dvmax(v) => *v * w.max(h) / 100.0,
        In(v) => *v * 96.0,
        Cm(v) => *v * 96.0 / 2.54,
        Mm(v) => *v * 96.0 / 25.4,
        Pt(v) => *v * 96.0 / 72.0,
        Pc(v) => *v * 16.0,
        _ => return None,
    };
    result
        .is_finite()
        .then_some(result.clamp(-MAX_LAYOUT_LENGTH, MAX_LAYOUT_LENGTH))
}
// Resolve supported math against the containing block supplied by Taffy, not
// the viewport. Integer handles index this layout's owned registry; no pointers
// to CSS values escape and no handle is dereferenced.
fn math_length(value: &CssLengthPercentage, context: ResolveContext, basis: f32) -> Option<f32> {
    use lightningcss::values::calc::{Calc, MathFunction};
    fn calc(value: &Calc<CssLengthPercentage>, context: ResolveContext, basis: f32) -> Option<f32> {
        Some(match value {
            Calc::Value(value) => math_length(value, context, basis)?,
            Calc::Number(value) => *value,
            Calc::Sum(a, b) => calc(a, context, basis)? + calc(b, context, basis)?,
            Calc::Product(n, value) => n * calc(value, context, basis)?,
            Calc::Function(value) => match &**value {
                MathFunction::Calc(value) => calc(value, context, basis)?,
                MathFunction::Min(values) => values.iter().try_fold(f32::INFINITY, |a, b| Some(a.min(calc(b, context, basis)?)))?,
                MathFunction::Max(values) => values.iter().try_fold(f32::NEG_INFINITY, |a, b| Some(a.max(calc(b, context, basis)?)))?,
                MathFunction::Clamp(a, b, c) => calc(a, context, basis)?.max(calc(b, context, basis)?.min(calc(c, context, basis)?)),
                _ => return None,
            },
        })
    }
    let result = match value {
        CssLengthPercentage::Dimension(value) => scalar(value, context)?,
        CssLengthPercentage::Percentage(value) => basis * value.0,
        CssLengthPercentage::Calc(value) => calc(value, context, basis)?,
    };
    result.is_finite().then_some(result.clamp(-MAX_LAYOUT_LENGTH, MAX_LAYOUT_LENGTH))
}

fn grid_tracks(value: &lightningcss::properties::grid::TrackSizing<'_>, context: ResolveContext) -> Option<Vec<taffy::style::GridTemplateComponent<String>>> {
    use lightningcss::properties::grid::{TrackSizing, TrackListItem, TrackSize, TrackBreadth, RepeatCount};
    use taffy::style_helpers::{minmax, repeat};
    fn minimum(value: &TrackBreadth, context: ResolveContext) -> Option<MinTrackSizingFunction> {
        Some(match value {
            TrackBreadth::Length(value) => raw_length(value, context)?.into(),
            TrackBreadth::Auto => MinTrackSizingFunction::AUTO,
            TrackBreadth::MinContent => MinTrackSizingFunction::MIN_CONTENT,
            TrackBreadth::MaxContent => MinTrackSizingFunction::MAX_CONTENT,
            _ => return None,
        })
    }
    fn maximum(value: &TrackBreadth, context: ResolveContext) -> Option<MaxTrackSizingFunction> {
        Some(match value {
            TrackBreadth::Length(value) => raw_length(value, context)?.into(),
            TrackBreadth::Flex(value) => MaxTrackSizingFunction::from_fr(*value),
            TrackBreadth::Auto => MaxTrackSizingFunction::AUTO,
            TrackBreadth::MinContent => MaxTrackSizingFunction::MIN_CONTENT,
            TrackBreadth::MaxContent => MaxTrackSizingFunction::MAX_CONTENT,
        })
    }
    fn track(value: &TrackSize, context: ResolveContext) -> Option<TrackSizingFunction> {
        Some(match value {
            TrackSize::TrackBreadth(value) => minmax(if matches!(value, TrackBreadth::Flex(_)) { MinTrackSizingFunction::AUTO } else { minimum(value, context)? }, maximum(value, context)?),
            TrackSize::MinMax { min, max } => minmax(minimum(min, context)?, maximum(max, context)?),
            _ => return None,
        })
    }
    let TrackSizing::TrackList(list) = value else { return Some(Vec::new()); };
    // Named lines and automatic repetition are outside this small bridge.
    if list.line_names.iter().any(|names| !names.is_empty()) { return None; }
    list.items.iter().map(|item| Some(match item {
        TrackListItem::TrackSize(value) => track(value, context)?.into(),
        TrackListItem::TrackRepeat(value) => {
            let RepeatCount::Number(count) = value.count else { return None; };
            if !(1..=64).contains(&count) || value.line_names.iter().any(|names| !names.is_empty()) { return None; }
            repeat(count as u16, value.track_sizes.iter().map(|value| track(value, context)).collect::<Option<Vec<_>>>()?)
        }
    })).collect()
}

fn grid_template_areas(value: &lightningcss::properties::grid::GridTemplateAreas) -> Option<taffy::style::GridTemplateAreas<String>> {
    use lightningcss::properties::grid::GridTemplateAreas as CssAreas;
    let CssAreas::Areas { columns, areas } = value else { return None; };
    let cols = usize::try_from(*columns).ok()?;
    if cols == 0 || areas.is_empty() || areas.len() % cols != 0 {
        return None;
    }
    let rows = areas.len() / cols;
    let (row_count, column_count) = (u16::try_from(rows).ok()?, u16::try_from(cols).ok()?);
    let mut bounds: HashMap<&str, (u16, u16, u16, u16)> = HashMap::new();
    for (index, cell) in areas.iter().enumerate() {
        let Some(name) = cell.as_deref() else { continue; };
        let r = (index / cols) as u16 + 1;
        let c = (index % cols) as u16 + 1;
        bounds
            .entry(name)
            .and_modify(|entry| {
                entry.0 = entry.0.min(r);
                entry.1 = entry.1.max(r + 1);
                entry.2 = entry.2.min(c);
                entry.3 = entry.3.max(c + 1);
            })
            .or_insert((r, r + 1, c, c + 1));
    }
    let areas = bounds
        .into_iter()
        .map(|(name, (row_start, row_end, column_start, column_end))| taffy::style::GridTemplateArea {
            name: name.to_string(),
            row_start,
            row_end,
            column_start,
            column_end,
        })
        .collect();
    Some(taffy::style::GridTemplateAreas {
        areas,
        row_count,
        column_count,
    })
}

fn grid_placement(value: &lightningcss::properties::grid::GridLine<'_>) -> taffy::style::GridPlacement<String> {
    use lightningcss::properties::grid::GridLine as CssGridLine;
    match value {
        CssGridLine::Auto => taffy::style::GridPlacement::Auto,
        CssGridLine::Area { name } => taffy::style::GridPlacement::NamedLine(name.0.to_string(), 0),
        CssGridLine::Line { index, name: None } => {
            taffy::style::GridPlacement::from_line_index((*index).clamp(i16::MIN as i32, i16::MAX as i32) as i16)
        }
        CssGridLine::Line { index, name: Some(name) } => {
            taffy::style::GridPlacement::NamedLine(name.0.to_string(), (*index).clamp(i16::MIN as i32, i16::MAX as i32) as i16)
        }
        CssGridLine::Span { index, name: None } => {
            taffy::style::GridPlacement::Span((*index).clamp(1, u16::MAX as i32) as u16)
        }
        CssGridLine::Span { index, name: Some(name) } => {
            taffy::style::GridPlacement::NamedSpan(name.0.to_string(), (*index).clamp(1, u16::MAX as i32) as u16)
        }
    }
}

fn gap(value: &lightningcss::properties::align::GapValue, context: ResolveContext) -> Option<taffy::style::LengthPercentage> {
    match value {
        lightningcss::properties::align::GapValue::Normal => Some(taffy::style::LengthPercentage::ZERO),
        lightningcss::properties::align::GapValue::LengthPercentage(value) => raw_length(value, context),
    }
}

fn raw_length(
    value: &CssLengthPercentage,
    context: ResolveContext,
) -> Option<taffy::style::LengthPercentage> {
    match value {
        CssLengthPercentage::Dimension(value) => {
            scalar(value, context).map(taffy::style::LengthPercentage::from_length)
        }
        CssLengthPercentage::Percentage(value) => Some(
            taffy::style::LengthPercentage::from_percent(value.0.clamp(-16.0, 16.0)),
        ),
        CssLengthPercentage::Calc(_) => {
            math_length(value, context, 1.0)?;
            let mut values = context.calculations?.borrow_mut();
            values.push((value.clone(), context.viewport, context.font_size, context.root_font_size));
            Some(taffy::style::LengthPercentage::calc((values.len() * 8) as *const ()))
        }
    }
}
fn length(
    value: &LengthPercentageOrAuto,
    context: ResolveContext,
) -> Option<taffy::style::LengthPercentage> {
    match value {
        LengthPercentageOrAuto::LengthPercentage(value) => raw_length(value, context),
        _ => None,
    }
}
fn auto(value: &LengthPercentageOrAuto, context: ResolveContext) -> Option<LengthPercentageAuto> {
    match value {
        LengthPercentageOrAuto::Auto => Some(LengthPercentageAuto::AUTO),
        LengthPercentageOrAuto::LengthPercentage(value) => raw_length(value, context).map(Into::into),
    }
}
fn dimension(value: &CssSize, context: ResolveContext) -> Option<Dimension> {
    match value {
        CssSize::Auto => Some(Dimension::AUTO),
        CssSize::LengthPercentage(value) => raw_length(value, context).map(Into::into),
        _ => None,
    }
}
fn minimum(value: &CssSize, context: ResolveContext) -> Option<LengthPercentageAuto> {
    match value {
        CssSize::Auto => Some(LengthPercentageAuto::AUTO),
        CssSize::LengthPercentage(value) => raw_length(value, context).map(Into::into),
        _ => None,
    }
}
fn maximum(
    value: &lightningcss::properties::size::MaxSize,
    context: ResolveContext,
) -> Option<LengthPercentageAuto> {
    use lightningcss::properties::size::MaxSize;
    match value {
        MaxSize::None => Some(LengthPercentageAuto::AUTO),
        MaxSize::LengthPercentage(value) => raw_length(value, context).map(Into::into),
        _ => None,
    }
}
fn border_width(
    value: &lightningcss::properties::border::BorderSideWidth,
    context: ResolveContext,
) -> Option<taffy::style::LengthPercentage> {
    use lightningcss::properties::border::BorderSideWidth::*;
    use lightningcss::values::length::Length;
    let width = match value {
        Thin => 1.0,
        Medium => 3.0,
        Thick => 5.0,
        Length(Length::Value(value)) => scalar(value, context)?,
        _ => return None,
    };
    Some(taffy::style::LengthPercentage::from_length(width))
}
fn border<const P: u8>(
    value: &lightningcss::properties::border::GenericBorder<
        lightningcss::properties::border::LineStyle,
        P,
    >,
    context: ResolveContext,
) -> Option<taffy::style::LengthPercentage> {
    use lightningcss::properties::border::LineStyle;
    if matches!(value.style, LineStyle::None | LineStyle::Hidden) {
        Some(taffy::style::LengthPercentage::from_length(0.0))
    } else {
        border_width(&value.width, context)
    }
}
fn apply_property(style: &mut Style, property: &Property<'_>, context: ResolveContext) {
    macro_rules! set {
        ($target:expr,$value:expr,$convert:ident) => {
            if let Some(value) = $convert($value, context) {
                $target = value;
            }
        };
    }
    match property {
        Property::AlignItems(value, _) => {
            use lightningcss::properties::align::{AlignItems as A, SelfPosition as P};
            style.align_items = match value {
                A::Normal | A::Stretch => AlignItems::STRETCH,
                A::SelfPosition { value, .. } => match value {
                    P::Center => AlignItems::CENTER,
                    P::Start | P::SelfStart => AlignItems::START,
                    P::End | P::SelfEnd => AlignItems::END,
                    P::FlexStart => AlignItems::FLEX_START,
                    P::FlexEnd => AlignItems::FLEX_END,
                },
                _ => style.align_items,
            };
        },
        Property::JustifyContent(value, _) => {
            use lightningcss::properties::align::{JustifyContent as J, ContentPosition as P, ContentDistribution as D};
            style.justify_content = match value {
                J::ContentPosition { value, .. } => match value {
                    P::Center => JustifyContent::CENTER,
                    P::Start => JustifyContent::START,
                    P::End => JustifyContent::END,
                    P::FlexStart => JustifyContent::FLEX_START,
                    P::FlexEnd => JustifyContent::FLEX_END,
                },
                J::ContentDistribution(D::SpaceBetween) => JustifyContent::SPACE_BETWEEN,
                J::ContentDistribution(D::SpaceAround) => JustifyContent::SPACE_AROUND,
                J::ContentDistribution(D::SpaceEvenly) => JustifyContent::SPACE_EVENLY,
                _ => style.justify_content,
            };
        },
        Property::GridTemplateColumns(value) => { if let Some(tracks) = grid_tracks(value, context) { style.grid_template_columns = tracks; } },
        Property::GridTemplateRows(value) => { if let Some(tracks) = grid_tracks(value, context) { style.grid_template_rows = tracks; } },
        Property::GridTemplateAreas(value) => { style.grid_template_areas = grid_template_areas(value); },
        Property::GridTemplate(value) => {
            if let Some(tracks) = grid_tracks(&value.rows, context) { style.grid_template_rows = tracks; }
            if let Some(tracks) = grid_tracks(&value.columns, context) { style.grid_template_columns = tracks; }
            style.grid_template_areas = grid_template_areas(&value.areas);
        },
        Property::GridArea(value) => {
            style.grid_row.start = grid_placement(&value.row_start);
            style.grid_column.start = grid_placement(&value.column_start);
            style.grid_row.end = grid_placement(&value.row_end);
            style.grid_column.end = grid_placement(&value.column_end);
        },
        Property::GridRow(value) => {
            style.grid_row.start = grid_placement(&value.start);
            style.grid_row.end = grid_placement(&value.end);
        },
        Property::GridColumn(value) => {
            style.grid_column.start = grid_placement(&value.start);
            style.grid_column.end = grid_placement(&value.end);
        },
        Property::GridRowStart(value) => style.grid_row.start = grid_placement(value),
        Property::GridRowEnd(value) => style.grid_row.end = grid_placement(value),
        Property::GridColumnStart(value) => style.grid_column.start = grid_placement(value),
        Property::GridColumnEnd(value) => style.grid_column.end = grid_placement(value),
        Property::GridAutoFlow(value) => {
            use lightningcss::properties::grid::GridAutoFlow as CssFlow;
            style.grid_auto_flow = if value.contains(CssFlow::Column) {
                if value.contains(CssFlow::Dense) { GridAutoFlow::ColumnDense } else { GridAutoFlow::Column }
            } else if value.contains(CssFlow::Dense) {
                GridAutoFlow::RowDense
            } else {
                GridAutoFlow::Row
            };
        },
        Property::Gap(value) => {
            set!(style.gap.width, &value.column, gap);
            set!(style.gap.height, &value.row, gap);
        },
        Property::ColumnGap(value) => set!(style.gap.width, value, gap),
        Property::RowGap(value) => set!(style.gap.height, value, gap),
        // The page uses horizontal writing mode.
        Property::MarginInline(value) => {
            set!(style.margin.left, &value.inline_start, auto);
            set!(style.margin.right, &value.inline_end, auto);
        },
        Property::MarginInlineStart(value) => set!(style.margin.left, value, auto),
        Property::MarginInlineEnd(value) => set!(style.margin.right, value, auto),
        Property::AspectRatio(value) => {
            style.aspect_ratio = value
                .ratio
                .as_ref()
                .map(|ratio| ratio.0 / ratio.1)
                .filter(|ratio| ratio.is_finite() && *ratio > 0.0)
                .map(|ratio| ratio.clamp(1.0 / MAX_IMAGE_EDGE, MAX_IMAGE_EDGE));
        }
        Property::MaxWidth(value) => set!(style.max_size.width, value, maximum),
        Property::MaxHeight(value) => set!(style.max_size.height, value, maximum),
        Property::BoxSizing(value, _) => {
            style.box_sizing = match value {
                lightningcss::properties::size::BoxSizing::BorderBox => BoxSizing::BorderBox,
                _ => BoxSizing::ContentBox,
            }
        }
        Property::Border(value) => {
            if let Some(width) = border(value, context) {
                style.border = Rect {
                    top: width,
                    left: width,
                    bottom: width,
                    right: width,
                };
            }
        }
        Property::BorderTop(value) => set!(style.border.top, value, border),
        Property::BorderLeft(value) => set!(style.border.left, value, border),
        Property::BorderBottom(value) => set!(style.border.bottom, value, border),
        Property::BorderRight(value) => set!(style.border.right, value, border),
        Property::BorderTopWidth(value) => set!(style.border.top, value, border_width),
        Property::BorderLeftWidth(value) => set!(style.border.left, value, border_width),
        Property::BorderBottomWidth(value) => set!(style.border.bottom, value, border_width),
        Property::BorderRightWidth(value) => set!(style.border.right, value, border_width),
        Property::BorderWidth(value) => {
            set!(style.border.top, &value.top, border_width);
            set!(style.border.left, &value.left, border_width);
            set!(style.border.bottom, &value.bottom, border_width);
            set!(style.border.right, &value.right, border_width);
        }
        Property::Width(value) => set!(style.size.width, value, dimension),
        Property::Height(value) => set!(style.size.height, value, dimension),
        Property::MinWidth(value) => set!(style.min_size.width, value, minimum),
        Property::MinHeight(value) => set!(style.min_size.height, value, minimum),
        Property::Margin(value) => {
            set!(style.margin.top, &value.top, auto);
            set!(style.margin.left, &value.left, auto);
            set!(style.margin.bottom, &value.bottom, auto);
            set!(style.margin.right, &value.right, auto);
        }
        Property::MarginTop(value) => set!(style.margin.top, value, auto),
        Property::MarginLeft(value) => set!(style.margin.left, value, auto),
        Property::MarginBottom(value) => set!(style.margin.bottom, value, auto),
        Property::MarginRight(value) => set!(style.margin.right, value, auto),
        Property::Padding(value) => {
            set!(style.padding.top, &value.top, length);
            set!(style.padding.left, &value.left, length);
            set!(style.padding.bottom, &value.bottom, length);
            set!(style.padding.right, &value.right, length);
        }
        Property::PaddingTop(value) => set!(style.padding.top, value, length),
        Property::PaddingLeft(value) => set!(style.padding.left, value, length),
        Property::PaddingBottom(value) => set!(style.padding.bottom, value, length),
        Property::PaddingRight(value) => set!(style.padding.right, value, length),
        Property::Top(value) => set!(style.inset.top, value, auto),
        Property::Left(value) => set!(style.inset.left, value, auto),
        Property::Bottom(value) => set!(style.inset.bottom, value, auto),
        Property::Right(value) => set!(style.inset.right, value, auto),
        Property::Display(CssDisplay::Keyword(DisplayKeyword::None)) => {
            style.display = Display::None
        }
        Property::Display(CssDisplay::Pair(value)) => {
            style.display = match value.inside {
                DisplayInside::Flex(_) => Display::Flex,
                DisplayInside::Grid => Display::Grid,
                _ => Display::Block,
            }
        }
        Property::Position(value) => {
            style.position = match value {
                lightningcss::properties::position::Position::Absolute
                | lightningcss::properties::position::Position::Fixed => Position::Absolute,
                _ => Position::Relative,
            }
        }
        Property::FlexGrow(value, _) => style.flex_grow = value.clamp(0.0, 1000.0),
        Property::FlexShrink(value, _) => style.flex_shrink = value.clamp(0.0, 1000.0),
        Property::FlexDirection(value, _) => {
            style.flex_direction = match value {
                lightningcss::properties::flex::FlexDirection::Row => FlexDirection::Row,
                lightningcss::properties::flex::FlexDirection::Column => FlexDirection::Column,
                lightningcss::properties::flex::FlexDirection::RowReverse => {
                    FlexDirection::RowReverse
                }
                lightningcss::properties::flex::FlexDirection::ColumnReverse => {
                    FlexDirection::ColumnReverse
                }
            }
        }
        _ => {}
    }
}

type Declaration<'a> = (bool, bool, u32, usize, &'a Property<'static>);

struct IndexedStyle<'a> {
    rule: &'a lightningcss::rules::style::StyleRule<'static>,
}

struct IndexedSelector<'a> {
    style: usize,
    selector: &'a super::css::PreparedSelector,
}

/// A viewport's active cascade, in HTML/import order. Buckets contain only
/// rules that could match a node, rather than all rules in all stylesheets.
#[derive(Default)]
struct CascadeIndex<'a> {
    styles: Vec<IndexedStyle<'a>>,
    selectors: Vec<IndexedSelector<'a>>,
    ids: HashMap<&'a str, Vec<usize>>,
    classes: HashMap<&'a str, Vec<usize>>,
    tags: HashMap<&'a str, Vec<usize>>,
    attributes: HashMap<&'a str, Vec<usize>>,
    universal: Vec<usize>,
}

impl<'a> CascadeIndex<'a> {
    fn new(css: &'a Css, context: ResolveContext) -> Self {
        let mut index = Self::default();
        let mut active = Vec::new();
        if css.roots.is_empty() {
            for sheet in 0..css.sheets.len() {
                index.add_sheet(css, sheet, context, &mut active);
            }
        } else {
            for root in &css.roots {
                if root
                    .media
                    .as_ref()
                    .is_some_and(|media| !media_matches(media, context))
                {
                    continue;
                }
                let sheet = match &root.source {
                    super::css::SheetReference::Embedded(sheet) => Some(*sheet),
                    super::css::SheetReference::External(url) => {
                        css.external_sheets.get(url).copied()
                    }
                };
                if let Some(sheet) = sheet {
                    index.add_sheet(css, sheet, context, &mut active);
                }
            }
        }
        index
    }

    fn add_sheet(
        &mut self,
        css: &'a Css,
        sheet: usize,
        context: ResolveContext,
        active: &mut Vec<usize>,
    ) {
        if active.contains(&sheet) {
            return;
        }
        let Some(prepared) = css.prepared_sheets.get(sheet) else {
            return;
        };
        active.push(sheet);
        self.add_rules(css, &css.sheets[sheet].rules.0, prepared, context, active);
        active.pop();
    }

    fn add_rules(
        &mut self,
        css: &'a Css,
        rules: &'a [lightningcss::rules::CssRule<'static>],
        prepared: &'a super::css::PreparedRules,
        context: ResolveContext,
        active: &mut Vec<usize>,
    ) {
        use super::css::{PreparedRule, SelectorKey};
        use lightningcss::rules::CssRule;
        for entry in &prepared.rules {
            match entry {
                PreparedRule::Style { index, selectors } => {
                    let CssRule::Style(rule) = &rules[*index] else {
                        unreachable!()
                    };
                    let style = self.styles.len();
                    self.styles.push(IndexedStyle { rule });
                    for selector in selectors {
                        if selector.never_matches {
                            continue;
                        }
                        let id = self.selectors.len();
                        self.selectors.push(IndexedSelector { style, selector });
                        match &selector.key {
                            Some(SelectorKey::Id(key)) => self.ids.entry(key).or_default().push(id),
                            Some(SelectorKey::Class(key)) => {
                                self.classes.entry(key).or_default().push(id)
                            }
                            Some(SelectorKey::Tag(key)) => {
                                self.tags.entry(key).or_default().push(id)
                            }
                            Some(SelectorKey::Attribute(key)) => {
                                self.attributes.entry(key).or_default().push(id)
                            }
                            None => self.universal.push(id),
                        }
                    }
                }
                PreparedRule::Media { index, children } => {
                    let CssRule::Media(rule) = &rules[*index] else {
                        unreachable!()
                    };
                    if media_matches(&rule.query, context) {
                        self.add_rules(css, &rule.rules.0, children, context, active);
                    }
                }
                PreparedRule::Import { index, url } => {
                    let CssRule::Import(rule) = &rules[*index] else {
                        unreachable!()
                    };
                    if rule.supports.is_none()
                        && rule.layer.is_none()
                        && media_matches(&rule.media, context)
                    {
                        if let Some(sheet) = url
                            .as_ref()
                            .and_then(|url| css.external_sheets.get(url))
                            .copied()
                        {
                            self.add_sheet(css, sheet, context, active);
                        }
                    }
                }
            }
        }
    }

    fn candidates(&self, document: &Document, id: HtmlId, out: &mut Vec<usize>) {
        out.clear();
        out.extend_from_slice(&self.universal);
        if let Some((tag, _, attrs)) = document.element(id) {
            if let Some(bucket) = self.tags.get(tag) {
                out.extend_from_slice(bucket);
            }
            for attribute in attrs
                .iter()
                .filter(|attribute| attribute.namespace.is_none())
            {
                if let Some(bucket) = self.attributes.get(attribute.name.as_str()) {
                    out.extend_from_slice(bucket);
                }
                if attribute.name == "id" {
                    if let Some(bucket) = self.ids.get(attribute.value.as_str()) {
                        out.extend_from_slice(bucket);
                    }
                } else if attribute.name == "class" {
                    for class in attribute.value.split_ascii_whitespace() {
                        if let Some(bucket) = self.classes.get(class) {
                            out.extend_from_slice(bucket);
                        }
                    }
                }
            }
        }
        // One rule can be reached through several matching selectors/keys.
        // Restore source order and apply its declarations only once.
        out.sort_unstable();
        out.dedup();
    }
}

#[derive(Default)]
struct CascadeScratch<'a> {
    candidates: Vec<usize>,
    matching: Vec<(HtmlId, usize)>,
    matched_rules: Vec<(usize, u32)>,
    declarations: Vec<Declaration<'a>>,
}

fn media_matches(
    media: &lightningcss::media_query::MediaList<'_>,
    context: ResolveContext,
) -> bool {
    use lightningcss::media_query::{MediaType, Qualifier};
    media.media_queries.is_empty()
        || media.media_queries.iter().any(|query| {
            let result = matches!(query.media_type, MediaType::All | MediaType::Screen)
                && query
                    .condition
                    .as_ref()
                    .is_none_or(|condition| media_condition(condition, context));
            if matches!(query.qualifier, Some(Qualifier::Not)) {
                !result
            } else {
                result
            }
        })
}
fn media_condition(
    condition: &lightningcss::media_query::MediaCondition<'_>,
    context: ResolveContext,
) -> bool {
    use lightningcss::media_query::{MediaCondition, Operator};
    match condition {
        MediaCondition::Not(condition) => !media_condition(condition, context),
        MediaCondition::Operation {
            operator,
            conditions,
        } => match operator {
            Operator::And => conditions
                .iter()
                .all(|condition| media_condition(condition, context)),
            Operator::Or => conditions
                .iter()
                .any(|condition| media_condition(condition, context)),
        },
        MediaCondition::Feature(feature) => media_feature(feature, context),
        _ => false,
    }
}
fn media_feature(
    feature: &lightningcss::media_query::MediaFeature<'_>,
    context: ResolveContext,
) -> bool {
    use lightningcss::media_query::{
        MediaFeatureComparison as Comparison, MediaFeatureId as Id, MediaFeatureName as Name,
        MediaFeatureValue as Value, QueryFeature,
    };
    let compare = |actual: f32, operator: Comparison, value: &Value<'_>| {
        let wanted = match value {
            Value::Length(lightningcss::values::length::Length::Value(value)) => scalar(
                value,
                ResolveContext {
                    // Media queries measure the viewport in unscaled CSS
                    // units; page text magnification does not resize it.
                    font_size: INITIAL_FONT_SIZE,
                    root_font_size: INITIAL_FONT_SIZE,
                    ..context
                },
            ),
            Value::Number(value) => Some(*value),
            Value::Ratio(value) => Some(value.0 / value.1),
            _ => None,
        };
        wanted.is_some_and(|wanted| match operator {
            Comparison::Equal => actual == wanted,
            Comparison::LessThan => actual < wanted,
            Comparison::LessThanEqual => actual <= wanted,
            Comparison::GreaterThan => actual > wanted,
            Comparison::GreaterThanEqual => actual >= wanted,
        })
    };
    let actual = |name: &Name<'_, Id>| match name {
        Name::Standard(Id::Width) => Some(context.viewport.0 as f32),
        Name::Standard(Id::Height) => Some(context.viewport.1 as f32),
        Name::Standard(Id::AspectRatio) => {
            Some(context.viewport.0 as f32 / context.viewport.1.max(1) as f32)
        }
        _ => None,
    };
    match feature {
        QueryFeature::Plain {
            name: Name::Standard(Id::Orientation),
            value: Value::Ident(value),
        } => match value.as_ref() {
            "landscape" => context.viewport.0 > context.viewport.1,
            "portrait" => context.viewport.0 <= context.viewport.1,
            _ => false,
        },
        QueryFeature::Plain { name, value } => {
            actual(name).is_some_and(|value_actual| compare(value_actual, Comparison::Equal, value))
        }
        QueryFeature::Range {
            name,
            operator,
            value,
        } => actual(name).is_some_and(|value_actual| compare(value_actual, *operator, value)),
        QueryFeature::Interval {
            name,
            start,
            start_operator,
            end,
            end_operator,
        } => actual(name).is_some_and(|value_actual| {
            let inverse = match start_operator {
                Comparison::LessThan => Comparison::GreaterThan,
                Comparison::LessThanEqual => Comparison::GreaterThanEqual,
                Comparison::GreaterThan => Comparison::LessThan,
                Comparison::GreaterThanEqual => Comparison::LessThanEqual,
                Comparison::Equal => Comparison::Equal,
            };
            compare(value_actual, inverse, start) && compare(value_actual, *end_operator, end)
        }),
        QueryFeature::Boolean { name } => actual(name).is_some_and(|value| value != 0.0),
    }
}

#[derive(Clone, Copy)]
enum TextAlignMetric {
    Start,
    Center,
    End,
}
impl TextAlignMetric {
    fn justify(self) -> JustifyContent {
        match self {
            Self::Start => JustifyContent::START,
            Self::Center => JustifyContent::CENTER,
            Self::End => JustifyContent::END,
        }
    }
}
#[derive(Clone, Copy)]
enum WhiteSpaceMetric {
    Normal,
    NoWrap,
    Pre,
    PreWrap,
}
fn default_inline(tag: &str) -> bool {
    matches!(
        tag,
        "a" | "abbr"
            | "b"
            | "bdi"
            | "bdo"
            | "br"
            | "button"
            | "cite"
            | "code"
            | "del"
            | "em"
            | "i"
            | "img"
            | "input"
            | "ins"
            | "kbd"
            | "label"
            | "mark"
            | "q"
            | "s"
            | "samp"
            | "select"
            | "small"
            | "span"
            | "strong"
            | "sub"
            | "sup"
            | "textarea"
            | "time"
            | "u"
            | "var"
    )
}

fn has_class(attrs: &[rp5::Attribute], class: &str) -> bool {
    attrs.iter().any(|attr| {
        attr.namespace.is_none()
            && attr.name == "class"
            && attr.value.split_ascii_whitespace().any(|name| name == class)
    })
}

fn single_line_select(document: &Document, id: HtmlId, attrs: &[rp5::Attribute]) -> bool {
    if document.name(id) != "select" {
        return false;
    }
    if attrs
        .iter()
        .any(|attr| attr.namespace.is_none() && attr.name == "multiple")
    {
        return false;
    }
    !attrs.iter().any(|attr| {
        attr.namespace.is_none()
            && attr.name == "size"
            && attr.value.trim().parse::<usize>().is_ok_and(|size| size > 1)
    })
}

fn hidden_by_closed_details(document: &Document, id: HtmlId) -> bool {
    let Some(parent) = document.nodes[id].parent else {
        return false;
    };
    let Some(("details", rp5::Namespace::Html, attrs)) = document.element(parent) else {
        return false;
    };
    if attrs
        .iter()
        .any(|attr| attr.namespace.is_none() && attr.name == "open")
    {
        return false;
    }
    let summary = document.nodes[parent].children.iter().copied().find(|&child| {
        document
            .element(child)
            .is_some_and(|(name, namespace, _)| {
                name == "summary" && namespace == rp5::Namespace::Html
            })
    });
    summary != Some(id)
}

fn select_options(document: &Document, id: HtmlId) -> Vec<HtmlId> {
    let mut options = Vec::new();
    let mut pending: Vec<_> = document.nodes[id].children.iter().rev().copied().collect();
    while let Some(node) = pending.pop() {
        if document.name(node) == "option" {
            options.push(node);
        }
        pending.extend(document.nodes[node].children.iter().rev().copied());
    }
    options
}

fn option_label(document: &Document, id: HtmlId) -> String {
    if let Some(attrs) = document.element(id).map(|(_, _, attrs)| attrs)
        && let Some(label) = attrs
            .iter()
            .find(|attr| attr.namespace.is_none() && attr.name == "label")
            .map(|attr| attr.value.trim())
            .filter(|label| !label.is_empty())
    {
        return label.to_owned();
    }
    document.text_content(id).trim().to_owned()
}

fn select_selected_index(document: &Document, options: &[HtmlId]) -> usize {
    options
        .iter()
        .position(|&node| {
            document
                .element(node)
                .is_some_and(|(_, _, attrs)| {
                    attrs
                        .iter()
                        .any(|attr| attr.namespace.is_none() && attr.name == "selected")
                })
        })
        .unwrap_or(0)
}

fn select_width_hint(labels: &[String], font_size: f32) -> f32 {
    let content = labels
        .iter()
        .map(|label| estimate_text_width(label, font_size))
        .fold(0.0_f32, f32::max);
    content + estimate_text_width("v", font_size) + font_size * 0.5
}
fn text_chunks<'a>(
    text: &'a str,
    whitespace: WhiteSpaceMetric,
) -> Vec<(alloc::borrow::Cow<'a, str>, bool)> {
    use alloc::borrow::Cow;
    if matches!(
        whitespace,
        WhiteSpaceMetric::Pre | WhiteSpaceMetric::PreWrap
    ) {
        return if text.is_empty() {
            vec![]
        } else {
            vec![(Cow::Borrowed(text), false)]
        };
    }
    let words: Vec<_> = text
        .split(is_css_space)
        .filter(|word| !word.is_empty())
        .collect();
    if matches!(whitespace, WhiteSpaceMetric::NoWrap) {
        return if words.is_empty() {
            vec![]
        } else if words.len() == 1 {
            vec![(Cow::Borrowed(words[0]), false)]
        } else {
            vec![(Cow::Owned(words.join(" ")), false)]
        };
    }
    if words.is_empty() {
        return if text.is_empty() {
            vec![]
        } else {
            vec![(Cow::Borrowed(" "), false)]
        };
    }
    let mut result = Vec::with_capacity(words.len() + 1);
    if text.starts_with(is_css_space) {
        result.push((Cow::Borrowed(" "), false));
    }
    let ends_with_space = text.ends_with(is_css_space);
    for (index, word) in words.iter().enumerate() {
        let trailing_space = index + 1 < words.len() || ends_with_space;
        result.push((Cow::Borrowed(*word), trailing_space));
    }
    result
}
fn flush_inline_run(
    tree: &mut TaffyTree<TextMeasureContext<'_>>,
    children: &mut Vec<NodeId>,
    run: &mut Vec<NodeId>,
    metrics: TextMetrics,
    full_width: bool,
) -> Result<(), taffy::TaffyError> {
    if run.is_empty() {
        return Ok(());
    }
    let style = Style {
        display: Display::Flex,
        flex_wrap: if matches!(
            metrics.whitespace,
            WhiteSpaceMetric::NoWrap | WhiteSpaceMetric::Pre
        ) {
            FlexWrap::NoWrap
        } else {
            FlexWrap::Wrap
        },
        align_items: AlignItems::START,
        align_content: AlignContent::START,
        justify_content: metrics.align.justify(),
        size: Size {
            width: if full_width {
                Dimension::from_percent(1.0)
            } else {
                Dimension::AUTO
            },
            height: Dimension::AUTO,
        },
        ..Style::default()
    };
    children.push(tree.new_with_children(style, run)?);
    run.clear();
    Ok(())
}
#[derive(Clone, Copy)]
struct BoxRect {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
}

fn taffy_subtree_bounds(
    tree: &TaffyTree<TextMeasureContext<'_>>,
    tid: NodeId,
    owners: &HashMap<NodeId, HtmlId>,
    styles: &[Style],
) -> Option<[f32; 4]> {
    let layout = tree.unrounded_layout(tid);
    let mut bounds = [
        0.0,
        0.0,
        project_extent(layout.size.width),
        project_extent(layout.size.height),
    ];
    for child in tree.children(tid).ok()? {
        let child_layout = tree.unrounded_layout(child);
        let nested_clip = owners.get(&child).is_some_and(|&id| {
            styles[id].overflow.x != Overflow::Visible
                || styles[id].overflow.y != Overflow::Visible
        });
        let [left, top, width, height] = if nested_clip {
            [
                0.0,
                0.0,
                project_extent(child_layout.size.width),
                project_extent(child_layout.size.height),
            ]
        } else {
            taffy_subtree_bounds(tree, child, owners, styles)?
        };
        let left = project_position(child_layout.location.x) + left;
        let top = project_position(child_layout.location.y) + top;
        let right = bounds[2].max(left + width);
        let bottom = bounds[3].max(top + height);
        bounds[2] = project_extent(right);
        bounds[3] = project_extent(bottom);
    }
    Some(bounds)
}
impl BoxRect {
    fn json(&self) -> serde_json::Value {
        serde_json::json!({"left":self.left,"top":self.top,"right":self.left+self.width,"bottom":self.top+self.height,"width":self.width,"height":self.height})
    }
    fn bounds(rects: &[Self]) -> Option<Self> {
        let first = *rects.first()?;
        Some(rects.iter().skip(1).fold(first, |a, b| {
            let left = a.left.min(b.left);
            let top = a.top.min(b.top);
            Self {
                left,
                top,
                width: (a.left + a.width).max(b.left + b.width) - left,
                height: (a.top + a.height).max(b.top + b.height) - top,
            }
        }))
    }
}

fn clip_rect(clip: ClipRef, fragments: &[Vec<BoxRect>]) -> Option<[f32; 4]> {
    let reference = BoxRect::bounds(fragments.get(clip.owner)?)?;
    let left = reference.left + clip.inset.left.resolve(reference.width);
    let right = reference.left + reference.width
        - clip.inset.right.resolve(reference.width);
    let top = reference.top + clip.inset.top.resolve(reference.height);
    let bottom = reference.top + reference.height
        - clip.inset.bottom.resolve(reference.height);
    (right > left && bottom > top).then_some([left, top, right - left, bottom - top])
}

fn intersect_rect(a: [f32; 4], b: [f32; 4]) -> Option<[f32; 4]> {
    let left = a[0].max(b[0]);
    let top = a[1].max(b[1]);
    let right = (a[0] + a[2]).min(b[0] + b[2]);
    let bottom = (a[1] + a[3]).min(b[1] + b[3]);
    (right > left && bottom > top).then_some([left, top, right - left, bottom - top])
}

/// `None` means unbounded; `Some` with a zero extent is a deliberately empty
/// clip and must not become unbounded again when combined with another clip.
fn intersect_clips(a: Option<[f32; 4]>, b: Option<[f32; 4]>) -> Option<[f32; 4]> {
    match (a, b) {
        (None, None) => None,
        (Some(clip), None) | (None, Some(clip)) => Some(clip),
        (Some(a), Some(b)) => Some(intersect_rect(a, b).unwrap_or([0.0, 0.0, 0.0, 0.0])),
    }
}

fn clip_to_rect(rect: [f32; 4], clip: Option<[f32; 4]>) -> Option<[f32; 4]> {
    clip.map_or(Some(rect), |clip| intersect_rect(rect, clip))
}

fn overflow_clip(
    overflow: Point<Overflow>,
    viewport_owner: bool,
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    border: [f32; 4],
) -> Option<[f32; 4]> {
    let clips = |value: Overflow| {
        matches!(value, Overflow::Hidden | Overflow::Clip)
            || matches!(value, Overflow::Scroll) && !viewport_owner
    };
    let clip_x = clips(overflow.x);
    let clip_y = clips(overflow.y);
    if !clip_x && !clip_y {
        return None;
    }
    let [top_border, right_border, bottom_border, left_border] = border;
    let (left_edge, right_edge) = if clip_x {
        (
            left + left_border,
            (left + width - right_border).max(left + left_border),
        )
    } else {
        (-MAX_DOCUMENT_EDGE, MAX_DOCUMENT_EDGE)
    };
    let (top_edge, bottom_edge) = if clip_y {
        (
            top + top_border,
            (top + height - bottom_border).max(top + top_border),
        )
    } else {
        (-MAX_DOCUMENT_EDGE, MAX_DOCUMENT_EDGE)
    };
    Some([
        left_edge,
        top_edge,
        right_edge - left_edge,
        bottom_edge - top_edge,
    ])
}

fn translation_x(translate: Option<TranslateRef>, fragments: &[Vec<BoxRect>]) -> f32 {
    let Some(translate) = translate else {
        return 0.0;
    };
    let Some(fragments) = fragments.get(translate.owner) else {
        return 0.0;
    };
    BoxRect::bounds(fragments)
        .map_or(0.0, |reference| translate.x.resolve(reference.width))
}

fn translation_y(translate: Option<TranslateRef>, fragments: &[Vec<BoxRect>]) -> f32 {
    let Some(translate) = translate else {
        return 0.0;
    };
    let Some(fragments) = fragments.get(translate.owner) else {
        return 0.0;
    };
    BoxRect::bounds(fragments)
        .map_or(0.0, |reference| translate.y.resolve(reference.height))
}
fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn visual_lines(context: &TextMeasureContext<'_>, width: f32) -> Vec<String> {
    let mut lines = Vec::new();
    for_each_visual_line(
        &context.text,
        context.metrics.whitespace,
        width,
        context.metrics.font_size,
        |line| lines.push(line.to_owned()),
    );
    lines
}

fn visual_line_count(
    text: &str,
    whitespace: WhiteSpaceMetric,
    width: f32,
    font_size: f32,
) -> usize {
    let mut count = 0;
    for_each_visual_line(text, whitespace, width, font_size, |_| count += 1);
    count
}

// Measurement and emission must wrap the same Unicode characters. In
// particular, pre-wrap spaces consume columns just like visible letters.
// Walking borrowed slices keeps Taffy's repeated measurements allocation-free.
fn for_each_visual_line(
    text: &str,
    whitespace: WhiteSpaceMetric,
    width: f32,
    font_size: f32,
    mut emit: impl FnMut(&str),
) {
    if !font_size.is_finite() || font_size <= 0.0 {
        return;
    }
    let text = if matches!(whitespace, WhiteSpaceMetric::Normal) {
        // The leaf's natural width still reserves its inter-word spacing.
        // A trailing collapsed space must not create a second visual line.
        text.trim_end_matches(is_css_space)
    } else {
        text
    };
    if text.is_empty()
        && !matches!(
            whitespace,
            WhiteSpaceMetric::Pre | WhiteSpaceMetric::PreWrap
        )
    {
        return;
    }
    let advance = text_advance(font_size);
    let width = f64::from(width);
    // Taffy stores measured widths as f32. Allow only that conversion's
    // rounding error; an exact character fit must not lose a whole column.
    let rounding_slack = width.abs() * f64::from(f32::EPSILON);
    let columns = if advance > 0.0 {
        ((width + rounding_slack) / advance).floor().max(1.0) as usize
    } else {
        usize::MAX
    };
    let nowrap = matches!(whitespace, WhiteSpaceMetric::Pre | WhiteSpaceMetric::NoWrap);
    for line in text.split('\n') {
        if nowrap || line.is_empty() {
            emit(line);
            continue;
        }
        let mut start = 0;
        let mut used = 0;
        for (index, _) in line.char_indices() {
            if used == columns {
                emit(&line[start..index]);
                start = index;
                used = 0;
            }
            used += 1;
        }
        emit(&line[start..]);
    }
}

fn used_for_layout(name: &str) -> bool {
    if name.starts_with("--") {
        return true;
    }
    matches!(
        name,
        "width"
            | "height"
            | "aspect-ratio"
            | "min-width"
            | "min-height"
            | "max-width"
            | "max-height"
            | "box-sizing"
            | "margin"
            | "margin-top"
            | "margin-right"
            | "margin-bottom"
            | "margin-left"
            | "margin-inline"
            | "margin-inline-start"
            | "margin-inline-end"
            | "grid-template-columns"
            | "grid-template-rows"
            | "gap"
            | "row-gap"
            | "column-gap"
            | "align-items"
            | "justify-content"
            | "padding"
            | "padding-top"
            | "padding-right"
            | "padding-bottom"
            | "padding-left"
            | "border"
            | "border-top"
            | "border-right"
            | "border-bottom"
            | "border-left"
            | "border-width"
            | "border-style"
            | "border-top-width"
            | "border-right-width"
            | "border-bottom-width"
            | "border-left-width"
            | "border-top-style"
            | "border-right-style"
            | "border-bottom-style"
            | "border-left-style"
            | "position"
            | "overflow"
            | "overflow-x"
            | "overflow-y"
            | "top"
            | "right"
            | "bottom"
            | "left"
            | "display"
            | "font"
            | "font-size"
            | "color"
            | "background-color"
            | "background"
            | "border-color"
            | "border-top-color"
            | "border-radius"
            | "border-top-left-radius"
            | "border-top-right-radius"
            | "border-bottom-right-radius"
            | "border-bottom-left-radius"
            | "opacity"
            | "animation"
            | "animation-name"
            | "animation-duration"
            | "animation-timing-function"
            | "animation-iteration-count"
            | "animation-direction"
            | "animation-play-state"
            | "animation-delay"
            | "animation-fill-mode"
            | "clip-path"
            | "transform"
            | "visibility"
            | "line-height"
            | "text-align"
            | "white-space"
            | "flex-grow"
            | "flex-shrink"
            | "flex-direction"
    )
}
fn unused_properties(
    rules: &[lightningcss::rules::CssRule<'static>],
    unused: &mut alloc::collections::BTreeSet<String>,
) {
    use lightningcss::rules::CssRule;
    for rule in rules {
        match rule {
            CssRule::Style(rule) => {
                for property in rule
                    .declarations
                    .declarations
                    .iter()
                    .chain(&rule.declarations.important_declarations)
                {
                    let name = property.property_id().name().to_owned();
                    if !used_for_layout(&name) {
                        unused.insert(name);
                    }
                }
                unused_properties(&rule.rules.0, unused);
            }
            CssRule::Media(rule) => unused_properties(&rule.rules.0, unused),
            _ => {}
        }
    }
}

fn is_css_space(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\n' | '\r' | '\u{000c}')
}

#[cfg(test)]
mod cascade_index_tests {
    use super::*;
    use static_self::IntoOwned;
    #[test]
    fn unrelated_rules_do_not_increase_a_nodes_candidate_set() {
        let document = rp5::parse("<div id='box' class='target target' data-size='wide'></div>");
        let node = document
            .nodes
            .iter()
            .enumerate()
            .find_map(|(id, _)| {
                document.element(id).and_then(|(_, _, attrs)| {
                    attrs
                        .iter()
                        .any(|attr| attr.name == "id" && attr.value == "box")
                        .then_some(id)
                })
            })
            .unwrap();
        let mut source =
            String::from(".target,#box{width:83px}[data-size]{height:47px}*{margin:0}");
        for i in 0..2000 {
            write!(source, ".unrelated{i}{{width:42px}}").unwrap();
        }
        let mut css = Css::default();
        css.add_sheet(
            lightningcss::stylesheet::StyleSheet::parse(&source, Default::default())
                .unwrap()
                .into_owned(),
        );
        let index = CascadeIndex::new(
            &css,
            ResolveContext {
                calculations: None,
                viewport: (1280, 720),
                font_size: 11.0,
                root_font_size: 11.0,
            },
        );
        let mut candidates = Vec::new();
        index.candidates(&document, node, &mut candidates);
        assert_eq!(index.styles.len(), 2003);
        let mut styles: Vec<_> = candidates
            .iter()
            .map(|&id| index.selectors[id].style)
            .collect();
        styles.dedup();
        assert_eq!(styles, vec![0, 1, 2]);
    }
}
