//! Mask overlay transparency slider in `MaskToolsWidget::show_toolbar`
//! (silx `_BaseMaskToolsWidget` `transparencySlider`, :554-577), verified
//! through the egui_kittest harness.
//!
//! The value path (`set_transparency` → `mask_overlay_lut`) is unit-tested in
//! `mask_tools.rs`; this exercises the live UI wiring: the rendered
//! "Display:" slider, when dragged, routes through `set_transparency` and
//! lowers the widget's transparency. `show_toolbar` is pure egui (the overlay
//! LUT upload is a separate GPU step), so no wgpu render state is needed.

use egui_kittest::kittest::NodeT;
use std::cell::RefCell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use rsplot::MaskToolsWidget;
use rsplot::egui;

#[test]
fn dragging_the_transparency_slider_lowers_the_overlay_alpha() {
    let widget = Rc::new(RefCell::new(MaskToolsWidget::new(8, 8)));
    // Default overlay transparency is silx's 8/10 = 0.8.
    assert!((widget.borrow().transparency() - 0.8).abs() < 1e-6);

    let widget_ui = widget.clone();
    let mut harness = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(1000.0, 120.0))
        .with_pixels_per_point(1.0)
        .build_ui(move |ui| {
            widget_ui.borrow_mut().show_toolbar(ui);
        });
    harness.step();
    harness.step();

    // Locate the rendered "Display:" slider and drag its handle toward the
    // left (low) end of its track. A horizontal egui slider maps the pointer x
    // proportionally across the track, so dragging to near the left edge sets a
    // low value. The label text and the slider share the label "Display:",
    // so disambiguate by the slider's accesskit role (egui renders a Slider as
    // a SpinButton node).
    let rect = harness.get_by_role(egui::accesskit::Role::Slider).rect();
    // Only the 15 px handle drags (a groove press pages): it sits at 5 of the
    // 7 steps from 3 to 10. Overshoot far past the left edge so the value
    // clamps to the slider minimum.
    let handle = 15.0;
    let x = rect.left() + handle / 2.0 + (rect.width() - handle) * 5.0 / 7.0;
    let start = egui::pos2(x.round(), rect.center().y);
    let end = egui::pos2(rect.left() - rect.width(), rect.center().y);
    harness.drag_at(start);
    harness.step();
    for t in [0.0f32, 0.25, 0.5, 0.75, 1.0] {
        harness.hover_at(start + (end - start) * t);
        harness.step();
    }
    harness.drop_at(end);
    harness.step();
    harness.step();

    // The wiring identity: the widget's transparency now equals what the slider
    // displays (so the rendered slider drove `set_transparency`), and it dropped
    // far below the 0.8 default to the slider minimum, 0.3 (silx slider 3..10 of 10).
    let node = harness.get_by_role(egui::accesskit::Role::Slider);
    let shown = node
        .accesskit_node()
        .numeric_value()
        .expect("slider exposes its value") as f32;
    let alpha = widget.borrow().transparency();
    assert!(
        (alpha - shown).abs() < 1e-3,
        "the widget transparency ({alpha}) must equal the slider's value ({shown})"
    );
    assert!(
        (alpha - 0.3).abs() < 1e-3,
        "dragging the transparency slider to the low end must stop at the silx \
         0.3 minimum, got {alpha}"
    );
}
