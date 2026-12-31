//! On-demand Taffy geometry for the page realm's live DOM.
use alloc::vec::Vec;
use crate::css::Css;
use crate::layout;
use super::{SharedCssSnapshot, SharedDocument, SharedWindowMetrics};

#[derive(Default)]
pub(super) struct GeometryState {
    revision: Option<u64>,
    viewport: (u32, u32),
    rects: Option<Vec<Option<[f32; 4]>>>,
    dirty: bool,
}

impl GeometryState {
    pub(super) fn invalidate(&mut self) {
        self.dirty = true;
    }

    pub(super) fn rect(
        &mut self,
        document: &SharedDocument,
        css_snapshot: &Option<SharedCssSnapshot>,
        window: &Option<SharedWindowMetrics>,
        id: usize,
    ) -> Option<[f32; 4]> {
        self.ensure(document, css_snapshot, window);
        self.rects
            .as_ref()
            .and_then(|rects| rects.get(id).copied().flatten())
    }

    pub(super) fn element_at(
        &mut self,
        document: &SharedDocument,
        css_snapshot: &Option<SharedCssSnapshot>,
        window: &Option<SharedWindowMetrics>,
        x: f32,
        y: f32,
    ) -> Option<usize> {
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        self.ensure(document, css_snapshot, window);
        let rects = self.rects.as_ref()?;
        let document = document.borrow();
        for id in (0..document.nodes.len()).rev() {
            let Some([left, top, width, height]) = rects.get(id).copied().flatten() else {
                continue;
            };
            if width <= 0.0 || height <= 0.0 || document.element(id).is_none() {
                continue;
            }
            if x >= left && x < left + width && y >= top && y < top + height {
                return Some(id);
            }
        }
        None
    }

    fn ensure(
        &mut self,
        document: &SharedDocument,
        css_snapshot: &Option<SharedCssSnapshot>,
        window: &Option<SharedWindowMetrics>,
    ) {
        let viewport = window
            .as_ref()
            .map(|window| {
                let metrics = window.get();
                (metrics.inner_width.max(1), metrics.inner_height.max(1))
            })
            .unwrap_or((1280, 720));
        let snapshot = css_snapshot.as_ref().and_then(|slot| {
            slot.lock()
                .ok()
                .and_then(|snapshot| snapshot.clone())
        });
        let revision = snapshot.as_ref().map(|snapshot| snapshot.revision());
        if !self.dirty && self.viewport == viewport && self.revision == revision {
            return;
        }
        self.dirty = false;
        self.viewport = viewport;
        self.revision = revision;
        let Some(snapshot) = snapshot else {
            self.rects = None;
            return;
        };
        let document = document.borrow();
        let Some(css) = Css::from_snapshot(&snapshot, &document) else {
            self.rects = None;
            return;
        };
        self.rects = layout::compute_geometry(&document, &css, viewport).ok();
    }
}
