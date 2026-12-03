//! Profile tool example.
//!
//! `Plot2D` owns the profile tool: pick a mode from the toolbar's profile
//! button, then drag on the image; the profile window shows the 1D profile.
//!
//! Run with: `cargo run --example high_level_roi_profile`

use eframe::egui;
use rsplot::{Colormap, Plot2D};

const WIDTH: u32 = 128;
const HEIGHT: u32 = 96;

struct RoiProfileApp {
    image_plot: Plot2D,
}

impl RoiProfileApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let rs = cc
            .wgpu_render_state
            .as_ref()
            .expect("eframe must use the wgpu renderer");
        let mut image_plot = Plot2D::new(rs, 0);
        image_plot.set_graph_title("Image with profile tool");
        image_plot.set_graph_cursor(true);
        image_plot.set_default_colormap(Colormap::viridis(0.0, 1.0));
        image_plot
            .try_add_default_image(WIDTH, HEIGHT, &build_image())
            .expect("image dimensions match");
        Self { image_plot }
    }
}

impl eframe::App for RoiProfileApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.image_plot.show_with_toolbar(ui);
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
        "rsplot: Profile tool",
        eframe::NativeOptions {
            renderer: eframe::Renderer::Wgpu,
            ..Default::default()
        },
        Box::new(|cc| {
            cc.egui_ctx
                .set_visuals(rsplot::widget::palette::fusion_visuals());
            Ok(Box::new(RoiProfileApp::new(cc)) as Box<dyn eframe::App>)
        }),
    )
}
