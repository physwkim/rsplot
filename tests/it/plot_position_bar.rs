//! `Plot1D` and `Plot2D` carry silx's `PositionInfo` bar below the plot
//! (PlotWindow.py:280-293): `Plot1D` shows X/Y, `Plot2D` adds the image
//! `Data` under the cursor and the `Dims`. Needs a GPU.

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::WgpuTestRenderer;
use rsplot::egui;
use rsplot::{Colormap, ColormapName, ImageSpec, Plot1D, Plot2D, YAxis};

const W: usize = 10;

fn plot2d() -> (Rc<RefCell<Plot2D>>, Harness<'static>) {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let mut plot = Plot2D::new(&rs, 0);
    let data: Vec<f32> = (0..W * W).map(|i| i as f32).collect();
    let mut spec = ImageSpec::scalar(
        W as u32,
        W as u32,
        &data,
        Colormap::new(ColormapName::Gray, 0.0, 99.0),
    );
    spec.origin = (100.0, 200.0);
    spec.scale = (2.0, 3.0);
    plot.add_image_spec(spec);
    plot.set_show_colorbar(false);
    plot.set_auto_reset_zoom(false);
    plot.set_graph_x_limits(100.0, 120.0);
    plot.set_graph_y_limits(200.0, 230.0, YAxis::Left);
    let app = Rc::new(RefCell::new(plot));
    let app_ui = app.clone();
    let mut harness = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(500.0, 400.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    harness.step();
    harness.step();
    (app, harness)
}

#[test]
fn plot1d_shows_the_xy_position_bar() {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let mut plot = Plot1D::new(&rs, 0);
    plot.add_curve(&[0.0, 1.0, 2.0], &[0.0, 1.0, 4.0], egui::Color32::RED);
    let app = Rc::new(RefCell::new(plot));
    let app_ui = app.clone();
    let mut h = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(500.0, 400.0))
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui);
        });
    h.step();
    h.step();
    assert!(h.query_by_label("X:").is_some(), "X column");
    assert!(h.query_by_label("Y:").is_some(), "Y column");
    assert!(h.query_by_label("Data:").is_none(), "no image columns");
}

#[test]
fn plot2d_bar_reads_the_pixel_under_the_cursor_and_the_dims() {
    let (app, mut h) = plot2d();
    for column in ["X:", "Y:", "Data:", "Dims:"] {
        assert!(h.query_by_label(column).is_some(), "{column}");
    }
    let a = app.borrow().plot_bounds_in_pixels().expect("data area");
    // Centre of pixel (col 5, row 4): x = 100 + 2 * 5.5, y = 200 + 3 * 4.5.
    let at = egui::pos2(
        a.left() + ((111.0 - 100.0) / 20.0) as f32 * a.width(),
        a.bottom() - ((213.5 - 200.0) / 30.0) as f32 * a.height(),
    );
    // A move event needs a delta from an earlier hover.
    h.hover_at(at + egui::vec2(7.0, 0.0));
    h.step();
    h.hover_at(at);
    h.step();
    h.step();
    h.step();
    assert!(h.query_by_label("45").is_some(), "pixel value 4*10+5");
    assert!(h.query_by_label("10x10").is_some(), "Dims value");
}

#[test]
fn image_view_draws_no_position_bar() {
    use rsplot::ImageView;
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let mut view = ImageView::new(&rs, 0);
    view.set_image(2, 2, &[0.0, 1.0, 2.0, 3.0], Colormap::viridis(0.0, 3.0))
        .unwrap();
    let app = Rc::new(RefCell::new(view));
    let app_ui = app.clone();
    let mut h = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(600.0, 500.0))
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show(ui, None, None);
        });
    h.step();
    h.step();
    assert!(
        h.query_by_label("X:").is_none(),
        "silx ImageView position=False"
    );
}

fn plot1d_with_toolbar() -> (Rc<RefCell<Plot1D>>, Harness<'static>) {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let mut plot = Plot1D::new(&rs, 0);
    plot.add_curve(&[0.0, 1.0, 2.0], &[0.0, 1.0, 4.0], egui::Color32::RED);
    let app = Rc::new(RefCell::new(plot));
    let app_ui = app.clone();
    let h = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(1400.0, 500.0))
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show_with_toolbar(ui);
        });
    (app, h)
}

#[test]
fn plot1d_options_menu_toggles_the_legends_window() {
    let (app, mut h) = plot1d_with_toolbar();
    h.run();
    assert!(!app.borrow().legends_open());
    h.get_by_label("Plot options").click();
    h.run();
    h.get_by_label("Legends").click();
    h.run();
    assert!(app.borrow().legends_open());
}

