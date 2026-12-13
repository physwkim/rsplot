//! Web example: a `Plot1D` on an HTML canvas through eframe's `WebRunner`.
//! WebGPU only: rsplot's shaders read storage buffers in the vertex stage,
//! which WebGL2 does not have, so a browser without WebGPU gets a message.
//!
//! Build: `cargo build --example web_plot1d --target wasm32-unknown-unknown`,
//! then `wasm-bindgen --target web --out-dir examples/web/pkg
//! target/wasm32-unknown-unknown/debug/examples/web_plot1d.wasm` and serve
//! `examples/web/` over HTTP. The page must hold a
//! `<canvas id="rsplot_canvas">`. On native it opens the same plot in a window.

use eframe::egui;
use rsplot::Plot1D;

struct WebPlotApp {
    plot: Plot1D,
}

impl WebPlotApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let render_state = cc
            .wgpu_render_state
            .as_ref()
            .expect("eframe must use the wgpu renderer");
        cc.egui_ctx
            .set_visuals(rsplot::widget::palette::fusion_visuals());
        let mut plot = Plot1D::new(render_state, 0);
        plot.set_graph_title("rsplot on the web");
        let x: Vec<f64> = (0..400).map(|i| i as f64 * 0.025).collect();
        let sine: Vec<f64> = x.iter().map(|v| v.sin()).collect();
        let cosine: Vec<f64> = x.iter().map(|v| v.cos()).collect();
        plot.add_curve_with_legend(&x, &sine, egui::Color32::YELLOW, "sin");
        plot.add_curve_with_legend(&x, &cosine, egui::Color32::LIGHT_GREEN, "cos");
        Self { plot }
    }
}

impl eframe::App for WebPlotApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            self.plot.show(ui);
        });
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    eframe::run_native(
        "rsplot - web Plot1D",
        options,
        Box::new(|cc| Ok(Box::new(WebPlotApp::new(cc)) as Box<dyn eframe::App>)),
    )
}

#[cfg(target_arch = "wasm32")]
fn main() {
    use eframe::wasm_bindgen::JsCast as _;

    wasm_bindgen_futures::spawn_local(async {
        let canvas = eframe::web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.get_element_by_id("rsplot_canvas"))
            .and_then(|e| e.dyn_into::<eframe::web_sys::HtmlCanvasElement>().ok())
            .expect("the page needs a <canvas id=\"rsplot_canvas\">");
        let mut options = eframe::WebOptions::default();
        if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup
        {
            setup.instance_descriptor.backends = eframe::wgpu::Backends::BROWSER_WEBGPU;
        }
        let started = eframe::WebRunner::new()
            .start(
                canvas.clone(),
                options,
                Box::new(|cc| Ok(Box::new(WebPlotApp::new(cc)) as Box<dyn eframe::App>)),
            )
            .await;
        if let Err(e) = started {
            let message = format!("rsplot needs WebGPU, which this browser did not provide: {e:?}");
            if let Some(parent) = canvas.parent_node() {
                parent.set_text_content(Some(&message));
            }
        }
    });
}
