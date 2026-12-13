//! `mode_toolbar_ui`: silx `_ComplexDataToolButton` (ComplexImageView.py:157-260),
//! one dropdown button whose menu lists the modes and "Set Amplitude Range...".

use std::cell::Cell;
use std::rc::Rc;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use rsplot::egui;
use rsplot::widget::complex_image_view::{ModeToolbarEvent, mode_toolbar_ui};
use rsplot::{ComplexImageView, ComplexMode};

fn harness(current: ComplexMode) -> (Rc<Cell<ModeToolbarEvent>>, Harness<'static>) {
    let event = Rc::new(Cell::new(ModeToolbarEvent::default()));
    let out = event.clone();
    let mut h = Harness::builder()
        .with_accessibility_check(false)
        .with_size(egui::vec2(300.0, 400.0))
        .build_ui(move |ui| {
            let e = mode_toolbar_ui(ui, current);
            if e != ModeToolbarEvent::default() {
                out.set(e);
            }
        });
    h.step();
    (event, h)
}

#[test]
fn the_face_shows_the_current_mode_tooltip_and_the_menu_lists_every_mode() {
    let (_, mut h) = harness(ComplexMode::Phase);
    h.get_by_label("Display the phase").click();
    h.step();
    h.step();
    for mode in ComplexImageView::supported_complex_modes() {
        h.get_by_label(mode.label());
    }
    // silx has no scalar log10(|z|) entry.
    assert!(
        h.query_by_label(ComplexMode::Log10Amplitude.label())
            .is_none()
    );
    h.get_by_label("Set Amplitude Range...");
}

#[test]
fn picking_a_mode_reports_it() {
    let (event, mut h) = harness(ComplexMode::Phase);
    h.get_by_label("Display the phase").click();
    h.step();
    h.step();
    h.get_by_label("Real part").click();
    h.step();
    h.step();
    assert_eq!(event.get().mode, Some(ComplexMode::Real));
}

#[test]
fn the_range_entry_is_only_enabled_in_log10_amplitude_phase() {
    for (mode, enabled) in [
        (ComplexMode::Absolute, false),
        (ComplexMode::AmplitudePhase, false),
        (ComplexMode::Log10AmplitudePhase, true),
    ] {
        let (event, mut h) = harness(mode);
        h.get_by_role(egui::accesskit::Role::Button).click();
        h.step();
        h.step();
        h.get_by_label("Set Amplitude Range...").click();
        h.step();
        h.step();
        assert_eq!(event.get().set_amplitude_range, enabled, "{mode:?}");
    }
}
