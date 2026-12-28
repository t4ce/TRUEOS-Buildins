//! Single O1UI5 shingle placeholder mirroring the OSM retained-slab API:
//! one-slot `SlabRing`, one opaque pink `Shingle::rect`, V1 solid shader.
use core::mem::size_of;

use o1ui5::{
    FramePush, Handle, NO_PARENT, SHINGLE_WGSL_FNV1A64, Shingle, ShingleFloorSubmitV1, SlabRing,
    rgba,
};
use trueos::ui4_winit::{Error, SceneTarget};
use trueos::vgpu::*;

const SLAB_CAPACITY: usize = 1;
const GENERATION_BYTES: usize = SlabRing::<SLAB_CAPACITY>::generation_byte_len();
const FRAME_BYTES: usize = size_of::<FramePush>();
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

/// OSM-style retained slab: one slot, two generations, one pink shingle.
pub struct ShinglePass {
    device: Device,
    queue: Queue,
    slab_buffer: Buffer,
    ring: SlabRing<SLAB_CAPACITY>,
    width: u32,
    height: u32,
}

impl ShinglePass {
    pub fn new() -> Result<Self, i32> {
        let device = Device::open(Capabilities::DEFAULT.union(Capabilities::PRESENT))?;
        let queue = device.create_queue(QueueClass::Render)?;
        let slab_buffer = device.create_buffer(
            BUFFER_BYTES,
            BUFFER_USAGE_MAP_READ | BUFFER_USAGE_MAP_WRITE | BUFFER_USAGE_STORAGE,
        )?;
        let mut ring = SlabRing::new();
        let _ = ring.begin_write(u64::MAX);
        let _ = ring.reserve_handle();
        Ok(Self {
            device,
            queue,
            slab_buffer,
            ring,
            width: 0,
            height: 0,
        })
    }

    pub fn draw_single_pink(
        &mut self,
        target: &mut SceneTarget,
        width: u32,
        height: u32,
    ) -> Result<(), Error> {
        self.width = width;
        self.height = height;

        let retired = self
            .device
            .timeline(self.queue)
            .map_err(ui_error)?
            .completed;
        if self.ring.begin_write(retired).is_err() {
            return Err(Error::Busy);
        }
        let _ = self.ring.write_shingle(
            ROOT,
            Shingle::rect(
                0.0,
                0.0,
                0.0,
                width as f32,
                height as f32,
                rgba(255, 0, 255, 255),
                NO_PARENT,
            ),
        );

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

        let submit = self.build_submit_v1();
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
            .submit_ui4_shingle_floor_v1(self.queue, surface, self.slab_buffer, &submit)
            .map_err(ui_error)?;
        self.ring.commit_submitted(point.value);
        // Submission stages the GPU release; publish presents that release.
        // Waiting here turns normal GPU latency into Busy after the frame has
        // already been acquired, and a retry then attempts to acquire another
        // buffer while this surface still owns its write lease.
        Ok(())
    }

    fn build_submit_v1(&self) -> ShingleFloorSubmitV1 {
        let generation = self.ring.generation_index();
        let active = self.ring.active_count();
        ShingleFloorSubmitV1 {
            shader_package_digest: SHINGLE_WGSL_FNV1A64,
            slab_generation: generation as u8,
            reserved: [0; 7],
            slab_byte_offset: SlabRing::<SLAB_CAPACITY>::generation_byte_offset(generation)
                as u64,
            slab_byte_length: GENERATION_BYTES as u64,
            active_count: active,
            capacity: SLAB_CAPACITY as u32,
            push: FramePush::ortho(self.width as f32, self.height as f32, 0.0, active),
        }
    }
}