#[test]
fn plot1d_options_menu_toggles_the_curves_stats_window() {
    let (app, mut h) = plot1d_with_toolbar();
    h.run();
    assert!(!app.borrow().stats_open());
    h.get_by_label("Plot options").click();
    h.run();
    h.get_by_label("Curves stats").click();
    h.run();
    assert!(app.borrow().stats_open());
}

#[test]
fn plot1d_legends_window_is_the_legend_selector_with_its_context_menu() {
    let (app, mut h) = plot1d_with_toolbar();
    app.borrow_mut().set_legends_open(true);
    app.borrow_mut()
        .add_curve_with_legend(&[0.0, 1.0], &[0.0, 1.0], egui::Color32::BLUE, "second");
    h.run();
    h.get_by_label("second").click_secondary();
    h.run();
    assert!(h.query_by_label("Map to left").is_some());
    assert!(h.query_by_label("Rename curve").is_some());
}

#[test]
fn plot1d_crosshair_toggle_applies_the_plot_window_action_look() {
    // silx PlotWindow.getCrosshairAction: CrosshairAction(color="red"),
    // which applies colour, width 1 and "-" every time it is triggered.
    let (app, mut h) = plot1d_with_toolbar();
    h.run();
    h.get_by_label("Plot options").click();
    h.run();
    h.get_by_label("Enable crosshair cursor when checked")
        .click();
    h.run();
    let app = app.borrow();
    let look = app.graph_cursor_style().expect("crosshair on");
    assert_eq!(look.color, egui::Color32::RED.into());
    assert_eq!(look.linewidth, 1.0);
}

#[test]
fn plot1d_curve_style_button_cycles_the_defaults_without_an_active_curve() {
    // silx CurveStyleAction is always enabled and cycles the plot defaults.
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let app = Rc::new(RefCell::new(Plot1D::new(&rs, 0)));
    let app_ui = app.clone();
    let mut h = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(1400.0, 500.0))
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app_ui.borrow_mut().show_with_toolbar(ui);
        });
    h.run();
    assert_eq!(
        (
            app.borrow().is_default_plot_lines(),
            app.borrow().is_default_plot_points()
        ),
        (true, false)
    );
    h.get_by_label("Change curve line and markers style")
        .click();
    h.run();
    assert_eq!(
        (
            app.borrow().is_default_plot_lines(),
            app.borrow().is_default_plot_points()
        ),
        (true, true)
    );
}

/// A host that shows the bar only some frames keeps the plot's hover and its
/// drag: the plot is the same egui widget whether or not the bar was drawn.
#[test]
fn plot1d_keeps_its_hover_and_drag_as_the_position_bar_comes_and_goes() {
    let rs = crate::gpu::render_state();
    rsplot::install(&rs);
    let mut plot = Plot1D::new(&rs, 0);
    plot.add_curve(&[0.0, 1.0, 2.0], &[0.0, 1.0, 4.0], egui::Color32::RED);
    let ctx = egui::Context::default();
    let mut time = 0.0;
    let mut frame = |plot: &mut Plot1D, bar: bool, events: Vec<egui::Event>| {
        time += 0.05;
        plot.set_position_visible(bar);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(500.0, 400.0),
            )),
            events,
            time: Some(time),
            ..Default::default()
        };
        let mut seen = (false, false);
        let mut out = ctx.run_ui(raw, |ui| {
            let r = plot.show(ui).response;
            seen = (r.hovered(), r.dragged());
        });
        out.textures_delta.clear();
        seen
    };
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    };
    frame(&mut plot, true, vec![]);
    frame(&mut plot, true, vec![]);
    let at = plot.plot_bounds_in_pixels().expect("data area").center();
    frame(&mut plot, true, vec![egui::Event::PointerMoved(at)]);
    let bars = [false, true, false, true];
    let hovered: Vec<bool> = bars
        .iter()
        .map(|&bar| frame(&mut plot, bar, vec![]).0)
        .collect();
    assert_eq!(hovered, [true; 4], "hovered");
    frame(&mut plot, true, vec![button(at, true)]);
    let dragged: Vec<bool> = (1..=4)
        .zip(bars)
        .map(|(i, bar)| {
            let to = at + egui::vec2(10.0 * i as f32, 0.0);
            frame(&mut plot, bar, vec![egui::Event::PointerMoved(to)]).1
        })
        .collect();
    assert_eq!(dragged, [true; 4], "dragged");
}
