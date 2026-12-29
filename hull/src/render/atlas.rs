//! Size-specific Hull glyph masks and decoded images packed into retained
//! O1UI5 RGBA8 atlas pages.
use alloc::{format, string::{String, ToString}, vec, vec::Vec};
use core::sync::atomic::{AtomicU64, Ordering};
#[cfg(target_os = "trueos")]
use num_traits::Float;

use o1ui5::{AtlasLayout, AtlasRegion, PageAtlas, PageShelf};

use super::super::layout::TextRun;

pub(super) const PAGE_EDGE: u32 = 512;
const PAGE_CAPACITY: usize = 16;
pub(super) const PAGE_COUNT: u32 = PAGE_CAPACITY as u32;
pub(super) const PAGE_BYTES: usize = (PAGE_EDGE * PAGE_EDGE * 4) as usize;
static NEXT_ATLAS_GENERATION: AtomicU64 = AtomicU64::new(1);

#[derive(Copy, Clone)]
struct SizeBinding {
    requested_q8: u32,
    height: u32,
}

#[derive(Copy, Clone)]
struct GlyphBinding {
    requested_q8: u32,
    character: char,
    region: AtlasRegion,
}

#[derive(Copy, Clone)]
struct ResidentRegion {
    height: u32,
    character: char,
    region: AtlasRegion,
}

#[derive(Clone, Copy)]
pub(crate) struct ImageSource {
    pub(crate) window: u32,
    pub(crate) ticket: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

impl ImageSource {
    fn matches(self, other: Self) -> bool {
        self.window == other.window
            && self.ticket == other.ticket
            && self.width == other.width
            && self.height == other.height
    }
}

pub(crate) struct ImageTile {
    pub(crate) column: u32,
    pub(crate) row: u32,
    pub(crate) region: AtlasRegion,
}

pub(crate) struct ImageBinding {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) tiles: Vec<ImageTile>,
}

pub(crate) struct RenderAtlas {
    pixels: Vec<u8>,
    pages: PageAtlas<PAGE_CAPACITY>,
    sizes: Vec<SizeBinding>,
    glyphs: Vec<GlyphBinding>,
    images: Vec<(u32, ImageBinding)>,
    failed_images: Vec<ImageSource>,
    generation: u64,
}

pub(crate) struct AtlasRequest {
    _task: trueos::worker::JoinHandle<()>,
    receiver: trueos::tokio::sync::mpsc::Receiver<Result<RenderAtlas, String>>,
}

impl AtlasRequest {
    pub(crate) fn poll(&mut self) -> Option<Result<RenderAtlas, String>> {
        self.receiver.try_recv().ok()
    }
}

fn size_q8(size_px: f32) -> u32 {
    (size_px.max(1.0) * 256.0).round() as u32
}

fn atlas_character(character: char) -> char {
    if character.is_whitespace() || !character.is_ascii() {
        '?'
    } else {
        character
    }
}

impl RenderAtlas {
    fn new() -> Self {
        Self {
            pixels: vec![0; PAGE_BYTES * PAGE_COUNT as usize],
            pages: PageAtlas::new(PAGE_EDGE, PAGE_EDGE),
            sizes: Vec::new(),
            glyphs: Vec::new(),
            images: Vec::new(),
            failed_images: Vec::new(),
            generation: NEXT_ATLAS_GENERATION.fetch_add(1, Ordering::Relaxed),
        }
    }

    pub(crate) fn request(
        runs: &[TextRun],
        images: &[ImageSource],
    ) -> Result<AtlasRequest, String> {
        let mut demands = Vec::<(u32, char)>::new();
        for run in runs {
            let size = size_q8(run.size_px);
            for character in run.text.chars() {
                if character.is_whitespace() {
                    continue;
                }
                let wanted = atlas_character(character);
                if !demands.contains(&(size, wanted)) {
                    demands.push((size, wanted));
                }
            }
        }
        let (sender, receiver) = trueos::tokio::sync::mpsc::channel(1);
        let mut unique_images = Vec::new();
        for image in images {
            if !unique_images.iter().any(|resident| image.matches(*resident)) {
                unique_images.push(*image);
            }
        }
        let images = unique_images;
        let task = trueos::worker::spawn(move || {
            let result = trueos::async_fs::block_on(Self::load_async(demands, images));
            let _ = sender.try_send(result);
        })
        .map_err(|error| error.to_string())?;
        Ok(AtlasRequest { _task: task, receiver })
    }

    pub(crate) fn covers_runs(&self, runs: &[TextRun]) -> bool {
        runs.iter().all(|run| {
            let size = size_q8(run.size_px);
            self.height(size).is_some()
                && run
                    .text
                    .chars()
                    .filter(|character| !character.is_whitespace())
                    .all(|character| self.tile(size, character).is_some())
        })
    }

