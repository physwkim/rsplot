//! silx profile ROIs are editable (tools/profile/core.py:104): the handles of
//! the silx ROI class behind each profile kind drag it, and the drag makes it
//! the current ROI (tools/roi.py:560-587).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::{RenderState, RendererOptions};
use rsplot::widget::profile_manager::{ManagedGeometry, ManagedKind, ProfileRoiId, ProfileRoiKind};
use rsplot::{
    Colormap, ColormapName, ImageSpec, Plot2D, PlotInteractionMode, PlotWidget, ProfileMode,
    ScatterView, StackView, YAxis,
};

type Point = (f64, f64);

fn render_state() -> RenderState {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    rs
}

fn shown<W: 'static>(
    rs: RenderState,
    widget: W,
    show: fn(&mut W, &mut egui::Ui),
) -> (Rc<RefCell<W>>, Harness<'static>) {
    let app = Rc::new(RefCell::new(widget));
    let ui_app = app.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(1400.0, 800.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            // Above the embedded profile windows, which would cover the plot.
            egui::Area::new(egui::Id::new("plot"))
                .order(egui::Order::Foreground)
                .fixed_pos(egui::Pos2::ZERO)
                .show(ui.ctx(), |ui| {
                    ui.allocate_ui(egui::vec2(480.0, 380.0), |ui| {
                        show(&mut ui_app.borrow_mut(), ui)
                    });
                });
        });
    h.step();
    h.step();
    (app, h)
}

fn image() -> (Rc<RefCell<Plot2D>>, Harness<'static>) {
    let rs = render_state();
    let mut plot = Plot2D::new(&rs, 0);
    let data: Vec<f32> = (0..100).map(|i| i as f32).collect();
    plot.add_image_spec(ImageSpec::scalar(
        10,
        10,
        &data,
        Colormap::new(ColormapName::Gray, 0.0, 99.0),
    ));
    shown(rs, plot, |p, ui| {
        p.show(ui);
    })
}

fn stack() -> (Rc<RefCell<StackView>>, Harness<'static>) {
    let rs = render_state();
    let mut view = StackView::new(&rs, 0);
    let data: Vec<f32> = (0..2 * 10 * 10).map(|i| i as f32).collect();
    view.set_volume(
        data,
        [2, 10, 10],
        Colormap::new(ColormapName::Gray, 0.0, 199.0),
    )
    .expect("volume matches shape");
    shown(rs, view, |v, ui| {
        v.show(ui);
    })
}

fn scatter() -> (Rc<RefCell<ScatterView>>, Harness<'static>) {
    let rs = render_state();
    let mut view = ScatterView::new(&rs, 0);
    view.set_data(
        &[0.0, 10.0, 0.0, 10.0],
        &[0.0, 0.0, 10.0, 10.0],
        &[0.0, 4.0, 8.0, 12.0],
        Colormap::new(ColormapName::Gray, 0.0, 12.0),
    )
    .expect("equal-length scatter data");
    shown(rs, view, |v, ui| {
        v.show(ui);
    })
}

/// The pixels of two data positions.
fn ends(plot: &PlotWidget, from: Point, to: Point) -> (egui::Pos2, egui::Pos2) {
    let px = |(x, y): Point| plot.data_to_pixel(x, y, YAxis::Left).expect("shown plot");
    (px(from), px(to))
}

fn drag(h: &mut Harness<'static>, (a, b): (egui::Pos2, egui::Pos2)) {
    h.hover_at(a);
    h.step();
    h.drag_at(a);
    h.step();
    h.hover_at(a + (b - a) * 0.5);
    h.step();
    h.hover_at(b);
    h.step();
    h.drop_at(b);
    h.step();
    h.step();
}

fn near(a: Point, b: Point) {
    // A pointer position is a whole pixel, about 0.03 data units here.
    assert!(
        (a.0 - b.0).abs() < 0.1 && (a.1 - b.1).abs() < 0.1,
        "{a:?} is not {b:?}"
    );
}

fn segment(geometry: Option<ManagedGeometry>) -> (Point, Point) {
    match geometry {
        Some(ManagedGeometry::Segment { start, end }) => (start, end),
        other => panic!("not a segment: {other:?}"),
    }
}

fn position(geometry: Option<ManagedGeometry>) -> f64 {
    match geometry {
        Some(ManagedGeometry::Position(p)) => p,
        other => panic!("not a position: {other:?}"),
    }
}

