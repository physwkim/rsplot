//! Plot2D places the mask tool on the active image's origin and scale, so a
//! stroke lands on the pixel under the cursor (silx MaskToolsWidget `_origin`
//! / `_scale`), and the colormap dialog's "Selection" rectangle reaches
//! `finish_selection`. Needs a GPU (real or software).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::widget::mask_tools::MaskTool;
use rsplot::{Colormap, ColormapName, ImageSpec, Plot2D, PlotInteractionMode, YAxis};

const W: usize = 10;

fn shown() -> (Rc<RefCell<Plot2D>>, Harness<'static>) {
    shown_by(500.0, |p, ui| {
        p.show(ui);
    })
}

fn shown_by(
    width: f32,
    show: fn(&mut Plot2D, &mut egui::Ui),
) -> (Rc<RefCell<Plot2D>>, Harness<'static>) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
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
        .with_size(egui::vec2(width, 400.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            show(&mut app_ui.borrow_mut(), ui);
        });
    harness.step();
    harness.step();
    (app, harness)
}

fn px(plot: &Plot2D, x: f64, y: f64) -> egui::Pos2 {
    let a = plot.plot_bounds_in_pixels().expect("data area");
    egui::pos2(
        a.left() + ((x - 100.0) / 20.0) as f32 * a.width(),
        a.bottom() - ((y - 200.0) / 30.0) as f32 * a.height(),
    )
}

#[test]
fn pencil_stroke_lands_on_the_pixel_under_the_cursor() {
    let (app, mut h) = shown();
    {
        let mut p = app.borrow_mut();
        p.set_mask_tools_open(true);
        p.mask_mut().active_tool = MaskTool::Pencil;
        p.mask_mut().brush_size = 1;
    }
    h.step();
    h.step();
    // Centre of pixel (col 5, row 4): x = 100 + 2 * 5.5, y = 200 + 3 * 4.5.
    let at = px(&app.borrow(), 111.0, 213.5);
    h.drag_at(at);
    h.step();
    h.hover_at(at);
    h.step();
    h.drop_at(at);
    h.step();
    h.step();
    let p = app.borrow();
    assert_eq!(p.mask().placement(), ((100.0, 200.0), (2.0, 3.0)));
    assert_eq!(p.mask().mask[4 * W + 5], 1, "pixel under the cursor");
    assert_eq!(p.mask().mask.iter().filter(|&&m| m != 0).count(), 1);
}

fn selecting() -> (Rc<RefCell<Plot2D>>, Harness<'static>) {
    // The toolbar host draws the dialog; wide enough to leave the area free.
    let (app, mut h) = shown_by(1600.0, |p, ui| {
        p.show_with_toolbar(ui);
    });
    app.borrow_mut().set_colormap_dialog_open(true);
    h.step();
    h.step();
    app.borrow_mut().colormap_dialog_mut().selecting = true;
    h.step();
    (app, h)
}

fn draw_rectangle(
    app: &Rc<RefCell<Plot2D>>,
    h: &mut Harness<'static>,
    from: (f64, f64),
    to: (f64, f64),
) {
    let a = px(&app.borrow(), from.0, from.1);
    let b = px(&app.borrow(), to.0, to.1);
    h.hover_at(a);
    h.step();
    h.drag_at(a);
    h.step();
    h.hover_at(a + egui::vec2(5.0, 5.0));
    h.step();
    h.hover_at((a + b.to_vec2()) / 2.0);
    h.step();
    h.hover_at(b);
    h.step();
    h.drop_at(b);
    h.step();
    h.step();
}

fn range(p: &Plot2D) -> (f64, f64) {
    (p.colormap_dialog().vmin, p.colormap_dialog().vmax)
}

/// silx `__roiFinalized` (dialog/ColormapDialog.py:1920-1926) removes the
/// rectangle and leaves the ROI manager drawing.
#[test]
fn selection_button_rectangle_rescales_the_colormap_to_the_drawn_area() {
    let (app, mut h) = selecting();
    // Columns 2..4 and rows 1..3 of the image: cols 2..5 x rows 1..4 hold
    // 12..=34.
    draw_rectangle(&app, &mut h, (104.5, 203.5), (108.5, 209.5));
    {
        let p = app.borrow();
        assert!(p.colormap_dialog().selecting, "still drawing");
        assert!(
            p.rois().is_empty(),
            "the selection rectangle leaves no ROI behind"
        );
        assert_eq!(range(&p), (12.0, 34.0));
        // silx `__roiFinalized` sets the colormap's range: the image recolours.
        let shown = p.colorbar_colormap().expect("image colormap");
        assert_eq!((shown.vmin, shown.vmax), (12.0, 34.0));
    }
    // A second rectangle, over columns 6..8 and rows 5..7: 56..=78.
    draw_rectangle(&app, &mut h, (112.5, 215.5), (116.5, 221.5));
    assert_eq!(range(&app.borrow()), (56.0, 78.0));
}

/// silx `hideEvent` (dialog/ColormapDialog.py:1156-1160) unchecks "Selection".
#[test]
fn closing_the_dialog_ends_the_selection_draw() {
    let (app, mut h) = selecting();
    let armed = app.borrow().interaction_mode();
    app.borrow_mut().set_colormap_dialog_open(false);
    h.step();
    h.step();
    let p = app.borrow();
    assert!(!p.colormap_dialog().selecting);
    assert_ne!(p.interaction_mode(), armed);
}

/// silx `__roiInteractiveModeFinished` (dialog/ColormapDialog.py:1917-1918):
/// another interaction mode unchecks "Selection".
#[test]
fn another_interaction_mode_ends_the_selection_draw() {
    let (app, mut h) = selecting();
    app.borrow_mut()
        .set_interaction_mode(PlotInteractionMode::Pan);
    h.step();
    h.step();
    let p = app.borrow();
    assert!(!p.colormap_dialog().selecting);
    assert_eq!(p.interaction_mode(), PlotInteractionMode::Pan);
}

/// silx `RegionOfInterestManager.stop` resets the plot's interactive mode:
/// toggling "Selection" off goes to the default mode, not the one it replaced.
#[test]
fn toggling_selection_off_goes_back_to_the_default_mode() {
    let (app, mut h) = shown_by(1600.0, |p, ui| {
        p.show_with_toolbar(ui);
    });
    let default = app.borrow().interaction_mode();
    app.borrow_mut()
        .set_interaction_mode(PlotInteractionMode::Select);
    app.borrow_mut().set_colormap_dialog_open(true);
    h.step();
    app.borrow_mut().colormap_dialog_mut().selecting = true;
    h.step();
    assert_ne!(app.borrow().interaction_mode(), default);
    app.borrow_mut().colormap_dialog_mut().selecting = false;
    h.step();
    assert_eq!(app.borrow().interaction_mode(), default);
}
