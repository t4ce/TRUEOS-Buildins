//! One static O1UI5 scene built from the browser layout's solid paint inputs.
//!
//! This first seed deliberately keeps only color: the canvas, CSS background
//! fills and one shade per laid-out text run. Text glyphs, textures, outlines
//! and interaction are separate later passes.
use alloc::vec::Vec;
#[cfg(target_os = "trueos")]
use num_traits::Float;

use o1ui5::scene::SHINGLE_KIND_ATLAS_PREMUL;
use o1ui5::{AtlasRegion, NO_PARENT, Shingle, rgba};

use super::super::{layout::Export, viewport::Viewport};
use super::MicrofontAtlas;

pub(super) const CAPACITY: usize = 512;

#[derive(Default)]
pub(crate) struct StaticScene {
    pub(crate) shingles: Vec<Shingle>,
    pub(crate) dropped: usize,
}

pub(crate) fn from_layout(
    layout: &Export,
    viewport: &Viewport,
    atlas: Option<&MicrofontAtlas>,
) -> StaticScene {
    let mut scene = StaticScene::default();
    scene.shingles.reserve(CAPACITY.min(
        1 + layout.background_quads.len() + layout.text_runs.len(),
    ));

    let (frame_width, frame_height) = viewport.frame_extent();
    push(&mut scene, [0.0, 0.0, frame_width as f32, frame_height as f32], layout.canvas_color);

    for background in &layout.background_quads {
        if let Some(rect) = viewport.clip_rect(background.rect) {
            push(&mut scene, rect, background.color);
        }
    }

    for run in &layout.text_runs {
        if run.text.trim().is_empty() {
            continue;
        }
        if let Some(atlas) = atlas
            && atlas.tile_aspect() > 0.0
        {
            let columns = run.text.chars().count().max(1) as f32;
            let advance = run.advance_px / columns;
            let height = run.size_px;
            let width = height * atlas.tile_aspect();
            let top = run.baseline_y - run.size_px * 9.0 / 11.0;
            for (index, character) in run.text.chars().enumerate() {
                if character.is_whitespace() {
                    continue;
                }
                let rect = [run.x + advance * index as f32, top, width, height];
                let Some(region) = atlas.tile(character) else {
                    if let Some(rect) = viewport.clip_rect(rect) {
                        push(&mut scene, rect, run.color);
                    }
                    continue;
                };
                if let Some(clipped) = viewport.clip_rect(rect) {
                    let region = clipped_region(rect, clipped, region);
                    if run.color[3] == 0 {
                        continue;
                    }
                    if scene.shingles.len() == CAPACITY {
                        scene.dropped += 1;
                        continue;
                    }
                    let [x, y, width, height] = clipped;
                    let mut shingle = Shingle::textured(
                        x,
                        y,
                        0.0,
                        width,
                        height,
                        region,
                        SHINGLE_KIND_ATLAS_PREMUL,
                        NO_PARENT,
                    );
                    shingle.color = rgba(run.color[0], run.color[1], run.color[2], run.color[3]);
                    scene.shingles.push(shingle);
                }
            }
            continue;
        }
        let rect = [
            run.x,
            run.baseline_y - run.size_px,
            run.advance_px,
            run.size_px * 1.25,
        ];
        if let Some(rect) = viewport.clip_rect(rect) {
            push(&mut scene, rect, run.color);
        }
    }

    scene
}

fn clipped_region(rect: [f32; 4], clipped: [f32; 4], region: AtlasRegion) -> AtlasRegion {
    let [x, y, width, height] = rect;
    let [left, top, visible_width, visible_height] = clipped;
    let u0 = ((left - x) / width * region.uv_size[0] as f32).floor() as u16;
    let v0 = ((top - y) / height * region.uv_size[1] as f32).floor() as u16;
    let u1 = (((left - x + visible_width) / width) * region.uv_size[0] as f32)
        .ceil()
        .min((region.uv_min[0] + region.uv_size[0]) as f32) as u16;
    let v1 = (((top - y + visible_height) / height) * region.uv_size[1] as f32)
        .ceil()
        .min((region.uv_min[1] + region.uv_size[1]) as f32) as u16;
    AtlasRegion::subrect(
        region.page,
        region.uv_min[0].saturating_add(u0),
        region.uv_min[1].saturating_add(v0),
        u1.saturating_sub(region.uv_min[0].saturating_add(u0)),
        v1.saturating_sub(region.uv_min[1].saturating_add(v0)),
    )
}

fn push(scene: &mut StaticScene, rect: [f32; 4], color: [u8; 4]) {
    if color[3] == 0 {
        return;
    }
    if scene.shingles.len() == CAPACITY {
        scene.dropped += 1;
        return;
    }
    let [x, y, width, height] = rect;
    scene.shingles.push(Shingle::rect(
        x,
        y,
        0.0,
        width,
        height,
        rgba(color[0], color[1], color[2], color[3]),
        NO_PARENT,
    ));
}
