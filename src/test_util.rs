//! Test-only helpers shared by the widget unit tests.

/// Headless-frame runner for the unit tests: [`egui::Context::run_ui`] whose
/// output is safe to drop. No renderer applies texture deltas in a headless
/// test, and epaint 0.36 panics when an unapplied [`egui::TexturesDelta`] is
/// dropped, so every test frame comes through here, which clears the delta
/// before handing the output back.
pub trait HeadlessRun {
    fn run_headless<F: FnMut(&mut egui::Ui)>(&self, raw: egui::RawInput, f: F) -> egui::FullOutput;
}

impl HeadlessRun for egui::Context {
    fn run_headless<F: FnMut(&mut egui::Ui)>(&self, raw: egui::RawInput, f: F) -> egui::FullOutput {
        let mut out = self.run_ui(raw, f);
        out.textures_delta.clear();
        out
    }
}

static CREATE_RENDER_STATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A wgpu render state for a unit test. The Vulkan loader crashes when
/// threads create instances at once, and the tests share one process, so
/// creation goes one at a time. Qt's raster engine does not dither, and
/// egui's dither and texture filtering round differently on Metal and DX12
/// than on lavapipe, so the renderer is egui_kittest's predictable one.
pub fn render_state() -> egui_wgpu::RenderState {
    let _one_at_a_time = CREATE_RENDER_STATE
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    egui_kittest::wgpu::create_render_state(
        egui_kittest::wgpu::default_wgpu_setup(),
        egui_wgpu::RendererOptions::PREDICTABLE,
    )
}
