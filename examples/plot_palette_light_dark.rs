//! Two Plot1D side by side: one with no colours set, which follows the host
//! theme, and one the app paints black. Each plot's toolbar, limits row and
//! position bar take the palette of that plot's own background.
//!
//! Run with: `cargo run --example plot_palette_light_dark`

use eframe::egui;
use rsplot::Plot1D;

struct App {
    light: Plot1D,
    dark: Plot1D,
    host_dark: bool,
}

fn fill(plot: &mut Plot1D, title: &str, colors: [egui::Color32; 2]) {
    let x: Vec<f64> = (0..400).map(|i| f64::from(i) * 0.05).collect();
    let a: Vec<f64> = x
        .iter()
        .map(|x| (x * 1.3).sin() * (-x / 12.0).exp())
        .collect();
    let b: Vec<f64> = x.iter().map(|x| 0.6 * (x * 0.7).cos()).collect();
    plot.set_graph_title(title);
    plot.set_graph_x_label("k (1/Å)");
    plot.set_graph_y_label("χ(k)", rsplot::YAxis::Left);
    plot.add_curve_with_legend(&x, &a, colors[0], "damped sine");
    plot.add_curve_with_legend(&x, &b, colors[1], "cosine");
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let rs = cc
            .wgpu_render_state
            .as_ref()
            .expect("eframe must use the wgpu renderer");
        let mut light = Plot1D::new(rs, 0);
        fill(
            &mut light,
            "colours from the host theme",
            [
                egui::Color32::from_rgb(31, 119, 180),
                egui::Color32::from_rgb(255, 127, 14),
            ],
        );
        let mut dark = Plot1D::new(rs, 1);
        fill(
            &mut dark,
            "black set by the app",
            [
                egui::Color32::from_rgb(77, 166, 255),
                egui::Color32::from_rgb(255, 165, 46),
            ],
        );
        // xafsview's dark canvas: the panel grey around a black data area.
        dark.set_background_colors(egui::Color32::from_gray(27), egui::Color32::BLACK);
        dark.set_foreground_colors(
            egui::Color32::from_gray(200),
            egui::Color32::from_white_alpha(0x12),
        );
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        Self {
            light,
            dark,
            host_dark: true,
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("host").show(ui, |ui| {
            if ui
                .checkbox(&mut self.host_dark, "host dark theme")
                .changed()
            {
                ui.ctx().set_visuals(if self.host_dark {
                    egui::Visuals::dark()
                } else {
                    egui::Visuals::light()
                });
            }
        });
        egui::CentralPanel::default().show(ui, |ui| {
            ui.columns(2, |cols| {
                for (ui, plot) in cols.iter_mut().zip([&mut self.light, &mut self.dark]) {
                    plot.show_toolbar(ui);
                    plot.show_limits_toolbar(ui);
                    plot.show(ui);
                }
            });
        });
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default()
            .with_title("rsplot: light and dark plot backgrounds")
            .with_inner_size([1400.0, 700.0]),
        ..Default::default()
    };
    eframe::run_native(
        "plot_palette_light_dark",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
}
