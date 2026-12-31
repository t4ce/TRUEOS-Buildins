//! One static O1UI5 V2 scene built from the browser layout's paint inputs.
use alloc::{string::String, vec::Vec};
#[cfg(target_os = "trueos")]
use num_traits::Float;

use o1ui5::scene::SHINGLE_KIND_ATLAS_PREMUL_BILINEAR;
use o1ui5::{AtlasRegion, NO_PARENT, Shingle, rgba};

use super::super::{
    images::SceneImage,
    layout::{Export, estimate_text_width, tooltip_lines},
    links::HoverTooltip,
    viewport::Viewport,
};
use super::atlas::PAGE_EDGE;
use super::RenderAtlas;

// One visible glyph or rectangle is one retained shingle. Off-screen paint is
// culled before allocation, so this budget covers the whole viewport rather
// than just its visible ink. The apps page peaks below 950 shingles with its
// 354-glyph logo, 49 app names, and one SHA-256 tooltip visible together.
pub(super) const CAPACITY: usize = 2048;

#[derive(Default)]
pub(crate) struct StaticScene {
    pub(crate) shingles: Vec<Shingle>,
    pub(crate) dropped: usize,
}

pub(crate) struct DropdownOverlay<'a> {
    pub panel: [f32; 4],
    pub labels: &'a [String],
    pub selected: usize,
    pub hovered: Option<usize>,
    pub font_size: f32,
    pub row_height: f32,
    pub offset: [f32; 2],
}

pub(crate) fn from_layout(
    layout: &Export,
    viewport: &Viewport,
    atlas: Option<&RenderAtlas>,
    images: &[SceneImage],
    tooltip: Option<&HoverTooltip>,
    hovered_link: Option<rp5::NodeId>,
    dropdown: Option<&DropdownOverlay<'_>>,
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
        let color = run.paint_color(hovered_link);
        if run.text.trim().is_empty() || color[3] == 0 {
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
            shingle.color = rgba(color[0], color[1], color[2], color[3]);
            scene.shingles.push(shingle);
        }
    }

    if let Some(tooltip) = tooltip {
        append_tooltip(&mut scene, viewport, atlas, tooltip);
    }
    if let Some(dropdown) = dropdown {
        append_dropdown(&mut scene, viewport, atlas, dropdown);
    }

    scene
}

fn append_tooltip(
    scene: &mut StaticScene,
    viewport: &Viewport,
    atlas: Option<&RenderAtlas>,
    tooltip: &HoverTooltip,
) {
    let Some(atlas) = atlas else {
        return;
    };
    let lines = tooltip_lines(&tooltip.title);
    if lines.is_empty() {
        return;
    }

    const FONT_SIZE: f32 = 14.0;
    const LINE_HEIGHT: f32 = 18.0;
    const PAD_X: f32 = 10.0;
    const PAD_Y: f32 = 8.0;
    const GAP: f32 = 8.0;
    let text_width = lines
        .iter()
        .map(|line| estimate_text_width(line, FONT_SIZE))
        .fold(0.0_f32, f32::max);
    let width = text_width + PAD_X * 2.0 + 2.0;
    let height = lines.len() as f32 * LINE_HEIGHT + PAD_Y * 2.0 + 2.0;
    let [origin_x, origin_y, viewport_width, viewport_height] = viewport.content_rect();
    let (origin_x, origin_y) = (origin_x as f32, origin_y as f32);
    let max_x = origin_x + viewport_width as f32 - width - 4.0;
    let max_y = origin_y + viewport_height as f32 - height - 4.0;
    let right_x = tooltip.anchor[0] + tooltip.anchor[2] + GAP;
    let left_x = tooltip.anchor[0] - width - GAP;
    let min_x = origin_x + 4.0;
    let x = if width >= viewport_width as f32 - 8.0 {
        min_x
    } else if right_x <= max_x {
        right_x
    } else {
        left_x.clamp(min_x, max_x)
    };
    let y = (tooltip.anchor[1] - 3.0).clamp(origin_y + 4.0, max_y.max(origin_y + 4.0));
    let (_, frame_height) = viewport.frame_extent();
    let frame_height = frame_height as f32;

    push(
        scene,
        [x + 2.0, y + 3.0, width, height],
        [0, 0, 0, 96],
        frame_height,
    );
    push(
        scene,
        [x - 1.0, y - 1.0, width + 2.0, height + 2.0],
        [90, 90, 96, 230],
        frame_height,
    );
    push(
        scene,
        [x, y, width, height],
        [17, 17, 20, 248],
        frame_height,
    );

    for (line_index, line) in lines.iter().enumerate() {
        let color = if line_index == 0 && lines.len() > 1 {
            [156, 156, 160, 255]
        } else {
            [220, 220, 224, 255]
        };
        let advance = estimate_text_width(line, FONT_SIZE) / line.chars().count().max(1) as f32;
        let baseline = y + PAD_Y + 1.0 + FONT_SIZE * 0.9 + line_index as f32 * LINE_HEIGHT;
        for (index, character) in line.chars().enumerate() {
            if character.is_whitespace() {
                continue;
            }
            let Some((height, region)) = atlas.glyph(FONT_SIZE, character) else {
                continue;
            };
            let height = height as f32;
            if scene.shingles.len() == CAPACITY {
                scene.dropped += 1;
                continue;
            }
            let mut shingle = Shingle::textured(
                x + PAD_X + 1.0 + advance * index as f32,
                frame_height - (baseline - height * 9.0 / 11.0) - height,
                0.0,
                advance,
                height,
                region,
                SHINGLE_KIND_ATLAS_PREMUL_BILINEAR,
                NO_PARENT,
            );
            shingle.color = rgba(color[0], color[1], color[2], color[3]);
            scene.shingles.push(shingle);
        }
    }
}

