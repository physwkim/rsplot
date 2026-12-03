//! The wgpu render state the GPU tests render with.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::{RenderState, RendererOptions};

/// egui_kittest's predictable renderer: egui's dither and texture filtering
/// round differently per driver.
pub fn render_state() -> RenderState {
    create_render_state(default_wgpu_setup(), RendererOptions::PREDICTABLE)
}
