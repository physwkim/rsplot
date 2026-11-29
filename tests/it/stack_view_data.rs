//! silx `StackView.getData` / `getColormap` / `scaleColormapRangeToStack`.

use egui_kittest::wgpu::{create_render_state, default_wgpu_setup};
use rsplot::egui_wgpu::RendererOptions;
use rsplot::{Colormap, StackView};

fn view() -> StackView {
    let rs = create_render_state(default_wgpu_setup(), RendererOptions::default());
    rsplot::install(&rs);
    StackView::new(&rs, 0)
}

#[test]
fn get_data_is_none_until_a_stack_is_set() {
    assert!(view().get_data().is_none());
}

#[test]
fn get_data_returns_a_volume_as_it_was_set() {
    let mut v = view();
    let data: Vec<f32> = (0..24).map(|i| i as f32).collect();
    v.set_volume(data.clone(), [2, 3, 4], Colormap::viridis(0.0, 1.0))
        .unwrap();
    assert_eq!(v.get_data(), Some((data, [2, 3, 4])));
}

#[test]
fn get_data_flattens_frames_as_frames_height_width() {
    let mut v = view();
    v.set_stack(
        3,
        2,
        vec![vec![0.0; 6], vec![1.0; 6]],
        Colormap::viridis(0.0, 1.0),
    )
    .unwrap();
    let (data, shape) = v.get_data().unwrap();
    assert_eq!(shape, [2, 2, 3]);
    assert_eq!(data[..6], [0.0; 6]);
    assert_eq!(data[6..], [1.0; 6]);
}

/// silx `getColormapRange` (colors.py:702-723): only an autoscale bound is
/// read from the stack, a fixed one stays.
#[test]
fn scale_colormap_range_to_stack_pins_the_autoscale_bounds_only() {
    let mut v = view();
    let data: Vec<f32> = (0..24).map(|i| i as f32).collect();
    let mut colormap = Colormap::viridis(0.0, 1.0);
    colormap.vmin_auto = true;
    colormap.vmax_auto = true;
    v.set_volume(data, [2, 3, 4], colormap.clone()).unwrap();
    v.scale_colormap_range_to_stack();
    let cm = v.colormap();
    assert_eq!((cm.vmin, cm.vmax), (0.0, 23.0));
    assert!(!cm.vmin_auto && !cm.vmax_auto);

    colormap.vmax_auto = false;
    colormap.vmax = 100.0;
    v.set_colormap(colormap);
    v.scale_colormap_range_to_stack();
    let cm = v.colormap();
    assert_eq!((cm.vmin, cm.vmax), (0.0, 100.0));
}

#[test]
fn scale_colormap_range_without_a_stack_is_a_no_op() {
    let mut v = view();
    v.set_colormap(Colormap::viridis(5.0, 6.0));
    v.scale_colormap_range_to_stack();
    let cm = v.colormap();
    assert_eq!((cm.vmin, cm.vmax), (5.0, 6.0));
}

fn frame(v: &mut StackView, t: f64) {
    let ctx = rsplot::egui::Context::default();
    let raw = rsplot::egui::RawInput {
        time: Some(t),
        ..Default::default()
    };
    let mut out = ctx.run_ui(raw, |ui| {
        v.show(ui);
    });
    out.textures_delta.clear();
}

fn loaded() -> StackView {
    let mut v = view();
    v.set_volume(vec![0.0; 24], [2, 3, 4], Colormap::viridis(0.0, 1.0))
        .unwrap();
    v
}

#[test]
fn the_default_title_names_the_stack_and_frame_z() {
    let mut v = loaded();
    frame(&mut v, 0.0);
    assert_eq!(v.graph_title(), Some("Image z=0"));
    v.set_stack_name(Some("scan"));
    v.set_frame(1);
    frame(&mut v, 0.1);
    assert_eq!(v.graph_title(), Some("scan z=1"));
}

