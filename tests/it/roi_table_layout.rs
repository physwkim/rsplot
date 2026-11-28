//! `RegionOfInterestTableWidget` layout (silx `tools/roi.py`): the Label
//! column shows the whole name and the stretched Coordinates column is the one
//! that gets elided when the panel is narrow.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{PlotWidget, Roi};

const WIDTH: f32 = 420.0;

fn panel() -> Harness<'static> {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut plot = PlotWidget::new(&rs, 0);
    let i = plot.add_roi(Roi::Rect {
        x: (20.0, 60.0),
        y: (20.0, 50.0),
    });
    plot.set_roi_name(i, "Initial ROI");
    let app = std::rc::Rc::new(std::cell::RefCell::new(plot));
    let mut h = Harness::builder()
        .with_size(egui::vec2(WIDTH, 200.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            app.borrow_mut().show_roi_manager(ui);
        });
    h.run();
    h
}

#[test]
fn the_label_field_is_wide_enough_for_the_whole_name() {
    let h = panel();
    let field = h
        .query_all(egui_kittest::kittest::by().role(egui::accesskit::Role::TextInput))
        .next()
        .expect("name field")
        .rect();
    // "Initial ROI" at 10 pt is about 66 px wide.
    assert!(field.width() >= 66.0, "label field {field:?}");
}

#[test]
fn a_narrow_panel_elides_the_coordinates_column() {
    let h = panel();
    for n in h.query_all_by_label_contains("Origin") {
        assert!(
            n.rect().right() <= WIDTH,
            "coordinates overflow {:?}",
            n.rect()
        );
    }
    let remove = h.get_by_label("Remove this ROI").rect();
    assert!(remove.right() <= WIDTH, "remove button {remove:?}");
}

/// silx's ROI dock (`plotInteractiveImageROI.py`) stacks the creation
/// `QToolBar` above the `RegionOfInterestTableWidget`, and `show_roi_manager`
/// draws the panel hosts show.
#[test]
fn show_roi_manager_puts_the_creation_toolbar_above_the_table() {
    let h = panel();
    let label = h.get_by_label("Label").rect();
    let add_point = h
        .get_all_by_role(egui::accesskit::Role::Button)
        .filter(|b| b.rect().max.y < label.min.y)
        .count();
    assert_eq!(add_point, 12, "creation buttons above the table header");
}
