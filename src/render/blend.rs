//! The 2D plot's blend state. silx sets `glBlendFuncSeparate(SRC_ALPHA,
//! ONE_MINUS_SRC_ALPHA, ONE, ONE)` once for the whole plot
//! (BackendOpenGL.py:352): every 2D pipeline shares the alpha factors, so
//! framebuffer alpha accumulates additively. Only the colour source factor
//! differs, by whether the shader output is premultiplied.

use egui_wgpu::wgpu;

/// Alpha channel of every 2D pipeline: `ONE, ONE`.
const ALPHA: wgpu::BlendComponent = wgpu::BlendComponent {
    src_factor: wgpu::BlendFactor::One,
    dst_factor: wgpu::BlendFactor::One,
    operation: wgpu::BlendOperation::Add,
};

/// For shaders whose output colour is premultiplied by alpha.
pub(crate) const PREMULTIPLIED: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent::OVER,
    alpha: ALPHA,
};

/// For shaders whose output colour is straight (not premultiplied).
pub(crate) const STRAIGHT: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::SrcAlpha,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: ALPHA,
};