    pub(crate) fn covers_images(&self, images: &[ImageSource]) -> bool {
        images.iter().all(|source| {
            self.image(source.ticket)
                .is_some_and(|image| image.width == source.width && image.height == source.height)
                || self.failed_images.iter().any(|failed| source.matches(*failed))
        })
    }

    async fn load_async(
        demands: Vec<(u32, char)>,
        image_sources: Vec<ImageSource>,
    ) -> Result<Self, String> {
        let mut tiles = Vec::with_capacity(demands.len());
        for (requested_q8, character) in demands {
            let tile = fetch_mask(requested_q8, character).await?;
            tiles.push((requested_q8, character, tile));
        }
        tiles.sort_by_key(|(_, _, tile)| tile.height);

        let mut atlas = Self::new();
        let mut regions = Vec::<ResidentRegion>::new();
        let mut current_height = 0u32;
        let mut page_chunk = 0u32;
        let mut shelf = PageShelf::new(0, PAGE_EDGE as u16, PAGE_EDGE as u16);
        for (requested_q8, character, tile) in tiles {
            if tile.height != current_height {
                current_height = tile.height;
                page_chunk = 0;
                let page = atlas.open_page(current_height, page_chunk)?;
                shelf = PageShelf::new(
                    page,
                    PAGE_EDGE as u16,
                    PAGE_EDGE as u16,
                );
            }

            let region = if let Some(region) = regions
                .iter()
                .find(|entry| entry.height == tile.height && entry.character == character)
                .map(|entry| entry.region)
            {
                region
            } else {
                let region = match shelf.allocate(tile.width as u16, tile.height as u16) {
                    Some(region) => region,
                    None => {
                        page_chunk = page_chunk.saturating_add(1);
                        let page = atlas.open_page(current_height, page_chunk)?;
                        shelf = PageShelf::new(page, PAGE_EDGE as u16, PAGE_EDGE as u16);
                        shelf
                            .allocate(tile.width as u16, tile.height as u16)
                            .ok_or_else(|| "microfont mask exceeds atlas page".to_string())?
                    }
                };
                let page_bytes = PAGE_BYTES;
                let page_base = region.page as usize * page_bytes;
                for y in 0..tile.height {
                    for x in 0..tile.width {
                        // Hull's canonical mask uses CPU raster row order; V2
                        // shingle UV traverses that row axis in reverse. Adapt
                        // it while packing so the shared image atlas is unchanged.
                        let source_y = tile.height - 1 - y;
                        let coverage =
                            tile.pixels[(source_y * tile.width + x) as usize];
                        let destination = page_base
                            + (((u32::from(region.uv_min[1]) + y) * PAGE_EDGE
                                + u32::from(region.uv_min[0])
                                + x)
                                * 4) as usize;
                        atlas.pixels[destination..destination + 4]
                            .copy_from_slice(&[coverage, coverage, coverage, coverage]);
                    }
                }
                let region = AtlasRegion::subrect(
                    region.page,
                    region.uv_min[0],
                    region.uv_min[1],
                    tile.width as u16,
                    tile.height as u16,
                );
                regions.push(ResidentRegion {
                    height: tile.height,
                    character,
                    region,
                });
                region
            };
            if !atlas.sizes.iter().any(|entry| entry.requested_q8 == requested_q8) {
                atlas.sizes.push(SizeBinding {
                    requested_q8,
                    height: tile.height,
                });
            }
            atlas.glyphs.push(GlyphBinding {
                requested_q8,
                character,
                region,
            });
        }
        'images: for source in image_sources {
            let Ok(pixels) = fetch_image(source).await else {
                atlas.failed_images.push(source);
                continue;
            };
            let columns = source.width.div_ceil(PAGE_EDGE);
            let rows = source.height.div_ceil(PAGE_EDGE);
            let mut binding = ImageBinding {
                width: source.width,
                height: source.height,
                tiles: Vec::with_capacity((columns * rows) as usize),
            };
            for row in 0..rows {
                for column in 0..columns {
                    let tile_width = PAGE_EDGE.min(source.width - column * PAGE_EDGE);
                    let tile_height = PAGE_EDGE.min(source.height - row * PAGE_EDGE);
                    let tile_index = row * columns + column;
                    let tag = (1u64 << 63)
                        | (u64::from(source.ticket) << 16)
                        | u64::from(tile_index);
                    let page = match atlas.open_tagged_page(tag) {
                        Ok(page) => page,
                        Err(_) => {
                            atlas.failed_images.push(source);
                            continue 'images;
                        }
                    };
                    let base = page as usize * PAGE_BYTES;
                    for y in 0..tile_height {
                        for x in 0..tile_width {
                            let source_offset = (
                                (row * PAGE_EDGE + tile_height - 1 - y) * source.width
                                    + column * PAGE_EDGE
                                    + x
                            ) as usize
                                * 4;
                            let [r, g, b, a] = pixels[source_offset..source_offset + 4]
                                .try_into()
                                .unwrap();
                            let alpha = u32::from(a);
                            let destination = base
                                + ((y * PAGE_EDGE + x) * 4) as usize;
                            atlas.pixels[destination..destination + 4].copy_from_slice(&[
                                ((u32::from(r) * alpha + 127) / 255) as u8,
                                ((u32::from(g) * alpha + 127) / 255) as u8,
                                ((u32::from(b) * alpha + 127) / 255) as u8,
                                a,
                            ]);
                        }
                    }
                    binding.tiles.push(ImageTile {
                        column,
                        row,
                        region: AtlasRegion::subrect(
                            page,
                            0,
                            0,
                            tile_width as u16,
                            tile_height as u16,
                        ),
                    });
                }
            }
            atlas.images.push((source.ticket, binding));
        }
        Ok(atlas)
    }

    fn open_page(&mut self, height: u32, chunk: u32) -> Result<u32, String> {
        let tag = (u64::from(height) << 32) | u64::from(chunk);
        self.open_tagged_page(tag)
    }

    fn open_tagged_page(&mut self, tag: u64) -> Result<u32, String> {
        let lease = self
            .pages
            .reserve_pinned(tag)
            .map_err(|_| "microfont atlas page capacity exhausted".to_string())?;
        self.pages
            .commit_upload(lease)
            .map_err(|_| "microfont atlas page lease".to_string())?;
        Ok(lease.page)
    }

    pub(crate) fn image(&self, ticket: u32) -> Option<&ImageBinding> {
        self.images
            .iter()
            .find(|(resident, _)| *resident == ticket)
            .map(|(_, image)| image)
    }

    pub(crate) fn height(&self, requested_q8: u32) -> Option<u32> {
        self.sizes
            .iter()
            .find(|entry| entry.requested_q8 == requested_q8)
            .map(|entry| entry.height)
    }

    pub(crate) fn tile(&self, requested_q8: u32, character: char) -> Option<AtlasRegion> {
        let wanted = atlas_character(character);
        self.glyphs
            .iter()
            .find(|entry| entry.requested_q8 == requested_q8 && entry.character == wanted)
            .map(|entry| entry.region)
    }

    pub(crate) fn glyph(&self, size_px: f32, character: char) -> Option<(u32, AtlasRegion)> {
        let requested_q8 = size_q8(size_px);
        Some((
            self.height(requested_q8)?,
            self.tile(requested_q8, character)?,
        ))
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.pixels
    }

    pub(crate) const fn layout() -> AtlasLayout {
        AtlasLayout::new(PAGE_EDGE, PAGE_EDGE, PAGE_COUNT)
    }
}

