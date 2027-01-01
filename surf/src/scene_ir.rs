//! Verifiable, flat, cacheable compiled scene IR for Surf / O1UI5.
//!
//! Compiles a laid-out `layout::Export` into a compact, pointer-free representation:
//! - One contiguous UTF-8 string table (zero per-run `String` allocations).
//! - Flat quad, text-run, and image arrays sorted by vertical position so viewport
//!   culling on scroll is `O(log N)` instead of scanning the whole document.
//! - FNV-1a 64-bit payload checksum + structural verifier so cached scenes can be
//!   validated before ever reaching `O1UI5` / `ShinglePass`.

use alloc::vec::Vec;
use super::layout::{Export, ImageBox, TextRun};

pub const MAGIC: [u8; 4] = *b"SFR1";
pub const VERSION: u16 = 1;
const MAX_RECORDS: usize = 250_000;
const MAX_STRINGS_BYTES: usize = 16 * 1024 * 1024;
const NO_LINK: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerifyError {
    Truncated,
    BadMagic,
    UnsupportedVersion(u16),
    TooManyRecords,
    NonFiniteCoordinate,
    InvalidUtf8,
    StringOutOfBounds,
    UnsortedRecords,
    ChecksumMismatch,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneHeader {
    pub magic: [u8; 4],
    pub version: u16,
    pub viewport: [u32; 2],
    pub content_hash: u64,
    pub payload_hash: u64,
    pub extent: [u32; 2],
    pub canvas_color: [u8; 4],
    pub quad_count: u32,
    pub text_run_count: u32,
    pub image_count: u32,
    pub strings_len: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IrQuad {
    pub rect: [f32; 4],
    pub color: [u8; 4],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IrTextRun {
    pub x: f32,
    pub baseline_y: f32,
    pub size_px: f32,
    pub advance_px: f32,
    pub color: [u8; 4],
    pub hover_color: [u8; 4],
    pub has_hover_color: bool,
    pub link_node: u32,
    pub str_off: u32,
    pub str_len: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IrImage {
    pub node: u32,
    pub rect: [f32; 4],
}

#[derive(Clone, Debug, PartialEq)]
pub struct CompiledScene {
    pub header: SceneHeader,
    pub quads: Vec<IrQuad>,
    pub text_runs: Vec<IrTextRun>,
    pub images: Vec<IrImage>,
    pub strings: Vec<u8>,
}

impl CompiledScene {
    /// Compile a `layout::Export` into a flat, sorted, checksummed `CompiledScene`.
    pub fn from_export(export: &Export, viewport: (u32, u32), content_hash: u64) -> Self {
        let mut quads: Vec<IrQuad> = export
            .background_quads
            .iter()
            .filter(|q| q.rect.iter().all(|v| v.is_finite()) && q.rect[2] >= 0.0 && q.rect[3] >= 0.0)
            .map(|q| IrQuad {
                rect: q.rect,
                color: q.color,
            })
            .collect();
        quads.sort_by(|a, b| a.rect[1].total_cmp(&b.rect[1]));

        let mut strings = Vec::new();
        let mut text_runs: Vec<IrTextRun> = Vec::with_capacity(export.text_runs.len());
        let mut sorted_runs: Vec<&TextRun> = export
            .text_runs
            .iter()
            .filter(|r| {
                r.x.is_finite()
                    && r.baseline_y.is_finite()
                    && r.size_px.is_finite()
                    && r.size_px > 0.0
                    && r.advance_px.is_finite()
            })
            .collect();
        sorted_runs.sort_by(|a, b| a.baseline_y.total_cmp(&b.baseline_y));

        for run in sorted_runs {
            let str_off = strings.len() as u32;
            strings.extend_from_slice(run.text.as_bytes());
            let str_len = run.text.len() as u32;
            text_runs.push(IrTextRun {
                x: run.x,
                baseline_y: run.baseline_y,
                size_px: run.size_px,
                advance_px: run.advance_px,
                color: run.color,
                hover_color: run.hover_color.unwrap_or([0; 4]),
                has_hover_color: run.hover_color.is_some(),
                link_node: run.link.map(|n| n as u32).unwrap_or(NO_LINK),
                str_off,
                str_len,
            });
        }

        let mut images: Vec<IrImage> = export
            .image_boxes
            .iter()
            .filter(|img| img.rect.iter().all(|v| v.is_finite()) && img.rect[2] >= 0.0 && img.rect[3] >= 0.0)
            .map(|img: &ImageBox| IrImage {
                node: img.node as u32,
                rect: img.rect,
            })
            .collect();
        images.sort_by(|a, b| a.rect[1].total_cmp(&b.rect[1]));

        let payload_hash = compute_payload_hash(&quads, &text_runs, &images, &strings);
        let header = SceneHeader {
            magic: MAGIC,
            version: VERSION,
            viewport: [viewport.0, viewport.1],
            content_hash,
            payload_hash,
            extent: [export.line_extent.0, export.line_extent.1],
            canvas_color: export.canvas_color,
            quad_count: quads.len() as u32,
            text_run_count: text_runs.len() as u32,
            image_count: images.len() as u32,
            strings_len: strings.len() as u32,
        };

        Self {
            header,
            quads,
            text_runs,
            images,
            strings,
        }
    }

    /// Zero-copy slice into the flat UTF-8 string table.
    #[inline]
    pub fn text_of(&self, run: &IrTextRun) -> &str {
        let start = run.str_off as usize;
        let end = start.saturating_add(run.str_len as usize);
        core::str::from_utf8(&self.strings[start..end]).unwrap_or("")
    }

    /// O(log N) binary search for text runs whose baseline falls within the visible vertical band.
    pub fn visible_text_runs(&self, scroll_y: f32, viewport_h: f32) -> &[IrTextRun] {
        let top = scroll_y - 64.0;
        let bottom = scroll_y + viewport_h + 64.0;
        let start = self.text_runs.partition_point(|r| r.baseline_y < top);
        let end = self.text_runs.partition_point(|r| r.baseline_y <= bottom);
        &self.text_runs[start..end]
    }

    /// O(log N) upper-bound slice for quads starting before the bottom of the viewport.
    pub fn candidate_quads(&self, scroll_y: f32, viewport_h: f32) -> &[IrQuad] {
        let bottom = scroll_y + viewport_h;
        let end = self.quads.partition_point(|q| q.rect[1] <= bottom);
        &self.quads[..end]
    }

    /// Verify header, bounds, UTF-8 validity, sort invariants, and payload checksum.
    pub fn verify(&self) -> Result<(), VerifyError> {
        if self.header.magic != MAGIC {
            return Err(VerifyError::BadMagic);
        }
        if self.header.version != VERSION {
            return Err(VerifyError::UnsupportedVersion(self.header.version));
        }
        if self.quads.len() > MAX_RECORDS
            || self.text_runs.len() > MAX_RECORDS
            || self.images.len() > MAX_RECORDS
            || self.strings.len() > MAX_STRINGS_BYTES
        {
            return Err(VerifyError::TooManyRecords);
        }
        if self.quads.len() as u32 != self.header.quad_count
            || self.text_runs.len() as u32 != self.header.text_run_count
            || self.images.len() as u32 != self.header.image_count
            || self.strings.len() as u32 != self.header.strings_len
        {
            return Err(VerifyError::Truncated);
        }
        if core::str::from_utf8(&self.strings).is_err() {
            return Err(VerifyError::InvalidUtf8);
        }
        let mut prev_y = f32::NEG_INFINITY;
        for q in &self.quads {
            if !q.rect.iter().all(|v| v.is_finite()) || q.rect[2] < 0.0 || q.rect[3] < 0.0 {
                return Err(VerifyError::NonFiniteCoordinate);
            }
            if q.rect[1] < prev_y {
                return Err(VerifyError::UnsortedRecords);
            }
            prev_y = q.rect[1];
        }
        let mut prev_y = f32::NEG_INFINITY;
        for r in &self.text_runs {
            if !r.x.is_finite()
                || !r.baseline_y.is_finite()
                || !r.size_px.is_finite()
                || r.size_px <= 0.0
                || !r.advance_px.is_finite()
            {
                return Err(VerifyError::NonFiniteCoordinate);
            }
            if r.baseline_y < prev_y {
                return Err(VerifyError::UnsortedRecords);
            }
            prev_y = r.baseline_y;
            let end = (r.str_off as usize).checked_add(r.str_len as usize);
            if end.is_none_or(|e| e > self.strings.len()) {
                return Err(VerifyError::StringOutOfBounds);
            }
        }
        let mut prev_y = f32::NEG_INFINITY;
        for img in &self.images {
            if !img.rect.iter().all(|v| v.is_finite()) || img.rect[2] < 0.0 || img.rect[3] < 0.0 {
                return Err(VerifyError::NonFiniteCoordinate);
            }
            if img.rect[1] < prev_y {
                return Err(VerifyError::UnsortedRecords);
            }
            prev_y = img.rect[1];
        }
        let actual = compute_payload_hash(&self.quads, &self.text_runs, &self.images, &self.strings);
        if actual != self.header.payload_hash {
            return Err(VerifyError::ChecksumMismatch);
        }
        Ok(())
    }

    /// Serialize to a flat, little-endian binary blob for caching.
    pub fn to_bytes(&self) -> Vec<u8> {
        let cap = 64
            + self.quads.len() * 20
            + self.text_runs.len() * 37
            + self.images.len() * 20
            + self.strings.len();
        let mut out = Vec::with_capacity(cap);
        out.extend_from_slice(&self.header.magic);
        out.extend_from_slice(&self.header.version.to_le_bytes());
        out.extend_from_slice(&self.header.viewport[0].to_le_bytes());
        out.extend_from_slice(&self.header.viewport[1].to_le_bytes());
        out.extend_from_slice(&self.header.content_hash.to_le_bytes());
        out.extend_from_slice(&self.header.payload_hash.to_le_bytes());
        out.extend_from_slice(&self.header.extent[0].to_le_bytes());
        out.extend_from_slice(&self.header.extent[1].to_le_bytes());
        out.extend_from_slice(&self.header.canvas_color);
        out.extend_from_slice(&self.header.quad_count.to_le_bytes());
        out.extend_from_slice(&self.header.text_run_count.to_le_bytes());
        out.extend_from_slice(&self.header.image_count.to_le_bytes());
        out.extend_from_slice(&self.header.strings_len.to_le_bytes());

        for q in &self.quads {
            for v in q.rect {
                out.extend_from_slice(&v.to_le_bytes());
            }
            out.extend_from_slice(&q.color);
        }
        for r in &self.text_runs {
            out.extend_from_slice(&r.x.to_le_bytes());
            out.extend_from_slice(&r.baseline_y.to_le_bytes());
            out.extend_from_slice(&r.size_px.to_le_bytes());
            out.extend_from_slice(&r.advance_px.to_le_bytes());
            out.extend_from_slice(&r.color);
            out.extend_from_slice(&r.hover_color);
            out.push(u8::from(r.has_hover_color));
            out.extend_from_slice(&r.link_node.to_le_bytes());
            out.extend_from_slice(&r.str_off.to_le_bytes());
            out.extend_from_slice(&r.str_len.to_le_bytes());
        }
        for img in &self.images {
            out.extend_from_slice(&img.node.to_le_bytes());
            for v in img.rect {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        out.extend_from_slice(&self.strings);
        out
    }

    /// Deserialize from bytes and run full structural + checksum verification.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, VerifyError> {
        let mut cursor = 0usize;
        let take = |cursor: &mut usize, n: usize| -> Result<&[u8], VerifyError> {
            let end = cursor.checked_add(n).ok_or(VerifyError::Truncated)?;
            let slice = bytes.get(*cursor..end).ok_or(VerifyError::Truncated)?;
            *cursor = end;
            Ok(slice)
        };
        let u16_le = |c: &mut usize| -> Result<u16, VerifyError> {
            Ok(u16::from_le_bytes(take(c, 2)?.try_into().unwrap()))
        };
        let u32_le = |c: &mut usize| -> Result<u32, VerifyError> {
            Ok(u32::from_le_bytes(take(c, 4)?.try_into().unwrap()))
        };
        let u64_le = |c: &mut usize| -> Result<u64, VerifyError> {
            Ok(u64::from_le_bytes(take(c, 8)?.try_into().unwrap()))
        };
        let f32_le = |c: &mut usize| -> Result<f32, VerifyError> {
            Ok(f32::from_le_bytes(take(c, 4)?.try_into().unwrap()))
        };

        let magic: [u8; 4] = take(&mut cursor, 4)?.try_into().unwrap();
        if magic != MAGIC {
            return Err(VerifyError::BadMagic);
        }
        let version = u16_le(&mut cursor)?;
        if version != VERSION {
            return Err(VerifyError::UnsupportedVersion(version));
        }
        let viewport = [u32_le(&mut cursor)?, u32_le(&mut cursor)?];
        let content_hash = u64_le(&mut cursor)?;
        let payload_hash = u64_le(&mut cursor)?;
        let extent = [u32_le(&mut cursor)?, u32_le(&mut cursor)?];
        let canvas_color: [u8; 4] = take(&mut cursor, 4)?.try_into().unwrap();
        let quad_count = u32_le(&mut cursor)? as usize;
        let text_run_count = u32_le(&mut cursor)? as usize;
        let image_count = u32_le(&mut cursor)? as usize;
        let strings_len = u32_le(&mut cursor)? as usize;

        if quad_count > MAX_RECORDS
            || text_run_count > MAX_RECORDS
            || image_count > MAX_RECORDS
            || strings_len > MAX_STRINGS_BYTES
        {
            return Err(VerifyError::TooManyRecords);
        }

        let mut quads = Vec::with_capacity(quad_count);
        for _ in 0..quad_count {
            let rect = [
                f32_le(&mut cursor)?,
                f32_le(&mut cursor)?,
                f32_le(&mut cursor)?,
                f32_le(&mut cursor)?,
            ];
            let color: [u8; 4] = take(&mut cursor, 4)?.try_into().unwrap();
            quads.push(IrQuad { rect, color });
        }

        let mut text_runs = Vec::with_capacity(text_run_count);
        for _ in 0..text_run_count {
            let x = f32_le(&mut cursor)?;
            let baseline_y = f32_le(&mut cursor)?;
            let size_px = f32_le(&mut cursor)?;
            let advance_px = f32_le(&mut cursor)?;
            let color: [u8; 4] = take(&mut cursor, 4)?.try_into().unwrap();
            let hover_color: [u8; 4] = take(&mut cursor, 4)?.try_into().unwrap();
            let has_hover_color = take(&mut cursor, 1)?[0] != 0;
            let link_node = u32_le(&mut cursor)?;
            let str_off = u32_le(&mut cursor)?;
            let str_len = u32_le(&mut cursor)?;
            text_runs.push(IrTextRun {
                x,
                baseline_y,
                size_px,
                advance_px,
                color,
                hover_color,
                has_hover_color,
                link_node,
                str_off,
                str_len,
            });
        }

        let mut images = Vec::with_capacity(image_count);
        for _ in 0..image_count {
            let node = u32_le(&mut cursor)?;
            let rect = [
                f32_le(&mut cursor)?,
                f32_le(&mut cursor)?,
                f32_le(&mut cursor)?,
                f32_le(&mut cursor)?,
            ];
            images.push(IrImage { node, rect });
        }

        let strings = take(&mut cursor, strings_len)?.to_vec();
        let scene = Self {
            header: SceneHeader {
                magic,
                version,
                viewport,
                content_hash,
                payload_hash,
                extent,
                canvas_color,
                quad_count: quad_count as u32,
                text_run_count: text_run_count as u32,
                image_count: image_count as u32,
                strings_len: strings_len as u32,
            },
            quads,
            text_runs,
            images,
            strings,
        };
        scene.verify()?;
        Ok(scene)
    }
}

/// FNV-1a 64-bit hash over arbitrary byte slices.
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn compute_payload_hash(
    quads: &[IrQuad],
    text_runs: &[IrTextRun],
    images: &[IrImage],
    strings: &[u8],
) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    let mut mix = |bytes: &[u8]| {
        for &b in bytes {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x100000001b3);
        }
    };
    for q in quads {
        for v in q.rect {
            mix(&v.to_bits().to_le_bytes());
        }
        mix(&q.color);
    }
    for r in text_runs {
        mix(&r.x.to_bits().to_le_bytes());
        mix(&r.baseline_y.to_bits().to_le_bytes());
        mix(&r.size_px.to_bits().to_le_bytes());
        mix(&r.advance_px.to_bits().to_le_bytes());
        mix(&r.color);
        mix(&r.hover_color);
        mix(&[u8::from(r.has_hover_color)]);
        mix(&r.link_node.to_le_bytes());
        mix(&r.str_off.to_le_bytes());
        mix(&r.str_len.to_le_bytes());
    }
    for img in images {
        mix(&img.node.to_le_bytes());
        for v in img.rect {
            mix(&v.to_bits().to_le_bytes());
        }
    }
    mix(strings);
    hash
}
