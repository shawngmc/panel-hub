//! Decodes asset bytes into pixels the UI can draw. Runs off the UI thread.

use anyhow::Context;
use slint::{Rgba8Pixel, SharedPixelBuffer};

pub fn decode(bytes: &[u8]) -> anyhow::Result<SharedPixelBuffer<Rgba8Pixel>> {
    let rgba = image::load_from_memory(bytes)
        .context("decoding image")?
        .to_rgba8();
    let (width, height) = rgba.dimensions();
    Ok(SharedPixelBuffer::clone_from_slice(
        rgba.as_raw(),
        width,
        height,
    ))
}