#[test]
fn a_title_callback_replaces_the_default_and_none_restores_it() {
    let mut v = loaded();
    v.set_title_callback(Some(Box::new(|i| format!("frame #{i}"))));
    v.set_frame(1);
    frame(&mut v, 0.0);
    assert_eq!(v.graph_title(), Some("frame #1"));
    v.set_title_callback(None);
    frame(&mut v, 0.1);
    assert_eq!(v.graph_title(), Some("Image z=1"));
}

#[test]
fn stack_and_frame_changes_are_reported_once_each() {
    use rsplot::StackViewEvent;
    let mut v = loaded();
    assert_eq!(
        v.drain_stack_events(),
        vec![StackViewEvent::StackChanged(24)]
    );
    v.set_frame(1);
    v.set_frame(1);
    assert_eq!(
        v.drain_stack_events(),
        vec![StackViewEvent::FrameChanged(1)]
    );
    // A perspective change reloads the stack and resets the frame to 0,
    // reported by the browser reset and again by silx `setPerspective`.
    v.set_perspective(rsplot::StackPerspective::Axis1);
    assert_eq!(
        v.drain_stack_events(),
        vec![
            StackViewEvent::FrameChanged(0),
            StackViewEvent::FrameChanged(0),
            StackViewEvent::PlaneSelectionChanged(rsplot::StackPerspective::Axis1),
            StackViewEvent::StackChanged(24)
        ]
    );
    // Without a volume only the plane selection is reported.
    let mut empty = view();
    empty.set_perspective(rsplot::StackPerspective::Axis2);
    assert_eq!(
        empty.drain_stack_events(),
        vec![StackViewEvent::PlaneSelectionChanged(
            rsplot::StackPerspective::Axis2
        )]
    );
}

#[test]
fn set_volume_with_applies_perspective_and_calibrations_in_one_load() {
    use rsplot::{Calibration, StackPerspective, StackViewEvent};
    let mut v = view();
    let cal = [
        Calibration::None,
        Calibration::None,
        Calibration::Linear {
            constant: 10.0,
            slope: 2.0,
        },
    ];
    v.set_volume_with(
        vec![0.0; 24],
        [2, 3, 4],
        Colormap::viridis(0.0, 1.0),
        Some(StackPerspective::Axis2),
        true,
        Some(cal),
    )
    .unwrap();
    assert_eq!(v.perspective(), StackPerspective::Axis2);
    assert_eq!(v.calibrations()[2], cal[2]);
    assert_eq!(v.frame_count(), 4);
    // One load reports one stack change, not one per applied option, after the
    // plane's own signals (silx `setStack` calls `setPerspective` first).
    assert_eq!(
        v.drain_stack_events(),
        vec![
            StackViewEvent::FrameChanged(0),
            StackViewEvent::PlaneSelectionChanged(StackPerspective::Axis2),
            StackViewEvent::StackChanged(24)
        ]
    );
}

#[test]
fn set_volume_with_none_keeps_the_current_perspective() {
    use rsplot::StackPerspective;
    let mut v = loaded();
    v.set_perspective(StackPerspective::Axis1);
    v.set_volume_with(
        vec![0.0; 24],
        [2, 3, 4],
        Colormap::viridis(0.0, 1.0),
        None,
        true,
        None,
    )
    .unwrap();
    assert_eq!(v.perspective(), StackPerspective::Axis1);
}

#[test]
fn reset_false_keeps_the_view_when_the_new_stack_is_shown() {
    use rsplot::StackPerspective;
    let load = |v: &mut StackView, reset: bool| {
        v.set_volume_with(
            vec![0.0; 24],
            [2, 3, 4],
            Colormap::viridis(0.0, 1.0),
            Some(StackPerspective::Axis0),
            reset,
            None,
        )
        .unwrap();
    };
    let mut v = view();
    load(&mut v, true);
    frame(&mut v, 0.0);
    v.set_limits(1.0, 2.0, 1.0, 2.0, None);
    load(&mut v, false);
    frame(&mut v, 0.1);
    assert_eq!(v.x_limits(), (1.0, 2.0));
    load(&mut v, true);
    frame(&mut v, 0.2);
    assert_ne!(v.x_limits(), (1.0, 2.0));
}

