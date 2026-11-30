//! silx draws a row, column or line profile ROI with `Select1Point` /
//! `Select2Points` (plot/PlotInteraction.py:833-875,614-660), from the press,
//! and places a cross on a click (plot/tools/roi.py:481-487).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::widget::profile_manager::{ManagedGeometry, ManagedKind, ProfileRoiKind};
use rsplot::{Colormap, ImageSpec, Plot2D, PlotInteractionMode, ProfileMode, YAxis};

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

fn drag(app: &Rc<RefCell<Plot2D>>, h: &mut Harness<'static>, from: (f64, f64), to: (f64, f64)) {
    let (a, b) = (px(app, from.0, from.1), px(app, to.0, to.1));
    h.hover_at(a);
    h.step();
    h.drag_at(a);
    h.step();
    h.hover_at(b);
    h.step();
    h.drop_at(b);
    h.step();
    h.step();
}

#[test]
fn a_row_profile_starts_at_the_press_and_follows_until_the_release() {
    let (app, mut h) = harness(ProfileMode::Horizontal);
    let row = |app: &Rc<RefCell<Plot2D>>| match geometries(app)[..] {
        [(_, ManagedGeometry::Position(y))] => y,
        ref other => panic!("one row profile, got {other:?}"),
    };
    let at = px(&app, 3.0, 6.0);
    h.hover_at(at);
    h.step();
    h.drag_at(at);
    h.step();
    assert!((row(&app) - 6.0).abs() < 0.1);
    h.hover_at(at + egui::vec2(0.0, 2.0));
    h.step();
    assert!(row(&app) < 6.0, "a move under the click threshold");
    assert_eq!(app.borrow().profile_mode(), ProfileMode::Horizontal);
    h.drop_at(px(&app, 3.0, 4.0));
    h.step();
    h.step();
    assert!((row(&app) - 4.0).abs() < 0.1);
    assert_eq!(app.borrow().profile_mode(), ProfileMode::None);
}

#[test]
fn a_held_line_profile_follows_its_first_move() {
    let (app, mut h) = harness(ProfileMode::Line);
    let at = px(&app, 2.0, 2.0);
    h.hover_at(at);
    h.step();
    h.drag_at(at);
    h.step();
    assert!(geometries(&app).is_empty(), "no line from the press alone");
    h.hover_at(at + egui::vec2(3.0, 0.0));
    h.step();
    match geometries(&app)[..] {
        [(_, ManagedGeometry::Segment { start, end })] => {
            assert!(
                near(start, (2.0, 2.0)) && end.0 > start.0,
                "{start:?} {end:?}"
            )
        }
        ref other => panic!("one line profile, got {other:?}"),
    }
}

#[test]
fn a_drag_places_no_cross_profile_and_a_click_does() {
    let (app, mut h) = harness(ProfileMode::Cross);
    drag(&app, &mut h, (2.0, 2.0), (6.0, 5.0));
    assert!(geometries(&app).is_empty());
    assert_eq!(app.borrow().profile_mode(), ProfileMode::Cross);
    click(&app, &mut h, 3.5, 6.5);
    assert_eq!(app.borrow().profile_mode(), ProfileMode::None);
    assert!(!geometries(&app).is_empty());
}

/// silx's profile actions are single shot (plot/tools/profile/manager.py:601,
/// plot/tools/roi.py:157-162): the drawn ROI ends the draw mode and stays, and
/// the next drag zooms.
#[test]
fn one_profile_is_drawn_per_arming() {
    for mode in [ProfileMode::Horizontal, ProfileMode::Line] {
        let (app, mut h) = harness(mode);
        drag(&app, &mut h, (2.0, 2.0), (6.0, 5.0));
        assert_eq!(app.borrow().profile_mode(), ProfileMode::None, "{mode:?}");
        let drawn = geometries(&app);
        assert_eq!(drawn.len(), 1, "{mode:?}");
        drag(&app, &mut h, (1.0, 1.0), (4.0, 8.0));
        assert_eq!(geometries(&app), drawn, "{mode:?}");
        assert!(app.borrow().x_limits().1 < 9.0, "{mode:?}: zoomed");

        app.borrow_mut().clear_profile();
        assert!(geometries(&app).is_empty());
    }
}

/// silx removes an unfinished ROI with its draw mode (plot/tools/roi.py:892-896),
/// which another interaction mode ends too.
#[test]
fn leaving_the_draw_mode_drops_the_unfinished_line() {
    for by_mode in [true, false] {
        let (app, mut h) = harness(ProfileMode::Line);
        click(&app, &mut h, 1.5, 1.5);
        h.hover_at(px(&app, 4.5, 2.5));
        h.step();
        h.step();
        assert_eq!(geometries(&app).len(), 1);
        if by_mode {
            app.borrow_mut()
                .set_interaction_mode(PlotInteractionMode::Pan);
        } else {
            app.borrow_mut().set_profile_mode(ProfileMode::None);
        }
        h.step();
        h.step();
        assert_eq!(app.borrow().profile_mode(), ProfileMode::None);
        assert!(geometries(&app).is_empty(), "by_mode {by_mode}");
        if by_mode {
            assert_eq!(app.borrow().interaction_mode(), PlotInteractionMode::Pan);
        }
    }
}