fn cross(geometry: Option<ManagedGeometry>) -> Point {
    match geometry {
        Some(ManagedGeometry::Cross(x, y)) => (x, y),
        other => panic!("not a cross: {other:?}"),
    }
}

fn add(app: &Rc<RefCell<Plot2D>>, h: &mut Harness<'static>, kind: ProfileRoiKind) -> ProfileRoiId {
    let id = app.borrow_mut().profile_manager_mut().add_roi(
        ManagedKind::Roi(kind),
        ManagedGeometry::Segment {
            start: (2.0, 2.0),
            end: (6.0, 4.0),
        },
    );
    h.step();
    h.step();
    id
}

/// The default mode is zoom: the handle takes the drag from the zoom box.
#[test]
fn a_line_drags_by_its_end_and_centre_handles() {
    let (app, mut h) = image();
    let id = add(&app, &mut h, ProfileRoiKind::ImageLine);
    let limits = app.borrow().get_graph_x_limits();
    let geometry = |app: &Rc<RefCell<Plot2D>>| segment(app.borrow().profile_manager().geometry(id));

    let at = ends(&app.borrow(), (2.0, 2.0), (1.0, 7.0));
    drag(&mut h, at);
    near(geometry(&app).0, (1.0, 7.0));
    near(geometry(&app).1, (6.0, 4.0));
    let at = ends(&app.borrow(), (6.0, 4.0), (8.0, 3.0));
    drag(&mut h, at);
    near(geometry(&app).0, (1.0, 7.0));
    near(geometry(&app).1, (8.0, 3.0));
    let at = ends(&app.borrow(), (4.5, 5.0), (5.5, 6.0));
    drag(&mut h, at);
    near(geometry(&app).0, (2.0, 8.0));
    near(geometry(&app).1, (9.0, 4.0));
    assert_eq!(app.borrow().get_graph_x_limits(), limits, "no zoom");
    assert_eq!(app.borrow().profile_manager().current_roi(), Some(id));
}

#[test]
fn a_line_drags_in_pan_mode_without_panning() {
    let (app, mut h) = image();
    let id = add(&app, &mut h, ProfileRoiKind::ImageLine);
    app.borrow_mut()
        .set_interaction_mode(PlotInteractionMode::Pan);
    h.step();
    let limits = app.borrow().get_graph_x_limits();
    let at = ends(&app.borrow(), (6.0, 4.0), (8.0, 3.0));
    drag(&mut h, at);
    near(
        segment(app.borrow().profile_manager().geometry(id)).1,
        (8.0, 3.0),
    );
    assert_eq!(app.borrow().get_graph_x_limits(), limits);
}

/// silx `RectangleROI.handleDragUpdated`: a corner resizes against the
/// opposite one, also past it, and the centre moves the rectangle.
#[test]
fn a_rectangle_drags_by_its_corner_and_centre_handles() {
    let (app, mut h) = image();
    let id = add(&app, &mut h, ProfileRoiKind::ImageRect);
    let corners = |app: &Rc<RefCell<Plot2D>>| {
        let (a, b) = segment(app.borrow().profile_manager().geometry(id));
        ((a.0.min(b.0), a.1.min(b.1)), (a.0.max(b.0), a.1.max(b.1)))
    };
    let at = ends(&app.borrow(), (6.0, 2.0), (8.0, 1.0));
    drag(&mut h, at);
    near(corners(&app).0, (2.0, 1.0));
    near(corners(&app).1, (8.0, 4.0));
    let at = ends(&app.borrow(), (5.0, 2.5), (4.0, 5.5));
    drag(&mut h, at);
    near(corners(&app).0, (1.0, 4.0));
    near(corners(&app).1, (7.0, 7.0));
    // The left top corner past the right edge.
    let at = ends(&app.borrow(), (1.0, 7.0), (9.0, 8.0));
    drag(&mut h, at);
    near(corners(&app).0, (7.0, 4.0));
    near(corners(&app).1, (9.0, 8.0));
}

#[test]
fn a_row_profile_drags_anywhere_along_its_line() {
    let (app, mut h) = image();
    let id = app.borrow_mut().profile_manager_mut().add_roi(
        ManagedKind::Roi(ProfileRoiKind::ImageHLine),
        ManagedGeometry::Position(3.0),
    );
    h.step();
    h.step();
    let at = ends(&app.borrow(), (8.0, 3.0), (7.0, 6.0));
    drag(&mut h, at);
    let y = position(app.borrow().profile_manager().geometry(id));
    assert!((y - 6.0).abs() < 0.1, "{y}");
}