struct MaskTile {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

#[cfg(target_os = "trueos")]
async fn fetch_mask(size_q8: u32, character: char) -> Result<MaskTile, String> {
    let path = format!("vFile:microfont-mask/{size_q8}/{:x}", character as u32);
    let bytes = trueos::async_fs::read_file(path.as_bytes())
        .await
        .map_err(|error| format!("microfont mask {character:?}: kernel error {error}"))?;
    if bytes.len() < 8 {
        return Err(format!("microfont mask {character:?}: short header"));
    }
    let width = u32::from_le_bytes(bytes[..4].try_into().unwrap());
    let height = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    let expected = 8usize.saturating_add((width as usize).saturating_mul(height as usize));
    if width == 0 || height == 0 || bytes.len() != expected {
        return Err(format!("microfont mask {character:?}: invalid extent"));
    }
    Ok(MaskTile {
        width,
        height,
        pixels: bytes[8..].to_vec(),
    })
}

#[cfg(not(target_os = "trueos"))]
async fn fetch_mask(_: u32, _: char) -> Result<MaskTile, String> {
    Err("microfont masks require TRUEOS".into())
}

#[cfg(target_os = "trueos")]
async fn fetch_image(source: ImageSource) -> Result<Vec<u8>, String> {
    let path = format!("vFile:hull-image/{}/{ticket:x}", source.window, ticket = source.ticket);
    let bytes = trueos::async_fs::read_file(path.as_bytes())
        .await
        .map_err(|error| format!("image {:#x}: kernel error {error}", source.ticket))?;
    if bytes.len() < 8 {
        return Err(format!("image {:#x}: short header", source.ticket));
    }
    let width = u32::from_le_bytes(bytes[..4].try_into().unwrap());
    let height = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    let expected = 8usize
        .saturating_add((width as usize).saturating_mul(height as usize).saturating_mul(4));
    if width != source.width || height != source.height || bytes.len() != expected {
        return Err(format!("image {:#x}: invalid extent", source.ticket));
    }
    Ok(bytes[8..].to_vec())
}

#[cfg(not(target_os = "trueos"))]
async fn fetch_image(_: ImageSource) -> Result<Vec<u8>, String> {
    Err("images require TRUEOS".into())
}