/// silx's editor edits the current ROI (plot/tools/profile/editors.py:292-307):
/// the drawn one, whose values it follows, and the next draw takes them
/// (manager.py:758-764).
#[test]
fn the_profile_editor_edits_the_current_roi() {
    let (app, mut h) = harness(ProfileMode::Horizontal);
    drag(&app, &mut h, (2.0, 2.0), (6.0, 5.0));
    let first = {
        let mut p = app.borrow_mut();
        let m = p.profile_manager_mut();
        let id = m.current_roi().expect("the drawn ROI is current");
        m.set_line_width(id, 3);
        id
    };
    assert_eq!(app.borrow().profile_params().line_width, 3);

    app.borrow_mut().set_profile_mode(ProfileMode::Vertical);
    drag(&app, &mut h, (7.0, 7.0), (8.0, 8.0));
    let p = app.borrow();
    let m = p.profile_manager();
    let id = m.current_roi().expect("the new ROI is current");
    assert_ne!(id, first);
    assert_eq!(m.params(id).unwrap().line_width, 3);
}

/// A ROI added in code is not current (plot/tools/roi.py:700-701 sets it for
/// drawn ones), so the editor leaves it alone until it is chosen.
#[test]
fn a_profile_added_in_code_is_edited_once_current() {
    let (app, mut h) = harness(ProfileMode::None);
    let id = app.borrow_mut().profile_manager_mut().add_roi(
        ManagedKind::Roi(ProfileRoiKind::ImageHLine),
        ManagedGeometry::Position(2.5),
    );
    h.step();
    h.step();
    assert_eq!(app.borrow().profile_manager().current_roi(), None);
    app.borrow_mut()
        .profile_manager_mut()
        .set_current_roi(Some(id));
    app.borrow_mut().profile_manager_mut().set_line_width(id, 4);
    assert_eq!(app.borrow().profile_params().line_width, 4);
    app.borrow_mut().profile_manager_mut().remove_roi(id);
    assert_eq!(app.borrow().profile_manager().current_roi(), None);
}

/// silx projects a move or release outside the data area onto it
/// (PlotWidget.py:3722-3757), and draws from the press position.
#[test]
fn a_line_dragged_past_the_axes_ends_on_the_data_area_edge() {
    let (app, mut h) = harness(ProfileMode::Line);
    drag(&app, &mut h, (2.0, 2.0), (11.0, 5.0));
    match geometries(&app)[..] {
        [(_, ManagedGeometry::Segment { start, end })] => assert!(
            near(start, (2.0, 2.0)) && near(end, (10.0, 5.0)),
            "{start:?} {end:?}"
        ),
        ref other => panic!("one line profile, got {other:?}"),
    }
}

#[test]
fn a_row_profile_dragged_past_the_axes_stays_in_the_data_area() {
    let (app, mut h) = harness(ProfileMode::Horizontal);
    drag(&app, &mut h, (3.0, 6.0), (3.0, 10.4));
    match geometries(&app)[..] {
        [(_, ManagedGeometry::Position(y))] => assert!((y - 10.0).abs() < 0.1, "{y}"),
        ref other => panic!("one row profile, got {other:?}"),
    }
}

/// silx takes a press in the data area only (PlotWidget.py:3701-3714).
#[test]
fn a_press_on_the_margin_draws_no_profile() {
    for mode in [ProfileMode::Horizontal, ProfileMode::Line] {
        let (app, mut h) = harness(mode);
        drag(&app, &mut h, (-0.4, 6.0), (4.0, 6.0));
        assert!(geometries(&app).is_empty(), "{mode:?}");
    }
}

/// The hover profile follows the pointer in the data area only (silx
/// PlotWidget.py:3722-3744).
#[test]
fn the_cursor_profile_ignores_a_pointer_on_the_margin() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = Plot2D::new(&rs, 0);
    let data: Vec<f32> = (0..100).map(|i| i as f32).collect();
    let spec = ImageSpec::scalar(10, 10, &data, Colormap::viridis(0.0, 99.0));
    plot.add_image_spec(spec);
    plot.set_auto_reset_zoom(false);
    plot.set_graph_x_limits(0.0, 10.0);
    plot.set_graph_y_limits(0.0, 10.0, YAxis::Left);
    let app = Rc::new(RefCell::new(plot));
    let shown = Rc::new(Cell::new(false));
    let (ui_app, profiled) = (app.clone(), shown.clone());
    let mut h = Harness::builder()
        .with_size(egui::vec2(500.0, 400.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            let mut p = ui_app.borrow_mut();
            let r = p.show(ui);
            let at = p.profile_at_cursor(&r, &data, 10, 10, ProfileMode::Horizontal);
            profiled.set(at.is_some());
        });
    h.step();
    h.step();
    for (x, over_data) in [(3.5, true), (-0.4, false)] {
        h.hover_at(px(&app, x, 6.5));
        h.step();
        h.step();
        assert_eq!(shown.get(), over_data, "x {x}");
    }
}
