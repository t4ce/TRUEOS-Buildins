//! Backend-agnostic paint contract for Hull's render seam.
//!
//! The current `SceneTarget` path and the future o1ui5 retained-scene path
//! both consume this contract. Keeping it free of `trueos` and `o1ui5` types
//! lets layout and policy code stay unchanged while backends are swapped.

extern crate alloc;

use alloc::string::String;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum BackendError {
    Busy,
    Unsupported,
}

#[derive(Copy, Clone, Debug)]
pub struct BackendRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Copy, Clone, Debug)]
pub enum BackendFill {
    Solid([u8; 4]),
    Atlas {
        page: u32,
        uv_min: [u16; 2],
        uv_size: [u16; 2],
        tint: [u8; 4],
        premultiplied: bool,
    },
}

#[derive(Copy, Clone, Debug)]
pub struct BackendNode {
    pub rect: BackendRect,
    pub fill: BackendFill,
    pub parent: u32,
    pub visible: bool,
}

#[derive(Clone, Debug)]
pub struct BackendTextRun {
    pub text: String,
    pub x: f32,
    pub baseline_y: f32,
    pub size_px: f32,
    pub advance_px: f32,
    pub color: [u8; 4],
}

pub trait PaintBackend {
    fn begin_frame(&mut self, width: u32, height: u32, clear: [u8; 4]) -> Result<(), BackendError>;
    fn emit_node(&mut self, node: BackendNode) -> Result<(), BackendError>;
    fn emit_text(&mut self, run: BackendTextRun) -> Result<(), BackendError>;
    fn finish_frame(&mut self) -> Result<(), BackendError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atlas_fill_carries_premultiplied_page_region_and_tint() {
        let node = BackendNode {
            rect: BackendRect { x: 0.0, y: 0.0, width: 16.0, height: 16.0 },
            fill: BackendFill::Atlas {
                page: 3,
                uv_min: [8, 8],
                uv_size: [16, 16],
                tint: [255, 0, 0, 255],
                premultiplied: true,
            },
            parent: 1,
            visible: true,
        };
        assert!(node.visible);
        match node.fill {
            BackendFill::Atlas { page, uv_min, uv_size, premultiplied, .. } => {
                assert_eq!(page, 3);
                assert_eq!(uv_min, [8, 8]);
                assert_eq!(uv_size, [16, 16]);
                assert!(premultiplied);
            }
            BackendFill::Solid(_) => panic!("expected atlas fill"),
        }
    }
}
