//! silx `StackView` keeps no colormap of its own: it reads the image's.

use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};
use rsplot::egui;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, StackPerspective, StackView};

fn edited_after(change: fn(&mut StackView)) -> (f64, f64) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    let mut v = StackView::new(&rs, 0);
    v.set_volume(
        (0..40).map(|i| i as f32).collect(),
        [10, 2, 2],
        Colormap::viridis(0.0, 1.0),
    )
    .unwrap();
    let v = Rc::new(RefCell::new(v));
    let vc = v.clone();
    let mut h = Harness::builder()
        .with_size(egui::vec2(700.0, 520.0))
        .renderer(WgpuTestRenderer::from_render_state(rs))
        .build_ui(move |ui| {
            vc.borrow_mut().show(ui);
        });
    h.run();
    // What the colormap dialog does: edit the active image's colormap.
    assert!(v.borrow_mut().set_active_image_levels(2.0, 3.0));
    change(&mut v.borrow_mut());
    h.run();
    let cm = v.borrow().colormap().clone();
    (cm.vmin, cm.vmax)
}

#[test]
fn an_edit_of_the_image_colormap_survives_a_frame_change() {
    assert_eq!(edited_after(|v| v.set_frame(1)), (2.0, 3.0));
}

/// silx `getColormap` is the plot default (StackView.py:886-897), which every
/// new stack item takes (StackView.py:613).
#[test]
fn an_edit_of_the_image_colormap_survives_a_new_image_item() {
    assert_eq!(
        edited_after(|v| v.set_perspective(StackPerspective::Axis1)),
        (2.0, 3.0),
        "perspective"
    );
    assert_eq!(
        edited_after(|v| {
            let mut calibrations = *v.calibrations();
            calibrations[2] = rsplot::Calibration::Linear {
                constant: 1.0,
                slope: 2.0,
            };
            v.set_calibrations(calibrations);
        }),
        (2.0, 3.0),
        "calibrations"
    );
    assert_eq!(edited_after(|v| v.clear()), (2.0, 3.0), "clear");
}
