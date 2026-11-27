//! silx `MarkerBase` text, background color and constraint accessors.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui::Color32;
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{ItemHandle, Marker, PlotWidget};

fn plot_with_marker() -> (PlotWidget, ItemHandle) {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    let mut plot = PlotWidget::new(&rs, 0);
    let h = plot.add_marker_data(&Marker::point(1.0, 2.0));
    (plot, h)
}

#[test]
fn text_and_background_color_are_set_per_marker() {
    let (mut plot, h) = plot_with_marker();
    assert_eq!(plot.marker(h).unwrap().text, None);
    assert!(plot.set_marker_text(h, Some("peak")));
    assert!(plot.set_marker_bg_color(h, Some(Color32::YELLOW)));
    let m = plot.marker(h).unwrap();
    assert_eq!(m.text.as_deref(), Some("peak"));
    assert_eq!(m.bgcolor, Some(Color32::YELLOW));
    assert!(plot.set_marker_text(h, None));
    assert_eq!(plot.marker(h).unwrap().text, None);
    plot.remove(h);
    assert!(!plot.set_marker_text(h, None), "removed marker");
    assert!(plot.marker(h).is_none());
}

#[test]
fn constraint_filters_set_position() {
    use rsplot::MarkerConstraint;
    let (mut plot, _) = plot_with_marker();
    let mut marker = Marker::point(1.0, 2.0);
    marker.is_draggable = true;
    let h = plot.add_marker_data(&marker);
    assert_eq!(plot.marker(h).unwrap().constraint, MarkerConstraint::None);
    assert!(plot.set_marker_constraint(h, MarkerConstraint::Horizontal));
    assert_eq!(
        plot.marker(h).unwrap().constraint,
        MarkerConstraint::Horizontal
    );
    plot.set_marker_position(h, 5.0, 9.0);
    assert_eq!(plot.marker_position(h), Some((1.0, 9.0)));
}

#[test]
fn draggable_is_set_and_read_through_the_item_api() {
    let (mut plot, h) = plot_with_marker();
    assert_eq!(plot.is_item_draggable(h), Some(false));
    assert!(plot.set_item_draggable(h, true));
    assert_eq!(plot.is_item_draggable(h), Some(true));
    assert!(plot.marker(h).unwrap().is_draggable);
    plot.set_marker_position(h, 5.0, 9.0);
    assert_eq!(plot.marker_position(h), Some((5.0, 9.0)));
}

#[test]
fn item_info_is_stored_per_item() {
    let (mut plot, h) = plot_with_marker();
    assert_eq!(plot.item_info(h), None);
    assert!(plot.set_item_info(h, Some("note".into())));
    assert_eq!(plot.item_info(h), Some("note"));
    assert!(plot.set_item_info(h, None));
    assert_eq!(plot.item_info(h), None);
    plot.remove(h);
    assert!(!plot.set_item_info(h, None));
}

#[test]
fn set_position_moves_a_marker_that_is_not_draggable() {
    // silx `MarkerBase.setPosition` is unconditional; `isDraggable` only gates
    // the user's drag in the interaction.
    let (mut plot, h) = plot_with_marker();
    assert_eq!(plot.is_item_draggable(h), Some(false));
    plot.set_marker_position(h, 5.0, 9.0);
    assert_eq!(plot.marker_position(h), Some((5.0, 9.0)));
}

#[test]
fn font_is_set_per_marker_and_reported() {
    use rsplot::{ItemChangedType, MarkerFont};
    let (mut plot, h) = plot_with_marker();
    assert_eq!(plot.marker(h).unwrap().font, None);
    plot.drain_events();
    let font = MarkerFont {
        size_pt: 14.0,
        monospace: true,
        italic: true,
    };
    assert!(plot.set_marker_font(h, Some(font)));
    assert_eq!(plot.marker(h).unwrap().font, Some(font));
    let changed: Vec<_> = plot
        .drain_events()
        .into_iter()
        .filter_map(|e| match e {
            rsplot::PlotEvent::ItemChanged { change, .. } => Some(change),
            _ => None,
        })
        .collect();
    assert_eq!(changed, [ItemChangedType::Font]);
    assert!(plot.set_marker_font(h, None));
    assert_eq!(plot.marker(h).unwrap().font, None);
}
