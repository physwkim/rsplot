//! silx's profile toolbar edits a scatter profile's sample count
//! (plot/tools/profile/editors.py:118-148).

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::widget::profile_manager::ProfileData;
use rsplot::{Colormap, ScatterProfileMode, ScatterView};

fn samples(app: &Rc<RefCell<ScatterView>>) -> usize {
    let view = app.borrow();
    let m = view.profile_manager();
    match m.rois()[..] {
        [id] => match m.profile(id) {
            Some(ProfileData::Curve(c)) => c.profile.len(),
            _ => panic!("a curve profile"),
        },
        ref rois => panic!("one ROI, got {}", rois.len()),
    }
}

#[test]
fn the_samples_box_sets_the_length_of_the_line_profile() {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut view = ScatterView::new(&rs, 0);
    view.set_data(
        &[0.0, 4.0, 0.0, 4.0],
        &[0.0, 0.0, 4.0, 4.0],
        &[0.0, 4.0, 8.0, 12.0],
        Colormap::viridis(0.0, 12.0),
    )
    .expect("equal-length scatter data");
    view.set_profile_scatter_mode(ScatterProfileMode::Line);
    let app = Rc::new(RefCell::new(view));
    let ui_app = app.clone();
    let mut h = Harness::builder()
        // Room beside the widget for the profile window.
        .with_size(egui::vec2(1900.0, 600.0))
        .with_pixels_per_point(1.0)
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            ui.horizontal(|ui| {
                ui.add_space(1000.0);
                ui.allocate_ui(egui::vec2(880.0, 500.0), |ui| {
                    ui.vertical(|ui| {
                        ui_app.borrow_mut().show_toolbar(ui);
                        ui_app.borrow_mut().show(ui);
                    });
                });
            });
        });
    h.step();
    h.step();
    assert!(h.query_by_label("Samples:").is_none(), "no ROI yet");
    let at = |x: f32| egui::pos2(x, 250.0);
    h.drag_at(at(1180.0));
    h.step();
    for x in [1210.0, 1250.0, 1280.0] {
        h.hover_at(at(x));
        h.step();
    }
    h.drop_at(at(1280.0));
    h.step();
    h.step();
    assert_eq!(samples(&app), 1024);

    let up = h.get_by_label("Increase value").rect().center();
    h.hover_at(up);
    h.step();
    h.drag_at(up);
    h.step();
    h.drop_at(up);
    h.step();
    h.step();
    assert_eq!(samples(&app), 1025);
}
