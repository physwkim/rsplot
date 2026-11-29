//! silx draws a profile ROI with `Select1Point` / `Select2Points`
//! (plot/PlotInteraction.py:833-875,614-660): one click places a row, column
//! or cross profile; a line also takes a click at each end.

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::widget::profile_manager::{ManagedGeometry, ManagedKind};
use rsplot::{Colormap, ImageSpec, Plot2D, ProfileMode, YAxis};

fn harness(mode: ProfileMode) -> (Rc<RefCell<Plot2D>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = Plot2D::new(&rs, 0);
    let data: Vec<f32> = (0..100).map(|i| i as f32).collect();
    let spec = ImageSpec::scalar(10, 10, &data, Colormap::viridis(0.0, 99.0));
    plot.add_image_spec(spec);
    plot.set_auto_reset_zoom(false);
    plot.set_graph_x_limits(0.0, 10.0);
    plot.set_graph_y_limits(0.0, 10.0, YAxis::Left);
    plot.set_profile_mode(mode);
    let app = Rc::new(RefCell::new(plot));
    let ui_app = app.clone();
    let mut h = Harness::builder()
        // Room beside the plot for the profile window.
        .with_size(egui::vec2(1400.0, 800.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            ui.horizontal(|ui| {
                ui.add_space(900.0);
                ui.allocate_ui(egui::vec2(480.0, 380.0), |ui| {
                    ui_app.borrow_mut().show(ui);
                });
            });
        });
    h.step();
    h.step();
    (app, h)
}

fn px(app: &Rc<RefCell<Plot2D>>, x: f64, y: f64) -> egui::Pos2 {
    let a = app.borrow().plot_bounds_in_pixels().expect("data area");
    egui::pos2(
        a.left() + (x / 10.0) as f32 * a.width(),
        a.bottom() - (y / 10.0) as f32 * a.height(),
    )
}

fn click(app: &Rc<RefCell<Plot2D>>, h: &mut Harness<'static>, x: f64, y: f64) {
    let at = px(app, x, y);
    h.hover_at(at);
    h.step();
    h.drag_at(at);
    h.step();
    h.drop_at(at);
    h.step();
    h.step();
}

fn geometries(app: &Rc<RefCell<Plot2D>>) -> Vec<(ManagedKind, ManagedGeometry)> {
    let plot = app.borrow();
    let m = plot.profile_manager();
    m.rois()
        .into_iter()
        .map(|id| (m.kind(id).unwrap(), m.geometry(id).unwrap()))
        .collect()
}

fn near(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() < 0.1 && (a.1 - b.1).abs() < 0.1
}

#[test]
fn a_click_places_a_row_profile() {
    let (app, mut h) = harness(ProfileMode::Horizontal);
    click(&app, &mut h, 3.5, 6.5);
    match geometries(&app)[..] {
        [(_, ManagedGeometry::Position(y))] => assert!((y - 6.5).abs() < 0.1, "{y}"),
        ref other => panic!("one row profile, got {other:?}"),
    }
}

#[test]
fn two_clicks_draw_a_line_profile_that_follows_the_pointer_between_them() {
    let (app, mut h) = harness(ProfileMode::Line);
    click(&app, &mut h, 1.5, 1.5);
    let segment = |app: &Rc<RefCell<Plot2D>>| match geometries(app)[..] {
        [(_, ManagedGeometry::Segment { start, end })] => (start, end),
        ref other => panic!("one line profile, got {other:?}"),
    };
    h.hover_at(px(&app, 4.5, 2.5));
    h.step();
    h.step();
    let (start, end) = segment(&app);
    assert!(near(start, (1.5, 1.5)) && near(end, (4.5, 2.5)));
    click(&app, &mut h, 2.5, 7.5);
    h.hover_at(px(&app, 3.5, 4.5));
    h.step();
    h.step();
    let (start, end) = segment(&app);
    assert!(
        near(start, (1.5, 1.5)) && near(end, (2.5, 7.5)),
        "the second click ends the line: {start:?} {end:?}"
    );
}