#[test]
fn set_stack_with_applies_perspective_calibrations_and_reset_in_one_load() {
    use rsplot::{Calibration, StackPerspective, StackViewEvent};
    let mut v = view();
    let cal = [
        Calibration::Linear {
            constant: 1.0,
            slope: 3.0,
        },
        Calibration::None,
        Calibration::None,
    ];
    v.set_stack_with(
        (3, 2),
        vec![vec![0.0; 6], vec![1.0; 6]],
        Colormap::viridis(0.0, 1.0),
        Some(StackPerspective::Axis1),
        true,
        Some(cal),
    )
    .unwrap();
    assert_eq!(v.perspective(), StackPerspective::Axis1);
    assert_eq!(v.calibrations()[0], cal[0]);
    assert_eq!(
        v.drain_stack_events(),
        vec![
            StackViewEvent::FrameChanged(0),
            StackViewEvent::PlaneSelectionChanged(StackPerspective::Axis1),
            StackViewEvent::StackChanged(12)
        ]
    );
    // silx `setStack` (StackView.py:472-475): no perspective keeps the current
    // one, no calibrations uncalibrates.
    v.set_stack_with(
        (3, 2),
        vec![vec![0.0; 6]],
        Colormap::viridis(0.0, 1.0),
        None,
        true,
        None,
    )
    .unwrap();
    assert_eq!(v.perspective(), StackPerspective::Axis1);
    assert_eq!(v.calibrations(), &[Calibration::None; 3]);
}

#[test]
fn clear_drops_the_stack_the_name_the_perspective_and_the_plot_items() {
    use rsplot::{CurveSpec, PlotEvent, StackPerspective};
    let mut v = view();
    let data: Vec<f32> = (0..24).map(|i| i as f32).collect();
    v.set_volume(data, [2, 3, 4], Colormap::viridis(0.0, 1.0))
        .unwrap();
    v.set_perspective(StackPerspective::Axis1);
    v.set_stack_name(Some("name"));
    v.add_curve_spec(CurveSpec::new(
        &[0.0, 1.0],
        &[0.0, 1.0],
        rsplot::egui::Color32::RED,
    ));
    v.drain_events();
    v.drain_stack_events();
    v.clear();
    assert!(v.drain_stack_events().is_empty(), "clear() is silent");
    assert!(v.get_data().is_none());
    assert_eq!(v.frame_count(), 0);
    assert_eq!(v.frame(), 0);
    assert_eq!(v.perspective(), StackPerspective::Axis0);
    assert!(
        v.drain_events()
            .iter()
            .any(|e| matches!(e, PlotEvent::ItemRemoved { .. })),
        "the plot is cleared too"
    );
}

#[test]
fn first_stack_dimension_shifts_the_default_labels_and_the_browser_label() {
    use rsplot::StackPerspective;
    let mut v = view();
    assert_eq!(v.first_stack_dimension(), 0);
    assert_eq!(v.browser_label(), "Image index (Dim0):");
    v.set_first_stack_dimension(4);
    assert_eq!(v.first_stack_dimension(), 4);
    assert_eq!(v.browser_label(), "Image index (Dim4):");
    v.set_dimension_labels(["", "named", ""]);
    assert_eq!(
        v.dimension_labels(),
        &["Dimension 4", "named", "Dimension 6"]
    );
    let data: Vec<f32> = (0..24).map(|i| i as f32).collect();
    v.set_volume(data, [2, 3, 4], Colormap::viridis(0.0, 1.0))
        .unwrap();
    v.set_perspective(StackPerspective::Axis1);
    assert_eq!(v.browser_label(), "Image index (Dim5):");
}

