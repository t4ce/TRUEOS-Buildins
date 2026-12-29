//! Hull's retained RGBA8 microfont page for O1UI5 V2 textured shingles.
use alloc::{format, string::{String, ToString}, vec, vec::Vec};
use core::sync::atomic::{AtomicU64, Ordering};

use o1ui5::{AtlasLayout, AtlasRegion, PageShelf};

use super::super::layout::TextRun;

pub(super) const PAGE_EDGE: u32 = 512;
pub(super) const PAGE_COUNT: u32 = 1;
pub(super) const PAGE_BYTES: usize = (PAGE_EDGE * PAGE_EDGE * 4) as usize;
const GLYPH_SCALE: u32 = 1;
static NEXT_ATLAS_GENERATION: AtomicU64 = AtomicU64::new(1);

pub(crate) struct MicrofontAtlas {
    pixels: Vec<u8>,
    shelf: PageShelf,
    tile_width: u32,
    tile_height: u32,
    ascii: [Option<AtlasRegion>; 128],
    generation: u64,
}

pub(crate) struct AtlasRequest {
    _task: trueos::worker::JoinHandle<()>,
    receiver: trueos::tokio::sync::mpsc::Receiver<Result<MicrofontAtlas, String>>,
}

impl AtlasRequest {
    pub(crate) fn poll(&mut self) -> Option<Result<MicrofontAtlas, String>> {
        self.receiver.try_recv().ok()
    }
}

impl MicrofontAtlas {
    pub(crate) fn new() -> Self {
        Self {
            pixels: vec![0; PAGE_BYTES],
            shelf: PageShelf::new(0, PAGE_EDGE as u16, PAGE_EDGE as u16),
            tile_width: 0,
            tile_height: 0,
            ascii: [None; 128],
            generation: NEXT_ATLAS_GENERATION.fetch_add(1, Ordering::Relaxed),
        }
    }

    pub(crate) fn request(runs: &[TextRun]) -> Result<AtlasRequest, String> {
        let mut present = [false; 128];
        let mut characters = Vec::new();
        for run in runs {
            for character in run.text.chars() {
                if character.is_whitespace() {
                    continue;
                }
                let wanted = if character.is_ascii() { character } else { '?' };
                if !present[wanted as usize] {
                    present[wanted as usize] = true;
                    characters.push(wanted);
                }
            }
        }
        let (sender, receiver) = trueos::tokio::sync::mpsc::channel(1);
        let task = trueos::worker::spawn(move || {
            let result = trueos::async_fs::block_on(Self::load_async(characters));
            let _ = sender.try_send(result);
        }).map_err(|error| error.to_string())?;
        Ok(AtlasRequest { _task: task, receiver })
    }

    pub(crate) fn covers_runs(&self, runs: &[TextRun]) -> bool {
        runs.iter().flat_map(|run| run.text.chars()).all(|character| {
            character.is_whitespace()
                || self.tile(character).is_some()
        })
    }

    async fn load_async(characters: Vec<char>) -> Result<Self, String> {
        let mut atlas = Self::new();
        for character in characters {
            let tile = fetch_tile(character).await?;
            atlas.insert(character, &tile)?;
        }
        Ok(atlas)
    }

    fn insert(&mut self, character: char, tile: &[u8]) -> Result<(), String> {
        if tile.len() < 8 {
            return Err(format!("microfont tile {character:?}: short header"));
        }
        let width = u32::from_le_bytes(tile[..4].try_into().unwrap());
        let height = u32::from_le_bytes(tile[4..8].try_into().unwrap());
        if width == 0
            || height == 0
            || tile.len() != 8 + (width as usize).saturating_mul(height as usize).saturating_mul(4)
        {
            return Err(format!("microfont tile {character:?}: invalid extent"));
        }
        if self.tile_width == 0 {
            self.tile_width = width;
            self.tile_height = height;
        } else if (self.tile_width, self.tile_height) != (width, height) {
            return Err(format!("microfont tile {character:?}: inconsistent extent"));
        }
        let region = self
            .shelf
            .allocate(width as u16, height as u16)
            .ok_or_else(|| "microfont atlas page full".to_string())?;
        let source = &tile[8..];
        for y in 0..height {
            for x in 0..width {
                let source_offset = ((y * width + x) * 4) as usize;
                // Grid pixels are opaque black-on-white coverage. Convert them
                // to a white premultiplied mask so V2 can tint the glyph with
                // the shingle color during alpha compositing.
                let coverage = 255 - source[source_offset];
                let destination = (
                    ((u32::from(region.uv_min[1]) + y) * PAGE_EDGE
                        + u32::from(region.uv_min[0])
                        + x)
                        * 4
                ) as usize;
                self.pixels[destination..destination + 4]
                    .copy_from_slice(&[coverage, coverage, coverage, coverage]);
            }
        }
        if character.is_ascii() {
            self.ascii[character as usize] = Some(region);
        }
        Ok(())
    }

    pub(crate) fn tile(&self, character: char) -> Option<AtlasRegion> {
        let key = if character.is_ascii() { character } else { '?' };
        self.ascii[key as usize]
    }

    pub(crate) const fn tile_aspect(&self) -> f32 {
        if self.tile_height == 0 {
            0.0
        } else {
            self.tile_width as f32 / self.tile_height as f32
        }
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

#[cfg(target_os = "trueos")]
async fn fetch_tile(character: char) -> Result<Vec<u8>, String> {
    let path = format!("vFile:microfont-grid/{GLYPH_SCALE}/{:x}", character as u32);
    trueos::async_fs::read_file(path.as_bytes()).await
        .map_err(|error| format!("microfont tile {character:?}: kernel error {error}"))
}

#[cfg(not(target_os = "trueos"))]
async fn fetch_tile(_: char) -> Result<Vec<u8>, String> {
    Err("microfont tiles require TRUEOS".into())
}