/// silx `_ProfileCrossROI`: the centre handle moves both lines; each line is an
/// editable ROI of its own that moves its coordinate.
#[test]
fn a_cross_drags_by_its_centre_and_its_lines() {
    let (app, mut h) = image();
    let id = app
        .borrow_mut()
        .profile_manager_mut()
        .add_roi(ManagedKind::ImageCross, ManagedGeometry::Cross(3.0, 3.0));
    h.step();
    h.step();
    let center = |app: &Rc<RefCell<Plot2D>>| cross(app.borrow().profile_manager().geometry(id));
    let at = ends(&app.borrow(), (3.0, 3.0), (5.0, 6.0));
    drag(&mut h, at);
    near(center(&app), (5.0, 6.0));
    let at = ends(&app.borrow(), (8.0, 6.0), (7.0, 2.0));
    drag(&mut h, at);
    near(center(&app), (5.0, 2.0));
    let at = ends(&app.borrow(), (5.0, 8.0), (2.0, 7.0));
    drag(&mut h, at);
    near(center(&app), (2.0, 2.0));
}

/// A silx draw mode has no item interaction: the press draws a new ROI.
#[test]
fn a_drag_from_a_handle_while_armed_draws() {
    let (app, mut h) = image();
    let id = add(&app, &mut h, ProfileRoiKind::ImageLine);
    app.borrow_mut().set_profile_mode(ProfileMode::Line);
    h.step();
    h.step();
    let at = ends(&app.borrow(), (2.0, 2.0), (1.0, 7.0));
    drag(&mut h, at);
    let p = app.borrow();
    let drawn = p.profile_manager().current_roi().expect("drawn ROI");
    assert_ne!(drawn, id);
    near(segment(p.profile_manager().geometry(drawn)).0, (2.0, 2.0));
}

/// silx places a cross in the select mode, where the handles still drag.
#[test]
fn a_drag_from_a_handle_while_a_cross_is_armed_moves_it() {
    let (app, mut h) = image();
    let id = add(&app, &mut h, ProfileRoiKind::ImageLine);
    app.borrow_mut().set_profile_mode(ProfileMode::Cross);
    h.step();
    h.step();
    let at = ends(&app.borrow(), (2.0, 2.0), (1.0, 7.0));
    drag(&mut h, at);
    let p = app.borrow();
    near(segment(p.profile_manager().geometry(id)).0, (1.0, 7.0));
    assert_eq!(p.profile_manager().rois(), [id]);
    assert_eq!(p.profile_mode(), ProfileMode::Cross);
}

#[test]
fn a_stack_profile_line_drags_by_its_handle() {
    let (app, mut h) = stack();
    let id = app.borrow_mut().profile_manager_mut().add_roi(
        ManagedKind::Roi(ProfileRoiKind::StackLine),
        ManagedGeometry::Segment {
            start: (2.0, 2.0),
            end: (6.0, 4.0),
        },
    );
    h.step();
    h.step();
    let at = ends(&app.borrow(), (6.0, 4.0), (8.0, 3.0));
    drag(&mut h, at);
    near(
        segment(app.borrow().profile_manager().geometry(id)).1,
        (8.0, 3.0),
    );
}

#[test]
fn a_scatter_profile_line_drags_by_its_handle() {
    let (app, mut h) = scatter();
    let id = app.borrow_mut().profile_manager_mut().add_roi(
        ManagedKind::Roi(ProfileRoiKind::ScatterLine),
        ManagedGeometry::Segment {
            start: (2.0, 2.0),
            end: (6.0, 4.0),
        },
    );
    h.step();
    h.step();
    let at = ends(&app.borrow(), (6.0, 4.0), (8.0, 3.0));
    drag(&mut h, at);
    near(
        segment(app.borrow().profile_manager().geometry(id)).1,
        (8.0, 3.0),
    );
}

#[test]
fn a_scatter_row_profile_drags_along_its_line() {
    let (app, mut h) = scatter();
    let id = app.borrow_mut().profile_manager_mut().add_roi(
        ManagedKind::Roi(ProfileRoiKind::ScatterHLine),
        ManagedGeometry::Position(7.0),
    );
    h.step();
    h.step();
    let at = ends(&app.borrow(), (5.0, 7.0), (5.0, 9.0));
    drag(&mut h, at);
    let y = position(app.borrow().profile_manager().geometry(id));
    assert!((y - 9.0).abs() < 0.1, "{y}");
}