fn append_dropdown(
    scene: &mut StaticScene,
    viewport: &Viewport,
    atlas: Option<&RenderAtlas>,
    dropdown: &DropdownOverlay<'_>,
) {
    let Some(atlas) = atlas else {
        return;
    };
    let [panel_x, panel_y, panel_width, panel_height] = dropdown.panel;
    let x = panel_x + dropdown.offset[0];
    let y = panel_y + dropdown.offset[1];
    let (_, frame_height) = viewport.frame_extent();
    let frame_height = frame_height as f32;
    let pad = 6.0_f32;
    let row_height = dropdown.row_height.max(dropdown.font_size + 4.0);

    push(
        scene,
        [x + 2.0, y + 3.0, panel_width, panel_height],
        [0, 0, 0, 100],
        frame_height,
    );
    push(
        scene,
        [x - 1.0, y - 1.0, panel_width + 2.0, panel_height + 2.0],
        [90, 90, 96, 240],
        frame_height,
    );
    push(
        scene,
        [x, y, panel_width, panel_height],
        [23, 28, 37, 252],
        frame_height,
    );

    for (index, label) in dropdown.labels.iter().enumerate() {
        let row_y = y + pad + index as f32 * row_height;
        if index == dropdown.selected || Some(index) == dropdown.hovered {
            let color = if index == dropdown.selected {
                [37, 78, 113, 230]
            } else {
                [48, 59, 76, 230]
            };
            push(
                scene,
                [x + 2.0, row_y, panel_width - 4.0, row_height - 2.0],
                color,
                frame_height,
            );
        }
        let baseline = row_y + (row_height - dropdown.font_size) / 2.0 + dropdown.font_size * 0.8;
        let columns = label.chars().count().max(1) as f32;
        let advance = estimate_text_width(label, dropdown.font_size) / columns;
        let color = [232, 237, 244, 255];
        for (column, character) in label.chars().enumerate() {
            if character.is_whitespace() {
                continue;
            }
            let Some((height, region)) = atlas.glyph(dropdown.font_size, character) else {
                continue;
            };
            let height = height as f32;
            if scene.shingles.len() == CAPACITY {
                scene.dropped += 1;
                continue;
            }
            let mut shingle = Shingle::textured(
                x + pad + advance * column as f32,
                frame_height - (baseline - height * 9.0 / 11.0) - height,
                0.0,
                advance,
                height,
                region,
                SHINGLE_KIND_ATLAS_PREMUL_BILINEAR,
                NO_PARENT,
            );
            shingle.color = rgba(color[0], color[1], color[2], color[3]);
            scene.shingles.push(shingle);
        }
    }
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
