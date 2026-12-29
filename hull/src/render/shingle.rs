//! One retained O1UI5 V2 scene carrying Hull's solid paint and size-specific
//! MicroFont coverage shingles.
use core::mem::size_of;

use o1ui5::{
    AtlasLayout, FramePushV2, Handle, NO_PARENT, SHINGLE_V2_WGSL_FNV1A64, Shingle,
    ShingleFloorSubmitV2, SlabRing, rgba,
};
use trueos::ui4_winit::{Error, SceneTarget};
use trueos::vgpu::*;

use super::MicrofontAtlas;
use super::atlas::{PAGE_BYTES, PAGE_COUNT, PAGE_EDGE};
use super::seed::CAPACITY as SLAB_CAPACITY;

const GENERATION_BYTES: usize = SlabRing::<SLAB_CAPACITY>::generation_byte_len();
const FRAME_BYTES: usize = size_of::<FramePushV2>();
const BUFFER_BYTES: usize = GENERATION_BYTES * 2 + FRAME_BYTES;
const FRAME_OFFSET: usize = GENERATION_BYTES * 2;
const ROOT: Handle = Handle(0);

fn ui_error(code: i32) -> Error {
    if code == ERR_BUSY {
        Error::Busy
    } else {
        Error::Unknown(code)
    }
}

/// OSM-style retained slab: bounded slots, two generations, one static seed.
pub struct ShinglePass {
    device: Device,
    queue: Queue,
    slab_buffer: Buffer,
    atlas_buffer: Buffer,
    atlas_generation: u64,
    atlas_use_timeline: u64,
    ring: SlabRing<SLAB_CAPACITY>,
    width: u32,
    height: u32,
    active: u32,
}

impl ShinglePass {
    pub fn new() -> Result<Self, i32> {
        let device = Device::open(Capabilities::DEFAULT.union(Capabilities::PRESENT))?;
        let queue = device.create_queue(QueueClass::Render)?;
        let slab_buffer = device.create_buffer(
            BUFFER_BYTES,
            BUFFER_USAGE_MAP_READ | BUFFER_USAGE_MAP_WRITE | BUFFER_USAGE_STORAGE,
        )?;
        let atlas_buffer = device.create_buffer(
            PAGE_BYTES * PAGE_COUNT as usize,
            BUFFER_USAGE_MAP_WRITE | BUFFER_USAGE_STORAGE,
        )?;
        let mut ring = SlabRing::new();
        let _ = ring.begin_write(u64::MAX);
        for _ in 0..SLAB_CAPACITY {
            let _ = ring.reserve_handle();
        }
        Ok(Self {
            device,
            queue,
            slab_buffer,
            atlas_buffer,
            atlas_generation: u64::MAX,
            atlas_use_timeline: 0,
            ring,
            width: 0,
            height: 0,
            active: 0,
        })
    }

    pub fn draw_scene(
        &mut self,
        target: &mut SceneTarget,
        width: u32,
        height: u32,
        shingles: &[Shingle],
        atlas: Option<&MicrofontAtlas>,
    ) -> Result<(), Error> {
        self.width = width;
        self.height = height;

        let retired = self
            .device
            .timeline(self.queue)
            .map_err(ui_error)?
            .completed;
        let atlas_needs_upload = atlas
            .is_some_and(|atlas| atlas.generation() != self.atlas_generation);
        if atlas_needs_upload && retired < self.atlas_use_timeline {
            return Err(Error::Busy);
        }
        if self.ring.begin_write(retired).is_err() {
            return Err(Error::Busy);
        }

        if atlas_needs_upload
            && let Some(atlas) = atlas
        {
            let written = self
                .device
                .write_buffer(self.atlas_buffer, 0, atlas.bytes())
                .map_err(ui_error)?;
            if written != PAGE_BYTES * PAGE_COUNT as usize {
                return Err(Error::Unknown(ERR_IO));
            }
            self.atlas_generation = atlas.generation();
        }
        if shingles.is_empty() {
            // An empty static scene is a transparent surface, not a reason to
            // restore the old diagnostic pink frame.
            let _ = self.ring.write_shingle(
                ROOT,
                Shingle::rect(
                    0.0,
                    0.0,
                    0.0,
                    width as f32,
                    height as f32,
                    rgba(0, 0, 0, 0),
                    NO_PARENT,
                ),
            );
            self.active = 1;
        } else {
            for (index, shingle) in shingles.iter().take(SLAB_CAPACITY).enumerate() {
                let _ = self.ring.write_shingle(Handle(index as u32), *shingle);
            }
            self.active = shingles.len().min(SLAB_CAPACITY) as u32;
        }

        let generation = self.ring.generation_index();
        if let Some((offset, bytes)) = self.ring.take_dirty_span() {
            let source = self.ring.generation_bytes(generation);
            let end = offset.saturating_add(bytes);
            if end > source.len() {
                return Err(Error::Unknown(ERR_IO));
            }
            let written = self
                .device
                .write_buffer(
                    self.slab_buffer,
                    generation * GENERATION_BYTES + offset,
                    &source[offset..end],
                )
                .map_err(ui_error)?;
            if written != bytes {
                return Err(Error::Unknown(ERR_IO));
            }
        }

        let submit = self.build_submit_v2();
        let written = self
            .device
            .write_buffer(self.slab_buffer, FRAME_OFFSET, submit.push.as_bytes())
            .map_err(ui_error)?;
        if written != FRAME_BYTES {
            return Err(Error::Unknown(ERR_IO));
        }

        target.begin_visual_gpu_frame()?;
        let surface = self
            .device
            .acquire_ui4_surface(target.render_target())
            .map_err(ui_error)?;
        let point = self
            .device
            .submit_ui4_shingle_floor_v2(
                self.queue,
                surface,
                self.slab_buffer,
                Some(self.atlas_buffer),
                &submit,
            )
            .map_err(ui_error)?;
        let timeline = point.value;
        self.ring.commit_submitted(timeline);
        self.atlas_use_timeline = timeline;
        // Submission stages the GPU release; publish presents that release.
        // Waiting here turns normal GPU latency into Busy after the frame has
        // already been acquired, and a retry then attempts to acquire another
        // buffer while this surface still owns its write lease.
        Ok(())
    }

    fn build_submit_v2(&self) -> ShingleFloorSubmitV2 {
        let generation = self.ring.generation_index();
        let active = self.active;
        let layout = AtlasLayout::new(PAGE_EDGE, PAGE_EDGE, PAGE_COUNT);
        ShingleFloorSubmitV2 {
            shader_package_digest: SHINGLE_V2_WGSL_FNV1A64,
            slab_generation: generation as u8,
            reserved: [0; 7],
            slab_byte_offset: SlabRing::<SLAB_CAPACITY>::generation_byte_offset(generation)
                as u64,
            slab_byte_length: GENERATION_BYTES as u64,
            active_count: active,
            capacity: SLAB_CAPACITY as u32,
            atlas_byte_offset: 0,
            atlas_byte_length: (PAGE_BYTES * PAGE_COUNT as usize) as u64,
            push: FramePushV2::ortho(
                self.width as f32,
                self.height as f32,
                0.0,
                active,
                layout,
            ),
        }
    }
}
