//! Mask Tools Example.
//!
//! `Plot2D` owns the mask editor (silx `MaskToolsWidget`): its toolbar's mask
//! button opens the tool window (pencil, rectangle / polygon /
//! ellipse, threshold), and the plot draws the overlay and routes the primary
//! drag to the active tool.
//!
//! Run with: `cargo run --example high_level_mask_tools`

use eframe::egui;
use rsplot::{Colormap, MaskTool, Plot2D};

const WIDTH: u32 = 128;
const HEIGHT: u32 = 96;

struct MaskToolsApp {
    image_plot: Plot2D,
}

impl MaskToolsApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let rs = cc
            .wgpu_render_state
            .as_ref()
            .expect("eframe must use the wgpu renderer");

        let pixels = build_image();

        let mut image_plot = Plot2D::new(rs, 0);
        image_plot.set_graph_title("Interactive Masking (Hover and Drag)");
        image_plot.set_graph_cursor(true);
        image_plot.set_default_colormap(Colormap::viridis(0.0, 1.0));
        image_plot
            .try_add_default_image(WIDTH, HEIGHT, &pixels)
            .expect("image dimensions match");

        // Start on the pencil so the demo is usable on launch.
        image_plot.mask_mut().active_tool = MaskTool::Pencil;
        image_plot.set_mask_tools_open(true);

        Self { image_plot }
    }
}

impl eframe::App for MaskToolsApp {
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
        "rsplot: Mask Tools",
        eframe::NativeOptions {
            renderer: eframe::Renderer::Wgpu,
            ..Default::default()
        },
        Box::new(|cc| {
            cc.egui_ctx
                .set_visuals(rsplot::widget::palette::fusion_visuals());
            Ok(Box::new(MaskToolsApp::new(cc)) as Box<dyn eframe::App>)
        }),
    )
}