/// silx `setFirstStackDimension` writes "Dim<first>" whatever the perspective.
#[test]
fn set_first_stack_dimension_names_the_first_dimension_in_the_browser_label() {
    use rsplot::StackPerspective;
    let mut v = view();
    let data: Vec<f32> = (0..24).map(|i| i as f32).collect();
    v.set_volume(data, [2, 3, 4], Colormap::viridis(0.0, 1.0))
        .unwrap();
    v.set_perspective(StackPerspective::Axis2);
    assert_eq!(v.browser_label(), "Image index (Dim2):");
    v.set_first_stack_dimension(4);
    assert_eq!(v.browser_label(), "Image index (Dim4):");
}

#[test]
fn current_data_has_the_frame_index_first_in_the_displayed_perspective() {
    use rsplot::StackPerspective;
    let mut v = view();
    assert!(v.current_data().is_none());
    let data: Vec<f32> = (0..24).map(|i| i as f32).collect();
    v.set_volume(data.clone(), [2, 3, 4], Colormap::viridis(0.0, 1.0))
        .unwrap();
    assert_eq!(v.current_data(), Some((data, [2, 3, 4])));
    v.set_perspective(StackPerspective::Axis2);
    let (flat, shape) = v.current_data().unwrap();
    assert_eq!(shape, [4, 2, 3]);
    // Frame 1 along dimension 2 holds the elements with last index 1.
    assert_eq!(flat[6..12], [1.0, 5.0, 9.0, 13.0, 17.0, 21.0]);
}

#[test]
fn set_no_stack_clears_and_reports_an_empty_stack() {
    let mut v = view();
    let data: Vec<f32> = (0..24).map(|i| i as f32).collect();
    v.set_volume(data, [2, 3, 4], Colormap::viridis(0.0, 1.0))
        .unwrap();
    v.drain_stack_events();
    v.set_no_stack();
    assert!(v.get_data().is_none());
    assert_eq!(
        v.drain_stack_events(),
        vec![rsplot::StackViewEvent::StackChanged(0)]
    );
}

/// silx `StackView.getCurrentView`: the displayed stack plus the display
/// parameters of its image item.
#[test]
fn current_view_returns_the_stack_with_the_image_parameters() {
    let mut v = view();
    assert!(v.current_view().is_none());
    let data: Vec<f32> = (0..24).map(|i| i as f32).collect();
    v.set_volume(data, [2, 3, 4], Colormap::viridis(0.0, 24.0))
        .unwrap();
    v.set_calibrations([
        rsplot::Calibration::None,
        rsplot::Calibration::linear(10.0, 2.0),
        rsplot::Calibration::linear(100.0, 3.0),
    ]);
    let cv = v.current_view().expect("a stack is set");
    assert_eq!(cv.shape, [2, 3, 4]);
    assert_eq!(cv.data.len(), 24);
    assert_eq!((cv.origin, cv.scale), ((100.0, 10.0), (3.0, 2.0)));
    assert_eq!((cv.colormap.vmin, cv.colormap.vmax), (0.0, 24.0));
    assert!(!cv.selectable && !cv.draggable && cv.info.is_none());
}

/// silx `getColormap` is the plot default (StackView.py:886-897): gray,
/// autoscaled, until one is set.
#[test]
fn a_new_stack_view_has_the_plot_default_colormap() {
    let v = view();
    let gray = Colormap::autoscale(rsplot::ColormapName::Gray);
    assert!(v.colormap().eq_silx(&gray));
    let bar = v.colorbar_colormap().expect("the bar shows it");
    assert!(bar.eq_silx(&gray));
}

#[test]
fn set_colormap_also_sets_the_plot_default_colormap() {
    let mut v = view();
    v.set_colormap(Colormap::viridis(5.0, 6.0));
    let d = v.default_colormap();
    assert_eq!((d.vmin, d.vmax), (5.0, 6.0));
}

