//! silx keeps one active item per kind (curve, image, scatter) and fills the
//! slots by `PlotWidget._ACTIVE_ITEM_KINDS` rules: an image activates when it
//! is the only image, a scatter when it is the only visible scatter, a curve
//! only in "legacy" selection mode with exactly one visible curve; markers and
//! shapes are never active. `setActiveCurveSelectionMode` picks legacy,
//! atmostone (the default) or none.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{ActiveCurveSelectionMode as Mode, Colormap, ColormapName, Marker, PlotWidget};

fn plot() -> PlotWidget {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    PlotWidget::new(&rs, 0)
}

fn curve(p: &mut PlotWidget) -> rsplot::ItemHandle {
    p.add_curve(&[0.0, 1.0], &[0.0, 1.0], Color32::RED)
}

fn image(p: &mut PlotWidget) -> rsplot::ItemHandle {
    p.add_image(
        2,
        2,
        &[0.0, 1.0, 2.0, 3.0],
        Colormap::new(ColormapName::Gray, 0.0, 1.0),
    )
}

#[test]
fn atmostone_is_the_default_and_never_auto_activates_a_curve() {
    let mut p = plot();
    assert_eq!(p.active_curve_selection_mode(), Mode::AtMostOne);
    assert!(p.is_active_curve_handling());
    let a = curve(&mut p);
    assert_eq!(p.active_curve(), None);
    assert!(p.set_active_curve(Some(a)));
    assert_eq!(p.active_curve(), Some(a));
    let b = curve(&mut p);
    assert_eq!(
        p.active_curve(),
        Some(a),
        "adding a curve keeps the active one"
    );
    assert!(p.set_active_curve(None), "atmostone allows no active curve");
    assert_eq!(p.active_curve(), None);
    let _ = b;
}

#[test]
fn legacy_activates_the_only_visible_curve_and_refuses_none() {
    let mut p = plot();
    p.set_active_curve_selection_mode(Mode::Legacy);
    let a = curve(&mut p);
    assert_eq!(p.active_curve(), Some(a));
    let b = curve(&mut p);
    assert_eq!(p.active_curve(), Some(a));
    assert!(
        !p.set_active_curve(None),
        "legacy ignores setActiveCurve(None)"
    );
    assert_eq!(p.active_curve(), Some(a));
    assert!(p.set_active_curve(Some(b)));
    assert_eq!(p.active_curve(), Some(b));
}

#[test]
fn switching_to_legacy_selects_the_single_curve() {
    let mut p = plot();
    let a = curve(&mut p);
    assert_eq!(p.active_curve(), None);
    p.set_active_curve_selection_mode(Mode::Legacy);
    assert_eq!(p.active_curve(), Some(a));
}

#[test]
fn none_clears_and_blocks_the_active_curve() {
    let mut p = plot();
    let a = curve(&mut p);
    p.set_active_curve(Some(a));
    p.set_active_curve_selection_mode(Mode::None);
    assert!(!p.is_active_curve_handling());
    assert_eq!(p.active_curve(), None);
    assert!(!p.set_active_curve(Some(a)));
    assert_eq!(p.active_curve(), None);
}

#[test]
fn image_and_curve_slots_are_independent() {
    let mut p = plot();
    let c = curve(&mut p);
    let i = image(&mut p);
    assert_eq!(p.active_image(), Some(i), "the only image activates");
    let j = image(&mut p);
    assert_eq!(p.active_image(), Some(i), "a second image does not");
    p.set_active_curve(Some(c));
    assert!(p.set_active_image(Some(j)));
    assert_eq!(p.active_curve(), Some(c));
    assert_eq!(p.active_image(), Some(j));
}

#[test]
fn markers_and_shapes_are_never_active() {
    let mut p = plot();
    let m = p.add_marker_data(&Marker::hline(1.0));
    let r = p.add_rectangle(0.0, 0.0, 1.0, 1.0, Color32::RED, true);
    assert_eq!(p.active_item(), None);
    assert!(!p.set_active_item(Some(m)));
    assert!(!p.set_active_item(Some(r)));
    assert_eq!(p.active_item(), None);
}

#[test]
fn removing_the_active_item_clears_its_slot() {
    let mut p = plot();
    let a = curve(&mut p);
    let i = image(&mut p);
    p.set_active_curve(Some(a));
    p.remove(a);
    assert_eq!(p.active_curve(), None);
    assert_eq!(p.active_image(), Some(i));
}

#[test]
fn scatter_slot_follows_silx_rules_and_is_public() {
    let mut p = plot();
    let s1 = p.add_scatter(&[0.0, 1.0], &[0.0, 1.0], &[0.0, 1.0], None);
    assert_eq!(p.active_scatter(), Some(s1), "the only visible scatter");
    let s2 = p.add_scatter(&[0.0, 1.0], &[1.0, 0.0], &[1.0, 0.0], None);
    assert_eq!(p.active_scatter(), Some(s1));
    assert!(p.set_active_scatter(Some(s2)));
    assert_eq!(p.active_scatter(), Some(s2));
    let c = curve(&mut p);
    assert!(!p.set_active_scatter(Some(c)), "a curve is not a scatter");
    assert!(p.set_active_scatter(None));
    assert_eq!(p.active_scatter(), None);
}

#[test]
fn removed_and_re_added_image_follows_silx_activation() {
    // Numbers from silx PlotWidget(backend="none"): addImage activates only
    // when it is the sole image or already the active one; remove leaves the
    // slot empty and never promotes another image.
    let mut p = plot();
    let a = p.add_image_with_legend(2, 2, &[0.0; 4], "a");
    assert_eq!(p.active_image(), Some(a));
    let b = p.add_image_with_legend(2, 2, &[0.0; 4], "b");
    assert_eq!(p.active_image(), Some(a));
    p.remove(a);
    assert_eq!(p.active_image(), None);
    let a2 = p.add_image_with_legend(2, 2, &[0.0; 4], "a");
    assert_eq!(p.active_image(), None, "two images: no activation");
    p.remove(a2);
    p.remove(b);
    let a3 = p.add_image_with_legend(2, 2, &[0.0; 4], "a");
    assert_eq!(p.active_image(), Some(a3));
    p.remove(a3);
    let a4 = p.add_image_with_legend(2, 2, &[0.0; 4], "a");
    assert_eq!(p.active_image(), Some(a4), "sole image re-added");
    let b2 = p.add_image_with_legend(2, 2, &[0.0; 4], "b");
    p.set_active_image(Some(b2));
    p.remove(b2);
    let b3 = p.add_image_with_legend(2, 2, &[0.0; 4], "b");
    assert_eq!(p.active_image(), None, "a exists, b removed and re-added");
    let _ = b3;
}
