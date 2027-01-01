//! One-shot CSS parsing. HTML extraction stays in rp5; CSS syntax belongs to Lightning CSS.
#[cfg(target_os = "trueos")]
use num_traits::Float;
#[cfg(test)]
use alloc::format;
use alloc::{string::{String, ToString}, vec::Vec, borrow::ToOwned, vec};
use hashbrown::{HashMap, HashSet};
#[cfg(not(target_os = "trueos"))]
use std::sync::{Arc, RwLock};
#[cfg(target_os = "trueos")]
use alloc::rc::Rc;
#[cfg(target_os = "trueos")]
use core::cell::RefCell;
use crate::execution::{Duration, Instant};

use lightningcss::rules::CssRule;
use lightningcss::stylesheet::{ParserOptions, StyleAttribute, StyleSheet};
use static_self::IntoOwned;
use trueos::logl;
use url::Url;
#[path = "style_index.rs"]
mod style_index;
pub(super) use style_index::{PreparedRule, PreparedRules, PreparedSelector, SelectorKey};

#[derive(Default)]
pub(super) struct Css {
    pub sheets: Vec<StyleSheet<'static>>,
    pub prepared_sheets: Vec<PreparedRules>,
    pub inline_by_node: HashMap<rp5::NodeId, usize>,
    pub attributes: Vec<(rp5::NodeId, StyleAttribute<'static>)>,
    downloads: HashMap<u32, Url>,
    fetch: crate::fetch::Client,
    requested: HashSet<String>,
    pub sources: Vec<CssSource>,
    pub roots: Vec<RootStylesheet>,
    pub external_sheets: HashMap<String, usize>,
    keyframes: HashMap<String, Keyframes>,
    started: Option<Instant>,
    source_bytes: usize,
    frozen: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum MotionLength {
    Percent(f32),
    Px(f32),
}

impl MotionLength {
    pub(super) fn resolve(self, reference: f32) -> f32 {
        match self {
            Self::Percent(value) => reference * value / 100.0,
            Self::Px(value) => value,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ClipInset {
    pub top: MotionLength,
    pub right: MotionLength,
    pub bottom: MotionLength,
    pub left: MotionLength,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ClipValue {
    None,
    Inset(ClipInset),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct TransformMotion {
    pub translate_x: Option<MotionLength>,
    pub translate_y: Option<MotionLength>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct PaintSample {
    pub opacity: Option<f32>,
    pub clip_path: Option<ClipValue>,
    pub translate_x: Option<MotionLength>,
    pub translate_y: Option<MotionLength>,
    pub color: Option<[u8; 4]>,
}

#[derive(Clone, Copy, Debug, Default)]
struct PaintKeyframe {
    offset: f32,
    opacity: Option<f32>,
    clip_path: Option<ClipValue>,
    translate_x: Option<MotionLength>,
    translate_y: Option<MotionLength>,
    color: Option<[u8; 4]>,
}

#[derive(Clone, Debug, Default)]
struct Keyframes {
    frames: Vec<PaintKeyframe>,
}

const MAX_STYLESHEETS: usize = 16;
const MAX_SHEET_BYTES: usize = 4 * 1024 * 1024;
const MAX_CSS_BYTES: usize = 8 * 1024 * 1024;
const MAX_PARSE_WARNINGS: usize = 8;
const CSS_WAIT: Duration = Duration::from_millis(2_000);

pub(super) struct RootStylesheet {
    pub source: SheetReference,
    pub media: Option<lightningcss::media_query::MediaList<'static>>,
}
pub(super) enum SheetReference {
    Embedded(usize),
    External(String),
}

pub(super) struct CssSource {
    pub node: Option<rp5::NodeId>,
    pub inline: bool,
    pub origin: String,
    pub code: String,
}

/// Frozen CSS inputs that can be rehydrated by the JavaScript worker without
/// network access, so geometry can answer for the live page tree.
#[derive(Clone)]
pub(super) struct CssSnapshot {
    revision: u64,
    sheets: Vec<(String, String)>,
    roots: Vec<RootSnapshot>,
    external_sheets: Vec<(String, usize)>,
}

#[derive(Clone)]
enum RootSnapshot {
    Embedded { index: usize, media: Option<String> },
    External { url: String, media: Option<String> },
}

impl CssSnapshot {
    pub(super) fn revision(&self) -> u64 {
        self.revision
    }
}

impl Css {
    /// Replace only the live inline-style inputs. Frozen author stylesheets and
    /// their prepared selector index remain shared across repaint revisions.
    pub fn refresh_inline(&mut self, document: &rp5::Document) {
        self.attributes.clear();
        self.inline_by_node.clear();
        let mut bytes = 0usize;
        for node in 0..document.nodes.len() {
            let Some((_, _, attributes)) = document.element(node) else {
                continue;
            };
            let Some(code) = attributes
                .iter()
                .find(|attribute| attribute.namespace.is_none() && attribute.name == "style")
                .map(|attribute| attribute.value.as_str())
            else {
                continue;
            };
            if bytes.saturating_add(code.len()) > MAX_CSS_BYTES {
                break;
            }
            bytes += code.len();
            if let Ok(style) = StyleAttribute::parse(
                code,
                ParserOptions {
                    error_recovery: true,
                    ..ParserOptions::default()
                },
            ) {
                self.add_attribute(node, style.into_owned());
            }
        }
    }

    pub fn parse_document(&mut self, document: &rp5::Document, page_url: &str) {
        self.started = Some(Instant::now());
        let Ok(mut base) = Url::parse(page_url) else {
            return;
        };
        let mut nodes = Vec::new();
        let mut pending = vec![document.root];
        while let Some(id) = pending.pop() {
            nodes.push(id);
            pending.extend(document.nodes[id].children.iter().rev().copied());
        }
        // HTML's first base[href] applies to all document-relative CSS URLs.
        for &id in &nodes {
            if let Some(("base", rp5::Namespace::Html, attrs)) = document.element(id) {
                if let Some(href) = attribute(attrs, "href") {
                    if let Ok(resolved) = base.join(href) {
                        base = resolved;
                    }
                    break;
                }
            }
        }
        for id in nodes {
            let Some((name, namespace, attrs)) = document.element(id) else {
                continue;
            };
            if let Some(code) = attribute(attrs, "style") {
                if !self.admit_source(code.len()) {
                    continue;
                }
                self.sources.push(CssSource {
                    node: Some(id),
                    inline: true,
                    origin: base.to_string(),
                    code: code.to_owned(),
                });
                let warnings = parse_warnings();
                let options = ParserOptions {
                    filename: base.to_string(),
                    error_recovery: true,
                    warnings: Some(warnings.clone()),
                    ..ParserOptions::default()
                };
                let result = StyleAttribute::parse(code, options);
                report_recoveries(&warnings, format_args!("inline CSS node={id}"));
                match result {
                    Ok(style) => self.add_attribute(id, style.into_owned()),
                    Err(error) => report(format_args!("inline CSS node={id}: {error}")),
                }
            }
            if name == "style"
                && matches!(namespace, rp5::Namespace::Html | rp5::Namespace::Svg)
                && attribute(attrs, "type")
                    .is_none_or(|value| value.is_empty() || value.eq_ignore_ascii_case("text/css"))
            {
                let code = document.text_content(id);
                if !self.admit_source(code.len()) {
                    continue;
                }
                self.sources.push(CssSource {
                    node: Some(id),
                    inline: false,
                    origin: base.to_string(),
                    code: code.clone(),
                });
                if let Some(index) = self.parse_sheet(&code, &base) {
                    self.roots.push(RootStylesheet {
                        source: SheetReference::Embedded(index),
                        media: parse_media(attribute(attrs, "media")),
                    });
                }
            }
            if name == "link"
                && namespace == rp5::Namespace::Html
                && attribute(attrs, "rel").is_some_and(|rel| {
                    rel.split_ascii_whitespace()
                        .any(|token| token.eq_ignore_ascii_case("stylesheet"))
                })
            {
                if let Some(href) = attribute(attrs, "href") {
                    if let Some(url) = self.request(&base, href) {
                        self.roots.push(RootStylesheet {
                            source: SheetReference::External(url),
                            media: parse_media(attribute(attrs, "media")),
                        });
                    }
                }
            }
        }
        self.report_counts();
    }

    fn parse_sheet(&mut self, code: &str, source: &Url) -> Option<usize> {
        let warnings = parse_warnings();
        let options = ParserOptions {
            filename: source.to_string(),
            // Web stylesheets recover at invalid rules and declarations, so one
            // malformed selector must not discard unrelated responsive rules.
            error_recovery: true,
            warnings: Some(warnings.clone()),
            ..ParserOptions::default()
        };
        let result = StyleSheet::parse(code, options);
        report_recoveries(&warnings, format_args!("CSS {source}"));
        match result {
            Ok(sheet) => {
                // Only stylesheet imports are downloaded. Images, fonts and scripts are untouched.
                for rule in &sheet.rules.0 {
                    if let CssRule::Import(import) = rule {
                        self.request(source, &import.url);
                    }
                }
                Some(self.add_sheet(sheet.into_owned()))
            }
            Err(error) => {
                report(format_args!("CSS {source}: {error}"));
                None
            }
        }
    }

    pub fn add_sheet(&mut self, sheet: StyleSheet<'static>) -> usize {
        let index = self.sheets.len();
        self.prepared_sheets.push(PreparedRules::new(
            &sheet.rules.0,
            sheet.sources.first().map(String::as_str).unwrap_or(""),
        ));
        collect_keyframes(&sheet.rules.0, &mut self.keyframes);
        self.sheets.push(sheet);
        index
    }

    pub(super) fn animation_time_ms(&self) -> f32 {
        self.started
            .map(|started| started.elapsed().as_millis() as f32)
            .unwrap_or(f32::INFINITY)
    }

    pub(super) fn has_paint_animation(&self, name: &str) -> bool {
        self.keyframes.get(name).is_some_and(|keyframes| {
            keyframes
                .frames
                .iter()
                .any(|frame| {
                    frame.opacity.is_some()
                        || frame.clip_path.is_some()
                        || frame.translate_x.is_some()
                        || frame.translate_y.is_some()
                        || frame.color.is_some()
                })
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn sample_animation(
        &self,
        name: &str,
        time_ms: f32,
        duration_ms: f32,
        delay_ms: f32,
        timing: &lightningcss::values::easing::EasingFunction,
        iterations: Option<f32>,
        direction: &lightningcss::properties::animation::AnimationDirection,
        fill_backwards: bool,
        fill_forwards: bool,
        base_opacity: f32,
        base_clip: ClipValue,
        base_translate_x: MotionLength,
        base_translate_y: MotionLength,
        base_color: [u8; 4],
    ) -> Option<PaintSample> {
        use lightningcss::properties::animation::AnimationDirection;

        let keyframes = self.keyframes.get(name)?;
        if keyframes.frames.is_empty() || !duration_ms.is_finite() || duration_ms <= 0.0 {
            return None;
        }
        let local_time = time_ms - delay_ms;
        let total = iterations.unwrap_or(f32::INFINITY) * duration_ms;
        let (iteration, within) = if local_time < 0.0 {
            if !fill_backwards {
                return None;
            }
            (0.0, 0.0)
        } else if local_time >= total {
            if !fill_forwards || !total.is_finite() {
                return None;
            }
            let count = iterations.unwrap_or(1.0);
            let whole = count.floor();
            let fraction = count - whole;
            if fraction > 0.0 {
                (whole, fraction)
            } else {
                ((whole - 1.0).max(0.0), 1.0)
            }
        } else {
            let iteration = (local_time / duration_ms).floor();
            (iteration, local_time / duration_ms - iteration)
        };
        let reverse = match direction {
            AnimationDirection::Normal => false,
            AnimationDirection::Reverse => true,
            AnimationDirection::Alternate => (iteration as i64) & 1 != 0,
            AnimationDirection::AlternateReverse => (iteration as i64) & 1 == 0,
        };
        let progress = if reverse { 1.0 - within } else { within };
        Some(sample_paint(
            &keyframes.frames,
            progress.clamp(0.0, 1.0),
            timing,
            base_opacity,
            base_clip,
            base_translate_x,
            base_translate_y,
            base_color,
        ))
    }

    pub fn add_attribute(&mut self, node: rp5::NodeId, style: StyleAttribute<'static>) {
        self.inline_by_node.insert(node, self.attributes.len());
        self.attributes.push((node, style));
    }

    fn request(&mut self, base: &Url, reference: &str) -> Option<String> {
        if self.frozen || reference.len() > 4096 {
            return None;
        }
        let mut url = match base.join(reference) {
            Ok(url) => url,
            Err(error) => {
                report(format_args!("CSS URL {reference:?}: {error}"));
                return None;
            }
        };
        url.set_fragment(None);
        if self.requested.contains(url.as_str()) {
            return Some(url.to_string());
        }
        if !crate::resource_url::allowed(&url) {
            report(format_args!(
                "CSS URL unsupported by resource downloader: {url}"
            ));
            return None;
        }
        if self.requested.len() >= MAX_STYLESHEETS {
            return None;
        }
        self.requested.insert(url.to_string());
        match self.fetch.get(url.as_str()) {
            Ok(operation) => {
                self.downloads.insert(operation, url.clone());
            }
            Err(code) => report(format_args!("CSS download start {url}: {code}")),
        }
        Some(url.to_string())
    }

    pub fn poll_downloads(&mut self) {
        if self
            .started
            .is_some_and(|started| started.elapsed() >= CSS_WAIT)
        {
            self.freeze();
            return;
        }
        let completed: Vec<_> = self
            .downloads
            .keys()
            .copied()
            .filter(|&operation| !matches!(self.fetch.result_len(operation), Err(-8)))
            .take(4)
            .collect();
        for operation in completed {
            let source = self.downloads.remove(&operation).unwrap();
            let result = match self.fetch.result_len(operation) {
                Ok(_) if !matches!(self.fetch.status(operation), Ok(200..=299)) => Err(-12),
                Ok(len) if self.admit_source(len) => self.fetch.read(operation),
                Ok(_) => Err(-4),
                Err(code) => Err(code),
            };
            let _ = self.fetch.discard(operation);
            match result {
                Ok(bytes) => {
                    let code = String::from_utf8_lossy(&bytes).into_owned();
                    self.sources.push(CssSource {
                        node: None,
                        inline: false,
                        origin: source.to_string(),
                        code: code.clone(),
                    });
                    if let Some(index) = self.parse_sheet(&code, &source) {
                        self.external_sheets.insert(source.to_string(), index);
                    }
                }
                Err(code) => report(format_args!("CSS download {source}: {code}")),
            }
            self.report_counts();
        }
    }

    pub fn is_pending(&self) -> bool {
        !self.downloads.is_empty()
    }

    fn admit_source(&mut self, len: usize) -> bool {
        if len > MAX_SHEET_BYTES || len > MAX_CSS_BYTES.saturating_sub(self.source_bytes) {
            return false;
        }
        self.source_bytes += len;
        true
    }

    pub(super) fn snapshot(&self, revision: u64) -> CssSnapshot {
        let sheets = self
            .sheets
            .iter()
            .map(|sheet| {
                let origin = sheet.sources.first().cloned().unwrap_or_default();
                let code = sheet
                    .to_css(lightningcss::printer::PrinterOptions::default())
                    .map(|result| result.code)
                    .unwrap_or_default();
                (origin, code)
            })
            .collect();
        let roots = self
            .roots
            .iter()
            .map(|root| {
                let media = root.media.as_ref().map(media_css);
                match &root.source {
                    SheetReference::Embedded(index) => RootSnapshot::Embedded {
                        index: *index,
                        media,
                    },
                    SheetReference::External(url) => RootSnapshot::External {
                        url: url.clone(),
                        media,
                    },
                }
            })
            .collect();
        CssSnapshot {
            revision,
            sheets,
            roots,
            external_sheets: self
                .external_sheets
                .iter()
                .map(|(url, index)| (url.clone(), *index))
                .collect(),
        }
    }

    /// Rebuild a frozen layout-only CSS view inside the JavaScript worker.
    pub(super) fn from_snapshot(snapshot: &CssSnapshot, document: &rp5::Document) -> Option<Self> {
        let mut css = Self::default();
        css.started = Some(Instant::now());
        css.frozen = true;
        for (origin, code) in &snapshot.sheets {
            let style = StyleSheet::parse(
                code,
                ParserOptions {
                    filename: origin.clone(),
                    error_recovery: true,
                    ..ParserOptions::default()
                },
            )
            .ok()?
            .into_owned();
            css.add_sheet(style);
        }
        css.roots = snapshot
            .roots
            .iter()
            .map(|root| match root {
                RootSnapshot::Embedded { index, media } => RootStylesheet {
                    source: SheetReference::Embedded(*index),
                    media: media.as_deref().and_then(|value| parse_media(Some(value))),
                },
                RootSnapshot::External { url, media } => RootStylesheet {
                    source: SheetReference::External(url.clone()),
                    media: media.as_deref().and_then(|value| parse_media(Some(value))),
                },
            })
            .collect();
        for (url, index) in &snapshot.external_sheets {
            css.external_sheets.insert(url.clone(), *index);
        }
        for (node, _) in document.nodes.iter().enumerate() {
            let Some((_, _, attributes)) = document.element(node) else {
                continue;
            };
            let Some(attribute) = attributes
                .iter()
                .find(|attribute| attribute.namespace.is_none() && attribute.name == "style")
            else {
                continue;
            };
            if let Ok(style) = StyleAttribute::parse(
                &attribute.value,
                ParserOptions {
                    error_recovery: true,
                    ..ParserOptions::default()
                },
            ) {
                css.add_attribute(node, style.into_owned());
            }
        }
        Some(css)
    }

    /// Layout uses the styles collected so far. Late CSS never moves an already
    /// published image box or delays text indefinitely.
    pub fn freeze(&mut self) {
        if !self.downloads.is_empty() {
            report(format_args!(
                "stylesheet deadline reached; using collected styles"
            ));
        }
        for (operation, _) in self.downloads.drain() {
            let _ = self.fetch.discard(operation);
        }
        self.frozen = true;
    }

    fn report_counts(&self) {
        crate::logging::log(
            logl::level::INFO,
            format_args!(
                "hull: Lightning CSS parsed sheets={} inline={} pending={}",
                self.sheets.len(),
                self.attributes.len(),
                self.downloads.len()
            ),
        );
    }
}

impl Drop for Css {
    fn drop(&mut self) {
        for &operation in self.downloads.keys() {
            let _ = self.fetch.discard(operation);
        }
    }
}

fn collect_keyframes(
    rules: &[lightningcss::rules::CssRule<'static>],
    animations: &mut HashMap<String, Keyframes>,
) {
    use lightningcss::properties::Property;
    use lightningcss::rules::CssRule;
    use lightningcss::rules::keyframes::{KeyframeSelector, KeyframesName};

    for rule in rules {
        match rule {
            CssRule::Keyframes(rule) => {
                let name = match &rule.name {
                    KeyframesName::Ident(name) => name.0.as_ref(),
                    KeyframesName::Custom(name) => name.as_ref(),
                };
                let mut frames: Vec<PaintKeyframe> = Vec::new();
                for keyframe in &rule.keyframes {
                    for selector in &keyframe.selectors {
                        let offset = match selector {
                            KeyframeSelector::From => 0.0,
                            KeyframeSelector::To => 1.0,
                            KeyframeSelector::Percentage(value) => value.0 as f32,
                            KeyframeSelector::TimelineRangePercentage(_) => continue,
                        };
                        let mut frame = PaintKeyframe {
                            offset: offset.clamp(0.0, 1.0),
                            ..PaintKeyframe::default()
                        };
                        for property in &keyframe.declarations.declarations {
                            match property {
                                Property::Opacity(value) => frame.opacity = Some(value.0 as f32),
                                Property::Color(value) => {
                                    if let Ok(lightningcss::values::color::CssColor::RGBA(rgba)) =
                                        value.to_rgb()
                                    {
                                        frame.color =
                                            Some([rgba.red, rgba.green, rgba.blue, rgba.alpha]);
                                    }
                                }
                                Property::ClipPath(value, _) => {
                                    frame.clip_path = Some(clip_value(value));
                                }
                                Property::Transform(value, _) => {
                                    let motion = transform_motion(value);
                                    frame.translate_x = motion.translate_x;
                                    frame.translate_y = motion.translate_y;
                                }
                                _ => {}
                            }
                        }
                        if let Some(existing) = frames
                            .iter_mut()
                            .find(|existing| existing.offset == frame.offset)
                        {
                            if frame.opacity.is_some() {
                                existing.opacity = frame.opacity;
                            }
                            if frame.clip_path.is_some() {
                                existing.clip_path = frame.clip_path;
                            }
                            if frame.translate_x.is_some() {
                                existing.translate_x = frame.translate_x;
                            }
                            if frame.translate_y.is_some() {
                                existing.translate_y = frame.translate_y;
                            }
                            if frame.color.is_some() {
                                existing.color = frame.color;
                            }
                        } else {
                            frames.push(frame);
                        }
                    }
                }
                frames.sort_by(|a, b| a.offset.total_cmp(&b.offset));
                // Later definitions win, matching document stylesheet order.
                animations.insert(name.to_owned(), Keyframes { frames });
            }
            CssRule::Media(rule) => collect_keyframes(&rule.rules.0, animations),
            CssRule::Supports(rule) => collect_keyframes(&rule.rules.0, animations),
            CssRule::LayerBlock(rule) => collect_keyframes(&rule.rules.0, animations),
            _ => {}
        }
    }
}

pub(super) fn clip_value(value: &lightningcss::properties::masking::ClipPath<'_>) -> ClipValue {
    use lightningcss::properties::masking::ClipPath;
    use lightningcss::values::shape::BasicShape;

    let ClipPath::Shape { shape, .. } = value else {
        return ClipValue::None;
    };
    let BasicShape::Inset(inset) = shape.as_ref() else {
        return ClipValue::None;
    };
    let edge = |value: &lightningcss::values::length::LengthPercentage| {
        use lightningcss::values::length::LengthValue;
        use lightningcss::values::percentage::DimensionPercentage;
        match value {
            DimensionPercentage::Percentage(value) => Some(MotionLength::Percent(value.0 as f32)),
            DimensionPercentage::Dimension(LengthValue::Px(value)) => {
                Some(MotionLength::Px(*value as f32))
            }
            _ => None,
        }
    };
    let (Some(top), Some(right), Some(bottom), Some(left)) = (
        edge(&inset.rect.0),
        edge(&inset.rect.1),
        edge(&inset.rect.2),
        edge(&inset.rect.3),
    ) else {
        return ClipValue::None;
    };
    ClipValue::Inset(ClipInset {
        top,
        right,
        bottom,
        left,
    })
}

pub(super) fn transform_motion(
    value: &lightningcss::properties::transform::TransformList,
) -> TransformMotion {
    use lightningcss::properties::transform::Transform;
    use lightningcss::values::length::LengthValue;
    use lightningcss::values::percentage::DimensionPercentage;

    let length = |value: &DimensionPercentage<LengthValue>| match value {
        DimensionPercentage::Percentage(value) => Some(MotionLength::Percent(value.0 as f32)),
        DimensionPercentage::Dimension(LengthValue::Px(value)) => Some(MotionLength::Px(*value as f32)),
        _ => None,
    };
    let mut motion = TransformMotion::default();
    for transform in &value.0 {
        match transform {
            Transform::TranslateX(value) => motion.translate_x = length(value),
            Transform::TranslateY(value) => motion.translate_y = length(value),
            Transform::Translate(x, y) | Transform::Translate3d(x, y, _) => {
                motion.translate_x = length(x);
                motion.translate_y = length(y);
            }
            _ => {}
        }
    }
    motion
}

fn sample_paint(
    frames: &[PaintKeyframe],
    progress: f32,
    timing: &lightningcss::values::easing::EasingFunction,
    base_opacity: f32,
    base_clip: ClipValue,
    base_translate_x: MotionLength,
    base_translate_y: MotionLength,
    base_color: [u8; 4],
) -> PaintSample {
    PaintSample {
        opacity: sample_channel(
            frames,
            progress,
            timing,
            base_opacity,
            |frame| frame.opacity,
            |from, to, t| from + (to - from) * t,
        )
        .map(|value| value.clamp(0.0, 1.0)),
        clip_path: sample_channel(
            frames,
            progress,
            timing,
            base_clip,
            |frame| frame.clip_path,
            interpolate_clip,
        ),
        translate_x: sample_channel(
            frames,
            progress,
            timing,
            base_translate_x,
            |frame| frame.translate_x,
            interpolate_motion_length,
        ),
        translate_y: sample_channel(
            frames,
            progress,
            timing,
            base_translate_y,
            |frame| frame.translate_y,
            interpolate_motion_length,
        ),
        color: sample_channel(
            frames,
            progress,
            timing,
            base_color,
            |frame| frame.color,
            interpolate_color,
        ),
    }
}

fn interpolate_color(from: [u8; 4], to: [u8; 4], t: f32) -> [u8; 4] {
    [
        (f32::from(from[0]) + (f32::from(to[0]) - f32::from(from[0])) * t)
            .round()
            .clamp(0.0, 255.0) as u8,
        (f32::from(from[1]) + (f32::from(to[1]) - f32::from(from[1])) * t)
            .round()
            .clamp(0.0, 255.0) as u8,
        (f32::from(from[2]) + (f32::from(to[2]) - f32::from(from[2])) * t)
            .round()
            .clamp(0.0, 255.0) as u8,
        (f32::from(from[3]) + (f32::from(to[3]) - f32::from(from[3])) * t)
            .round()
            .clamp(0.0, 255.0) as u8,
    ]
}

fn sample_channel<T: Copy>(
    frames: &[PaintKeyframe],
    progress: f32,
    timing: &lightningcss::values::easing::EasingFunction,
    base: T,
    value: impl Fn(&PaintKeyframe) -> Option<T>,
    interpolate: impl Fn(T, T, f32) -> T,
) -> Option<T> {
    let mut previous_offset = 0.0_f32;
    let mut previous = base;
    for frame in frames {
        let Some(next) = value(frame) else {
            continue;
        };
        if frame.offset <= progress {
            previous_offset = frame.offset;
            previous = next;
            continue;
        }
        let span = frame.offset - previous_offset;
        let local = if span > 0.0 {
            (progress - previous_offset) / span
        } else {
            1.0
        };
        return Some(interpolate(previous, next, ease(timing, local.clamp(0.0, 1.0))));
    }
    if progress >= 1.0 {
        Some(previous)
    } else {
        let span = 1.0 - previous_offset;
        let local = if span > 0.0 {
            (progress - previous_offset) / span
        } else {
            1.0
        };
        Some(interpolate(previous, base, ease(timing, local.clamp(0.0, 1.0))))
    }
}

fn interpolate_motion_length(
    from: MotionLength,
    to: MotionLength,
    progress: f32,
) -> MotionLength {
    match (from, to) {
        (MotionLength::Percent(from), MotionLength::Percent(to)) => {
            MotionLength::Percent(from + (to - from) * progress)
        }
        (MotionLength::Px(from), MotionLength::Px(to)) => {
            MotionLength::Px(from + (to - from) * progress)
        }
        _ => {
            if progress < 0.5 { from } else { to }
        }
    }
}

fn interpolate_clip(from: ClipValue, to: ClipValue, progress: f32) -> ClipValue {
    let (ClipValue::Inset(from), ClipValue::Inset(to)) = (from, to) else {
        return if progress < 0.5 { from } else { to };
    };
    let edge = |from: MotionLength, to: MotionLength| match (from, to) {
        (MotionLength::Percent(from), MotionLength::Percent(to)) => {
            Some(MotionLength::Percent(from + (to - from) * progress))
        }
        (MotionLength::Px(from), MotionLength::Px(to)) => {
            Some(MotionLength::Px(from + (to - from) * progress))
        }
        _ => None,
    };
    let (Some(top), Some(right), Some(bottom), Some(left)) = (
        edge(from.top, to.top),
        edge(from.right, to.right),
        edge(from.bottom, to.bottom),
        edge(from.left, to.left),
    ) else {
        return if progress < 0.5 { ClipValue::Inset(from) } else { ClipValue::Inset(to) };
    };
    ClipValue::Inset(ClipInset {
        top,
        right,
        bottom,
        left,
    })
}

fn ease(function: &lightningcss::values::easing::EasingFunction, progress: f32) -> f32 {
    use lightningcss::values::easing::EasingFunction;
    match function {
        EasingFunction::Linear => progress,
        EasingFunction::Ease => cubic_bezier(0.25, 0.1, 0.25, 1.0, progress),
        EasingFunction::EaseIn => cubic_bezier(0.42, 0.0, 1.0, 1.0, progress),
        EasingFunction::EaseOut => cubic_bezier(0.0, 0.0, 0.58, 1.0, progress),
        EasingFunction::EaseInOut => cubic_bezier(0.42, 0.0, 0.58, 1.0, progress),
        EasingFunction::CubicBezier { x1, y1, x2, y2 } => {
            cubic_bezier(*x1 as f32, *y1 as f32, *x2 as f32, *y2 as f32, progress)
        }
        EasingFunction::Steps { count, .. } => {
            let count = (*count).max(1) as f32;
            ((progress * count).floor() / count).clamp(0.0, 1.0)
        }
    }
}

fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    let point = |t: f32, p1: f32, p2: f32| {
        let inverse = 1.0 - t;
        3.0 * inverse * inverse * t * p1 + 3.0 * inverse * t * t * p2 + t * t * t
    };
    let mut low = 0.0_f32;
    let mut high = 1.0_f32;
    for _ in 0..16 {
        let middle = (low + high) * 0.5;
        if point(middle, x1, x2) < x {
            low = middle;
        } else {
            high = middle;
        }
    }
    point((low + high) * 0.5, y1, y2).clamp(0.0, 1.0)
}

fn attribute<'a>(attrs: &'a [rp5::Attribute], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|attr| attr.namespace.is_none() && attr.name == name)
        .map(|attr| attr.value.as_str())
}

fn report(message: core::fmt::Arguments<'_>) {
    crate::logging::log(logl::level::ERROR, format_args!("hull: {message}"));
}

fn parse_warnings<'i>() -> lightningcss::stylesheet::ParserWarnings<'i> {
    #[cfg(target_os = "trueos")]
    { Rc::new(RefCell::new(Vec::new())) }
    #[cfg(not(target_os = "trueos"))]
    { Arc::new(RwLock::new(Vec::new())) }
}

fn report_recoveries(
    warnings: &lightningcss::stylesheet::ParserWarnings<'_>,
    context: core::fmt::Arguments<'_>,
) {
    #[cfg(target_os = "trueos")]
    let mut warnings = warnings.borrow_mut();
    #[cfg(not(target_os = "trueos"))]
    let Ok(mut warnings) = warnings.write() else {
        report(format_args!("{context}: CSS parse warnings unavailable"));
        return;
    };
    let suppressed = warnings.len().saturating_sub(MAX_PARSE_WARNINGS);
    // Source byte budgets bound parsing. Bound diagnostic output separately and
    // clear warnings before into_owned would copy them into the retained sheet.
    for warning in warnings.drain(..).take(MAX_PARSE_WARNINGS) {
        report(format_args!("{context}: recovered invalid CSS: {warning}"));
    }
    if suppressed != 0 {
        report(format_args!(
            "{context}: {suppressed} additional CSS parse warnings suppressed"
        ));
    }
}

fn media_css(media: &lightningcss::media_query::MediaList<'static>) -> String {
    use lightningcss::traits::ToCss;
    let mut output = String::new();
    let mut printer = lightningcss::printer::Printer::new(
        &mut output,
        lightningcss::printer::PrinterOptions::default(),
    );
    let _ = media.to_css(&mut printer);
    output
}

fn parse_media(value: Option<&str>) -> Option<lightningcss::media_query::MediaList<'static>> {
    let value = value.filter(|value| !value.trim().is_empty())?;
    let mut input = cssparser::ParserInput::new(value);
    let mut parser = cssparser::Parser::new(&mut input);
    match lightningcss::media_query::MediaList::parse(&mut parser, &ParserOptions::default()) {
        Ok(media) => Some(media.into_owned()),
        Err(error) => {
            report(format_args!("stylesheet media attribute: {error:?}"));
            Some(lightningcss::media_query::MediaList {
                media_queries: vec![lightningcss::media_query::MediaQuery {
                    qualifier: None,
                    media_type: lightningcss::media_query::MediaType::Print,
                    condition: None,
                }],
            })
        }
    }
}

#[cfg(test)]
mod budget_tests {
    use super::*;

    #[test]
    fn recursive_css_requests_are_bounded_and_deadline_freezes_collected_styles() {
        let mut html = String::from("<style>p{width:120px}</style>");
        for i in 0..100 {
            html.push_str(&format!("<link rel='stylesheet' href='{i}.css'>"));
        }
        let document = rp5::parse(&html);
        let mut css = Css::default();
        css.parse_document(&document, "https://example.com/");
        assert_eq!(css.downloads.len(), MAX_STYLESHEETS);
        assert_eq!(css.sheets.len(), 1);
        css.started = Some(Instant::now() - CSS_WAIT);
        css.poll_downloads();
        assert!(!css.is_pending());
        assert_eq!(css.sheets.len(), 1);
        assert!(
            css.request(&Url::parse("https://example.com/").unwrap(), "late.css")
                .is_none()
        );
    }

    #[test]
    fn stylesheet_byte_budget_refuses_oversized_sources_before_parsing() {
        let mut css = Css::default();
        assert!(!css.admit_source(MAX_SHEET_BYTES + 1));
        assert_eq!(css.source_bytes, 0);
        for _ in 0..MAX_CSS_BYTES / MAX_SHEET_BYTES {
            assert!(css.admit_source(MAX_SHEET_BYTES));
        }
        assert!(!css.admit_source(1));
    }
}
