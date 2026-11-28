//! Colormap Dialog Example.
//!
//! Demonstrates the `ColormapDialog` for interactively editing a colormap applied to a `Plot2D`.
//!
//! Run with: `cargo run --example high_level_colormap_dialog`

use eframe::egui;
use rsplot::{Colormap, Plot2D};

const WIDTH: u32 = 128;
const HEIGHT: u32 = 96;

struct ColormapDialogApp {
    image_plot: Plot2D,
}

impl ColormapDialogApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let rs = cc
            .wgpu_render_state
            .as_ref()
            .expect("eframe must use the wgpu renderer");

        let pixels = build_image();

        let mut image_plot = Plot2D::new(rs, 0);
        image_plot.set_graph_title("Interactive Colormap Editing");
        let initial_cmap = Colormap::viridis(0.0, 1.0);
        image_plot.set_default_colormap(initial_cmap.clone());
        image_plot
            .try_add_default_image(WIDTH, HEIGHT, &pixels)
            .expect("image dimensions match");

        // The plot owns the dialog; its toolbar's colormap button toggles it.
        image_plot.set_colormap_dialog_open(true);

        Self { image_plot }
    }
}

impl eframe::App for ColormapDialogApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        ui.vertical(|ui| {
            self.image_plot.show_with_toolbar(ui);
        });
    }
}

fn build_image() -> Vec<f32> {
    let mut pixels = Vec::with_capacity((WIDTH * HEIGHT) as usize);
    for row in 0..HEIGHT {
        for col in 0..WIDTH {
            let cx = (col as f32 - WIDTH as f32 / 2.0) / (WIDTH as f32 / 4.0);
            let cy = (row as f32 - HEIGHT as f32 / 2.0) / (HEIGHT as f32 / 4.0);
            pixels.push((-0.5 * (cx * cx + cy * cy)).exp());
        }
    }
    pixels
}

fn main() -> eframe::Result {
    eframe::run_native(
        "rsplot: Colormap Dialog",
        eframe::NativeOptions {
            renderer: eframe::Renderer::Wgpu,
            ..Default::default()
        },
        Box::new(|cc| {
            cc.egui_ctx
                .set_visuals(rsplot::widget::palette::fusion_visuals());
            Ok(Box::new(ColormapDialogApp::new(cc)) as Box<dyn eframe::App>)
        }),
    )
}
