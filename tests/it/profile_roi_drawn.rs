//! silx's `ProfileManager` gives every profile ROI the cursor colour of the
//! profiled item's colormap (plot/tools/profile/manager.py:812-840).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::{RenderState, RendererOptions};
use rsplot::widget::profile_manager::{ManagedGeometry, ManagedKind, ProfileRoiKind};
use rsplot::{Colormap, ColormapName, ProfileMode, ScatterProfileMode, ScatterView, StackView};

/// A colormap whose cursor colour is not the viridis one.
const CMAP: ColormapName = ColormapName::Magma;
const PLOT_LEFT: f32 = 900.0;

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
        // Room beside the plot for the profile window.
        .with_size(egui::vec2(1400.0, 800.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            ui.horizontal(|ui| {
                ui.add_space(PLOT_LEFT);
                ui.allocate_ui(egui::vec2(480.0, 380.0), |ui| {
                    show(&mut ui_app.borrow_mut(), ui)
                });
            });
        });
    h.step();
    h.step();
    (app, h)
}

fn stack() -> (Rc<RefCell<StackView>>, Harness<'static>) {
    let rs = render_state();
    let mut view = StackView::new(&rs, 0);
    let data: Vec<f32> = (0..2 * 3 * 4).map(|i| i as f32).collect();
    view.set_volume(data, [2, 3, 4], Colormap::new(CMAP, 0.0, 23.0))
        .expect("volume matches shape");
    shown(rs, view, |v, ui| {
        v.show(ui);
    })
}

fn scatter() -> (Rc<RefCell<ScatterView>>, Harness<'static>) {
    let rs = render_state();
    let mut view = ScatterView::new(&rs, 0);
    view.set_data(
        &[0.0, 4.0, 0.0, 4.0],
        &[0.0, 0.0, 4.0, 4.0],
        &[0.0, 4.0, 8.0, 12.0],
        Colormap::new(CMAP, 0.0, 12.0),
    )
    .expect("equal-length scatter data");
    shown(rs, view, |v, ui| {
        v.show(ui);
    })
}

/// A horizontal drag across the middle of the window.
fn drag(h: &mut Harness<'static>) {
    let at = |x: f32| egui::pos2(PLOT_LEFT + x, 180.0);
    h.drag_at(at(150.0));
    h.step();
    for x in [180.0, 220.0, 250.0] {
        h.hover_at(at(x));
        h.step();
    }
    h.drop_at(at(250.0));
    h.step();
    h.step();
}

/// The pixels of `color` on the plot.
fn ink(h: &mut Harness<'static>, color: [u8; 4]) -> usize {
    let image = h.render().expect("headless wgpu render");
    image
        .enumerate_pixels()
        .filter(|&(x, _, p)| x >= PLOT_LEFT as u32 && p.0 == color)
        .count()
}

fn cursor_colour() -> [u8; 4] {
    Colormap::new(CMAP, 0.0, 1.0).cursor_color
}

#[test]
fn a_stack_profile_roi_takes_the_cursor_colour() {
    let (app, mut h) = stack();
    app.borrow_mut().set_profile_mode(ProfileMode::Horizontal);
    h.step();
    assert_eq!(ink(&mut h, cursor_colour()), 0);
    drag(&mut h);
    assert!(ink(&mut h, cursor_colour()) > 50);
}

#[test]
fn a_scatter_profile_roi_takes_the_cursor_colour() {
    let (app, mut h) = scatter();
    app.borrow_mut()
        .set_profile_scatter_mode(ScatterProfileMode::Line);
    h.step();
    assert_eq!(ink(&mut h, cursor_colour()), 0);
    drag(&mut h);
    assert!(ink(&mut h, cursor_colour()) > 50);
}

/// silx draws every ROI of the manager, armed tool or not
/// (plot/tools/roi.py:713, `addRoi`).
#[test]
fn a_stack_roi_added_by_code_is_drawn() {
    let (app, mut h) = stack();
    app.borrow_mut().profile_manager_mut().add_roi(
        ManagedKind::Roi(ProfileRoiKind::StackHLine),
        ManagedGeometry::Position(1.5),
    );
    h.step();
    h.step();
    assert!(ink(&mut h, cursor_colour()) > 50);
}

#[test]
fn a_scatter_roi_added_by_code_is_drawn() {
    let (app, mut h) = scatter();
    app.borrow_mut().profile_manager_mut().add_roi(
        ManagedKind::Roi(ProfileRoiKind::ScatterHLine),
        ManagedGeometry::Position(2.0),
    );
    h.step();
    h.step();
    assert!(ink(&mut h, cursor_colour()) > 50);
}
