//! silx `StackView.setColormap` / `setPerspective` / `setStack(perspective=)`.

use egui::Color32;
use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{
    Colormap, ColormapName, PlotInteractionMode, StackPerspective, StackView, StackViewEvent,
};

fn view() -> StackView {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    StackView::new(&rs, 0)
}

fn volume(v: &mut StackView) {
    let data: Vec<f32> = (0..24).map(|i| i as f32).collect();
    v.set_volume(data, [2, 3, 4], Colormap::viridis(0.0, 1.0))
        .unwrap();
}

#[test]
fn set_colormap_returns_to_zoom_mode_with_the_colormap_cursor_colour() {
    let mut v = view();
    v.set_interaction_mode(PlotInteractionMode::Pan);
    let cm = Colormap::autoscale(ColormapName::Gray);
    let [r, g, b, a] = cm.cursor_color;
    v.set_colormap(cm);
    assert_eq!(v.interaction_mode(), PlotInteractionMode::Zoom);
    assert_eq!(
        v.zoom_color(),
        Some(Color32::from_rgba_unmultiplied(r, g, b, a))
    );
}

#[test]
fn set_perspective_reports_frame_zero_even_when_the_frame_was_already_zero() {
    let mut v = view();
    volume(&mut v);
    v.drain_stack_events();
    v.set_perspective(StackPerspective::Axis1);
    assert_eq!(
        v.drain_stack_events(),
        vec![
            StackViewEvent::FrameChanged(0),
            StackViewEvent::PlaneSelectionChanged(StackPerspective::Axis1),
            StackViewEvent::StackChanged(24),
        ]
    );
}

#[test]
fn set_volume_with_a_new_perspective_reports_the_plane_change_once() {
    let mut v = view();
    v.set_volume_with(
        (0..24).map(|i| i as f32).collect(),
        [2, 3, 4],
        Colormap::viridis(0.0, 1.0),
        Some(StackPerspective::Axis2),
        true,
        None,
    )
    .unwrap();
    let events = v.drain_stack_events();
    assert!(
        events.contains(&StackViewEvent::PlaneSelectionChanged(
            StackPerspective::Axis2
        )),
        "{events:?}"
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, StackViewEvent::StackChanged(_)))
            .count(),
        1,
        "{events:?}"
    );
}
