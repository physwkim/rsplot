//! One wgpu render state per call, created one at a time.

use std::sync::Mutex;

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::{RenderState, RendererOptions};

static CREATE: Mutex<()> = Mutex::new(());

/// The Vulkan loader crashes when threads create instances at once, and the
/// tests share one process. The renderer is egui_kittest's predictable one:
/// egui's dither and texture filtering round differently per driver.
pub fn render_state() -> RenderState {
    let _one_at_a_time = CREATE.lock().unwrap_or_else(|e| e.into_inner());
    create_render_state(default_wgpu_setup(), RendererOptions::PREDICTABLE)
}
