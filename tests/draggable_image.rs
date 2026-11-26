//! silx `ImageBase` is a `DraggableMixIn`: a draggable image follows a left drag.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::{self, Pos2};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, ColormapName, ImageSpec, PlotInteractionMode, PlotWidget, YAxis};

fn input(time: f64, events: Vec<egui::Event>) -> egui::RawInput {
    let mut raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            Pos2::ZERO,
            egui::vec2(300.0, 300.0),
        )),
        events,
        ..Default::default()
    };
    raw.time = Some(time);
    raw
}

fn frame(ctx: &egui::Context, plot: &mut PlotWidget, time: f64, events: Vec<egui::Event>) {
    let mut out = ctx.run_ui(input(time, events), |ui| {
        plot.show(ui);
    });
    out.textures_delta.clear();
}

fn button(pos: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    }
}

fn drag_image(draggable: bool, mode: PlotInteractionMode, rgba: bool) -> (f64, f64) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    plot.set_interaction_mode(mode);
    let pixels = vec![1.0f32; 100];
    let colors = vec![[200u8, 10, 10, 255]; 100];
    let h = if rgba {
        plot.add_image_spec(ImageSpec::rgba(10, 10, &colors))
    } else {
        plot.add_image_spec(ImageSpec::scalar(
            10,
            10,
            &pixels,
            Colormap::new(ColormapName::Gray, 0.0, 1.0),
        ))
    };
    plot.set_item_draggable(h, draggable);
    plot.set_graph_x_limits(-5.0, 15.0);
    plot.set_graph_y_limits(-5.0, 15.0, YAxis::Left);
    let ctx = egui::Context::default();
    frame(&ctx, &mut plot, 0.0, vec![]);
    frame(&ctx, &mut plot, 0.05, vec![]);
    let from = plot.data_to_pixel(5.0, 5.0, YAxis::Left).unwrap();
    let to = plot.data_to_pixel(7.0, 6.0, YAxis::Left).unwrap();
    let mid = from + (to - from) * 0.5;
    frame(&ctx, &mut plot, 0.10, vec![egui::Event::PointerMoved(from)]);
    frame(&ctx, &mut plot, 0.12, vec![button(from, true)]);
    frame(&ctx, &mut plot, 0.14, vec![egui::Event::PointerMoved(mid)]);
    frame(&ctx, &mut plot, 0.16, vec![egui::Event::PointerMoved(to)]);
    frame(&ctx, &mut plot, 0.18, vec![button(to, false)]);
    plot.image_origin(h).unwrap()
}

#[test]
fn a_draggable_image_follows_the_drag() {
    let (x, y) = drag_image(true, PlotInteractionMode::Select, false);
    assert!((x - 2.0).abs() < 0.2 && (y - 1.0).abs() < 0.2, "{x},{y}");
}

#[test]
fn a_fixed_image_stays_put() {
    assert_eq!(
        drag_image(false, PlotInteractionMode::Select, false),
        (0.0, 0.0)
    );
}

#[test]
fn a_draggable_rgba_image_follows_the_drag() {
    let (x, y) = drag_image(true, PlotInteractionMode::Select, true);
    assert!((x - 2.0).abs() < 0.2 && (y - 1.0).abs() < 0.2, "{x},{y}");
}
