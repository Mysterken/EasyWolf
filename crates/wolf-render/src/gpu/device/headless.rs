//! A device without a window, and reading a target back: for the parity tests and tools.

use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};

use crate::color::Color;
use crate::framebuffer::FrameBuffer;

struct ThreadWaker(std::thread::Thread);

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// Runs `future` to completion on this thread (`wgpu`'s adapter and device requests are futures
/// that native backends resolve at once).
pub fn block_on<F: Future>(future: F) -> F::Output {
    let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
            return output;
        }
        std::thread::park();
    }
}

/// A device with no surface: a GPU when there is one, else a software rasterizer (llvmpipe,
/// lavapipe, WARP); `None` on a machine with neither, where GPU tests skip. Backends follow
/// `WGPU_BACKEND` when it is set.
#[must_use]
pub fn headless_device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = [false, true]
        .into_iter()
        .find_map(|force_fallback_adapter| {
            block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                force_fallback_adapter,
                ..Default::default()
            }))
            .ok()
        })?;
    block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("wolf-render headless"),
        required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
        ..Default::default()
    }))
    .ok()
}

/// Copies `texture` (premultiplied `Rgba8Unorm`) into a [`FrameBuffer`] of straight-alpha pixels.
/// Blocks until the GPU has finished.
pub(super) fn read_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
) -> Option<FrameBuffer> {
    let (width, height) = (texture.width(), texture.height());
    let row = width * 4;
    let padded =
        row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("gpu readback"),
        size: u64::from(padded) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("gpu readback"),
    });
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(height),
            },
        },
        texture.size(),
    );
    queue.submit([encoder.finish()]);
    let (sender, receiver) = std::sync::mpsc::channel();
    readback
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
    device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
    receiver.recv().ok()?.ok()?;
    let mapped = readback.slice(..).get_mapped_range().ok()?;
    let mut frame = FrameBuffer::new(width, height);
    for (y, line) in mapped.chunks_exact(padded as usize).enumerate() {
        let start = y * width as usize;
        let pixels = &mut frame.pixels[start..start + width as usize];
        let (texels, _) = line[..row as usize].as_chunks::<4>();
        for (pixel, &texel) in pixels.iter_mut().zip(texels) {
            *pixel = unpremultiplied(texel);
        }
    }
    Some(frame)
}

/// A premultiplied pixel as straight alpha, rounded.
fn unpremultiplied([r, g, b, a]: [u8; 4]) -> Color {
    match a {
        0 => Color::TRANSPARENT,
        255 => Color::rgba(r, g, b, a),
        _ => {
            let alpha = u32::from(a);
            let channel = |c: u8| {
                let value = (u32::from(c) * 255 + alpha / 2) / alpha;
                u8::try_from(value.min(255)).unwrap_or(u8::MAX)
            };
            Color::rgba(channel(r), channel(g), channel(b), a)
        }
    }
}
