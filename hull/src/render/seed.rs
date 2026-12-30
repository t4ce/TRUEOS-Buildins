//! One static O1UI5 V2 scene built from the browser layout's paint inputs.
use alloc::vec::Vec;
#[cfg(target_os = "trueos")]
use num_traits::Float;

use o1ui5::scene::SHINGLE_KIND_ATLAS_PREMUL_BILINEAR;
use o1ui5::{AtlasRegion, NO_PARENT, Shingle, rgba};

use super::super::{images::SceneImage, layout::Export, viewport::Viewport};
use super::atlas::PAGE_EDGE;
use super::RenderAtlas;

pub(super) const CAPACITY: usize = 512;

#[derive(Default)]
pub(crate) struct StaticScene {
    pub(crate) shingles: Vec<Shingle>,
    pub(crate) dropped: usize,
}

pub(crate) fn from_layout(
    layout: &Export,
    viewport: &Viewport,
    atlas: Option<&RenderAtlas>,
    images: &[SceneImage],
) -> StaticScene {
    let mut scene = StaticScene::default();
    scene
        .shingles
        .reserve(CAPACITY.min(
            1 + layout.background_quads.len() + layout.image_boxes.len() + layout.text_runs.len(),
        ));

    let (frame_width, frame_height) = viewport.frame_extent();
    push(
        &mut scene,
        [0.0, 0.0, frame_width as f32, frame_height as f32],
        layout.canvas_color,
        frame_height as f32,
    );

    for background in &layout.background_quads {
        if let Some(rect) = viewport.clip_rect(background.rect) {
            push(&mut scene, rect, background.color, frame_height as f32);
        }
    }

    for image in &layout.image_boxes {
        let resident = images.iter().any(|ready| {
            ready.rect == image.rect
                && atlas
                    .and_then(|atlas| atlas.image(ready.ticket))
                    .is_some()
        });
        if !resident
            && let Some(rect) = viewport.clip_rect(image.rect)
        {
            push(&mut scene, rect, [232, 235, 239, 255], frame_height as f32);
        }
    }
    if let Some(atlas) = atlas {
        for image in images {
            let Some(binding) = atlas.image(image.ticket) else {
                continue;
            };
            let [image_x, image_y, image_width, image_height] = image.rect;
            let scale_x = image_width / binding.width as f32;
            let scale_y = image_height / binding.height as f32;
            for tile in &binding.tiles {
                let tile_width = f32::from(tile.region.uv_size[0]);
                let tile_height = f32::from(tile.region.uv_size[1]);
                let rect = [
                    image_x + tile.column as f32 * PAGE_EDGE as f32 * scale_x,
                    image_y + tile.row as f32 * PAGE_EDGE as f32 * scale_y,
                    tile_width * scale_x,
                    tile_height * scale_y,
                ];
                let Some((clipped, uv)) = viewport.clip_image(rect) else {
                    continue;
                };
                let region = clipped_region(uv, tile.region);
                if scene.shingles.len() == CAPACITY {
                    scene.dropped += 1;
                    continue;
                }
                let [x, y, width, height] = clipped;
                let y = frame_height as f32 - y - height;
                scene.shingles.push(Shingle::textured(
                    x,
                    y,
                    0.0,
                    width,
                    height,
                    region,
                    SHINGLE_KIND_ATLAS_PREMUL_BILINEAR,
                    NO_PARENT,
                ));
            }
        }
    }

    for run in &layout.text_runs {
        if run.text.trim().is_empty() || run.color[3] == 0 {
            continue;
        }
        let Some(atlas) = atlas else {
            continue;
        };
        let columns = run.text.chars().count().max(1) as f32;
        let advance = run.advance_px / columns;
        for (index, character) in run.text.chars().enumerate() {
            if character.is_whitespace() {
                continue;
            }
            let Some((height, region)) = atlas.glyph(run.size_px, character) else {
                continue;
            };
            let height = height as f32;
            let rect = [
                run.x + advance * index as f32,
                run.baseline_y - height * 9.0 / 11.0,
                advance,
                height,
            ];
            let rect = match run.clip {
                Some(clip) => match intersect_rect(rect, clip) {
                    Some(rect) => rect,
                    None => continue,
                },
                None => rect,
            };
            let Some((clipped, uv)) = viewport.clip_image(rect) else {
                continue;
            };
            let region = clipped_region(uv, region);
            if scene.shingles.len() == CAPACITY {
                scene.dropped += 1;
                continue;
            }
            let [x, y, width, height] = clipped;
            let y = frame_height as f32 - y - height;
            let mut shingle = Shingle::textured(
                x,
                y,
                0.0,
                width,
                height,
                region,
                SHINGLE_KIND_ATLAS_PREMUL_BILINEAR,
                NO_PARENT,
            );
            shingle.color = rgba(run.color[0], run.color[1], run.color[2], run.color[3]);
            scene.shingles.push(shingle);
        }
    }

    scene
}

fn intersect_rect(a: [f32; 4], b: [f32; 4]) -> Option<[f32; 4]> {
    let left = a[0].max(b[0]);
    let top = a[1].max(b[1]);
    let right = (a[0] + a[2]).min(b[0] + b[2]);
    let bottom = (a[1] + a[3]).min(b[1] + b[3]);
    (right > left && bottom > top).then_some([left, top, right - left, bottom - top])
}

fn clipped_region(uv: [f32; 4], region: AtlasRegion) -> AtlasRegion {
    let [u0, v0, u1, v1] = uv;
    let tile_width = f32::from(region.uv_size[0]);
    let tile_height = f32::from(region.uv_size[1]);
    let left = (u0 * tile_width).floor().clamp(0.0, tile_width - 1.0) as u16;
    let top = (v0 * tile_height).floor().clamp(0.0, tile_height - 1.0) as u16;
    let right = (u1 * tile_width)
        .ceil()
        .clamp(f32::from(left) + 1.0, tile_width) as u16;
    let bottom = (v1 * tile_height)
        .ceil()
        .clamp(f32::from(top) + 1.0, tile_height) as u16;
    AtlasRegion::subrect(
        region.page,
        region.uv_min[0].saturating_add(left),
        region.uv_min[1].saturating_add(top),
        right.saturating_sub(left),
        bottom.saturating_sub(top),
    )
}

fn push(scene: &mut StaticScene, rect: [f32; 4], color: [u8; 4], frame_height: f32) {
    if color[3] == 0 {
        return;
    }
    if scene.shingles.len() == CAPACITY {
        scene.dropped += 1;
        return;
    }
    let [x, y, width, height] = rect;
    let y = frame_height - y - height;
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