/// One colormap state: the colormap a load hands in is the plot default the
/// stack displays with (silx `setStack` shows with `getColormap`), and loading
/// does not touch the interaction mode.
#[test]
fn a_load_colormap_is_the_plot_default_colormap() {
    use rsplot::PlotInteractionMode;
    let mut v = view();
    v.set_interaction_mode(PlotInteractionMode::Pan);
    v.set_volume(
        (0..24).map(|i| i as f32).collect(),
        [2, 3, 4],
        Colormap::viridis(5.0, 6.0),
    )
    .unwrap();
    let d = v.default_colormap();
    assert_eq!((d.vmin, d.vmax), (5.0, 6.0));
    assert_eq!(v.interaction_mode(), PlotInteractionMode::Pan);
    v.set_stack(2, 2, vec![vec![0.0; 4]], Colormap::viridis(7.0, 8.0))
        .unwrap();
    assert_eq!(v.default_colormap().vmin, 7.0);
    assert_eq!(v.interaction_mode(), PlotInteractionMode::Pan);
}

/// silx `setLabels(None)`: every dimension label goes back to its default.
#[test]
fn reset_dimension_labels_restores_the_defaults() {
    let mut v = view();
    v.set_dimension_labels(["a", "b", "c"]);
    assert_eq!(v.dimension_labels(), &["a", "b", "c"]);
    v.reset_dimension_labels();
    assert_eq!(
        v.dimension_labels(),
        &["Dimension 0", "Dimension 1", "Dimension 2"]
    );
}

#[test]
fn set_colormap_named_builds_a_colormap_from_the_arguments() {
    use rsplot::{ColormapName, Normalization};
    let mut v = view();
    v.set_colormap_named(
        ColormapName::Viridis,
        Some(Normalization::Log),
        Some(1.0),
        Some(100.0),
    );
    let cm = v.colormap();
    assert_eq!(cm.normalization, Normalization::Log);
    assert_eq!((cm.vmin, cm.vmax), (1.0, 100.0));
    assert!(!cm.vmin_auto && !cm.vmax_auto);
    assert_eq!(v.default_colormap().normalization, Normalization::Log);

    // silx: a missing bound autoscales, a missing normalization is linear.
    v.set_colormap_named(ColormapName::Gray, None, None, None);
    let cm = v.colormap();
    assert_eq!(cm.normalization, Normalization::Linear);
    assert!(cm.vmin_auto && cm.vmax_auto);
}

/// silx `_defaultTitleCallback` uses `self._stack_name or "Image"`, so an empty
/// name titles the frame as an unnamed stack.
#[test]
fn an_empty_stack_name_titles_the_frame_as_image() {
    let mut v = loaded();
    v.set_stack_name(Some(""));
    v.set_frame(1);
    frame(&mut v, 0.0);
    assert_eq!(v.graph_title(), Some("Image z=1"));
}

/// silx `setStackName` only stores the name: the title keeps its text until
/// the next frame or stack update.
#[test]
fn naming_the_stack_leaves_the_title_until_the_next_update() {
    let mut v = loaded();
    frame(&mut v, 0.0);
    v.set_stack_name(Some("scan"));
    frame(&mut v, 0.1);
    assert_eq!(v.graph_title(), Some("Image z=0"));
    v.set_frame(1);
    frame(&mut v, 0.2);
    assert_eq!(v.graph_title(), Some("scan z=1"));
}

/// silx calls `_updateTitle` on a stack, plane, frame or callback change only
/// (StackView.py:392,463,625,834).
#[test]
fn a_redraw_leaves_a_title_set_on_the_plot() {
    let mut v = loaded();
    frame(&mut v, 0.0);
    v.set_graph_title("mine");
    v.set_colormap(Colormap::viridis(0.0, 2.0));
    frame(&mut v, 0.1);
    v.set_aggregation(rsplot::AggregationMode::Max);
    frame(&mut v, 0.2);
    assert_eq!(v.graph_title(), Some("mine"));
    v.set_frame(1);
    frame(&mut v, 0.3);
    assert_eq!(v.graph_title(), Some("Image z=1"));
}

/// silx `StackView` never turns `keepDataAspectRatio` on: the image fills the
/// frame.
#[test]
fn the_image_fills_the_frame_by_default() {
    assert!(!view().is_keep_data_aspect_ratio());
}
