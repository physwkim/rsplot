//! silx draws Fusion's toolbar handle (two columns of six dots) before every
//! toolbar group, the first one included: dark `darker(130)` pixel with a
//! lighter L-shape right and below it, at 5/8 px (leading) or 8/11 px (between
//! groups) from the next button's left edge minus 13/16.

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::Plot1D;
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use std::cell::RefCell;
use std::rc::Rc;

#[test]
fn every_group_starts_with_silx_grip_dots() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let p = Rc::new(RefCell::new(Plot1D::new(&rs, 0)));
    let renderer = WgpuTestRenderer::from_render_state(rs);
    let pc = p.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1400.0, 100.0))
        .renderer(renderer)
        .build_ui(move |ui| {
            let panel = ui.visuals().panel_fill;
            ui.painter()
                .rect_filled(ui.ctx().content_rect(), 0.0, panel);
            let mut p = pc.borrow_mut();
            p.show_toolbar(ui);
        });
    h.ctx.set_visuals(egui::Visuals::light());
    h.run();
    let mut buttons: Vec<(String, egui::Rect)> = h
        .get_all_by_role(egui::accesskit::Role::Button)
        .map(|n| (n.accesskit_node().label().unwrap_or_default(), n.rect()))
        .collect();
    buttons.sort_by(|a, b| a.1.min.x.total_cmp(&b.1.min.x));
    let img = h.render().unwrap();
    let pan = buttons.iter().position(|b| b.0 == "Pan the view").unwrap();
    // (next button, distance from its left edge to the first dot column's cell start)
    for (name, rect, back) in [
        ("leading", buttons[0].1, 13.0),
        ("after interaction", buttons[pan + 1].1, 16.0),
    ] {
        let x0 = (rect.min.x - back).round() as u32;
        let y0 = rect.min.y.round() as u32;
        let width = if back == 13.0 { 12 } else { 15 };
        for col in [width - 7, width - 4] {
            for k in 0..6 {
                let (x, y) = (x0 + col, y0 + 7 + 3 * k);
                let dark = img.get_pixel(x, y).0[0];
                let light = img.get_pixel(x + 1, y).0[0];
                // The toolbar area is a gradient: compare with its row.
                let bg = img.get_pixel(x - 1, y).0[0];
                assert!(
                    dark + 40 < bg && light > bg,
                    "{name}: dot ({x},{y}) dark {dark} light {light} on bg {bg}"
                );
            }
        }
    }
}

/// Toggle minor grid has no silx icon: it is drawn like `plot-grid` (green
/// strokes) with more lines, not as a dark glyph that duplicates Toggle grid.
#[test]
fn minor_grid_icon_is_green_like_plot_grid() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let p = Rc::new(RefCell::new(Plot1D::new(&rs, 0)));
    let renderer = WgpuTestRenderer::from_render_state(rs);
    let pc = p.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1400.0, 300.0))
        .renderer(renderer)
        .build_ui(move |ui| {
            let panel = ui.visuals().panel_fill;
            ui.painter()
                .rect_filled(ui.ctx().content_rect(), 0.0, panel);
            let mut p = pc.borrow_mut();
            p.show_toolbar(ui);
        });
    h.ctx.set_visuals(egui::Visuals::light());
    h.run();
    // Minor grid is not a silx toolbar button: it sits in the "…" menu.
    h.get_by_label("Plot options").click();
    h.run();
    let rect = h
        .get_all_by_role(egui::accesskit::Role::Button)
        .find(|n| n.accesskit_node().label().as_deref() == Some("Toggle minor grid"))
        .unwrap()
        .rect();
    let img = h.render().unwrap();
    let (mut green, mut dark) = (0, 0);
    for y in rect.min.y as u32..rect.max.y as u32 {
        for x in rect.min.x as u32..rect.max.x as u32 {
            let [r, g, b, _] = img.get_pixel(x, y).0.map(i32::from);
            if g > r + 60 && g > b + 40 {
                green += 1;
            }
            if r < 90 && g < 90 && b < 90 {
                dark += 1;
            }
        }
    }
    assert!(green > 60, "green pixels {green}");
    assert_eq!(dark, 0, "dark pixels");
}
